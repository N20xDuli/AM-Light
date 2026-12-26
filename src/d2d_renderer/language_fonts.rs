use super::*;
use crate::i18n::ResolvedLang;
use windows::Win32::Graphics::DirectWrite::{IDWriteFontFace3, DWRITE_FONT_SIMULATIONS_BOLD};

struct Face {
    collection: Option<IDWriteFontCollection>,
    family: HSTRING,
    private_path: Option<HSTRING>,
}

impl Drop for Face {
    fn drop(&mut self) {
        if let Some(path) = &self.private_path {
            unsafe {
                let _ = RemoveFontResourceExW(path, FR_PRIVATE.0, None);
            }
        }
    }
}

/// Per-file collections disambiguate variants sharing a DirectWrite family name.
#[derive(Default)]
pub(crate) struct LanguageFontSet {
    faces: Vec<Face>,
    by_language: HashMap<String, usize>,
}

impl LanguageFontSet {
    pub(crate) fn load(
        dwrite: &IDWriteFactory,
        profiles: &[LanguageLyricsFont],
    ) -> (Self, Option<String>) {
        let mut fonts = Self::default();
        let mut by_path = HashMap::new();
        let mut error = None;
        for profile in profiles {
            let tag = normalized_tag(&profile.language_tag);
            let path = Path::new(profile.font_path.trim());
            if tag.is_empty() || path.as_os_str().is_empty() || fonts.by_language.contains_key(&tag)
            {
                continue;
            }
            let index = if let Some(&index) = by_path.get(path) {
                index
            } else {
                let (collection, family, _, gdi) =
                    match load_custom_font_into_dwrite(dwrite, path, true) {
                        Ok(face) => face,
                        Err(e) => {
                            error.get_or_insert(e);
                            continue;
                        }
                    };
                let index = fonts.faces.len();
                fonts.faces.push(Face {
                    collection,
                    family: HSTRING::from(family),
                    private_path: gdi.then(|| HSTRING::from(path.as_os_str())),
                });
                by_path.insert(path, index);
                index
            };
            fonts.by_language.insert(tag, index);
        }
        (fonts, error)
    }

    pub(crate) fn apply(
        &self,
        layout: &IDWriteTextLayout,
        text: &str,
        language: Option<&str>,
        spans: &[(u32, u32, String)],
    ) {
        if self.faces.is_empty() {
            return;
        }
        for (start, len, tag) in language_runs(text, language, spans) {
            let mut key = tag.as_str();
            while !key.is_empty() {
                if let Some(index) = self.by_language.get(key) {
                    let face = &self.faces[*index];
                    let range = DWRITE_TEXT_RANGE {
                        startPosition: start,
                        length: len,
                    };
                    unsafe {
                        let _ = layout.SetFontCollection(face.collection.as_ref(), range);
                        let _ = layout.SetFontFamilyName(&face.family, range);
                        let _ = layout.SetLocaleName(&HSTRING::from(tag.as_str()), range);
                    }
                    break;
                }
                key = key.rsplit_once('-').map_or("", |(base, _)| base);
            }
        }
    }
}

/// Line box of single-line UI text in em: the ascent and descent of the bundled Inter, which put
/// half the cap height exactly on the middle of the box.
pub(super) const UI_BASELINE_EM: f32 = 0.96875;
pub(super) const UI_LINE_HEIGHT_EM: f32 = 1.20996;

/// The UI language decides which font and glyph shapes Chinese characters get, so cached layouts
/// and widths of one language are not reused for another.
pub(super) fn ui_text_key_seed(seed: u64) -> u64 {
    seed ^ crate::i18n::active_resolved_language() as u64
}

pub(super) fn apply_ui_text_locale(layout: &IDWriteTextLayout, text: &str, utf16_len: usize) {
    if text.is_ascii() {
        return;
    }
    let tag = ui_text_locale(text, crate::i18n::active_resolved_language());
    if let Some(tag) = tag {
        let range = DWRITE_TEXT_RANGE {
            startPosition: 0,
            length: utf16_len as u32,
        };
        unsafe {
            let _ = layout.SetLocaleName(&HSTRING::from(tag), range);
        }
    }
    keep_real_bold(layout, text, tag.unwrap_or("zh-CN"));
}

/// Lightest face that passes for bold.
const LEAST_BOLD: i32 = 550;

