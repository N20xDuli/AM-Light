//! Floating desktop lyrics overlay (`桌面悬浮歌词`).
//!
//! The main UI thread owns a [`DesktopLyricsBridge`]. Whenever lyrics, track metadata, play state,
//! playhead anchor or overlay settings change, it pushes one [`DesktopLyricsSnapshot`] to a
//! dedicated Win32 thread. That thread owns a `WS_EX_LAYERED` popup window, extrapolates the lyric
//! clock from the snapshot's `(anchor_sec, anchor_at)` pair and renders with Direct2D into a WIC
//! bitmap that is copied into a premultiplied DIB for `UpdateLayeredWindow`. The main thread does
//! no per-frame work for the overlay, and the overlay thread sleeps in the kernel whenever nothing
//! on screen can change (paused, line-synced lyrics between lines, no lyrics).
//!
//! Overlay → main communication is `PostMessageW(main_hwnd, WM_APP_DESKTOP_LYRICS_CMD, cmd, pos)`.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::d2d_renderer::{
    build_merged_custom_font_collection, compute_latin_font_runs, probe_custom_font_file,
    LanguageFontSet, LanguageLyricsFont,
    register_gdi_private_font,
};
use crate::d2d_renderer::lyrics_glyphs::{
    draw_color_glyph_cluster, draw_color_glyph_cluster_monochrome, draw_glyph_span,
    shape_text_layout, ShapedLyricLine,
};
use crate::lyrics::{
    eval_frontier_scale_delta, LyricCharUnit, LyricsAnimator, LyricsEmphasisEffectConfig,
    LyricsLiftDistance, NonEmphasisLyricsEffect, ParsedLyrics, Spring1D,
};
use crate::lyrics_view::{
    eval_latin_char_float_offset_with_scale, eval_lyric_unit_visual_plan_with_fx,
    eval_restrained_cjk_wave_motion, is_cjk_ideographic_unit,
};
use serde::{Deserialize, Serialize};

use windows::core::{s, w, Interface, HSTRING};
use windows::Win32::Foundation::{
    CloseHandle, COLORREF, HANDLE, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM,
};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_BEZIER_SEGMENT, D2D1_COLOR_F, D2D1_FIGURE_BEGIN_FILLED,
    D2D1_FIGURE_BEGIN_HOLLOW, D2D1_FIGURE_END_CLOSED, D2D1_FIGURE_END_OPEN, D2D1_GRADIENT_STOP,
    D2D1_PIXEL_FORMAT, D2D_RECT_F, D2D_SIZE_F,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, ID2D1Brush, ID2D1Factory, ID2D1LinearGradientBrush, ID2D1PathGeometry,
    ID2D1RenderTarget, ID2D1SolidColorBrush, ID2D1StrokeStyle, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
    D2D1_ARC_SEGMENT, D2D1_ARC_SIZE_SMALL, D2D1_CAP_STYLE_ROUND,
    D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT, D2D1_LINE_JOIN_ROUND, D2D1_STROKE_STYLE_PROPERTIES,
    D2D1_DRAW_TEXT_OPTIONS_NO_SNAP, D2D1_ELLIPSE,
    D2D1_EXTEND_MODE_CLAMP, D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_FEATURE_LEVEL_DEFAULT,
    D2D1_GAMMA_2_2, D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES, D2D1_RENDER_TARGET_PROPERTIES,
    D2D1_RENDER_TARGET_TYPE_DEFAULT, D2D1_RENDER_TARGET_USAGE_NONE,
    D2D1_SWEEP_DIRECTION_CLOCKWISE, D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE,
};
use windows::Win32::Graphics::DirectWrite::{
    DWriteCreateFactory, IDWriteFactory, IDWriteFactory2, IDWriteFontCollection,
    IDWriteRenderingParams, IDWriteTextFormat, IDWriteTextFormat1, IDWriteTextLayout,
    DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL,
    DWRITE_FONT_WEIGHT, DWRITE_GRID_FIT_MODE_DISABLED,
    DWRITE_HIT_TEST_METRICS, DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_PIXEL_GEOMETRY_FLAT,
    DWRITE_RENDERING_MODE_NATURAL_SYMMETRIC, DWRITE_TEXT_ALIGNMENT, DWRITE_TEXT_ALIGNMENT_CENTER,
    DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_ALIGNMENT_TRAILING, DWRITE_TEXT_METRICS,
    DWRITE_TEXT_RANGE, DWRITE_TRIMMING, DWRITE_TRIMMING_GRANULARITY_CHARACTER,
    DWRITE_WORD_WRAPPING_NO_WRAP,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GetDC, GetDeviceCaps,
    GetMonitorInfoW, MonitorFromPoint, MonitorFromRect, ReleaseDC, RemoveFontResourceExW,
    SelectObject, AC_SRC_ALPHA, AC_SRC_OVER, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, BLENDFUNCTION,
    DIB_RGB_COLORS, FR_PRIVATE, HBITMAP, HDC, HGDIOBJ, HMONITOR, LOGPIXELSX, MONITORINFO,
    MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTONULL, MONITOR_DEFAULTTOPRIMARY,
};
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_WICPixelFormat32bppPBGRA, IWICBitmap, IWICImagingFactory,
    WICBitmapCacheOnLoad,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER,
    COINIT_APARTMENTTHREADED,
};
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows::Win32::System::Threading::{
    CreateWaitableTimerExW, SetWaitableTimer, CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, INFINITE,
    TIMER_ALL_ACCESS,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    ReleaseCapture, SetCapture, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetCursorPos,
    GetSystemMetrics, GetWindow, GetWindowLongPtrW, LoadCursorW, MsgWaitForMultipleObjectsEx,
    PeekMessageW, PostMessageW, PostQuitMessage, RegisterClassExW, SetCursor, SetWindowLongPtrW,
    SetWindowPos, ShowWindow, TranslateMessage, UpdateLayeredWindow, GWL_EXSTYLE, GW_HWNDPREV,
    HWND_TOPMOST, IDC_HAND, IDC_SIZEALL, MA_NOACTIVATE, MSG, MWMO_INPUTAVAILABLE, PM_REMOVE,
    QS_ALLINPUT, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
    SWP_FRAMECHANGED, SWP_HIDEWINDOW, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER,
    SW_SHOWNOACTIVATE, ULW_ALPHA, WINDOWPOS, WM_APP, WM_CAPTURECHANGED, WM_DESTROY,
    WM_DISPLAYCHANGE, WM_DPICHANGED, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEACTIVATE, WM_MOUSEMOVE,
    WM_MOUSEWHEEL, WM_NCHITTEST, WM_QUIT, WM_SETCURSOR, WM_SETTINGCHANGE, WM_WINDOWPOSCHANGING,
    WNDCLASSEXW, WS_EX_LAYERED,
    WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP, HTCLIENT,
    HTTRANSPARENT,
};

// ============================================================================================
// Settings bounds & IPC
// ============================================================================================

pub const FONT_SIZE_MIN: f32 = 18.0;
pub const FONT_SIZE_MAX: f32 = 48.0;
pub const FONT_SIZE_DEFAULT: f32 = 28.0;
pub const FONT_SIZE_STEP: f32 = 2.0;
pub const OPACITY_MIN: f32 = 0.35;
pub const OPACITY_MAX: f32 = 1.0;
pub const OPACITY_DEFAULT: f32 = 0.95;
pub const GLOW_INTENSITY_MIN: f32 = 0.0;
pub const GLOW_INTENSITY_MAX: f32 = 1.0;
pub const GLOW_INTENSITY_DEFAULT: f32 = 0.65;
pub const FONT_WEIGHT_REGULAR: u16 = 400;
pub const FONT_WEIGHT_SEMIBOLD: u16 = 600;
pub const FONT_WEIGHT_BOLD: u16 = 700;
pub const FONT_WEIGHT_DEFAULT: u16 = FONT_WEIGHT_BOLD;
pub const DEFAULT_UNSUNG_RGB: [u8; 3] = [245, 245, 250];
pub const FLOAT_LIFT_MIN_PEAK_DIP: f32 = 2.0;
pub const FLOAT_LIFT_MAX_PEAK_DIP: f32 = 4.5;
pub const FLOAT_RETURN_SEC: f64 = 0.24;
pub const ABOVE_TASKBAR_WATCH_INTERVAL: Duration = Duration::from_millis(400);

/// Horizontal text alignment for floating desktop lyrics.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum DesktopLyricsAlign {
    Left,
    #[default]
    Center,
    Right,
}

impl DesktopLyricsAlign {
    pub const ALL: [Self; 3] = [Self::Left, Self::Center, Self::Right];

    #[inline]
    pub const fn label_zh(self) -> &'static str {
        match self {
            Self::Left => "左对齐",
            Self::Center => "居中",
            Self::Right => "右对齐",
        }
    }

    #[inline]
    fn as_dwrite(self) -> DWRITE_TEXT_ALIGNMENT {
        match self {
            Self::Left => DWRITE_TEXT_ALIGNMENT_LEADING,
            Self::Center => DWRITE_TEXT_ALIGNMENT_CENTER,
            Self::Right => DWRITE_TEXT_ALIGNMENT_TRAILING,
        }
    }
}

/// Posted by the overlay thread to the main window. `wparam` = [`DesktopLyricsCommand`],
/// `lparam` = [`pack_screen_pos`] for [`DesktopLyricsCommand::Moved`].
pub const WM_APP_DESKTOP_LYRICS_CMD: u32 = 0x8035;

/// Overlay-private messages (only ever sent to the overlay's own window class).
const WM_DL_SNAPSHOT: u32 = WM_APP + 0x31;
const WM_DL_QUIT: u32 = WM_APP + 0x32;
const WM_MOUSELEAVE_MSG: u32 = 0x02A3;

const FRAME_INTERVAL: Duration = Duration::from_micros(16_667);
const MAX_STATIC_WAIT: Duration = Duration::from_secs(2);
const HOVER_FADE_SEC: f32 = 0.16;
const BUTTON_FADE_SEC: f32 = 0.10;
/// Fade of the whole overlay when it is switched on or closed.
const APPEAR_FADE_SEC: f32 = 0.20;
/// Glide back onto the screen after a drag that ended past an edge.
const GLIDE_SEC: f32 = 0.24;
/// While dragging, the window is pulled to the screen's centre line and edges within this distance.
const SNAP_DIST_DIP: f32 = 10.0;
/// Volume change per wheel notch over the volume control.
const WHEEL_VOLUME_STEP: f32 = 0.04;
const DRAG_THRESHOLD_PX: i32 = 3;
/// Clock disagreement (seconds) above which a new playhead anchor is pushed to the overlay.
pub const CLOCK_RESYNC_TOLERANCE_SEC: f64 = 0.04;

/// Resolves the overlay's target frame period from synced display / lyrics FPS cap (`30..=144 Hz`).
#[inline]
pub fn frame_interval_for_hz(target_fps_hz: u32) -> Duration {
    let hz = if target_fps_hz == 0 {
        60
    } else {
        target_fps_hz.clamp(30, 144)
    };
    Duration::from_nanos(1_000_000_000u64 / hz as u64)
}

#[inline]
pub fn clamp_font_size(v: f32) -> f32 {
    if v.is_finite() {
        v.clamp(FONT_SIZE_MIN, FONT_SIZE_MAX)
    } else {
        FONT_SIZE_DEFAULT
    }
}

#[inline]
pub fn clamp_opacity(v: f32) -> f32 {
    if v.is_finite() {
        v.clamp(OPACITY_MIN, OPACITY_MAX)
    } else {
        OPACITY_DEFAULT
    }
}

#[inline]
pub fn clamp_glow_intensity(v: f32) -> f32 {
    if v.is_finite() {
        v.clamp(GLOW_INTENSITY_MIN, GLOW_INTENSITY_MAX)
    } else {
        GLOW_INTENSITY_DEFAULT
    }
}

/// Normalizes persisted or user-supplied font weight into the three supported desktop lyrics
/// weights (`400` Regular / `600` SemiBold / `700` Bold), falling back to `700` on `0`.
#[inline]
pub const fn clamp_font_weight(w: u16) -> u16 {
    if w == 0 {
        FONT_WEIGHT_DEFAULT
    } else if w < 500 {
        FONT_WEIGHT_REGULAR
    } else if w < 650 {
        FONT_WEIGHT_SEMIBOLD
    } else {
        FONT_WEIGHT_BOLD
    }
}

#[inline]
pub const fn font_weight_label_zh(w: u16) -> &'static str {
    match clamp_font_weight(w) {
        FONT_WEIGHT_REGULAR => "常规",
        FONT_WEIGHT_SEMIBOLD => "半粗",
        _ => "粗体",
    }
}

#[repr(usize)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DesktopLyricsCommand {
    Prev = 1,
    PlayPause = 2,
    Next = 3,
    FontDown = 4,
    FontUp = 5,
    Lock = 6,
    Close = 7,
    Moved = 8,
    Unlock = 9,
    OpenSettings = 10,
    SetVolume = 11,
    ToggleTranslation = 12,
    ToggleSingleLine = 13,
}

impl DesktopLyricsCommand {
    pub const ALL: [Self; 13] = [
        Self::Prev,
        Self::PlayPause,
        Self::Next,
        Self::FontDown,
        Self::FontUp,
        Self::Lock,
        Self::Close,
        Self::Moved,
        Self::Unlock,
        Self::OpenSettings,
        Self::SetVolume,
        Self::ToggleTranslation,
        Self::ToggleSingleLine,
    ];

    pub fn from_wparam(w: usize) -> Option<Self> {
        Self::ALL.into_iter().find(|c| *c as usize == w)
    }
}

/// Packs signed screen coordinates into an `LPARAM` (16 bits each, like `MAKELPARAM`).
#[inline]
pub fn pack_screen_pos(pos: [i32; 2]) -> isize {
    let x = pos[0].clamp(i16::MIN as i32, i16::MAX as i32) as i16 as u16 as u32;
    let y = pos[1].clamp(i16::MIN as i32, i16::MAX as i32) as i16 as u16 as u32;
    ((y << 16) | x) as i32 as isize
}

#[inline]
pub fn unpack_screen_pos(lp: isize) -> [i32; 2] {
    let v = lp as u32;
    [(v & 0xFFFF) as u16 as i16 as i32, (v >> 16) as u16 as i16 as i32]
}

// ============================================================================================
// Lyrics model
// ============================================================================================

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DesktopLyricWord {
    pub start_sec: f64,
    pub end_sec: f64,
    pub utf16_start: u32,
    pub utf16_len: u32,
    pub is_emphasized: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DesktopLyricLine {
    pub start_sec: f64,
    pub end_sec: f64,
    pub text: String,
    pub language: Option<String>,
    pub language_spans: Vec<(u32, u32, String)>,
    pub translation_language: Option<String>,
    pub translation: Option<String>,
    pub romaji: Option<String>,
    /// Empty for line-synced lyrics (whole line highlights at once).
    pub words: Vec<DesktopLyricWord>,
    /// Full lyrics-page word/CJK unit metadata (`lyrics_latin_by_word == true`).
    pub word_units: Vec<LyricCharUnit>,
    /// Full lyrics-page per-character unit metadata (`lyrics_latin_by_word == false`).
    pub char_units: Vec<LyricCharUnit>,
    /// Optional attached background vocal (`x-bg`) text.
    pub bg_text: Option<String>,
    /// Word/syllable timing for `bg_text` (empty when untimed / line-synced).
    pub bg_words: Vec<DesktopLyricWord>,
    /// Full lyrics-page word/CJK unit metadata for `bg_text`.
    pub bg_word_units: Vec<LyricCharUnit>,
    /// Full lyrics-page per-character unit metadata for `bg_text`.
    pub bg_char_units: Vec<LyricCharUnit>,
    /// Start/end timestamp for `bg_text` (defaults to line start/end when untimed).
    pub bg_start_sec: f64,
    pub bg_end_sec: f64,
    /// True when TTML/source marks this line as secondary duet singer (`v2`).
    pub is_duet_secondary: bool,
    /// True when the line is right-to-left script.
    pub is_rtl: bool,
}

impl DesktopLyricLine {
    #[inline]
    pub fn vocal_end_sec(&self) -> f64 {
        if self.bg_text.is_some() {
            self.end_sec.max(self.bg_end_sec)
        } else {
            self.end_sec
        }
    }

    #[inline]
    pub fn units_for_mode(&self, latin_by_word: bool) -> &[LyricCharUnit] {
        if latin_by_word && !self.word_units.is_empty() {
            &self.word_units
        } else if !self.char_units.is_empty() {
            &self.char_units
        } else {
            &self.word_units
        }
    }

    #[inline]
    pub fn bg_units_for_mode(&self, latin_by_word: bool) -> &[LyricCharUnit] {
        if latin_by_word && !self.bg_word_units.is_empty() {
            &self.bg_word_units
        } else if !self.bg_char_units.is_empty() {
            &self.bg_char_units
        } else {
            &self.bg_word_units
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct DesktopLyricsTrack {
    pub lines: Vec<DesktopLyricLine>,
    /// True when at least one line is marked as a secondary duet singer (`is_duet_secondary`).
    pub has_duet: bool,
}

fn validate_words(words: &[DesktopLyricWord], text_u16_len: u32) -> bool {
    !words.is_empty()
        && words.iter().all(|w| {
            w.start_sec.is_finite()
                && w.end_sec.is_finite()
                && w.end_sec >= w.start_sec
                && w.utf16_len > 0
                && w.utf16_start.saturating_add(w.utf16_len) <= text_u16_len
        })
}

fn extract_words(
    char_units: &[crate::lyrics::LyricCharUnit],
    syllables: &[crate::lyrics::LyricSyllable],
    text_u16_len: u32,
) -> Vec<DesktopLyricWord> {
    if !char_units.is_empty() {
        let from_units: Vec<DesktopLyricWord> = char_units
            .iter()
            .filter(|u| u.utf16_len > 0)
            .map(|u| DesktopLyricWord {
                start_sec: u.start_sec,
                end_sec: u.end_sec,
                utf16_start: u.utf16_start,
                utf16_len: u.utf16_len,
                is_emphasized: u.is_sustained || u.is_explicit_emphasis,
            })
            .collect();
        if validate_words(&from_units, text_u16_len) {
            return from_units;
        }
    }
    let from_syls: Vec<DesktopLyricWord> = syllables
        .iter()
        .filter(|s| s.utf16_len > 0)
        .map(|s| DesktopLyricWord {
            start_sec: s.start_sec,
            end_sec: s.end_sec,
            utf16_start: s.utf16_start,
            utf16_len: s.utf16_len,
            is_emphasized: s.is_sustained || s.is_explicit_emphasis,
        })
        .collect();
    if validate_words(&from_syls, text_u16_len) {
        from_syls
    } else {
        Vec::new()
    }
}

fn validate_char_units(units: &[LyricCharUnit], text_u16_len: u32) -> bool {
    !units.is_empty()
        && units.iter().all(|u| {
            u.start_sec.is_finite()
                && u.end_sec.is_finite()
                && u.end_sec >= u.start_sec
                && u.utf16_len > 0
                && u.utf16_start.saturating_add(u.utf16_len) <= text_u16_len
        })
}

fn extract_char_units(
    units: &[LyricCharUnit],
    syllables: &[crate::lyrics::LyricSyllable],
    text_u16_len: u32,
) -> Vec<LyricCharUnit> {
    if !units.is_empty() {
        let filtered: Vec<LyricCharUnit> = units
            .iter()
            .filter(|u| u.utf16_len > 0)
            .cloned()
            .collect();
        if validate_char_units(&filtered, text_u16_len) {
            return filtered;
        }
    }
    let from_syls: Vec<LyricCharUnit> = syllables
        .iter()
        .filter(|s| s.utf16_len > 0)
        .map(|s| {
            let alnum = s
                .text
                .chars()
                .filter(|c| c.is_alphanumeric())
                .count()
                .min(u16::MAX as usize) as u16;
            let dur = (s.end_sec - s.start_sec).max(0.0);
            LyricCharUnit {
                ch_str: s.text.clone(),
                start_sec: s.start_sec,
                end_sec: s.end_sec,
                word_dur_sec: dur,
                utf16_start: s.utf16_start,
                utf16_len: s.utf16_len,
                is_sustained: s.is_sustained,
                is_explicit_emphasis: s.is_explicit_emphasis,
                sub_spans: Vec::new(),
                parent_word_start_sec: s.start_sec,
                parent_word_end_sec: s.end_sec,
                word_char_idx: 0,
                word_char_count: 1,
                word_alnum_count: alnum,
            }
        })
        .collect();
    if validate_char_units(&from_syls, text_u16_len) {
        from_syls
    } else {
        Vec::new()
    }
}

impl DesktopLyricsTrack {
    pub fn from_parsed(parsed: &ParsedLyrics) -> Self {
        let legacy_roma_in_trans = parsed.source_name.contains("音译")
            && parsed.lines.iter().all(|l| l.romaji.is_none())
            && parsed.lines.iter().any(|l| l.translation.is_some());
        let mut lines: Vec<DesktopLyricLine> = parsed
            .lines
            .iter()
            .filter(|l| l.start_sec.is_finite() && !l.text.trim().is_empty())
            .map(|l| {
                let text_len = l.text.encode_utf16().count() as u32;
                let words = if l.has_word_sync {
                    extract_words(&l.word_cjk_units, &l.syllables, text_len)
                } else {
                    Vec::new()
                };
                let word_units = if l.has_word_sync {
                    extract_char_units(&l.word_cjk_units, &l.syllables, text_len)
                } else {
                    Vec::new()
                };
                let char_units = if l.has_word_sync {
                    let cu = extract_char_units(&l.char_units, &l.syllables, text_len);
                    if cu.is_empty() { word_units.clone() } else { cu }
                } else {
                    Vec::new()
                };
                let end_sec = if l.end_sec.is_finite() {
                    l.end_sec.max(l.start_sec)
                } else {
                    l.start_sec
                };
                // Keep `bg_text` verbatim when non-whitespace so UTF-16 word indices match 1:1.
                let bg_text = l
                    .bg_text
                    .as_ref()
                    .filter(|t| !t.trim().is_empty())
                    .cloned();
                let (bg_words, bg_word_units, bg_char_units) = match bg_text.as_deref() {
                    Some(bt) => {
                        let bg_u16 = bt.encode_utf16().count() as u32;
                        let bw = extract_words(&l.bg_word_cjk_units, &l.bg_syllables, bg_u16);
                        let bwu = extract_char_units(&l.bg_word_cjk_units, &l.bg_syllables, bg_u16);
                        let bcu_raw = extract_char_units(&l.bg_char_units, &l.bg_syllables, bg_u16);
                        let bcu = if bcu_raw.is_empty() { bwu.clone() } else { bcu_raw };
                        (bw, bwu, bcu)
                    }
                    None => (Vec::new(), Vec::new(), Vec::new()),
                };
                let (bg_start_sec, bg_end_sec) = match l.bg_time_range() {
                    Some((s, e)) => (s, e.max(s)),
                    None => (l.start_sec, end_sec),
                };
                DesktopLyricLine {
                    start_sec: l.start_sec,
                    end_sec,
                    text: l.text.clone(),
                    language: l.language.clone().or_else(|| parsed.source_lang.clone()),
                    language_spans: l.language_spans.clone(),
                    translation_language: l.translation_language.clone(),
                    translation: if legacy_roma_in_trans {
                        None
                    } else {
                        l.translation
                            .as_ref()
                            .map(|t| t.trim().to_string())
                            .filter(|t| {
                                !t.is_empty()
                                    && !crate::lyrics::is_mixed_han_latin_kong_er_line(&l.text, t)
                            })
                    },
                    romaji: l
                        .romaji
                        .as_deref()
                        .or_else(|| legacy_roma_in_trans.then_some(l.translation.as_deref()).flatten())
                        .and_then(|t| crate::lyrics::sanitize_pronunciation_text(&l.text, t)),
                    words,
                    word_units,
                    char_units,
                    bg_text,
                    bg_words,
                    bg_word_units,
                    bg_char_units,
                    bg_start_sec,
                    bg_end_sec,
                    is_duet_secondary: l.is_duet_secondary,
                    is_rtl: l.is_rtl,
                }
            })
            .collect();
        lines.sort_by(|a, b| a.start_sec.total_cmp(&b.start_sec));
        let has_duet = lines.iter().any(|l| l.is_duet_secondary);
        Self { lines, has_duet }
    }

    /// Index of the last line whose start time is `<= t`.
    pub fn active_line(&self, t: f64) -> Option<usize> {
        self.lines.partition_point(|l| l.start_sec <= t).checked_sub(1)
    }
}

/// How much of a vocal line is drawn in the highlight colour.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Sweep {
    /// Nothing sung (title placeholder or intro).
    None,
    /// Line-synced lyric: whole line highlighted.
    Full,
    /// Word-synced lyric: highlight up to `frac` of word `word`.
    Words { word: usize, frac: f32 },
}

/// Semantic role of the secondary line shown beneath the primary lyric line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SecondaryKind {
    NextLine,
    Translation,
    BackgroundVocal,
    DuetVocal,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DisplayFrame<'a> {
    pub line_idx: Option<usize>,
    pub primary: &'a str,
    pub primary_is_duet_secondary: bool,
    pub primary_is_rtl: bool,
    pub romaji: Option<&'a str>,
    pub secondary: Option<&'a str>,
    pub secondary_is_translation: bool,
    pub secondary_kind: SecondaryKind,
    pub secondary_line_idx: Option<usize>,
    pub secondary_is_duet_secondary: bool,
    pub secondary_is_rtl: bool,
    pub tertiary: Option<&'a str>,
    pub tertiary_line_idx: Option<usize>,
    pub tertiary_is_duet_secondary: bool,
    pub tertiary_is_rtl: bool,
    pub sweep: Sweep,
    pub secondary_sweep: Sweep,
    pub tertiary_sweep: Sweep,
    pub lyric_time_sec: f64,
}

pub fn word_sweep(words: &[DesktopLyricWord], t: f64) -> Sweep {
    let started = words.partition_point(|w| w.start_sec <= t);
    if started == 0 {
        return Sweep::Words { word: 0, frac: 0.0 };
    }
    let idx = started - 1;
    let w = words[idx];
    let dur = w.end_sec - w.start_sec;
    let frac = if dur <= 1e-6 {
        1.0
    } else {
        ((t - w.start_sec) / dur).clamp(0.0, 1.0) as f32
    };
    Sweep::Words { word: idx, frac }
}

/// Smooth buoyant upward lift (in DIPs, negative = upward, strictly inside `-4.5..=0.0`) for an
/// actively singing word/syllable, matching `lyrics_view.rs` rise and gentle settle physics.
pub fn eval_word_float_offset_dip(word: &DesktopLyricWord, t: f64, font_size: f32) -> f32 {
    if !t.is_finite()
        || !word.start_sec.is_finite()
        || !word.end_sec.is_finite()
        || t <= word.start_sec
    {
        return 0.0;
    }
    let dur = (word.end_sec - word.start_sec).max(0.06);
    let size_scale = (clamp_font_size(font_size) / FONT_SIZE_DEFAULT).clamp(0.72, 1.45);
    let base_peak = (2.8 * size_scale).clamp(FLOAT_LIFT_MIN_PEAK_DIP, 3.8);
    let peak = if word.is_emphasized || dur >= 0.70 {
        (base_peak * 1.25).clamp(2.4, FLOAT_LIFT_MAX_PEAK_DIP)
    } else {
        base_peak
    };

    if t <= word.end_sec {
        let p = ((t - word.start_sec) / dur).clamp(0.0, 1.0) as f32;
        let rise_frac = (0.16 / dur).clamp(0.14, 0.34) as f32;
        let r = (p / rise_frac).clamp(0.0, 1.0);
        let rise = r * r * (3.0 - 2.0 * r);
        let arch = 0.72 + 0.28 * (std::f32::consts::PI * p).sin();
        -(peak * rise * arch)
    } else {
        let after = t - word.end_sec;
        if after >= FLOAT_RETURN_SEC {
            return 0.0;
        }
        let r = (after / FLOAT_RETURN_SEC).clamp(0.0, 1.0) as f32;
        let decay = 0.5 * (1.0 + (std::f32::consts::PI * r).cos());
        -(peak * 0.72 * decay)
    }
}

/// Resolves what the overlay shows at lyric time `t` (dual-line, multi-vocal enabled).
pub fn resolve_frame<'a>(
    track: Option<&'a DesktopLyricsTrack>,
    title_artist: &'a str,
    t: f64,
    show_translation: bool,
) -> DisplayFrame<'a> {
    resolve_frame_ex(track, title_artist, t, show_translation, false, true)
}

/// Resolves what the overlay shows at lyric time `t`, supporting single-line mode, attached
/// background vocals (`x-bg`), and concurrent overlapping duet lines.
pub fn resolve_frame_ex<'a>(
    track: Option<&'a DesktopLyricsTrack>,
    title_artist: &'a str,
    t: f64,
    show_translation: bool,
    single_line: bool,
    multi_vocal: bool,
) -> DisplayFrame<'a> {
    resolve_frame_with_romaji_ex(
        track,
        title_artist,
        t,
        show_translation,
        true,
        single_line,
        multi_vocal,
    )
}

/// Resolves what the overlay shows at lyric time `t`, including whether pronunciation (`romaji`)
/// should be shown alongside the lyrics.
pub fn resolve_frame_with_romaji_ex<'a>(
    track: Option<&'a DesktopLyricsTrack>,
    title_artist: &'a str,
    t: f64,
    show_translation: bool,
    show_romaji: bool,
    single_line: bool,
    multi_vocal: bool,
) -> DisplayFrame<'a> {
    let title_only = DisplayFrame {
        line_idx: None,
        primary: title_artist,
        primary_is_duet_secondary: false,
        primary_is_rtl: false,
        romaji: None,
        secondary: None,
        secondary_is_translation: false,
        secondary_kind: SecondaryKind::NextLine,
        secondary_line_idx: None,
        secondary_is_duet_secondary: false,
        secondary_is_rtl: false,
        tertiary: None,
        tertiary_line_idx: None,
        tertiary_is_duet_secondary: false,
        tertiary_is_rtl: false,
        sweep: Sweep::None,
        secondary_sweep: Sweep::None,
        tertiary_sweep: Sweep::None,
        lyric_time_sec: t,
    };
    let Some(track) = track.filter(|tr| !tr.lines.is_empty()) else {
        return title_only;
    };
    let Some(idx) = track.active_line(t) else {
        let next_line = &track.lines[0];
        return DisplayFrame {
            secondary: (!single_line).then_some(next_line.text.as_str()),
            secondary_is_duet_secondary: next_line.is_duet_secondary,
            secondary_is_rtl: next_line.is_rtl,
            ..title_only
        };
    };
    let line = &track.lines[idx];

    // Check for 2–3 concurrent overlapping vocal lines (stable chronological order so an
    // already-singing line never jumps slots when another singer enters!).
    if multi_vocal && !single_line {
        let mut active_indices: Vec<usize> = Vec::with_capacity(4);
        for pi in idx.saturating_sub(6)..idx {
            let prev = &track.lines[pi];
            let prev_end = prev.vocal_end_sec();
            let overlaps = t >= prev.start_sec
                && t < prev_end + 0.12
                && prev_end > prev.start_sec + 0.15
                && (prev.is_duet_secondary != line.is_duet_secondary
                    || prev_end > line.start_sec + 0.25);
            if overlaps {
                active_indices.push(pi);
            }
        }
        active_indices.push(idx);
        if active_indices.len() > 3 {
            let drop_n = active_indices.len() - 3;
            active_indices.drain(0..drop_n);
        }
        if active_indices.len() >= 2 {
            let top_idx = active_indices[0];
            let mid_idx = active_indices[1];
            let bot_idx = active_indices.get(2).copied();
            let top = &track.lines[top_idx];
            let mid = &track.lines[mid_idx];
            let sweep_of = |l: &DesktopLyricLine| {
                if l.words.is_empty() {
                    Sweep::Full
                } else {
                    word_sweep(&l.words, t)
                }
            };
            let (tertiary, tertiary_line_idx, tertiary_is_duet_secondary, tertiary_is_rtl, tertiary_sweep) =
                match bot_idx {
                    Some(bi) => {
                        let b = &track.lines[bi];
                        (
                            Some(b.text.as_str()),
                            Some(bi),
                            b.is_duet_secondary,
                            b.is_rtl,
                            sweep_of(b),
                        )
                    }
                    None => (None, None, false, false, Sweep::None),
                };
            return DisplayFrame {
                line_idx: Some(top_idx),
                primary: top.text.as_str(),
                primary_is_duet_secondary: top.is_duet_secondary,
                primary_is_rtl: top.is_rtl,
                romaji: if bot_idx.is_some() {
                    None
                } else {
                    show_romaji.then_some(top.romaji.as_deref()).flatten()
                },
                secondary: Some(mid.text.as_str()),
                secondary_is_translation: false,
                secondary_kind: SecondaryKind::DuetVocal,
                secondary_line_idx: Some(mid_idx),
                secondary_is_duet_secondary: mid.is_duet_secondary,
                secondary_is_rtl: mid.is_rtl,
                tertiary,
                tertiary_line_idx,
                tertiary_is_duet_secondary,
                tertiary_is_rtl,
                sweep: sweep_of(top),
                secondary_sweep: sweep_of(mid),
                tertiary_sweep,
                lyric_time_sec: t,
            };
        }
    }

    let sweep = if line.words.is_empty() {
        Sweep::Full
    } else {
        word_sweep(&line.words, t)
    };

    if single_line {
        return DisplayFrame {
            line_idx: Some(idx),
            primary: line.text.as_str(),
            primary_is_duet_secondary: line.is_duet_secondary,
            primary_is_rtl: line.is_rtl,
            romaji: None,
            secondary: None,
            secondary_is_translation: false,
            secondary_kind: SecondaryKind::NextLine,
            secondary_line_idx: None,
            secondary_is_duet_secondary: false,
            secondary_is_rtl: false,
            tertiary: None,
            tertiary_line_idx: None,
            tertiary_is_duet_secondary: false,
            tertiary_is_rtl: false,
            sweep,
            secondary_sweep: Sweep::None,
            tertiary_sweep: Sweep::None,
            lyric_time_sec: t,
        };
    }

    let translation = line
        .translation
        .as_deref()
        .filter(|_| show_translation);
    let show_bg = multi_vocal
        && line.bg_text.is_some()
        && (line.bg_words.is_empty()
            || (t >= line.bg_start_sec - 0.35 && t <= line.bg_end_sec + 0.65)
            || translation.is_none());

    if show_bg {
        let bg_txt = line.bg_text.as_deref();
        let bg_sweep = if line.bg_words.is_empty() {
            if t >= line.bg_start_sec {
                Sweep::Full
            } else {
                Sweep::None
            }
        } else {
            word_sweep(&line.bg_words, t)
        };
        return DisplayFrame {
            line_idx: Some(idx),
            primary: line.text.as_str(),
            primary_is_duet_secondary: line.is_duet_secondary,
            primary_is_rtl: line.is_rtl,
            romaji: show_romaji.then_some(line.romaji.as_deref()).flatten(),
            secondary: bg_txt,
            secondary_is_translation: false,
            secondary_kind: SecondaryKind::BackgroundVocal,
            secondary_line_idx: Some(idx),
            secondary_is_duet_secondary: line.is_duet_secondary,
            secondary_is_rtl: line.is_rtl,
            tertiary: None,
            tertiary_line_idx: None,
            tertiary_is_duet_secondary: false,
            tertiary_is_rtl: false,
            sweep,
            secondary_sweep: bg_sweep,
            tertiary_sweep: Sweep::None,
            lyric_time_sec: t,
        };
    }

    let (secondary, secondary_is_translation, secondary_kind, sec_duet, sec_rtl) = match translation {
        Some(tr) => (Some(tr), true, SecondaryKind::Translation, line.is_duet_secondary, line.is_rtl),
        None => match track.lines.get(idx + 1) {
            Some(n) => (
                Some(n.text.as_str()),
                false,
                SecondaryKind::NextLine,
                n.is_duet_secondary,
                n.is_rtl,
            ),
            None => (None, false, SecondaryKind::NextLine, false, false),
        },
    };
    DisplayFrame {
        line_idx: Some(idx),
        primary: line.text.as_str(),
        primary_is_duet_secondary: line.is_duet_secondary,
        primary_is_rtl: line.is_rtl,
        romaji: show_romaji.then_some(line.romaji.as_deref()).flatten(),
        secondary,
        secondary_is_translation,
        secondary_kind,
        secondary_line_idx: None,
        secondary_is_duet_secondary: sec_duet,
        secondary_is_rtl: sec_rtl,
        tertiary: None,
        tertiary_line_idx: None,
        tertiary_is_duet_secondary: false,
        tertiary_is_rtl: false,
        sweep,
        secondary_sweep: Sweep::None,
        tertiary_sweep: Sweep::None,
        lyric_time_sec: t,
    }
}

fn words_active_or_settling(words: &[DesktopLyricWord], t: f64, float_tail_sec: f64) -> Option<Duration> {
    let (first, last) = (words.first()?, words.last()?);
    let end_with_tail = last.end_sec + float_tail_sec;
    if t >= first.start_sec && t < end_with_tail {
        return Some(FRAME_INTERVAL);
    }
    if t < first.start_sec {
        return Some(clamp_wait(first.start_sec - t));
    }
    None
}

/// How long the overlay may sleep before the visible frame can change on its own.
/// `None` means nothing changes until a new snapshot or input arrives.
pub fn next_frame_delay(
    track: Option<&DesktopLyricsTrack>,
    t: f64,
    playing: bool,
) -> Option<Duration> {
    next_frame_delay_ex(track, t, playing, false, true, true)
}

pub fn next_frame_delay_ex(
    track: Option<&DesktopLyricsTrack>,
    t: f64,
    playing: bool,
    float_tail: bool,
    multi_vocal: bool,
    single_line: bool,
) -> Option<Duration> {
    if !playing {
        return None;
    }
    let track = track.filter(|tr| !tr.lines.is_empty())?;
    let tail = if float_tail { FLOAT_RETURN_SEC } else { 0.0 };
    let idx = track.active_line(t);
    let mut soonest: Option<Duration> = None;
    let mut consider = |d: Duration| {
        soonest = Some(match soonest {
            Some(prev) => prev.min(d),
            None => d,
        });
    };

    if let Some(i) = idx {
        let line = &track.lines[i];
        if let Some(d) = words_active_or_settling(&line.words, t, tail) {
            consider(d);
        }
        if multi_vocal && !single_line {
            if let Some(d) = words_active_or_settling(&line.bg_words, t, tail) {
                consider(d);
            }
            if track.has_duet {
                for pi in i.saturating_sub(3)..i {
                    let prev = &track.lines[pi];
                    if prev.is_duet_secondary != line.is_duet_secondary
                        && t < prev.vocal_end_sec() + tail + 0.15
                    {
                        if let Some(d) = words_active_or_settling(&prev.words, t, tail) {
                            consider(d);
                        }
                    }
                }
            }
        }
    }
    if let Some(next_line) = track.lines.get(idx.map_or(0, |i| i + 1)) {
        consider(clamp_wait(next_line.start_sec - t));
    }
    soonest
}

/// Combines lyric animation wake delay with optional above-taskbar z-order watch interval.
/// Returns `None` (infinite kernel sleep, 0% CPU) whenever hidden or idle with `above_taskbar == false`.
#[inline]
pub fn effective_overlay_wait_delay(
    anim_delay: Option<Duration>,
    above_taskbar: bool,
    hidden: bool,
) -> Option<Duration> {
    if hidden {
        return None;
    }
    if !above_taskbar {
        return anim_delay;
    }
    match anim_delay {
        Some(d) => Some(d.min(ABOVE_TASKBAR_WATCH_INTERVAL)),
        None => Some(ABOVE_TASKBAR_WATCH_INTERVAL),
    }
}

fn clamp_wait(sec: f64) -> Duration {
    Duration::from_secs_f64(sec.max(0.0))
        .max(FRAME_INTERVAL)
        .min(MAX_STATIC_WAIT)
}

/// `"Title - Artist"`, `"Title"`, or the localized placeholder when nothing is playing.
pub fn title_artist_line(title: &str, artist: &str) -> String {
    let (t, a) = (title.trim(), artist.trim());
    match (t.is_empty(), a.is_empty()) {
        (true, _) => crate::i18n::translate_ui_text("AM Light 桌面歌词").into_owned(),
        (false, true) => t.to_string(),
        (false, false) => format!("{t} - {a}"),
    }
}

// ============================================================================================
// Snapshot (main thread -> overlay thread)
// ============================================================================================

/// Line-change transition animation style for Desktop Lyrics.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default, serde::Serialize, serde::Deserialize)]
pub enum DesktopLyricsLineTransition {
    /// Smooth vertical glide + crossfade + subtle scale-in settle with staggered secondary reveal.
    #[default]
    SlideFade,
    /// Pure opacity crossfade without vertical displacement.
    Crossfade,
    /// Instant line switch with no transition animation.
    Off,
}

impl DesktopLyricsLineTransition {
    pub const ALL: [Self; 3] = [Self::SlideFade, Self::Crossfade, Self::Off];

    #[inline]
    pub const fn label(self) -> &'static str {
        match self {
            Self::SlideFade => "滑动淡入",
            Self::Crossfade => "柔和淡化",
            Self::Off => "关闭",
        }
    }

    #[inline]
    pub const fn duration_sec(self) -> f32 {
        match self {
            Self::SlideFade => 0.34,
            Self::Crossfade => 0.28,
            Self::Off => 0.0,
        }
    }
}

/// Lyrics-page motion & typography dynamics synced directly into floating desktop lyrics so
/// per-word/per-character float, emphasis scaling, frontier wave, and refresh cadence match 1:1.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DesktopLyricsMotionSync {
    pub lift_distance: LyricsLiftDistance,
    pub latin_by_word: bool,
    pub latin_long_word_float: bool,
    pub frontier_wave: bool,
    pub cjk_wave_shear: bool,
    pub auto_emphasis: bool,
    pub tagged_emphasis_fx: LyricsEmphasisEffectConfig,
    pub auto_emphasis_fx: LyricsEmphasisEffectConfig,
    pub non_emphasis_effect: NonEmphasisLyricsEffect,
    pub end_hold_glow: bool,
    /// Target refresh cadence in Hz (`30..=144`), synced from display refresh rate & lyrics FPS cap.
    pub target_fps_hz: u32,
}

impl Default for DesktopLyricsMotionSync {
    fn default() -> Self {
        Self {
            lift_distance: LyricsLiftDistance::Large,
            latin_by_word: true,
            latin_long_word_float: true,
            frontier_wave: true,
            cjk_wave_shear: false,
            auto_emphasis: true,
            tagged_emphasis_fx: LyricsEmphasisEffectConfig::all_on(),
            auto_emphasis_fx: LyricsEmphasisEffectConfig::all_on(),
            non_emphasis_effect: NonEmphasisLyricsEffect::None,
            end_hold_glow: false,
            target_fps_hz: 60,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DesktopLyricsStyle {
    pub font_size: f32,
    pub font_weight: u16,
    pub opacity: f32,
    pub show_translation: bool,
    pub show_romaji: bool,
    pub single_line: bool,
    pub align: DesktopLyricsAlign,
    pub locked: bool,
    pub above_taskbar: bool,
    /// Effective sung highlight RGB (from custom sung color or global theme/backend accent).
    pub accent: [u8; 3],
    /// Effective unsung lyric text RGB (defaults to crisp white `[245, 245, 250]`).
    pub unsung_color: [u8; 3],
    pub outline_enabled: bool,
    pub float_enabled: bool,
    pub glow_enabled: bool,
    pub glow_intensity: f32,
    pub multi_vocal_enabled: bool,
    pub line_transition: DesktopLyricsLineTransition,
    pub reduce_motion: bool,
    pub animation_speed: f32,
    pub lyrics_motion: DesktopLyricsMotionSync,
}

impl Default for DesktopLyricsStyle {
    fn default() -> Self {
        Self {
            font_size: FONT_SIZE_DEFAULT,
            font_weight: FONT_WEIGHT_DEFAULT,
            opacity: OPACITY_DEFAULT,
            show_translation: true,
            show_romaji: true,
            single_line: false,
            align: DesktopLyricsAlign::Center,
            locked: false,
            above_taskbar: false,
            accent: [250, 45, 72],
            unsung_color: DEFAULT_UNSUNG_RGB,
            outline_enabled: true,
            float_enabled: true,
            glow_enabled: true,
            glow_intensity: GLOW_INTENSITY_DEFAULT,
            multi_vocal_enabled: true,
            line_transition: DesktopLyricsLineTransition::SlideFade,
            reduce_motion: false,
            animation_speed: 1.0,
            lyrics_motion: DesktopLyricsMotionSync::default(),
        }
    }
}

/// Pure, unit-testable kinematics for a desktop lyrics line-change transition at normalized
/// progress `progress ∈ [0, 1]`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LineTransitionKinematics {
    pub out_alpha: f32,
    pub out_dy: f32,
    pub out_scale: f32,
    pub in_alpha: f32,
    pub in_dy: f32,
    pub in_scale: f32,
    pub sec_in_alpha: f32,
    pub sec_in_dy: f32,
}

#[inline]
pub fn eval_line_transition_kinematics(
    progress: f32,
    direction: i8,
    mode: DesktopLyricsLineTransition,
    font_size: f32,
) -> LineTransitionKinematics {
    eval_line_transition_kinematics_ex(
        progress,
        direction,
        mode,
        font_size,
        false,
        (clamp_font_size(font_size) * 0.44).clamp(9.0, 20.0),
    )
}

/// Extended kinematics supporting lyrics-page style roll-up where the previous secondary line
/// moves seamlessly into the primary line slot without fading to zero.
#[inline]
pub fn eval_line_transition_kinematics_ex(
    progress: f32,
    direction: i8,
    mode: DesktopLyricsLineTransition,
    font_size: f32,
    promote_from_secondary: bool,
    line_step_dip: f32,
) -> LineTransitionKinematics {
    let p = if progress.is_finite() {
        progress.clamp(0.0, 1.0)
    } else {
        1.0
    };
    if mode == DesktopLyricsLineTransition::Off || p >= 0.999 {
        return LineTransitionKinematics {
            out_alpha: 0.0,
            out_dy: 0.0,
            out_scale: 1.0,
            in_alpha: 1.0,
            in_dy: 0.0,
            in_scale: 1.0,
            sec_in_alpha: 1.0,
            sec_in_dy: 0.0,
        };
    }
    let smoothstep = |edge0: f32, edge1: f32, x: f32| -> f32 {
        let u = ((x - edge0) / (edge1 - edge0).max(1e-4)).clamp(0.0, 1.0);
        u * u * (3.0 - 2.0 * u)
    };
    match mode {
        DesktopLyricsLineTransition::Crossfade => LineTransitionKinematics {
            out_alpha: (1.0 - p).powf(1.85),
            out_dy: 0.0,
            out_scale: 1.0,
            in_alpha: smoothstep(0.0, 0.85, p),
            in_dy: 0.0,
            in_scale: 1.0,
            sec_in_alpha: smoothstep(0.06, 0.94, p),
            sec_in_dy: 0.0,
        },
        DesktopLyricsLineTransition::SlideFade => {
            let dir = match direction.cmp(&0) {
                std::cmp::Ordering::Less => -1.0f32,
                std::cmp::Ordering::Greater => 1.0f32,
                std::cmp::Ordering::Equal => 0.0f32,
            };
            let inv = 1.0 - p;
            let ease_cubic = 1.0 - inv * inv * inv;
            let ease_quint = 1.0 - inv * inv * inv * inv * inv;
            let p_sec = ((p - 0.08) / 0.92).clamp(0.0, 1.0);
            let inv_sec = 1.0 - p_sec;
            let ease_sec = 1.0 - inv_sec * inv_sec * inv_sec;
            if promote_from_secondary && dir > 0.0 {
                let step = line_step_dip.max((clamp_font_size(font_size) * 0.95).max(18.0));
                LineTransitionKinematics {
                    out_alpha: (1.0 - p).powf(2.0),
                    out_dy: -step * ease_cubic,
                    out_scale: 1.0 - 0.05 * ease_cubic,
                    // Seamless hand-off from the second line's resting alpha (0.86) to primary (1.0)
                    in_alpha: 0.86 + 0.14 * ease_cubic,
                    in_dy: step * (1.0 - ease_quint),
                    in_scale: 0.90 + 0.10 * ease_cubic,
                    sec_in_alpha: smoothstep(0.0, 0.85, p_sec),
                    sec_in_dy: (step * 0.72) * (1.0 - ease_sec),
                }
            } else {
                let dist = (clamp_font_size(font_size) * 0.44).clamp(9.0, 20.0);
                LineTransitionKinematics {
                    out_alpha: (1.0 - p).powf(2.15),
                    out_dy: -dir * dist * ease_cubic,
                    out_scale: 1.0 - 0.032 * ease_cubic,
                    in_alpha: smoothstep(0.0, 0.45, p),
                    in_dy: dir * dist * (1.0 - ease_quint),
                    in_scale: 0.965 + 0.035 * ease_cubic,
                    sec_in_alpha: smoothstep(0.0, 0.78, p_sec),
                    sec_in_dy: dir * (dist * 0.72) * (1.0 - ease_sec),
                }
            }
        }
        DesktopLyricsLineTransition::Off => unreachable!(),
    }
}

/// Optional outgoing-line payload rendered alongside the incoming frame during a line-change transition.
pub struct LineTransitionDraw<'a> {
    pub outgoing_primary: &'a str,
    pub outgoing_secondary: Option<&'a str>,
    pub outgoing_romaji: Option<&'a str>,
    pub outgoing_secondary_is_translation: bool,
    pub outgoing_primary_is_duet_secondary: bool,
    pub outgoing_primary_is_rtl: bool,
    pub outgoing_secondary_is_duet_secondary: bool,
    pub outgoing_secondary_is_rtl: bool,
    pub outgoing_was_sung: bool,
    /// Lyric line behind `outgoing_primary`, for its language fonts.
    pub outgoing_line: Option<&'a DesktopLyricLine>,
    pub promote_from_secondary: bool,
    pub progress: f32,
    pub direction: i8,
    pub mode: DesktopLyricsLineTransition,
    /// When `Some`, overrides polynomial progress kinematics with continuous 2nd-order `Spring1D`
    /// line scroll, scale, opacity, and 50ms cascade stagger matching `LyricsAnimator`.
    pub spring_override: Option<LineTransitionKinematics>,
}

/// Optional live per-unit `Spring1D::char_lift` offsets supplied by [`DesktopLyricsSpringEngine`].
#[derive(Default)]
pub struct LiveWordLiftValues<'a> {
    pub primary: &'a [f32],
    pub secondary: &'a [f32],
    pub tertiary: &'a [f32],
    /// Monotonic word-clamped lyric time (already including `+SWEEP_HEADSTART_SEC`).
    pub primary_word_time_sec: Option<f64>,
    pub secondary_word_time_sec: Option<f64>,
    pub tertiary_word_time_sec: Option<f64>,
}

/// Size of a line in the second row relative to its size in the main row. A long line is shrunk to
/// `text_w` in the main row, so it grows less (or not at all) on its way up.
pub fn promoted_size_ratio(secondary_w: f32, font_ratio: f32, text_w: f32) -> f32 {
    if secondary_w <= 0.0 {
        return font_ratio;
    }
    let main_w = (secondary_w / font_ratio).min(text_w.max(secondary_w));
    (secondary_w / main_w).clamp(font_ratio, 1.0)
}

/// Smallest scale a line is drawn at during a line change (the second line's size is 0.62).
const MIN_LINE_SCALE: f32 = 0.5;

/// Continuous 2nd-order `Spring1D` motion engine mirroring `LyricsAnimator` (`src/lyrics.rs`):
/// - `Spring1D::line_change` (`k=92, c=19.2`, critically damped cushion settle) for vertical scroll
/// - `Spring1D::new(_, 1.0, 108.0, 17.5)` for organic focus scale
/// - `Spring1D::new(_, 1.0, 115.0, 18.8)` for focus opacity blend
/// - `LyricsAnimator::LINE_DELAY_SEC` (`50ms`) cascade stagger on the incoming secondary line
/// - `Spring1D::char_lift` (`k=135, c=18.2`, buoyant ~190ms rise) per singing word/character
pub struct DesktopLyricsSpringEngine {
    pub in_y: Spring1D,
    pub in_scale: Spring1D,
    pub in_alpha: Spring1D,
    pub out_y: Spring1D,
    pub out_scale: Spring1D,
    pub out_alpha: Spring1D,
    pub sec_y: Spring1D,
    pub sec_pending_y: f32,
    pub sec_stagger_rem: f32,
    pub sec_alpha: Spring1D,
    pub primary_lifts: Vec<Spring1D>,
    pub secondary_lifts: Vec<Spring1D>,
    pub tertiary_lifts: Vec<Spring1D>,
    pub primary_line_key: Option<(usize, usize, usize)>,
    pub secondary_line_key: Option<(usize, usize, usize)>,
    pub tertiary_line_key: Option<(usize, usize, usize)>,
    pub max_word_t_primary: f64,
    pub max_word_t_secondary: f64,
    pub max_word_t_tertiary: f64,
    pub has_outgoing: bool,
}

impl Default for DesktopLyricsSpringEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl DesktopLyricsSpringEngine {
    pub fn new() -> Self {
        Self {
            in_y: Spring1D::line_change(0.0),
            in_scale: Spring1D::new(1.0, 1.0, 108.0, 17.5),
            in_alpha: Spring1D::new(1.0, 1.0, 115.0, 18.8),
            out_y: Spring1D::line_change(0.0),
            out_scale: Spring1D::new(1.0, 1.0, 108.0, 17.5),
            out_alpha: Spring1D::new(0.0, 1.0, 115.0, 18.8),
            sec_y: Spring1D::line_change(0.0),
            sec_pending_y: 0.0,
            sec_stagger_rem: 0.0,
            sec_alpha: Spring1D::new(1.0, 1.0, 115.0, 18.8),
            primary_lifts: Vec::new(),
            secondary_lifts: Vec::new(),
            tertiary_lifts: Vec::new(),
            primary_line_key: None,
            secondary_line_key: None,
            tertiary_line_key: None,
            max_word_t_primary: -1.0,
            max_word_t_secondary: -1.0,
            max_word_t_tertiary: -1.0,
            has_outgoing: false,
        }
    }

    pub fn snap_settled(&mut self) {
        self.in_y.snap(0.0);
        self.in_scale.snap(1.0);
        self.in_alpha.snap(1.0);
        self.out_y.snap(0.0);
        self.out_scale.snap(1.0);
        self.out_alpha.snap(0.0);
        self.sec_y.snap(0.0);
        self.sec_pending_y = 0.0;
        self.sec_stagger_rem = 0.0;
        self.sec_alpha.snap(1.0);
        self.has_outgoing = false;
    }

    pub fn trigger_line_change(
        &mut self,
        mode: DesktopLyricsLineTransition,
        direction: i8,
        promote_from_secondary: bool,
        line_step_dip: f32,
        font_size: f32,
        reduce_motion: bool,
    ) {
        if reduce_motion || mode == DesktopLyricsLineTransition::Off {
            self.snap_settled();
            return;
        }
        let dir = match direction.cmp(&0) {
            std::cmp::Ordering::Less => -1.0f32,
            std::cmp::Ordering::Greater => 1.0f32,
            std::cmp::Ordering::Equal => 0.0f32,
        };
        let step = line_step_dip.max((clamp_font_size(font_size) * 0.95).max(18.0));
        let prev_in_y = self.in_y.value;
        let prev_in_vel = self.in_y.velocity;
        let prev_sec_y = self.sec_y.value;
        let prev_sec_vel = self.sec_y.velocity;

        match mode {
            DesktopLyricsLineTransition::Crossfade => {
                self.out_y.snap(0.0);
                self.out_scale.snap(1.0);
                self.out_alpha.snap(1.0);
                self.out_alpha.target = 0.0;
                self.in_y.snap(0.0);
                self.in_scale.snap(1.0);
                self.in_alpha.snap(0.0);
                self.in_alpha.target = 1.0;
                self.sec_y.snap(0.0);
                self.sec_pending_y = 0.0;
                self.sec_stagger_rem = 0.0;
                self.sec_alpha.snap(0.0);
                self.sec_alpha.target = 1.0;
            }
            DesktopLyricsLineTransition::SlideFade => {
                // Outgoing primary continues organically from wherever row 1 currently sits!
                self.out_y.value = prev_in_y;
                self.out_y.velocity = prev_in_vel;
                self.out_scale.value = self.in_scale.value;
                self.out_scale.velocity = self.in_scale.velocity;
                self.out_alpha.value = self.in_alpha.value.clamp(0.35, 1.0);
                self.out_alpha.velocity = 0.0;
                self.out_alpha.target = 0.0;

                if promote_from_secondary && dir > 0.0 {
                    // Row 2 literally promotes upward into Row 1 with continuous position & velocity!
                    self.out_y.target = -step;
                    self.out_scale.target = LyricsAnimator::DESELECTED_SCALE;

                    self.in_y.value = step + prev_sec_y;
                    self.in_y.velocity = prev_sec_vel;
                    self.in_y.target = 0.0;
                    self.in_scale.value = 0.91;
                    self.in_scale.velocity = 0.0;
                    self.in_scale.target = 1.0;
                    // Never flash blank: hand off cleanly from secondary resting alpha (0.88) -> 1.0
                    self.in_alpha.value = 0.88;
                    self.in_alpha.velocity = 0.0;
                    self.in_alpha.target = 1.0;

                    // New secondary enters with exact Lyrics Page 50ms cascade wave stagger!
                    self.sec_y.value = step * 0.72;
                    self.sec_y.velocity = 0.0;
                    self.sec_y.target = step * 0.72;
                    self.sec_pending_y = 0.0;
                    self.sec_stagger_rem = LyricsAnimator::LINE_DELAY_SEC;
                    self.sec_alpha.value = 0.0;
                    self.sec_alpha.velocity = 0.0;
                    self.sec_alpha.target = 1.0;
                } else {
                    let dist = (clamp_font_size(font_size) * 0.48).clamp(11.0, 22.0);
                    self.out_y.target = -dir * dist;
                    self.out_scale.target = LyricsAnimator::DESELECTED_SCALE;

                    self.in_y.value = dir * dist;
                    self.in_y.velocity = 0.0;
                    self.in_y.target = 0.0;
                    self.in_scale.value = LyricsAnimator::DESELECTED_SCALE;
                    self.in_scale.velocity = 0.0;
                    self.in_scale.target = 1.0;
                    self.in_alpha.value = 0.0;
                    self.in_alpha.velocity = 0.0;
                    self.in_alpha.target = 1.0;

                    self.sec_y.value = dir * dist * 0.72;
                    self.sec_y.velocity = 0.0;
                    self.sec_y.target = dir * dist * 0.72;
                    self.sec_pending_y = 0.0;
                    self.sec_stagger_rem = LyricsAnimator::LINE_DELAY_SEC;
                    self.sec_alpha.value = 0.0;
                    self.sec_alpha.velocity = 0.0;
                    self.sec_alpha.target = 1.0;
                }
            }
            DesktopLyricsLineTransition::Off => unreachable!(),
        }
        self.has_outgoing = true;
    }

    /// Starts the promoted line at the size it had as the second line, so it grows into place
    /// instead of jumping. Call after [`Self::trigger_line_change`].
    pub fn grow_promoted_line_from(&mut self, size_ratio: f32) {
        self.in_scale.value = size_ratio.clamp(MIN_LINE_SCALE, 1.0);
    }

    /// Carries the lift of the sung words over to the outgoing line, which is drawn as one piece.
    /// Call after [`Self::trigger_line_change`].
    pub fn carry_outgoing_lift(&mut self, lift: f32) {
        self.out_y.value += lift;
        self.out_y.target += lift;
    }

    /// Mean lift of the words of the line that is on screen now.
    pub fn mean_primary_lift(&self) -> f32 {
        if self.primary_lifts.is_empty() {
            return 0.0;
        }
        self.primary_lifts.iter().map(|sp| sp.value).sum::<f32>() / self.primary_lifts.len() as f32
    }

    /// Only the second line changes (translation switched, a background vocal comes or goes):
    /// crossfades it in place while the main line keeps still.
    pub fn trigger_secondary_change(&mut self) {
        self.out_y.snap(0.0);
        self.out_scale.snap(1.0);
        self.out_alpha.snap(self.sec_alpha.value.clamp(0.0, 1.0));
        self.out_alpha.target = 0.0;
        self.sec_alpha.snap(0.0);
        self.sec_alpha.target = 1.0;
        self.has_outgoing = true;
    }

    pub fn step_line_springs(&mut self, anim_dt: f32, reduce_motion: bool) {
        if reduce_motion {
            self.snap_settled();
            return;
        }
        if self.sec_stagger_rem > 0.0 {
            self.sec_stagger_rem = (self.sec_stagger_rem - anim_dt).max(0.0);
            if self.sec_stagger_rem <= 0.0 {
                self.sec_y.target = self.sec_pending_y;
            }
        } else {
            self.sec_y.target = self.sec_pending_y;
        }
        self.in_y.step(anim_dt);
        self.in_scale.step(anim_dt);
        self.in_alpha.step(anim_dt);
        self.out_y.step(anim_dt);
        self.out_scale.step(anim_dt);
        self.out_alpha.step(anim_dt);
        self.sec_y.step(anim_dt);
        self.sec_alpha.step(anim_dt);
        if self.has_outgoing
            && self.out_alpha.value <= 0.004
            && self.in_y.is_settled()
            && self.sec_y.is_settled()
            && self.sec_stagger_rem <= 0.0
            && self.in_scale.is_settled_norm()
            && self.in_alpha.is_settled_norm()
            && self.sec_alpha.is_settled_norm()
        {
            self.has_outgoing = false;
            self.out_alpha.snap(0.0);
        }
    }

    pub fn line_kinematics(&self) -> LineTransitionKinematics {
        LineTransitionKinematics {
            out_alpha: if self.has_outgoing {
                self.out_alpha.value.clamp(0.0, 1.0)
            } else {
                0.0
            },
            out_dy: self.out_y.value,
            out_scale: self.out_scale.value.clamp(MIN_LINE_SCALE, 1.15),
            in_alpha: self.in_alpha.value.clamp(0.0, 1.0),
            in_dy: self.in_y.value,
            in_scale: self.in_scale.value.clamp(MIN_LINE_SCALE, 1.15),
            sec_in_alpha: self.sec_alpha.value.clamp(0.0, 1.0),
            sec_in_dy: self.sec_y.value,
        }
    }

    /// Steps per-character/word `Spring1D::char_lift` springs using the exact `LyricsAnimator::step`
    /// headstart (`+0.10s`), monotonic `<0.80s` anti-jitter clamp, smooth 35-65ms entry ramp, and
    /// persistent buoyant active-line lift. Returns the clamped `t_word` for synchronized sweep.
    pub fn step_word_lifts(
        &mut self,
        is_primary: bool,
        line_key: Option<(usize, usize, usize)>,
        units: &[LyricCharUnit],
        playhead_sec: f64,
        font_size: f32,
        lift_scale: f32,
        float_enabled: bool,
        reduce_motion: bool,
        anim_dt: f32,
    ) -> f64 {
        let (lifts, stored_key, max_t) = if is_primary {
            (&mut self.primary_lifts, &mut self.primary_line_key, &mut self.max_word_t_primary)
        } else {
            (&mut self.secondary_lifts, &mut self.secondary_line_key, &mut self.max_word_t_secondary)
        };
        if *stored_key != line_key || lifts.len() != units.len() {
            *stored_key = line_key;
            *lifts = vec![Spring1D::char_lift(0.0); units.len()];
            *max_t = -1.0;
        }
        let raw_tw = playhead_sec + LyricsAnimator::SWEEP_HEADSTART_SEC;
        let t_word = if *max_t >= 0.0 && raw_tw < *max_t && (*max_t - raw_tw) < 0.80 {
            *max_t
        } else {
            *max_t = raw_tw;
            raw_tw
        };
        if !float_enabled || reduce_motion || units.is_empty() {
            for sp in lifts.iter_mut() {
                sp.snap(0.0);
            }
            return t_word;
        }
        let size_scale = (clamp_font_size(font_size) / FONT_SIZE_DEFAULT).clamp(0.75, 1.45);
        let char_lift_dist = LyricsAnimator::CHAR_LIFT_PX * lift_scale.clamp(0.0, 1.0) * size_scale;
        for (idx, cu) in units.iter().enumerate() {
            let target = if t_word > cu.start_sec {
                let ramp = (cu.end_sec - cu.start_sec).clamp(0.035, 0.065);
                let u = ((t_word - cu.start_sec) / ramp).clamp(0.0, 1.0) as f32;
                -char_lift_dist * (u * u * (3.0 - 2.0 * u))
            } else {
                0.0
            };
            let sp = &mut lifts[idx];
            sp.target = target;
            if target != 0.0 || sp.value.abs() > 1e-4 || sp.velocity.abs() > 1e-4 {
                sp.step(anim_dt);
                if target == 0.0 && sp.value.abs() <= 1e-4 && sp.velocity.abs() <= 1e-4 {
                    sp.snap(0.0);
                }
            }
        }
        t_word
    }

    pub fn step_tertiary_word_lifts(
        &mut self,
        line_key: Option<(usize, usize, usize)>,
        units: &[LyricCharUnit],
        playhead_sec: f64,
        font_size: f32,
        lift_scale: f32,
        float_enabled: bool,
        reduce_motion: bool,
        anim_dt: f32,
    ) -> f64 {
        let (lifts, stored_key, max_t) = (
            &mut self.tertiary_lifts,
            &mut self.tertiary_line_key,
            &mut self.max_word_t_tertiary,
        );
        if *stored_key != line_key || lifts.len() != units.len() {
            *stored_key = line_key;
            *lifts = vec![Spring1D::char_lift(0.0); units.len()];
            *max_t = -1.0;
        }
        let raw_tw = playhead_sec + LyricsAnimator::SWEEP_HEADSTART_SEC;
        let t_word = if *max_t >= 0.0 && raw_tw < *max_t && (*max_t - raw_tw) < 0.80 {
            *max_t
        } else {
            *max_t = raw_tw;
            raw_tw
        };
        if !float_enabled || reduce_motion || units.is_empty() {
            for sp in lifts.iter_mut() {
                sp.snap(0.0);
            }
            return t_word;
        }
        let size_scale = (clamp_font_size(font_size) / FONT_SIZE_DEFAULT).clamp(0.75, 1.45);
        let char_lift_dist = LyricsAnimator::CHAR_LIFT_PX * lift_scale.clamp(0.0, 1.0) * size_scale;
        for (idx, cu) in units.iter().enumerate() {
            let target = if t_word > cu.start_sec {
                let ramp = (cu.end_sec - cu.start_sec).clamp(0.035, 0.065);
                let u = ((t_word - cu.start_sec) / ramp).clamp(0.0, 1.0) as f32;
                -char_lift_dist * (u * u * (3.0 - 2.0 * u))
            } else {
                0.0
            };
            let sp = &mut lifts[idx];
            sp.target = target;
            if target != 0.0 || sp.value.abs() > 1e-4 || sp.velocity.abs() > 1e-4 {
                sp.step(anim_dt);
                if target == 0.0 && sp.value.abs() <= 1e-4 && sp.velocity.abs() <= 1e-4 {
                    sp.snap(0.0);
                }
            }
        }
        t_word
    }

    pub fn tertiary_lift_values(&self) -> Vec<f32> {
        self.tertiary_lifts.iter().map(|sp| sp.value).collect()
    }

    pub fn has_active_motion(&self) -> bool {
        self.has_outgoing
            || self.sec_stagger_rem > 0.0
            || !self.in_y.is_settled()
            || !self.sec_y.is_settled()
            || !self.in_scale.is_settled_norm()
            || !self.in_alpha.is_settled_norm()
            || !self.sec_alpha.is_settled_norm()
            || self.primary_lifts.iter().any(|sp| {
                (sp.value - sp.target).abs() > 0.015 || sp.velocity.abs() > 0.05
            })
            || self.secondary_lifts.iter().any(|sp| {
                (sp.value - sp.target).abs() > 0.015 || sp.velocity.abs() > 0.05
            })
            || self.tertiary_lifts.iter().any(|sp| {
                (sp.value - sp.target).abs() > 0.015 || sp.velocity.abs() > 0.05
            })
    }

    pub fn primary_lift_values(&self) -> Vec<f32> {
        self.primary_lifts.iter().map(|sp| sp.value).collect()
    }

    pub fn secondary_lift_values(&self) -> Vec<f32> {
        self.secondary_lifts.iter().map(|sp| sp.value).collect()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DesktopLyricsFonts {
    pub base_path: String,
    pub base_family: String,
    pub latin_path: String,
    pub latin_family: String,
    pub language_fonts: Vec<LanguageLyricsFont>,
}

#[derive(Clone, Debug)]
pub struct DesktopLyricsSnapshot {
    pub track: Option<Arc<DesktopLyricsTrack>>,
    pub title_artist: String,
    pub playing: bool,
    pub volume: f32,
    pub anchor_sec: f64,
    pub anchor_at: Instant,
    pub style: DesktopLyricsStyle,
    pub fonts: DesktopLyricsFonts,
    /// Persisted top-left screen position (`None` = default placement).
    pub pos: Option<[i32; 2]>,
    /// Bumped by the main thread when `pos` must be re-applied (reset). Overlay-originated moves
    /// update `pos` without bumping, so the overlay never fights its own drag.
    pub pos_epoch: u64,
}

impl DesktopLyricsSnapshot {
    pub fn position_at(&self, now: Instant) -> f64 {
        if self.playing {
            self.anchor_sec + now.saturating_duration_since(self.anchor_at).as_secs_f64()
        } else {
            self.anchor_sec
        }
    }
}

/// Returns `true` only when the overlay would render something different from `prev`.
/// Re-anchoring the same clock (periodic SMTC resyncs) is skipped.
pub fn snapshot_needs_push(prev: Option<&DesktopLyricsSnapshot>, next: &DesktopLyricsSnapshot) -> bool {
    let Some(p) = prev else {
        return true;
    };
    let same_track = match (&p.track, &next.track) {
        (None, None) => true,
        (Some(a), Some(b)) => Arc::ptr_eq(a, b),
        _ => false,
    };
    if !same_track
        || p.title_artist != next.title_artist
        || p.playing != next.playing
        || (p.volume - next.volume).abs() > 0.004
        || p.style != next.style
        || p.fonts != next.fonts
        || p.pos != next.pos
        || p.pos_epoch != next.pos_epoch
    {
        return true;
    }
    let at = p.anchor_at.max(next.anchor_at);
    (p.position_at(at) - next.position_at(at)).abs() > CLOCK_RESYNC_TOLERANCE_SEC
}

/// Inputs the main UI hands to [`DesktopLyricsBridge::sync`] once per loop iteration.
pub struct DesktopLyricsInputs<'a> {
    pub enabled: bool,
    /// `0` in unit tests: snapshots are tracked but no window thread is spawned.
    pub main_hwnd: usize,
    pub lyrics: Option<&'a ParsedLyrics>,
    /// Cheap identity of `lyrics` (revision counter + allocation identity).
    pub lyrics_key: (u64, usize, usize),
    pub title: &'a str,
    pub artist: &'a str,
    pub playing: bool,
    pub volume: f32,
    pub anchor_sec: f64,
    pub anchor_at: Instant,
    pub style: DesktopLyricsStyle,
    pub fonts: DesktopLyricsFonts,
    pub pos: Option<[i32; 2]>,
}

/// Main-thread owner of the overlay: converts lyrics once per change, dedupes snapshots and
/// spawns/tears down the overlay thread with the enabled setting.
#[derive(Default)]
pub struct DesktopLyricsBridge {
    handle: Option<DesktopLyricsHandle>,
    track_cache: Option<((u64, usize, usize), Option<Arc<DesktopLyricsTrack>>)>,
    last_pushed: Option<DesktopLyricsSnapshot>,
    push_count: u64,
    pos_epoch: u64,
}

fn title_artist_matches(existing: &str, title: &str, artist: &str) -> bool {
    let (t, a) = (title.trim(), artist.trim());
    match (t.is_empty(), a.is_empty()) {
        (true, _) => existing == crate::i18n::translate_ui_text("AM Light 桌面歌词").as_ref(),
        (false, true) => existing == t,
        (false, false) => {
            existing.len() == t.len() + 3 + a.len()
                && existing.starts_with(t)
                && existing.as_bytes().get(t.len()..t.len() + 3) == Some(b" - ")
                && existing.ends_with(a)
        }
    }
}

impl DesktopLyricsBridge {
    /// Tears down the overlay bridge immediately with zero snapshot allocations.
    pub fn disable(&mut self) {
        self.handle = None;
        self.last_pushed = None;
        self.track_cache = None;
    }

    pub fn sync(&mut self, inp: DesktopLyricsInputs<'_>) -> bool {
        if !inp.enabled {
            self.disable();
            return false;
        }
        let style = DesktopLyricsStyle {
            font_size: clamp_font_size(inp.style.font_size),
            font_weight: clamp_font_weight(inp.style.font_weight),
            opacity: clamp_opacity(inp.style.opacity),
            glow_intensity: clamp_glow_intensity(inp.style.glow_intensity),
            animation_speed: if inp.style.animation_speed.is_finite() {
                inp.style.animation_speed.clamp(0.5, 2.0)
            } else {
                1.0
            },
            ..inp.style
        };
        let vol = inp.volume.clamp(0.0, 1.0);
        if let Some(prev) = self.last_pushed.as_ref() {
            let track_cached_same = self
                .track_cache
                .as_ref()
                .is_some_and(|(k, tr)| {
                    *k == inp.lyrics_key
                        && match (&prev.track, tr) {
                            (None, None) => true,
                            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
                            _ => false,
                        }
                });
            if track_cached_same
                && title_artist_matches(&prev.title_artist, inp.title, inp.artist)
                && prev.playing == inp.playing
                && (prev.volume - vol).abs() <= 0.004
                && prev.style == style
                && prev.fonts == inp.fonts
                && prev.pos == inp.pos
                && prev.pos_epoch == self.pos_epoch
            {
                let at = prev.anchor_at.max(inp.anchor_at);
                let next_pos = if inp.playing {
                    inp.anchor_sec + at.saturating_duration_since(inp.anchor_at).as_secs_f64()
                } else {
                    inp.anchor_sec
                };
                if (prev.position_at(at) - next_pos).abs() <= CLOCK_RESYNC_TOLERANCE_SEC {
                    return false;
                }
            }
        }
        let track = match &self.track_cache {
            Some((key, track)) if *key == inp.lyrics_key => track.clone(),
            _ => {
                let track = inp
                    .lyrics
                    .map(DesktopLyricsTrack::from_parsed)
                    .filter(|t| !t.lines.is_empty())
                    .map(Arc::new);
                self.track_cache = Some((inp.lyrics_key, track.clone()));
                track
            }
        };
        let title_artist = match &self.last_pushed {
            Some(p) if title_artist_matches(&p.title_artist, inp.title, inp.artist) => {
                p.title_artist.clone()
            }
            _ => title_artist_line(inp.title, inp.artist),
        };
        let snap = DesktopLyricsSnapshot {
            track,
            title_artist,
            playing: inp.playing,
            volume: vol,
            anchor_sec: inp.anchor_sec,
            anchor_at: inp.anchor_at,
            style,
            fonts: inp.fonts,
            pos: inp.pos,
            pos_epoch: self.pos_epoch,
        };
        if !snapshot_needs_push(self.last_pushed.as_ref(), &snap) {
            return false;
        }
        match &self.handle {
            Some(h) => h.push(snap.clone()),
            None if inp.main_hwnd != 0 => {
                self.handle = DesktopLyricsHandle::spawn(inp.main_hwnd, snap.clone());
            }
            None => {}
        }
        self.last_pushed = Some(snap);
        self.push_count += 1;
        true
    }

    /// Forces the overlay to re-apply the persisted position (used by "reset position").
    pub fn bump_pos_epoch(&mut self) {
        self.pos_epoch = self.pos_epoch.wrapping_add(1);
    }

    /// Records a drag-committed position from the overlay without echoing a snapshot back.
    pub fn record_overlay_pos(&mut self, pos: [i32; 2]) {
        if let Some(last) = self.last_pushed.as_mut() {
            last.pos = Some(pos);
        }
    }

    pub fn push_count(&self) -> u64 {
        self.push_count
    }

    pub fn last_pushed(&self) -> Option<&DesktopLyricsSnapshot> {
        self.last_pushed.as_ref()
    }

    pub fn is_window_running(&self) -> bool {
        self.handle.is_some()
    }
}

// ============================================================================================
// Geometry
// ============================================================================================

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScreenRect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl ScreenRect {
    fn from_rect(r: RECT) -> Self {
        Self {
            left: r.left,
            top: r.top,
            right: r.right,
            bottom: r.bottom,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DipRect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl DipRect {
    #[inline]
    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.x && x < self.x + self.w && y >= self.y && y < self.y + self.h
    }
    #[inline]
    fn cx(&self) -> f32 {
        self.x + self.w * 0.5
    }
    #[inline]
    fn cy(&self) -> f32 {
        self.y + self.h * 0.5
    }
}

const PAD_X: f32 = 22.0;
const CONTROL_STRIP_H: f32 = 44.0;
const BUTTON_SIZE: f32 = 28.0;
const BUTTON_GAP: f32 = 6.0;
const UNLOCK_BADGE_PAD_X: f32 = 14.0;
const UNLOCK_BADGE_TOP: f32 = 8.0;
const BOTTOM_PAD: f32 = 12.0;

#[inline]
fn secondary_font_size(font_size: f32) -> f32 {
    (font_size * 0.62).max(13.0)
}

#[inline]
fn romaji_font_size(font_size: f32) -> f32 {
    (secondary_font_size(font_size) * 0.80).max(11.0)
}

#[inline]
fn primary_line_h(font_size: f32) -> f32 {
    font_size * 1.45
}

/// From the middle of the main line to the middle of the second line, which makes room for a
/// romanized line in between.
fn second_row_distance(font_size: f32, romaji: bool) -> f32 {
    let line1_h = primary_line_h(font_size);
    let line2_h = secondary_font_size(font_size) * 1.5;
    let line2_top = if romaji {
        line1_h - 6.0 + romaji_font_size(font_size) * 1.28 - 1.0
    } else {
        line1_h + 2.0
    };
    line2_top + (line2_h - line1_h) * 0.5
}

/// Overlay window size in DIPs for a given lyric font size (dual-line layout).
pub fn overlay_size_dip(font_size: f32) -> (f32, f32) {
    overlay_size_dip_for(font_size, false)
}

/// Overlay window size in DIPs for a given lyric font size and single/dual-line mode.
pub fn overlay_size_dip_for(font_size: f32, single_line: bool) -> (f32, f32) {
    let f = clamp_font_size(font_size);
    let w = (f * 30.0).clamp(560.0, 1400.0);
    let h = if single_line {
        CONTROL_STRIP_H + primary_line_h(f) + BOTTOM_PAD
    } else {
        CONTROL_STRIP_H + primary_line_h(f) + 2.0 + secondary_font_size(f) * 1.5 + BOTTOM_PAD
    };
    (w, h.ceil())
}

pub fn overlay_size_px(font_size: f32, scale: f32) -> (i32, i32) {
    overlay_size_px_for(font_size, false, scale)
}

pub fn overlay_size_px_for(font_size: f32, single_line: bool, scale: f32) -> (i32, i32) {
    let (w, h) = overlay_size_dip_for(font_size, single_line);
    let s = scale.max(0.5);
    ((w * s).round() as i32, (h * s).round() as i32)
}

/// Selects the monitor clamping bounds based on `above_taskbar`:
/// - `true`: full monitor bounds (`rcMonitor`), allowing placement onto/across the taskbar.
/// - `false`: work area (`rcWork`), keeping the overlay clear of the taskbar.
#[inline]
pub fn select_monitor_clamp_rect(
    monitor_rect: ScreenRect,
    work_rect: ScreenRect,
    above_taskbar: bool,
) -> ScreenRect {
    if above_taskbar {
        monitor_rect
    } else {
        work_rect
    }
}

/// Pure clamping helper for monitor bounds (`rcMonitor` when `above_taskbar == true`,
/// `rcWork` when `above_taskbar == false`).
pub fn clamp_pos_for_monitor(
    pos: [i32; 2],
    size: (i32, i32),
    virtual_rect: ScreenRect,
    monitor_rect: ScreenRect,
    work_rect: ScreenRect,
    above_taskbar: bool,
) -> [i32; 2] {
    let clamped_virt = clamp_to_rect(pos, size, virtual_rect);
    let bounds = select_monitor_clamp_rect(monitor_rect, work_rect, above_taskbar);
    clamp_to_rect(clamped_virt, size, bounds)
}

/// Clamps a window's top-left so the whole window lies inside `bounds` (left/top win when the
/// window is larger than `bounds`).
pub fn clamp_to_rect(pos: [i32; 2], size: (i32, i32), bounds: ScreenRect) -> [i32; 2] {
    let x = pos[0].min(bounds.right - size.0).max(bounds.left);
    let y = pos[1].min(bounds.bottom - size.1).max(bounds.top);
    [x, y]
}

/// Narrows the overlay to the monitor, so that its outer buttons never end up off screen.
pub fn fit_overlay_size(size: (i32, i32), bounds: ScreenRect) -> (i32, i32) {
    (size.0.min((bounds.right - bounds.left).max(1)), size.1)
}

/// Magnetic drag: pulls the window to the centre line or to an edge of `bounds` when it is within
/// `dist` pixels of it.
pub fn snap_drag_pos(pos: [i32; 2], size: (i32, i32), bounds: ScreenRect, dist: i32) -> [i32; 2] {
    let nearest = |p: i32, stops: &[i32]| {
        stops
            .iter()
            .copied()
            .filter(|s| (p - s).abs() <= dist)
            .min_by_key(|s| (p - s).abs())
            .unwrap_or(p)
    };
    let center_x = bounds.left + (bounds.right - bounds.left - size.0) / 2;
    [
        nearest(pos[0], &[center_x, bounds.left, bounds.right - size.0]),
        nearest(pos[1], &[bounds.top, bounds.bottom - size.1]),
    ]
}

/// Window top-left that keeps the grabbed point under the cursor when the window is resized in the
/// middle of a drag (another DPI on the next monitor).
pub fn drag_pos_after_resize(
    pos: [i32; 2],
    cursor: [i32; 2],
    old: (i32, i32),
    new: (i32, i32),
) -> [i32; 2] {
    let keep = |p: i32, c: i32, old: i32, new: i32| {
        c - ((c - p) as f32 * new as f32 / old.max(1) as f32).round() as i32
    };
    [
        keep(pos[0], cursor[0], old.0, new.0),
        keep(pos[1], cursor[1], old.1, new.1),
    ]
}

/// Default placement: horizontally centred, 48 px above the bottom of the primary work area.
pub fn default_overlay_pos(work: ScreenRect, size: (i32, i32)) -> [i32; 2] {
    let x = work.left + (work.right - work.left - size.0) / 2;
    let y = work.bottom - size.1 - 48;
    clamp_to_rect([x, y], size, work)
}

/// Window top-left while dragging: origin moved by the cursor delta since mouse-down.
#[inline]
pub fn drag_window_pos(origin: [i32; 2], press_cursor: [i32; 2], cursor: [i32; 2]) -> [i32; 2] {
    [
        origin[0] + (cursor[0] - press_cursor[0]),
        origin[1] + (cursor[1] - press_cursor[1]),
    ]
}

/// Keeps the window horizontally centred and top-anchored when its size changes.
#[inline]
pub fn resize_anchor_pos(pos: [i32; 2], old: (i32, i32), new: (i32, i32)) -> [i32; 2] {
    [pos[0] + (old.0 - new.0) / 2, pos[1]]
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum OverlayButton {
    Prev,
    PlayPause,
    Next,
    ToggleTranslation,
    ToggleSingleLine,
    Settings,
    Close,
    Lock,
    Mute,
}

impl OverlayButton {
    pub const ALL: [Self; 9] = [
        Self::Prev,
        Self::PlayPause,
        Self::Next,
        Self::ToggleTranslation,
        Self::ToggleSingleLine,
        Self::Settings,
        Self::Close,
        Self::Lock,
        Self::Mute,
    ];

    pub fn command(self) -> DesktopLyricsCommand {
        match self {
            Self::Prev => DesktopLyricsCommand::Prev,
            Self::PlayPause => DesktopLyricsCommand::PlayPause,
            Self::Next => DesktopLyricsCommand::Next,
            Self::ToggleTranslation => DesktopLyricsCommand::ToggleTranslation,
            Self::ToggleSingleLine => DesktopLyricsCommand::ToggleSingleLine,
            Self::Settings => DesktopLyricsCommand::OpenSettings,
            Self::Close => DesktopLyricsCommand::Close,
            Self::Lock => DesktopLyricsCommand::Lock,
            Self::Mute => DesktopLyricsCommand::SetVolume,
        }
    }
}

/// Top-right padlock badge rect (shared by unlocked toolbar `Lock` and locked quick-unlock).
#[inline]
pub fn unlock_badge_rect(width_dip: f32) -> DipRect {
    DipRect {
        x: (width_dip - UNLOCK_BADGE_PAD_X - BUTTON_SIZE).max(0.0),
        y: UNLOCK_BADGE_TOP,
        w: BUTTON_SIZE,
        h: BUTTON_SIZE,
    }
}

/// Horizontal volume slider hit/draw rect sitting immediately right of the left Mute button.
#[inline]
pub fn volume_slider_rect(width_dip: f32) -> DipRect {
    let x = UNLOCK_BADGE_PAD_X + BUTTON_SIZE + 4.0;
    let max_w = ((width_dip - 360.0) * 0.25 + 68.0).clamp(64.0, 108.0);
    DipRect {
        x,
        y: UNLOCK_BADGE_TOP,
        w: max_w,
        h: BUTTON_SIZE,
    }
}

/// The slider can also be grabbed by the part of its knob that sticks out at either end.
#[inline]
pub fn volume_slider_hit_rect(width_dip: f32) -> DipRect {
    let r = volume_slider_rect(width_dip);
    DipRect {
        x: r.x - 3.0,
        w: r.w + 11.0,
        ..r
    }
}

#[inline]
pub fn hit_test_locked_unlock(width_dip: f32, x: f32, y: f32) -> bool {
    unlock_badge_rect(width_dip).contains(x, y)
}

/// Unified hover toolbar: left volume (`Mute` + slider), centered transport (`Prev`, `PlayPause`, `Next`),
/// and right utility cluster (`ToggleTranslation`, `ToggleSingleLine`, `Settings`, `Close`, `Lock`).
pub fn button_rects(width_dip: f32) -> [(OverlayButton, DipRect); 9] {
    let transport_w = BUTTON_SIZE * 3.0 + BUTTON_GAP * 2.0;
    let tx = (width_dip - transport_w) * 0.5;
    let y = UNLOCK_BADGE_TOP;
    let lock_r = unlock_badge_rect(width_dip);
    let close_r = DipRect { x: (lock_r.x - BUTTON_GAP - BUTTON_SIZE).max(0.0), y, w: BUTTON_SIZE, h: BUTTON_SIZE };
    let settings_r = DipRect { x: (close_r.x - BUTTON_GAP - BUTTON_SIZE).max(0.0), y, w: BUTTON_SIZE, h: BUTTON_SIZE };
    let single_r = DipRect { x: (settings_r.x - BUTTON_GAP - BUTTON_SIZE).max(0.0), y, w: BUTTON_SIZE, h: BUTTON_SIZE };
    let trans_r = DipRect { x: (single_r.x - BUTTON_GAP - BUTTON_SIZE).max(0.0), y, w: BUTTON_SIZE, h: BUTTON_SIZE };
    let mute_r = DipRect { x: UNLOCK_BADGE_PAD_X, y, w: BUTTON_SIZE, h: BUTTON_SIZE };
    [
        (OverlayButton::Prev, DipRect { x: tx, y, w: BUTTON_SIZE, h: BUTTON_SIZE }),
        (OverlayButton::PlayPause, DipRect { x: tx + BUTTON_SIZE + BUTTON_GAP, y, w: BUTTON_SIZE, h: BUTTON_SIZE }),
        (OverlayButton::Next, DipRect { x: tx + (BUTTON_SIZE + BUTTON_GAP) * 2.0, y, w: BUTTON_SIZE, h: BUTTON_SIZE }),
        (OverlayButton::ToggleTranslation, trans_r),
        (OverlayButton::ToggleSingleLine, single_r),
        (OverlayButton::Settings, settings_r),
        (OverlayButton::Close, close_r),
        (OverlayButton::Lock, lock_r),
        (OverlayButton::Mute, mute_r),
    ]
}

pub fn hit_test_button(width_dip: f32, x: f32, y: f32) -> Option<OverlayButton> {
    button_rects(width_dip)
        .into_iter()
        .find(|(_, r)| r.contains(x, y))
        .map(|(b, _)| b)
}

// ============================================================================================
// Renderer (Direct2D -> WIC premultiplied BGRA)
// ============================================================================================

pub struct OverlayRenderInput<'a> {
    pub width_px: u32,
    pub height_px: u32,
    pub scale: f32,
    pub style: DesktopLyricsStyle,
    pub fonts: &'a DesktopLyricsFonts,
    pub frame: DisplayFrame<'a>,
    pub track: Option<&'a DesktopLyricsTrack>,
    /// 0..1 hover reveal (backing pill + controls).
    pub hover_t: f32,
    /// 0..1 proximity reveal for the locked unlock badge (hidden when cursor is away).
    pub unlock_reveal_t: f32,
    /// 0..1 hover emphasis for the top-right quick-unlock badge while locked.
    pub unlock_hover_t: f32,
    /// 0..1 hover highlight per button, indexed by `OverlayButton as usize`.
    pub button_hover_t: [f32; OverlayButton::ALL.len()],
    pub pressed_button: Option<OverlayButton>,
    pub playing: bool,
    pub volume: f32,
}

struct RenderSurface {
    w: u32,
    h: u32,
    scale: f32,
    bitmap: IWICBitmap,
    rt: ID2D1RenderTarget,
    brush: ID2D1SolidColorBrush,
}

struct CachedLayout {
    text: String,
    language: Option<String>,
    language_spans: Vec<(u32, u32, String)>,
    font_size: f32,
    font_weight: u16,
    max_w: f32,
    align: DesktopLyricsAlign,
    layout: IDWriteTextLayout,
    shaped: Option<Arc<ShapedLyricLine>>,
}

struct CachedFormats {
    font_size: f32,
    font_weight: u16,
    primary: IDWriteTextFormat,
    secondary: IDWriteTextFormat,
    romaji: IDWriteTextFormat,
    duet_secondary: IDWriteTextFormat,
    tertiary: IDWriteTextFormat,
}

struct LoadedOverlayFonts {
    key: DesktopLyricsFonts,
    languages: LanguageFontSet,
    collection: Option<IDWriteFontCollection>,
    base_family: String,
    latin_family: String,
    gdi_paths: Vec<HSTRING>,
}

impl Drop for LoadedOverlayFonts {
    fn drop(&mut self) {
        for path in self.gdi_paths.drain(..) {
            unsafe {
                let _ = RemoveFontResourceExW(&path, FR_PRIVATE.0, None);
            }
        }
    }
}

fn font_collection_contains(col: &IDWriteFontCollection, family: &str) -> bool {
    let fam_h = HSTRING::from(family);
    let mut idx = 0u32;
    let mut exists = windows::core::BOOL(0);
    unsafe {
        col.FindFamilyName(&fam_h, &mut idx, &mut exists)
            .is_ok()
            && exists.as_bool()
    }
}

fn load_overlay_fonts(dwrite: &IDWriteFactory, key: &DesktopLyricsFonts) -> LoadedOverlayFonts {
    let base_path = key.base_path.trim();
    let latin_path = key.latin_path.trim();
    let mut loaded = LoadedOverlayFonts {
        key: key.clone(),
        languages: LanguageFontSet::load(dwrite, &key.language_fonts).0,
        collection: None,
        base_family: String::new(),
        latin_family: String::new(),
        gdi_paths: Vec::new(),
    };
    if base_path.is_empty() && latin_path.is_empty() {
        return loaded;
    }

    let mut base_probe: Option<(PathBuf, String)> = None;
    let mut latin_probe: Option<(PathBuf, String)> = None;
    if !base_path.is_empty() {
        let p = PathBuf::from(base_path);
        if let Ok(probe) = probe_custom_font_file(dwrite, &p) {
            base_probe = Some((p, probe.family));
        }
    }
    if !latin_path.is_empty() {
        let p = PathBuf::from(latin_path);
        if let Ok(probe) = probe_custom_font_file(dwrite, &p) {
            latin_probe = Some((p, probe.family));
        }
    }

    let mut paths: Vec<&Path> = Vec::new();
    if let Some((p, _)) = &base_probe {
        paths.push(p.as_path());
    }
    if let Some((p, _)) = &latin_probe {
        if base_probe.as_ref().map(|(bp, _)| bp.as_path()) != Some(p.as_path()) {
            paths.push(p.as_path());
        }
    }
    let build_res = if paths.is_empty() {
        Ok(None)
    } else {
        build_merged_custom_font_collection(dwrite, &paths, None)
    };
    drop(paths);

    match build_res {
        Ok(Some(col)) => {
            let base_exists = base_probe
                .as_ref()
                .is_none_or(|(_, fam)| font_collection_contains(&col, fam));
            if !base_exists {
                base_probe = None;
            }
            let latin_exists = latin_probe
                .as_ref()
                .is_none_or(|(_, fam)| font_collection_contains(&col, fam));
            if !latin_exists {
                latin_probe = None;
            }
            if base_probe.is_some() || latin_probe.is_some() {
                loaded.collection = Some(col);
            }
        }
        Ok(None) | Err(_) => {
            if let Some((p, fam)) = base_probe.take() {
                if let Ok(path_h) = register_gdi_private_font(&p) {
                    loaded.gdi_paths.push(path_h);
                    base_probe = Some((p, fam));
                }
            }
            if let Some((p, fam)) = latin_probe.take() {
                if let Ok(path_h) = register_gdi_private_font(&p) {
                    loaded.gdi_paths.push(path_h);
                    latin_probe = Some((p, fam));
                }
            }
        }
    }

    if let Some((_, fam)) = base_probe {
        loaded.base_family = fam;
    }
    if let Some((_, fam)) = latin_probe {
        loaded.latin_family = fam;
    }
    loaded
}

pub struct OverlayRenderer {
    d2d: ID2D1Factory,
    dwrite: IDWriteFactory,
    text_params: Option<IDWriteRenderingParams>,
    /// Round caps and joins for the icons, like the rest of the app's icon set.
    round_stroke: Option<ID2D1StrokeStyle>,
    wic: IWICImagingFactory,
    surface: Option<RenderSurface>,
    formats: Option<CachedFormats>,
    primary_layout: Option<CachedLayout>,
    secondary_layout: Option<CachedLayout>,
    tertiary_layout: Option<CachedLayout>,
    romaji_layout: Option<CachedLayout>,
    outgoing_primary_layout: Option<CachedLayout>,
    outgoing_secondary_layout: Option<CachedLayout>,
    outgoing_romaji_layout: Option<CachedLayout>,
    loaded_fonts: Option<LoadedOverlayFonts>,
    rect_geom_cache: std::cell::RefCell<Vec<((i32, i32, i32, i32, i32), ID2D1PathGeometry)>>,
    end_draw_errors: u64,
}

#[inline]
fn color(r: f32, g: f32, b: f32, a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F { r, g, b, a }
}

#[inline]
fn v2(x: f32, y: f32) -> windows_numerics::Vector2 {
    windows_numerics::Vector2 { X: x, Y: y }
}

/// Highlight colour: the sung accent, lifted toward white when too dark to read.
fn sung_color(accent: [u8; 3]) -> [f32; 3] {
    let c = accent.map(|v| v as f32 / 255.0);
    let lum = 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
    let lift = if lum < 0.35 { 0.28 } else { 0.0 };
    c.map(|v| v + (1.0 - v) * lift)
}

#[inline]
fn unsung_color_f32(rgb: [u8; 3]) -> [f32; 3] {
    rgb.map(|v| v as f32 / 255.0)
}

/// Harmonious secondary duet singer highlight tint derived by rotating the primary sung hue
/// (`+190°` in HSL) while keeping high luminance and clarity on both dark and light wallpapers.
pub fn duet_secondary_color(primary_sung: [f32; 3]) -> [f32; 3] {
    let (r, g, b) = (primary_sung[0], primary_sung[1], primary_sung[2]);
    let max_c = r.max(g).max(b);
    let min_c = r.min(g).min(b);
    let d = max_c - min_c;
    let l = 0.5 * (max_c + min_c);
    let (h, s) = if d < 1e-4 {
        (0.0, 0.0)
    } else {
        let s = d / (1.0 - (2.0 * l - 1.0).abs()).max(1e-4);
        let mut h = if (max_c - r).abs() < 1e-5 {
            ((g - b) / d) % 6.0
        } else if (max_c - g).abs() < 1e-5 {
            (b - r) / d + 2.0
        } else {
            (r - g) / d + 4.0
        };
        h *= 60.0;
        if h < 0.0 {
            h += 360.0;
        }
        (h, s)
    };
    let (h2, s2, l2) = if s < 0.15 {
        (200.0, 0.76, 0.72)
    } else {
        ((h + 190.0) % 360.0, s.clamp(0.72, 0.92), l.clamp(0.62, 0.74))
    };
    let c = (1.0 - (2.0 * l2 - 1.0).abs()) * s2;
    let x = c * (1.0 - (((h2 / 60.0) % 2.0) - 1.0).abs());
    let m = l2 - 0.5 * c;
    let (rr, gg, bb) = match (h2 / 60.0).floor() as i32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    [
        (rr + m).clamp(0.0, 1.0),
        (gg + m).clamp(0.0, 1.0),
        (bb + m).clamp(0.0, 1.0),
    ]
}

/// Ethereal softly-lifted tint for background vocals (`x-bg`) so they shimmer beside the lead vocal.
#[inline]
fn bg_vocal_sung_color(base_sung: [f32; 3]) -> [f32; 3] {
    [
        base_sung[0] * 0.72 + 0.94 * 0.28,
        base_sung[1] * 0.72 + 0.96 * 0.28,
        base_sung[2] * 0.72 + 1.00 * 0.28,
    ]
}

/// Resolves effective alignment for a lyric line: when `duet_split` is active and the user chose
/// `Center`, singer 1 aligns left and singer 2 aligns right for classic duet separation.
#[inline]
pub fn resolve_line_align(
    user_align: DesktopLyricsAlign,
    duet_split: bool,
    is_duet_secondary: bool,
    _is_rtl: bool,
) -> DesktopLyricsAlign {
    if duet_split && user_align == DesktopLyricsAlign::Center {
        if is_duet_secondary {
            DesktopLyricsAlign::Right
        } else {
            DesktopLyricsAlign::Left
        }
    } else {
        user_align
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SpanFill {
    Unsung,
    Sung,
    SweepFrontier,
}

#[derive(Clone, Copy)]
enum SweepRegion {
    Full,
    Frontier {
        frontier_x: f32,
        feather_half: f32,
        is_rtl: bool,
    },
}

#[derive(Clone)]
struct GlyphSpanSlice {
    run_idx: usize,
    glyph_range: std::ops::Range<usize>,
    dy: f32,
    scale: f32,
    shear: f32,
    pivot_x: f32,
    pivot_y: f32,
    active_boost: f32,
    fill: SpanFill,
    /// `Some(cluster_idx)` for an individual color-emoji / COLR cluster.
    color_cluster_idx: Option<usize>,
    center_x_dip: f32,
}

#[inline]
fn mul_matrix3x2(
    a: windows_numerics::Matrix3x2,
    b: windows_numerics::Matrix3x2,
) -> windows_numerics::Matrix3x2 {
    windows_numerics::Matrix3x2 {
        M11: a.M11 * b.M11 + a.M12 * b.M21,
        M12: a.M11 * b.M12 + a.M12 * b.M22,
        M21: a.M21 * b.M11 + a.M22 * b.M21,
        M22: a.M21 * b.M12 + a.M22 * b.M22,
        M31: a.M31 * b.M11 + a.M32 * b.M21 + b.M31,
        M32: a.M31 * b.M12 + a.M32 * b.M22 + b.M32,
    }
}

#[derive(Clone, Copy)]
enum LayoutSlot {
    Primary,
    Secondary,
    Romaji,
    DuetSecondary,
    TriPrimary,
    TriSecondary,
    Tertiary,
    OutgoingPrimary,
    OutgoingSecondary,
    OutgoingRomaji,
}

struct VocalDrawParams<'a> {
    dwrite: &'a IDWriteFactory,
    layout: &'a IDWriteTextLayout,
    shaped: Option<&'a ShapedLyricLine>,
    line_text: &'a str,
    words: &'a [DesktopLyricWord],
    units: &'a [LyricCharUnit],
    live_lifts: &'a [f32],
    motion: DesktopLyricsMotionSync,
    reduce_motion: bool,
    base_xf: windows_numerics::Matrix3x2,
    origin: windows_numerics::Vector2,
    h_dip: f32,
    font_size: f32,
    opacity: f32,
    sweep: Sweep,
    lyric_time_sec: f64,
    sung_rgb: [f32; 3],
    unsung_rgb: [f32; 3],
    unsung_alpha_mul: f32,
    sung_alpha_mul: f32,
    outline_enabled: bool,
    outline_r: f32,
    float_enabled: bool,
    float_scale: f32,
    glow_enabled: bool,
    glow_intensity: f32,
    glow_scale: f32,
    cjk_glow_factor: f32,
}

impl OverlayRenderer {
    /// Requires COM to be initialised on the calling thread.
    pub fn new() -> Result<Self, String> {
        unsafe {
            let d2d: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)
                .map_err(|e| format!("D2D1CreateFactory: {e}"))?;
            let dwrite: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)
                .map_err(|e| format!("DWriteCreateFactory: {e}"))?;
            let text_params: Option<IDWriteRenderingParams> = dwrite
                .cast::<IDWriteFactory2>()
                .ok()
                .and_then(|f2| {
                    f2.CreateCustomRenderingParams(
                        1.8,
                        0.0,
                        0.0,
                        0.0,
                        DWRITE_PIXEL_GEOMETRY_FLAT,
                        DWRITE_RENDERING_MODE_NATURAL_SYMMETRIC,
                        DWRITE_GRID_FIT_MODE_DISABLED,
                    )
                    .ok()
                })
                .and_then(|p2| p2.cast::<IDWriteRenderingParams>().ok());
            let wic: IWICImagingFactory =
                CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)
                    .map_err(|e| format!("WIC factory: {e}"))?;
            let round_stroke = d2d
                .CreateStrokeStyle(
                    &D2D1_STROKE_STYLE_PROPERTIES {
                        startCap: D2D1_CAP_STYLE_ROUND,
                        endCap: D2D1_CAP_STYLE_ROUND,
                        dashCap: D2D1_CAP_STYLE_ROUND,
                        lineJoin: D2D1_LINE_JOIN_ROUND,
                        miterLimit: 10.0,
                        ..Default::default()
                    },
                    None,
                )
                .ok();
            Ok(Self {
                d2d,
                dwrite,
                text_params,
                round_stroke,
                wic,
                surface: None,
                formats: None,
                loaded_fonts: None,
                primary_layout: None,
                secondary_layout: None,
                tertiary_layout: None,
                romaji_layout: None,
                outgoing_primary_layout: None,
                outgoing_secondary_layout: None,
                outgoing_romaji_layout: None,
                rect_geom_cache: std::cell::RefCell::new(Vec::new()),
                end_draw_errors: 0,
            })
        }
    }

    pub fn end_draw_errors(&self) -> u64 {
        self.end_draw_errors
    }

    fn ensure_surface(&mut self, w: u32, h: u32, scale: f32) -> Result<(), String> {
        if self
            .surface
            .as_ref()
            .is_some_and(|s| s.w == w && s.h == h && s.scale == scale)
        {
            return Ok(());
        }
        self.surface = None;
        unsafe {
            let bitmap = self
                .wic
                .CreateBitmap(w, h, &GUID_WICPixelFormat32bppPBGRA, WICBitmapCacheOnLoad)
                .map_err(|e| format!("WIC CreateBitmap: {e}"))?;
            let props = D2D1_RENDER_TARGET_PROPERTIES {
                r#type: D2D1_RENDER_TARGET_TYPE_DEFAULT,
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                dpiX: 96.0 * scale,
                dpiY: 96.0 * scale,
                usage: D2D1_RENDER_TARGET_USAGE_NONE,
                minLevel: D2D1_FEATURE_LEVEL_DEFAULT,
            };
            let rt = self
                .d2d
                .CreateWicBitmapRenderTarget(&bitmap, &props)
                .map_err(|e| format!("CreateWicBitmapRenderTarget: {e}"))?;
            rt.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            if let Some(ref params) = self.text_params {
                rt.SetTextRenderingParams(params);
            }
            let brush = rt
                .CreateSolidColorBrush(&color(1.0, 1.0, 1.0, 1.0), None)
                .map_err(|e| format!("CreateSolidColorBrush: {e}"))?;
            self.surface = Some(RenderSurface {
                w,
                h,
                scale,
                bitmap,
                rt,
                brush,
            });
        }
        Ok(())
    }

    fn make_format(
        &self,
        size: f32,
        weight: i32,
        loaded: &LoadedOverlayFonts,
    ) -> Result<IDWriteTextFormat, String> {
        let locale = HSTRING::from("zh-CN");
        let mut last_err = String::new();
        let candidates: Vec<&str> = if loaded.base_family.is_empty() {
            vec!["Microsoft YaHei UI", "Segoe UI"]
        } else {
            vec![
                loaded.base_family.as_str(),
                "Microsoft YaHei UI",
                "Segoe UI",
            ]
        };
        for family in candidates {
            let fam = HSTRING::from(family);
            if let Some(col) = loaded.collection.as_ref() {
                match unsafe {
                    self.dwrite.CreateTextFormat(
                        &fam,
                        Some(col),
                        DWRITE_FONT_WEIGHT(weight),
                        DWRITE_FONT_STYLE_NORMAL,
                        DWRITE_FONT_STRETCH_NORMAL,
                        size,
                        &locale,
                    )
                } {
                    Ok(f) => {
                        self.set_system_fallback(&f);
                        return Ok(f);
                    }
                    Err(_) => {}
                }
            }
            match unsafe {
                self.dwrite.CreateTextFormat(
                    &fam,
                    None,
                    DWRITE_FONT_WEIGHT(weight),
                    DWRITE_FONT_STYLE_NORMAL,
                    DWRITE_FONT_STRETCH_NORMAL,
                    size,
                    &locale,
                )
            } {
                Ok(f) => {
                    self.set_system_fallback(&f);
                    return Ok(f);
                }
                Err(e) => last_err = format!("CreateTextFormat({family}): {e}"),
            }
        }
        Err(last_err)
    }

    fn set_system_fallback(&self, format: &IDWriteTextFormat) {
        unsafe {
            if let Ok(fmt1) = format.cast::<IDWriteTextFormat1>() {
                if let Ok(factory2) = self.dwrite.cast::<IDWriteFactory2>() {
                    if let Ok(fb) = factory2.GetSystemFontFallback() {
                        let _ = fmt1.SetFontFallback(&fb);
                    }
                }
            }
        }
    }

    fn ensure_formats(
        &mut self,
        font_size: f32,
        font_weight: u16,
        fonts: &DesktopLyricsFonts,
    ) -> Result<(), String> {
        let weight = clamp_font_weight(font_weight);
        let fonts_changed = self
            .loaded_fonts
            .as_ref()
            .is_none_or(|f| f.key != *fonts);
        let formats_match = self
            .formats
            .as_ref()
            .is_some_and(|f| f.font_size == font_size && f.font_weight == weight);
        if !fonts_changed && formats_match {
            return Ok(());
        }
        if fonts_changed {
            // Release formats/layouts that reference the old collection before dropping it.
            self.formats = None;
            self.primary_layout = None;
            self.secondary_layout = None;
            self.tertiary_layout = None;
            self.romaji_layout = None;
            self.outgoing_primary_layout = None;
            self.outgoing_secondary_layout = None;
            self.outgoing_romaji_layout = None;
            self.loaded_fonts = Some(load_overlay_fonts(&self.dwrite, fonts));
        }
        let loaded = self.loaded_fonts.as_ref().ok_or("fonts missing")?;
        let sec_weight = weight.saturating_sub(150).max(FONT_WEIGHT_REGULAR) as i32;
        let duet_sec_size = (font_size * 0.78).max(secondary_font_size(font_size));
        let tri_size = (font_size * 0.72).max(13.0);
        let primary = self.make_format(font_size, weight as i32, loaded)?;
        let secondary = self.make_format(secondary_font_size(font_size), sec_weight, loaded)?;
        let romaji = self.make_format(romaji_font_size(font_size), sec_weight, loaded)?;
        let duet_secondary = self.make_format(duet_sec_size, weight as i32, loaded)?;
        let tertiary = self.make_format(tri_size, weight as i32, loaded)?;
        self.formats = Some(CachedFormats {
            font_size,
            font_weight: weight,
            primary,
            secondary,
            romaji,
            duet_secondary,
            tertiary,
        });
        self.primary_layout = None;
        self.secondary_layout = None;
        self.tertiary_layout = None;
        self.romaji_layout = None;
        self.outgoing_primary_layout = None;
        self.outgoing_secondary_layout = None;
        self.outgoing_romaji_layout = None;
        Ok(())
    }

    /// Single-line aligned layout, shrunk (down to 62%) and then ellipsis-trimmed to fit `max_w`.
    fn build_layout(
        &self,
        text: &str,
        format: &IDWriteTextFormat,
        font_size: f32,
        max_w: f32,
        max_h: f32,
        align: DesktopLyricsAlign,
        loaded_fonts: &LoadedOverlayFonts,
        language: Option<&str>,
        spans: &[(u32, u32, String)],
    ) -> Result<IDWriteTextLayout, String> {
        let wide: Vec<u16> = text.encode_utf16().collect();
        unsafe {
            let layout = self
                .dwrite
                .CreateTextLayout(&wide, format, max_w, max_h)
                .map_err(|e| format!("CreateTextLayout: {e}"))?;
            if !loaded_fonts.latin_family.is_empty() {
                let latin_family = HSTRING::from(loaded_fonts.latin_family.as_str());
                for (start, len) in compute_latin_font_runs(text) {
                    let range = DWRITE_TEXT_RANGE {
                        startPosition: start,
                        length: len,
                    };
                    let _ = layout.SetFontFamilyName(&latin_family, range);
                }
            }
            loaded_fonts.languages.apply(&layout, text, language, spans);
            let _ = layout.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
            let _ = layout.SetTextAlignment(align.as_dwrite());
            crate::d2d_renderer::lyrics_glyphs::set_reading_direction(&layout, text);
            let _ = layout.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            let mut m = DWRITE_TEXT_METRICS::default();
            let _ = layout.GetMetrics(&mut m);
            if m.widthIncludingTrailingWhitespace > max_w && m.widthIncludingTrailingWhitespace > 0.0
            {
                let shrunk = (font_size * max_w / m.widthIncludingTrailingWhitespace)
                    .max(font_size * 0.62);
                let range = DWRITE_TEXT_RANGE {
                    startPosition: 0,
                    length: wide.len() as u32,
                };
                let _ = layout.SetFontSize(shrunk, range);
                let _ = layout.GetMetrics(&mut m);
                if m.widthIncludingTrailingWhitespace > max_w {
                    if let Ok(sign) = self.dwrite.CreateEllipsisTrimmingSign(&layout) {
                        let trimming = DWRITE_TRIMMING {
                            granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                            delimiter: 0,
                            delimiterCount: 0,
                        };
                        let _ = layout.SetTrimming(&trimming, &sign);
                    }
                }
            }
            Ok(layout)
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn cached_layout(
        &mut self,
        slot_kind: LayoutSlot,
        text: &str,
        max_w: f32,
        max_h: f32,
        align: DesktopLyricsAlign,
        language: Option<&str>,
        spans: &[(u32, u32, String)],
    ) -> Result<(IDWriteTextLayout, Option<Arc<ShapedLyricLine>>), String> {
        let (font_size, font_weight, format) = {
            let f = self.formats.as_ref().ok_or("formats missing")?;
            match slot_kind {
                LayoutSlot::Primary | LayoutSlot::OutgoingPrimary => {
                    (f.font_size, f.font_weight, f.primary.clone())
                }
                LayoutSlot::Secondary | LayoutSlot::OutgoingSecondary => (
                    secondary_font_size(f.font_size),
                    f.font_weight,
                    f.secondary.clone(),
                ),
                LayoutSlot::Romaji | LayoutSlot::OutgoingRomaji => (
                    romaji_font_size(f.font_size),
                    f.font_weight,
                    f.romaji.clone(),
                ),
                LayoutSlot::DuetSecondary => (
                    (f.font_size * 0.78).max(secondary_font_size(f.font_size)),
                    f.font_weight,
                    f.duet_secondary.clone(),
                ),
                LayoutSlot::Tertiary
                | LayoutSlot::TriPrimary
                | LayoutSlot::TriSecondary => (
                    (f.font_size * 0.72).max(13.0),
                    f.font_weight,
                    f.tertiary.clone(),
                ),
            }
        };
        let slot = match slot_kind {
            LayoutSlot::Primary | LayoutSlot::TriPrimary => &self.primary_layout,
            LayoutSlot::Romaji => &self.romaji_layout,
            LayoutSlot::Secondary | LayoutSlot::DuetSecondary | LayoutSlot::TriSecondary => {
                &self.secondary_layout
            }
            LayoutSlot::Tertiary => &self.tertiary_layout,
            LayoutSlot::OutgoingPrimary => &self.outgoing_primary_layout,
            LayoutSlot::OutgoingSecondary => &self.outgoing_secondary_layout,
            LayoutSlot::OutgoingRomaji => &self.outgoing_romaji_layout,
        };
        if let Some(c) = slot {
            if c.text == text
                && c.language.as_deref() == language
                && c.language_spans == spans
                && c.font_size == font_size
                && c.font_weight == font_weight
                && c.max_w == max_w
                && c.align == align
            {
                return Ok((c.layout.clone(), c.shaped.clone()));
            }
        }
        let layout = {
            let loaded = self.loaded_fonts.as_ref().ok_or("fonts missing")?;
            self.build_layout(text, &format, font_size, max_w, max_h, align, loaded, language, spans)?
        };
        let shaped = shape_text_layout(&layout, Some(&self.dwrite)).map(Arc::new);
        let entry = CachedLayout {
            text: text.to_string(),
            language: language.map(str::to_owned),
            language_spans: spans.to_vec(),
            font_size,
            font_weight,
            max_w,
            align,
            layout: layout.clone(),
            shaped: shaped.clone(),
        };
        match slot_kind {
            LayoutSlot::Primary | LayoutSlot::TriPrimary => self.primary_layout = Some(entry),
            LayoutSlot::Romaji => self.romaji_layout = Some(entry),
            LayoutSlot::Secondary | LayoutSlot::DuetSecondary | LayoutSlot::TriSecondary => {
                self.secondary_layout = Some(entry)
            }
            LayoutSlot::Tertiary => self.tertiary_layout = Some(entry),
            LayoutSlot::OutgoingPrimary => self.outgoing_primary_layout = Some(entry),
            LayoutSlot::OutgoingSecondary => self.outgoing_secondary_layout = Some(entry),
            LayoutSlot::OutgoingRomaji => self.outgoing_romaji_layout = Some(entry),
        }
        Ok((layout, shaped))
    }

    pub fn render(&mut self, inp: &OverlayRenderInput<'_>) -> Result<(), String> {
        self.render_with_motion(inp, None, None)
    }

    pub fn render_with_transition(
        &mut self,
        inp: &OverlayRenderInput<'_>,
        transition: Option<&LineTransitionDraw<'_>>,
    ) -> Result<(), String> {
        self.render_with_motion(inp, transition, None)
    }

    pub fn render_with_motion(
        &mut self,
        inp: &OverlayRenderInput<'_>,
        transition: Option<&LineTransitionDraw<'_>>,
        live_lifts: Option<&LiveWordLiftValues<'_>>,
    ) -> Result<(), String> {
        let w = inp.width_px.max(1);
        let h = inp.height_px.max(1);
        let scale = inp.scale.max(0.5);
        let font_size = clamp_font_size(inp.style.font_size);
        let font_weight = clamp_font_weight(inp.style.font_weight);
        self.ensure_surface(w, h, scale)?;
        self.ensure_formats(font_size, font_weight, inp.fonts)?;

        let w_dip = w as f32 / scale;
        let h_dip = h as f32 / scale;
        let text_w = (w_dip - PAD_X * 2.0).max(40.0);
        let tri_mode = !inp.style.single_line
            && inp.frame.tertiary.is_some_and(|s| !s.trim().is_empty());
        let tri_avail_h = (h_dip - CONTROL_STRIP_H - 4.0).max(48.0);
        let tri_row_h = tri_avail_h / 3.0;
        let line1_h = if tri_mode { tri_row_h } else { primary_line_h(font_size) };
        let mut line2_h = if tri_mode { tri_row_h } else { secondary_font_size(font_size) * 1.5 };
        let line1_y = CONTROL_STRIP_H;
        let romaji_text = if inp.style.single_line || !inp.style.show_romaji || tri_mode {
            None
        } else {
            inp.frame.romaji.map(str::trim).filter(|s| !s.is_empty())
        };
        let has_secondary_text = !inp.style.single_line
            && inp.frame.secondary.is_some_and(|s| !s.trim().is_empty());
        let rom_h = romaji_font_size(font_size) * 1.28;
        let (rom_y, line2_y) = if tri_mode {
            (0.0, line1_y + tri_row_h)
        } else if romaji_text.is_some() {
            if has_secondary_text {
                let ry = line1_y + line1_h - 6.0;
                let ly2 = ry + rom_h - 1.0;
                let avail = (h_dip - ly2 - 2.0).max(rom_h);
                line2_h = line2_h.min(avail);
                (ry, ly2)
            } else {
                (line1_y + line1_h + 2.0, line1_y + line1_h + 2.0)
            }
        } else {
            (0.0, line1_y + line1_h + 2.0)
        };
        let line3_y = line1_y + tri_row_h * 2.0;

        let duet_split = inp.style.multi_vocal_enabled
            && inp.track.is_some_and(|tr| tr.has_duet);
        let primary_align = resolve_line_align(
            inp.style.align,
            duet_split,
            inp.frame.primary_is_duet_secondary,
            inp.frame.primary_is_rtl,
        );
        let line_at = |index| inp.track.zip(index).and_then(|(t, i): (_, usize)| t.lines.get(i));
        let by_word = inp.style.lyrics_motion.latin_by_word;
        let primary_line = line_at(inp.frame.line_idx);
        let primary_words = primary_line.map_or(&[][..], |l| l.words.as_slice());
        let primary_units = primary_line.map_or(&[][..], |l| l.units_for_mode(by_word));
        let primary_language = primary_line.and_then(|l| l.language.as_deref());
        let primary_spans = primary_line.map_or(&[][..], |l| l.language_spans.as_slice());
        let primary_slot = if tri_mode {
            LayoutSlot::TriPrimary
        } else {
            LayoutSlot::Primary
        };
        let (primary, primary_shaped) = self.cached_layout(
            primary_slot,
            inp.frame.primary,
            text_w,
            line1_h,
            primary_align,
            primary_language,
            primary_spans,
        )?;

        let secondary_line = match inp.frame.secondary_kind {
            SecondaryKind::Translation => primary_line,
            SecondaryKind::NextLine => line_at(inp.frame.line_idx.map(|i| i + 1)),
            _ => line_at(inp.frame.secondary_line_idx),
        };
        let secondary_language = secondary_line.and_then(|line| match inp.frame.secondary_kind {
            SecondaryKind::Translation => line.translation_language.as_deref(),
            _ => line.language.as_deref(),
        });
        let secondary_spans = match inp.frame.secondary_kind {
            SecondaryKind::DuetVocal | SecondaryKind::NextLine => {
                secondary_line.map_or(&[][..], |line| line.language_spans.as_slice())
            }
            _ => &[],
        };
        let secondary_words: &[DesktopLyricWord] = match inp.frame.secondary_kind {
            SecondaryKind::BackgroundVocal => inp
                .track
                .zip(inp.frame.secondary_line_idx)
                .and_then(|(t, i)| t.lines.get(i))
                .map(|l| l.bg_words.as_slice())
                .unwrap_or(&[]),
            SecondaryKind::DuetVocal => inp
                .track
                .zip(inp.frame.secondary_line_idx)
                .and_then(|(t, i)| t.lines.get(i))
                .map(|l| l.words.as_slice())
                .unwrap_or(&[]),
            SecondaryKind::Translation | SecondaryKind::NextLine => &[],
        };
        let secondary_units: &[LyricCharUnit] = match inp.frame.secondary_kind {
            SecondaryKind::BackgroundVocal => inp
                .track
                .zip(inp.frame.secondary_line_idx)
                .and_then(|(t, i)| t.lines.get(i))
                .map(|l| l.bg_units_for_mode(by_word))
                .unwrap_or(&[]),
            SecondaryKind::DuetVocal => inp
                .track
                .zip(inp.frame.secondary_line_idx)
                .and_then(|(t, i)| t.lines.get(i))
                .map(|l| l.units_for_mode(by_word))
                .unwrap_or(&[]),
            SecondaryKind::Translation | SecondaryKind::NextLine => &[],
        };
        let secondary_align = match inp.frame.secondary_kind {
            // The next line already waits on its own singer's side, so it does not cross the
            // window when its turn comes.
            SecondaryKind::DuetVocal | SecondaryKind::BackgroundVocal | SecondaryKind::NextLine => {
                resolve_line_align(
                    inp.style.align,
                    duet_split,
                    inp.frame.secondary_is_duet_secondary,
                    inp.frame.secondary_is_rtl,
                )
            }
            SecondaryKind::Translation => primary_align,
        };
        let secondary_slot = if tri_mode {
            LayoutSlot::TriSecondary
        } else if inp.frame.secondary_kind == SecondaryKind::DuetVocal {
            LayoutSlot::DuetSecondary
        } else {
            LayoutSlot::Secondary
        };
        let romaji_layout = match romaji_text {
            Some(rt_str) => Some(
                self.cached_layout(
                    LayoutSlot::Romaji,
                    rt_str,
                    text_w,
                    rom_h,
                    primary_align,
                    None,
                    &[],
                )?
                .0,
            ),
            None => None,
        };
        let secondary = if inp.style.single_line {
            None
        } else {
            match inp.frame.secondary {
                Some(s) if !s.trim().is_empty() => Some(self.cached_layout(
                    secondary_slot,
                    s,
                    text_w,
                    line2_h,
                    secondary_align,
                    secondary_language,
                    secondary_spans,
                )?),
                _ => None,
            }
        };
        let tertiary_line = if tri_mode {
            line_at(inp.frame.tertiary_line_idx)
        } else {
            None
        };
        let tertiary_words = tertiary_line.map_or(&[][..], |l| l.words.as_slice());
        let tertiary_units = tertiary_line.map_or(&[][..], |l| l.units_for_mode(by_word));
        let tertiary_align = resolve_line_align(
            inp.style.align,
            duet_split,
            inp.frame.tertiary_is_duet_secondary,
            inp.frame.tertiary_is_rtl,
        );
        let tertiary = if tri_mode {
            match inp.frame.tertiary {
                Some(s) if !s.trim().is_empty() => Some(self.cached_layout(
                    LayoutSlot::Tertiary,
                    s,
                    text_w,
                    tri_row_h,
                    tertiary_align,
                    tertiary_line.and_then(|l| l.language.as_deref()),
                    tertiary_line.map_or(&[][..], |l| l.language_spans.as_slice()),
                )?),
                _ => None,
            }
        } else {
            None
        };

        let line_step_dip = (line2_y - line1_y).max(font_size * 0.95);
        let kin = transition
            .map(|tr| {
                tr.spring_override.unwrap_or_else(|| {
                    eval_line_transition_kinematics_ex(
                        tr.progress,
                        tr.direction,
                        tr.mode,
                        font_size,
                        tr.promote_from_secondary,
                        line_step_dip,
                    )
                })
            })
            .unwrap_or(LineTransitionKinematics {
                out_alpha: 0.0,
                out_dy: 0.0,
                out_scale: 1.0,
                in_alpha: 1.0,
                in_dy: 0.0,
                in_scale: 1.0,
                sec_in_alpha: 1.0,
                sec_in_dy: 0.0,
            });

        // Resolve cached outgoing layouts before borrowing `self.surface`.
        let outgoing_pack = if let Some(tr) = transition.filter(|_| kin.out_alpha > 0.008) {
            let out_p_align = resolve_line_align(
                inp.style.align,
                duet_split,
                tr.outgoing_primary_is_duet_secondary,
                tr.outgoing_primary_is_rtl,
            );
            let out_primary = if !tr.outgoing_primary.trim().is_empty() {
                self.cached_layout(
                    LayoutSlot::OutgoingPrimary,
                    tr.outgoing_primary,
                    text_w,
                    line1_h,
                    out_p_align,
                    tr.outgoing_line.and_then(|l| l.language.as_deref()),
                    tr.outgoing_line.map_or(&[][..], |l| l.language_spans.as_slice()),
                )
                .ok()
                .map(|(l, _)| (l, out_p_align))
            } else {
                None
            };
            let out_rom = if !inp.style.single_line && inp.style.show_romaji {
                tr.outgoing_romaji
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .and_then(|s| {
                        self.cached_layout(
                            LayoutSlot::OutgoingRomaji,
                            s,
                            text_w,
                            rom_h,
                            out_p_align,
                            None,
                            &[],
                        )
                        .ok()
                        .map(|(l, _)| l)
                    })
            } else {
                None
            };
            let out_sec = if !inp.style.single_line {
                tr.outgoing_secondary
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .and_then(|s| {
                        let s_align = resolve_line_align(
                            inp.style.align,
                            duet_split,
                            tr.outgoing_secondary_is_duet_secondary,
                            tr.outgoing_secondary_is_rtl,
                        );
                        let language = tr
                            .outgoing_line
                            .filter(|_| tr.outgoing_secondary_is_translation)
                            .and_then(|l| l.translation_language.as_deref());
                        self.cached_layout(
                            LayoutSlot::OutgoingSecondary,
                            s,
                            text_w,
                            line2_h,
                            s_align,
                            language,
                            &[],
                        )
                        .ok()
                        .map(|(l, _)| l)
                    })
            } else {
                None
            };
            Some((out_primary, out_rom, out_sec, tr))
        } else {
            None
        };

        let surface = self.surface.as_ref().ok_or("surface missing")?;
        let rt = &surface.rt;
        let brush = &surface.brush;
        let opacity = clamp_opacity(inp.style.opacity);
        let glow_intensity = clamp_glow_intensity(inp.style.glow_intensity);
        let hover_t = inp.hover_t.clamp(0.0, 1.0);

        let base_sung = sung_color(inp.style.accent);
        let unsung_rgb = unsung_color_f32(inp.style.unsung_color);
        let primary_sung = if inp.style.multi_vocal_enabled && inp.frame.primary_is_duet_secondary {
            duet_secondary_color(base_sung)
        } else {
            base_sung
        };

        unsafe {
            rt.BeginDraw();
            rt.Clear(Some(&color(0.0, 0.0, 0.0, 0.0)));

            // Unlocked overlays keep every pixel hit-testable (layered windows let alpha-0 pixels
            // click through), so hovering between glyphs still reveals the controls.
            if !inp.style.locked {
                brush.SetColor(&color(0.0, 0.0, 0.0, 3.0 / 255.0));
                rt.FillRectangle(
                    &D2D_RECT_F {
                        left: 0.0,
                        top: 0.0,
                        right: w_dip,
                        bottom: h_dip,
                    },
                    brush,
                );
            }

            if hover_t > 0.004 {
                let pill = DipRect {
                    x: 1.0,
                    y: 1.0,
                    w: (w_dip - 2.0).max(4.0),
                    h: (h_dip - 2.0).max(4.0),
                };
                brush.SetColor(&color(0.06, 0.07, 0.10, 0.56 * hover_t));
                self.fill_continuous_rect(rt, brush, pill, 16.0);
                brush.SetColor(&color(1.0, 1.0, 1.0, 0.14 * hover_t));
                self.stroke_continuous_rect(rt, brush, pill, 16.0, 1.0);
            }

            // Lyrics stay out of the toolbar, but may fade out across the strip while it is hidden.
            let lyric_clip = D2D_RECT_F {
                left: 0.0,
                top: (CONTROL_STRIP_H - 6.0) * hover_t,
                right: w_dip,
                bottom: h_dip,
            };
            rt.PushAxisAlignedClip(&lyric_clip, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);

            let apply_scale_xf = |rt: &ID2D1RenderTarget, sc: f32, cx: f32, cy: f32| {
                let xf = windows_numerics::Matrix3x2 {
                    M11: sc,
                    M12: 0.0,
                    M21: 0.0,
                    M22: sc,
                    M31: cx * (1.0 - sc),
                    M32: cy * (1.0 - sc),
                };
                rt.SetTransform(&xf);
            };
            let identity_xf = windows_numerics::Matrix3x2::identity();
            // Lines grow and shrink from the side they are aligned to.
            let pivot_x = |align: DesktopLyricsAlign| match align {
                DesktopLyricsAlign::Left => PAD_X,
                DesktopLyricsAlign::Center => w_dip * 0.5,
                DesktopLyricsAlign::Right => w_dip - PAD_X,
            };
            let outline_r = (font_size * 0.05).max(1.2);

            // 1. Outgoing line glide-out + fade-out
            if let Some((out_p, out_rom, out_sec, tr)) = outgoing_pack {
                let out_op = (opacity * kin.out_alpha).clamp(0.0, 1.0);
                if out_op > 0.004 {
                    if (kin.out_scale - 1.0).abs() > 0.001 {
                        let align = out_p.as_ref().map_or(primary_align, |(_, align)| *align);
                        let cy = line1_y + line1_h * 0.5 + kin.out_dy;
                        apply_scale_xf(rt, kin.out_scale, pivot_x(align), cy);
                    }
                    if let Some((ref lay, _)) = out_p {
                        let orig = v2(PAD_X, line1_y + kin.out_dy);
                        Self::draw_legible_text(
                            rt,
                            brush,
                            lay,
                            orig,
                            outline_r,
                            out_op,
                            inp.style.outline_enabled,
                            None,
                        );
                        let rgb = if tr.outgoing_was_sung {
                            if tr.outgoing_primary_is_duet_secondary {
                                duet_secondary_color(base_sung)
                            } else {
                                base_sung
                            }
                        } else {
                            unsung_rgb
                        };
                        brush.SetColor(&color(rgb[0], rgb[1], rgb[2], out_op));
                        rt.DrawTextLayout(
                            orig,
                            lay,
                            brush,
                            D2D1_DRAW_TEXT_OPTIONS_NO_SNAP | D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
                        );
                    }
                    if let Some(ref lay) = out_rom {
                        let orig = v2(PAD_X, line1_y + line1_h - 6.0 + kin.out_dy * 0.85);
                        Self::draw_legible_text(rt, brush, lay, orig, 1.0, out_op, inp.style.outline_enabled, None);
                        brush.SetColor(&color(unsung_rgb[0], unsung_rgb[1], unsung_rgb[2], 0.72 * out_op));
                        rt.DrawTextLayout(
                            orig,
                            lay,
                            brush,
                            D2D1_DRAW_TEXT_OPTIONS_NO_SNAP | D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
                        );
                    }
                    if let Some(ref lay) = out_sec.filter(|_| !tr.promote_from_secondary) {
                        let orig = v2(PAD_X, line2_y + kin.out_dy * 0.85);
                        Self::draw_legible_text(rt, brush, lay, orig, 1.0, out_op, inp.style.outline_enabled, None);
                        let base_a = if tr.outgoing_secondary_is_translation { 0.88 } else { 0.88 };
                        brush.SetColor(&color(unsung_rgb[0], unsung_rgb[1], unsung_rgb[2], base_a * out_op));
                        rt.DrawTextLayout(
                            orig,
                            lay,
                            brush,
                            D2D1_DRAW_TEXT_OPTIONS_NO_SNAP | D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
                        );
                    }
                    if (kin.out_scale - 1.0).abs() > 0.001 {
                        rt.SetTransform(&identity_xf);
                    }
                }
            }

            // 2. Incoming active line glide-in + scale-settle + fade-in
            let in_op = (opacity * kin.in_alpha).clamp(0.0, 1.0);
            let primary_live_lifts = live_lifts.map_or(&[][..], |l| l.primary);
            let secondary_live_lifts = live_lifts.map_or(&[][..], |l| l.secondary);
            let primary_t = live_lifts
                .and_then(|l| l.primary_word_time_sec)
                .unwrap_or(inp.frame.lyric_time_sec);
            let secondary_t = live_lifts
                .and_then(|l| l.secondary_word_time_sec)
                .unwrap_or(inp.frame.lyric_time_sec);
            if in_op > 0.004 {
                let in_base_xf = if (kin.in_scale - 1.0).abs() > 0.001 {
                    let sc = kin.in_scale;
                    let cx = pivot_x(primary_align);
                    let cy = line1_y + line1_h * 0.5 + kin.in_dy;
                    let xf = windows_numerics::Matrix3x2 {
                        M11: sc,
                        M12: 0.0,
                        M21: 0.0,
                        M22: sc,
                        M31: cx * (1.0 - sc),
                        M32: cy * (1.0 - sc),
                    };
                    rt.SetTransform(&xf);
                    xf
                } else {
                    identity_xf
                };
                let origin1 = v2(PAD_X, line1_y + kin.in_dy);
                let cjk_primary = crate::lyrics::cjk_glow_density_scale(inp.frame.primary)
                    .clamp(0.68, 1.0);
                Self::draw_vocal_line(
                    rt,
                    brush,
                    &VocalDrawParams {
                        dwrite: &self.dwrite,
                        layout: &primary,
                        shaped: primary_shaped.as_deref(),
                        line_text: inp.frame.primary,
                        words: primary_words,
                        units: primary_units,
                        live_lifts: primary_live_lifts,
                        motion: inp.style.lyrics_motion,
                        reduce_motion: inp.style.reduce_motion,
                        base_xf: in_base_xf,
                        origin: origin1,
                        h_dip,
                        font_size,
                        opacity: in_op,
                        sweep: inp.frame.sweep,
                        lyric_time_sec: primary_t,
                        sung_rgb: primary_sung,
                        unsung_rgb,
                        unsung_alpha_mul: 1.0,
                        sung_alpha_mul: 1.0,
                        outline_enabled: inp.style.outline_enabled,
                        outline_r,
                        float_enabled: inp.style.float_enabled,
                        float_scale: 1.0,
                        glow_enabled: inp.style.glow_enabled,
                        glow_intensity,
                        glow_scale: 1.0,
                        cjk_glow_factor: cjk_primary,
                    },
                );
                rt.SetTransform(&identity_xf);
            }

            let sec_op = (opacity * kin.sec_in_alpha).clamp(0.0, 1.0);
            if sec_op > 0.004 {
                if let Some(ref rom_lay) = romaji_layout {
                    let origin_rom = v2(PAD_X, rom_y + kin.sec_in_dy);
                    Self::draw_legible_text(
                        rt,
                        brush,
                        rom_lay,
                        origin_rom,
                        1.0,
                        sec_op,
                        inp.style.outline_enabled,
                        None,
                    );
                    brush.SetColor(&color(
                        unsung_rgb[0],
                        unsung_rgb[1],
                        unsung_rgb[2],
                        0.74 * sec_op,
                    ));
                    rt.DrawTextLayout(
                        origin_rom,
                        rom_lay,
                        brush,
                        D2D1_DRAW_TEXT_OPTIONS_NO_SNAP | D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
                    );
                }

                if let Some((sec_layout, sec_shaped)) = secondary.as_ref() {
                    let origin2 = v2(PAD_X, line2_y + kin.sec_in_dy);
                    let sec_txt = inp.frame.secondary.unwrap_or("");
                    let cjk_sec = crate::lyrics::cjk_glow_density_scale(sec_txt).clamp(0.68, 1.0);
                    match inp.frame.secondary_kind {
                        SecondaryKind::DuetVocal => {
                            let duet_font_sz = (font_size * 0.78).max(secondary_font_size(font_size));
                            let sec_sung = if inp.frame.secondary_is_duet_secondary {
                                duet_secondary_color(base_sung)
                            } else {
                                base_sung
                            };
                            Self::draw_vocal_line(
                                rt,
                                brush,
                                &VocalDrawParams {
                                    dwrite: &self.dwrite,
                                    layout: sec_layout,
                                    shaped: sec_shaped.as_deref(),
                                    line_text: sec_txt,
                                    words: secondary_words,
                                    units: secondary_units,
                                    live_lifts: secondary_live_lifts,
                                    motion: inp.style.lyrics_motion,
                                    reduce_motion: inp.style.reduce_motion,
                                    base_xf: identity_xf,
                                    origin: origin2,
                                    h_dip,
                                    font_size: duet_font_sz,
                                    opacity: sec_op,
                                    sweep: inp.frame.secondary_sweep,
                                    lyric_time_sec: secondary_t,
                                    sung_rgb: sec_sung,
                                    unsung_rgb,
                                    unsung_alpha_mul: 0.90,
                                    sung_alpha_mul: 1.0,
                                    outline_enabled: inp.style.outline_enabled,
                                    outline_r: (outline_r * 0.85).max(1.0),
                                    float_enabled: inp.style.float_enabled,
                                    float_scale: 0.85,
                                    glow_enabled: inp.style.glow_enabled,
                                    glow_intensity,
                                    glow_scale: 0.85,
                                    cjk_glow_factor: cjk_sec,
                                },
                            );
                            rt.SetTransform(&identity_xf);
                        }
                        SecondaryKind::BackgroundVocal => {
                            let bg_font_sz = secondary_font_size(font_size);
                            let bg_sung = bg_vocal_sung_color(primary_sung);
                            Self::draw_vocal_line(
                                rt,
                                brush,
                                &VocalDrawParams {
                                    dwrite: &self.dwrite,
                                    layout: sec_layout,
                                    shaped: sec_shaped.as_deref(),
                                    line_text: sec_txt,
                                    words: secondary_words,
                                    units: secondary_units,
                                    live_lifts: secondary_live_lifts,
                                    motion: inp.style.lyrics_motion,
                                    reduce_motion: inp.style.reduce_motion,
                                    base_xf: identity_xf,
                                    origin: origin2,
                                    h_dip,
                                    font_size: bg_font_sz,
                                    opacity: sec_op,
                                    sweep: inp.frame.secondary_sweep,
                                    lyric_time_sec: secondary_t,
                                    sung_rgb: bg_sung,
                                    unsung_rgb,
                                    unsung_alpha_mul: 0.58,
                                    sung_alpha_mul: 0.88,
                                    outline_enabled: inp.style.outline_enabled,
                                    outline_r: 1.0,
                                    float_enabled: inp.style.float_enabled,
                                    float_scale: 0.72,
                                    glow_enabled: inp.style.glow_enabled,
                                    glow_intensity,
                                    glow_scale: 0.65,
                                    cjk_glow_factor: cjk_sec,
                                },
                            );
                            rt.SetTransform(&identity_xf);
                        }
                        SecondaryKind::Translation | SecondaryKind::NextLine => {
                            Self::draw_legible_text(
                                rt,
                                brush,
                                sec_layout,
                                origin2,
                                1.0,
                                sec_op,
                                inp.style.outline_enabled,
                                None,
                            );
                            let a = if inp.frame.secondary_is_translation {
                                0.88
                            } else {
                                0.88
                            };
                            brush.SetColor(&color(
                                unsung_rgb[0],
                                unsung_rgb[1],
                                unsung_rgb[2],
                                a * sec_op,
                            ));
                            rt.DrawTextLayout(
                                origin2,
                                sec_layout,
                                brush,
                                D2D1_DRAW_TEXT_OPTIONS_NO_SNAP
                                    | D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
                            );
                        }
                    }
                }

                if let Some((tri_layout, tri_shaped)) = tertiary.as_ref() {
                    let tri_txt = inp.frame.tertiary.unwrap_or("");
                    let tri_font_sz = (font_size * 0.72).max(13.0);
                    let tri_sung = if inp.frame.tertiary_is_duet_secondary {
                        duet_secondary_color(base_sung)
                    } else {
                        base_sung
                    };
                    let tri_live_lifts = live_lifts.map_or(&[][..], |l| l.tertiary);
                    let tri_t = live_lifts
                        .and_then(|l| l.tertiary_word_time_sec)
                        .unwrap_or(inp.frame.lyric_time_sec);
                    let cjk_tri = crate::lyrics::cjk_glow_density_scale(tri_txt).clamp(0.68, 1.0);
                    Self::draw_vocal_line(
                        rt,
                        brush,
                        &VocalDrawParams {
                            dwrite: &self.dwrite,
                            layout: tri_layout,
                            shaped: tri_shaped.as_deref(),
                            line_text: tri_txt,
                            words: tertiary_words,
                            units: tertiary_units,
                            live_lifts: tri_live_lifts,
                            motion: inp.style.lyrics_motion,
                            reduce_motion: inp.style.reduce_motion,
                            base_xf: identity_xf,
                            origin: v2(PAD_X, line3_y),
                            h_dip,
                            font_size: tri_font_sz,
                            opacity: opacity.clamp(0.0, 1.0),
                            sweep: inp.frame.tertiary_sweep,
                            lyric_time_sec: tri_t,
                            sung_rgb: tri_sung,
                            unsung_rgb,
                            unsung_alpha_mul: 0.90,
                            sung_alpha_mul: 1.0,
                            outline_enabled: inp.style.outline_enabled,
                            outline_r: (outline_r * 0.80).max(1.0),
                            float_enabled: inp.style.float_enabled,
                            float_scale: 0.78,
                            glow_enabled: inp.style.glow_enabled,
                            glow_intensity,
                            glow_scale: 0.78,
                            cjk_glow_factor: cjk_tri,
                        },
                    );
                    rt.SetTransform(&identity_xf);
                }
            }

            rt.PopAxisAlignedClip();

            // Right after locking or unlocking both are visible for a moment: the toolbar fades
            // around the padlock, which stays in its place.
            if hover_t > 0.004 {
                self.draw_controls(rt, brush, inp, w_dip, hover_t);
            }
            self.draw_locked_unlock_badge(
                rt,
                brush,
                w_dip,
                inp.unlock_reveal_t.clamp(0.0, 1.0),
                inp.unlock_hover_t.clamp(0.0, 1.0),
            );

            if let Err(e) = rt.EndDraw(None, None) {
                self.end_draw_errors += 1;
                // Force a full surface rebuild next frame (D2DERR_RECREATE_TARGET and friends).
                self.surface = None;
                return Err(format!("EndDraw: {e}"));
            }
        }
        Ok(())
    }

    fn word_range_for_u16(text: &str, u16_pos: u32) -> (u32, u32) {
        let mut cur = 0u32;
        let mut word_start = 0u32;
        let mut in_word = false;
        for ch in text.chars() {
            let next = cur + ch.len_utf16() as u32;
            if ch.is_whitespace() {
                if in_word && u16_pos >= word_start && u16_pos < cur {
                    return (word_start, cur);
                }
                if u16_pos >= cur && u16_pos < next {
                    return (cur, next);
                }
                in_word = false;
            } else if !in_word {
                word_start = cur;
                in_word = true;
            }
            cur = next;
        }
        if in_word {
            (word_start, cur)
        } else {
            (u16_pos, u16_pos)
        }
    }

    fn build_glyph_slices(
        shaped: &ShapedLyricLine,
        p: &VocalDrawParams<'_>,
        sweep_region: Option<SweepRegion>,
    ) -> Vec<GlyphSpanSlice> {
        let _ = p.h_dip;
        let float_on = p.float_enabled && !p.reduce_motion;
        let lift_scale = p.motion.lift_distance.scale();
        let size_scale = (clamp_font_size(p.font_size) / FONT_SIZE_DEFAULT).clamp(0.75, 1.45);
        let char_lift_dist = LyricsAnimator::CHAR_LIFT_PX * lift_scale * size_scale * p.float_scale;
        let by_word = p.motion.latin_by_word;
        let t_sweep = p.lyric_time_sec;

        #[derive(Clone, Copy)]
        struct UnitMotionEval {
            base_lift: f32,
            prog: f32,
            max_scale_delta: f32,
            is_cjk: bool,
            word_dur: f64,
            latin_char_float_enabled: bool,
            emph_float_enabled: bool,
            single_char_float_active: bool,
            eff_lift_y: f32,
            single_char_scale: f32,
            use_cjk_wave: bool,
        }

        let unit_evals: Vec<UnitMotionEval> = if float_on && !p.units.is_empty() {
            p.units
                .iter()
                .enumerate()
                .map(|(ui, cu)| {
                    let base_lift = if let Some(&live_dy) = p.live_lifts.get(ui) {
                        live_dy * p.float_scale
                    } else if t_sweep > cu.start_sec {
                        let ramp = (cu.end_sec - cu.start_sec).clamp(0.035, 0.065);
                        let u = ((t_sweep - cu.start_sec) / ramp).clamp(0.0, 1.0) as f32;
                        -char_lift_dist * (u * u * (3.0 - 2.0 * u))
                    } else {
                        0.0
                    };
                    let prog = cu.sweep_progress(t_sweep);
                    let plan = eval_lyric_unit_visual_plan_with_fx(
                        cu,
                        p.motion.auto_emphasis,
                        p.motion.tagged_emphasis_fx,
                        p.motion.auto_emphasis_fx,
                        p.motion.non_emphasis_effect,
                        p.motion.latin_long_word_float,
                        p.reduce_motion,
                    );
                    let max_scale_delta = (plan.peak_scale - 1.0).max(0.0);
                    let is_cjk = is_cjk_ideographic_unit(&cu.ch_str);
                    let word_dur = cu.effective_word_dur_sec();
                    let single_char_latin_float =
                        !is_cjk && !by_word && plan.latin_char_float_enabled;
                    let single_char_word_prog = if single_char_latin_float {
                        cu.parent_word_sweep_progress(t_sweep)
                    } else {
                        0.0
                    };
                    let single_char_float_active = single_char_latin_float
                        && single_char_word_prog > 0.002
                        && single_char_word_prog < 0.996;
                    let eff_lift_y = if single_char_float_active {
                        eval_latin_char_float_offset_with_scale(
                            cu.word_local_u(),
                            single_char_word_prog,
                            base_lift,
                            word_dur,
                            false,
                            plan.emph_float_enabled,
                            lift_scale * size_scale * p.float_scale,
                        )
                    } else {
                        base_lift
                    };
                    let single_char_scale = if single_char_float_active && max_scale_delta > 0.0001
                    {
                        1.0 + eval_frontier_scale_delta(
                            cu.word_local_u(),
                            single_char_word_prog,
                            max_scale_delta,
                            false,
                        )
                    } else {
                        1.0
                    };
                    let cjk_char_dur = (cu.end_sec - cu.start_sec).max(0.0);
                    let use_cjk_wave = is_cjk
                        && p.motion.frontier_wave
                        && p.motion.cjk_wave_shear
                        && cjk_char_dur >= 0.16;
                    UnitMotionEval {
                        base_lift,
                        prog,
                        max_scale_delta,
                        is_cjk,
                        word_dur,
                        latin_char_float_enabled: plan.latin_char_float_enabled,
                        emph_float_enabled: plan.emph_float_enabled,
                        single_char_float_active,
                        eff_lift_y,
                        single_char_scale,
                        use_cjk_wave,
                    }
                })
                .collect()
        } else {
            Vec::new()
        };

        let word_dys: Vec<f32> = if float_on && unit_evals.is_empty() {
            p.words
                .iter()
                .map(|w| {
                    let raw = eval_word_float_offset_dip(w, t_sweep, p.font_size) * p.float_scale;
                    if raw.abs() < 0.02 { 0.0 } else { raw }
                })
                .collect()
        } else {
            Vec::new()
        };

        // Pre-count non-whitespace clusters per unit for smooth staggered Latin long-word float.
        let mut unit_cluster_counts: Vec<usize> = vec![0; p.units.len()];
        let line_u16: Vec<u16> = p.line_text.encode_utf16().collect();
        let is_u16_ws = |u16_pos: u32| -> bool {
            line_u16
                .get(u16_pos as usize)
                .is_some_and(|&c| matches!(c, 0x0020 | 0x0009 | 0x000A | 0x000D | 0x3000))
        };
        let find_unit_idx = |u16_start: u32, u16_len: u32| -> Option<usize> {
            if p.units.is_empty() {
                return None;
            }
            let cl_end = u16_start.saturating_add(u16_len.max(1));
            let idx = p
                .units
                .partition_point(|u| u.utf16_start <= u16_start)
                .saturating_sub(1);
            if let Some(u) = p.units.get(idx) {
                let u_end = u.utf16_start.saturating_add(u.utf16_len);
                if u16_start < u_end && cl_end > u.utf16_start {
                    return Some(idx);
                }
            }
            p.units.iter().position(|u| {
                let u_end = u.utf16_start.saturating_add(u.utf16_len);
                u.utf16_len > 0 && u16_start < u_end && cl_end > u.utf16_start
            })
        };
        if !unit_evals.is_empty() {
            for run in &shaped.runs {
                for cl in &run.clusters {
                    if !cl.glyph_range.is_empty() && !is_u16_ws(cl.u16_start) {
                        if let Some(uidx) = find_unit_idx(cl.u16_start, cl.u16_len) {
                            unit_cluster_counts[uidx] += 1;
                        }
                    }
                }
            }
        }
        let mut unit_cluster_seen: Vec<usize> = vec![0; p.units.len()];

        let mut slices: Vec<GlyphSpanSlice> = Vec::new();
        for (ri, run) in shaped.runs.iter().enumerate() {
            let run_rtl = run.is_rtl();
            let pad = run.overhang_margin();
            let run_cy = p.origin.Y + run.visual_center_y();
            for (ci, cl) in run.clusters.iter().enumerate() {
                if cl.glyph_range.is_empty() {
                    continue;
                }
                let (x_lo, x_hi) = run.cluster_x_bounds(cl);
                let wl = p.origin.X + x_lo;
                let wr = p.origin.X + x_hi;
                let cx_dip = 0.5 * (wl + wr);
                let cluster_w = (wr - wl).max(1.0);
                let is_ws = is_u16_ws(cl.u16_start);

                let (dy, scale, shear) = if !float_on {
                    (0.0f32, 1.0f32, 0.0f32)
                } else if !unit_evals.is_empty() {
                    if run_rtl {
                        let (ws, we) = Self::word_range_for_u16(p.line_text, cl.u16_start);
                        let mut best_dy = 0.0f32;
                        let mut best_sc = 1.0f32;
                        for (ui, u) in p.units.iter().enumerate() {
                            let u_end = u.utf16_start.saturating_add(u.utf16_len);
                            if u_end > ws && u.utf16_start < we {
                                let ev = unit_evals[ui];
                                if ev.base_lift.abs() > best_dy.abs() {
                                    best_dy = ev.base_lift;
                                }
                                if ev.max_scale_delta > 0.0001 && ev.prog > 0.002 && ev.prog < 0.996 {
                                    let sc = 1.0
                                        + eval_frontier_scale_delta(
                                            0.5,
                                            ev.prog,
                                            ev.max_scale_delta,
                                            true,
                                        );
                                    if sc > best_sc {
                                        best_sc = sc;
                                    }
                                }
                            }
                        }
                        (best_dy, best_sc, 0.0)
                    } else if let Some(uidx) = find_unit_idx(cl.u16_start, cl.u16_len) {
                        let ev = unit_evals[uidx];
                        let non_ws_count = unit_cluster_counts[uidx];
                        let local_u = if !is_ws && non_ws_count > 1 {
                            let k = unit_cluster_seen[uidx];
                            unit_cluster_seen[uidx] = (k + 1).min(non_ws_count - 1);
                            k as f32 / (non_ws_count - 1) as f32
                        } else {
                            0.5
                        };
                        if by_word
                            && !ev.is_cjk
                            && ev.latin_char_float_enabled
                            && non_ws_count > 1
                            && ev.prog > 0.002
                            && ev.prog < 0.996
                        {
                            if is_ws {
                                (ev.base_lift, 1.0, 0.0)
                            } else {
                                let gl = eval_latin_char_float_offset_with_scale(
                                    local_u,
                                    ev.prog,
                                    ev.base_lift,
                                    ev.word_dur,
                                    false,
                                    ev.emph_float_enabled,
                                    lift_scale * size_scale * p.float_scale,
                                );
                                let gs = if ev.max_scale_delta > 0.0001 {
                                    1.0 + eval_frontier_scale_delta(
                                        local_u,
                                        ev.prog,
                                        ev.max_scale_delta,
                                        false,
                                    )
                                } else {
                                    1.0
                                };
                                (gl, gs, 0.0)
                            }
                        } else if ev.use_cjk_wave && ev.prog > 0.002 && ev.prog < 0.996 {
                            let (clift, cshear) = eval_restrained_cjk_wave_motion(
                                ev.eff_lift_y,
                                cluster_w,
                                ev.prog,
                                false,
                                true,
                            );
                            let sc = if ev.max_scale_delta > 0.0001 {
                                1.0 + eval_frontier_scale_delta(
                                    0.5,
                                    ev.prog,
                                    ev.max_scale_delta,
                                    false,
                                )
                            } else {
                                1.0
                            };
                            (clift, sc, cshear)
                        } else {
                            let sc = if ev.single_char_float_active {
                                ev.single_char_scale
                            } else if ev.max_scale_delta > 0.0001
                                && ev.prog > 0.002
                                && ev.prog < 0.996
                            {
                                1.0 + eval_frontier_scale_delta(
                                    0.5,
                                    ev.prog,
                                    ev.max_scale_delta,
                                    false,
                                )
                            } else {
                                1.0
                            };
                            (ev.eff_lift_y, sc, 0.0)
                        }
                    } else {
                        (0.0, 1.0, 0.0)
                    }
                } else if p.words.is_empty() {
                    (0.0, 1.0, 0.0)
                } else if run_rtl {
                    let (ws, we) = Self::word_range_for_u16(p.line_text, cl.u16_start);
                    let mut best = 0.0f32;
                    for (wi, w) in p.words.iter().enumerate() {
                        let w_end = w.utf16_start.saturating_add(w.utf16_len);
                        if w_end > ws && w.utf16_start < we {
                            let d = word_dys[wi];
                            if d.abs() > best.abs() {
                                best = d;
                            }
                        }
                    }
                    (best, 1.0, 0.0)
                } else {
                    let cl_end = cl.u16_start.saturating_add(cl.u16_len.max(1));
                    let mut idx = p
                        .words
                        .partition_point(|w| w.utf16_start <= cl.u16_start)
                        .saturating_sub(1);
                    let mut matched = false;
                    if let Some(w) = p.words.get(idx) {
                        let w_end = w.utf16_start.saturating_add(w.utf16_len);
                        if cl.u16_start < w_end && cl_end > w.utf16_start {
                            matched = true;
                        }
                    }
                    if !matched {
                        if let Some(found) = p.words.iter().position(|w| {
                            let w_end = w.utf16_start.saturating_add(w.utf16_len);
                            w.utf16_len > 0 && cl.u16_start < w_end && cl_end > w.utf16_start
                        }) {
                            idx = found;
                            matched = true;
                        }
                    }
                    (if matched { word_dys[idx] } else { 0.0 }, 1.0, 0.0)
                };

                let dy = if dy.abs() < 0.015 { 0.0 } else { dy };
                let scale = if (scale - 1.0).abs() < 0.002 { 1.0 } else { scale };
                let shear = if shear.abs() < 0.0005 { 0.0 } else { shear };
                let active_boost = if dy < -0.5 || scale > 1.01 { 1.18 } else { 1.0 };

                let fill = match sweep_region {
                    None => SpanFill::Unsung,
                    Some(SweepRegion::Full) => SpanFill::Sung,
                    Some(SweepRegion::Frontier {
                        frontier_x,
                        feather_half,
                        is_rtl,
                    }) => {
                        let band_lo = frontier_x - feather_half - pad;
                        let band_hi = frontier_x + feather_half + pad;
                        if is_rtl {
                            if wl >= band_hi {
                                SpanFill::Sung
                            } else if wr <= band_lo {
                                SpanFill::Unsung
                            } else {
                                SpanFill::SweepFrontier
                            }
                        } else if wr <= band_lo {
                            SpanFill::Sung
                        } else if wl >= band_hi {
                            SpanFill::Unsung
                        } else {
                            SpanFill::SweepFrontier
                        }
                    }
                };

                let is_unit_xf = scale == 1.0 && shear == 0.0;
                if !cl.is_color_glyph && is_unit_xf {
                    if let Some(last) = slices.last_mut() {
                        if last.color_cluster_idx.is_none()
                            && last.scale == 1.0
                            && last.shear == 0.0
                            && last.run_idx == ri
                            && last.glyph_range.end == cl.glyph_range.start
                            && last.fill == fill
                            && (last.dy - dy).abs() < 0.02
                            && (last.active_boost - active_boost).abs() < 0.01
                        {
                            last.glyph_range.end = cl.glyph_range.end;
                            continue;
                        }
                    }
                }
                slices.push(GlyphSpanSlice {
                    run_idx: ri,
                    glyph_range: cl.glyph_range.clone(),
                    dy,
                    scale,
                    shear,
                    pivot_x: cx_dip,
                    pivot_y: run_cy,
                    active_boost,
                    fill,
                    color_cluster_idx: cl.is_color_glyph.then_some(ci),
                    center_x_dip: cx_dip,
                });
            }
        }
        slices
    }

    unsafe fn make_sweep_gradient(
        rt: &ID2D1RenderTarget,
        frontier_x: f32,
        feather_half: f32,
        is_rtl: bool,
        col_in: D2D1_COLOR_F,
        col_out: D2D1_COLOR_F,
    ) -> Option<(ID2D1LinearGradientBrush, f32, f32)> {
        let half = feather_half.clamp(0.5, 20.0);
        let x0 = frontier_x - half;
        let x1 = frontier_x + half;
        let stops = if is_rtl {
            [
                D2D1_GRADIENT_STOP { position: 0.0, color: col_out },
                D2D1_GRADIENT_STOP { position: 1.0, color: col_in },
            ]
        } else {
            [
                D2D1_GRADIENT_STOP { position: 0.0, color: col_in },
                D2D1_GRADIENT_STOP { position: 1.0, color: col_out },
            ]
        };
        let coll = rt
            .CreateGradientStopCollection(&stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP)
            .ok()?;
        let props = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
            startPoint: v2(x0, 0.0),
            endPoint: v2(x1, 0.0),
        };
        let grad = rt.CreateLinearGradientBrush(&props, None, &coll).ok()?;
        Some((grad, x0, x1))
    }

    fn resolve_sweep_region(p: &VocalDrawParams<'_>) -> Option<SweepRegion> {
        let base_half = (p.font_size * 0.34).clamp(6.0, 15.0);
        match p.sweep {
            Sweep::None => None,
            Sweep::Full => Some(SweepRegion::Full),
            Sweep::Words { word, frac } => {
                // Prefer full `LyricCharUnit` piecewise `sub_syllables` sweep when available.
                let (u16_start, u16_len, prog, is_first, is_last) = if !p.units.is_empty() {
                    let started = p.units.partition_point(|u| u.start_sec <= p.lyric_time_sec);
                    if started == 0 {
                        if word == 0 && frac <= 0.002 {
                            return None;
                        }
                        let w = p.words.get(word)?;
                        (
                            w.utf16_start,
                            w.utf16_len,
                            frac.clamp(0.0, 1.0),
                            word == 0,
                            word + 1 >= p.words.len(),
                        )
                    } else {
                        let idx = started - 1;
                        let cu = &p.units[idx];
                        (
                            cu.utf16_start,
                            cu.utf16_len,
                            cu.sweep_progress(p.lyric_time_sec),
                            idx == 0,
                            idx + 1 >= p.units.len(),
                        )
                    }
                } else {
                    let w = p.words.get(word)?;
                    (
                        w.utf16_start,
                        w.utf16_len,
                        frac.clamp(0.0, 1.0),
                        word == 0,
                        word + 1 >= p.words.len(),
                    )
                };
                if is_first && prog <= 0.002 {
                    return None;
                }
                if is_last && prog >= 0.996 {
                    return Some(SweepRegion::Full);
                }
                let hit = |pos: u32, trailing: bool| -> Option<f32> {
                    let (mut x, mut y) = (0.0f32, 0.0f32);
                    let mut m = DWRITE_HIT_TEST_METRICS::default();
                    unsafe { p.layout.HitTestTextPosition(pos, trailing, &mut x, &mut y, &mut m) }
                        .ok()?;
                    Some(x)
                };
                let x0 = hit(u16_start, false)?;
                let x1 = hit(u16_start + u16_len.saturating_sub(1), true)?;
                let is_rtl = x1 < x0;
                let mut frontier = x0 + (x1 - x0) * prog.clamp(0.0, 1.0);
                let mut feather_half = base_half;
                if is_first {
                    feather_half = base_half.min(((frontier - x0).abs() * 1.25).max(1.0));
                }
                if is_last && prog > 0.80 {
                    let tail = ((prog - 0.80) / 0.20).clamp(0.0, 1.0);
                    let sign = if is_rtl { -1.0f32 } else { 1.0f32 };
                    frontier += sign * base_half * tail;
                }
                Some(SweepRegion::Frontier {
                    frontier_x: p.origin.X + frontier,
                    feather_half,
                    is_rtl,
                })
            }
        }
    }

    unsafe fn draw_vocal_line(
        rt: &ID2D1RenderTarget,
        brush: &ID2D1SolidColorBrush,
        p: &VocalDrawParams<'_>,
    ) {
        let sweep_region = Self::resolve_sweep_region(p);

        let Some(shaped) = p.shaped else {
            Self::draw_legible_text(
                rt,
                brush,
                p.layout,
                p.origin,
                p.outline_r,
                p.opacity,
                p.outline_enabled,
                None,
            );
            let col = if sweep_region.is_some() {
                color(
                    p.sung_rgb[0],
                    p.sung_rgb[1],
                    p.sung_rgb[2],
                    p.opacity * p.sung_alpha_mul,
                )
            } else {
                color(
                    p.unsung_rgb[0],
                    p.unsung_rgb[1],
                    p.unsung_rgb[2],
                    p.opacity * p.unsung_alpha_mul,
                )
            };
            brush.SetColor(&col);
            rt.DrawTextLayout(
                p.origin,
                p.layout,
                brush,
                D2D1_DRAW_TEXT_OPTIONS_NO_SNAP | D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
            );
            return;
        };

        let slices = Self::build_glyph_slices(shaped, p, sweep_region);
        if slices.is_empty() {
            return;
        }
        let has_frontier = slices.iter().any(|s| s.fill == SpanFill::SweepFrontier);
        let solid_brush: &ID2D1Brush = brush;

        let slice_has_xf = |sl: &GlyphSpanSlice| sl.scale != 1.0 || sl.shear != 0.0;
        let apply_slice_xf = |sl: &GlyphSpanSlice| -> (f32, bool) {
            if slice_has_xf(sl) {
                let local_xf = windows_numerics::Matrix3x2 {
                    M11: sl.scale,
                    M12: sl.shear,
                    M21: 0.0,
                    M22: sl.scale,
                    M31: sl.pivot_x * (1.0 - sl.scale),
                    M32: sl.pivot_y * (1.0 - sl.scale) + sl.dy - sl.pivot_x * sl.shear,
                };
                rt.SetTransform(&mul_matrix3x2(local_xf, p.base_xf));
                (p.origin.Y, true)
            } else {
                (p.origin.Y + sl.dy, false)
            }
        };

        // Pass 1: Soft radiant optical glow behind the outline & glyph fill (optimized 8+4 taps).
        if p.glow_enabled && p.glow_intensity > 0.01 {
            if let Some(sr) = sweep_region {
                const OUTER_DIRS: [(f32, f32); 8] = [
                    (1.0, 0.0),
                    (0.7071, 0.7071),
                    (0.0, 1.0),
                    (-0.7071, 0.7071),
                    (-1.0, 0.0),
                    (-0.7071, -0.7071),
                    (0.0, -1.0),
                    (0.7071, -0.7071),
                ];
                const INNER_DIRS: [(f32, f32); 4] = [
                    (1.0, 0.0),
                    (0.0, 1.0),
                    (-1.0, 0.0),
                    (0.0, -1.0),
                ];
                let glow_rgb = [
                    p.sung_rgb[0] + (1.0 - p.sung_rgb[0]) * 0.14,
                    p.sung_rgb[1] + (1.0 - p.sung_rgb[1]) * 0.14,
                    p.sung_rgb[2] + (1.0 - p.sung_rgb[2]) * 0.14,
                ];
                let clear_glow = color(glow_rgb[0], glow_rgb[1], glow_rgb[2], 0.0);
                // Hoist a single unit-alpha frontier gradient outside `for sl in &slices` and vary
                // ring alpha via `SetOpacity(alpha)` instead of allocating 2 gradients per slice.
                let hoisted_glow_grad = if has_frontier {
                    if let SweepRegion::Frontier {
                        frontier_x,
                        feather_half,
                        is_rtl,
                    } = sr
                    {
                        Self::make_sweep_gradient(
                            rt,
                            frontier_x,
                            feather_half,
                            is_rtl,
                            color(glow_rgb[0], glow_rgb[1], glow_rgb[2], 1.0),
                            clear_glow,
                        )
                    } else {
                        None
                    }
                } else {
                    None
                };
                for sl in &slices {
                    if sl.fill == SpanFill::Unsung {
                        continue;
                    }
                    if sl.color_cluster_idx.is_some() && sl.fill == SpanFill::SweepFrontier {
                        if let SweepRegion::Frontier { frontier_x, is_rtl, .. } = sr {
                            let in_sung = if is_rtl {
                                sl.center_x_dip >= frontier_x
                            } else {
                                sl.center_x_dip <= frontier_x
                            };
                            if !in_sung {
                                continue;
                            }
                        }
                    }
                    let g = (p.glow_intensity * p.glow_scale * p.cjk_glow_factor * sl.active_boost)
                        .clamp(0.0, 1.25);
                    if g <= 0.01 {
                        continue;
                    }
                    let op = p.opacity * p.sung_alpha_mul;
                    let r_out = (p.font_size * 0.21).clamp(4.2, 9.8) * (0.72 + 0.28 * g.min(1.0));
                    let r_in = (p.font_size * 0.095).clamp(2.2, 4.8) * (0.76 + 0.24 * g.min(1.0));
                    let a_out = (0.082 * g * op).clamp(0.0, 0.30);
                    let a_in = (0.195 * g * op).clamp(0.0, 0.48);
                    let run = &shaped.runs[sl.run_idx];
                    let (base_y, xf_pushed) = apply_slice_xf(sl);

                    for (dirs, radius, alpha) in [
                        (&OUTER_DIRS[..], r_out, a_out),
                        (&INNER_DIRS[..], r_in, a_in),
                    ] {
                        if sl.fill == SpanFill::SweepFrontier && sl.color_cluster_idx.is_none() {
                            if let Some((ref grad, gx0, gx1)) = hoisted_glow_grad {
                                grad.SetOpacity(alpha);
                                let gb: &ID2D1Brush = grad;
                                for &(ux, uy) in dirs {
                                    let dx = ux * radius;
                                    let dy = uy * radius;
                                    grad.SetStartPoint(v2(gx0 + dx, 0.0));
                                    grad.SetEndPoint(v2(gx1 + dx, 0.0));
                                    draw_glyph_span(
                                        rt,
                                        run,
                                        sl.glyph_range.clone(),
                                        (p.origin.X + dx, base_y + dy),
                                        gb,
                                    );
                                }
                            }
                        } else {
                            let ring_col = color(glow_rgb[0], glow_rgb[1], glow_rgb[2], alpha);
                            brush.SetColor(&ring_col);
                            for &(ux, uy) in dirs {
                                let ox = p.origin.X + ux * radius;
                                let oy = base_y + uy * radius;
                                if let Some(ci) = sl.color_cluster_idx {
                                    draw_color_glyph_cluster_monochrome(
                                        rt,
                                        Some(p.dwrite),
                                        run,
                                        &run.clusters[ci],
                                        (ox, oy),
                                        solid_brush,
                                    );
                                } else {
                                    draw_glyph_span(
                                        rt,
                                        run,
                                        sl.glyph_range.clone(),
                                        (ox, oy),
                                        solid_brush,
                                    );
                                }
                            }
                        }
                    }
                    if xf_pushed {
                        rt.SetTransform(&p.base_xf);
                    }
                }
            }
        }

        // Pass 2: Drop shadow + crisp dark outline (coalesce adjacent unit-xf slices sharing `(run_idx, dy)`).
        const DIRS: [(f32, f32); 8] = [
            (1.0, 0.0),
            (0.7071, 0.7071),
            (0.0, 1.0),
            (-0.7071, 0.7071),
            (-1.0, 0.0),
            (-0.7071, -0.7071),
            (0.0, -1.0),
            (0.7071, -0.7071),
        ];
        const SOFT_DIRS: [(f32, f32); 4] = [
            (0.7071, 0.7071),
            (-0.7071, 0.7071),
            (-0.7071, -0.7071),
            (0.7071, -0.7071),
        ];
        let shadow_r = p.outline_r * 1.9;
        let shadow_dy = p.outline_r * 1.4;
        let draw_legible_span = |run_idx: usize,
                                 range: &std::ops::Range<usize>,
                                 color_ci: Option<usize>,
                                 base_y: f32| {
            let run = &shaped.runs[run_idx];
            let tap = |dx: f32, dy: f32| {
                let ox = p.origin.X + dx;
                let oy = base_y + dy;
                if let Some(ci) = color_ci {
                    draw_color_glyph_cluster_monochrome(
                        rt,
                        Some(p.dwrite),
                        run,
                        &run.clusters[ci],
                        (ox, oy),
                        solid_brush,
                    );
                } else {
                    draw_glyph_span(rt, run, range.clone(), (ox, oy), solid_brush);
                }
            };
            if p.outline_enabled {
                brush.SetColor(&color(0.0, 0.0, 0.0, 0.24 * p.opacity));
                for &(ux, uy) in &SOFT_DIRS {
                    tap(ux * shadow_r, shadow_dy + uy * shadow_r);
                }
                brush.SetColor(&color(0.02, 0.02, 0.03, 0.62 * p.opacity));
                for &(ux, uy) in &DIRS {
                    tap(ux * p.outline_r, uy * p.outline_r);
                }
            } else {
                brush.SetColor(&color(0.0, 0.0, 0.0, 0.14 * p.opacity));
                for &(ux, uy) in &SOFT_DIRS {
                    tap(ux * p.outline_r * 1.2, p.outline_r * 1.2 + uy * p.outline_r * 0.9);
                }
            }
        };
        let mut idx = 0usize;
        while idx < slices.len() {
            let sl = &slices[idx];
            if sl.color_cluster_idx.is_some() || slice_has_xf(sl) {
                let (base_y, xf_pushed) = apply_slice_xf(sl);
                draw_legible_span(sl.run_idx, &sl.glyph_range, sl.color_cluster_idx, base_y);
                if xf_pushed {
                    rt.SetTransform(&p.base_xf);
                }
                idx += 1;
                continue;
            }
            let mut range = sl.glyph_range.clone();
            let mut end_idx = idx + 1;
            while end_idx < slices.len() {
                let next = &slices[end_idx];
                if next.color_cluster_idx.is_none()
                    && !slice_has_xf(next)
                    && next.run_idx == sl.run_idx
                    && range.end == next.glyph_range.start
                    && (next.dy - sl.dy).abs() < 0.02
                {
                    range.end = next.glyph_range.end;
                    end_idx += 1;
                } else {
                    break;
                }
            }
            draw_legible_span(sl.run_idx, &range, None, p.origin.Y + sl.dy);
            idx = end_idx;
        }

        // Pass 3: Unsung base fill + sung accent fill (feathered linear gradient brush on frontier, zero clip).
        let sung_col = color(
            p.sung_rgb[0],
            p.sung_rgb[1],
            p.sung_rgb[2],
            p.opacity * p.sung_alpha_mul,
        );
        let unsung_col = color(
            p.unsung_rgb[0],
            p.unsung_rgb[1],
            p.unsung_rgb[2],
            p.opacity * p.unsung_alpha_mul,
        );
        let frontier_grad = if has_frontier {
            match sweep_region {
                Some(SweepRegion::Frontier {
                    frontier_x,
                    feather_half,
                    is_rtl,
                }) => Self::make_sweep_gradient(
                    rt,
                    frontier_x,
                    feather_half,
                    is_rtl,
                    sung_col,
                    unsung_col,
                )
                .map(|(g, _, _)| g),
                _ => None,
            }
        } else {
            None
        };
        for sl in &slices {
            let run = &shaped.runs[sl.run_idx];
            let (base_y, xf_pushed) = apply_slice_xf(sl);
            let origin = (p.origin.X, base_y);
            if let Some(ci) = sl.color_cluster_idx {
                let col = match sl.fill {
                    SpanFill::Sung => sung_col,
                    SpanFill::Unsung => unsung_col,
                    SpanFill::SweepFrontier => {
                        let in_sung = match sweep_region {
                            Some(SweepRegion::Full) => true,
                            Some(SweepRegion::Frontier { frontier_x, is_rtl, .. }) => {
                                if is_rtl {
                                    sl.center_x_dip >= frontier_x
                                } else {
                                    sl.center_x_dip <= frontier_x
                                }
                            }
                            None => false,
                        };
                        if in_sung { sung_col } else { unsung_col }
                    }
                };
                draw_color_glyph_cluster(
                    rt,
                    Some(p.dwrite),
                    Some(p.layout),
                    run,
                    &run.clusters[ci],
                    origin,
                    None,
                    col,
                    brush,
                );
                if xf_pushed {
                    rt.SetTransform(&p.base_xf);
                }
                continue;
            }
            match sl.fill {
                SpanFill::Unsung => {
                    brush.SetColor(&unsung_col);
                    draw_glyph_span(rt, run, sl.glyph_range.clone(), origin, solid_brush);
                }
                SpanFill::Sung => {
                    brush.SetColor(&sung_col);
                    draw_glyph_span(rt, run, sl.glyph_range.clone(), origin, solid_brush);
                }
                SpanFill::SweepFrontier => {
                    if let Some(ref grad) = frontier_grad {
                        let gb: &ID2D1Brush = grad;
                        draw_glyph_span(rt, run, sl.glyph_range.clone(), origin, gb);
                    } else {
                        brush.SetColor(&sung_col);
                        draw_glyph_span(rt, run, sl.glyph_range.clone(), origin, solid_brush);
                    }
                }
            }
            if xf_pushed {
                rt.SetTransform(&p.base_xf);
            }
        }
    }

    /// Soft drop shadow + optional crisp dark outline under the glyph fill, used for static
    /// romaji / translation / next-line layouts and the whole-layout fallback.
    #[allow(clippy::too_many_arguments)]
    unsafe fn draw_legible_text(
        rt: &ID2D1RenderTarget,
        brush: &ID2D1SolidColorBrush,
        layout: &IDWriteTextLayout,
        origin: windows_numerics::Vector2,
        outline_r: f32,
        opacity: f32,
        outline_enabled: bool,
        clip_x: Option<(f32, f32, f32)>,
    ) {
        const DIRS: [(f32, f32); 8] = [
            (1.0, 0.0),
            (0.7071, 0.7071),
            (0.0, 1.0),
            (-0.7071, 0.7071),
            (-1.0, 0.0),
            (-0.7071, -0.7071),
            (0.0, -1.0),
            (0.7071, -0.7071),
        ];
        const SOFT_DIRS: [(f32, f32); 4] = [
            (0.7071, 0.7071),
            (-0.7071, 0.7071),
            (-0.7071, -0.7071),
            (0.7071, -0.7071),
        ];
        let draw_tap = |dx: f32, dy: f32| {
            let opts = D2D1_DRAW_TEXT_OPTIONS_NO_SNAP | D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT;
            if let Some((l, r, h_dip)) = clip_x {
                rt.PushAxisAlignedClip(
                    &D2D_RECT_F {
                        left: l + dx,
                        top: 0.0,
                        right: r + dx,
                        bottom: h_dip,
                    },
                    D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
                );
                rt.DrawTextLayout(v2(origin.X + dx, origin.Y + dy), layout, brush, opts);
                rt.PopAxisAlignedClip();
            } else {
                rt.DrawTextLayout(v2(origin.X + dx, origin.Y + dy), layout, brush, opts);
            }
        };
        let shadow_r = outline_r * 1.9;
        let shadow_dy = outline_r * 1.4;
        if outline_enabled {
            brush.SetColor(&color(0.0, 0.0, 0.0, 0.24 * opacity));
            for (ux, uy) in SOFT_DIRS {
                draw_tap(ux * shadow_r, shadow_dy + uy * shadow_r);
            }
            brush.SetColor(&color(0.02, 0.02, 0.03, 0.62 * opacity));
            for (ux, uy) in DIRS {
                draw_tap(ux * outline_r, uy * outline_r);
            }
        } else {
            brush.SetColor(&color(0.0, 0.0, 0.0, 0.14 * opacity));
            for (ux, uy) in SOFT_DIRS {
                draw_tap(ux * outline_r * 1.2, outline_r * 1.2 + uy * outline_r * 0.9);
            }
        }
    }

    fn build_continuous_rect_geom(&self, r: DipRect, radius: f32) -> Option<ID2D1PathGeometry> {
        let rect = crate::theme::RectF::new(r.x, r.y, r.w, r.h);
        let path = crate::d2d_renderer::build_continuous_rounded_rect_path(rect, radius);
        let geo = unsafe { self.d2d.CreatePathGeometry().ok()? };
        let sink = unsafe { geo.Open().ok()? };
        unsafe {
            match path {
                crate::d2d_renderer::ContinuousRectPath::Rect(rr) => {
                    sink.BeginFigure(v2(rr.x, rr.y), D2D1_FIGURE_BEGIN_FILLED);
                    sink.AddLine(v2(rr.right(), rr.y));
                    sink.AddLine(v2(rr.right(), rr.bottom()));
                    sink.AddLine(v2(rr.x, rr.bottom()));
                    sink.EndFigure(D2D1_FIGURE_END_CLOSED);
                }
                crate::d2d_renderer::ContinuousRectPath::Circle { start, cubics } => {
                    sink.BeginFigure(v2(start.0, start.1), D2D1_FIGURE_BEGIN_FILLED);
                    for c in cubics {
                        sink.AddBezier(&D2D1_BEZIER_SEGMENT {
                            point1: v2(c.c1.0, c.c1.1),
                            point2: v2(c.c2.0, c.c2.1),
                            point3: v2(c.end.0, c.end.1),
                        });
                    }
                    sink.EndFigure(D2D1_FIGURE_END_CLOSED);
                }
                crate::d2d_renderer::ContinuousRectPath::Path { start, commands, .. } => {
                    sink.BeginFigure(v2(start.0, start.1), D2D1_FIGURE_BEGIN_FILLED);
                    for cmd in commands {
                        match cmd {
                            crate::d2d_renderer::PathCmd2D::Line(pt) => sink.AddLine(v2(pt.0, pt.1)),
                            crate::d2d_renderer::PathCmd2D::Cubic(c) => {
                                sink.AddBezier(&D2D1_BEZIER_SEGMENT {
                                    point1: v2(c.c1.0, c.c1.1),
                                    point2: v2(c.c2.0, c.c2.1),
                                    point3: v2(c.end.0, c.end.1),
                                });
                            }
                        }
                    }
                    sink.EndFigure(D2D1_FIGURE_END_CLOSED);
                }
            }
            if sink.Close().is_err() {
                return None;
            }
        }
        Some(geo)
    }

    fn cached_continuous_rect_geom(&self, r: DipRect, radius: f32) -> Option<ID2D1PathGeometry> {
        let key = (
            (r.x * 4.0).round() as i32,
            (r.y * 4.0).round() as i32,
            (r.w * 4.0).round() as i32,
            (r.h * 4.0).round() as i32,
            (radius * 4.0).round() as i32,
        );
        {
            let cache = self.rect_geom_cache.borrow();
            if let Some((_, geo)) = cache.iter().find(|(k, _)| *k == key) {
                return Some(geo.clone());
            }
        }
        let geo = self.build_continuous_rect_geom(r, radius)?;
        let mut cache = self.rect_geom_cache.borrow_mut();
        if cache.len() >= 32 {
            cache.remove(0);
        }
        cache.push((key, geo.clone()));
        Some(geo)
    }

    unsafe fn fill_continuous_rect(
        &self,
        rt: &ID2D1RenderTarget,
        brush: &ID2D1SolidColorBrush,
        r: DipRect,
        radius: f32,
    ) {
        if r.w <= 0.0 || r.h <= 0.0 {
            return;
        }
        if let Some(geo) = self.cached_continuous_rect_geom(r, radius) {
            rt.FillGeometry(&geo, brush, None);
        }
    }

    unsafe fn stroke_continuous_rect(
        &self,
        rt: &ID2D1RenderTarget,
        brush: &ID2D1SolidColorBrush,
        r: DipRect,
        radius: f32,
        width: f32,
    ) {
        if r.w <= 0.0 || r.h <= 0.0 {
            return;
        }
        if let Some(geo) = self.cached_continuous_rect_geom(r, radius) {
            rt.DrawGeometry(&geo, brush, width, None);
        }
    }

    unsafe fn draw_controls(
        &self,
        rt: &ID2D1RenderTarget,
        brush: &ID2D1SolidColorBrush,
        inp: &OverlayRenderInput<'_>,
        w_dip: f32,
        hover_t: f32,
    ) {
        // Volume slider (left cluster, next to Mute button)
        let sr = volume_slider_rect(w_dip);
        let vol = inp.volume.clamp(0.0, 1.0);
        let track_h = 4.0f32;
        let track_y = sr.cy() - track_h * 0.5;
        let track_r = DipRect { x: sr.x, y: track_y, w: sr.w, h: track_h };
        brush.SetColor(&color(1.0, 1.0, 1.0, 0.24 * hover_t));
        self.fill_continuous_rect(rt, brush, track_r, track_h * 0.5);
        if vol > 0.005 {
            let fill_w = (sr.w * vol).max(track_h);
            let fill_r = DipRect { x: sr.x, y: track_y, w: fill_w, h: track_h };
            let [ar, ag, ab] = sung_color(inp.style.accent);
            brush.SetColor(&color(ar, ag, ab, 0.96 * hover_t));
            self.fill_continuous_rect(rt, brush, fill_r, track_h * 0.5);
        }
        let knob_x = sr.x + sr.w * vol;
        let knob_el = D2D1_ELLIPSE { point: v2(knob_x, sr.cy()), radiusX: 5.0, radiusY: 5.0 };
        brush.SetColor(&color(1.0, 1.0, 1.0, 0.98 * hover_t));
        rt.FillEllipse(&knob_el, brush);

        let accent_rgb = sung_color(inp.style.accent);
        self.draw_button_caption(rt, brush, inp, w_dip, hover_t);
        let round = self.round_stroke.as_ref();
        for (btn, r) in button_rects(w_dip) {
            if btn == OverlayButton::Lock && inp.style.locked {
                continue; // the unlock badge has taken its place
            }
            let btn_t = inp.button_hover_t[btn as usize].clamp(0.0, 1.0);
            let pressed = inp.pressed_button == Some(btn);
            let active_toggle = match btn {
                OverlayButton::ToggleTranslation => inp.style.show_translation,
                OverlayButton::ToggleSingleLine => inp.style.single_line,
                _ => false,
            };
            if active_toggle {
                brush.SetColor(&color(accent_rgb[0], accent_rgb[1], accent_rgb[2], 0.34 * hover_t));
                self.fill_continuous_rect(rt, brush, r, r.h * 0.5);
            }
            if btn_t > 0.004 || pressed {
                let fill = if pressed { 0.28 } else { 0.16 * btn_t };
                brush.SetColor(&color(1.0, 1.0, 1.0, fill * hover_t));
                self.fill_continuous_rect(rt, brush, r, r.h * 0.5);
            }
            let (cx, cy) = (r.cx(), r.cy());
            let a = 0.94 * hover_t;
            match btn {
                OverlayButton::Prev | OverlayButton::Next => {
                    let s = if btn == OverlayButton::Next { 1.0 } else { -1.0 };
                    brush.SetColor(&color(1.0, 1.0, 1.0, a));
                    self.stroke_polyline(
                        rt,
                        brush,
                        &[
                            (cx - 4.5 * s, cy - 5.4),
                            (cx + 2.8 * s, cy),
                            (cx - 4.5 * s, cy + 5.4),
                        ],
                        true,
                        1.65,
                    );
                    let bar_x = cx + 5.2 * s;
                    rt.DrawLine(v2(bar_x, cy - 5.2), v2(bar_x, cy + 5.2), brush, 1.65, round);
                }
                OverlayButton::PlayPause => {
                    brush.SetColor(&color(1.0, 1.0, 1.0, a));
                    if inp.playing {
                        for dx in [-3.1f32, 3.1] {
                            rt.DrawLine(
                                v2(cx + dx, cy - 5.4),
                                v2(cx + dx, cy + 5.4),
                                brush,
                                2.0,
                                round,
                            );
                        }
                    } else {
                        self.stroke_polyline(
                            rt,
                            brush,
                            &[(cx - 3.8, cy - 6.0), (cx + 5.6, cy), (cx - 3.8, cy + 6.0)],
                            true,
                            1.7,
                        );
                    }
                }
                OverlayButton::ToggleTranslation => {
                    // The app's own 文/A glyph: the same in every interface language.
                    let a = if active_toggle { a } else { 0.72 * hover_t };
                    brush.SetColor(&color(1.0, 1.0, 1.0, a));
                    const S: f32 = 8.6;
                    let strokes: [&[(f32, f32)]; 6] = [
                        &[(-0.36, -0.74), (-0.36, -0.56)],
                        &[(-0.72, -0.50), (0.02, -0.50)],
                        &[(-0.14, -0.48), (-0.34, -0.14), (-0.68, 0.10)],
                        &[(-0.54, -0.38), (-0.32, -0.12), (-0.06, 0.06)],
                        &[(0.02, 0.70), (0.36, -0.08), (0.70, 0.70)],
                        &[(0.15, 0.42), (0.57, 0.42)],
                    ];
                    for pts in strokes {
                        let pts: Vec<(f32, f32)> =
                            pts.iter().map(|&(x, y)| (cx + x * S, cy + y * S)).collect();
                        self.stroke_polyline(rt, brush, &pts, false, 1.35);
                    }
                }
                OverlayButton::ToggleSingleLine => {
                    // One or two lines of lyrics, as they are shown now.
                    brush.SetColor(&color(1.0, 1.0, 1.0, a));
                    if inp.style.single_line {
                        rt.DrawLine(v2(cx - 5.6, cy), v2(cx + 5.6, cy), brush, 2.0, round);
                    } else {
                        rt.DrawLine(v2(cx - 5.6, cy - 2.9), v2(cx + 5.6, cy - 2.9), brush, 2.0, round);
                        rt.DrawLine(v2(cx - 3.6, cy + 3.1), v2(cx + 3.6, cy + 3.1), brush, 1.6, round);
                    }
                }
                OverlayButton::Settings => {
                    self.draw_gear_outline(rt, brush, cx, cy, a);
                }
                OverlayButton::Close => {
                    brush.SetColor(&color(1.0, 1.0, 1.0, a));
                    rt.DrawLine(v2(cx - 4.4, cy - 4.4), v2(cx + 4.4, cy + 4.4), brush, 1.65, round);
                    rt.DrawLine(v2(cx + 4.4, cy - 4.4), v2(cx - 4.4, cy + 4.4), brush, 1.65, round);
                }
                OverlayButton::Lock => {
                    self.draw_padlock_outline(rt, brush, cx, cy, false, a);
                }
                OverlayButton::Mute => {
                    brush.SetColor(&color(1.0, 1.0, 1.0, a));
                    // Minimal speaker glyph
                    self.stroke_polyline(
                        rt,
                        brush,
                        &[
                            (cx - 5.8, cy - 2.4),
                            (cx - 3.0, cy - 2.4),
                            (cx + 0.6, cy - 5.4),
                            (cx + 0.6, cy + 5.4),
                            (cx - 3.0, cy + 2.4),
                            (cx - 5.8, cy + 2.4),
                        ],
                        true,
                        1.5,
                    );
                    if vol <= 0.005 {
                        rt.DrawLine(v2(cx + 3.2, cy - 2.2), v2(cx + 7.0, cy + 2.2), brush, 1.5, round);
                        rt.DrawLine(v2(cx + 7.0, cy - 2.2), v2(cx + 3.2, cy + 2.2), brush, 1.5, round);
                    } else {
                        rt.DrawLine(v2(cx + 3.6, cy - 1.8), v2(cx + 3.6, cy + 1.8), brush, 1.5, round);
                        if vol > 0.45 {
                            rt.DrawLine(v2(cx + 6.2, cy - 3.6), v2(cx + 6.2, cy + 3.6), brush, 1.5, round);
                        }
                    }
                }
            }
        }
    }

    /// Name of the hovered button of the right group, in the empty part of the toolbar beside it.
    unsafe fn draw_button_caption(
        &self,
        rt: &ID2D1RenderTarget,
        brush: &ID2D1SolidColorBrush,
        inp: &OverlayRenderInput<'_>,
        w_dip: f32,
        hover_t: f32,
    ) {
        const SIZE: f32 = 12.0;
        let captions = [
            (OverlayButton::ToggleTranslation, "显示翻译"),
            (
                OverlayButton::ToggleSingleLine,
                if inp.style.single_line { "单行" } else { "双行" },
            ),
            (OverlayButton::Settings, "设置"),
            (OverlayButton::Close, "关闭桌面歌词"),
            (OverlayButton::Lock, "锁定桌面歌词"),
        ];
        let Some((btn, key)) = captions
            .into_iter()
            .max_by(|a, b| {
                inp.button_hover_t[a.0 as usize].total_cmp(&inp.button_hover_t[b.0 as usize])
            })
            .filter(|(b, _)| inp.button_hover_t[*b as usize] > 0.004)
        else {
            return;
        };
        let rects = button_rects(w_dip);
        let left = rects[OverlayButton::Next as usize].1;
        let right = rects[OverlayButton::ToggleTranslation as usize].1;
        let room = right.x - 10.0 - (left.x + left.w + 12.0);
        let text: Vec<u16> = crate::i18n::translate_ui_text(key).encode_utf16().collect();
        let layout = self
            .loaded_fonts
            .as_ref()
            .and_then(|fonts| self.make_format(SIZE, 500, fonts).ok())
            .and_then(|format| {
                self.dwrite
                    .CreateTextLayout(&text, &format, room.max(1.0), right.h)
                    .ok()
            });
        let Some(layout) = layout else {
            return;
        };
        let _ = layout.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
        let _ = layout.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_TRAILING);
        let _ = layout.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        let mut m = DWRITE_TEXT_METRICS::default();
        if layout.GetMetrics(&mut m).is_err() || m.width > room {
            return; // no room at small sizes
        }
        let a = 0.78 * hover_t * inp.button_hover_t[btn as usize].clamp(0.0, 1.0);
        brush.SetColor(&color(1.0, 1.0, 1.0, a));
        rt.DrawTextLayout(
            v2(right.x - 10.0 - room, right.y),
            &layout,
            brush,
            D2D1_DRAW_TEXT_OPTIONS_NO_SNAP,
        );
    }

    unsafe fn draw_locked_unlock_badge(
        &self,
        rt: &ID2D1RenderTarget,
        brush: &ID2D1SolidColorBrush,
        w_dip: f32,
        reveal_t: f32,
        unlock_hover_t: f32,
    ) {
        if reveal_t <= 0.004 {
            return;
        }
        let r = unlock_badge_rect(w_dip);
        let pill_a = reveal_t * (0.36 + 0.34 * unlock_hover_t);
        brush.SetColor(&color(0.08, 0.09, 0.12, pill_a));
        self.fill_continuous_rect(rt, brush, r, r.h * 0.5);
        brush.SetColor(&color(1.0, 1.0, 1.0, reveal_t * (0.16 + 0.24 * unlock_hover_t)));
        self.stroke_continuous_rect(rt, brush, r, r.h * 0.5, 1.0);
        let icon_a = reveal_t * (0.72 + 0.26 * unlock_hover_t);
        self.draw_padlock_outline(rt, brush, r.cx(), r.cy(), true, icon_a);
    }

    unsafe fn draw_padlock_outline(
        &self,
        rt: &ID2D1RenderTarget,
        brush: &ID2D1SolidColorBrush,
        cx: f32,
        cy: f32,
        closed: bool,
        alpha: f32,
    ) {
        let pass = |ox: f32, oy: f32| {
            let body = DipRect {
                x: cx + ox - 5.2,
                y: cy + oy - 0.8,
                w: 10.4,
                h: 7.4,
            };
            self.stroke_continuous_rect(rt, brush, body, 1.9, 1.55);
            if let Ok(geo) = self.d2d.CreatePathGeometry() {
                if let Ok(sink) = geo.Open() {
                    let lift = if closed { 0.0 } else { 2.8 };
                    sink.BeginFigure(v2(cx + ox - 3.3, cy + oy - 0.8), D2D1_FIGURE_BEGIN_HOLLOW);
                    sink.AddLine(v2(cx + ox - 3.3, cy + oy - 3.6 - lift * 0.35));
                    sink.AddArc(&D2D1_ARC_SEGMENT {
                        point: v2(cx + ox + 3.3, cy + oy - 3.6 - lift * 0.35),
                        size: D2D_SIZE_F {
                            width: 3.3,
                            height: 3.3,
                        },
                        rotationAngle: 0.0,
                        sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE,
                        arcSize: D2D1_ARC_SIZE_SMALL,
                    });
                    if closed {
                        sink.AddLine(v2(cx + ox + 3.3, cy + oy - 0.8));
                    } else {
                        sink.AddLine(v2(cx + ox + 3.3, cy + oy - 0.8 - lift));
                    }
                    sink.EndFigure(D2D1_FIGURE_END_OPEN);
                    if sink.Close().is_ok() {
                        rt.DrawGeometry(&geo, brush, 1.6, None);
                    }
                }
            }
        };
        brush.SetColor(&color(0.0, 0.0, 0.0, 0.40 * alpha));
        pass(0.0, 0.8);
        brush.SetColor(&color(1.0, 1.0, 1.0, alpha));
        pass(0.0, 0.0);
    }

    unsafe fn draw_gear_outline(
        &self,
        rt: &ID2D1RenderTarget,
        brush: &ID2D1SolidColorBrush,
        cx: f32,
        cy: f32,
        alpha: f32,
    ) {
        let pass = |ox: f32, oy: f32| {
            rt.DrawEllipse(
                &D2D1_ELLIPSE {
                    point: v2(cx + ox, cy + oy),
                    radiusX: 2.8,
                    radiusY: 2.8,
                },
                brush,
                1.6,
                None,
            );
            rt.DrawEllipse(
                &D2D1_ELLIPSE {
                    point: v2(cx + ox, cy + oy),
                    radiusX: 5.5,
                    radiusY: 5.5,
                },
                brush,
                1.6,
                None,
            );
            for i in 0..8 {
                let ang = (i as f32) * (std::f32::consts::TAU / 8.0);
                let (sn, cs) = ang.sin_cos();
                rt.DrawLine(
                    v2(cx + ox + cs * 5.5, cy + oy + sn * 5.5),
                    v2(cx + ox + cs * 7.6, cy + oy + sn * 7.6),
                    brush,
                    1.7,
                    None,
                );
            }
        };
        brush.SetColor(&color(0.0, 0.0, 0.0, 0.36 * alpha));
        pass(0.0, 0.7);
        brush.SetColor(&color(1.0, 1.0, 1.0, alpha));
        pass(0.0, 0.0);
    }

    unsafe fn stroke_polyline(
        &self,
        rt: &ID2D1RenderTarget,
        brush: &ID2D1SolidColorBrush,
        pts: &[(f32, f32)],
        closed: bool,
        stroke_w: f32,
    ) {
        let Some(&(x0, y0)) = pts.first() else {
            return;
        };
        let Ok(geo) = self.d2d.CreatePathGeometry() else {
            return;
        };
        let Ok(sink) = geo.Open() else {
            return;
        };
        sink.BeginFigure(v2(x0, y0), D2D1_FIGURE_BEGIN_HOLLOW);
        for &(x, y) in &pts[1..] {
            sink.AddLine(v2(x, y));
        }
        sink.EndFigure(if closed { D2D1_FIGURE_END_CLOSED } else { D2D1_FIGURE_END_OPEN });
        if sink.Close().is_ok() {
            rt.DrawGeometry(&geo, brush, stroke_w, self.round_stroke.as_ref());
        }
    }

    /// Width in DIPs of the second line as it was last drawn.
    fn secondary_text_width(&self) -> Option<f32> {
        let layout = &self.secondary_layout.as_ref()?.layout;
        let mut m = DWRITE_TEXT_METRICS::default();
        unsafe { layout.GetMetrics(&mut m) }.ok()?;
        (m.width > 0.0).then_some(m.width)
    }

    /// Copies the last rendered frame as premultiplied top-down BGRA (`w * 4` stride).
    pub fn copy_pixels(&self, dst: &mut [u8]) -> Result<(), String> {
        let s = self.surface.as_ref().ok_or("no surface")?;
        unsafe {
            s.bitmap
                .CopyPixels(std::ptr::null(), s.w * 4, dst)
                .map_err(|e| format!("WIC CopyPixels: {e}"))
        }
    }

    pub fn read_pixels(&self) -> Result<(u32, u32, Vec<u8>), String> {
        let s = self.surface.as_ref().ok_or("no surface")?;
        let mut buf = vec![0u8; (s.w * s.h * 4) as usize];
        self.copy_pixels(&mut buf)?;
        Ok((s.w, s.h, buf))
    }
}

// ============================================================================================
// Overlay window thread
// ============================================================================================

struct Shared {
    latest: Mutex<Option<DesktopLyricsSnapshot>>,
    hwnd: AtomicIsize,
    quit: AtomicBool,
}

/// Owns the overlay thread. Dropping it closes the window and joins the thread.
pub struct DesktopLyricsHandle {
    shared: Arc<Shared>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl DesktopLyricsHandle {
    pub fn spawn(main_hwnd: usize, initial: DesktopLyricsSnapshot) -> Option<Self> {
        let shared = Arc::new(Shared {
            latest: Mutex::new(Some(initial)),
            hwnd: AtomicIsize::new(0),
            quit: AtomicBool::new(false),
        });
        let thread_shared = shared.clone();
        let thread = std::thread::Builder::new()
            .name("am-desktop-lyrics".to_string())
            .spawn(move || overlay_thread_main(thread_shared, main_hwnd))
            .map_err(|e| crate::logger::warn("desktop_lyrics", &format!("spawn failed: {e}")))
            .ok()?;
        Some(Self {
            shared,
            thread: Some(thread),
        })
    }

    pub fn push(&self, snap: DesktopLyricsSnapshot) {
        if let Ok(mut slot) = self.shared.latest.lock() {
            *slot = Some(snap);
        }
        post_to_overlay(&self.shared, WM_DL_SNAPSHOT);
    }
}

impl Drop for DesktopLyricsHandle {
    fn drop(&mut self) {
        self.shared.quit.store(true, Ordering::SeqCst);
        post_to_overlay(&self.shared, WM_DL_QUIT);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn post_to_overlay(shared: &Shared, msg: u32) {
    let h = shared.hwnd.load(Ordering::SeqCst);
    if h != 0 {
        unsafe {
            let _ = PostMessageW(Some(HWND(h as *mut _)), msg, WPARAM(0), LPARAM(0));
        }
    }
}

/// Premultiplied DIB section selected into a memory DC, fed to `UpdateLayeredWindow`.
struct LayeredSurface {
    w: i32,
    h: i32,
    dc: HDC,
    bmp: HBITMAP,
    old: HGDIOBJ,
    bits: *mut u8,
}

impl LayeredSurface {
    fn new(w: i32, h: i32) -> Option<Self> {
        unsafe {
            let screen = GetDC(None);
            let dc = CreateCompatibleDC(Some(screen));
            ReleaseDC(None, screen);
            if dc.is_invalid() {
                return None;
            }
            let bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: w,
                    biHeight: -h,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits: *mut std::ffi::c_void = std::ptr::null_mut();
            let Ok(bmp) = CreateDIBSection(Some(dc), &bmi, DIB_RGB_COLORS, &mut bits, None, 0)
            else {
                let _ = DeleteDC(dc);
                return None;
            };
            if bits.is_null() {
                let _ = DeleteObject(bmp.into());
                let _ = DeleteDC(dc);
                return None;
            }
            let old = SelectObject(dc, bmp.into());
            Some(Self {
                w,
                h,
                dc,
                bmp,
                old,
                bits: bits as *mut u8,
            })
        }
    }

    fn pixels_mut(&mut self) -> &mut [u8] {
        unsafe { std::slice::from_raw_parts_mut(self.bits, (self.w * self.h * 4) as usize) }
    }
}

impl Drop for LayeredSurface {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.old);
            let _ = DeleteObject(self.bmp.into());
            let _ = DeleteDC(self.dc);
        }
    }
}

struct DragState {
    press_cursor: [i32; 2],
    origin: [i32; 2],
    moved: bool,
}

/// Eased move of the window to `to` (after a drag past the screen edge, or a position reset).
struct Glide {
    from: [i32; 2],
    to: [i32; 2],
    t: f32,
}

impl Glide {
    fn pos(&self) -> [i32; 2] {
        let inv = 1.0 - self.t.clamp(0.0, 1.0);
        let e = 1.0 - inv * inv * inv;
        let lerp = |a: i32, b: i32| a + ((b - a) as f32 * e).round() as i32;
        [lerp(self.from[0], self.to[0]), lerp(self.from[1], self.to[1])]
    }
}

/// Moves `v` toward `target` by at most `step`.
#[inline]
fn approach(v: f32, target: f32, step: f32) -> f32 {
    if v < target {
        (v + step).min(target)
    } else {
        (v - step).max(target)
    }
}

#[derive(Clone, Debug)]
struct RenderedLineSnapshot {
    track: Option<Arc<DesktopLyricsTrack>>,
    track_ptr: usize,
    line_idx: Option<usize>,
    secondary_line_idx: Option<usize>,
    primary: String,
    secondary: Option<String>,
    romaji: Option<String>,
    secondary_is_translation: bool,
    primary_is_duet_secondary: bool,
    primary_is_rtl: bool,
    secondary_is_duet_secondary: bool,
    secondary_is_rtl: bool,
    was_sung: bool,
}

#[derive(Clone, Debug)]
struct ActiveLineTransition {
    outgoing: RenderedLineSnapshot,
    direction: i8,
    promote_from_secondary: bool,
    mode: DesktopLyricsLineTransition,
}

struct OverlayState {
    hwnd: HWND,
    main_hwnd: HWND,
    shared: Arc<Shared>,
    snap: DesktopLyricsSnapshot,
    renderer: OverlayRenderer,
    surface: Option<LayeredSurface>,
    scale: f32,
    size: (i32, i32),
    pos: [i32; 2],
    applied_locked: bool,
    applied_click_through: bool,
    hover: bool,
    hover_t: f32,
    unlock_hovered: bool,
    unlock_pressed: bool,
    unlock_reveal_t: f32,
    unlock_hover_t: f32,
    volume_dragging: bool,
    pre_mute_volume: f32,
    last_tick: Instant,
    /// The last wait was for the very next frame, not for the next lyric line or the mouse.
    in_motion: bool,
    next_frame_at: Option<Instant>,
    last_zorder_watch: Instant,
    hovered_button: Option<OverlayButton>,
    button_hover_t: [f32; OverlayButton::ALL.len()],
    pressed_button: Option<OverlayButton>,
    drag: Option<DragState>,
    glide: Option<Glide>,
    /// 0..1 fade of the whole window; `closing` runs it backwards before the close is reported.
    appear_t: f32,
    closing: bool,
    wheel_rem: i32,
    hidden: bool,
    needs_reclamp: bool,
    dirty: bool,
    last_visual_key: Option<u64>,
    last_rendered_line: Option<RenderedLineSnapshot>,
    active_transition: Option<ActiveLineTransition>,
    spring_engine: DesktopLyricsSpringEngine,
    last_t_line: f64,
    last_t_line_track_ptr: usize,
}

thread_local! {
    static OVERLAY: RefCell<Option<OverlayState>> = const { RefCell::new(None) };
}

fn virtual_screen_rect() -> ScreenRect {
    unsafe {
        let left = GetSystemMetrics(SM_XVIRTUALSCREEN);
        let top = GetSystemMetrics(SM_YVIRTUALSCREEN);
        ScreenRect {
            left,
            top,
            right: left + GetSystemMetrics(SM_CXVIRTUALSCREEN).max(1),
            bottom: top + GetSystemMetrics(SM_CYVIRTUALSCREEN).max(1),
        }
    }
}

fn primary_work_rect() -> ScreenRect {
    unsafe {
        let mon = MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY);
        let mut mi = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if GetMonitorInfoW(mon, &mut mi).as_bool() {
            ScreenRect::from_rect(mi.rcWork)
        } else {
            virtual_screen_rect()
        }
    }
}

/// The part of monitor `mon` the overlay may use (see [`select_monitor_clamp_rect`]).
fn monitor_bounds(mon: HMONITOR, above_taskbar: bool) -> Option<ScreenRect> {
    let mut mi = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    unsafe { GetMonitorInfoW(mon, &mut mi) }.as_bool().then(|| {
        select_monitor_clamp_rect(
            ScreenRect::from_rect(mi.rcMonitor),
            ScreenRect::from_rect(mi.rcWork),
            above_taskbar,
        )
    })
}

/// Bounds of the monitor that shows most of the window.
fn monitor_bounds_of(pos: [i32; 2], size: (i32, i32), above_taskbar: bool) -> ScreenRect {
    let rc = RECT {
        left: pos[0],
        top: pos[1],
        right: pos[0] + size.0,
        bottom: pos[1] + size.1,
    };
    let mon = unsafe { MonitorFromRect(&rc, MONITOR_DEFAULTTONEAREST) };
    monitor_bounds(mon, above_taskbar).unwrap_or_else(virtual_screen_rect)
}

/// Places the window fully on a connected monitor: clamp into the virtual desktop, then into the
/// nearest monitor (`rcMonitor` when `above_taskbar == true`, `rcWork` when `false`).
fn resolve_screen_pos(pos: Option<[i32; 2]>, size: (i32, i32), above_taskbar: bool) -> [i32; 2] {
    let Some(p) = pos else {
        return default_overlay_pos(primary_work_rect(), size);
    };
    let virt = virtual_screen_rect();
    let p = clamp_to_rect(p, size, virt);
    unsafe {
        let rc = RECT {
            left: p[0],
            top: p[1],
            right: p[0] + size.0,
            bottom: p[1] + size.1,
        };
        if MonitorFromRect(&rc, MONITOR_DEFAULTTONULL).is_invalid() {
            return default_overlay_pos(primary_work_rect(), size);
        }
        let mon = MonitorFromRect(&rc, MONITOR_DEFAULTTONEAREST);
        let mut mi = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if GetMonitorInfoW(mon, &mut mi).as_bool() {
            clamp_pos_for_monitor(
                p,
                size,
                virt,
                ScreenRect::from_rect(mi.rcMonitor),
                ScreenRect::from_rect(mi.rcWork),
                above_taskbar,
            )
        } else {
            p
        }
    }
}

fn overlay_ex_style(locked: bool) -> windows::Win32::UI::WindowsAndMessaging::WINDOW_EX_STYLE {
    let base = WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_LAYERED | WS_EX_NOACTIVATE;
    if locked {
        base | WS_EX_TRANSPARENT
    } else {
        base
    }
}

fn overlay_thread_main(shared: Arc<Shared>, main_hwnd: usize) {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }
    run_overlay(&shared, main_hwnd);
    shared.hwnd.store(0, Ordering::SeqCst);
    OVERLAY.with(|cell| {
        if let Ok(mut b) = cell.try_borrow_mut() {
            *b = None;
        }
    });
    unsafe { CoUninitialize() };
}

fn run_overlay(shared: &Arc<Shared>, main_hwnd: usize) {
    let Some(snap) = shared.latest.lock().ok().and_then(|mut s| s.take()) else {
        return;
    };
    let renderer = match OverlayRenderer::new() {
        Ok(r) => r,
        Err(e) => {
            crate::logger::warn("desktop_lyrics", &format!("renderer init failed: {e}"));
            return;
        }
    };
    unsafe {
        let hinstance = GetModuleHandleW(None).unwrap_or_default();
        let class_name = w!("AMLightDesktopLyricsClass");
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(overlay_wnd_proc),
            hInstance: hinstance.into(),
            lpszClassName: class_name,
            ..Default::default()
        };
        // Re-registration after a previous overlay session fails harmlessly.
        let _ = RegisterClassExW(&wc);

        let size0 = overlay_size_px_for(snap.style.font_size, snap.style.single_line, 1.0);
        let pos0 = resolve_screen_pos(snap.pos, size0, snap.style.above_taskbar);
        let hwnd = match CreateWindowExW(
            overlay_ex_style(snap.style.locked),
            class_name,
            w!("AM Light Desktop Lyrics"),
            WS_POPUP,
            pos0[0],
            pos0[1],
            size0.0,
            size0.1,
            None,
            None,
            Some(hinstance.into()),
            None,
        ) {
            Ok(h) => h,
            Err(e) => {
                crate::logger::warn("desktop_lyrics", &format!("CreateWindowExW failed: {e}"));
                return;
            }
        };
        shared.hwnd.store(hwnd.0 as isize, Ordering::SeqCst);
        if shared.quit.load(Ordering::SeqCst) {
            let _ = DestroyWindow(hwnd);
            return;
        }

        let scale = window_scale(hwnd);
        let above = snap.style.above_taskbar;
        let full = overlay_size_px_for(snap.style.font_size, snap.style.single_line, scale);
        let near = resolve_screen_pos(snap.pos, full, above);
        let size = fit_overlay_size(full, monitor_bounds_of(near, full, above));
        let pos = resolve_screen_pos(snap.pos, size, above);
        let locked = snap.style.locked;
        let reduce_motion = snap.style.reduce_motion;
        let init_vol = if snap.volume > 0.02 { snap.volume } else { 0.65 };
        let now_init = Instant::now();
        OVERLAY.with(|cell| {
            *cell.borrow_mut() = Some(OverlayState {
                hwnd,
                main_hwnd: HWND(main_hwnd as *mut _),
                shared: shared.clone(),
                snap,
                renderer,
                surface: None,
                scale,
                size,
                pos,
                applied_locked: locked,
                applied_click_through: locked,
                hover: false,
                hover_t: 0.0,
                unlock_hovered: false,
                unlock_pressed: false,
                unlock_reveal_t: 0.0,
                unlock_hover_t: 0.0,
                volume_dragging: false,
                pre_mute_volume: init_vol,
                last_tick: now_init,
                in_motion: false,
                next_frame_at: None,
                last_zorder_watch: now_init,
                hovered_button: None,
                button_hover_t: [0.0; OverlayButton::ALL.len()],
                pressed_button: None,
                drag: None,
                glide: None,
                appear_t: if reduce_motion { 1.0 } else { 0.0 },
                closing: false,
                wheel_rem: 0,
                hidden: false,
                needs_reclamp: false,
                dirty: true,
                last_visual_key: None,
                last_rendered_line: None,
                active_transition: None,
                spring_engine: DesktopLyricsSpringEngine::new(),
                last_t_line: -1.0,
                last_t_line_track_ptr: 0,
            });
        });
        with_state(|st| st.tick(Instant::now()));
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        let _ = SetWindowPos(
            hwnd,
            Some(HWND_TOPMOST),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        );

        let timer: Option<HANDLE> = CreateWaitableTimerExW(
            None,
            None,
            CREATE_WAITABLE_TIMER_HIGH_RESOLUTION,
            TIMER_ALL_ACCESS.0,
        )
        .ok();
        let mut msg = MSG::default();
        'outer: loop {
            let delay = with_state(|st| st.next_delay(Instant::now())).flatten();
            match (delay, timer) {
                (Some(d), Some(th)) => {
                    let due = -((d.as_nanos() / 100).max(1) as i64);
                    if SetWaitableTimer(th, &due, 0, None, None, false).is_ok() {
                        let ms = (d.as_millis() as u32).saturating_add(50);
                        let _ = MsgWaitForMultipleObjectsEx(
                            Some(&[th]),
                            ms,
                            QS_ALLINPUT,
                            MWMO_INPUTAVAILABLE,
                        );
                    } else {
                        let _ = MsgWaitForMultipleObjectsEx(
                            None,
                            d.as_millis().max(1) as u32,
                            QS_ALLINPUT,
                            MWMO_INPUTAVAILABLE,
                        );
                    }
                }
                (Some(d), None) => {
                    let _ = MsgWaitForMultipleObjectsEx(
                        None,
                        d.as_millis().max(1) as u32,
                        QS_ALLINPUT,
                        MWMO_INPUTAVAILABLE,
                    );
                }
                (None, _) => {
                    let _ = MsgWaitForMultipleObjectsEx(
                        None,
                        INFINITE,
                        QS_ALLINPUT,
                        MWMO_INPUTAVAILABLE,
                    );
                }
            }
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                if msg.message == WM_QUIT {
                    break 'outer;
                }
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            with_state(|st| st.tick(Instant::now()));
        }
        if let Some(th) = timer {
            let _ = CloseHandle(th);
        }
    }
}

fn with_state<R>(f: impl FnOnce(&mut OverlayState) -> R) -> Option<R> {
    OVERLAY.with(|cell| {
        let mut b = cell.try_borrow_mut().ok()?;
        b.as_mut().map(f)
    })
}

fn window_scale(hwnd: HWND) -> f32 {
    unsafe {
        if let Ok(user32) = GetModuleHandleW(w!("user32.dll")) {
            if let Some(proc) = GetProcAddress(user32, s!("GetDpiForWindow")) {
                let f: unsafe extern "system" fn(HWND) -> u32 = std::mem::transmute(proc);
                let dpi = f(hwnd);
                if dpi > 0 {
                    return dpi as f32 / 96.0;
                }
            }
        }
        let hdc = GetDC(Some(hwnd));
        if !hdc.is_invalid() {
            let dpi = GetDeviceCaps(Some(hdc), LOGPIXELSX);
            ReleaseDC(Some(hwnd), hdc);
            if dpi > 0 {
                return dpi as f32 / 96.0;
            }
        }
        1.0
    }
}

fn cursor_screen_pos() -> [i32; 2] {
    let mut pt = POINT::default();
    unsafe {
        let _ = GetCursorPos(&mut pt);
    }
    [pt.x, pt.y]
}

fn fnv_mix(h: &mut u64, bytes: &[u8]) {
    for &b in bytes {
        *h ^= b as u64;
        *h = h.wrapping_mul(0x0100_0000_01b3);
    }
}

impl OverlayState {
    fn post_main(&self, cmd: DesktopLyricsCommand, lparam: isize) {
        unsafe {
            let _ = PostMessageW(
                Some(self.main_hwnd),
                WM_APP_DESKTOP_LYRICS_CMD,
                WPARAM(cmd as usize),
                LPARAM(lparam),
            );
        }
    }

    fn set_click_through(&mut self, click_through: bool) {
        if self.applied_click_through == click_through {
            return;
        }
        self.applied_click_through = click_through;
        unsafe {
            let ex = GetWindowLongPtrW(self.hwnd, GWL_EXSTYLE);
            let t = WS_EX_TRANSPARENT.0 as isize;
            let next = if click_through { ex | t } else { ex & !t };
            let _ = SetWindowLongPtrW(self.hwnd, GWL_EXSTYLE, next);
            let _ = SetWindowPos(
                self.hwnd,
                None,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
            );
        }
    }

    fn set_locked_style(&mut self, locked: bool) {
        if self.applied_locked == locked {
            return;
        }
        self.applied_locked = locked;
        self.set_click_through(locked);
        if locked {
            // `hover_t` runs down from here while the closed padlock takes the button's place.
            self.hover = false;
            self.unlock_reveal_t = self.unlock_reveal_t.max(self.hover_t);
            self.hovered_button = None;
            self.pressed_button = None;
            if self.drag.take().is_some() {
                unsafe {
                    let _ = ReleaseCapture();
                }
            }
        } else {
            self.unlock_hovered = false;
            self.unlock_pressed = false;
        }
        self.dirty = true;
    }

    /// Moves the window to `self.pos` without touching its picture.
    fn place_window(&self) {
        let (insert_after, flags) = if self.snap.style.above_taskbar {
            (Some(HWND_TOPMOST), SWP_NOSIZE | SWP_NOACTIVATE)
        } else {
            (None, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE)
        };
        unsafe {
            let _ = SetWindowPos(self.hwnd, insert_after, self.pos[0], self.pos[1], 0, 0, flags);
        }
    }

    fn glide_to(&mut self, to: [i32; 2]) {
        if self.snap.style.reduce_motion || to == self.pos {
            self.glide = None;
            self.pos = to;
            self.place_window();
        } else {
            self.glide = Some(Glide {
                from: self.pos,
                to,
                t: 0.0,
            });
        }
    }

    /// Where the window is, or is on its way to.
    fn resting_pos(&self) -> [i32; 2] {
        self.glide.as_ref().map_or(self.pos, |g| g.to)
    }

    /// Adopts the size the current style, DPI and monitor ask for. Returns whether it changed.
    fn refresh_size(&mut self) -> bool {
        let old = self.size;
        let full = overlay_size_px_for(
            self.snap.style.font_size,
            self.snap.style.single_line,
            self.scale,
        );
        let above = self.snap.style.above_taskbar;
        let next = fit_overlay_size(full, monitor_bounds_of(self.pos, old, above));
        if next == old {
            return false;
        }
        self.pos = resize_anchor_pos(self.resting_pos(), old, next);
        self.glide = None;
        self.size = next;
        self.surface = None;
        self.dirty = true;
        true
    }

    fn assert_above_taskbar_zorder(&mut self, force: bool) {
        if self.hidden || !self.snap.style.above_taskbar {
            return;
        }
        unsafe {
            let need_promote = force || GetWindow(self.hwnd, GW_HWNDPREV).is_ok();
            if need_promote {
                let _ = SetWindowPos(
                    self.hwnd,
                    Some(HWND_TOPMOST),
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                );
            }
        }
    }

    /// Adopts the size the current style asks for at once, whole on the screen. A running line
    /// change ends, since it was laid out for the old size.
    fn apply_overlay_target_size(&mut self) {
        // Compared with the window itself, not with the previous style: the toolbar's own line
        // toggle has already changed that one.
        if self.refresh_size() {
            self.active_transition = None;
            self.spring_engine.snap_settled();
            self.pos = resolve_screen_pos(Some(self.pos), self.size, self.snap.style.above_taskbar);
            self.post_main(DesktopLyricsCommand::Moved, pack_screen_pos(self.pos));
        }
    }

    fn apply_snapshot(&mut self, mut snap: DesktopLyricsSnapshot) {
        let reposition = snap.pos_epoch != self.snap.pos_epoch;
        let above_changed = snap.style.above_taskbar != self.snap.style.above_taskbar;
        let locked = snap.style.locked;
        if self.volume_dragging {
            // This snapshot is older than the finger on the slider.
            snap.volume = self.snap.volume;
        }
        if snap.style.reduce_motion || snap.style.line_transition == DesktopLyricsLineTransition::Off {
            self.active_transition = None;
            self.spring_engine.snap_settled();
        }
        if !snap.style.show_romaji {
            if let Some(prev) = self.last_rendered_line.as_mut() {
                prev.romaji = None;
            }
            if let Some(tr) = self.active_transition.as_mut() {
                tr.outgoing.romaji = None;
            }
        }
        // Reset monotonic word clamp on explicit track switch or significant backward seek.
        let prev_ptr = self.snap.track.as_deref().map_or(0usize, |t| t.lines.as_ptr() as usize);
        let next_ptr = snap.track.as_deref().map_or(0usize, |t| t.lines.as_ptr() as usize);
        let now_snap = Instant::now();
        if prev_ptr != next_ptr
            || snap.position_at(now_snap) + 0.50 < self.snap.position_at(now_snap)
        {
            self.spring_engine.max_word_t_primary = -1.0;
            self.spring_engine.max_word_t_secondary = -1.0;
            self.spring_engine.max_word_t_tertiary = -1.0;
            self.last_t_line = -1.0;
            self.last_t_line_track_ptr = next_ptr;
        }
        self.snap = snap;
        self.set_locked_style(locked);
        self.apply_overlay_target_size();
        if reposition {
            let to = resolve_screen_pos(self.snap.pos, self.size, self.snap.style.above_taskbar);
            self.glide_to(to);
        }
        if above_changed {
            if self.snap.style.above_taskbar {
                self.last_zorder_watch = Instant::now();
                self.assert_above_taskbar_zorder(true);
            } else {
                let to = resolve_screen_pos(Some(self.resting_pos()), self.size, false);
                if to != self.resting_pos() {
                    self.glide_to(to);
                    self.post_main(DesktopLyricsCommand::Moved, pack_screen_pos(to));
                }
            }
        }
        self.dirty = true;
    }

    fn sync_dpi_and_bounds(&mut self) {
        let scale = window_scale(self.hwnd);
        if (scale - self.scale).abs() > 0.001 {
            self.scale = scale;
            let (old_pos, old_size) = (self.pos, self.size);
            self.refresh_size();
            if let Some(drag) = self.drag.as_mut() {
                let cur = cursor_screen_pos();
                self.pos = drag_pos_after_resize(old_pos, cur, old_size, self.size);
                drag.origin = self.pos;
                drag.press_cursor = cur;
            }
            self.surface = None;
            self.needs_reclamp = true;
            self.dirty = true;
        }
        if self.needs_reclamp && self.drag.is_none() {
            self.needs_reclamp = false;
            self.refresh_size();
            let to = resolve_screen_pos(
                Some(self.resting_pos()),
                self.size,
                self.snap.style.above_taskbar,
            );
            if to != self.resting_pos() {
                self.glide_to(to);
            }
        }
    }

    fn tick(&mut self, now: Instant) {
        let pending = self.shared.latest.lock().ok().and_then(|mut s| s.take());
        if let Some(snap) = pending {
            self.apply_snapshot(snap);
        }
        if self.hidden {
            return;
        }
        self.sync_dpi_and_bounds();

        if self.snap.style.above_taskbar
            && now.saturating_duration_since(self.last_zorder_watch) >= ABOVE_TASKBAR_WATCH_INTERVAL
        {
            self.last_zorder_watch = now;
            self.assert_above_taskbar_zorder(false);
        }

        // After a sleep an animation starts with its first frame, not 100 ms into it.
        let max_dt = if self.in_motion {
            0.1
        } else {
            frame_interval_for_hz(self.snap.style.lyrics_motion.target_fps_hz).as_secs_f32()
        };
        let dt = now.saturating_duration_since(self.last_tick).as_secs_f32().min(max_dt);
        let anim_spd = if self.snap.style.animation_speed.is_finite() {
            self.snap.style.animation_speed.clamp(0.5, 2.0)
        } else {
            1.0
        };
        let anim_dt = dt * anim_spd;
        self.last_tick = now;
        let reduce_motion = self.snap.style.reduce_motion;
        let fade = |sec: f32| if reduce_motion { 1.0 } else { anim_dt / sec };

        if let Some(glide) = self.glide.as_mut() {
            glide.t = (glide.t + fade(GLIDE_SEC)).min(1.0);
            self.pos = glide.pos();
            if glide.t >= 1.0 {
                self.glide = None;
            }
            self.place_window();
        }
        let appear_target = if self.closing { 0.0 } else { 1.0 };
        let fading = self.appear_t != appear_target;
        if fading {
            self.appear_t = approach(self.appear_t, appear_target, fade(APPEAR_FADE_SEC));
            if self.closing && self.appear_t <= 0.0 {
                self.post_main(DesktopLyricsCommand::Close, 0);
            }
        }
        for (i, t) in self.button_hover_t.iter_mut().enumerate() {
            let on = [self.hovered_button, self.pressed_button]
                .into_iter()
                .flatten()
                .any(|b| b as usize == i);
            *t = approach(*t, if on { 1.0 } else { 0.0 }, fade(BUTTON_FADE_SEC));
        }
        if self.snap.style.locked {
            let cur = cursor_screen_pos();
            let lx = (cur[0] - self.pos[0]) as f32 / self.scale;
            let ly = (cur[1] - self.pos[1]) as f32 / self.scale;
            let w_d = self.width_dip();
            let h_d = self.size.1 as f32 / self.scale;
            let near_win = self.unlock_hovered
                || self.unlock_pressed
                || (lx >= -24.0 && lx <= w_d + 24.0 && ly >= -24.0 && ly <= h_d + 24.0);
            let badge = unlock_badge_rect(w_d);
            let hit_badge = if self.unlock_hovered || self.unlock_pressed {
                DipRect {
                    x: badge.x - 2.0,
                    y: badge.y - 2.0,
                    w: badge.w + 4.0,
                    h: badge.h + 4.0,
                }
                .contains(lx, ly)
            } else {
                badge.contains(lx, ly)
            };
            self.unlock_hovered = hit_badge;
            self.set_click_through(!(hit_badge || self.unlock_pressed));
            let rtgt = if near_win { 1.0 } else { 0.0 };
            self.unlock_reveal_t = approach(self.unlock_reveal_t, rtgt, fade(HOVER_FADE_SEC));
            let utgt = if hit_badge || self.unlock_pressed {
                1.0
            } else {
                0.0
            };
            self.unlock_hover_t = approach(self.unlock_hover_t, utgt, fade(HOVER_FADE_SEC));
        } else {
            self.unlock_reveal_t = approach(self.unlock_reveal_t, 0.0, fade(HOVER_FADE_SEC));
            self.unlock_hover_t = approach(self.unlock_hover_t, 0.0, fade(HOVER_FADE_SEC));
        }
        let target = if (self.hover || self.volume_dragging) && !self.snap.style.locked {
            1.0
        } else {
            0.0
        };
        self.hover_t = approach(self.hover_t, target, fade(HOVER_FADE_SEC));

        let t = self.snap.position_at(now);
        // Align line-change trigger headstart (`+0.10s`) with `LyricsAnimator::ANIMATION_HEADSTART_SEC`
        // so the promoted line arrives cleanly on the vocal onset!
        let track = self.snap.track.clone();
        let cur_track_ptr = track.as_deref().map_or(0usize, |tr| tr.lines.as_ptr() as usize);
        let raw_t_line = if self.snap.playing {
            t + LyricsAnimator::ANIMATION_HEADSTART_SEC
        } else {
            t
        };
        let t_line = if self.last_t_line_track_ptr != cur_track_ptr {
            self.last_t_line_track_ptr = cur_track_ptr;
            self.last_t_line = raw_t_line;
            raw_t_line
        } else if self.snap.playing
            && self.last_t_line >= 0.0
            && raw_t_line < self.last_t_line
            && (self.last_t_line - raw_t_line) < 0.18
        {
            // Ignore tiny SMTC clock resync micro-jitters so overlapping vocal lines never twitch.
            self.last_t_line
        } else {
            self.last_t_line = raw_t_line;
            raw_t_line
        };
        let frame = resolve_frame_with_romaji_ex(
            track.as_deref(),
            &self.snap.title_artist,
            t_line,
            self.snap.style.show_translation,
            self.snap.style.show_romaji,
            self.snap.style.single_line,
            self.snap.style.multi_vocal_enabled,
        );
        let font_size = clamp_font_size(self.snap.style.font_size);
        let had_romaji = self
            .last_rendered_line
            .as_ref()
            .and_then(|prev| prev.romaji.as_deref())
            .is_some_and(|s| !s.trim().is_empty());
        let line_step_dip = second_row_distance(font_size, had_romaji);
        let eff_mode = if self.snap.style.reduce_motion {
            DesktopLyricsLineTransition::Off
        } else {
            self.snap.style.line_transition
        };
        // Lyrics that arrive while the title is shown leave the title where it is.
        let line_changed = self.last_rendered_line.as_ref().is_some_and(|prev| {
            prev.primary != frame.primary
                || prev.line_idx != frame.line_idx
                || (prev.track_ptr != cur_track_ptr && frame.line_idx.is_some())
        });
        let next_sec_idx = if frame.secondary_kind == SecondaryKind::NextLine {
            frame.line_idx.map(|i| i + 1)
        } else {
            frame.secondary_line_idx
        };
        let secondary_changed = !line_changed
            && eff_mode != DesktopLyricsLineTransition::Off
            && !self.snap.style.single_line
            && !self.spring_engine.has_outgoing
            && self.last_rendered_line.as_ref().is_some_and(|prev| {
                if prev.secondary_line_idx == next_sec_idx
                    && prev.secondary.as_deref() == frame.secondary
                {
                    return false;
                }
                prev.secondary.as_deref() != frame.secondary
            });
        if line_changed {
            if let Some(prev) = self.last_rendered_line.take() {
                if eff_mode != DesktopLyricsLineTransition::Off && !prev.primary.trim().is_empty() {
                    let same_track = prev.track_ptr == cur_track_ptr;
                    let keep_secondary_steady = same_track
                        && frame.secondary_kind == SecondaryKind::DuetVocal
                        && prev.secondary_line_idx.is_some()
                        && prev.secondary_line_idx == frame.secondary_line_idx;
                    let direction = if eff_mode == DesktopLyricsLineTransition::Crossfade || !same_track {
                        0
                    } else {
                        match (prev.line_idx, frame.line_idx) {
                            (Some(a), Some(b)) if b < a => -1,
                            _ => 1,
                        }
                    };
                    let promote_from_secondary = same_track
                        && direction > 0
                        && eff_mode == DesktopLyricsLineTransition::SlideFade
                        && !keep_secondary_steady
                        && prev.secondary.as_deref().is_some_and(|s| !s.trim().is_empty())
                        && ((prev.secondary_line_idx.is_some()
                            && prev.secondary_line_idx == frame.line_idx)
                            || (!prev.secondary_is_translation
                                && prev.secondary.as_deref() == Some(frame.primary)));
                    let lift = self.spring_engine.mean_primary_lift();
                    self.spring_engine.trigger_line_change(
                        eff_mode,
                        direction,
                        promote_from_secondary,
                        line_step_dip,
                        font_size,
                        self.snap.style.reduce_motion,
                    );
                    if keep_secondary_steady {
                        self.spring_engine.sec_y.snap(0.0);
                        self.spring_engine.sec_pending_y = 0.0;
                        self.spring_engine.sec_stagger_rem = 0.0;
                        self.spring_engine.sec_alpha.snap(1.0);
                    }
                    self.spring_engine.carry_outgoing_lift(lift);
                    if promote_from_secondary {
                        let text_w = (self.width_dip() - PAD_X * 2.0).max(40.0);
                        self.spring_engine.grow_promoted_line_from(promoted_size_ratio(
                            self.renderer.secondary_text_width().unwrap_or(0.0),
                            secondary_font_size(font_size) / font_size,
                            text_w,
                        ));
                    }
                    self.active_transition = Some(ActiveLineTransition {
                        outgoing: prev,
                        direction,
                        promote_from_secondary,
                        mode: eff_mode,
                    });
                } else {
                    self.active_transition = None;
                    self.spring_engine.snap_settled();
                }
            }
        } else if secondary_changed {
            if let Some(mut prev) = self.last_rendered_line.take() {
                prev.primary.clear();
                prev.romaji = None;
                self.spring_engine.trigger_secondary_change();
                self.active_transition = Some(ActiveLineTransition {
                    outgoing: prev,
                    direction: 0,
                    promote_from_secondary: false,
                    mode: eff_mode,
                });
            }
        }
        let next_was_sung = !matches!(frame.sweep, Sweep::None);
        let need_snapshot_update = self.last_rendered_line.as_ref().is_none_or(|prev| {
            prev.track_ptr != cur_track_ptr
                || prev.line_idx != frame.line_idx
                || prev.secondary_line_idx != next_sec_idx
                || prev.primary != frame.primary
                || prev.secondary.as_deref() != frame.secondary
                || prev.romaji.as_deref() != frame.romaji
                || prev.secondary_is_translation != frame.secondary_is_translation
                || prev.primary_is_duet_secondary != frame.primary_is_duet_secondary
                || prev.primary_is_rtl != frame.primary_is_rtl
                || prev.secondary_is_duet_secondary != frame.secondary_is_duet_secondary
                || prev.secondary_is_rtl != frame.secondary_is_rtl
                || prev.was_sung != next_was_sung
        });
        if need_snapshot_update {
            self.last_rendered_line = Some(RenderedLineSnapshot {
                track: track.clone(),
                track_ptr: cur_track_ptr,
                line_idx: frame.line_idx,
                secondary_line_idx: next_sec_idx,
                primary: frame.primary.to_string(),
                secondary: frame.secondary.map(str::to_owned),
                romaji: frame.romaji.map(str::to_owned),
                secondary_is_translation: frame.secondary_is_translation,
                primary_is_duet_secondary: frame.primary_is_duet_secondary,
                primary_is_rtl: frame.primary_is_rtl,
                secondary_is_duet_secondary: frame.secondary_is_duet_secondary,
                secondary_is_rtl: frame.secondary_is_rtl,
                was_sung: next_was_sung,
            });
        }

        self.spring_engine
            .step_line_springs(anim_dt, self.snap.style.reduce_motion);
        if !self.spring_engine.has_outgoing {
            self.active_transition = None;
        }
        let spring_kin = self.spring_engine.line_kinematics();

        let by_word = self.snap.style.lyrics_motion.latin_by_word;
        let lift_scale = self.snap.style.lyrics_motion.lift_distance.scale();
        let primary_units: &[LyricCharUnit] = track
            .as_deref()
            .zip(frame.line_idx)
            .and_then(|(tr, i)| tr.lines.get(i))
            .map(|l| l.units_for_mode(by_word))
            .unwrap_or(&[]);
        let primary_key = frame
            .line_idx
            .map(|i| (cur_track_ptr, i, usize::from(by_word)));
        let primary_word_t = self.spring_engine.step_word_lifts(
            true,
            primary_key,
            primary_units,
            t,
            font_size,
            lift_scale,
            self.snap.style.float_enabled,
            self.snap.style.reduce_motion,
            anim_dt,
        );
        let secondary_units: &[LyricCharUnit] = match frame.secondary_kind {
            SecondaryKind::BackgroundVocal => track
                .as_deref()
                .zip(frame.secondary_line_idx)
                .and_then(|(tr, i)| tr.lines.get(i))
                .map(|l| l.bg_units_for_mode(by_word))
                .unwrap_or(&[]),
            SecondaryKind::DuetVocal => track
                .as_deref()
                .zip(frame.secondary_line_idx)
                .and_then(|(tr, i)| tr.lines.get(i))
                .map(|l| l.units_for_mode(by_word))
                .unwrap_or(&[]),
            SecondaryKind::Translation | SecondaryKind::NextLine => &[],
        };
        let secondary_key = frame.secondary_line_idx.map(|i| {
            (
                cur_track_ptr,
                i,
                ((frame.secondary_kind as usize) << 1) | usize::from(by_word),
            )
        });
        let secondary_word_t = self.spring_engine.step_word_lifts(
            false,
            secondary_key,
            secondary_units,
            t,
            secondary_font_size(font_size),
            lift_scale,
            self.snap.style.float_enabled,
            self.snap.style.reduce_motion,
            anim_dt,
        );
        let tertiary_units: &[LyricCharUnit] = track
            .as_deref()
            .zip(frame.tertiary_line_idx)
            .and_then(|(tr, i)| tr.lines.get(i))
            .map(|l| l.units_for_mode(by_word))
            .unwrap_or(&[]);
        let tertiary_key = frame
            .tertiary_line_idx
            .map(|i| (cur_track_ptr, i, usize::from(by_word)));
        let tertiary_word_t = self.spring_engine.step_tertiary_word_lifts(
            tertiary_key,
            tertiary_units,
            t,
            (font_size * 0.72).max(13.0),
            lift_scale,
            self.snap.style.float_enabled,
            self.snap.style.reduce_motion,
            anim_dt,
        );

        let primary_words: &[DesktopLyricWord] = track
            .as_deref()
            .zip(frame.line_idx)
            .and_then(|(tr, i)| tr.lines.get(i))
            .map(|l| l.words.as_slice())
            .unwrap_or(&[]);
        let secondary_words: &[DesktopLyricWord] = match frame.secondary_kind {
            SecondaryKind::BackgroundVocal => track
                .as_deref()
                .zip(frame.secondary_line_idx)
                .and_then(|(tr, i)| tr.lines.get(i))
                .map(|l| l.bg_words.as_slice())
                .unwrap_or(&[]),
            SecondaryKind::DuetVocal => track
                .as_deref()
                .zip(frame.secondary_line_idx)
                .and_then(|(tr, i)| tr.lines.get(i))
                .map(|l| l.words.as_slice())
                .unwrap_or(&[]),
            SecondaryKind::Translation | SecondaryKind::NextLine => &[],
        };
        let words_animating = |units: &[LyricCharUnit], words: &[DesktopLyricWord], wt: f64| {
            if let (Some(first), Some(last)) = (units.first(), units.last()) {
                wt >= first.start_sec - 0.05 && wt <= last.end_sec + FLOAT_RETURN_SEC + 0.05
            } else if let (Some(first), Some(last)) = (words.first(), words.last()) {
                wt >= first.start_sec - 0.05 && wt <= last.end_sec + FLOAT_RETURN_SEC + 0.05
            } else {
                false
            }
        };
        let has_spring_motion = self.spring_engine.has_active_motion();
        let primary_word_anim = matches!(frame.sweep, Sweep::Words { .. })
            && (has_spring_motion || words_animating(primary_units, primary_words, primary_word_t));
        let secondary_word_anim = matches!(frame.secondary_sweep, Sweep::Words { .. })
            && (has_spring_motion
                || words_animating(secondary_units, secondary_words, secondary_word_t));
        let tertiary_words: &[DesktopLyricWord] = track
            .as_deref()
            .zip(frame.tertiary_line_idx)
            .and_then(|(tr, i)| tr.lines.get(i))
            .map(|l| l.words.as_slice())
            .unwrap_or(&[]);
        let tertiary_word_anim = matches!(frame.tertiary_sweep, Sweep::Words { .. })
            && (has_spring_motion
                || words_animating(tertiary_units, tertiary_words, tertiary_word_t));

        let key = self.visual_key(
            &frame,
            track.as_deref(),
            Some(spring_kin),
            primary_word_anim.then_some(primary_word_t),
            secondary_word_anim.then_some(secondary_word_t),
            tertiary_word_anim.then_some(tertiary_word_t),
        );
        if !self.dirty && self.last_visual_key == Some(key) {
            if fading {
                self.show_surface();
            }
            return;
        }
        self.dirty = false;
        self.last_visual_key = Some(key);
        let inp = OverlayRenderInput {
            width_px: self.size.0.max(1) as u32,
            height_px: self.size.1.max(1) as u32,
            scale: self.scale,
            style: self.snap.style,
            fonts: &self.snap.fonts,
            frame,
            track: track.as_deref(),
            hover_t: self.hover_t,
            unlock_reveal_t: self.unlock_reveal_t,
            unlock_hover_t: self.unlock_hover_t,
            button_hover_t: self.button_hover_t,
            pressed_button: self.pressed_button,
            playing: self.snap.playing,
            volume: self.snap.volume,
        };
        let tr_draw = self.active_transition.as_ref().map(|tr| LineTransitionDraw {
            outgoing_primary: tr.outgoing.primary.as_str(),
            outgoing_secondary: tr.outgoing.secondary.as_deref(),
            outgoing_romaji: tr.outgoing.romaji.as_deref(),
            outgoing_secondary_is_translation: tr.outgoing.secondary_is_translation,
            outgoing_primary_is_duet_secondary: tr.outgoing.primary_is_duet_secondary,
            outgoing_primary_is_rtl: tr.outgoing.primary_is_rtl,
            outgoing_secondary_is_duet_secondary: tr.outgoing.secondary_is_duet_secondary,
            outgoing_secondary_is_rtl: tr.outgoing.secondary_is_rtl,
            outgoing_was_sung: tr.outgoing.was_sung,
            outgoing_line: tr
                .outgoing
                .track
                .as_deref()
                .zip(tr.outgoing.line_idx)
                .and_then(|(t, i)| t.lines.get(i)),
            promote_from_secondary: tr.promote_from_secondary,
            progress: 0.5,
            direction: tr.direction,
            mode: tr.mode,
            spring_override: Some(spring_kin),
        });
        let primary_lifts_buf = self.spring_engine.primary_lift_values();
        let secondary_lifts_buf = self.spring_engine.secondary_lift_values();
        let tertiary_lifts_buf = self.spring_engine.tertiary_lift_values();
        let live_lifts = LiveWordLiftValues {
            primary: &primary_lifts_buf,
            secondary: &secondary_lifts_buf,
            tertiary: &tertiary_lifts_buf,
            primary_word_time_sec: Some(primary_word_t),
            secondary_word_time_sec: Some(secondary_word_t),
            tertiary_word_time_sec: Some(tertiary_word_t),
        };
        if let Err(e) =
            self.renderer
                .render_with_motion(&inp, tr_draw.as_ref(), Some(&live_lifts))
        {
            crate::logger::warn("desktop_lyrics", &format!("render failed: {e}"));
            self.dirty = true;
            return;
        }
        self.present();
    }

    fn visual_key(
        &self,
        frame: &DisplayFrame<'_>,
        track: Option<&DesktopLyricsTrack>,
        spring_kin: Option<LineTransitionKinematics>,
        primary_word_t: Option<f64>,
        secondary_word_t: Option<f64>,
        tertiary_word_t: Option<f64>,
    ) -> u64 {
        let mut h = 0xcbf2_9ce4_8422_2325u64;
        fnv_mix(&mut h, frame.primary.as_bytes());
        fnv_mix(&mut h, &[0xfe]);
        fnv_mix(&mut h, frame.secondary.unwrap_or("").as_bytes());
        if let Some(tri) = frame.tertiary {
            fnv_mix(&mut h, &[0xfa]);
            fnv_mix(&mut h, tri.as_bytes());
        }
        if let Some(rom) = frame.romaji {
            fnv_mix(&mut h, &[0xfd]);
            fnv_mix(&mut h, rom.as_bytes());
        }
        fnv_mix(&mut h, &[0xfc]);
        fnv_mix(&mut h, self.snap.fonts.base_path.as_bytes());
        fnv_mix(&mut h, &[0]);
        fnv_mix(&mut h, self.snap.fonts.base_family.as_bytes());
        fnv_mix(&mut h, &[0]);
        fnv_mix(&mut h, self.snap.fonts.latin_path.as_bytes());
        fnv_mix(&mut h, &[0]);
        fnv_mix(&mut h, self.snap.fonts.latin_family.as_bytes());
        for font in &self.snap.fonts.language_fonts {
            fnv_mix(&mut h, font.language_tag.as_bytes());
            fnv_mix(&mut h, font.font_path.as_bytes());
        }
        if !self.snap.fonts.language_fonts.is_empty() {
            fnv_mix(&mut h, &frame.line_idx.unwrap_or(usize::MAX).to_le_bytes());
            fnv_mix(&mut h, &frame.secondary_line_idx.unwrap_or(usize::MAX).to_le_bytes());
            if let Some(track) = track {
                fnv_mix(&mut h, &(track.lines.as_ptr() as usize).to_le_bytes());
            }
        }
        let mix_sweep = |h: &mut u64, sw: Sweep| {
            let (tag, w, f): (u8, u64, u32) = match sw {
                Sweep::None => (0, 0, 0),
                Sweep::Full => (1, 0, 0),
                Sweep::Words { word, frac } => (2, word as u64, (frac * 4096.0) as u32),
            };
            fnv_mix(h, &[tag]);
            fnv_mix(h, &w.to_le_bytes());
            fnv_mix(h, &f.to_le_bytes());
        };
        mix_sweep(&mut h, frame.sweep);
        mix_sweep(&mut h, frame.secondary_sweep);
        mix_sweep(&mut h, frame.tertiary_sweep);
        if let Some(pwt) = primary_word_t {
            fnv_mix(&mut h, &((pwt * 240.0).round() as i64).to_le_bytes());
        }
        if let Some(swt) = secondary_word_t {
            fnv_mix(&mut h, &((swt * 240.0).round() as i64).to_le_bytes());
        }
        if let Some(twt) = tertiary_word_t {
            fnv_mix(&mut h, &((twt * 240.0).round() as i64).to_le_bytes());
        }
        fnv_mix(
            &mut h,
            &[
                frame.secondary_is_translation as u8,
                frame.secondary_kind as u8,
                frame.primary_is_duet_secondary as u8,
                frame.secondary_is_duet_secondary as u8,
                frame.tertiary_is_duet_secondary as u8,
            ],
        );
        if self.snap.style.float_enabled {
            for sp in &self.spring_engine.primary_lifts {
                if sp.value.abs() >= 0.015 {
                    fnv_mix(&mut h, &((sp.value * 128.0).round() as i32).to_le_bytes());
                }
            }
            for sp in &self.spring_engine.secondary_lifts {
                if sp.value.abs() >= 0.015 {
                    fnv_mix(&mut h, &((sp.value * 128.0).round() as i32).to_le_bytes());
                }
            }
            for sp in &self.spring_engine.tertiary_lifts {
                if sp.value.abs() >= 0.015 {
                    fnv_mix(&mut h, &((sp.value * 128.0).round() as i32).to_le_bytes());
                }
            }
        }
        if let Some(kin) = spring_kin {
            fnv_mix(&mut h, &[0xfb]);
            fnv_mix(&mut h, &((kin.in_dy * 128.0).round() as i32).to_le_bytes());
            fnv_mix(&mut h, &((kin.in_scale * 2048.0).round() as i32).to_le_bytes());
            fnv_mix(&mut h, &((kin.in_alpha * 1024.0).round() as i32).to_le_bytes());
            fnv_mix(&mut h, &((kin.out_dy * 128.0).round() as i32).to_le_bytes());
            fnv_mix(&mut h, &((kin.out_alpha * 1024.0).round() as i32).to_le_bytes());
            fnv_mix(&mut h, &((kin.sec_in_dy * 128.0).round() as i32).to_le_bytes());
            fnv_mix(&mut h, &((kin.sec_in_alpha * 1024.0).round() as i32).to_le_bytes());
        }
        if let Some(tr) = self.active_transition.as_ref() {
            fnv_mix(&mut h, &[tr.direction as u8, tr.mode as u8]);
            fnv_mix(&mut h, tr.outgoing.primary.as_bytes());
            fnv_mix(&mut h, tr.outgoing.secondary.as_deref().unwrap_or("").as_bytes());
        }
        fnv_mix(&mut h, &((self.hover_t * 256.0) as u32).to_le_bytes());
        fnv_mix(&mut h, &((self.unlock_reveal_t * 256.0) as u32).to_le_bytes());
        fnv_mix(&mut h, &((self.unlock_hover_t * 256.0) as u32).to_le_bytes());
        fnv_mix(&mut h, &((self.snap.volume * 200.0).round() as u32).to_le_bytes());
        for t in self.button_hover_t {
            fnv_mix(&mut h, &[(t * 64.0) as u8]);
        }
        fnv_mix(
            &mut h,
            &[
                self.pressed_button.map_or(0xff, |b| b as u8),
                self.snap.playing as u8,
                self.snap.style.locked as u8,
                self.unlock_pressed as u8,
            ],
        );
        h
    }

    fn present(&mut self) {
        let (w, h) = self.size;
        if self.surface.as_ref().is_none_or(|s| s.w != w || s.h != h) {
            self.surface = LayeredSurface::new(w, h);
        }
        let Some(surface) = self.surface.as_mut() else {
            return;
        };
        if self.renderer.copy_pixels(surface.pixels_mut()).is_err() {
            return;
        }
        self.show_surface();
    }

    /// Hands the last picture to the compositor at the current position and fade.
    fn show_surface(&self) {
        let Some(surface) = self.surface.as_ref() else {
            return;
        };
        let (w, h) = self.size;
        let a = self.appear_t.clamp(0.0, 1.0);
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: (a * a * (3.0 - 2.0 * a) * 255.0).round() as u8,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        let pt_dst = POINT {
            x: self.pos[0],
            y: self.pos[1],
        };
        let sz = SIZE { cx: w, cy: h };
        let pt_src = POINT { x: 0, y: 0 };
        unsafe {
            let screen = GetDC(None);
            let _ = UpdateLayeredWindow(
                self.hwnd,
                Some(screen),
                Some(&pt_dst),
                Some(&sz),
                Some(surface.dc),
                Some(&pt_src),
                COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            );
            ReleaseDC(None, screen);
        }
    }

    fn next_delay(&mut self, now: Instant) -> Option<Duration> {
        if self.hidden {
            self.next_frame_at = None;
            self.in_motion = false;
            return None;
        }
        let target = if (self.hover || self.volume_dragging) && !self.snap.style.locked {
            1.0
        } else {
            0.0
        };
        let utgt = if self.unlock_hovered || self.unlock_pressed {
            1.0
        } else {
            0.0
        };
        let frame_period = frame_interval_for_hz(self.snap.style.lyrics_motion.target_fps_hz);
        let locked = self.snap.style.locked;
        let continuous_motion = self.hover_t != target
            || (locked
                && (self.unlock_hover_t != utgt
                    || (self.unlock_reveal_t > 0.0 && self.unlock_reveal_t < 1.0)))
            || (!locked && (self.unlock_hover_t > 0.0 || self.unlock_reveal_t > 0.0))
            || self.glide.is_some()
            || self.appear_t != if self.closing { 0.0 } else { 1.0 }
            || OverlayButton::ALL.iter().any(|&b| {
                let on = self.hovered_button == Some(b) || self.pressed_button == Some(b);
                self.button_hover_t[b as usize] != if on { 1.0 } else { 0.0 }
            })
            || self.active_transition.is_some()
            || self.spring_engine.has_active_motion();

        let anim_delay = if continuous_motion {
            Some(frame_period)
        } else {
            let t_clock = if self.snap.playing {
                self.snap.position_at(now) + LyricsAnimator::ANIMATION_HEADSTART_SEC
            } else {
                self.snap.position_at(now)
            };
            let base = next_frame_delay_ex(
                self.snap.track.as_deref(),
                t_clock,
                self.snap.playing,
                self.snap.style.float_enabled,
                self.snap.style.multi_vocal_enabled,
                self.snap.style.single_line,
            )
            .map(|d| if d <= FRAME_INTERVAL { frame_period } else { d });
            if self.snap.style.locked {
                let poll = Duration::from_millis(50);
                Some(base.map_or(poll, |d| d.min(poll)))
            } else {
                base
            }
        };

        let effective =
            effective_overlay_wait_delay(anim_delay, self.snap.style.above_taskbar, self.hidden);
        self.in_motion = effective.is_some_and(|d| d <= frame_period);
        match effective {
            Some(d) if d <= frame_period => {
                // Monotonic deadline pacing: absorb render + UpdateLayeredWindow cost inside
                // `frame_period` so 60 / 120 / 144 Hz stays rock-steady with zero 50fps drift!
                let next_at = match self.next_frame_at {
                    Some(prev) if prev + frame_period > now => prev + frame_period,
                    _ => now + frame_period,
                };
                self.next_frame_at = Some(next_at);
                Some(next_at.saturating_duration_since(now).max(Duration::from_micros(500)))
            }
            other => {
                self.next_frame_at = None;
                other
            }
        }
    }

    fn local_dip(&self, lparam: LPARAM) -> (f32, f32) {
        let x = (lparam.0 & 0xFFFF) as u16 as i16 as f32;
        let y = ((lparam.0 >> 16) & 0xFFFF) as u16 as i16 as f32;
        (x / self.scale, y / self.scale)
    }

    fn width_dip(&self) -> f32 {
        self.size.0 as f32 / self.scale
    }

    fn start_hover_tracking(&mut self) {
        self.hover = true;
        let mut tme = TRACKMOUSEEVENT {
            cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
            dwFlags: TME_LEAVE,
            hwndTrack: self.hwnd,
            dwHoverTime: 0,
        };
        unsafe {
            let _ = TrackMouseEvent(&mut tme);
        }
    }

    fn on_mouse_move(&mut self, lparam: LPARAM) {
        if self.snap.style.locked {
            let (x, y) = self.local_dip(lparam);
            let badge = unlock_badge_rect(self.width_dip());
            let in_badge = if self.unlock_hovered || self.unlock_pressed {
                DipRect {
                    x: badge.x - 2.0,
                    y: badge.y - 2.0,
                    w: badge.w + 4.0,
                    h: badge.h + 4.0,
                }
                .contains(x, y)
            } else {
                badge.contains(x, y)
            };
            self.unlock_hovered = in_badge;
            return;
        }
        if !self.hover {
            self.start_hover_tracking();
        }
        if let Some(drag) = self.drag.as_mut() {
            let cur = cursor_screen_pos();
            let dx = cur[0] - drag.press_cursor[0];
            let dy = cur[1] - drag.press_cursor[1];
            if !drag.moved && (dx.abs() > DRAG_THRESHOLD_PX || dy.abs() > DRAG_THRESHOLD_PX) {
                drag.moved = true;
            }
            if drag.moved {
                let raw = drag_window_pos(drag.origin, drag.press_cursor, cur);
                let mon = unsafe {
                    MonitorFromPoint(POINT { x: cur[0], y: cur[1] }, MONITOR_DEFAULTTONEAREST)
                };
                let snap_px = (SNAP_DIST_DIP * self.scale).round() as i32;
                let next = monitor_bounds(mon, self.snap.style.above_taskbar)
                    .map_or(raw, |bounds| snap_drag_pos(raw, self.size, bounds, snap_px));
                if next != self.pos {
                    self.pos = next;
                    self.place_window();
                }
            }
            return;
        }
        let (x, y) = self.local_dip(lparam);
        if self.volume_dragging {
            let sr = volume_slider_rect(self.width_dip());
            let v = ((x - sr.x) / sr.w.max(1.0)).clamp(0.0, 1.0);
            if (self.snap.volume - v).abs() > 0.003 {
                self.set_volume(v);
            }
            return;
        }
        let hb = hit_test_button(self.width_dip(), x, y);
        if hb != self.hovered_button {
            self.hovered_button = hb;
        }
    }

    fn on_lbutton_down(&mut self, lparam: LPARAM) {
        let (x, y) = self.local_dip(lparam);
        if self.snap.style.locked {
            if hit_test_locked_unlock(self.width_dip(), x, y) {
                self.unlock_pressed = true;
                self.unlock_hovered = true;
                unsafe {
                    SetCapture(self.hwnd);
                }
            }
            return;
        }
        let sr = volume_slider_rect(self.width_dip());
        if volume_slider_hit_rect(self.width_dip()).contains(x, y) {
            self.volume_dragging = true;
            self.set_volume(((x - sr.x) / sr.w.max(1.0)).clamp(0.0, 1.0));
            unsafe {
                SetCapture(self.hwnd);
            }
            return;
        }
        if let Some(b) = hit_test_button(self.width_dip(), x, y) {
            self.pressed_button = Some(b);
            return;
        }
        self.glide = None;
        self.drag = Some(DragState {
            press_cursor: cursor_screen_pos(),
            origin: self.pos,
            moved: false,
        });
        unsafe {
            SetCapture(self.hwnd);
        }
    }

    fn finish_drag(&mut self) {
        if let Some(drag) = self.drag.take() {
            if drag.moved {
                self.refresh_size();
                let to = resolve_screen_pos(Some(self.pos), self.size, self.snap.style.above_taskbar);
                self.glide_to(to);
                self.post_main(DesktopLyricsCommand::Moved, pack_screen_pos(to));
            }
        }
    }

    /// The pointer over the overlay, tested against what is under it now (not at the last move).
    fn cursor_over_control(&self) -> bool {
        let cur = cursor_screen_pos();
        let x = (cur[0] - self.pos[0]) as f32 / self.scale;
        let y = (cur[1] - self.pos[1]) as f32 / self.scale;
        let w = self.width_dip();
        if self.snap.style.locked {
            return hit_test_locked_unlock(w, x, y);
        }
        self.drag.is_none()
            && (self.volume_dragging
                || hit_test_button(w, x, y).is_some()
                || volume_slider_hit_rect(w).contains(x, y))
    }

    /// Ctrl + wheel changes the lyric size, the wheel over the volume control the volume.
    fn on_mouse_wheel(&mut self, wparam: WPARAM, lparam: LPARAM) {
        const WHEEL_DELTA: i32 = 120;
        const MK_CONTROL: usize = 0x0008;
        if self.snap.style.locked || self.volume_dragging {
            return;
        }
        self.wheel_rem += ((wparam.0 >> 16) & 0xFFFF) as u16 as i16 as i32;
        let notches = self.wheel_rem / WHEEL_DELTA;
        if notches == 0 {
            return;
        }
        self.wheel_rem -= notches * WHEEL_DELTA;
        if wparam.0 & MK_CONTROL != 0 {
            let cmd = if notches > 0 {
                DesktopLyricsCommand::FontUp
            } else {
                DesktopLyricsCommand::FontDown
            };
            for _ in 0..notches.abs().min(4) {
                self.post_main(cmd, 0);
            }
            return;
        }
        let pt = unpack_screen_pos(lparam.0);
        let x = (pt[0] - self.pos[0]) as f32 / self.scale;
        let y = (pt[1] - self.pos[1]) as f32 / self.scale;
        let w = self.width_dip();
        if volume_slider_hit_rect(w).contains(x, y)
            || hit_test_button(w, x, y) == Some(OverlayButton::Mute)
        {
            let v = (self.snap.volume + notches as f32 * WHEEL_VOLUME_STEP).clamp(0.0, 1.0);
            if v != self.snap.volume {
                self.set_volume(v);
            }
        }
    }

    fn set_volume(&mut self, v: f32) {
        self.snap.volume = v;
        if v > 0.02 {
            self.pre_mute_volume = v;
        }
        self.dirty = true;
        self.post_main(DesktopLyricsCommand::SetVolume, (v * 1000.0).round() as isize);
    }

    fn on_lbutton_up(&mut self, lparam: LPARAM) {
        if self.unlock_pressed {
            self.unlock_pressed = false;
            unsafe {
                let _ = ReleaseCapture();
            }
            let (x, y) = self.local_dip(lparam);
            let badge = unlock_badge_rect(self.width_dip());
            let hit = DipRect {
                x: badge.x - 2.0,
                y: badge.y - 2.0,
                w: badge.w + 4.0,
                h: badge.h + 4.0,
            }
            .contains(x, y);
            if hit {
                self.snap.style.locked = false;
                self.set_locked_style(false);
                self.start_hover_tracking();
                self.dirty = true;
                self.post_main(DesktopLyricsCommand::Unlock, 0);
            }
            return;
        }
        if self.volume_dragging {
            self.volume_dragging = false;
            unsafe {
                let _ = ReleaseCapture();
            }
            return;
        }
        if let Some(pressed) = self.pressed_button.take() {
            let (x, y) = self.local_dip(lparam);
            if hit_test_button(self.width_dip(), x, y) == Some(pressed) {
                self.activate(pressed);
            }
            return;
        }
        if self.drag.is_some() {
            unsafe {
                let _ = ReleaseCapture();
            }
            self.finish_drag();
        }
    }

    fn activate(&mut self, b: OverlayButton) {
        match b {
            OverlayButton::Lock => {
                self.snap.style.locked = true;
                self.set_locked_style(true);
            }
            OverlayButton::Close => {
                // Fades out first; `tick` reports the close at the end.
                self.closing = true;
                return;
            }
            OverlayButton::Mute => {
                let next = if self.snap.volume > 0.01 {
                    self.pre_mute_volume = self.snap.volume;
                    0.0
                } else {
                    self.pre_mute_volume.clamp(0.1, 1.0)
                };
                self.snap.volume = next;
                self.dirty = true;
                self.post_main(DesktopLyricsCommand::SetVolume, (next * 1000.0).round() as isize);
                return;
            }
            OverlayButton::ToggleTranslation => {
                self.snap.style.show_translation = !self.snap.style.show_translation;
                self.dirty = true;
            }
            OverlayButton::ToggleSingleLine => {
                self.snap.style.single_line = !self.snap.style.single_line;
                self.apply_overlay_target_size();
                self.dirty = true;
            }
            _ => {}
        }
        self.post_main(b.command(), 0);
    }
}

unsafe extern "system" fn overlay_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_DL_QUIT => {
            let _ = DestroyWindow(hwnd);
            LRESULT(0)
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            LRESULT(0)
        }
        WM_DL_SNAPSHOT => LRESULT(0), // handled by the loop's tick right after dispatch
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_MOUSEMOVE => {
            with_state(|st| st.on_mouse_move(lparam));
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            with_state(|st| st.on_lbutton_down(lparam));
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            with_state(|st| st.on_lbutton_up(lparam));
            LRESULT(0)
        }
        WM_CAPTURECHANGED => {
            with_state(|st| {
                st.finish_drag();
                st.volume_dragging = false;
                st.unlock_pressed = false;
                st.dirty = true;
            });
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            with_state(|st| st.on_mouse_wheel(wparam, lparam));
            LRESULT(0)
        }
        WM_MOUSELEAVE_MSG => {
            with_state(|st| {
                if st.drag.is_none() {
                    st.hover = false;
                    st.hovered_button = None;
                    st.pressed_button = None;
                }
            });
            LRESULT(0)
        }
        WM_NCHITTEST => {
            let locked_hit = with_state(|st| {
                if !st.snap.style.locked {
                    return None;
                }
                let pt = unpack_screen_pos(lparam.0);
                let lx = (pt[0] - st.pos[0]) as f32 / st.scale;
                let ly = (pt[1] - st.pos[1]) as f32 / st.scale;
                let badge = unlock_badge_rect(st.width_dip());
                let in_badge = if st.unlock_hovered || st.unlock_pressed {
                    DipRect {
                        x: badge.x - 2.0,
                        y: badge.y - 2.0,
                        w: badge.w + 4.0,
                        h: badge.h + 4.0,
                    }
                    .contains(lx, ly)
                } else {
                    badge.contains(lx, ly)
                };
                Some(in_badge)
            })
            .flatten();
            match locked_hit {
                Some(true) => LRESULT(HTCLIENT as isize),
                Some(false) => LRESULT(HTTRANSPARENT as isize),
                None => DefWindowProcW(hwnd, msg, wparam, lparam),
            }
        }
        WM_SETCURSOR => {
            let over_control = with_state(|st| st.cursor_over_control()).unwrap_or(false);
            let cursor = LoadCursorW(None, if over_control { IDC_HAND } else { IDC_SIZEALL });
            if let Ok(c) = cursor {
                SetCursor(Some(c));
                return LRESULT(1);
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_WINDOWPOSCHANGING => {
            if lparam.0 != 0
                && with_state(|st| st.snap.style.above_taskbar && !st.hidden).unwrap_or(false)
            {
                let wp = &mut *(lparam.0 as *mut WINDOWPOS);
                if (wp.flags & SWP_HIDEWINDOW).0 == 0 {
                    if (wp.flags & SWP_NOZORDER).0 == 0 && wp.hwndInsertAfter != HWND_TOPMOST {
                        wp.hwndInsertAfter = HWND_TOPMOST;
                    }
                    wp.flags |= SWP_NOACTIVATE;
                }
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_DPICHANGED | WM_DISPLAYCHANGE | WM_SETTINGCHANGE => {
            // Sent synchronously (e.g. from SetWindowPos while dragging across monitors), so only
            // flag here; `tick` re-reads the DPI and re-clamps outside any state borrow.
            with_state(|st| st.needs_reclamp = true);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

// ============================================================================================
// Tests
// ============================================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lyrics::{LyricLine, LyricSyllable};

    fn syl(text: &str, start: f64, end: f64, u16_start: u32) -> LyricSyllable {
        LyricSyllable {
            text: text.to_string(),
            start_sec: start,
            end_sec: end,
            utf16_start: u16_start,
            utf16_len: text.encode_utf16().count() as u32,
            ..Default::default()
        }
    }

    fn word_line(start: f64, words: &[(&str, f64, f64)], translation: Option<&str>) -> LyricLine {
        let mut text = String::new();
        let mut syllables = Vec::new();
        for (wtxt, s, e) in words {
            let off = text.encode_utf16().count() as u32;
            syllables.push(syl(wtxt, *s, *e, off));
            text.push_str(wtxt);
        }
        LyricLine {
            start_sec: start,
            end_sec: words.last().map_or(start, |w| w.2),
            text,
            syllables,
            has_word_sync: true,
            translation: translation.map(str::to_string),
            ..Default::default()
        }
    }

    fn plain_line(start: f64, end: f64, text: &str) -> LyricLine {
        LyricLine {
            start_sec: start,
            end_sec: end,
            text: text.to_string(),
            ..Default::default()
        }
    }

    fn sample_parsed() -> ParsedLyrics {
        ParsedLyrics {
            source_name: "test".into(),
            is_syllable_synced: true,
            lines: vec![
                word_line(
                    10.0,
                    &[("Hello ", 10.0, 10.5), ("bright ", 10.5, 11.0), ("world", 11.0, 12.0)],
                    Some("你好，明亮的世界"),
                ),
                word_line(13.0, &[("夜空", 13.0, 14.0), ("中最亮的星", 14.0, 16.0)], None),
                plain_line(17.0, 19.0, "Line synced only"),
            ],
            ..Default::default()
        }
    }

    fn snap_at(track: Option<Arc<DesktopLyricsTrack>>, anchor_sec: f64, at: Instant) -> DesktopLyricsSnapshot {
        DesktopLyricsSnapshot {
            track,
            title_artist: "Song - Artist".into(),
            playing: true,
            volume: 0.8,
            anchor_sec,
            anchor_at: at,
            style: DesktopLyricsStyle::default(),
            fonts: DesktopLyricsFonts::default(),
            pos: None,
            pos_epoch: 0,
        }
    }

    #[test]
    fn desktop_lyrics_clamps_font_size_and_opacity() {
        assert_eq!(clamp_font_size(10.0), FONT_SIZE_MIN);
        assert_eq!(clamp_font_size(99.0), FONT_SIZE_MAX);
        assert_eq!(clamp_font_size(f32::NAN), FONT_SIZE_DEFAULT);
        assert_eq!(clamp_font_size(30.0), 30.0);
        assert_eq!(clamp_opacity(0.0), OPACITY_MIN);
        assert_eq!(clamp_opacity(3.0), OPACITY_MAX);
        assert_eq!(clamp_opacity(f32::INFINITY), OPACITY_DEFAULT);
    }

    #[test]
    fn desktop_lyrics_track_conversion_keeps_word_ranges_and_rejects_bad_ones() {
        let track = DesktopLyricsTrack::from_parsed(&sample_parsed());
        assert_eq!(track.lines.len(), 3);
        assert_eq!(track.lines[0].words.len(), 3);
        assert_eq!(track.lines[0].words[2].utf16_start, 13);
        assert_eq!(track.lines[0].translation.as_deref(), Some("你好，明亮的世界"));
        assert!(track.lines[2].words.is_empty(), "line-synced lines carry no words");

        let mut broken = sample_parsed();
        broken.lines[0].syllables[1].utf16_start = 500;
        let t = DesktopLyricsTrack::from_parsed(&broken);
        assert!(t.lines[0].words.is_empty(), "out-of-range syllables fall back to full-line highlight");
    }

    #[test]
    fn desktop_lyrics_resolves_title_intro_words_translation_and_preview() {
        let track = DesktopLyricsTrack::from_parsed(&sample_parsed());
        let ta = "Song - Artist";

        let none = resolve_frame(None, ta, 5.0, true);
        assert_eq!(none.primary, ta);
        assert_eq!(none.sweep, Sweep::None);
        assert!(none.secondary.is_none());

        let intro = resolve_frame(Some(&track), ta, 2.0, true);
        assert_eq!(intro.primary, ta);
        assert_eq!(intro.secondary, Some("Hello bright world"));

        let mid = resolve_frame(Some(&track), ta, 10.75, true);
        assert_eq!(mid.line_idx, Some(0));
        assert_eq!(mid.secondary, Some("你好，明亮的世界"));
        assert!(mid.secondary_is_translation);
        match mid.sweep {
            Sweep::Words { word, frac } => {
                assert_eq!(word, 1);
                assert!((frac - 0.5).abs() < 1e-4);
            }
            other => panic!("expected word sweep, got {other:?}"),
        }

        let no_tr = resolve_frame(Some(&track), ta, 10.75, false);
        assert_eq!(no_tr.secondary, Some("夜空中最亮的星"), "next-line preview without translation");
        assert!(!no_tr.secondary_is_translation);

        let gap = resolve_frame(Some(&track), ta, 12.5, true);
        assert_eq!(gap.sweep, Sweep::Words { word: 2, frac: 1.0 });

        let plain = resolve_frame(Some(&track), ta, 18.0, true);
        assert_eq!(plain.primary, "Line synced only");
        assert_eq!(plain.sweep, Sweep::Full);
        assert!(plain.secondary.is_none());
    }

    #[test]
    fn desktop_lyrics_sleeps_when_static_and_frames_only_while_sweeping() {
        let track = DesktopLyricsTrack::from_parsed(&sample_parsed());
        assert_eq!(next_frame_delay(Some(&track), 10.7, false), None, "paused => no wakeups");
        assert_eq!(next_frame_delay(None, 10.7, true), None, "no lyrics => no wakeups");
        assert_eq!(next_frame_delay(Some(&track), 10.7, true), Some(FRAME_INTERVAL));
        let d = next_frame_delay(Some(&track), 12.2, true).unwrap();
        assert!((d.as_secs_f64() - 0.8).abs() < 1e-3, "wait until next line: {d:?}");
        let intro = next_frame_delay(Some(&track), 0.0, true).unwrap();
        assert_eq!(intro, MAX_STATIC_WAIT, "long intros are capped");
        assert_eq!(next_frame_delay(Some(&track), 25.0, true), None, "after the last line");
    }

    #[test]
    fn desktop_lyrics_snapshot_diff_skips_same_clock_and_pushes_real_changes() {
        let t0 = Instant::now();
        let track = Some(Arc::new(DesktopLyricsTrack::from_parsed(&sample_parsed())));
        let a = snap_at(track.clone(), 30.0, t0);
        assert!(snapshot_needs_push(None, &a));
        assert!(!snapshot_needs_push(Some(&a), &a.clone()));

        // Same clock re-anchored 1.5 s later (periodic SMTC resync) => no push.
        let reanchored = snap_at(track.clone(), 31.5 + 0.01, t0 + Duration::from_millis(1500));
        assert!(!snapshot_needs_push(Some(&a), &reanchored));

        let seek = snap_at(track.clone(), 80.0, t0 + Duration::from_millis(1500));
        assert!(snapshot_needs_push(Some(&a), &seek));

        let mut paused = a.clone();
        paused.playing = false;
        assert!(snapshot_needs_push(Some(&a), &paused));

        let other_track = snap_at(
            Some(Arc::new(DesktopLyricsTrack::from_parsed(&sample_parsed()))),
            30.0,
            t0,
        );
        assert!(snapshot_needs_push(Some(&a), &other_track), "new lyrics Arc => push");

        let mut bigger = a.clone();
        bigger.style.font_size = 32.0;
        assert!(snapshot_needs_push(Some(&a), &bigger));

        let mut reset = a.clone();
        reset.pos_epoch = 1;
        assert!(snapshot_needs_push(Some(&a), &reset));
    }

    #[test]
    fn desktop_lyrics_bridge_tracks_pushes_without_spawning_in_tests() {
        let parsed = sample_parsed();
        let t0 = Instant::now();
        let mk = |playing: bool, anchor: f64, at: Instant, enabled: bool| DesktopLyricsInputs {
            enabled,
            main_hwnd: 0,
            lyrics: Some(&parsed),
            lyrics_key: (1, 0xabc, 3),
            title: "Song",
            artist: "Artist",
            playing,
            volume: 0.8,
            anchor_sec: anchor,
            anchor_at: at,
            style: DesktopLyricsStyle::default(),
            fonts: DesktopLyricsFonts::default(),
            pos: None,
        };
        let mut bridge = DesktopLyricsBridge::default();
        assert!(!bridge.sync(mk(true, 0.0, t0, false)), "disabled => no work");
        assert_eq!(bridge.push_count(), 0);

        assert!(bridge.sync(mk(true, 10.0, t0, true)));
        assert!(!bridge.is_window_running(), "main_hwnd == 0 never spawns a window");
        let track_ptr = bridge.last_pushed().unwrap().track.clone().unwrap();
        for i in 1..50u64 {
            let at = t0 + Duration::from_millis(16 * i);
            let pos = 10.0 + (16 * i) as f64 / 1000.0;
            assert!(!bridge.sync(mk(true, pos, at, true)), "idle frames must not push");
        }
        assert_eq!(bridge.push_count(), 1);
        assert!(Arc::ptr_eq(
            &track_ptr,
            bridge.last_pushed().unwrap().track.as_ref().unwrap()
        ));

        assert!(bridge.sync(mk(false, 10.8, t0 + Duration::from_secs(1), true)));
        bridge.bump_pos_epoch();
        assert!(bridge.sync(mk(false, 10.8, t0 + Duration::from_secs(1), true)));
        assert_eq!(bridge.push_count(), 3);

        assert!(!bridge.sync(mk(false, 10.8, t0, false)));
        assert!(bridge.last_pushed().is_none(), "disable drops state");
    }

    #[test]
    fn desktop_lyrics_clamp_math_handles_multi_monitor_and_unplugged_displays() {
        let size = (840, 121);
        // Primary 1920x1080 at origin + secondary 1280x1024 on the left (negative coordinates).
        let virt = ScreenRect {
            left: -1280,
            top: 0,
            right: 1920,
            bottom: 1080,
        };
        assert_eq!(clamp_to_rect([-1200, 500], size, virt), [-1200, 500]);
        // Saved on a now-unplugged third monitor far to the right.
        assert_eq!(clamp_to_rect([4000, 300], size, virt), [1920 - 840, 300]);
        // Above/below the desktop.
        assert_eq!(clamp_to_rect([100, -400], size, virt), [100, 0]);
        assert_eq!(clamp_to_rect([100, 5000], size, virt), [100, 1080 - 121]);
        // Window wider than a tiny bounds rect keeps its left/top edge visible.
        let tiny = ScreenRect {
            left: 0,
            top: 0,
            right: 400,
            bottom: 100,
        };
        assert_eq!(clamp_to_rect([50, 50], size, tiny), [0, 0]);

        let work = ScreenRect {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1040,
        };
        assert_eq!(default_overlay_pos(work, size), [540, 1040 - 121 - 48]);
    }

    #[test]
    fn desktop_lyrics_drag_delta_resize_anchor_and_lparam_packing() {
        assert_eq!(drag_window_pos([100, 200], [500, 500], [530, 480]), [130, 180]);
        assert_eq!(drag_window_pos([-1500, 20], [10, 10], [-90, 10]), [-1600, 20]);
        assert_eq!(resize_anchor_pos([100, 50], (800, 120), (900, 130)), [50, 50]);
        for p in [[0, 0], [-1280, 0], [1919, 1079], [-32768, 32767], [3840, -200]] {
            assert_eq!(unpack_screen_pos(pack_screen_pos(p)), p);
        }
        assert_eq!(unpack_screen_pos(pack_screen_pos([90_000, -90_000])), [32767, -32768]);
        for c in DesktopLyricsCommand::ALL {
            assert_eq!(DesktopLyricsCommand::from_wparam(c as usize), Some(c));
        }
        assert_eq!(DesktopLyricsCommand::from_wparam(0), None);
    }

    #[test]
    fn desktop_lyrics_window_fits_the_monitor_and_snaps_while_dragged() {
        let screen = ScreenRect {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1040,
        };
        // 48 pt lyrics at 200 % are 2800 px wide: more than this monitor.
        let huge = overlay_size_px_for(FONT_SIZE_MAX, false, 2.0);
        assert!(huge.0 > 1920);
        assert_eq!(fit_overlay_size(huge, screen), (1920, huge.1));
        assert_eq!(fit_overlay_size((840, 125), screen), (840, 125));

        let size = (840, 125);
        assert_eq!(snap_drag_pos([533, 400], size, screen, 10), [540, 400], "centre line");
        assert_eq!(snap_drag_pos([-7, 6], size, screen, 10), [0, 0], "top left corner");
        assert_eq!(snap_drag_pos([1085, 921], size, screen, 10), [1080, 915], "bottom right corner");
        assert_eq!(snap_drag_pos([300, 400], size, screen, 10), [300, 400], "free in between");
        assert_eq!(snap_drag_pos([-60, 400], size, screen, 10), [-60, 400], "free past the edge");

        // 100 % -> 200 %: the point under the cursor stays under the cursor.
        let moved = drag_pos_after_resize([1900, 300], [2110, 350], (840, 125), (1680, 250));
        assert_eq!(moved, [2110 - 420, 350 - 100]);
    }

    #[test]
    fn desktop_lyrics_glide_and_fades_end_exactly() {
        let mut glide = Glide {
            from: [-120, 40],
            to: [0, 60],
            t: 0.0,
        };
        assert_eq!(glide.pos(), [-120, 40]);
        glide.t = 0.5;
        assert!(glide.pos()[0] > -60, "eases out");
        glide.t = 1.0;
        assert_eq!(glide.pos(), [0, 60]);

        let mut v = 0.0f32;
        for _ in 0..200 {
            v = approach(v, 1.0, 0.013);
        }
        assert_eq!(v, 1.0);
        assert_eq!(approach(0.7, 0.0, 1.0), 0.0, "reduced motion jumps to the end");
    }

    #[test]
    fn desktop_lyrics_promoted_line_grows_from_the_second_row_without_a_jump() {
        let ratio = secondary_font_size(28.0) / 28.0;
        assert!((promoted_size_ratio(200.0, ratio, 796.0) - ratio).abs() < 1e-5);
        assert_eq!(promoted_size_ratio(0.0, ratio, 796.0), ratio);
        // Half shrunk, then not growing at all.
        let half = promoted_size_ratio(600.0, ratio, 796.0);
        assert!(half > ratio && half < 1.0);
        assert_eq!(promoted_size_ratio(796.0, ratio, 796.0), 1.0);

        let mut eng = DesktopLyricsSpringEngine::new();
        eng.trigger_line_change(DesktopLyricsLineTransition::SlideFade, 1, true, 35.0, 28.0, false);
        eng.carry_outgoing_lift(-3.0);
        eng.grow_promoted_line_from(ratio);
        let start = eng.line_kinematics();
        assert!((start.in_scale - ratio).abs() < 1e-5, "starts at the size it had");
        assert!((start.in_dy - 35.0).abs() < 1e-3, "starts where it was");
        assert_eq!(start.out_dy, -3.0, "the old line keeps the lift of its words");
        let mut frames = 0;
        while eng.has_active_motion() {
            eng.step_line_springs(1.0 / 60.0, false);
            frames += 1;
            assert!(frames < 180, "the line change must settle");
        }
        let end = eng.line_kinematics();
        assert!((end.in_scale - 1.0).abs() < 0.01 && end.in_dy.abs() < 0.1 && end.out_alpha == 0.0);
    }

    #[test]
    fn desktop_lyrics_second_line_change_leaves_the_main_line_alone() {
        let mut eng = DesktopLyricsSpringEngine::new();
        eng.trigger_secondary_change();
        let k = eng.line_kinematics();
        assert_eq!((k.in_alpha, k.in_dy, k.in_scale), (1.0, 0.0, 1.0));
        assert_eq!((k.out_alpha, k.sec_in_alpha), (1.0, 0.0));
        let mut frames = 0;
        while eng.has_active_motion() {
            eng.step_line_springs(1.0 / 60.0, false);
            assert_eq!(eng.line_kinematics().in_dy, 0.0);
            frames += 1;
            assert!(frames < 180);
        }
        assert!((eng.line_kinematics().sec_in_alpha - 1.0).abs() < 0.01);
    }

    #[test]
    fn desktop_lyrics_buttons_hit_test_by_center_and_miss_gaps() {
        let (w, _) = overlay_size_dip(FONT_SIZE_DEFAULT);
        let rects = button_rects(w);
        assert_eq!(rects.len(), 9);
        for (b, r) in rects {
            assert_eq!(hit_test_button(w, r.cx(), r.cy()), Some(b));
        }
        // Ensure zero pairwise overlap across all 9 buttons + volume slider at minimum width (560 DIP)
        let (min_w, _) = overlay_size_dip(FONT_SIZE_MIN);
        let min_btns = button_rects(min_w);
        let mut all_rects: Vec<DipRect> = min_btns.iter().map(|(_, r)| *r).collect();
        all_rects.push(volume_slider_rect(min_w));
        for i in 0..all_rects.len() {
            for j in (i + 1)..all_rects.len() {
                let a = all_rects[i];
                let b = all_rects[j];
                let overlap = a.x < b.x + b.w && b.x < a.x + a.w && a.y < b.y + b.h && b.y < a.y + a.h;
                assert!(!overlap, "toolbar controls overlap at min width {min_w}: {a:?} vs {b:?}");
            }
        }
        // Gap between transport cluster and right utility cluster
        let gap_x = (rects[2].1.x + rects[2].1.w + rects[3].1.x) * 0.5;
        assert_eq!(hit_test_button(w, gap_x, rects[2].1.cy()), None);
        assert_eq!(hit_test_button(w, w * 0.5, CONTROL_STRIP_H + 20.0), None, "lyric area drags");
        let badge = unlock_badge_rect(w);
        assert_eq!(badge, rects[7].1, "unlocked Lock and locked unlock badge share top-right rect");
        assert!(hit_test_locked_unlock(w, badge.cx(), badge.cy()));
        assert!(!hit_test_locked_unlock(w, w * 0.5, CONTROL_STRIP_H + 20.0));
        let uniq: std::collections::HashSet<_> = OverlayButton::ALL.iter().map(|b| b.command()).collect();
        assert_eq!(uniq.len(), OverlayButton::ALL.len());
    }

    #[test]
    fn desktop_lyrics_continuous_squircle_hygiene_and_rollup_promotion() {
        let src = include_str!("desktop_lyrics.rs");
        for banned in ["D2D1_ROUNDED_RECT", "FillRoundedRectangle", "DrawRoundedRectangle"] {
            let hits = src.lines().filter(|l| l.contains(banned) && !l.trim().starts_with("//") && !l.contains("banned")).count();
            assert_eq!(hits, 0, "found banned non-continuous rounded rect call `{banned}` in desktop_lyrics.rs");
        }
        let p0 = eval_line_transition_kinematics_ex(0.0, 1, DesktopLyricsLineTransition::SlideFade, 28.0, true, 32.0);
        let pm = eval_line_transition_kinematics_ex(0.5, 1, DesktopLyricsLineTransition::SlideFade, 28.0, true, 32.0);
        let p1 = eval_line_transition_kinematics_ex(1.0, 1, DesktopLyricsLineTransition::SlideFade, 28.0, true, 32.0);
        assert!(p0.in_alpha >= 0.85, "promoted 2nd line must stay visible at p=0 (got {})", p0.in_alpha);
        assert!((p0.in_dy - 32.0).abs() < 0.01, "promoted 2nd line must start at line2_y offset");
        assert!(pm.in_dy > 0.0 && pm.in_dy < 32.0 && pm.out_dy < 0.0);
        assert!((p1.in_dy).abs() < 0.01 && (p1.in_alpha - 1.0).abs() < 1e-4 && p1.out_alpha == 0.0);
    }

    // ---------------------------------------------------------------------------------------
    // Real offscreen rendering proof
    // ---------------------------------------------------------------------------------------

    fn proof_dir() -> std::path::PathBuf {
        std::env::var_os("AM_LIGHT_DESKTOP_LYRICS_PROOF_DIR")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| std::env::temp_dir().join("amlight_desktop_lyrics_proof"))
    }

    /// Composites premultiplied BGRA over an opaque background colour.
    fn composite(px: &[u8], bg: [u8; 3]) -> Vec<u8> {
        let mut out = Vec::with_capacity(px.len());
        for p in px.chunks_exact(4) {
            let a = p[3] as f32 / 255.0;
            for c in 0..3 {
                let bgc = bg[2 - c] as f32; // px is BGRA, bg is RGB
                out.push((p[c] as f32 + bgc * (1.0 - a)).round().min(255.0) as u8);
            }
            out.push(255);
        }
        out
    }

    fn write_png(path: &std::path::Path, w: u32, h: u32, bgra: &[u8]) {
        use std::os::windows::ffi::OsStrExt;
        use windows::core::PCWSTR;
        use windows::Win32::Foundation::GENERIC_WRITE;
        use windows::Win32::Graphics::Imaging::{
            GUID_ContainerFormatPng, GUID_WICPixelFormat32bppBGRA, WICBitmapEncoderNoCache,
        };
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        unsafe {
            let wic: IWICImagingFactory =
                CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).unwrap();
            let stream = wic.CreateStream().unwrap();
            let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
            stream
                .InitializeFromFilename(PCWSTR(wide.as_ptr()), GENERIC_WRITE.0)
                .unwrap();
            let enc = wic.CreateEncoder(&GUID_ContainerFormatPng, std::ptr::null()).unwrap();
            enc.Initialize(&stream, WICBitmapEncoderNoCache).unwrap();
            let mut frame = None;
            let mut props = None;
            enc.CreateNewFrame(&mut frame, &mut props).unwrap();
            let frame = frame.unwrap();
            frame.Initialize(props.as_ref()).unwrap();
            frame.SetSize(w, h).unwrap();
            let mut fmt = GUID_WICPixelFormat32bppBGRA;
            frame.SetPixelFormat(&mut fmt).unwrap();
            frame.WritePixels(h, w * 4, bgra).unwrap();
            frame.Commit().unwrap();
            enc.Commit().unwrap();
        }
    }

    struct BandStats {
        bright: usize,
        dark: usize,
        accent: usize,
    }

    fn band_stats(rgba_bgra: &[u8], w: u32, y0: u32, y1: u32, accent: [u8; 3]) -> BandStats {
        let mut s = BandStats {
            bright: 0,
            dark: 0,
            accent: 0,
        };
        for y in y0..y1 {
            for x in 0..w {
                let i = ((y * w + x) * 4) as usize;
                let (b, g, r) = (rgba_bgra[i], rgba_bgra[i + 1], rgba_bgra[i + 2]);
                let lum = 0.2126 * r as f32 + 0.7152 * g as f32 + 0.0722 * b as f32;
                if lum > 225.0 {
                    s.bright += 1;
                }
                if lum < 50.0 {
                    s.dark += 1;
                }
                let d = (r as i32 - accent[0] as i32).abs()
                    + (g as i32 - accent[1] as i32).abs()
                    + (b as i32 - accent[2] as i32).abs();
                if d < 40 {
                    s.accent += 1;
                }
            }
        }
        s
    }

    #[test]
    fn desktop_lyrics_real_offscreen_render_resting_and_hover_on_dark_and_light() {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        }
        let mut renderer = OverlayRenderer::new().expect("renderer");
        let track = DesktopLyricsTrack::from_parsed(&sample_parsed());
        let style = DesktopLyricsStyle {
            accent: [250, 45, 72],
            ..Default::default()
        };
        let fonts = DesktopLyricsFonts::default();
        let scale = 1.5f32;
        let (w, h) = overlay_size_px(style.font_size, scale);
        let ta = "Song - Artist";
        let out_dir = proof_dir();
        let _ = std::fs::create_dir_all(&out_dir);

        let cases: [(&str, f64, f32, Option<OverlayButton>, bool); 2] = [
            ("resting", 10.75, 0.0, None, false),
            ("hover", 10.75, 1.0, Some(OverlayButton::PlayPause), false),
        ];
        let mut timings = Vec::new();
        for (name, t, hover_t, hovered, locked) in cases {
            let frame = resolve_frame(Some(&track), ta, t, true);
            let inp = OverlayRenderInput {
                width_px: w as u32,
                height_px: h as u32,
                scale,
                style: DesktopLyricsStyle { locked, ..style },
                fonts: &fonts,
                frame,
                track: Some(&track),
                hover_t,
                unlock_reveal_t: 0.0,
                unlock_hover_t: 0.0,
                button_hover_t: std::array::from_fn(|i| {
                    if hovered.is_some_and(|b| b as usize == i) { 1.0 } else { 0.0 }
                }),
                pressed_button: None,
                playing: true,
                volume: 0.72,
            };
            renderer.render(&inp).expect("first render");
            let started = Instant::now();
            for _ in 0..20 {
                renderer.render(&inp).expect("render");
            }
            timings.push(started.elapsed() / 20);
            let (pw, ph, px) = renderer.read_pixels().expect("pixels");
            assert_eq!((pw, ph), (w as u32, h as u32));

            // Unlocked overlays keep every pixel hit-testable.
            assert!(px.chunks_exact(4).all(|p| p[3] >= 2), "{name}: zero-alpha hole in unlocked overlay");

            let line1_y0 = (CONTROL_STRIP_H * scale) as u32;
            let line1_y1 = ((CONTROL_STRIP_H + primary_line_h(style.font_size)) * scale) as u32;
            let opaque = px[(line1_y0 * pw * 4) as usize..(line1_y1 * pw * 4) as usize]
                .chunks_exact(4)
                .filter(|p| p[3] > 200)
                .count();
            assert!(opaque > 2500, "{name}: primary glyphs must be solid ({opaque})");

            for (bg_name, bg) in [("dark", [16u8, 16, 20]), ("light", [244u8, 244, 246])] {
                let comp = composite(&px, bg);
                let s = band_stats(&comp, pw, line1_y0, line1_y1, sung_color(style.accent).map(|v| (v * 255.0).round() as u8));
                assert!(s.bright > 800, "{name}/{bg_name}: unsung white glyph pixels ({})", s.bright);
                assert!(s.accent > 300, "{name}/{bg_name}: sung highlight pixels ({})", s.accent);
                if bg_name == "light" {
                    assert!(s.dark > 800, "{name}/light: dark outline keeps text legible ({})", s.dark);
                }
                let path = out_dir.join(format!("desktop_lyrics_{name}_{bg_name}.png"));
                write_png(&path, pw, ph, &comp);
                assert!(std::fs::metadata(&path).map(|m| m.len() > 1000).unwrap_or(false));
            }

            if hover_t > 0.5 {
                // Backing pill is present across the overlay, controls are drawn in the strip.
                let mid = ((h as u32 - 6) * pw + pw / 2) as usize * 4;
                assert!(px[mid + 3] > 100, "hover pill alpha ({})", px[mid + 3]);
                let (_, r) = button_rects(pw as f32 / scale)[1];
                let (cx, cy) = (((r.x + r.w * 0.5) * scale) as u32, ((r.y + r.h * 0.5) * scale) as u32);
                let mut white = 0;
                for y in cy.saturating_sub(8)..cy + 8 {
                    for x in cx.saturating_sub(8)..cx + 8 {
                        let i = ((y * pw + x) * 4) as usize;
                        if px[i + 1] > 200 && px[i + 3] > 200 {
                            white += 1;
                        }
                    }
                }
                assert!(white > 20, "play/pause icon pixels ({white})");
            }
        }

        // Locked overlays are click-through: corners stay fully transparent while top-right
        // quick-unlock badge renders cleanly in idle and hovered states.
        let frame = resolve_frame(Some(&track), ta, 18.0, true);
        for (lname, uhov) in [("locked_idle", 0.0f32), ("locked_hover", 1.0f32)] {
            renderer
                .render(&OverlayRenderInput {
                    width_px: w as u32,
                    height_px: h as u32,
                    scale,
                    style: DesktopLyricsStyle { locked: true, ..style },
                    fonts: &fonts,
                    frame,
                    track: Some(&track),
                    hover_t: 0.0,
                    unlock_reveal_t: uhov,
                    unlock_hover_t: uhov,
                    button_hover_t: [0.0; 9],
                    pressed_button: None,
                    playing: true,
                    volume: 0.72,
                })
                .expect("locked render");
            let (pw, ph, px) = renderer.read_pixels().unwrap();
            assert_eq!(px[3], 0, "{lname}: top-left corner must be transparent");
            assert_eq!(px[((pw - 1) * 4 + 3) as usize], 0, "{lname}: top-right corner must be transparent");
            for (bg_name, bg) in [("dark", [16u8, 16, 20]), ("light", [244u8, 244, 246])] {
                if lname == "locked_idle" && bg_name == "dark" {
                    continue;
                }
                let comp = composite(&px, bg);
                write_png(&out_dir.join(format!("desktop_lyrics_{lname}_{bg_name}.png")), pw, ph, &comp);
            }
        }

        assert_eq!(renderer.end_draw_errors(), 0, "zero D2D EndDraw errors");
        eprintln!("desktop lyrics render cost per frame: {timings:?}; PNGs in {}", out_dir.display());
    }

    #[test]
    fn desktop_lyrics_custom_chinese_and_latin_fonts_load_and_render_mixed_line() {
        let segoe = Path::new(r"C:\Windows\Fonts\segoeui.ttf");
        let yahei = Path::new(r"C:\Windows\Fonts\msyh.ttc");
        if !segoe.is_file() || !yahei.is_file() {
            return;
        }
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        }
        let mut renderer = OverlayRenderer::new().expect("renderer");
        let japanese = Path::new(r"C:\Windows\Fonts\YuGothR.ttc");
        let language_fonts = if japanese.is_file() {
            vec![LanguageLyricsFont {
                language_tag: "ja".into(),
                font_path: japanese.to_string_lossy().into_owned(),
                font_family: crate::d2d_renderer::probe_custom_font_family(japanese).unwrap(),
            }]
        } else {
            Vec::new()
        };
        let fonts = DesktopLyricsFonts {
            base_path: yahei.to_string_lossy().into_owned(),
            base_family: "Microsoft YaHei UI".into(),
            latin_path: segoe.to_string_lossy().into_owned(),
            latin_family: "Segoe UI".into(),
            language_fonts,
        };
        let loaded = load_overlay_fonts(&renderer.dwrite, &fonts);
        assert!(!loaded.base_family.is_empty());
        assert!(!loaded.latin_family.is_empty());
        assert!(
            loaded.collection.is_some(),
            "modern DirectWrite should build a combined custom font collection"
        );
        drop(loaded);

        let parsed = ParsedLyrics {
            source_name: "custom-font".into(),
            source_lang: Some("ja-JP".into()),
            lines: vec![plain_line(0.0, 3.0, "Hello 世界")],
            ..Default::default()
        };
        let track = DesktopLyricsTrack::from_parsed(&parsed);
        let style = DesktopLyricsStyle::default();
        let (w, h) = overlay_size_px(style.font_size, 1.0);
        let frame = resolve_frame(Some(&track), "Song - Artist", 1.0, true);
        renderer
            .render(&OverlayRenderInput {
                width_px: w as u32,
                height_px: h as u32,
                scale: 1.0,
                style,
                fonts: &fonts,
                frame,
                track: Some(&track),
                hover_t: 0.0,
                unlock_reveal_t: 0.0,
                unlock_hover_t: 0.0,
                button_hover_t: [0.0; 9],
                pressed_button: None,
                playing: true,
                volume: 0.72,
            })
            .expect("custom font render");
        if let Some(profile) = fonts.language_fonts.first() {
            let primary = renderer.primary_layout.as_ref().unwrap();
            let mut name = [0u16; 128];
            unsafe { primary.layout.GetFontFamilyName(6, &mut name, None).unwrap(); }
            let length = name.iter().position(|ch| *ch == 0).unwrap();
            assert_eq!(String::from_utf16_lossy(&name[..length]), profile.font_family);
        }
        let (_, _, px) = renderer.read_pixels().expect("pixels");
        let ink = px.chunks_exact(4).filter(|p| p[3] > 80).count();
        assert!(
            ink > 500,
            "mixed custom-font line should render visible glyphs, got {ink}"
        );
        assert_eq!(renderer.end_draw_errors(), 0);
    }

    fn multi_vocal_parsed() -> ParsedLyrics {
        let mut l0 = word_line(
            10.0,
            &[
                ("Shimmer ", 10.0, 10.55),
                ("bright ", 10.55, 11.20),
                ("tonight", 11.20, 12.10),
            ],
            Some("今夜闪耀光芒"),
        );
        l0.syllables[1].is_explicit_emphasis = true;
        l0.bg_text = Some("(ooh, stay with me)".to_string());
        let bg_parts = [
            ("(ooh, ", 10.40, 10.80),
            ("stay ", 10.80, 11.30),
            ("with me)", 11.30, 12.20),
        ];
        let mut bg_off = 0u32;
        for (txt, s, e) in bg_parts {
            l0.bg_syllables.push(syl(txt, s, e, bg_off));
            bg_off += txt.encode_utf16().count() as u32;
        }

        // Concurrent overlapping duet: v1 starts at 14.0..17.2, v2 overlaps at 14.8..18.0.
        let l1 = word_line(
            14.0,
            &[
                ("夜空", 14.0, 14.8),
                ("星海", 14.8, 15.8),
                ("为你闪亮", 15.8, 17.2),
            ],
            None,
        );
        let mut l2 = word_line(
            14.8,
            &[
                ("Together ", 14.8, 15.6),
                ("we ", 15.6, 16.3),
                ("shine on", 16.3, 18.0),
            ],
            None,
        );
        l2.is_duet_secondary = true;

        ParsedLyrics {
            source_name: "test-multi-vocal".into(),
            is_syllable_synced: true,
            lines: vec![l0, l1, l2],
            ..Default::default()
        }
    }

    #[test]
    fn desktop_lyrics_word_float_lift_curve_bounds_and_smooth_return() {
        assert_eq!(clamp_glow_intensity(-1.0), GLOW_INTENSITY_MIN);
        assert_eq!(clamp_glow_intensity(5.0), GLOW_INTENSITY_MAX);
        assert_eq!(clamp_glow_intensity(f32::NAN), GLOW_INTENSITY_DEFAULT);
        assert_eq!(clamp_font_weight(0), FONT_WEIGHT_DEFAULT);
        assert_eq!(clamp_font_weight(300), FONT_WEIGHT_REGULAR);
        assert_eq!(clamp_font_weight(580), FONT_WEIGHT_SEMIBOLD);
        assert_eq!(clamp_font_weight(900), FONT_WEIGHT_BOLD);

        let normal = DesktopLyricWord {
            start_sec: 10.0,
            end_sec: 10.5,
            utf16_start: 0,
            utf16_len: 5,
            is_emphasized: false,
        };
        let emphasized = DesktopLyricWord {
            start_sec: 10.0,
            end_sec: 11.0,
            utf16_start: 0,
            utf16_len: 6,
            is_emphasized: true,
        };

        // Before start => resting baseline 0.0
        assert_eq!(eval_word_float_offset_dip(&normal, 9.9, 28.0), 0.0);
        assert_eq!(eval_word_float_offset_dip(&normal, 10.0, 28.0), 0.0);
        assert_eq!(eval_word_float_offset_dip(&normal, f64::NAN, 28.0), 0.0);

        // Mid-word => upward lift strictly inside -4.5..=-2.0 DIP
        let mid_norm = eval_word_float_offset_dip(&normal, 10.25, 28.0);
        assert!(
            (-FLOAT_LIFT_MAX_PEAK_DIP..=-FLOAT_LIFT_MIN_PEAK_DIP).contains(&mid_norm),
            "normal word mid lift should be in [-4.5, -2.0] DIP, got {mid_norm}"
        );
        let mid_emph = eval_word_float_offset_dip(&emphasized, 10.5, 28.0);
        assert!(
            mid_emph < mid_norm && mid_emph >= -FLOAT_LIFT_MAX_PEAK_DIP,
            "emphasized word ({mid_emph}) must float higher than normal ({mid_norm}) and stay >= -4.5"
        );
        // Even at max font size, lift never exceeds -4.5 DIP.
        let max_size_lift = eval_word_float_offset_dip(&emphasized, 10.5, FONT_SIZE_MAX);
        assert!(
            (-FLOAT_LIFT_MAX_PEAK_DIP..=-FLOAT_LIFT_MIN_PEAK_DIP).contains(&max_size_lift),
            "max font lift clamped inside [-4.5, -2.0], got {max_size_lift}"
        );

        // Smooth return after end_sec back to 0.0
        let at_end = eval_word_float_offset_dip(&normal, 10.5, 28.0);
        let mid_ret = eval_word_float_offset_dip(&normal, 10.5 + FLOAT_RETURN_SEC * 0.5, 28.0);
        let after_ret = eval_word_float_offset_dip(&normal, 10.5 + FLOAT_RETURN_SEC + 0.01, 28.0);
        assert!(at_end < -1.0, "still gently buoyed at word end: {at_end}");
        assert!(
            mid_ret > at_end && mid_ret < 0.0,
            "smooth monotonic return midway: at_end={at_end}, mid_ret={mid_ret}"
        );
        assert_eq!(after_ret, 0.0, "fully settled back to 0.0 after return window");
    }

    #[test]
    fn desktop_lyrics_multi_vocal_duet_bg_vocal_and_single_line_resolution() {
        let track = DesktopLyricsTrack::from_parsed(&multi_vocal_parsed());
        assert!(track.has_duet, "duet track flag must be detected");
        assert_eq!(track.lines[0].bg_text.as_deref(), Some("(ooh, stay with me)"));
        assert_eq!(track.lines[0].bg_words.len(), 3);
        assert!(track.lines[2].is_duet_secondary);

        // 1. Background vocal renders with synced sweep when multi_vocal is ON.
        let bg_frame = resolve_frame_ex(Some(&track), "Song - Artist", 11.05, true, false, true);
        assert_eq!(bg_frame.secondary_kind, SecondaryKind::BackgroundVocal);
        assert_eq!(bg_frame.secondary, Some("(ooh, stay with me)"));
        assert!(
            matches!(bg_frame.secondary_sweep, Sweep::Words { word: 1, frac } if (frac - 0.5).abs() < 0.05),
            "bg vocal must carry its own synced word sweep: {:?}",
            bg_frame.secondary_sweep
        );

        // With multi_vocal OFF, falls back cleanly to translation.
        let no_mv = resolve_frame_ex(Some(&track), "Song - Artist", 11.05, true, false, false);
        assert_eq!(no_mv.secondary_kind, SecondaryKind::Translation);
        assert_eq!(no_mv.secondary, Some("今夜闪耀光芒"));

        // 2. Concurrent overlapping duet places v1 on row 1 and v2 on row 2 with independent sweeps.
        let duet_frame = resolve_frame_ex(Some(&track), "Song - Artist", 15.2, true, false, true);
        assert_eq!(duet_frame.secondary_kind, SecondaryKind::DuetVocal);
        assert!(!duet_frame.primary_is_duet_secondary);
        assert!(duet_frame.secondary_is_duet_secondary);
        assert_eq!(duet_frame.primary, "夜空星海为你闪亮");
        assert_eq!(duet_frame.secondary, Some("Together we shine on"));
        assert!(matches!(duet_frame.sweep, Sweep::Words { word: 1, .. }));
        assert!(matches!(duet_frame.secondary_sweep, Sweep::Words { word: 0, .. }));

        // 3. Duet alignment & distinct secondary vocal color.
        assert_eq!(
            resolve_line_align(DesktopLyricsAlign::Center, true, false, false),
            DesktopLyricsAlign::Left
        );
        assert_eq!(
            resolve_line_align(DesktopLyricsAlign::Center, true, true, false),
            DesktopLyricsAlign::Right
        );
        assert_eq!(
            resolve_line_align(DesktopLyricsAlign::Right, true, false, false),
            DesktopLyricsAlign::Right,
            "explicit user alignment overrides duet auto-split"
        );
        let p_col = sung_color([250, 45, 72]);
        let s_col = duet_secondary_color(p_col);
        let col_diff = (p_col[0] - s_col[0]).abs()
            + (p_col[1] - s_col[1]).abs()
            + (p_col[2] - s_col[2]).abs();
        assert!(
            col_diff > 0.65,
            "duet secondary tint must clearly differentiate from primary ({p_col:?} vs {s_col:?})"
        );

        // 4. Single-line mode omits secondary line and uses compact overlay height.
        let single = resolve_frame_ex(Some(&track), "Song - Artist", 15.2, true, true, true);
        assert!(single.secondary.is_none());
        let (_, h_dual) = overlay_size_dip_for(FONT_SIZE_DEFAULT, false);
        let (_, h_single) = overlay_size_dip_for(FONT_SIZE_DEFAULT, true);
        assert!(
            h_single < h_dual - 20.0,
            "single-line height ({h_single}) must be compact vs dual-line ({h_dual})"
        );
    }

    #[test]
    fn desktop_lyrics_above_taskbar_clamping_and_zero_cpu_sleep() {
        let virt = ScreenRect {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1080,
        };
        let monitor = virt;
        // Standard 48 px Windows taskbar at bottom of 1080p display.
        let work = ScreenRect {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1032,
        };
        let size = (840, 121);
        let taskbar_y = 1080 - size.1; // 959 -> bottom edge sits flush at 1080 over taskbar

        // above_taskbar == true: clamped to rcMonitor, freely overlaps the taskbar band.
        let allowed = clamp_pos_for_monitor([500, taskbar_y], size, virt, monitor, work, true);
        assert_eq!(allowed, [500, taskbar_y]);
        // Dragging past bottom edge of monitor clamps to monitor.bottom - size.1.
        let clamped_mon = clamp_pos_for_monitor([500, 1050], size, virt, monitor, work, true);
        assert_eq!(clamped_mon, [500, taskbar_y]);

        // above_taskbar == false: clamped politely to rcWork (excludes taskbar band).
        let polite = clamp_pos_for_monitor([500, taskbar_y], size, virt, monitor, work, false);
        assert_eq!(polite, [500, 1032 - size.1]);
        assert!(polite[1] + size.1 <= work.bottom);

        // Zero-CPU wait delay semantics:
        assert_eq!(effective_overlay_wait_delay(None, false, false), None);
        assert_eq!(
            effective_overlay_wait_delay(None, true, false),
            Some(ABOVE_TASKBAR_WATCH_INTERVAL)
        );
        assert_eq!(
            effective_overlay_wait_delay(Some(FRAME_INTERVAL), true, false),
            Some(FRAME_INTERVAL)
        );
        assert_eq!(effective_overlay_wait_delay(None, true, true), None);
        assert_eq!(
            effective_overlay_wait_delay(Some(FRAME_INTERVAL), true, true),
            None
        );
    }

    #[test]
    fn desktop_lyrics_v2_effects_float_glow_multi_vocal_real_offscreen_proof() {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        }
        let mut renderer = OverlayRenderer::new().expect("renderer");
        let track = DesktopLyricsTrack::from_parsed(&multi_vocal_parsed());
        let scale = 1.5f32;
        let out_dir = proof_dir();
        let _ = std::fs::create_dir_all(&out_dir);

        // 1. Glow energy verification: glow ON produces markedly higher colored bloom energy than glow OFF.
        let base_style = DesktopLyricsStyle {
            accent: [250, 45, 72],
            float_enabled: false,
            glow_enabled: false,
            glow_intensity: 0.90,
            ..Default::default()
        };
        let (w, h) = overlay_size_px_for(base_style.font_size, false, scale);
        let frame_bg = resolve_frame_ex(Some(&track), "Song - Artist", 10.90, true, false, true);
        let fonts = DesktopLyricsFonts::default();
        let render_case = |r: &mut OverlayRenderer, style: DesktopLyricsStyle, frame: DisplayFrame<'_>| {
            let (cw, ch) = overlay_size_px_for(style.font_size, style.single_line, scale);
            r.render(&OverlayRenderInput {
                width_px: cw as u32,
                height_px: ch as u32,
                scale,
                style,
                fonts: &fonts,
                frame,
                track: Some(&track),
                hover_t: 0.0,
                unlock_reveal_t: 0.0,
                unlock_hover_t: 0.0,
                button_hover_t: [0.0; 9],
                pressed_button: None,
                playing: true,
                volume: 0.72,
            })
            .expect("render");
            r.read_pixels().expect("pixels")
        };

        let (pw, ph, px_no_glow) = render_case(&mut renderer, base_style, frame_bg);
        let (_, _, px_with_glow) = render_case(
            &mut renderer,
            DesktopLyricsStyle {
                glow_enabled: true,
                glow_intensity: 0.90,
                ..base_style
            },
            frame_bg,
        );
        let line1_y0 = ((CONTROL_STRIP_H - 12.0) * scale) as u32;
        let line1_y1 = ((CONTROL_STRIP_H + primary_line_h(base_style.font_size) + 8.0) * scale) as u32;
        let red_halo_energy = |px: &[u8]| -> u64 {
            let mut sum = 0u64;
            for y in line1_y0..line1_y1.min(ph) {
                for x in 0..pw {
                    let i = ((y * pw + x) * 4) as usize;
                    let (b, g, r, a) = (px[i] as i32, px[i + 1] as i32, px[i + 2] as i32, px[i + 3]);
                    // Semi-transparent accent-dominated halo pixels outside the opaque glyph core.
                    if a > 8 && a < 215 && r > g + 10 && r > b + 6 {
                        sum += (r - g) as u64;
                    }
                }
            }
            sum
        };
        let e_off = red_halo_energy(&px_no_glow);
        let e_on = red_halo_energy(&px_with_glow);
        assert!(
            e_on > e_off + 25_000,
            "optical glow must measurably increase radiant halo energy (off={e_off}, on={e_on})"
        );

        // 2. Word float upward vertical displacement verification (`mean_y` shifts upward in active word).
        let (_, _, px_with_float) = render_case(
            &mut renderer,
            DesktopLyricsStyle {
                float_enabled: true,
                glow_enabled: false,
                ..base_style
            },
            frame_bg,
        );
        let sung_mean_y = |px: &[u8]| -> f64 {
            let mut y_sum = 0.0f64;
            let mut w_sum = 0.0f64;
            // At t = 10.90, word 0 ("Shimmer ", 10.0..10.55) has settled back to 0.0 while
            // word 1 ("bright ", 10.55..11.20) is near peak upward lift (~-3.5 DIP = -5.25 px).
            for y in line1_y0..line1_y1.min(ph) {
                for x in 0..pw {
                    let i = ((y * pw + x) * 4) as usize;
                    let (b, g, r, a) = (px[i] as i32, px[i + 1] as i32, px[i + 2] as i32, px[i + 3]);
                    if a > 180 && r > g + 80 && r > b + 50 {
                        y_sum += y as f64;
                        w_sum += 1.0;
                    }
                }
            }
            assert!(w_sum > 100.0, "expected solid sung pixels in line 1, got {w_sum}");
            y_sum / w_sum
        };
        let mean_y_flat = sung_mean_y(&px_no_glow);
        let mean_y_float = sung_mean_y(&px_with_float);
        assert!(
            mean_y_float < mean_y_flat - 1.5,
            "word float must visibly lift active word upward (flat={mean_y_flat:.2}, float={mean_y_float:.2})"
        );

        // 3. Outline toggle verification on light wallpaper.
        let (_, _, px_outline_off) = render_case(
            &mut renderer,
            DesktopLyricsStyle {
                outline_enabled: false,
                ..base_style
            },
            frame_bg,
        );
        let s_out_on = band_stats(
            &composite(&px_no_glow, [244, 244, 246]),
            pw,
            line1_y0,
            line1_y1,
            [250, 45, 72],
        );
        let s_out_off = band_stats(
            &composite(&px_outline_off, [244, 244, 246]),
            pw,
            line1_y0,
            line1_y1,
            [250, 45, 72],
        );
        assert!(
            s_out_on.dark > s_out_off.dark * 3 + 200,
            "outline_enabled=false must remove crisp dark stroke (on={}, off={})",
            s_out_on.dark,
            s_out_off.dark
        );

        // 4. Full v2 visual proofs: Background Vocal + Float + Glow (dark & light wallpapers).
        let full_v2 = DesktopLyricsStyle {
            accent: [250, 45, 72],
            float_enabled: true,
            glow_enabled: true,
            glow_intensity: 0.78,
            multi_vocal_enabled: true,
            outline_enabled: true,
            ..Default::default()
        };
        let (pw, ph, px_bg_v2) = render_case(&mut renderer, full_v2, frame_bg);
        assert_eq!((pw, ph), (w as u32, h as u32));
        for (bg_name, bg) in [("dark", [16u8, 16, 20]), ("light", [244u8, 244, 246])] {
            let comp = composite(&px_bg_v2, bg);
            let p = out_dir.join(format!("desktop_lyrics_v2_bg_vocal_{bg_name}.png"));
            write_png(&p, pw, ph, &comp);
            assert!(std::fs::metadata(&p).map(|m| m.len() > 1500).unwrap_or(false));
        }

        // 5. Concurrent Duet (`v1` Left Red + `v2` Right Cyan) + Float + Glow (dark & light).
        let frame_duet = resolve_frame_ex(Some(&track), "Song - Artist", 15.65, true, false, true);
        let (pw, ph, px_duet) = render_case(&mut renderer, full_v2, frame_duet);
        let line2_y0 = ((CONTROL_STRIP_H + primary_line_h(full_v2.font_size)) * scale) as u32;
        let line2_y1 = ph;
        let duet_sec_f32 = duet_secondary_color(sung_color(full_v2.accent));
        for (bg_name, bg) in [("dark", [16u8, 16, 20]), ("light", [244u8, 244, 246])] {
            let comp = composite(&px_duet, bg);
            let s1 = band_stats(
                &comp,
                pw,
                line1_y0,
                line1_y1,
                sung_color(full_v2.accent).map(|v| (v * 255.0).round() as u8),
            );
            let duet_expected: [u8; 3] = std::array::from_fn(|c| {
                let fg = duet_sec_f32[c] * 255.0;
                (fg * full_v2.opacity + bg[c] as f32 * (1.0 - full_v2.opacity))
                    .round()
                    .clamp(0.0, 255.0) as u8
            });
            let s2 = band_stats(&comp, pw, line2_y0, line2_y1, duet_expected);
            assert!(
                s1.accent > 250,
                "duet/{bg_name}: row 1 must show primary singer accent ({})",
                s1.accent
            );
            assert!(
                s2.accent > 180,
                "duet/{bg_name}: row 2 must show distinct secondary duet tint ({})",
                s2.accent
            );
            let p = out_dir.join(format!("desktop_lyrics_v2_duet_{bg_name}.png"));
            write_png(&p, pw, ph, &comp);
            assert!(std::fs::metadata(&p).map(|m| m.len() > 1500).unwrap_or(false));
        }

        // 6. Single-line compact + Right align + Custom colors (Amber Gold sung, Ice Blue unsung).
        let compact_style = DesktopLyricsStyle {
            accent: [255, 179, 25],
            unsung_color: [214, 236, 255],
            single_line: true,
            align: DesktopLyricsAlign::Right,
            font_weight: FONT_WEIGHT_SEMIBOLD,
            float_enabled: true,
            glow_enabled: true,
            glow_intensity: 0.72,
            ..Default::default()
        };
        let frame_single = resolve_frame_ex(Some(&track), "Song - Artist", 10.90, true, true, true);
        let (sw, sh, px_single) = render_case(&mut renderer, compact_style, frame_single);
        assert!(sh < ph, "single-line overlay must render compact height");
        let p_single = out_dir.join("desktop_lyrics_v2_single_compact_dark.png");
        write_png(&p_single, sw, sh, &composite(&px_single, [16, 16, 20]));
        assert!(std::fs::metadata(&p_single).map(|m| m.len() > 1200).unwrap_or(false));

        assert_eq!(renderer.end_draw_errors(), 0, "zero D2D EndDraw errors");
    }

    #[test]
    fn desktop_lyrics_glyph_cluster_float_kerning_rtl_emoji_proof() {
        let _com = unsafe {
            let ok = CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok();
            ok
        };
        let mut renderer = OverlayRenderer::new().expect("OverlayRenderer::new");
        let dump_dir = std::env::var_os("AM_LIGHT_LYRICS_GLYPH_PROOF_DIR")
            .map(std::path::PathBuf::from);
        if let Some(ref dir) = dump_dir {
            let _ = std::fs::create_dir_all(dir);
        }
        let style = DesktopLyricsStyle {
            font_size: 48.0,
            font_weight: FONT_WEIGHT_BOLD,
            accent: [255, 79, 121],
            unsung_color: [242, 244, 248],
            float_enabled: true,
            glow_enabled: true,
            glow_intensity: 0.9,
            outline_enabled: true,
            ..Default::default()
        };

        // Per-letter adjacent floating on "YouToWavefi" verifies zero midpoint slicing of `Y` into `o`.
        let parsed = ParsedLyrics {
            lines: vec![
                word_line(
                    0.0,
                    &[
                        ("Y", 0.0, 0.5),
                        ("o", 0.5, 1.0),
                        ("u ", 1.0, 1.5),
                        ("T", 1.5, 2.0),
                        ("o ", 2.0, 2.5),
                        ("W", 2.5, 3.0),
                        ("a", 3.0, 3.5),
                        ("ve ", 3.5, 4.0),
                        ("fi", 4.0, 4.5),
                    ],
                    None,
                ),
                word_line(
                    5.0,
                    &[
                        ("Hello ", 5.0, 5.8),
                        ("🎵🔥 ", 5.8, 6.8),
                        ("مرحبا ", 6.8, 7.8),
                        ("بالعالم", 7.8, 8.8),
                    ],
                    None,
                ),
            ],
            ..Default::default()
        };
        let track = DesktopLyricsTrack::from_parsed(&parsed);
        let ta = "Glyph Proof";
        let fonts = DesktopLyricsFonts::default();

        for (t_sec, name) in [(0.35, "11_desktop_lyrics_float_kerning.png"), (5.4, "12_desktop_lyrics_emoji_before.png"), (6.3, "12_desktop_lyrics_emoji_sung.png"), (7.25, "12_desktop_lyrics_rtl_emoji.png")] {
            let frame = resolve_frame(Some(&track), ta, t_sec, true);
            renderer
                .render(&OverlayRenderInput {
                    width_px: 960,
                    height_px: 190,
                    scale: 1.0,
                    style: style.clone(),
                    fonts: &fonts,
                    frame,
                    track: Some(&track),
                    hover_t: 0.0,
                    unlock_reveal_t: 0.0,
                    unlock_hover_t: 0.0,
                    button_hover_t: [0.0; 9],
                    pressed_button: None,
                    playing: true,
                    volume: 0.72,
                })
                .expect("desktop render");
            let (pw, ph, px) = renderer.read_pixels().expect("read_pixels");
            let ink = px.chunks_exact(4).filter(|p| p[3] > 80).count();
            assert!(ink > 600, "{name}: expected visible pixels, got {ink}");
            if let Some(ref dir) = dump_dir {
                write_png(&dir.join(name), pw, ph, &composite(&px, [14, 14, 18]));
            }
            if name.contains("emoji") {
                // The flame is orange, which nothing else here is.
                let flame = px
                    .chunks_exact(4)
                    .filter(|p| p[3] > 80 && p[2] > p[1].saturating_add(20) && p[1] > p[0].saturating_add(40))
                    .count();
                assert!(flame > 60, "{name}: the emoji are missing, {flame}");
            }
        }
        assert_eq!(renderer.end_draw_errors(), 0, "zero desktop D2D EndDraw errors");
    }

    #[test]
    fn desktop_lyrics_line_transition_kinematics_and_midframe_render() {
        let k0 = eval_line_transition_kinematics(0.0, 1, DesktopLyricsLineTransition::SlideFade, 28.0);
        let km = eval_line_transition_kinematics(0.5, 1, DesktopLyricsLineTransition::SlideFade, 28.0);
        let k1 = eval_line_transition_kinematics(1.0, 1, DesktopLyricsLineTransition::SlideFade, 28.0);
        assert!((k0.out_alpha - 1.0).abs() < 1e-4 && k0.in_alpha < 0.01 && k0.in_dy > 5.0);
        assert!(km.out_alpha > 0.05 && km.in_alpha > 0.5 && km.out_dy < -2.0 && km.in_dy > 0.0);
        assert!(k1.out_alpha == 0.0 && (k1.in_alpha - 1.0).abs() < 1e-4 && k1.in_dy == 0.0);

        let kb = eval_line_transition_kinematics(0.25, -1, DesktopLyricsLineTransition::SlideFade, 28.0);
        assert!(kb.in_dy < 0.0 && kb.out_dy > 0.0, "backward seek must slide in reverse");

        let cf = eval_line_transition_kinematics(0.5, 1, DesktopLyricsLineTransition::Crossfade, 28.0);
        assert_eq!(cf.in_dy, 0.0);
        assert_eq!(cf.out_dy, 0.0);
        assert!(cf.out_alpha > 0.1 && cf.in_alpha > 0.4);

        let off = eval_line_transition_kinematics(0.3, 1, DesktopLyricsLineTransition::Off, 28.0);
        assert_eq!(off.out_alpha, 0.0);
        assert_eq!(off.in_alpha, 1.0);

        let com_ok = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok() };
        let mut renderer = OverlayRenderer::new().expect("OverlayRenderer::new");
        let parsed = ParsedLyrics {
            lines: vec![
                word_line(0.0, &[("旧歌词逐渐上移淡出", 0.0, 2.0)], Some("Previous translation")),
                word_line(2.2, &[("新歌词平滑滑入并点亮", 2.2, 4.5)], Some("Incoming translation")),
            ],
            ..Default::default()
        };
        let track = DesktopLyricsTrack::from_parsed(&parsed);
        let fonts = DesktopLyricsFonts::default();
        let frame = resolve_frame(Some(&track), "Transition Proof", 2.45, true);
        let tr = LineTransitionDraw {
            outgoing_primary: "旧歌词逐渐上移淡出",
            outgoing_secondary: Some("Previous translation"),
            outgoing_romaji: None,
            outgoing_secondary_is_translation: true,
            outgoing_primary_is_duet_secondary: false,
            outgoing_primary_is_rtl: false,
            outgoing_secondary_is_duet_secondary: false,
            outgoing_secondary_is_rtl: false,
            outgoing_was_sung: true,
            outgoing_line: track.lines.first(),
            promote_from_secondary: false,
            progress: 0.35,
            direction: 1,
            mode: DesktopLyricsLineTransition::SlideFade,
            spring_override: None,
        };
        renderer
            .render_with_transition(
                &OverlayRenderInput {
                    width_px: 960,
                    height_px: 190,
                    scale: 1.0,
                    style: DesktopLyricsStyle::default(),
                    fonts: &fonts,
                    frame,
                    track: Some(&track),
                    hover_t: 0.0,
                    unlock_reveal_t: 0.0,
                    unlock_hover_t: 0.0,
                    button_hover_t: [0.0; 9],
                    pressed_button: None,
                    playing: true,
                    volume: 0.72,
                },
                Some(&tr),
            )
            .expect("mid-transition desktop render");
        let (_, _, px) = renderer.read_pixels().expect("read_pixels");
        let ink = px.chunks_exact(4).filter(|p| p[3] > 60).count();
        assert!(ink > 600, "mid-transition render must draw visible pixels, got {ink}");
        assert_eq!(renderer.end_draw_errors(), 0);
        drop(renderer);
        if com_ok {
            unsafe { CoUninitialize(); }
        }
    }

    #[test]
    fn desktop_lyrics_strips_kong_er_and_highlights_three_overlapping_lines_in_order() {
        let mut l1 = word_line(0.0, &[("밤은 깊어져 가고 비워낸", 0.0, 4.0)], Some("夜深人静"));
        l1.romaji = Some("半们 gip破叫 嘎够 比喔内".to_string());
        l1.is_duet_secondary = true;
        let mut l2 = word_line(1.0, &[("第二声部紧接着唱", 1.0, 4.2)], None);
        l2.is_duet_secondary = false;
        let mut l3 = word_line(2.0, &[("第三声部同时合唱", 2.0, 4.5)], None);
        l3.is_duet_secondary = true;
        let parsed = ParsedLyrics {
            lines: vec![l1, l2, l3],
            ..Default::default()
        };
        let track = DesktopLyricsTrack::from_parsed(&parsed);
        assert_eq!(track.lines[0].romaji, None);
        assert_eq!(track.lines[0].translation.as_deref(), Some("夜深人静"));

        let f = resolve_frame_with_romaji_ex(Some(&track), "t", 2.5, true, true, false, true);
        assert_eq!(f.line_idx, Some(0), "existing singer on Row 1 must stay on Row 1");
        assert_eq!(f.secondary_line_idx, Some(1));
        assert_eq!(f.secondary_kind, SecondaryKind::DuetVocal);
        assert_eq!(f.tertiary_line_idx, Some(2));
        assert!(matches!(f.sweep, Sweep::Words { .. }));
        assert!(matches!(f.secondary_sweep, Sweep::Words { .. }));
        assert!(matches!(f.tertiary_sweep, Sweep::Words { .. }));
    }

    #[test]
    fn desktop_lyrics_spring_engine_aligns_with_lyrics_page_lift_and_cascade() {
        let parsed = ParsedLyrics {
            lines: vec![
                word_line(
                    0.0,
                    &[
                        ("光", 0.0, 0.35),
                        ("影", 0.35, 0.70),
                        ("流", 0.70, 1.05),
                        ("转", 1.05, 1.45),
                    ],
                    None,
                ),
                word_line(
                    1.6,
                    &[
                        ("Shimmering ", 1.6, 2.35),
                        ("waves ", 2.35, 3.00),
                        ("rise", 3.00, 3.60),
                    ],
                    None,
                ),
                word_line(
                    3.8,
                    &[("第三句轻盈上浮", 3.8, 5.0)],
                    None,
                ),
            ],
            ..Default::default()
        };
        let track = DesktopLyricsTrack::from_parsed(&parsed);
        let units = &track.lines[0].word_units;
        assert_eq!(units.len(), 4);

        // 1. Per-unit Spring1D::char_lift rises buoyantly AND stays buoyantly lifted across the
        //    active line (matching LyricsAnimator — never snapping back down on word 0 while word 1 sings).
        let mut eng = DesktopLyricsSpringEngine::new();
        for step in 0..45 {
            let t = step as f64 * 0.016;
            let _ = eng.step_word_lifts(
                true,
                Some((1, 0, 1)),
                units,
                t,
                34.0,
                LyricsLiftDistance::Large.scale(),
                true,
                false,
                0.016,
            );
        }
        let lift_w0_large = eng.primary_lifts[0].value;
        let lift_w1_large = eng.primary_lifts[1].value;
        let lift_w3_large = eng.primary_lifts[3].value;
        assert!(
            lift_w0_large < -2.2,
            "already-sung word 0 must stay buoyantly lifted like Lyrics Page, got {lift_w0_large:.3}"
        );
        assert!(
            lift_w1_large < -1.5,
            "currently-singing word 1 must lift smoothly upward, got {lift_w1_large:.3}"
        );
        assert!(
            lift_w3_large.abs() < 0.05,
            "future unsung word 3 must remain at baseline 0, got {lift_w3_large:.3}"
        );

        // 2. Lift distance scale (`Small` vs `Large`) proportionally scales the spring target.
        let mut eng_small = DesktopLyricsSpringEngine::new();
        for step in 0..45 {
            let t = step as f64 * 0.016;
            let _ = eng_small.step_word_lifts(
                true,
                Some((1, 0, 1)),
                units,
                t,
                34.0,
                LyricsLiftDistance::Small.scale(),
                true,
                false,
                0.016,
            );
        }
        assert!(
            eng_small.primary_lifts[0].value.abs() < lift_w0_large.abs() * 0.55,
            "Small lift scale must proportionally reduce lift ({:.3} vs {:.3})",
            eng_small.primary_lifts[0].value,
            lift_w0_large
        );

        // 3. Monotonic <0.80s playhead jitter guard prevents backward micro-jitter from resetting sweep.
        let tw_hi = eng.step_word_lifts(
            true,
            Some((1, 0, 1)),
            units,
            0.80,
            34.0,
            1.0,
            true,
            false,
            0.016,
        );
        let tw_jitter = eng.step_word_lifts(
            true,
            Some((1, 0, 1)),
            units,
            0.76,
            34.0,
            1.0,
            true,
            false,
            0.016,
        );
        assert!((tw_jitter - tw_hi).abs() < 1e-6, "small backward jitter must clamp monotonically");

        // 4. Spring1D::line_change promotion + 50ms secondary cascade stagger + velocity preservation.
        eng.trigger_line_change(
            DesktopLyricsLineTransition::SlideFade,
            1,
            true,
            42.0,
            34.0,
            false,
        );
        let k_start = eng.line_kinematics();
        assert!(k_start.in_dy > 40.0 && k_start.in_alpha >= 0.85, "promoted line starts at row 2 without blank flash");
        eng.step_line_springs(0.035, false);
        let k_stagger = eng.line_kinematics();
        assert!(
            k_stagger.in_dy < k_start.in_dy - 1.5,
            "primary line moves immediately while secondary holds during 50ms cascade stagger"
        );
        assert!(
            (k_stagger.sec_in_dy - k_start.sec_in_dy).abs() < 0.05,
            "secondary line must hold during initial 50ms stagger ({} vs {})",
            k_stagger.sec_in_dy,
            k_start.sec_in_dy
        );
        for _ in 0..8 {
            eng.step_line_springs(0.016, false);
        }
        let k_mid = eng.line_kinematics();
        assert!(k_mid.sec_in_dy < k_start.sec_in_dy - 2.0, "secondary line cascades upward after 50ms");
        let vel_before = eng.in_y.velocity;
        assert!(vel_before < -10.0, "primary must carry upward velocity before rapid next-line trigger");
        eng.trigger_line_change(
            DesktopLyricsLineTransition::SlideFade,
            1,
            true,
            42.0,
            34.0,
            false,
        );
        assert!(
            (eng.out_y.velocity - vel_before).abs() < 1e-3,
            "rapid line advance must preserve outgoing spring velocity seamlessly"
        );

        // 5. High-refresh pacing aligns with monitor refresh rate (30..=144 Hz).
        assert_eq!(frame_interval_for_hz(120), Duration::from_nanos(8_333_333));
        assert_eq!(frame_interval_for_hz(60), Duration::from_nanos(16_666_666));

        // 6. Visual proof via `render_with_motion` (feathered sweep + per-word lift + Latin staggered float).
        let com_ok = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok() };
        let mut renderer = OverlayRenderer::new().expect("OverlayRenderer::new");
        let fonts = DesktopLyricsFonts::default();
        let style = DesktopLyricsStyle {
            font_size: 38.0,
            font_weight: FONT_WEIGHT_BOLD,
            accent: [250, 45, 72],
            unsung_color: [245, 245, 250],
            float_enabled: true,
            glow_enabled: true,
            glow_intensity: 0.78,
            outline_enabled: true,
            show_translation: false,
            ..Default::default()
        };
        let mut proof_eng = DesktopLyricsSpringEngine::new();
        let line2_units = &track.lines[1].word_units;
        let mut last_tw = 2.0;
        for step in 0..42 {
            let t = 1.55 + step as f64 * 0.016;
            last_tw = proof_eng.step_word_lifts(
                true,
                Some((2, 1, 1)),
                line2_units,
                t,
                style.font_size,
                1.0,
                true,
                false,
                0.016,
            );
        }
        let lifts: Vec<f32> = proof_eng.primary_lifts.iter().map(|s| s.value).collect();
        let frame = resolve_frame_ex(Some(&track), "Motion Parity", 2.20, true, false, false);
        let live_lifts = LiveWordLiftValues {
            primary: &lifts,
            secondary: &[],
            tertiary: &[],
            primary_word_time_sec: Some(last_tw),
            secondary_word_time_sec: None,
            tertiary_word_time_sec: None,
        };
        renderer
            .render_with_motion(
                &OverlayRenderInput {
                    width_px: 960,
                    height_px: 190,
                    scale: 1.0,
                    style,
                    fonts: &fonts,
                    frame,
                    track: Some(&track),
                    hover_t: 0.0,
                    unlock_reveal_t: 0.0,
                    unlock_hover_t: 0.0,
                    button_hover_t: [0.0; 9],
                    pressed_button: None,
                    playing: true,
                    volume: 0.72,
                },
                None,
                Some(&live_lifts),
            )
            .expect("render_with_motion");
        let (pw, ph, px) = renderer.read_pixels().expect("read_pixels");
        let ink = px.chunks_exact(4).filter(|p| p[3] > 80).count();
        assert!(ink > 600, "render_with_motion must produce visible glyphs, got {ink}");
        if let Some(dir) = std::env::var_os("AMLIGHT_DESKTOP_LYRICS_PROOF_DIR").map(std::path::PathBuf::from) {
            let _ = std::fs::create_dir_all(&dir);
            write_png(
                &dir.join("desktop_lyrics_motion_parity_dark.png"),
                pw,
                ph,
                &composite(&px, [18, 18, 22]),
            );
            write_png(
                &dir.join("desktop_lyrics_motion_parity_light.png"),
                pw,
                ph,
                &composite(&px, [242, 242, 247]),
            );
        }
        assert_eq!(renderer.end_draw_errors(), 0);
        drop(renderer);
        if com_ok {
            unsafe { CoUninitialize(); }
        }
    }

    #[test]
    fn desktop_lyrics_respects_show_romaji_flag_across_modes() {
        let track = DesktopLyricsTrack {
            has_duet: true,
            lines: vec![
                DesktopLyricLine {
                    start_sec: 1.0,
                    end_sec: 5.0,
                    text: "夜に駆ける".to_string(),
                    language: None,
                    language_spans: Vec::new(),
                    translation_language: None,
                    translation: Some("奔向夜晚".to_string()),
                    romaji: Some("yo ru ni ka ke ru".to_string()),
                    words: Vec::new(),
                    word_units: Vec::new(),
                    char_units: Vec::new(),
                    bg_text: None,
                    bg_words: Vec::new(),
                    bg_word_units: Vec::new(),
                    bg_char_units: Vec::new(),
                    bg_start_sec: 1.0,
                    bg_end_sec: 5.0,
                    is_duet_secondary: false,
                    is_rtl: false,
                },
                DesktopLyricLine {
                    start_sec: 3.0,
                    end_sec: 6.0,
                    text: "騒がしい".to_string(),
                    language: None,
                    language_spans: Vec::new(),
                    translation_language: None,
                    translation: None,
                    romaji: Some("sa wa ga shii".to_string()),
                    words: Vec::new(),
                    word_units: Vec::new(),
                    char_units: Vec::new(),
                    bg_text: None,
                    bg_words: Vec::new(),
                    bg_word_units: Vec::new(),
                    bg_char_units: Vec::new(),
                    bg_start_sec: 3.0,
                    bg_end_sec: 6.0,
                    is_duet_secondary: true,
                    is_rtl: false,
                },
                DesktopLyricLine {
                    start_sec: 8.0,
                    end_sec: 12.0,
                    text: "光の中".to_string(),
                    language: None,
                    language_spans: Vec::new(),
                    translation_language: None,
                    translation: Some("光芒之中".to_string()),
                    romaji: Some("hi ka ri no na ka".to_string()),
                    words: Vec::new(),
                    word_units: Vec::new(),
                    char_units: Vec::new(),
                    bg_text: Some("oh oh".to_string()),
                    bg_words: Vec::new(),
                    bg_word_units: Vec::new(),
                    bg_char_units: Vec::new(),
                    bg_start_sec: 8.5,
                    bg_end_sec: 11.5,
                    is_duet_secondary: false,
                    is_rtl: false,
                },
            ],
        };

        // Normal line
        let shown = resolve_frame_with_romaji_ex(Some(&track), "T - A", 1.5, true, true, false, true);
        let hidden = resolve_frame_with_romaji_ex(Some(&track), "T - A", 1.5, true, false, false, true);
        assert_eq!(shown.romaji, Some("yo ru ni ka ke ru"));
        assert_eq!(hidden.romaji, None);

        // Overlapping duet line
        let duet_shown = resolve_frame_with_romaji_ex(Some(&track), "T - A", 3.5, true, true, false, true);
        let duet_hidden = resolve_frame_with_romaji_ex(Some(&track), "T - A", 3.5, true, false, false, true);
        assert_eq!(duet_shown.secondary_kind, SecondaryKind::DuetVocal);
        assert_eq!(duet_shown.romaji, Some("yo ru ni ka ke ru"));
        assert_eq!(duet_hidden.romaji, None);

        // Background-vocal line
        let bg_shown = resolve_frame_with_romaji_ex(Some(&track), "T - A", 9.0, true, true, false, true);
        let bg_hidden = resolve_frame_with_romaji_ex(Some(&track), "T - A", 9.0, true, false, false, true);
        assert_eq!(bg_shown.secondary_kind, SecondaryKind::BackgroundVocal);
        assert_eq!(bg_shown.romaji, Some("hi ka ri no na ka"));
        assert_eq!(bg_hidden.romaji, None);

        // Spacing shrinks when romaji is hidden
        assert!(second_row_distance(32.0, false) < second_row_distance(32.0, true));
    }
}
