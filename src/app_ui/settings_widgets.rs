use super::*;

/// Compile-time unique animation key for every iOS toggle switch in Settings.
/// Using a typed enum instead of raw integer literals makes cross-row `toggle_slide_anims`
/// key collisions (which cause switches to oscillate and pin the render loop at 100% FPS)
/// impossible by construction.
#[repr(u64)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(in crate::app_ui) enum SettingsToggleId {
    AudioSoundCheck = 101,
    AudioCrossfade = 102,
    AudioSmtcPublish = 103,
    AudioAmExclusive = 104,
    AudioAmExclusiveResample = 105,
    AudioGlobalHotkeys = 106,
    AudioLocalBitPerfect = 107,
    AudioGlobalHotkeySlot = 108,

    AppearanceReduceMotion = 203,
    AppearanceCustomBgGradient = 204,
    PlaybackProxy = 205,
    AppearanceLiquidGlassShadow = 206,
    AppearanceSidebarButtonsRecessed = 207,
    AppearanceSidebarFooterShowUserProfile = 211,
    AppearanceSidebarFooterCapsuleButton = 212,
    AppearancePlayerBarShowProgressTime = 213,
    AppearancePlayerBarVolumeExpanded = 214,
    AppearancePlayerBarToggleGlow = 215,
    AppearanceUseStarLikeIcon = 216,
    AppearanceTaskbarAlbumArtPreview = 217,
    AppearanceLiquidGlassScatter = 218,
    AppearanceSearchBarGlass = 208,
    AppearanceSearchBarRecessed = 209,
    AppearanceLiquidGlassButtonHover = 210,


    PerfPageCache = 301,
    UpdateProxy = 703,
    PerfAggressiveMemTrim = 302,
    PerfMonitorOverlay = 303,

    LyricsLimitUnfocusedFps = 401,
    LyricsImmersive = 402,
    LyricsLatinByWord = 404,
    LyricsAutoEmphasis = 405,
    LyricsFrontierWave = 406,
    LyricsEndHoldGlow = 407,
    LyricsBlurDownsample = 408,
    LyricsCjkShear = 409,
    LyricsLatinFloat = 410,
    LyricsHideTradTrans = 411,
    LyricsItalic = 412,
    LyricsDesktopOverlay = 413,
    LyricsDesktopLocked = 414,
    LyricsDesktopAboveTaskbar = 415,
    LyricsDesktopFloat = 416,
    LyricsDesktopGlow = 417,
    LyricsDesktopMultiVocal = 418,
    LyricsDesktopTranslation = 419,
    LyricsDesktopOutline = 420,
    LyricsAudioQualityBadge = 421,
    LyricsHiResIconGold = 422,
    LyricsQualityShowIcon = 423,
    LyricsQualityShowBorder = 424,
    LyricsAntialiasingEnabled = 425,
    LyricsBlossomMotion = 427,
    LyricsDisableBlur = 428,
    LyricsBlossomBaseGlow = 429,
    LyricsBackdropAudio = 430,
    LyricsBackdropVolumeNorm = 431,
    LyricsBackdropAutoScrim = 432,
    LyricsBackdropAutoBlur = 433,
    LyricsBackdropRetro = 434,
    LyricsBackdropReduceMotion = 435,
    LyricsBackdropPortraitScrim = 436,
    LyricsBackdropWireframe = 437,

    VisualLiveEqIcon = 501,
    VisualMotionArtwork = 502,

    WebAmDolbyBinaural = 601,

    UpdaterAutoCheck = 701,
    UpdaterAutoDownload = 702,

    BackendNetEaseScrobble = 801,
    BackendBiliPreferDolby = 802,
    BackendBiliSyncHistory = 803,
    BackendBiliVideoHwAccel = 804,
    BackendBiliSkip = 805,
    BackendBiliSkipAuto = 806,
    BackendBiliDanmakuBlocklist = 807,

    CompanionGateway = 901,

    LibraryDownloadEmbedTags = 1001,
    LibraryDownloadEmbedLyrics = 1002,
    LibraryDownloadExportLrc = 1003,
}

/// Where a row stands in its card.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app_ui) enum RowKind {
    First,
    Next,
    /// Only applies through the row above it: one step in, smaller, in the secondary colour.
    Dependent,
}

pub(in crate::app_ui) const SETTINGS_ROW_H: f32 = 50.0;
/// Row with a line of explanation under its label.
pub(in crate::app_ui) const SETTINGS_NOTE_ROW_H: f32 = 58.0;
pub(in crate::app_ui) const SETTINGS_DEPENDENT_ROW_H: f32 = 44.0;
const DEPENDENT_INDENT: f32 = 24.0;
const SWITCH_W: f32 = 48.0;
const SWITCH_H: f32 = 28.0;
const SWITCH_KNOB: f32 = 23.0;
/// How far the knob of a switch travels between off and on.
pub(in crate::app_ui) const SWITCH_TRAVEL: f32 = SWITCH_W - SWITCH_H;
/// Marks the keys of press animations, which share a map with the switches.
const PRESS_KEY: u64 = 1 << 63;

/// A control the pointer or the keyboard handles in its own way, as it was drawn last.
#[derive(Clone, Copy, Debug)]
pub(in crate::app_ui) enum DrawnControl {
    Switch { track: RectF, id: u64, on: bool },
    Segments { rect: RectF, selected: Option<usize>, count: usize },
    Slider { hit: RectF, bar: RectF, norm: f32, default: Option<f32> },
}

/// A switch whose knob is under the pointer.
#[derive(Clone, Copy, Debug)]
pub(in crate::app_ui) struct SwitchDrag {
    pub id: u64,
    pub on: bool,
    pub press_x: f32,
    pub pos: f32,
    pub moved: bool,
}

/// What the controls of the settings pages remember from one frame to the next.
#[derive(Default)]
pub(in crate::app_ui) struct SettingsControls {
    pub drawn: Vec<DrawnControl>,
    /// Where the button went down, while it is held.
    pub press_at: Option<(f32, f32)>,
    pub switch_drag: Option<SwitchDrag>,
}

/// Whether something `h` high at `y` is close enough to the visible part of a page to be drawn.
/// `f32::MAX` asks for the whole page, with what is scrolled out above.
pub(in crate::app_ui) fn near_view(y: f32, h: f32, view_h: f32) -> bool {
    view_h == f32::MAX || (y + h >= -60.0 && y <= view_h + 60.0)
}

const SEGMENT_PAD: f32 = 3.0;

/// Segment `i` of `n` in a segmented control.
pub(in crate::app_ui) fn segment_rect(rect: RectF, n: usize, i: usize) -> RectF {
    let w = ((rect.w - SEGMENT_PAD * 2.0) / n.max(1) as f32).max(12.0);
    RectF::new(
        rect.x + SEGMENT_PAD + i as f32 * w,
        rect.y + SEGMENT_PAD,
        w,
        (rect.h - SEGMENT_PAD * 2.0).max(16.0),
    )
}