/// Gives Chinese characters the boldest face their font has. Where a font stops at SemiBold,
/// DirectWrite would rather thicken the regular face than use that one for Bold, and the strokes
/// come out uneven.
fn keep_real_bold(layout: &IDWriteTextLayout, text: &str, tag: &'static str) {
    thread_local! {
        static REAL: std::cell::RefCell<HashMap<(i32, &'static str), i32>> = Default::default();
    }
    let asked = unsafe { IDWriteTextFormat::GetFontWeight(layout) }.0;
    if asked < LEAST_BOLD {
        return;
    }
    let ranges = han_ranges(text);
    if ranges.is_empty() {
        return;
    }
    let set = |weight: i32| {
        for &range in &ranges {
            unsafe {
                let _ = layout.SetFontWeight(DWRITE_FONT_WEIGHT(weight), range);
            }
        }
    };
    if let Some(real) = REAL.with_borrow(|known| known.get(&(asked, tag)).copied()) {
        if real != asked {
            set(real);
        }
        return;
    }
    let mut real = asked;
    let mut weight = asked;
    loop {
        match drawn_bold(layout, &ranges) {
            // Nothing Chinese is left of a text cut short: ask the next one.
            None => return set(asked),
            Some(true) => {
                real = weight;
                break;
            }
            Some(false) => {
                weight -= 100;
                if weight < LEAST_BOLD {
                    // No bold face at all: better a thickened one.
                    set(asked);
                    break;
                }
                set(weight);
            }
        }
    }
    REAL.with_borrow_mut(|known| known.insert((asked, tag), real));
}

/// Whether the characters in `ranges` are drawn with a face that is bold by itself.
fn drawn_bold(layout: &IDWriteTextLayout, ranges: &[DWRITE_TEXT_RANGE]) -> Option<bool> {
    let line = lyrics_glyphs::shape_text_layout(layout, None)?;
    let run = line.runs.iter().find(|run| {
        run.clusters.first().is_some_and(|c| {
            ranges.iter().any(|r| (r.startPosition..r.startPosition + r.length).contains(&c.u16_start))
        })
    })?;
    let face = run.font_face.cast::<IDWriteFontFace3>().ok()?;
    unsafe {
        let thickened = face.GetSimulations().0 & DWRITE_FONT_SIMULATIONS_BOLD.0 != 0;
        Some(!thickened && face.GetWeight().0 >= LEAST_BOLD)
    }
}

/// The parts of `text` drawn in the Chinese font: characters, kana and full-width punctuation.
fn han_ranges(text: &str) -> Vec<DWRITE_TEXT_RANGE> {
    let mut ranges: Vec<DWRITE_TEXT_RANGE> = Vec::new();
    let mut at = 0u32;
    for ch in text.chars() {
        let len = ch.len_utf16() as u32;
        let hangul = matches!(ch as u32, 0x1100..=0x11ff | 0x3130..=0x318f | 0xa960..=0xa97f | 0xac00..=0xd7ff);
        if is_cjk_lyrics_glyph(ch) && !hangul {
            match ranges.last_mut() {
                Some(last) if last.startPosition + last.length == at => last.length += len,
                _ => ranges.push(DWRITE_TEXT_RANGE { startPosition: at, length: len }),
            }
        }
        at += len;
    }
    ranges
}

/// Locale whose fonts should draw `text`, or `None` for the zh-CN default of UI text formats.
/// Windows' Japanese and Traditional Chinese fonts lack Simplified-only characters; a title with
/// one of those stays on the default font as a whole instead of mixing two.
fn ui_text_locale(text: &str, ui: ResolvedLang) -> Option<&'static str> {
    if text.is_ascii() {
        return None;
    }
    // A Japanese title in any other language stays on that default: Windows would draw it in Yu
    // Gothic UI, whose narrow kana look squeezed beside the rest of the interface.
    let (tag, code_page) = match ui {
        ResolvedLang::Ja => ("ja-JP", 932),
        ResolvedLang::ZhTw => ("zh-TW", 950),
        _ => return None,
    };
    han_fits_code_page(text, code_page).then_some(tag)
}

fn han_fits_code_page(text: &str, code_page: u32) -> bool {
    #[link(name = "kernel32")]
    extern "system" {
        fn WideCharToMultiByte(
            code_page: u32,
            flags: u32,
            wide: *const u16,
            wide_len: i32,
            multi: *mut u8,
            multi_len: i32,
            default_char: *const u8,
            used_default: *mut i32,
        ) -> i32;
    }
    const WC_NO_BEST_FIT_CHARS: u32 = 0x400;
    let han: Vec<u16> = text
        .chars()
        .filter(|c| matches!(*c as u32, 0x3400..=0x4dbf | 0x4e00..=0x9fff | 0xf900..=0xfaff))
        .map(|c| c as u16)
        .take(256)
        .collect();
    if han.is_empty() {
        return true;
    }
    let mut out = [0u8; 512];
    let mut used_default = 0i32;
    let written = unsafe {
        WideCharToMultiByte(
            code_page,
            WC_NO_BEST_FIT_CHARS,
            han.as_ptr(),
            han.len() as i32,
            out.as_mut_ptr(),
            out.len() as i32,
            std::ptr::null(),
            &mut used_default,
        )
    };
    written > 0 && used_default == 0
}

fn normalized_tag(tag: &str) -> String {
    tag.trim().replace('_', "-").to_ascii_lowercase()
}

fn is_kana(ch: char) -> bool {
    matches!(ch as u32, 0x3040..=0x30ff | 0x31f0..=0x31ff | 0xff66..=0xff9f | 0x1b000..=0x1b16f)
}

/// Only trust a language hint for a compatible script. Embedded Latin in Japanese
/// songs retains the existing Western font, even when the Japanese face has Latin.
fn language_for(ch: char, hint: &str, has_kana: bool) -> &str {
    let base = hint.split('-').next().unwrap_or_default();
    let detected = match ch as u32 {
        _ if is_kana(ch) => "ja",
        0xac00..=0xd7ff | 0x1100..=0x11ff | 0x3130..=0x318f | 0xa960..=0xa97f => "ko",
        0x4e00..=0x9fff
        | 0x3400..=0x4dbf
        | 0xf900..=0xfaff
        | 0x20000..=0x323af
        | 0x3000..=0x303f
        | 0xff01..=0xff60 => match base {
            "ja" | "ko" | "zh" | "yue" => return hint,
            _ if has_kana => "ja",
            _ => "zh",
        },
        0x0400..=0x052f | 0x2de0..=0x2dff | 0xa640..=0xa69f => {
            if base == "uk" {
                return hint;
            }
            "ru"
        }
        0x0370..=0x03ff | 0x1f00..=0x1fff => "el",
        0x0e00..=0x0e7f => "th",
        0x0590..=0x05ff | 0xfb1d..=0xfb4f => "he",
        0x0600..=0x06ff | 0x0750..=0x077f | 0x0870..=0x08ff | 0xfb50..=0xfdff | 0xfe70..=0xfefc => {
            if base == "fa" {
                return hint;
            }
            "ar"
        }
        0x0900..=0x097f | 0xa8e0..=0xa8ff => "hi",
        0x0980..=0x09ff => "bn",
        0x0b80..=0x0bff => "ta",
        0x10a0..=0x10ff | 0x1c90..=0x1cbf | 0x2d00..=0x2d2f => "ka",
        0x0530..=0x058f => "hy",
        0x0021..=0x007e | 0x00c0..=0x024f | 0x1e00..=0x1eff => match base {
            "en" | "de" | "fr" | "es" | "it" | "pt" | "vi" | "id" => return hint,
            _ => return "",
        },
        _ => return "",
    };
    if base == detected {
        hint
    } else {
        detected
    }
}