/// The segment of `n` under `x`, the nearest one beside the ends.
pub(in crate::app_ui) fn segment_at(rect: RectF, n: usize, x: f32) -> usize {
    let w = segment_rect(rect, n, 0).w;
    (((x - rect.x - SEGMENT_PAD) / w).floor().max(0.0) as usize).min(n.saturating_sub(1))
}

/// Where on its track a slider has its default value, if it has one.
fn slider_default(action: &UiAction) -> Option<f32> {
    thread_local! {
        static DEFAULTS: AppSettings = AppSettings::default();
    }
    let span = |v: f32, lo: f32, hi: f32| ((v - lo) / (hi - lo).max(0.01)).clamp(0.0, 1.0);
    DEFAULTS.with(|d| {
        Some(match action {
            UiAction::ScrubWindowCornerRadius(_) => span(d.window_corner_radius, 0.0, 28.0),
            UiAction::ScrubAnimationSpeed(_) => span(d.animation_speed, 0.5, 2.0),
            UiAction::ScrubLiquidGlassRefraction(_) => span(d.liquid_glass_refraction, 0.0, 1.8),
            UiAction::ScrubLiquidGlassDispersion(_) => span(d.liquid_glass_dispersion, 0.0, 2.0),
            UiAction::ScrubLiquidGlassOpacity(_) => span(
                d.liquid_glass_opacity,
                crate::liquid_glass_gpu::MIN_LIQUID_GLASS_OPACITY,
                crate::liquid_glass_gpu::MAX_LIQUID_GLASS_OPACITY,
            ),
            UiAction::ScrubLiquidGlassBlur(_) => span(
                d.liquid_glass_blur,
                crate::liquid_glass_gpu::MIN_LIQUID_GLASS_BLUR,
                crate::liquid_glass_gpu::MAX_LIQUID_GLASS_BLUR,
            ),
            UiAction::ScrubFrostedGlassOpacity(_) => span(
                d.frosted_glass_opacity,
                d2d_renderer::MIN_FROSTED_GLASS_OPACITY,
                d2d_renderer::MAX_FROSTED_GLASS_OPACITY,
            ),
            UiAction::ScrubFrostedGlassResolution(_) => span(
                d.frosted_glass_resolution,
                d2d_renderer::MIN_FROSTED_GLASS_RESOLUTION,
                d2d_renderer::MAX_FROSTED_GLASS_RESOLUTION,
            ),
            UiAction::ScrubCustomBgDim(_) => span(d.custom_bg_dim, 0.0, 0.85),
            UiAction::ScrubCustomBgBlur(_) => span(d.custom_bg_blur, 0.0, 24.0),
            UiAction::ScrubCustomBgScale(_) => span(
                d.custom_bg_scale,
                crate::custom_bg::CUSTOM_BG_SCALE_MIN,
                crate::custom_bg::CUSTOM_BG_SCALE_MAX,
            ),
            UiAction::ScrubCustomBgOffsetX(_) => span(
                d.custom_bg_offset_x,
                -crate::custom_bg::CUSTOM_BG_OFFSET_MAX,
                crate::custom_bg::CUSTOM_BG_OFFSET_MAX,
            ),
            UiAction::ScrubCustomBgOffsetY(_) => span(
                d.custom_bg_offset_y,
                -crate::custom_bg::CUSTOM_BG_OFFSET_MAX,
                crate::custom_bg::CUSTOM_BG_OFFSET_MAX,
            ),
            UiAction::ScrubSidebarTransparency(_) => span(d.sidebar_transparency, 0.0, 1.0),
            UiAction::ScrubDesktopLyricsOpacity(_) => span(
                d.desktop_lyrics_opacity,
                crate::desktop_lyrics::OPACITY_MIN,
                crate::desktop_lyrics::OPACITY_MAX,
            ),
            UiAction::ScrubDesktopLyricsGlowIntensity(_) => {
                span(d.desktop_lyrics_glow_intensity, 0.0, 1.0)
            }
            UiAction::ScrubLyricsBlossomGlowBoost(_) => span(
                d.lyrics_blossom_glow_boost,
                crate::lyrics_blossom::BLOSSOM_GLOW_BOOST_MIN,
                crate::lyrics_blossom::BLOSSOM_GLOW_BOOST_MAX,
            ),
            UiAction::ScrubLyricsBackdropSensitivity(_) => span(
                d.lyrics_backdrop.sensitivity,
                crate::lyrics_backdrop_gpu::SENSITIVITY_MIN,
                crate::lyrics_backdrop_gpu::SENSITIVITY_MAX,
            ),
            UiAction::ScrubLyricsBackdropSpeed(_) => span(
                d.lyrics_backdrop.speed_mul,
                crate::lyrics_backdrop_gpu::SPEED_MUL_MIN,
                crate::lyrics_backdrop_gpu::SPEED_MUL_MAX,
            ),
            UiAction::ScrubLyricsBackdropSaturation(_) => span(
                d.lyrics_backdrop.base_saturation,
                crate::lyrics_backdrop_gpu::BASE_SAT_MIN,
                crate::lyrics_backdrop_gpu::BASE_SAT_MAX,
            ),
            UiAction::ScrubLyricsBackdropManualScrim(_) => span(
                d.lyrics_backdrop.manual_scrim,
                crate::lyrics_backdrop_gpu::MANUAL_SCRIM_MIN,
                crate::lyrics_backdrop_gpu::MANUAL_SCRIM_MAX,
            ),
            UiAction::ScrubLyricsBackdropManualBlur(_) => span(
                d.lyrics_backdrop.manual_blur,
                crate::lyrics_backdrop_gpu::MANUAL_BLUR_MIN,
                crate::lyrics_backdrop_gpu::MANUAL_BLUR_MAX,
            ),
            UiAction::ScrubLyricsFontScale(_) => span(
                d.lyrics_font_style.lyrics_font_scale,
                d2d_renderer::LYRICS_FONT_SCALE_MIN,
                d2d_renderer::LYRICS_FONT_SCALE_MAX,
            ),
            _ => return None,
        })
    })
}

/// The same slider on every draw, wherever its page is scrolled to.
fn slider_key(action: &UiAction) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    std::mem::discriminant(action).hash(&mut h);
    match action {
        UiAction::ScrubThemeColorChannel(target, channel, _) => {
            std::mem::discriminant(target).hash(&mut h);
            std::mem::discriminant(channel).hash(&mut h);
        }
        UiAction::PluginScrubSlider { id, key, .. } => (id, key).hash(&mut h),
        _ => {}
    }
    h.finish()
}