fn language_runs(
    text: &str,
    language: Option<&str>,
    spans: &[(u32, u32, String)],
) -> Vec<(u32, u32, String)> {
    let line = normalized_tag(language.unwrap_or_default());
    let has_kana = text.chars().any(is_kana);
    let mut runs: Vec<(u32, u32, String)> = Vec::new();
    let mut span_index = 0usize;
    let mut offset = 0u32;
    let mut active: Option<u32> = None;
    let mut tag = String::new();
    for ch in text.chars() {
        let len = ch.len_utf16() as u32;
        if active.is_some_and(|end| offset >= end) {
            active = None;
        }
        while let Some((start, length, language)) = spans.get(span_index) {
            if *start > offset {
                break;
            }
            let end = start.saturating_add(*length);
            if end > offset {
                active = Some(end);
                tag = normalized_tag(language);
            }
            span_index += 1;
        }
        let hint = if active.is_some() { &tag } else { &line };
        let language = language_for(ch, hint, has_kana);
        let combining = matches!(ch as u32, 0x0300..=0x036f | 0x1ab0..=0x1aff | 0x1dc0..=0x1dff | 0x200c..=0x200d | 0xfe00..=0xfe0f | 0xe0100..=0xe01ef);
        if let Some((_, length, _)) = runs.last_mut().filter(|(start, length, last)| {
            *start + *length == offset && (last == language || combining)
        }) {
            *length += len;
        } else if !language.is_empty() {
            runs.push((offset, len, language.to_owned()));
        }
        offset += len;
    }
    runs
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bold_chinese_text_uses_the_bold_face_and_not_a_thickened_one() {
        let text = "最近播放 NAS";
        let utf16: Vec<u16> = text.encode_utf16().collect();
        unsafe {
            let dwrite: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED).unwrap();
            for weight in [600, 700, 800] {
                // A Latin font, so that Windows picks the Chinese one, as beside the bundled Inter.
                let format = dwrite
                    .CreateTextFormat(
                        &HSTRING::from("Arial"),
                        None,
                        DWRITE_FONT_WEIGHT(weight),
                        DWRITE_FONT_STYLE_NORMAL,
                        DWRITE_FONT_STRETCH_NORMAL,
                        20.0,
                        &HSTRING::from("zh-CN"),
                    )
                    .unwrap();
                let layout = dwrite.CreateTextLayout(&utf16, &format, 400.0, 40.0).unwrap();
                keep_real_bold(&layout, text, "zh-CN");
                assert_eq!(drawn_bold(&layout, &han_ranges(text)), Some(true), "{weight}");
            }
        }
    }

    #[test]
    fn han_ranges_leave_latin_and_hangul_to_their_own_fonts() {
        let ranges = |text: &str| -> Vec<(u32, u32)> {
            han_ranges(text).iter().map(|r| (r.startPosition, r.length)).collect()
        };
        assert_eq!(ranges("Jay 周杰倫 – 晴天"), [(4, 3), (10, 2)]);
        assert_eq!(ranges("夜に駆ける、보관함"), [(0, 6)]);
        assert!(ranges("Library").is_empty());
    }

    #[test]
    fn ui_text_picks_glyph_shapes_for_its_language() {
        use ResolvedLang::{En, Ja, Ko, ZhCn, ZhTw};
        assert_eq!(ui_text_locale("Library", Ja), None);
        assert_eq!(ui_text_locale("資料庫", ZhTw), Some("zh-TW"));
        assert_eq!(ui_text_locale("資料庫", ZhCn), None);
        assert_eq!(ui_text_locale("最近追加した項目", Ja), Some("ja-JP"));
        assert_eq!(ui_text_locale("検索", Ja), Some("ja-JP"));
        // Simplified-only characters are missing from both fonts.
        assert_eq!(ui_text_locale("我爱你", Ja), None);
        assert_eq!(ui_text_locale("简单爱", ZhTw), None);
        // Japanese titles get the narrow kana of the Japanese font only in a Japanese interface.
        assert_eq!(ui_text_locale("夜に駆ける", Ja), Some("ja-JP"));
        for ui in [ZhCn, ZhTw, En, Ko] {
            assert_eq!(ui_text_locale("夜に駆ける", ui), None);
            assert_ne!(ui_text_locale("プロポーズ", ui), Some("ja-JP"));
        }
        assert_eq!(ui_text_locale("乔治・哈里森", ZhCn), None);
    }

    #[test]
    fn mixed_scripts_keep_language_ranges_without_claiming_embedded_latin() {
        assert_eq!(
            language_runs("夜空のSky", Some("ja"), &[]),
            vec![(0, 3, "ja".to_string())]
        );
        assert_eq!(
            language_runs("你好 Hello", Some("zh-Hans"), &[]),
            vec![(0, 2, "zh-hans".to_string())]
        );
        assert_eq!(
            language_runs("Їжа", Some("uk-UA"), &[]),
            vec![(0, 3, "uk-ua".to_string())]
        );
        assert_eq!(
            language_runs("И Hello", Some("ru"), &[]),
            vec![(0, 1, "ru".to_string())]
        );
        assert_eq!(
            language_runs("कला", None, &[]),
            vec![(0, 3, "hi".to_string())]
        );
    }

    #[test]
    fn inline_language_spans_override_parent_only_for_their_utf16_range() {
        assert_eq!(
            language_runs("夜😀青空", Some("ja"), &[(4, 1, "zh-Hant".to_string())]),
            vec![
                (0, 1, "ja".to_string()),
                (3, 1, "ja".to_string()),
                (4, 1, "zh-hant".to_string()),
            ]
        );
    }

    #[test]
    fn base_language_fallback_is_case_insensitive() {
        let style = LyricsFontStyle {
            language_fonts: vec![LanguageLyricsFont {
                language_tag: "ja".to_string(),
                font_path: "C:/fonts/japanese.ttf".to_string(),
                font_family: "Japanese Sans".to_string(),
            }],
            ..Default::default()
        };
        assert_eq!(
            style.language_font("ja-JP").unwrap().font_family,
            "Japanese Sans"
        );
    }
}