/// The white knob of a switch or a slider.
fn paint_knob(r: &mut D2DRenderer, knob: RectF, alpha: f32) {
    let light = Theme::is_light();
    for (dy, grow, ink) in [(0.6, 0.8, 0.9), (1.6, 0.4, 1.0)] {
        r.fill_rounded_rect(
            RectF::new(knob.x - grow, knob.y - grow + dy, knob.w + grow * 2.0, knob.h + grow * 2.0),
            knob.h * 0.5 + grow,
            Color::rgba(0, 0, 0, if light { 0.07 } else { 0.18 } * ink * alpha),
        );
    }
    r.fill_rounded_rect(knob, knob.h * 0.5, Color::rgba(255, 255, 255, alpha));
    if light {
        r.stroke_rounded_rect_inset(knob, knob.h * 0.5, Color::rgba(0, 0, 0, 0.07 * alpha), 0.8);
    }
}

/// A switch at `pos` between off (0) and on (1). Held, its knob is longer.
pub(in crate::app_ui) fn paint_switch(
    r: &mut D2DRenderer,
    track: RectF,
    pos: f32,
    held: f32,
    hover: f32,
    enabled: bool,
) {
    let off = if Theme::is_light() {
        Color::rgba(120, 120, 128, 0.22 + 0.08 * hover)
    } else {
        Color::rgba(124, 124, 134, 0.36 + 0.08 * hover)
    };
    let alpha = if enabled { 1.0 } else { 0.44 };
    let col = off.lerp(Color::rgb(52, 199, 89), pos);
    r.fill_rounded_rect(track, track.h * 0.5, col.with_alpha(col.a * alpha));
    let inset = (track.h - SWITCH_KNOB) * 0.5;
    let w = SWITCH_KNOB + 5.0 * held;
    let x = track.x + inset + pos * (track.w - inset * 2.0 - w);
    let knob = RectF::new(x, track.y + inset, w, SWITCH_KNOB);
    paint_knob(r, knob, if enabled { 1.0 } else { 0.72 });
}

#[cfg(test)]
thread_local! {
    pub(in crate::app_ui) static DRAWN_ROWS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

impl AppUi {
    /// Header (if any) and background of a settings card. Returns the top of its first row.
    pub(in crate::app_ui) fn draw_settings_card(
        r: &mut D2DRenderer,
        cx: f32,
        y: f32,
        cw: f32,
        header: &str,
        h: f32,
    ) -> f32 {
        let top = if header.is_empty() {
            y
        } else {
            Self::draw_ipad_section_header(r, cx, y, cw, header)
        };
        Self::draw_ipad_card_box(r, RectF::new(cx, top, cw, h), h <= SETTINGS_ROW_H);
        top
    }

    /// Divider and label shared by every settings row. Returns the left edge of the label.
    pub(in crate::app_ui) fn draw_settings_row(
        r: &mut D2DRenderer,
        row: RectF,
        kind: RowKind,
        title: &str,
    ) -> f32 {
        Self::draw_settings_row_text(r, row, kind, title, "", row.right() - 18.0)
    }

    /// As `draw_settings_row`, with a line of explanation and the right edge of both texts.
    pub(in crate::app_ui) fn draw_settings_row_text(
        r: &mut D2DRenderer,
        row: RectF,
        kind: RowKind,
        title: &str,
        note: &str,
        right: f32,
    ) -> f32 {
        #[cfg(test)]
        DRAWN_ROWS.with(|n| n.set(n.get() + 1));
        let dependent = kind == RowKind::Dependent;
        let indent = if dependent { DEPENDENT_INDENT } else { 0.0 };
        if kind != RowKind::First {
            Self::draw_ipad_divider(r, row.x + indent, row.w - indent, row.y);
        }
        Self::draw_settings_row_labels(r, row, dependent, title, note, right)
    }

    /// Label of a row and its explanation, which takes two lines where one is not enough.
    fn draw_settings_row_labels(
        r: &mut D2DRenderer,
        row: RectF,
        dependent: bool,
        title: &str,
        note: &str,
        right: f32,
    ) -> f32 {
        let x = row.x + 18.0 + if dependent { DEPENDENT_INDENT } else { 0.0 };
        let w = (right - x).max(60.0);
        let (title, note) = (i18n::ui_label(title), i18n::ui_label(note));
        let two_lines = row.h >= 54.0 && Self::fitting_size(r, &note, 11.6, 400, w, 10.8) <= 10.8;
        let note_h = match (note.is_empty(), two_lines) {
            (true, _) => 0.0,
            (false, false) => 18.0,
            (false, true) => 31.0,
        };
        let title_r = if note.is_empty() {
            RectF::new(x, row.y, w, row.h)
        } else {
            RectF::new(x, row.center_y() - (21.0 + note_h) * 0.5, w, 20.0)
        };
        let size = if dependent { 13.0 } else { 14.5 };
        let title_size = Self::fitting_size(r, &title, size, 400, w, 11.5);
        r.draw_text(
            &title,
            title_r,
            title_size,
            400,
            if dependent {
                Theme::text_secondary()
            } else {
                Theme::text_primary()
            },
            TextAlign::Left,
            true,
            false,
        );
        if !note.is_empty() {
            let note_size = if two_lines {
                11.4
            } else {
                Self::fitting_size(r, &note, 11.6, 400, w, 10.0)
            };
            r.draw_text(
                &note,
                RectF::new(x, title_r.bottom() + 1.0, w, note_h),
                note_size,
                400,
                Self::settings_note_color(),
                TextAlign::Left,
                true,
                two_lines,
            );
        }
        x
    }

    /// Whether the pointer is over a control, and whether the button went down on it and is held.
    pub(in crate::app_ui) fn settings_pointer(&self, rect: RectF) -> (bool, bool) {
        let (x, y) = self.mouse_pos;
        let over =
            y >= self.settings_top_guard_y() && rect.contains(x, y) && self.active_drag.is_none();
        let held = over
            && self.mouse_down
            && self.settings_controls.press_at.is_none_or(|(x, y)| rect.contains(x, y));
        (over, held)
    }

    /// 0 to 1 while a control is held down, and back once it is let go.
    pub(in crate::app_ui) fn settings_press_amount(&mut self, key: u64, held: bool) -> f32 {
        let key = key | PRESS_KEY;
        let target = if held { 1.0f32 } else { 0.0 };
        let mut next = self.toggle_slide_anims.get(&key).copied().unwrap_or(0.0);
        let pace = if held { pace::PRESS } else { pace::CONTROL };
        if self.settings.reduce_motion {
            self.toggle_speeds.stop(&key);
            next = target;
        }
        if !self.toggle_speeds.glide(&key, &mut next, target, self.frame_dt, pace, 0.01) {
            if held {
                self.toggle_slide_anims.insert(key, target);
            } else {
                self.toggle_slide_anims.remove(&key);
            }
            return target;
        }
        self.has_settling_toggle = true;
        self.toggle_slide_anims.insert(key, next);
        next
    }

    /// Drops the presses of controls that went away while they were held.
    pub(in crate::app_ui) fn forget_settings_presses(&mut self) {
        self.toggle_slide_anims.retain(|key, _| key & PRESS_KEY == 0);
    }

    /// Identifies a control on a scrolled page for its hover and press animations.
    pub(in crate::app_ui) fn settings_place_key(&self, ns: &str, id: &str, rect: RectF) -> u64 {
        fnv1a_hover_key(ns, id)
            ^ (((rect.x.round() as i32 as u64) & 0xFFFF) << 16)
            ^ (((rect.y + self.scroll_y).round() as i32 as u64) & 0xFFFF)
    }

    /// Highlight of a row that is one large control. Returns how far it is lit by the pointer.
    pub(in crate::app_ui) fn draw_settings_row_highlight(
        &mut self,
        r: &mut D2DRenderer,
        row: RectF,
    ) -> f32 {
        let (over, held) = self.settings_pointer(row);
        let key = self.settings_place_key("settings_row", "", row);
        let hover = self.eval_hover_alpha(key, over);
        let held = self.settings_press_amount(key, held);
        let fill = Theme::row_hover();
        let alpha = fill.a * (hover + 0.9 * held);
        if alpha > 0.002 {
            r.fill_rounded_rect(row.inset(4.0, 4.0), 12.0, fill.with_alpha(alpha));
        }
        hover
    }

    /// The box of a text field: lit under the pointer, ringed in the accent colour while in use.
    pub(in crate::app_ui) fn draw_settings_field_box(
        &mut self,
        r: &mut D2DRenderer,
        rect: RectF,
        focused: bool,
    ) {
        let over = !focused && self.settings_pointer(rect).0;
        let key = self.settings_place_key("settings_field", "", rect);
        let hover = self.eval_hover_alpha(key, over);
        let radius = 9.0f32.min(rect.h * 0.5);
        let fill = if Theme::is_light() {
            Color::rgba(118, 118, 128, 0.10 + 0.05 * hover)
        } else {
            Color::rgba(255, 255, 255, 0.065 + 0.035 * hover)
        };
        r.fill_rounded_rect(rect, radius, fill);
        if focused {
            let accent = Theme::accent();
            r.stroke_rounded_rect(rect.inset(-1.0, -1.0), radius + 1.0, accent.with_alpha(0.24), 3.0);
            r.stroke_rounded_rect_inset(rect, radius, accent.with_alpha(0.90), 1.4);
        } else {
            r.stroke_rounded_rect_inset(rect, radius, Theme::ink(0.09 + 0.07 * hover), 1.0);
        }
    }

    /// The font size at which `text` fits into `max_w`, not below `min`.
    pub(in crate::app_ui) fn fitting_size(
        r: &mut D2DRenderer,
        text: &str,
        size: f32,
        weight: u16,
        max_w: f32,
        min: f32,
    ) -> f32 {
        let w = r.measure_single_line_text_width(text, size, weight);
        if w <= max_w {
            size
        } else {
            (size * max_w / w * 10.0).floor().max(min * 10.0) / 10.0
        }
    }

    /// Explanations and states inside the cards.
    pub(in crate::app_ui) fn settings_note_color() -> Color {
        if Theme::is_light() {
            Theme::text_secondary()
        } else {
            Color::rgba(255, 255, 255, 0.50)
        }
    }

    pub(in crate::app_ui) fn settings_row_label_right(r: &mut D2DRenderer, x: f32, kind: RowKind, title: &str) -> f32 {
        let size = if kind == RowKind::Dependent { 13.0 } else { 14.5 };
        x + r.measure_single_line_text_width(&i18n::ui_label(title), size, 400)
    }

    #[allow(clippy::too_many_arguments)]
    pub(in crate::app_ui) fn draw_settings_toggle_row(
        &mut self,
        r: &mut D2DRenderer,
        row: RectF,
        kind: RowKind,
        toggle_id: SettingsToggleId,
        title: &str,
        note: &str,
        is_on: bool,
        action: UiAction,
    ) {
        Self::draw_settings_row(r, row, kind, "");
        let hover = self.draw_settings_row_highlight(r, row);
        let dependent = kind == RowKind::Dependent;
        Self::draw_settings_row_labels(r, row, dependent, title, note, row.right() - 78.0);
        self.draw_ipad_switch(r, row, toggle_id, is_on, hover);
        self.hit_regions.push(HitRegion { rect: row, action });
    }

    /// Row that opens a second-level page, with its current state in grey.
    pub(in crate::app_ui) fn draw_settings_entry_row(
        &mut self,
        r: &mut D2DRenderer,
        row: RectF,
        kind: RowKind,
        page: settings_nav::SettingsDetailPage,
        state: &str,
    ) {
        Self::draw_settings_row(r, row, kind, "");
        self.draw_ipad_value_row(
            r,
            row,
            &page.title_text(),
            &i18n::ui_label(state),
            Some(SfIcon::ChevronRight),
            Some(UiAction::OpenSettingsDetail(page)),
        );
    }

    /// Label with a right-aligned segmented control of at most `want_w`.
    pub(in crate::app_ui) fn draw_settings_segmented_row<const N: usize>(
        &mut self,
        r: &mut D2DRenderer,
        row: RectF,
        kind: RowKind,
        title: &str,
        want_w: f32,
        items: [(&str, bool, UiAction); N],
    ) {
        let x = Self::draw_settings_row(r, row, kind, title);
        let left = Self::settings_row_label_right(r, x, kind, title) + 16.0;
        let right = row.right() - 18.0;
        let w = want_w.min(right - left).max(N as f32 * 34.0);
        let widest = items
            .iter()
            .map(|(label, ..)| r.measure_single_line_text_width(&i18n::ui_label(label), 12.0, 600))
            .fold(1.0f32, f32::max);
        let room = (w - 6.0) / N as f32 - 10.0;
        let size = (12.0 * room / widest).clamp(9.5, 12.0);
        self.draw_ipad_segmented(
            r,
            RectF::new(right - w, row.center_y() - 16.0, w, 32.0),
            items,
            size,
            false,
        );
    }

    /// Label, slider and value on one line, the value between step buttons if there are any.
    #[allow(clippy::too_many_arguments)]
    pub(in crate::app_ui) fn draw_settings_slider_row(
        &mut self,
        r: &mut D2DRenderer,
        row: RectF,
        kind: RowKind,
        title: &str,
        value: &str,
        norm: f32,
        dragging: bool,
        steps: Option<(UiAction, UiAction)>,
        action: fn(RectF) -> UiAction,
    ) {
        let mut right = row.right() - 18.0;
        let val_w_est = if steps.is_some() { 106.0 } else { 54.0 };
        let slider_right = right - val_w_est;
        let left = (row.x + row.w * 0.42).min(slider_right - 94.0);
        Self::draw_settings_row_text(r, row, kind, title, "", left - 12.0);
        if let Some((down, up)) = steps {
            let mid = row.center_y();
            let inc = RectF::new(right - 26.0, mid - 13.0, 26.0, 26.0);
            let val = RectF::new(inc.x - 52.0, row.y, 50.0, row.h);
            let dec = RectF::new(val.x - 28.0, mid - 13.0, 26.0, 26.0);
            self.draw_ipad_pill_btn(r, dec, "\u{2212}", None, false, Some(down));
            self.draw_ipad_pill_btn(r, inc, "+", None, false, Some(up));
            r.draw_mono_text(value, val, 12.6, 500, Theme::text_secondary(), TextAlign::Center, true);
            right = dec.x;
        } else {
            let val = RectF::new(right - 54.0, row.y, 54.0, row.h);
            r.draw_mono_text(value, val, 12.6, 500, Theme::text_secondary(), TextAlign::Right, true);
            right = val.x;
        }
        let bar = RectF::new(left, row.center_y() - 2.0, right - 14.0 - left, 4.0);
        let hit = RectF::new(bar.x - 8.0, row.y + 6.0, bar.w + 16.0, row.h - 12.0);
        self.draw_ipad_slider(r, bar, hit, norm, dragging, action(bar));
    }

    /// Row whose controls are text buttons at its right end, given in reading order.
    pub(in crate::app_ui) fn draw_settings_button_row<const N: usize>(
        &mut self,
        r: &mut D2DRenderer,
        row: RectF,
        kind: RowKind,
        title: &str,
        note: &str,
        buttons: [(&str, Option<UiAction>); N],
    ) {
        let mut right = row.right() - 18.0;
        for (label, action) in buttons.into_iter().rev() {
            let w = Self::settings_button_width(r, label);
            let rect = RectF::new(right - w, row.center_y() - 14.0, w, 28.0);
            let destructive = matches!(action, Some(UiAction::AskBefore(_)));
            self.draw_ipad_pill_btn(r, rect, label, None, destructive, action);
            right = rect.x - 8.0;
        }
        Self::draw_settings_row_text(r, row, kind, title, note, right - 6.0);
    }

    pub(in crate::app_ui) fn settings_button_width(r: &mut D2DRenderer, label: &str) -> f32 {
        (r.measure_single_line_text_width(&i18n::ui_label(label), 12.0, 600).ceil() + 26.0)
            .max(54.0)
    }

    // ========================================================================
    // Settings Page (Authentic Dark iPadOS 26 Inset-Grouped UI + Live Liquid Glass Chrome)
    // ========================================================================
    pub(in crate::app_ui) fn draw_ipad_section_header(
        r: &mut D2DRenderer,
        cx: f32,
        y: f32,
        cw: f32,
        title: &str,
    ) -> f32 {
        let tr = RectF::new(cx + 18.0, y, cw - 36.0, 20.0);
        let is_light = Theme::is_light();
        if !is_light {
            r.draw_text(
                &i18n::ui_label(title),
                RectF::new(tr.x, tr.y + 1.0, tr.w, tr.h),
                12.5,
                600,
                Color::rgba(0, 0, 0, 0.42),
                TextAlign::Left,
                true,
                false,
            );
        }
        r.draw_text(
            &i18n::ui_label(title),
            tr,
            12.5,
            600,
            if is_light {
                Theme::text_secondary()
            } else {
                Color::rgba(255, 255, 255, 0.72)
            },
            TextAlign::Left,
            true,
            false,
        );
        y + 27.0
    }

    /// Height for `draw_ipad_section_footer` that holds the whole text.
    pub(in crate::app_ui) fn settings_footer_height(r: &mut D2DRenderer, text: &str, cw: f32) -> f32 {
        let w = r.measure_single_line_text_width(&i18n::ui_label(text), 11.8, 400);
        // Lines break at words, so they do not fill the width.
        if w <= cw - 36.0 {
            20.0
        } else {
            4.0 + 16.0 * (w * 1.08 / (cw - 36.0)).ceil()
        }
    }

    pub(in crate::app_ui) fn draw_ipad_section_footer(
        r: &mut D2DRenderer,
        cx: f32,
        y: f32,
        cw: f32,
        text: &str,
        box_h: f32,
    ) -> f32 {
        let tr = RectF::new(cx + 18.0, y + 6.0, cw - 36.0, box_h);
        let is_light = Theme::is_light();
        if !is_light {
            r.draw_text(
                &i18n::ui_label(text),
                RectF::new(tr.x, tr.y + 1.0, tr.w, tr.h),
                11.8,
                400,
                Color::rgba(0, 0, 0, 0.38),
                TextAlign::Left,
                false,
                true,
            );
        }
        r.draw_text(
            &i18n::ui_label(text),
            tr,
            11.8,
            400,
            if is_light {
                Theme::text_muted()
            } else {
                Color::rgba(255, 255, 255, 0.64)
            },
            TextAlign::Left,
            false,
            true,
        );
        y + 6.0 + box_h + 14.0
    }

    pub(in crate::app_ui) fn draw_ipad_card_box(r: &mut D2DRenderer, rect: RectF, single_row: bool) {
        let rad = if single_row { 18.0 } else { 16.0 };
        if Theme::is_light() && r.surface_style() != UiSurfaceStyle::FrostedGlass {
            r.draw_light_ambient_shadow(rect, rad, 0.0, 0.0, 0.72);
        }
        r.fill_rounded_rect(rect, rad, Theme::card_surface());
        r.stroke_rounded_rect_inset(rect, rad, Theme::card_border(), 1.0);
    }

    pub(in crate::app_ui) fn draw_ipad_divider(r: &mut D2DRenderer, cx: f32, cw: f32, div_y: f32) {
        r.draw_line(
            cx + 18.0,
            div_y,
            // The stroke has a round cap: stop before the 1 px card border so it does not poke out.
            cx + cw - 1.5,
            div_y,
            Theme::ink(0.085),
            1.0,
        );
    }

    #[inline]
    pub(in crate::app_ui) fn settings_top_guard_y(&self) -> f32 {
        if self.settings_window_view {
            if self.settings_nav.active_detail == Some(settings_nav::SettingsDetailPage::Plugins) {
                94.0
            } else {
                64.0
            }
        } else if self.route == PageRoute::Settings {
            self.settings_nav.top_guard_bottom()
        } else {
            TOP_BAR_GUARD_H
        }
    }

    pub(in crate::app_ui) fn draw_ipad_pill_btn(
        &mut self,
        r: &mut D2DRenderer,
        rect: RectF,
        label: &str,
        accent_opt: Option<Color>,
        destructive: bool,
        action: Option<UiAction>,
    ) {
        let enabled = action.is_some();
        // A small button still answers to clicks right beside it.
        let grow = ((28.0 - rect.w.min(rect.h)) * 0.5).clamp(0.0, 3.0);
        let hit = rect.inset(-grow, -grow);
        let (over, held) = if enabled { self.settings_pointer(hit) } else { (false, false) };
        let key = self.settings_place_key("ipad_pill", label, rect);
        let hover = self.eval_hover_alpha(key, over);
        let held = self.settings_press_amount(key, held);
        let level = |rest: f32, over: f32, down: f32| {
            let v = rest + (over - rest) * hover;
            v + (down - v) * held
        };
        let (bg, fg, weight) = if let Some(acc) = accent_opt {
            // WCAG 2.1 AA luminance-aware foreground (>= 4.5:1 on bright accents like Teal #14B8A6 / Green #1ED760)
            let fg = if acc.relative_luminance() > 0.34 {
                Theme::HERO_PLAY_FG
            } else {
                Color::rgb(255, 255, 255)
            };
            (acc.with_alpha(level(0.88, 0.98, 0.74)), fg, 600)
        } else if destructive {
            let a = level(0.12, 0.20, 0.28);
            if Theme::is_light() {
                (Color::rgba(255, 59, 48, a), Color::rgb(215, 0, 21), 500)
            } else {
                (Color::rgba(255, 69, 58, a + 0.01), Color::rgb(255, 92, 82), 500)
            }
        } else if Theme::is_light() {
            (Color::rgba(118, 118, 128, level(0.14, 0.20, 0.30)), Theme::text_primary(), 500)
        } else {
            (Color::rgba(255, 255, 255, level(0.09, 0.15, 0.22)), Theme::text_primary(), 500)
        };
        let (bg, fg) = if enabled {
            (bg, fg)
        } else {
            (bg.with_alpha(bg.a * 0.6), Theme::text_muted())
        };
        // Fast borderless native pill inside Settings (zero scroll-key `glass_anim_states` thrash
        // and zero spurious Light Mode dark outlines).
        let pill_r = if self.settings_window_view { rect.h.min(34.0) * 0.5 } else { 8.5 };
        r.fill_rounded_rect(rect, pill_r, bg);
        let label = i18n::ui_label(label);
        let size = Self::fitting_size(r, &label, 12.0, 600, rect.w - 10.0, 9.5);
        r.draw_text(
            &label,
            rect.inset(4.0, 0.0),
            size,
            weight,
            fg,
            TextAlign::Center,
            true,
            false,
        );
        if let Some(action) = action {
            self.hit_regions.push(HitRegion { rect: hit, action });
        }
    }

    pub(in crate::app_ui) fn draw_ipad_segmented<const N: usize>(
        &mut self,
        r: &mut D2DRenderer,
        rect: RectF,
        items: [(&str, bool, UiAction); N],
        font_size: f32,
        mono: bool,
    ) {
        let with_icons = items.map(|(lbl, sel, act)| (None, lbl, sel, act));
        self.draw_ipad_segmented_icons(r, rect, with_icons, font_size, mono);
    }

    /// Unified Reference Image 1 full-capsule pill segmented control with sliding active thumb,
    /// zero vertical dividers, smooth hover tint, and optional per-segment `SfIcon` glyphs.
    pub(in crate::app_ui) fn draw_ipad_segmented_icons<const N: usize>(
        &mut self,
        r: &mut D2DRenderer,
        rect: RectF,
        items: [(Option<SfIcon>, &str, bool, UiAction); N],
        font_size: f32,
        mono: bool,
    ) {
        use std::collections::hash_map::DefaultHasher;
        use std::hash::{Hash, Hasher};

        let is_light = Theme::is_light();
        // Guarantee comfortable 34..38 DIP capsule hit height (Apple HIG segmented control touch/click target)
        let norm_h = rect.h.max(34.0);
        let rect = RectF::new(rect.x, rect.center_y() - norm_h * 0.5, rect.w, norm_h);
        let outer_rad = rect.h * 0.5;
        let track_fill = if is_light {
            Color::rgba(238, 242, 247, 0.92)
        } else {
            Color::rgba(255, 255, 255, 0.08)
        };
        r.fill_rounded_rect(rect, outer_rad, track_fill);
        if !is_light {
            r.stroke_rounded_rect_inset(rect, outer_rad, Color::rgba(255, 255, 255, 0.12), 1.0);
        }

        if N == 0 {
            return;
        }

        let RectF { w: seg_w, h: seg_h, .. } = segment_rect(rect, N, 0);
        let font_size = items.iter().fold(font_size, |size, (_, lbl, ..)| {
            Self::fitting_size(r, &i18n::ui_label(lbl), size, 600, seg_w - 6.0, 8.8)
        });
        let pill_rad = seg_h * 0.5;

        let mut sel_idx: Option<usize> = None;
        let mut ctrl_hasher = DefaultHasher::new();
        N.hash(&mut ctrl_hasher);
        std::mem::discriminant(&items[0].3).hash(&mut ctrl_hasher);
        for (i, &(ic, lbl, sel, _)) in items.iter().enumerate() {
            lbl.hash(&mut ctrl_hasher);
            ic.is_some().hash(&mut ctrl_hasher);
            if sel {
                sel_idx = Some(i);
            }
        }
        let seg_ctrl_key = ctrl_hasher.finish();
        if self.settings_window_view {
            self.settings_controls.drawn.push(DrawnControl::Segments {
                rect,
                selected: sel_idx,
                count: N,
            });
        }
        // Held on the thumb, it goes along with the pointer from segment to segment.
        let (_, held) = self.settings_pointer(rect);
        let press_idx = self
            .settings_controls
            .press_at
            .filter(|_| held)
            .map(|(x, _)| segment_at(rect, N, x));
        let thumb_held = press_idx.is_some() && press_idx == sel_idx;
        if thumb_held {
            sel_idx = Some(segment_at(rect, N, self.mouse_pos.0));
        }

        // Pass 1: Evaluate hover state & paint soft pill hover tint on inactive segments
        let mut hov_alphas = [0.0f32; N];
        for (i, alpha) in hov_alphas.iter_mut().enumerate() {
            let sr = segment_rect(rect, N, i);
            let sel = sel_idx == Some(i);
            let (hov, held) = self.settings_pointer(sr);
            let seg_key = seg_ctrl_key.rotate_left((i as u32) * 5 + 3) ^ ((i as u64) + 1);
            *alpha = self.eval_hover_alpha(seg_key, !sel && hov);
            let held = self.settings_press_amount(seg_key, !sel && held);
            let ink = *alpha + 0.8 * held;
            if !sel && ink > 0.005 {
                let hover_fill = if is_light {
                    Color::rgba(15, 23, 42, 0.055 * ink)
                } else {
                    Color::rgba(255, 255, 255, 0.065 * ink)
                };
                r.fill_rounded_rect(sr, pill_rad, hover_fill);
            }
        }

        // Pass 2: Sliding full-capsule active thumb (instant under reduce_motion)
        if let Some(idx) = sel_idx {
            let target = idx as f32;
            let entry = self.seg_slide_anims.entry(seg_ctrl_key).or_insert(target);
            if self.settings.reduce_motion {
                *entry = target;
                self.seg_speeds.stop(&seg_ctrl_key);
            }
            self.has_settling_toggle |= self.seg_speeds.glide(
                &seg_ctrl_key,
                entry,
                target,
                self.frame_dt,
                pace::CONTROL,
                0.004,
            );
            let anim_pos = *entry;
            let clamped_pos = anim_pos.clamp(0.0, (N.saturating_sub(1)) as f32);
            let held = self.settings_press_amount(seg_ctrl_key, thumb_held);
            let thumb = RectF::new(
                rect.x + SEGMENT_PAD + clamped_pos * seg_w,
                rect.y + SEGMENT_PAD,
                seg_w,
                seg_h,
            )
            .inset(1.6 * held, 1.2 * held);
            if is_light {
                if self.surface_style() != UiSurfaceStyle::FrostedGlass {
                    r.fill_rounded_rect(
                        RectF::new(thumb.x, thumb.y + 1.2, thumb.w, thumb.h),
                        pill_rad,
                        Color::rgba(15, 23, 42, 0.055),
                    );
                    r.fill_rounded_rect(
                        RectF::new(thumb.x, thumb.y + 0.5, thumb.w, thumb.h),
                        pill_rad,
                        Color::rgba(15, 23, 42, 0.03),
                    );
                }
                r.fill_rounded_rect(thumb, pill_rad, Color::rgb(255, 255, 255));
            } else {
                r.fill_rounded_rect(thumb, pill_rad, Color::rgba(255, 255, 255, 0.18));
                r.stroke_rounded_rect_inset(thumb, pill_rad, Color::rgba(255, 255, 255, 0.22), 1.0);
            }
        } else {
            self.seg_slide_anims.remove(&seg_ctrl_key);
        }

        // Pass 3: Crisp segment icons + labels + hit regions
        let active_fg = if is_light {
            Color::rgb(15, 23, 42)
        } else {
            Color::rgb(255, 255, 255)
        };
        let inactive_fg = if is_light {
            Color::rgb(82, 96, 116)
        } else {
            Color::rgba(255, 255, 255, 0.68)
        };

        for (i, (icon_opt, lbl, _, act)) in items.into_iter().enumerate() {
            let lbl_tr = i18n::ui_label(lbl);
            let lbl: &str = &lbl_tr;
            let sr = segment_rect(rect, N, i);
            let sel = sel_idx == Some(i);
            let hov_t = hov_alphas[i];
            let fg = if sel {
                active_fg
            } else {
                inactive_fg.lerp(active_fg, hov_t)
            };
            let weight = if sel { 600 } else { 500 };

            if let Some(icon) = icon_opt {
                let text_w = r.measure_single_line_text_width(lbl, font_size, weight);
                let icon_sz = (font_size + 1.8).clamp(12.5, 15.0);
                let gap = 5.5f32;
                let cluster_w = icon_sz + gap + text_w;
                if cluster_w + 10.0 <= sr.w {
                    let start_x = sr.center_x() - cluster_w * 0.5;
                    r.draw_icon(
                        icon,
                        RectF::new(start_x, sr.center_y() - icon_sz * 0.5, icon_sz, icon_sz),
                        fg,
                    );
                    let tx = start_x + icon_sz + gap;
                    let tw = (sr.right() - 4.0 - tx).max(12.0);
                    if mono {
                        r.draw_mono_text(
                            lbl,
                            RectF::new(tx, sr.y, tw, sr.h),
                            font_size,
                            weight,
                            fg,
                            TextAlign::Left,
                            true,
                        );
                    } else {
                        r.draw_text(
                            &i18n::ui_label(lbl),
                            RectF::new(tx, sr.y, tw, sr.h),
                            font_size,
                            weight,
                            fg,
                            TextAlign::Left,
                            true,
                            false,
                        );
                    }
                } else if mono {
                    r.draw_mono_text(
                        lbl,
                        sr.inset(3.0, 0.0),
                        font_size,
                        weight,
                        fg,
                        TextAlign::Center,
                        true,
                    );
                } else {
                    r.draw_text(
                        &i18n::ui_label(lbl),
                        sr.inset(2.0, 0.0),
                        font_size,
                        weight,
                        fg,
                        TextAlign::Center,
                        true,
                        false,
                    );
                }
            } else if mono {
                r.draw_mono_text(
                    lbl,
                    sr.inset(3.0, 0.0),
                    font_size,
                    weight,
                    fg,
                    TextAlign::Center,
                    true,
                );
            } else {
                r.draw_text(
                    &i18n::ui_label(lbl),
                    sr.inset(2.0, 0.0),
                    font_size,
                    weight,
                    fg,
                    TextAlign::Center,
                    true,
                    false,
                );
            }

            self.hit_regions.push(HitRegion {
                rect: sr,
                action: act,
            });
        }
    }

    pub(in crate::app_ui) fn draw_ipad_slider(
        &mut self,
        r: &mut D2DRenderer,
        bar: RectF,
        hit: RectF,
        norm: f32,
        is_dragging: bool,
        action: UiAction,
    ) {
        self.draw_ipad_slider_tinted(
            r,
            bar,
            hit,
            norm,
            is_dragging,
            Color::rgb(10, 132, 255),
            action,
        );
    }

    pub(in crate::app_ui) fn draw_ipad_slider_tinted(
        &mut self,
        r: &mut D2DRenderer,
        bar: RectF,
        hit: RectF,
        norm: f32,
        is_dragging: bool,
        fill_color: Color,
        action: UiAction,
    ) {
        let n = norm.clamp(0.0, 1.0);
        let default = slider_default(&action);
        let over = is_dragging || self.settings_pointer(hit).0;
        let key = self.settings_place_key("ipad_sld", "knob", bar);
        let hover = self.eval_hover_alpha(key, over);
        let held = self.settings_press_amount(key, is_dragging);
        // Under the pointer the knob is exact; set in another way, it glides to its new place.
        let place = slider_key(&action);
        let shown = self.seg_slide_anims.entry(place).or_insert(n);
        if is_dragging || self.settings.reduce_motion {
            *shown = n;
            self.seg_speeds.stop(&place);
        }
        self.has_settling_toggle |=
            self.seg_speeds.glide(&place, shown, n, self.frame_dt, pace::CONTROL, 0.003);
        let n = *shown;
        let is_light = Theme::is_light();
        r.fill_rounded_rect(
            bar,
            bar.h * 0.5,
            if is_light {
                Color::rgba(118, 118, 128, 0.20)
            } else {
                Color::rgba(255, 255, 255, 0.16)
            },
        );
        if let Some(d) = default {
            // The mark for the default is hidden by the knob while the value is there.
            r.fill_circle(bar.x + bar.w * d, bar.bottom() + 4.2, 1.3, Theme::ink(0.30));
        }
        if n > 0.004 {
            r.fill_rounded_rect(
                RectF::new(bar.x, bar.y, (bar.w * n).max(bar.h), bar.h),
                bar.h * 0.5,
                fill_color,
            );
        }
        let rad = 8.0 + hover + 0.8 * held;
        let (x, y) = (bar.x + bar.w * n, bar.center_y());
        paint_knob(r, RectF::new(x - rad, y - rad, rad * 2.0, rad * 2.0), 1.0);
        if self.settings_window_view {
            let norm = norm.clamp(0.0, 1.0);
            self.settings_controls.drawn.push(DrawnControl::Slider { hit, bar, norm, default });
        }
        self.hit_regions.push(HitRegion { rect: hit, action });
    }

    pub(in crate::app_ui) fn draw_ipad_switch(
        &mut self,
        r: &mut D2DRenderer,
        row: RectF,
        toggle_id: SettingsToggleId,
        is_on: bool,
        hover: f32,
    ) {
        let id = toggle_id as u64;
        #[cfg(test)]
        assert!(
            self.seen_toggle_ids_this_frame.insert(id),
            "Duplicate SettingsToggleId::{toggle_id:?} (key={id}) drawn twice in one frame! \
             Sharing a toggle anim key causes switches to fight/oscillate and burn CPU."
        );
        let drag = self.settings_controls.switch_drag.filter(|d| d.id == id && d.moved);
        let target = if is_on { 1.0f32 } else { 0.0 };
        let entry = self.toggle_slide_anims.entry(id).or_insert(target);
        if drag.is_some() || self.settings.reduce_motion {
            *entry = drag.map_or(target, |d| d.pos);
            self.toggle_speeds.stop(&id);
        }
        if drag.is_none() {
            self.has_settling_toggle |=
                self.toggle_speeds.glide(&id, entry, target, self.frame_dt, pace::CONTROL, 0.004);
        }
        let pos = *entry;
        let held = drag.is_some() || self.settings_pointer(row).1;
        let held = self.settings_press_amount(id, held);
        let track = RectF::new(
            row.right() - 18.0 - SWITCH_W,
            row.center_y() - SWITCH_H * 0.5,
            SWITCH_W,
            SWITCH_H,
        );
        paint_switch(r, track, pos, held, hover, true);
        if self.settings_window_view {
            self.settings_controls.drawn.push(DrawnControl::Switch { track, id, on: is_on });
        }
    }

    pub(in crate::app_ui) fn draw_ipad_action_link_row(
        &mut self,
        r: &mut D2DRenderer,
        rect: RectF,
        title: &str,
        right_detail: &str,
        link_color: Color,
        show_chevron: bool,
        action: Option<UiAction>,
    ) {
        let is_light = Theme::is_light();
        let hover = if action.is_some() {
            self.draw_settings_row_highlight(r, rect)
        } else {
            0.0
        };
        let right_pad = if show_chevron { 38.0 } else { 18.0 };
        let title = i18n::ui_label(title);
        let detail_w = if right_detail.is_empty() {
            0.0
        } else {
            let title_w = r.measure_single_line_text_width(&title, 14.5, 400).ceil();
            (rect.w - 36.0 - right_pad - title_w).clamp(80.0, 300.0)
        };
        let detail = i18n::ui_label(right_detail);
        let detail_size = Self::fitting_size(r, &detail, 13.0, 400, detail_w, 11.0);
        r.draw_text(
            &title,
            RectF::new(
                rect.x + 18.0,
                rect.y,
                (rect.w - 36.0 - detail_w - if show_chevron { 18.0 } else { 0.0 }).max(100.0),
                rect.h,
            ),
            14.5,
            400,
            if action.is_some() {
                link_color
            } else {
                Theme::ink(0.42)
            },
            TextAlign::Left,
            true,
            false,
        );
        if !right_detail.is_empty() {
            r.draw_text(
                &detail,
                RectF::new(
                    rect.right() - right_pad - detail_w,
                    rect.y,
                    detail_w,
                    rect.h,
                ),
                detail_size,
                400,
                if is_light {
                    Theme::text_secondary()
                } else {
                    Color::rgba(255, 255, 255, 0.46)
                },
                TextAlign::Right,
                true,
                false,
            );
        }
        if show_chevron {
            r.draw_icon(
                SfIcon::ChevronRight,
                RectF::new(rect.right() - 28.0, rect.center_y() - 6.5, 13.0, 13.0),
                Theme::ink(0.34 + 0.31 * hover),
            );
        }
        if let Some(act) = action {
            self.hit_regions.push(HitRegion { rect, action: act });
        }
    }

    pub(in crate::app_ui) fn draw_ipad_value_row(
        &mut self,
        r: &mut D2DRenderer,
        rect: RectF,
        title: &str,
        value: &str,
        chevron: Option<SfIcon>,
        action: Option<UiAction>,
    ) {
        let is_light = Theme::is_light();
        let hover = if action.is_some() {
            self.draw_settings_row_highlight(r, rect)
        } else {
            0.0
        };
        let has_chev = chevron.is_some();
        let right_edge = rect.right() - if has_chev { 36.0 } else { 18.0 };
        let title = i18n::ui_label(title);
        let room = right_edge - rect.x - 18.0;
        let title_w = if value.is_empty() {
            room
        } else {
            (r.measure_single_line_text_width(&title, 14.5, 400).ceil() + 2.0).min(room * 0.72)
        };
        let title_size = Self::fitting_size(r, &title, 14.5, 400, title_w, 11.5);
        r.draw_text(
            &title,
            RectF::new(rect.x + 18.0, rect.y, title_w, rect.h),
            title_size,
            400,
            Theme::text_primary(),
            TextAlign::Left,
            true,
            false,
        );
        if !value.is_empty() {
            let val_x = rect.x + 18.0 + title_w + 8.0;
            let val_w = (right_edge - val_x).max(60.0);
            r.draw_text(
                &i18n::ui_label(value),
                RectF::new(val_x, rect.y, val_w, rect.h),
                13.2,
                400,
                if is_light {
                    Theme::text_secondary()
                } else {
                    Color::rgba(255, 255, 255, 0.50)
                },
                TextAlign::Right,
                true,
                false,
            );
        }
        if let Some(ic) = chevron {
            r.draw_icon(
                ic,
                RectF::new(rect.right() - 28.0, rect.center_y() - 6.5, 13.0, 13.0),
                Theme::ink(0.34 + 0.31 * hover),
            );
        }
        if let Some(act) = action {
            self.hit_regions.push(HitRegion { rect, action: act });
        }
    }

    /// Formats the Settings Row 2 (`音频输出设备`) display value, respecting `follow_system_default_output`.
    pub fn output_device_row_display_value(&self) -> String {
        let sys_default = self.devices.iter().find(|d| d.is_default);
        if self.settings.follow_system_default_output {
            if let Some(d) = sys_default {
                format!("跟随系统默认 ({})", d.name)
            } else {
                "跟随系统默认".to_string()
            }
        } else {
            let pref_id = self.settings.preferred_output_device_id.trim();
            let active_dev = if !pref_id.is_empty() {
                self.devices.iter().find(|d| d.id == pref_id)
            } else {
                None
            }
            .or(sys_default);
            if let Some(d) = active_dev {
                format!(
                    "{} ({:.1}kHz/{}bit)",
                    d.name,
                    d.sample_rate as f32 / 1000.0,
                    d.bit_depth
                )
            } else {
                "系统默认输出设备".to_string()
            }
        }
    }
}
