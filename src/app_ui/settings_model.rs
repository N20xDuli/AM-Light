use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
pub enum BiliUiMode {
    #[default]
    Video,
    Music,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum FpsCap {
    Hz60,
    Hz72,
    Adaptive60_72,
    VSync,
    Custom,
}

impl<'de> Deserialize<'de> for FpsCap {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let s = String::deserialize(deserializer)?;
        Ok(match s.as_str() {
            "Hz60" => Self::Hz60,
            "Hz72" => Self::Hz72,
            "Adaptive60_72" => Self::Adaptive60_72,
            "VSync" => Self::VSync,
            "Custom" | "Hz90" | "Hz120" | "Hz144" | "Hz240" => Self::Custom,
            _ => Self::VSync,
        })
    }
}

/// Resolves adaptive `[60/72]` target frame rate from the active monitor's refresh rate:
/// exact multiples/near-multiples of 72 Hz (`72, 143, 144, 288, 360`) pick `72 Hz`;
/// exact multiples/near-multiples of 60 Hz (`60, 120, 180, 239, 240`) pick `60 Hz`.
#[inline]
pub fn resolve_adaptive_60_72_hz(monitor_hz: u32) -> u32 {
    if monitor_hz < 70 {
        return 60;
    }
    let div60 = monitor_hz % 60 == 0;
    let div72 = monitor_hz % 72 == 0;
    if div72 && !div60 {
        return 72;
    }
    if div60 && !div72 {
        return 60;
    }
    if div72 && div60 {
        return 72;
    }
    for k in 1..=8u32 {
        let d72 = monitor_hz.abs_diff(72 * k);
        let d60 = monitor_hz.abs_diff(60 * k);
        if d72 <= 2 && d72 < d60 {
            return 72;
        }
        if d60 <= 2 && d60 <= d72 {
            return 60;
        }
    }
    let f = monitor_hz as f32;
    let err60 = (f / 60.0 - (f / 60.0).round()).abs();
    let err72 = (f / 72.0 - (f / 72.0).round()).abs();
    if err72 < err60 { 72 } else { 60 }
}

/// Computes `(dxgi_sync_interval, resolved_hz, software_interval_ns)` for a given `FpsCap`,
/// monitor refresh rate, and custom FPS value.
#[inline]
pub fn resolve_cap_sync_and_hz(
    cap: FpsCap,
    monitor_hz: u32,
    custom_fps: u32,
) -> (u32, u32, Option<u64>) {
    let mon = monitor_hz.clamp(30, 500);
    let cust = custom_fps.clamp(30, 360);
    if cap == FpsCap::VSync {
        return (1, mon, None);
    }
    let hz = match cap {
        FpsCap::Hz60 => 60,
        FpsCap::Hz72 => 72,
        FpsCap::Adaptive60_72 => resolve_adaptive_60_72_hz(mon),
        FpsCap::Custom => cust,
        FpsCap::VSync => mon,
    };
    if let Some(k) = (1..=4u32).find(|&k| mon.abs_diff(hz * k) <= 2) {
        (k, hz, Some(1_000_000_000u64 / (hz as u64)))
    } else {
        (
            0,
            hz,
            Some((1_000_000_000u64 / (hz as u64)).saturating_sub(150_000)),
        )
    }
}

impl FpsCap {
    pub const ALL: [FpsCap; 5] = [
        FpsCap::Hz60,
        FpsCap::Hz72,
        FpsCap::Adaptive60_72,
        FpsCap::VSync,
        FpsCap::Custom,
    ];

    pub fn label(self) -> &'static str {
        match self {
            FpsCap::Hz60 => "60",
            FpsCap::Hz72 => "72",
            FpsCap::Adaptive60_72 => "自适应 [60/72]",
            FpsCap::VSync => "垂直同步",
            FpsCap::Custom => "自定义",
        }
    }

    pub fn target_interval_ns(self) -> Option<u64> {
        match self {
            FpsCap::Hz60 => Some(16_400_000), // slightly under 16.66ms to guarantee >=60Hz!
            FpsCap::Hz72 => Some(13_750_000),
            FpsCap::Adaptive60_72 => Some(16_400_000),
            FpsCap::VSync => None,
            FpsCap::Custom => Some(8_280_000),
        }
    }
}

pub(in crate::app_ui) fn default_true() -> bool {
    true
}

pub(in crate::app_ui) fn default_false() -> bool {
    false
}

pub(in crate::app_ui) fn default_download_netease_quality() -> NetEaseQuality {
    NetEaseQuality::Lossless
}

pub(in crate::app_ui) fn default_download_qq_quality() -> QQQuality {
    QQQuality::Flac
}

pub(in crate::app_ui) fn default_download_kugou_quality() -> KuGouQuality {
    KuGouQuality::Flac
}

pub(in crate::app_ui) fn default_download_bili_quality() -> BilibiliQuality {
    BilibiliQuality::HiResFlac
}

pub(in crate::app_ui) fn default_download_custom_source_quality() -> String {
    "flac".to_string()
}

pub(in crate::app_ui) fn default_custom_source_quality() -> String {
    "320k".to_string()
}

pub(in crate::app_ui) fn default_local_music_sort_mode() -> LocalMusicSortMode {
    LocalMusicSortMode::TitleAsc
}

/// Video viewport aspect ratio preference modeled after Bilibili's web player settings.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum BiliVideoAspectMode {
    #[default]
    Default,
    Fill,
    Ratio16x9,
    Ratio4x3,
}

impl BiliVideoAspectMode {
    pub const ALL: [Self; 4] = [Self::Default, Self::Fill, Self::Ratio16x9, Self::Ratio4x3];

    pub fn label(self) -> &'static str {
        match self {
            Self::Default => "默认",
            Self::Fill => "铺满",
            Self::Ratio16x9 => "16:9",
            Self::Ratio4x3 => "4:3",
        }
    }
}

pub(in crate::app_ui) fn default_bili_video_max_height() -> u32 {
    1080
}

pub(in crate::app_ui) fn default_bili_danmaku_opacity() -> f32 {
    0.92
}

pub(in crate::app_ui) fn default_bili_danmaku_font_scale() -> f32 {
    1.0
}

pub(in crate::app_ui) fn default_bili_danmaku_area() -> f32 {
    0.68
}

pub(in crate::app_ui) fn default_bili_danmaku_speed() -> f32 {
    1.0
}

pub(in crate::app_ui) fn default_bili_danmaku_max_visible() -> usize {
    48
}

pub(in crate::app_ui) fn default_custom_fps() -> u32 {
    120
}

pub(in crate::app_ui) fn default_companion_port() -> u16 {
    crate::plugins::companion_gateway::DEFAULT_COMPANION_PORT
}

pub(in crate::app_ui) fn default_vsync_cap() -> FpsCap {
    FpsCap::VSync
}

pub(in crate::app_ui) fn default_playback_volume() -> f64 {
    0.75
}

pub(in crate::app_ui) fn default_liquid_glass_refraction() -> f32 {
    1.0
}

pub(in crate::app_ui) fn default_liquid_glass_dispersion() -> f32 {
    0.0
}

pub(in crate::app_ui) fn default_liquid_glass_opacity() -> f32 {
    crate::liquid_glass_gpu::DEFAULT_LIQUID_GLASS_OPACITY
}

pub(in crate::app_ui) fn clamp_liquid_glass_opacity(v: f32) -> f32 {
    if v.is_finite() {
        v.clamp(
            crate::liquid_glass_gpu::MIN_LIQUID_GLASS_OPACITY,
            crate::liquid_glass_gpu::MAX_LIQUID_GLASS_OPACITY,
        )
    } else {
        default_liquid_glass_opacity()
    }
}

pub(in crate::app_ui) fn default_liquid_glass_blur() -> f32 {
    crate::liquid_glass_gpu::DEFAULT_LIQUID_GLASS_BLUR
}

pub(in crate::app_ui) fn clamp_liquid_glass_blur(v: f32) -> f32 {
    if v.is_finite() {
        v.clamp(
            crate::liquid_glass_gpu::MIN_LIQUID_GLASS_BLUR,
            crate::liquid_glass_gpu::MAX_LIQUID_GLASS_BLUR,
        )
    } else {
        default_liquid_glass_blur()
    }
}

pub(in crate::app_ui) fn default_liquid_glass_scatter() -> bool {
    crate::liquid_glass_gpu::DEFAULT_LIQUID_GLASS_SCATTER
}

pub(in crate::app_ui) fn default_liquid_glass_tint_alpha() -> f32 {
    GlassUserTint::DEFAULT_ALPHA
}

pub(in crate::app_ui) fn default_animation_speed() -> f32 {
    1.0
}

pub(in crate::app_ui) fn clamp_animation_speed(v: f32) -> f32 {
    if v.is_finite() {
        v.clamp(0.5, 2.0)
    } else {
        1.0
    }
}

pub(in crate::app_ui) fn default_frosted_glass_opacity() -> f32 {
    d2d_renderer::DEFAULT_FROSTED_GLASS_OPACITY
}

pub(in crate::app_ui) fn clamp_frosted_glass_opacity(v: f32) -> f32 {
    if v.is_finite() {
        v.clamp(
            d2d_renderer::MIN_FROSTED_GLASS_OPACITY,
            d2d_renderer::MAX_FROSTED_GLASS_OPACITY,
        )
    } else {
        default_frosted_glass_opacity()
    }
}

pub(in crate::app_ui) fn default_frosted_glass_resolution() -> f32 {
    d2d_renderer::DEFAULT_FROSTED_GLASS_RESOLUTION
}

pub(in crate::app_ui) fn clamp_frosted_glass_resolution(v: f32) -> f32 {
    if v.is_finite() {
        v.clamp(
            d2d_renderer::MIN_FROSTED_GLASS_RESOLUTION,
            d2d_renderer::MAX_FROSTED_GLASS_RESOLUTION,
        )
    } else {
        default_frosted_glass_resolution()
    }
}

/// Curated accent presets (`全局主题色`): Apple system hues tuned to read on both canvases.
pub(in crate::app_ui) const ACCENT_SWATCHES: [([u8; 3], &str); 8] = [
    ([250, 45, 72], "Apple Red"),
    ([255, 149, 0], "Orange"),
    ([255, 204, 0], "Yellow"),
    ([52, 199, 89], "Green"),
    ([48, 176, 199], "Teal"),
    ([10, 132, 255], "Blue"),
    ([94, 92, 230], "Indigo"),
    ([191, 90, 242], "Purple"),
];

/// Curated Liquid Glass base tints (`液态玻璃底色`): soft hues that glaze without muddying covers.
pub(in crate::app_ui) const GLASS_TINT_SWATCHES: [([u8; 3], &str); 8] = [
    ([255, 255, 255], "Frost"),
    ([120, 170, 255], "Sky"),
    ([110, 220, 200], "Mint"),
    ([255, 196, 120], "Amber"),
    ([255, 150, 170], "Rose"),
    ([190, 150, 255], "Lavender"),
    ([150, 160, 175], "Slate"),
    ([24, 26, 32], "Smoke"),
];

pub(in crate::app_ui) const CANVAS_SWATCHES_DARK: [([u8; 3], &str); 8] = [
    ([16, 16, 19], "Obsidian"),
    ([4, 4, 6], "OLED"),
    ([10, 18, 32], "Ocean"),
    ([10, 22, 18], "Forest"),
    ([26, 21, 17], "Espresso"),
    ([18, 13, 30], "Twilight"),
    ([24, 15, 22], "Plum"),
    ([20, 24, 28], "Graphite"),
];

pub(in crate::app_ui) const CANVAS_SWATCHES_LIGHT: [([u8; 3], &str); 8] = [
    ([247, 249, 252], "Porcelain"),
    ([238, 245, 254], "Sky Mist"),
    ([239, 247, 243], "Sage"),
    ([250, 244, 236], "Apricot"),
    ([245, 241, 254], "Lilac"),
    ([252, 242, 245], "Blush"),
    ([242, 244, 248], "Cool Gray"),
    ([255, 255, 255], "Pure White"),
];

pub(in crate::app_ui) const SURFACE_SWATCHES_DARK: [([u8; 3], &str); 8] = [
    ([26, 26, 31], "Default"),
    ([16, 16, 20], "Pitch"),
    ([18, 30, 50], "Navy"),
    ([18, 34, 28], "Pine"),
    ([39, 32, 26], "Walnut"),
    ([30, 22, 48], "Indigo"),
    ([36, 24, 34], "Mauve"),
    ([32, 36, 44], "Slate"),
];

pub(in crate::app_ui) const SURFACE_SWATCHES_LIGHT: [([u8; 3], &str); 8] = [
    ([255, 255, 255], "Pure White"),
    ([252, 254, 255], "Ice"),
    ([252, 255, 253], "Mint White"),
    ([255, 252, 247], "Cream"),
    ([254, 252, 255], "Pearl"),
    ([250, 251, 253], "Cloud"),
    ([244, 246, 250], "Soft Slate"),
    ([247, 243, 238], "Sand"),
];

pub(in crate::app_ui) const TEXT_SWATCHES_DARK: [([u8; 3], &str); 8] = [
    ([245, 245, 247], "Apple White"),
    ([255, 255, 255], "Pure White"),
    ([236, 244, 255], "Ice Blue"),
    ([234, 248, 242], "Mint"),
    ([250, 243, 234], "Warm Cream"),
    ([244, 238, 255], "Soft Lilac"),
    ([252, 236, 242], "Rose Mist"),
    ([226, 232, 240], "Silver"),
];

pub(in crate::app_ui) const TEXT_SWATCHES_LIGHT: [([u8; 3], &str); 8] = [
    ([29, 29, 31], "Apple Ink"),
    ([15, 23, 42], "Slate Ink"),
    ([15, 28, 48], "Navy Ink"),
    ([18, 36, 28], "Forest Ink"),
    ([46, 34, 24], "Cocoa Ink"),
    ([32, 22, 52], "Violet Ink"),
    ([56, 24, 36], "Burgundy"),
    ([10, 10, 12], "Carbon"),
];

/// Curated sung highlight presets (`已唱歌词颜色`) for floating desktop lyrics.
pub(in crate::app_ui) const DESKTOP_LYRICS_SUNG_SWATCHES: [([u8; 3], &str); 8] = [
    ([250, 45, 72], "Apple Red"),
    ([255, 159, 10], "Amber"),
    ([48, 209, 88], "Mint"),
    ([50, 215, 255], "Cyan"),
    ([10, 132, 255], "Blue"),
    ([191, 90, 242], "Orchid"),
    ([255, 105, 145], "Sakura"),
    ([255, 255, 255], "White"),
];

/// Curated unsung base presets (`未唱歌词颜色`) tuned for legibility on dark and light desktops.
pub(in crate::app_ui) const DESKTOP_LYRICS_UNSUNG_SWATCHES: [([u8; 3], &str); 8] = [
    ([245, 245, 250], "Crisp White"),
    ([210, 214, 224], "Silver"),
    ([255, 244, 224], "Warm Cream"),
    ([214, 236, 255], "Ice Blue"),
    ([255, 222, 232], "Blush"),
    ([216, 248, 232], "Mint Mist"),
    ([232, 222, 255], "Lavender"),
    ([255, 232, 184], "Champagne"),
];

pub(in crate::app_ui) fn default_custom_bg_color() -> [u8; 3] {
    [28, 74, 142]
}

pub(in crate::app_ui) fn default_custom_bg_gradient_end_color() -> [u8; 3] {
    crate::custom_bg::DEFAULT_SOLID_GRADIENT_END_RGB
}

pub(in crate::app_ui) fn default_custom_bg_gradient_angle_deg() -> f32 {
    crate::custom_bg::DEFAULT_SOLID_GRADIENT_ANGLE_DEG
}

pub(in crate::app_ui) fn default_custom_bg_dim() -> f32 {
    0.36
}

pub(in crate::app_ui) fn default_custom_bg_blur() -> f32 {
    0.0
}

pub(in crate::app_ui) fn default_custom_bg_scale() -> f32 {
    1.0
}

pub(in crate::app_ui) fn default_tagged_emphasis_fx() -> LyricsEmphasisEffectConfig {
    LyricsEmphasisEffectConfig::all_on()
}

pub(in crate::app_ui) fn default_auto_emphasis_fx() -> LyricsEmphasisEffectConfig {
    LyricsEmphasisEffectConfig::glow_only()
}

pub(in crate::app_ui) fn default_am_exclusive_hardware_buffer_ms() -> u32 {
    crate::am_exclusive::DEFAULT_HARDWARE_BUFFER_MS
}

pub(in crate::app_ui) fn default_desktop_lyrics_font_size() -> f32 {
    crate::desktop_lyrics::FONT_SIZE_DEFAULT
}

pub(in crate::app_ui) fn default_desktop_lyrics_opacity() -> f32 {
    crate::desktop_lyrics::OPACITY_DEFAULT
}

pub(in crate::app_ui) fn default_desktop_lyrics_glow_intensity() -> f32 {
    crate::desktop_lyrics::GLOW_INTENSITY_DEFAULT
}

pub(in crate::app_ui) fn default_desktop_lyrics_font_weight() -> u16 {
    crate::desktop_lyrics::FONT_WEIGHT_DEFAULT
}

pub(in crate::app_ui) fn default_lyrics_blossom_lift_level() -> u8 {
    crate::lyrics_blossom::BLOSSOM_LIFT_LEVEL_DEFAULT
}

pub(in crate::app_ui) fn default_lyrics_blossom_glow_boost() -> f32 {
    crate::lyrics_blossom::BLOSSOM_GLOW_BOOST_DEFAULT
}

/// Modifier bitflags matching Win32 `RegisterHotKey` (`MOD_ALT`, `MOD_CONTROL`, `MOD_SHIFT`, `MOD_WIN`).
pub const HOTKEY_MOD_ALT: u32 = 0x0001;
pub const HOTKEY_MOD_CONTROL: u32 = 0x0002;
pub const HOTKEY_MOD_SHIFT: u32 = 0x0004;
pub const HOTKEY_MOD_WIN: u32 = 0x0008;

/// Target action slot for system-wide Win32 global hotkeys (`WM_HOTKEY` / `WH_KEYBOARD_LL`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum GlobalHotkeySlot {
    PlayPause,
    NextTrack,
    PrevTrack,
    RestartTrack,
    VolumeUp,
    VolumeDown,
    ToggleMute,
    LikeCurrentTrack,
    ToggleWindow,
    ToggleDesktopLyrics,
    ToggleDesktopLyricsLock,
    ToggleMinimalMode,
    ToggleLyricsOverlay,
}

const _: () = assert!(GlobalHotkeySlot::COUNT == crate::win_compat::GLOBAL_HOTKEY_SLOT_COUNT);

impl GlobalHotkeySlot {
    pub const COUNT: usize = 13;
    pub const ALL: [Self; Self::COUNT] = [
        Self::PlayPause,
        Self::NextTrack,
        Self::PrevTrack,
        Self::RestartTrack,
        Self::VolumeUp,
        Self::VolumeDown,
        Self::ToggleMute,
        Self::LikeCurrentTrack,
        Self::ToggleWindow,
        Self::ToggleDesktopLyrics,
        Self::ToggleDesktopLyricsLock,
        Self::ToggleMinimalMode,
        Self::ToggleLyricsOverlay,
    ];

    #[inline]
    pub const fn win32_id(self) -> i32 {
        match self {
            Self::PlayPause => 1001,
            Self::NextTrack => 1002,
            Self::PrevTrack => 1003,
            Self::RestartTrack => 1004,
            Self::VolumeUp => 1005,
            Self::VolumeDown => 1006,
            Self::ToggleMute => 1007,
            Self::LikeCurrentTrack => 1008,
            Self::ToggleWindow => 1009,
            Self::ToggleDesktopLyrics => 1010,
            Self::ToggleDesktopLyricsLock => 1011,
            Self::ToggleMinimalMode => 1012,
            Self::ToggleLyricsOverlay => 1013,
        }
    }

    #[inline]
    pub const fn from_win32_id(id: i32) -> Option<Self> {
        match id {
            1001 => Some(Self::PlayPause),
            1002 => Some(Self::NextTrack),
            1003 => Some(Self::PrevTrack),
            1004 => Some(Self::RestartTrack),
            1005 => Some(Self::VolumeUp),
            1006 => Some(Self::VolumeDown),
            1007 => Some(Self::ToggleMute),
            1008 => Some(Self::LikeCurrentTrack),
            1009 => Some(Self::ToggleWindow),
            1010 => Some(Self::ToggleDesktopLyrics),
            1011 => Some(Self::ToggleDesktopLyricsLock),
            1012 => Some(Self::ToggleMinimalMode),
            1013 => Some(Self::ToggleLyricsOverlay),
            _ => None,
        }
    }

    #[inline]
    pub const fn index(self) -> usize {
        match self {
            Self::PlayPause => 0,
            Self::NextTrack => 1,
            Self::PrevTrack => 2,
            Self::RestartTrack => 3,
            Self::VolumeUp => 4,
            Self::VolumeDown => 5,
            Self::ToggleMute => 6,
            Self::LikeCurrentTrack => 7,
            Self::ToggleWindow => 8,
            Self::ToggleDesktopLyrics => 9,
            Self::ToggleDesktopLyricsLock => 10,
            Self::ToggleMinimalMode => 11,
            Self::ToggleLyricsOverlay => 12,
        }
    }

    #[inline]
    pub const fn label(self) -> &'static str {
        match self {
            Self::PlayPause => "播放 / 暂停",
            Self::NextTrack => "下一首",
            Self::PrevTrack => "上一首",
            Self::RestartTrack => "再听一遍",
            Self::VolumeUp => "音量 +",
            Self::VolumeDown => "音量 -",
            Self::ToggleMute => "静音/取消静音",
            Self::LikeCurrentTrack => "喜欢当前歌曲",
            Self::ToggleWindow => "显示/隐藏窗口",
            Self::ToggleDesktopLyrics => "桌面歌词 开/关",
            Self::ToggleDesktopLyricsLock => "桌面歌词 锁定/解锁",
            Self::ToggleMinimalMode => "迷你窗口 开/关",
            Self::ToggleLyricsOverlay => "歌词页 开/关",
        }
    }

    /// Compact keycap annotation displayed inside the Visual Keyboard Editor.
    #[inline]
    pub const fn short_label(self) -> &'static str {
        match self {
            Self::PlayPause => "播放",
            Self::NextTrack => "下一首",
            Self::PrevTrack => "上一首",
            Self::RestartTrack => "重播",
            Self::VolumeUp => "音量+",
            Self::VolumeDown => "音量-",
            Self::ToggleMute => "静音",
            Self::LikeCurrentTrack => "喜欢",
            Self::ToggleWindow => "窗口",
            Self::ToggleDesktopLyrics => "歌词",
            Self::ToggleDesktopLyricsLock => "锁词",
            Self::ToggleMinimalMode => "迷你",
            Self::ToggleLyricsOverlay => "全屏词",
        }
    }

    #[inline]
    pub const fn default_binding(self) -> GlobalHotkeyBinding {
        match self {
            Self::PlayPause => GlobalHotkeyBinding::default_play_pause(),
            Self::NextTrack => GlobalHotkeyBinding::default_next_track(),
            Self::PrevTrack => GlobalHotkeyBinding::default_prev_track(),
            Self::RestartTrack => GlobalHotkeyBinding::unbound(),
            Self::VolumeUp => GlobalHotkeyBinding::default_volume_up(),
            Self::VolumeDown => GlobalHotkeyBinding::default_volume_down(),
            Self::ToggleMute => GlobalHotkeyBinding::default_toggle_mute(),
            Self::LikeCurrentTrack => GlobalHotkeyBinding::default_like_track(),
            Self::ToggleWindow => GlobalHotkeyBinding::default_toggle_window(),
            Self::ToggleDesktopLyrics => GlobalHotkeyBinding::default_toggle_desktop_lyrics(),
            Self::ToggleDesktopLyricsLock => GlobalHotkeyBinding::default_toggle_desktop_lyrics_lock(),
            Self::ToggleMinimalMode => GlobalHotkeyBinding::unbound(),
            Self::ToggleLyricsOverlay => GlobalHotkeyBinding::unbound(),
        }
    }
}

/// Customizable Win32 system-wide hotkey binding (`vk == 0` disables that single slot).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
pub struct GlobalHotkeyBinding {
    /// Bitmask of `HOTKEY_MOD_ALT | HOTKEY_MOD_CONTROL | HOTKEY_MOD_SHIFT | HOTKEY_MOD_WIN`.
    pub modifiers: u32,
    /// Win32 Virtual-Key code (`VK_*`), or `0` when unbound.
    pub vk: u16,
}

impl GlobalHotkeyBinding {
    #[inline]
    pub const fn new(modifiers: u32, vk: u16) -> Self {
        Self {
            modifiers: modifiers
                & (HOTKEY_MOD_ALT | HOTKEY_MOD_CONTROL | HOTKEY_MOD_SHIFT | HOTKEY_MOD_WIN),
            vk,
        }
    }

    #[inline]
    pub const fn unbound() -> Self {
        Self {
            modifiers: 0,
            vk: 0,
        }
    }

    #[inline]
    pub const fn default_play_pause() -> Self {
        Self::new(HOTKEY_MOD_CONTROL | HOTKEY_MOD_ALT, b'P' as u16)
    }

    #[inline]
    pub const fn default_next_track() -> Self {
        // VK_RIGHT = 0x27
        Self::new(HOTKEY_MOD_CONTROL | HOTKEY_MOD_ALT, 0x27)
    }

    #[inline]
    pub const fn default_prev_track() -> Self {
        // VK_LEFT = 0x25
        Self::new(HOTKEY_MOD_CONTROL | HOTKEY_MOD_ALT, 0x25)
    }

    #[inline]
    pub const fn default_volume_up() -> Self {
        // VK_UP = 0x26
        Self::new(HOTKEY_MOD_CONTROL | HOTKEY_MOD_ALT, 0x26)
    }

    #[inline]
    pub const fn default_volume_down() -> Self {
        // VK_DOWN = 0x28
        Self::new(HOTKEY_MOD_CONTROL | HOTKEY_MOD_ALT, 0x28)
    }

    #[inline]
    pub const fn default_toggle_mute() -> Self {
        Self::new(HOTKEY_MOD_CONTROL | HOTKEY_MOD_ALT | HOTKEY_MOD_SHIFT, b'M' as u16)
    }

    #[inline]
    pub const fn default_like_track() -> Self {
        Self::new(HOTKEY_MOD_CONTROL | HOTKEY_MOD_ALT, b'V' as u16)
    }

    #[inline]
    pub const fn default_toggle_window() -> Self {
        Self::new(HOTKEY_MOD_CONTROL | HOTKEY_MOD_ALT, b'M' as u16)
    }

    #[inline]
    pub const fn default_toggle_desktop_lyrics() -> Self {
        Self::new(HOTKEY_MOD_CONTROL | HOTKEY_MOD_ALT, b'D' as u16)
    }

    #[inline]
    pub const fn default_toggle_desktop_lyrics_lock() -> Self {
        Self::new(HOTKEY_MOD_CONTROL | HOTKEY_MOD_ALT | HOTKEY_MOD_SHIFT, b'K' as u16)
    }

    #[inline]
    pub const fn is_bound(self) -> bool {
        self.vk != 0
    }

    #[inline]
    pub const fn is_modifier_vk(vk: u16) -> bool {
        matches!(
            vk,
            0x10..=0x12 // VK_SHIFT, VK_CONTROL, VK_MENU
                | 0x14 // VK_CAPITAL
                | 0x5B..=0x5C // VK_LWIN, VK_RWIN
                | 0xA0..=0xA5 // VK_LSHIFT..VK_RMENU
        )
    }

    /// Returns `true` if `(modifiers, vk)` is a safe global hotkey combination (requires at least
    /// one modifier key unless `vk` is a function key `F1..=F24` or dedicated media key).
    pub const fn is_valid_capture(modifiers: u32, vk: u16) -> bool {
        let m = modifiers
            & (HOTKEY_MOD_ALT | HOTKEY_MOD_CONTROL | HOTKEY_MOD_SHIFT | HOTKEY_MOD_WIN);
        if vk == 0 || Self::is_modifier_vk(vk) || vk == 0x1B {
            return false;
        }
        let allow_bare = (vk >= 0x70 && vk <= 0x87) || (vk >= 0xAD && vk <= 0xB3);
        m != 0 || allow_bare
    }

    pub const fn from_capture(
        vk: u16,
        ctrl: bool,
        alt: bool,
        shift: bool,
        win: bool,
    ) -> Option<Self> {
        let mut mods = 0u32;
        if ctrl {
            mods |= HOTKEY_MOD_CONTROL;
        }
        if alt {
            mods |= HOTKEY_MOD_ALT;
        }
        if shift {
            mods |= HOTKEY_MOD_SHIFT;
        }
        if win {
            mods |= HOTKEY_MOD_WIN;
        }
        if Self::is_valid_capture(mods, vk) {
            Some(Self::new(mods, vk))
        } else {
            None
        }
    }

    pub fn vk_label(vk: u16) -> String {
        match vk {
            0 => String::new(),
            0x30..=0x39 | 0x41..=0x5A => ((vk as u8) as char).to_string(),
            0x60..=0x69 => format!("Num{}", vk - 0x60),
            0x70..=0x87 => format!("F{}", vk - 0x6F),
            0x20 => "Space".to_string(),
            0x21 => "PgUp".to_string(),
            0x22 => "PgDn".to_string(),
            0x23 => "End".to_string(),
            0x24 => "Home".to_string(),
            0x25 => "←".to_string(),
            0x26 => "↑".to_string(),
            0x27 => "→".to_string(),
            0x28 => "↓".to_string(),
            0x2D => "Ins".to_string(),
            0x2E => "Del".to_string(),
            0x0D => "Enter".to_string(),
            0x09 => "Tab".to_string(),
            0xAD => "Vol Mute".to_string(),
            0xAE => "Vol Down".to_string(),
            0xAF => "Vol Up".to_string(),
            0xB0 => "Media Next".to_string(),
            0xB1 => "Media Prev".to_string(),
            0xB2 => "Media Stop".to_string(),
            0xB3 => "Media Play".to_string(),
            0xBA => ";".to_string(),
            0xBB => "=".to_string(),
            0xBC => ",".to_string(),
            0xBD => "-".to_string(),
            0xBE => ".".to_string(),
            0xBF => "/".to_string(),
            0xC0 => "`".to_string(),
            0xDB => "[".to_string(),
            0xDC => "\\".to_string(),
            0xDD => "]".to_string(),
            0xDE => "'".to_string(),
            _ => format!("VK_{vk:02X}"),
        }
    }

    pub fn display_parts(self) -> Vec<String> {
        if self.vk == 0 {
            return Vec::new();
        }
        let mut parts: Vec<String> = Vec::with_capacity(5);
        if (self.modifiers & HOTKEY_MOD_CONTROL) != 0 {
            parts.push("Ctrl".to_string());
        }
        if (self.modifiers & HOTKEY_MOD_ALT) != 0 {
            parts.push("Alt".to_string());
        }
        if (self.modifiers & HOTKEY_MOD_SHIFT) != 0 {
            parts.push("Shift".to_string());
        }
        if (self.modifiers & HOTKEY_MOD_WIN) != 0 {
            parts.push("Win".to_string());
        }
        parts.push(Self::vk_label(self.vk));
        parts
    }

    pub fn display_label(self) -> String {
        let parts = self.display_parts();
        if parts.is_empty() {
            "未设置".to_string()
        } else {
            parts.join(" + ")
        }
    }
}

pub(in crate::app_ui) fn default_global_hotkey_play_pause() -> GlobalHotkeyBinding {
    GlobalHotkeyBinding::default_play_pause()
}

pub(in crate::app_ui) fn default_global_hotkey_next() -> GlobalHotkeyBinding {
    GlobalHotkeyBinding::default_next_track()
}

pub(in crate::app_ui) fn default_global_hotkey_prev() -> GlobalHotkeyBinding {
    GlobalHotkeyBinding::default_prev_track()
}

pub(in crate::app_ui) fn default_global_hotkey_volume_up() -> GlobalHotkeyBinding {
    GlobalHotkeyBinding::default_volume_up()
}

pub(in crate::app_ui) fn default_global_hotkey_volume_down() -> GlobalHotkeyBinding {
    GlobalHotkeyBinding::default_volume_down()
}

pub(in crate::app_ui) fn default_global_hotkey_toggle_mute() -> GlobalHotkeyBinding {
    GlobalHotkeyBinding::default_toggle_mute()
}

pub(in crate::app_ui) fn default_global_hotkey_like_track() -> GlobalHotkeyBinding {
    GlobalHotkeyBinding::default_like_track()
}

pub(in crate::app_ui) fn default_global_hotkey_toggle_window() -> GlobalHotkeyBinding {
    GlobalHotkeyBinding::default_toggle_window()
}

pub(in crate::app_ui) fn default_global_hotkey_toggle_desktop_lyrics() -> GlobalHotkeyBinding {
    GlobalHotkeyBinding::default_toggle_desktop_lyrics()
}

pub(in crate::app_ui) fn default_global_hotkey_toggle_desktop_lyrics_lock() -> GlobalHotkeyBinding {
    GlobalHotkeyBinding::default_toggle_desktop_lyrics_lock()
}

pub(in crate::app_ui) const CUSTOM_BG_SWATCHES: [([u8; 3], &str); 8] = [
    ([28, 74, 142], "深海蓝宝"),
    ([76, 48, 136], "星云靛紫"),
    ([128, 30, 62], "深红酒韵"),
    ([22, 102, 86], "松林苍翠"),
    ([22, 92, 122], "深海青岚"),
    ([126, 72, 34], "暖木焦糖"),
    ([104, 42, 92], "玫瑰梅紫"),
    ([54, 58, 68], "深空石墨"),
];

pub const TOP_BAR_GUARD_H: f32 = 58.0;
/// Down to here content that scrolls below the top controls fades out.
pub const SCROLL_EDGE_H: f32 = 80.0;
pub const MAIN_CONTENT_TOP_Y: f32 = 62.0;
pub const AM_LIBRARY_ARTISTS_PATH: &str =
    "v1/me/library/artists?limit=100&include=catalog&l=zh-Hans-CN";

pub(crate) fn is_artist_media_kind(kind: &str) -> bool {
    matches!(
        kind,
        "artists"
            | "artist"
            | "library-artists"
            | "ne-artist"
            | "qq-artist"
            | "kg-artist"
            | "local-artist"
            | "subsonic-artist"
            | "bili-up"
            | "sp-artist"
    )
}

pub(crate) fn is_exportable_playlist_kind(kind: &str) -> bool {
    kind.contains("playlist")
        || matches!(
            kind,
            "ne-daily"
                | "qq-liked"
                | "kg-rank"
                | "kg-daily"
                | "sp-liked"
                | "bili-fav"
                | "bili-season"
                | "bili-series"
                | "bili-channel"
                | "bili-toview"
                | "bili-hires"
                | "local-folder"
                | "webdav-folder"
        )
}

pub(crate) fn compute_cover_launch_radius(
    from_radius: f32,
    target_size: f32,
    is_artist: bool,
    ease: f32,
) -> f32 {
    let target_rad = if is_artist {
        target_size.max(0.0) * 0.5
    } else {
        14.0
    };
    from_radius + (target_rad - from_radius) * ease.clamp(0.0, 1.0)
}

/// Action taken when the user clicks the main window close (`×`) button or presses Alt+F4.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum CloseWindowAction {
    #[default]
    Ask,
    MinimizeToTray,
    Exit,
}

/// Clarity / compression policy for the Lyrics page static cover & `lyrics_cover` motion art slot.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum LyricsCoverClarityMode {
    #[default]
    Auto,
    Compressed,
    Uncompressed,
}

/// Returns `true` when the Lyrics page cover & `lyrics_cover` motion art should bypass standard
/// compression (1400px static hero decode / 1080p AVC motion tier).
pub fn should_disable_lyrics_cover_compression(
    mode: LyricsCoverClarityMode,
    phys_size: (u32, u32),
) -> bool {
    match mode {
        LyricsCoverClarityMode::Uncompressed => true,
        LyricsCoverClarityMode::Compressed => false,
        LyricsCoverClarityMode::Auto => phys_size.0 >= 2560 || phys_size.1 >= 1440,
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, remote = "Self")]
pub struct AppSettings {
    pub storefront: String,
    pub storefront_customized: bool,
    #[serde(default, skip_serializing)]
    pub user_token: String,
    pub token_cleared_by_user: bool,
    pub use_builtin_service: bool,
    #[serde(default = "default_true")]
    pub smtc_publish_enabled: bool,
    #[serde(default)]
    pub playback_backend: PlaybackBackend,
    #[serde(default = "default_true")]
    pub web_am_hide_window: bool,
    #[serde(default)]
    pub netease_cookie: String,
    #[serde(default)]
    pub netease_uid: u64,
    #[serde(default)]
    pub netease_nickname: String,
    #[serde(default)]
    pub netease_avatar_url: String,
    #[serde(default)]
    pub netease_vip_label: String,
    #[serde(default)]
    pub netease_vip_level: i64,
    #[serde(default)]
    pub netease_is_vip: bool,
    #[serde(default)]
    pub netease_quality: NetEaseQuality,
    #[serde(default = "default_true")]
    pub netease_scrobble: bool,
    #[serde(default)]
    pub qq_cookie: String,
    #[serde(default)]
    pub qq_uin: String,
    #[serde(default)]
    pub qq_nickname: String,
    #[serde(default)]
    pub qq_avatar_url: String,
    #[serde(default)]
    pub qq_quality: QQQuality,
    #[serde(default)]
    pub kugou_cookie: String,
    #[serde(default)]
    pub kugou_uid: u64,
    #[serde(default)]
    pub kugou_nickname: String,
    #[serde(default)]
    pub kugou_avatar_url: String,
    #[serde(default)]
    pub kugou_quality: KuGouQuality,
    #[serde(default)]
    pub kugou_dfid: String,
    #[serde(default)]
    pub kugou_mid: String,
    #[serde(default)]
    pub local_sources: Vec<LocalNasSource>,
    #[serde(default)]
    pub lyrics_library_dirs: Vec<String>,
    #[serde(default)]
    pub bili_cookie: String,
    #[serde(default)]
    pub bili_nickname: String,
    #[serde(default)]
    pub bili_avatar_url: String,
    #[serde(default)]
    pub bili_uid: u64,
    #[serde(default)]
    pub bili_quality: BilibiliQuality,
    #[serde(default)]
    pub bili_cdn_pref: BilibiliCdnPref,
    #[serde(default)]
    pub bili_prefer_dolby: bool,
    #[serde(default = "default_true")]
    pub bili_report_history: bool,
    #[serde(default = "default_true")]
    pub bili_video_hw_accel: bool,
    #[serde(default)]
    pub bili_video_codec_pref: crate::bilibili_api::BiliVideoCodecPref,
    #[serde(default = "default_bili_video_max_height")]
    pub bili_video_max_height: u32,
    #[serde(default)]
    pub bili_ui_mode: BiliUiMode,
    #[serde(default = "default_bili_danmaku_opacity")]
    pub bili_danmaku_opacity: f32,
    #[serde(default = "default_bili_danmaku_font_scale")]
    pub bili_danmaku_font_scale: f32,
    #[serde(default = "default_bili_danmaku_area")]
    pub bili_danmaku_area: f32,
    #[serde(default = "default_bili_danmaku_speed")]
    pub bili_danmaku_speed: f32,
    #[serde(default = "default_bili_danmaku_max_visible")]
    pub bili_danmaku_max_visible: usize,
    #[serde(default = "default_true")]
    pub bili_danmaku_show_scroll: bool,
    #[serde(default = "default_true")]
    pub bili_danmaku_show_top: bool,
    #[serde(default = "default_true")]
    pub bili_danmaku_show_bottom: bool,
    #[serde(default = "default_true")]
    pub bili_danmaku_show_color: bool,
    #[serde(default = "default_true")]
    pub bili_danmaku_show_advanced: bool,
    #[serde(default = "default_true")]
    pub bili_danmaku_prevent_overlap_hud: bool,
    #[serde(default)]
    pub bili_video_aspect_mode: BiliVideoAspectMode,
    /// When `false` (default), mouse wheel over a portrait Bilibili video switches prev/next video
    /// (TikTok/Douyin style). When `true`, mouse wheel adjusts playback volume instead.
    #[serde(default)]
    pub bili_portrait_scroll_volume: bool,
    /// Enable PiliPlus-style SponsorBlock (空降助手) segment markers & skip helpers on Bilibili videos.
    #[serde(default = "default_true")]
    pub bili_sponsorblock_enabled: bool,
    /// When `true`, automatically skips enabled SponsorBlock segments with an undo toast;
    /// when `false`, shows a manual skip prompt pill instead.
    #[serde(default = "default_true")]
    pub bili_sponsorblock_auto_skip: bool,
    #[serde(default = "default_true")]
    pub bili_sponsorblock_skip_sponsor: bool,
    #[serde(default = "default_true")]
    pub bili_sponsorblock_skip_selfpromo: bool,
    #[serde(default = "default_false")]
    pub bili_sponsorblock_skip_intro: bool,
    #[serde(default = "default_false")]
    pub bili_sponsorblock_skip_outro: bool,
    #[serde(default = "default_false")]
    pub bili_sponsorblock_skip_interaction: bool,
    /// Enable local keyword & `/regex/` Bilibili danmaku blocklist filtering.
    #[serde(default = "default_true")]
    pub bili_danmaku_blocklist_enabled: bool,
    /// Persisted danmaku blocklist rules (plain case-insensitive keywords or `/pattern/` regexes).
    #[serde(default)]
    pub bili_danmaku_blocklist: Vec<String>,
    #[serde(default)]
    pub spotify_token: String,
    #[serde(default)]
    pub spotify_user_id: String,
    #[serde(default)]
    pub spotify_display_name: String,
    #[serde(default)]
    pub spotify_avatar_url: String,
    #[serde(default)]
    pub spotify_is_premium: bool,
    #[serde(default)]
    pub spotify_quality: SpotifyQuality,
    pub viz_fps_cap: FpsCap,
    #[serde(default = "default_custom_fps")]
    pub viz_custom_fps: u32,
    #[serde(default = "default_vsync_cap")]
    pub lyrics_fps_cap: FpsCap,
    #[serde(default = "default_custom_fps")]
    pub lyrics_custom_fps: u32,
    #[serde(default)]
    pub lyrics_limit_unfocused_fps: bool,
    pub viz_default_style: VizStyle,
    pub sidebar_collapsed: bool,
    pub window_corner_radius: f32,
    #[serde(default = "default_animation_speed")]
    pub animation_speed: f32,
    #[serde(default = "default_true")]
    pub liquid_glass_enabled: bool,
    /// Unified 3-way visual surface material (`LiquidGlass` / `FrostedGlass` / `Solid`).
    /// Synchronized cleanly with legacy `liquid_glass_enabled` & `reduce_transparency`.
    #[serde(default)]
    pub ui_surface_style: UiSurfaceStyle,
    /// User-configurable frosted glass fill opacity (`0.15..=0.95`, default `0.62`).
    #[serde(default = "default_frosted_glass_opacity")]
    pub frosted_glass_opacity: f32,
    /// User-configurable frosted glass backdrop resolution scale (`0.25..=1.00`, default `0.50`).
    #[serde(default = "default_frosted_glass_resolution")]
    pub frosted_glass_resolution: f32,
    /// Single-layer frosted glass border tone in Dark Mode (`false` = black, `true` = light/white).
    #[serde(default)]
    pub frosted_glass_border_light_in_dark: bool,
    /// Single-layer frosted glass border tone in Light Mode (`false` = dark slate, `true` = light/white).
    #[serde(default)]
    pub frosted_glass_border_light_in_light: bool,
    #[serde(default)]
    pub liquid_glass_v2_migrated: bool,
    /// One-time migration resetting legacy non-zero chromatic dispersion to `0.0`.
    #[serde(default)]
    pub liquid_glass_dispersion_zero_migrated: bool,
    /// One-time migration ensuring existing upgrades do not auto-enable the lyrics audio quality badge
    /// unless the user explicitly turns it on afterwards.
    #[serde(default)]
    pub lyrics_quality_badge_default_off_migrated: bool,
    #[serde(default)]
    pub liquid_glass_style: LiquidGlassStyle,
    #[serde(default = "default_liquid_glass_refraction")]
    pub liquid_glass_refraction: f32,
    #[serde(default = "default_liquid_glass_dispersion")]
    pub liquid_glass_dispersion: f32,
    #[serde(default = "default_liquid_glass_opacity")]
    pub liquid_glass_opacity: f32,
    #[serde(default = "default_liquid_glass_blur")]
    pub liquid_glass_blur: f32,
    #[serde(default = "default_liquid_glass_scatter")]
    pub liquid_glass_scatter: bool,
    #[serde(default = "default_true")]
    pub page_cache_enabled: bool,
    #[serde(default = "default_true")]
    pub lyrics_left_enlarged: bool,
    #[serde(default)]
    pub lyrics_center_axis: bool,
    #[serde(default = "default_true")]
    pub lyrics_latin_by_word: bool,
    #[serde(default)]
    pub lyrics_non_emphasis_effect: NonEmphasisLyricsEffect,
    #[serde(default)]
    pub lyrics_auto_emphasis: bool,
    /// Independent visual effects for explicitly tagged lyrics emphasis (default: glow + scale + float).
    #[serde(default = "default_tagged_emphasis_fx")]
    pub lyrics_tagged_emphasis_fx: LyricsEmphasisEffectConfig,
    /// Independent visual effects for auto-detected sustained emphasis.
    /// Defaults to glow-only for fresh configs / `lyrics_auto_emphasis == false`; legacy
    /// `settings_v2.json` files with `lyrics_auto_emphasis == true` and no `lyrics_auto_emphasis_fx`
    /// key migrate to `all_on()` to preserve pre-split behavior.
    #[serde(default = "default_auto_emphasis_fx")]
    pub lyrics_auto_emphasis_fx: LyricsEmphasisEffectConfig,
    #[serde(default = "default_true")]
    pub lyrics_latin_long_word_float: bool,
    #[serde(default)]
    pub lyrics_latin_letter_spacing: LyricsLatinLetterSpacing,
    /// Lyrics time offsets the user set, by track key.
    #[serde(default)]
    pub lyrics_offsets: Vec<(String, f64)>,
    #[serde(default)]
    pub lyrics_lift_distance: LyricsLiftDistance,
    #[serde(default = "default_true")]
    pub lyrics_blossom_motion: bool,
    #[serde(default = "default_lyrics_blossom_lift_level")]
    pub lyrics_blossom_lift_level: u8,
    #[serde(default)]
    pub lyrics_blossom_emphasis_version: crate::lyrics_blossom::BlossomEmphasisVersion,
    #[serde(default = "default_lyrics_blossom_glow_boost")]
    pub lyrics_blossom_glow_boost: f32,
    #[serde(default)]
    pub lyrics_blossom_base_glow: bool,
    #[serde(default)]
    pub lyrics_blossom_echo_mode: crate::lyrics_blossom::BlossomEchoMode,
    /// Marks migration to New Lyrics default-on + echo off (false when loading pre-v2 JSON).
    #[serde(default)]
    pub lyrics_motion_v2_migrated: bool,
    #[serde(default = "default_true")]
    pub lyrics_frontier_wave: bool,
    #[serde(default = "default_true")]
    pub lyrics_cjk_wave_shear: bool,
    #[serde(default = "default_true")]
    pub lyrics_end_hold_glow: bool,
    #[serde(default)]
    pub lyrics_disable_blur: bool,
    #[serde(default)]
    pub lyrics_blur_downsample: bool,
    #[serde(default)]
    pub perf_policy: PerfPolicyConfig,
    #[serde(default = "default_true")]
    pub motion_artwork_enabled: bool,
    #[serde(default)]
    pub lyrics_cover_clarity: LyricsCoverClarityMode,
    #[serde(default = "default_true")]
    pub live_eq_icon_spectrum: bool,
    #[serde(default)]
    pub aggressive_memory_release: bool,
    #[serde(default)]
    pub perf_monitor_overlay_enabled: bool,
    pub reduce_motion: bool,
    /// `reduce_motion` is on only because animation effects are off in Windows. Never saved.
    #[serde(skip)]
    pub reduce_motion_from_windows: bool,
    /// The person wants animations here although they are off in Windows.
    #[serde(default)]
    pub animate_despite_windows: bool,
    pub reduce_transparency: bool,
    #[serde(default)]
    pub lyrics_backdrop_style: d2d_renderer::LyricsBackdropStyle,
    #[serde(default)]
    pub lyrics_backdrop: crate::lyrics_backdrop_gpu::LyricsBackdropConfig,
    /// Last non-lightweight backdrop style so toggling「轻量背景」off restores Blossom or Latent.
    #[serde(skip)]
    pub lyrics_backdrop_prev_rich_style: d2d_renderer::LyricsBackdropStyle,
    /// Master switch for antialiasing on the expanded Lyrics page (default `true`).
    #[serde(default = "default_true")]
    pub lyrics_antialiasing_enabled: bool,
    /// Performance tier for Lyrics page antialiasing (`Low` / `Balanced` / `High`).
    #[serde(default)]
    pub lyrics_antialiasing_mode: d2d_renderer::LyricsAntialiasingMode,
    /// 3-tier visual rendering optimization profile (`Lossless` / `Balanced` / `Eco`).
    /// Missing in legacy `settings_v2.json` files -> `VisualRenderTier::Eco`.
    #[serde(default)]
    pub visual_render_tier: d2d_renderer::VisualRenderTier,
    #[serde(default)]
    pub lyrics_immersive_mode: bool,
    /// Unified lyrics-page audio quality badge display & icon style configuration.
    #[serde(default)]
    pub lyrics_audio_quality_badge: d2d_renderer::AudioQualityBadgeConfig,
    #[serde(default = "default_true")]
    pub lyrics_auto_hide_trad_zh_translation: bool,
    #[serde(default = "default_true")]
    pub lyrics_show_translation: bool,
    #[serde(default = "default_true")]
    pub lyrics_show_romaji: bool,
    /// Readings above the kanji of Japanese lyrics.
    #[serde(default)]
    pub lyrics_show_furigana: bool,
    #[serde(default)]
    pub lyrics_font_style: d2d_renderer::LyricsFontStyle,
    #[serde(default)]
    pub lyrics_view_engine: crate::plugins::lyrics_canvas::LyricsViewEngine,
    #[serde(default)]
    pub language: AppLanguage,
    /// Application appearance mode (`Dark` / `Light` / `System`). Defaults to `Dark` for legacy compatibility.
    #[serde(default)]
    pub theme_mode: AppThemeMode,
    /// Custom global theme accent (`None` = Apple Red `#FA2D48`), kept synced with active palette.
    #[serde(default)]
    pub custom_accent_rgb: Option<[u8; 3]>,
    /// 4-slot customizable theme palette for Dark Mode (`accent`, `canvas`, `surface`, `text`).
    #[serde(default)]
    pub custom_theme_dark: CustomThemePalette,
    /// 4-slot customizable theme palette for Light Mode (`accent`, `canvas`, `surface`, `text`).
    #[serde(default)]
    pub custom_theme_light: CustomThemePalette,
    /// Custom Liquid Glass base tint (`None` = Auto neutral glass).
    #[serde(default)]
    pub liquid_glass_tint_rgb: Option<[u8; 3]>,
    /// Glaze opacity of `liquid_glass_tint_rgb` (`0.0..=0.55`, default `0.16`).
    #[serde(default = "default_liquid_glass_tint_alpha")]
    pub liquid_glass_tint_alpha: f32,
    #[serde(default = "default_playback_volume")]
    pub playback_volume: f64,
    /// Volume that ending the mute goes back to; 0 when not known.
    #[serde(default)]
    pub unmuted_volume: f64,
    /// Show elapsed / remaining timestamps on both ends of the bottom player bar progress line (default OFF).
    #[serde(default)]
    pub player_bar_show_progress_time: bool,
    /// Keep the bottom player bar volume slider expanded inline instead of a collapsed hover popover (default OFF).
    #[serde(default)]
    pub player_bar_volume_expanded: bool,
    /// Draw player-bar toggle icons with a white glow when on (default OFF).
    #[serde(default)]
    pub player_bar_toggle_glow: bool,
    /// Use Apple Music-style star icon instead of heart icon for likes across platforms (default OFF).
    #[serde(default)]
    pub use_star_like_icon: bool,
    /// Show the current track's album art in Windows taskbar and Alt+Tab thumbnails (default ON).
    #[serde(default = "default_true")]
    pub taskbar_album_art_preview: bool,
    /// Persisted sort mode for Local Music (defaults to alphabetical `TitleAsc`).
    #[serde(default = "default_local_music_sort_mode")]
    pub local_music_sort_mode: LocalMusicSortMode,
    /// Recent searches shown on the search page, newest first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub recent_searches: Vec<String>,
    pub hidden_sidebar_keys: Vec<String>,
    /// Sidebar sections the user has folded.
    #[serde(default)]
    pub sidebar_closed_sections: Vec<String>,
    #[serde(default = "default_true")]
    pub auto_check_updates: bool,
    #[serde(default)]
    pub update_channel: updater::UpdateChannel,
    #[serde(default)]
    pub playback_proxy_enabled: bool,
    #[serde(default)]
    pub playback_proxy_url: String,
    #[serde(default)]
    pub update_proxy_enabled: bool,
    #[serde(default)]
    pub update_proxy_url: String,
    #[serde(default)]
    pub auto_download_silent_install: bool,
    #[serde(default)]
    pub skipped_update_version: String,
    #[serde(default)]
    pub last_seen_version: String,
    /// When batch-importing a playlist into Apple Music, automatically download unmatched tracks
    /// from NetEase / QQ streams, decrypt `.ncm`, convert FLAC -> ALAC, and stage into AM Library.
    #[serde(default)]
    pub transfer_fallback_am_upload: bool,
    /// When copying a playlist into NetEase Music, automatically download unmatched tracks
    /// and upload them into the user's NetEase Music Cloud Disk.
    #[serde(default)]
    pub transfer_fallback_netease_cloud: bool,
    /// Action on clicking window `×` / `WM_CLOSE` (`Ask` opens first-run prompt modal).
    #[serde(default)]
    pub close_window_action: CloseWindowAction,
    /// Whether audio output dynamically follows Windows OS default render device.
    #[serde(default = "default_true")]
    pub follow_system_default_output: bool,
    /// Pinned WASAPI output device ID when `follow_system_default_output == false`.
    #[serde(default)]
    pub preferred_output_device_id: String,
    /// Last surfaced crash or hang diagnostic log mtime (Unix seconds) so startup banners fire once per incident.
    #[serde(default)]
    pub last_seen_diag_log_mtime: u64,
    /// Custom application canvas background mode (`Default` / `SolidColor` / `CustomMedia`).
    #[serde(default)]
    pub custom_bg_mode: CustomBgMode,
    /// Custom solid / gradient-start background RGB (`[r, g, b]`) used when `custom_bg_mode == SolidColor`.
    #[serde(default = "default_custom_bg_color")]
    pub custom_bg_color: [u8; 3],
    /// Enable angled linear gradient when `custom_bg_mode == SolidColor`.
    #[serde(default)]
    pub custom_bg_gradient_enabled: bool,
    /// Ending stop RGB (`[r, g, b]`) for linear gradient custom background.
    #[serde(default = "default_custom_bg_gradient_end_color")]
    pub custom_bg_gradient_end_color: [u8; 3],
    /// Optional middle stop RGB (`[r, g, b]`) at 50% along the linear gradient axis.
    #[serde(default)]
    pub custom_bg_gradient_mid_color: Option<[u8; 3]>,
    /// Linear gradient direction in degrees (`0.0..360.0`, default `135.0`).
    #[serde(default = "default_custom_bg_gradient_angle_deg")]
    pub custom_bg_gradient_angle_deg: f32,
    /// Local path to custom background image, vector SVG, animated GIF/WebP/SVG, or looping video.
    #[serde(default)]
    pub custom_bg_path: String,
    /// Custom background dimming scrim strength (`0.0..=0.85`) preserving foreground text readability.
    #[serde(default = "default_custom_bg_dim")]
    pub custom_bg_dim: f32,
    /// Custom background Gaussian softness blur radius (`0.0..=24.0` DIP).
    #[serde(default = "default_custom_bg_blur")]
    pub custom_bg_blur: f32,
    /// Keep original aspect ratio or stretch the custom background media to the window.
    #[serde(default)]
    pub custom_bg_fit_mode: crate::custom_bg::CustomBgFitMode,
    /// Custom background media uniform scale (`0.5..=3.0`, default `1.0`).
    #[serde(default = "default_custom_bg_scale")]
    pub custom_bg_scale: f32,
    /// Custom background horizontal offset as a fraction of window width (`-1.0..=1.0`).
    #[serde(default)]
    pub custom_bg_offset_x: f32,
    /// Custom background vertical offset as a fraction of window height (`-1.0..=1.0`).
    #[serde(default)]
    pub custom_bg_offset_y: f32,
    /// Sidebar backdrop transparency (`0.0..=1.0`, default opaque).
    #[serde(default)]
    pub sidebar_transparency: f32,
    /// Active Kiai / chorus detector scheme (`Neural` embedded model vs `Heuristic` baseline).
    #[serde(default)]
    pub kiai_detector_mode: crate::audio_viz::KiaiDetectorMode,
    /// Neural chorus detector sensitivity preset (`Aggressive` vs `Conservative`).
    #[serde(default)]
    pub kiai_sensitivity: crate::audio_viz::ChorusSensitivity,
    /// Enable AudioLink derivative reactivity on OsuCircle full-stage rising triangles.
    #[serde(default = "default_true")]
    pub osu_tri_audiolink: bool,
    /// Enable embedded WASAPI Exclusive (SRC bypass) output for the Apple Music Native backend.
    #[serde(default)]
    pub am_exclusive_enabled: bool,
    /// Hardware buffer period in milliseconds (`1..=100`, default `20`) for Apple Music Exclusive output.
    #[serde(default = "default_am_exclusive_hardware_buffer_ms")]
    pub am_exclusive_hardware_buffer_ms: u32,
    /// Allow compatible resampling/format fallback when the hardware device rejects the exact stream format.
    #[serde(default)]
    pub am_exclusive_allow_resampling: bool,
    /// Bit-perfect lossless output for every backend played by the native player (local, NAS and
    /// online lossless tracks): integer PCM straight to a WASAPI exclusive stream (default OFF).
    #[serde(default)]
    pub local_bitperfect_enabled: bool,
    /// Apple Music Web only: decode Dolby Atmos E-AC-3 and render it.
    #[serde(default)]
    pub web_am_dolby_binaural: bool,
    /// Apple Music Web Dolby output: direct 7.1.4 speaker PCM instead of binaural.
    #[serde(default)]
    pub web_am_dolby_speaker_mode: bool,
    /// Apple Music Web Dolby output: raw E-AC-3 bitstream passthrough over HDMI.
    #[serde(default)]
    pub web_am_dolby_passthrough: bool,
    /// Apple Music Web Dolby output: Windows Spatial Audio 7.1.4 pass-through for AirPods / headphones.
    #[serde(default)]
    pub web_am_dolby_headphone_spatial: bool,
    /// Enable system-wide global media hotkeys independent of Windows SMTC focus (default OFF).
    #[serde(default)]
    pub global_hotkeys_enabled: bool,
    /// System-wide global Play/Pause hotkey binding (default `Ctrl + Alt + P`).
    #[serde(default = "default_global_hotkey_play_pause")]
    pub global_hotkey_play_pause: GlobalHotkeyBinding,
    /// System-wide global Next Track hotkey binding (default `Ctrl + Alt + →`).
    #[serde(default = "default_global_hotkey_next")]
    pub global_hotkey_next: GlobalHotkeyBinding,
    /// System-wide global Previous Track hotkey binding (default `Ctrl + Alt + ←`).
    #[serde(default = "default_global_hotkey_prev")]
    pub global_hotkey_prev: GlobalHotkeyBinding,
    #[serde(default)]
    pub global_hotkey_restart_track: GlobalHotkeyBinding,
    #[serde(default = "default_global_hotkey_volume_up")]
    pub global_hotkey_volume_up: GlobalHotkeyBinding,
    #[serde(default = "default_global_hotkey_volume_down")]
    pub global_hotkey_volume_down: GlobalHotkeyBinding,
    #[serde(default = "default_global_hotkey_toggle_mute")]
    pub global_hotkey_toggle_mute: GlobalHotkeyBinding,
    #[serde(default = "default_global_hotkey_like_track")]
    pub global_hotkey_like_track: GlobalHotkeyBinding,
    #[serde(default = "default_global_hotkey_toggle_window")]
    pub global_hotkey_toggle_window: GlobalHotkeyBinding,
    #[serde(default = "default_global_hotkey_toggle_desktop_lyrics")]
    pub global_hotkey_toggle_desktop_lyrics: GlobalHotkeyBinding,
    #[serde(default = "default_global_hotkey_toggle_desktop_lyrics_lock")]
    pub global_hotkey_toggle_desktop_lyrics_lock: GlobalHotkeyBinding,
    #[serde(default)]
    pub global_hotkey_toggle_minimal_mode: GlobalHotkeyBinding,
    #[serde(default)]
    pub global_hotkey_toggle_lyrics_overlay: GlobalHotkeyBinding,
    /// Individually muted global hotkey slots (preserves keybinding without registering it).
    #[serde(default)]
    pub global_hotkey_disabled: Vec<GlobalHotkeySlot>,
    /// Enable independent always-on-top floating desktop lyrics overlay window.
    #[serde(default)]
    pub desktop_lyrics_enabled: bool,
    /// Lock desktop lyrics overlay in click-through (`WS_EX_TRANSPARENT`) mode.
    #[serde(default)]
    pub desktop_lyrics_locked: bool,
    /// Last persisted screen position `[x, y]` of the desktop lyrics overlay (`None` = default bottom-center).
    #[serde(default)]
    pub desktop_lyrics_pos: Option<[i32; 2]>,
    /// Where the main window was last left on the desktop (`None` = centre it).
    #[serde(default)]
    pub window_placement: Option<crate::window_placement::WindowPlacement>,
    /// Desktop lyrics primary font size in DIPs (`18.0..=48.0`, default `28.0`).
    #[serde(default = "default_desktop_lyrics_font_size")]
    pub desktop_lyrics_font_size: f32,
    /// Desktop lyrics text opacity (`0.35..=1.0`, default `0.95`).
    #[serde(default = "default_desktop_lyrics_opacity")]
    pub desktop_lyrics_opacity: f32,
    /// Show translation line (when available) on desktop lyrics overlay (default `true`).
    #[serde(default = "default_true")]
    pub desktop_lyrics_show_translation: bool,
    /// Enable per-word/syllable vertical float lift animation on desktop lyrics (default `true`).
    #[serde(default = "default_true")]
    pub desktop_lyrics_float_enabled: bool,
    /// Enable soft radiant optical glow behind sung desktop lyrics (default `true`).
    #[serde(default = "default_true")]
    pub desktop_lyrics_glow_enabled: bool,
    /// Optical glow intensity (`0.0..=1.0`, default `0.65`).
    #[serde(default = "default_desktop_lyrics_glow_intensity")]
    pub desktop_lyrics_glow_intensity: f32,
    /// Enable multi-vocal / duet / background vocal rendering on desktop lyrics (default `true`).
    #[serde(default = "default_true")]
    pub desktop_lyrics_multi_vocal_enabled: bool,
    /// Compact single-line desktop lyrics mode (default `false` = dual-line).
    #[serde(default)]
    pub desktop_lyrics_single_line: bool,
    /// Horizontal alignment of desktop lyrics (`Left` / `Center` [default] / `Right`).
    #[serde(default)]
    pub desktop_lyrics_align: crate::desktop_lyrics::DesktopLyricsAlign,
    /// Font weight for primary desktop lyrics (`400` / `600` / `700`, default `700`).
    #[serde(default = "default_desktop_lyrics_font_weight")]
    pub desktop_lyrics_font_weight: u16,
    /// Optional custom RGB for sung desktop lyrics (`None` = follow global theme/backend accent).
    #[serde(default)]
    pub desktop_lyrics_sung_color: Option<[u8; 3]>,
    /// Optional custom RGB for unsung desktop lyrics (`None` = crisp white `[245, 245, 250]`).
    #[serde(default)]
    pub desktop_lyrics_unsung_color: Option<[u8; 3]>,
    /// Render crisp dark text outline & shadow for legibility on light/dark wallpapers (default `true`).
    #[serde(default = "default_true")]
    pub desktop_lyrics_outline_enabled: bool,
    /// Allow dragging onto the Windows taskbar and keep desktop lyrics layered above it (default `false`).
    #[serde(default)]
    pub desktop_lyrics_above_taskbar: bool,
    /// Desktop lyrics line-change transition animation style (`SlideFade` [default] / `Crossfade` / `Off`).
    #[serde(default)]
    pub desktop_lyrics_line_transition: crate::desktop_lyrics::DesktopLyricsLineTransition,
    /// Enable softened outer edge shadows on Liquid Glass surfaces and buttons (default `true`).
    #[serde(default = "default_true")]
    pub liquid_glass_shadow_enabled: bool,
    /// Enable mouse hover scale, highlight, and caustic effects on all Liquid Glass buttons (default `true`).
    #[serde(default = "default_true")]
    pub liquid_glass_button_hover_enabled: bool,
    /// Render Edit Sidebar & Hide Sidebar buttons as recessed ("凹") wells carved into the elevated sidebar.
    #[serde(default)]
    pub sidebar_buttons_recessed: bool,
    /// Show user avatar and personal name in the bottom-left sidebar footer (`false` = platform logo + name only).
    #[serde(default = "default_true")]
    pub sidebar_footer_show_user_profile: bool,
    /// Render the bottom-left sidebar account/popover trigger as a full capsule.
    #[serde(default)]
    pub sidebar_footer_capsule_button: bool,
    /// Independently enable Liquid Glass / Frosted Glass surface on the sidebar/search bar.
    #[serde(default)]
    pub search_bar_glass_enabled: bool,
    /// Render the search bar as a recessed ("凹") carved-out well instead of a raised/flat pill.
    #[serde(default)]
    pub search_bar_recessed: bool,
    /// User-configured track download directory (empty = default `%USERPROFILE%\Music\AM-Light Downloads`).
    #[serde(default)]
    pub download_dir: String,
    /// Automatically embed metadata (title, artist, album) and cover art into downloaded audio files.
    #[serde(default = "default_true")]
    pub download_embed_tags: bool,
    /// Automatically fetch and embed synced lyrics into downloaded audio files (when `download_embed_tags` is on).
    #[serde(default = "default_true")]
    pub download_embed_lyrics: bool,
    /// Also save a sidecar `.lrc` lyrics file alongside downloaded audio files.
    #[serde(default)]
    pub download_export_lrc: bool,
    /// Per-platform download audio quality preferences (matching each platform's own quality tiers).
    #[serde(default)]
    pub download_apple_music_quality: crate::backends::AppleMusicDownloadQuality,
    #[serde(default = "default_download_netease_quality")]
    pub download_netease_quality: NetEaseQuality,
    #[serde(default = "default_download_qq_quality")]
    pub download_qq_quality: QQQuality,
    #[serde(default = "default_download_kugou_quality")]
    pub download_kugou_quality: KuGouQuality,
    #[serde(default = "default_download_bili_quality")]
    pub download_bili_quality: BilibiliQuality,
    #[serde(default)]
    pub download_spotify_quality: SpotifyQuality,
    #[serde(
        default = "default_download_custom_source_quality",
        deserialize_with = "crate::custom_sources::deserialize_custom_quality_key"
    )]
    pub download_custom_source_quality: String,
    /// Per-platform download quality overrides for Custom Audio Sources (keyed by canonical platform
    /// like `wy`, `tx`, `kg`, `kw`, `mg`; absent = follow `download_custom_source_quality`).
    #[serde(default)]
    pub download_custom_source_platform_qualities: std::collections::BTreeMap<String, String>,
    /// Preferred audio quality key for Custom Audio Sources (dynamic catalog key or custom raw ID).
    #[serde(
        default = "default_custom_source_quality",
        deserialize_with = "crate::custom_sources::deserialize_custom_quality_key"
    )]
    pub custom_source_quality: String,
    /// Per-platform playback quality overrides for Custom Audio Sources (keyed by canonical platform
    /// like `wy`, `tx`, `kg`, `kw`, `mg`; absent = follow `custom_source_quality`).
    #[serde(default)]
    pub custom_source_platform_qualities: std::collections::BTreeMap<String, String>,
    /// Active `.amtheme.json` v2 theme pack ID (`None` when using built-in/manual 4-slot colors).
    #[serde(default)]
    pub active_theme_pack_id: Option<String>,
    /// Display name of the active `.amtheme.json` v2 theme pack.
    #[serde(default)]
    pub active_theme_pack_name: Option<String>,
    /// Optional extended semantic color tokens supplied by a `.amtheme.json` v2 pack for Dark Mode.
    #[serde(default)]
    pub custom_theme_extended_dark: crate::theme::ExtendedThemeTokens,
    /// Optional extended semantic color tokens supplied by a `.amtheme.json` v2 pack for Light Mode.
    #[serde(default)]
    pub custom_theme_extended_light: crate::theme::ExtendedThemeTokens,
    /// Optional Solid-surface card RGB override supplied by a `.amtheme.json` v2 pack.
    #[serde(default)]
    pub custom_solid_card_rgb: Option<[u8; 3]>,
    /// Enable the local-only `127.0.0.1` companion HTTP/WebSocket gateway for OBS / widgets (default OFF).
    #[serde(default)]
    pub companion_gateway_enabled: bool,
    /// TCP port on `127.0.0.1` for the companion gateway (default `17890`).
    #[serde(default = "default_companion_port")]
    pub companion_gateway_port: u16,
    /// DPAPI-encrypted (base64) 256-bit Bearer token for the companion gateway.
    #[serde(default)]
    pub companion_gateway_token_enc: Option<String>,
}

impl serde::Serialize for AppSettings {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        AppSettings::serialize(self, serializer)
    }
}

impl<'de> serde::Deserialize<'de> for AppSettings {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let val = serde_json::Value::deserialize(deserializer)?;
        let obj = val.as_object();
        let has_explicit_auto_fx =
            obj.is_some_and(|o| o.get("lyrics_auto_emphasis_fx").is_some_and(|v| !v.is_null()));
        let has_explicit_surface_style =
            obj.is_some_and(|o| o.get("ui_surface_style").is_some_and(|v| !v.is_null()));
        let mut s = AppSettings::deserialize(val).map_err(serde::de::Error::custom)?;
        if !has_explicit_auto_fx && s.lyrics_auto_emphasis {
            // Preserve legacy v0.3.0 behavior for existing users who already enabled
            // `lyrics_auto_emphasis: true` before the effect chips were split.
            s.lyrics_auto_emphasis_fx = LyricsEmphasisEffectConfig::all_on();
        }
        // Seamless migration between legacy (`liquid_glass_enabled`, `reduce_transparency`) and
        // unified 3-way `ui_surface_style` (`LiquidGlass` / `FrostedGlass` / `Solid`).
        if has_explicit_surface_style {
            s.set_surface_style(s.ui_surface_style);
        } else {
            let inferred = if s.reduce_transparency {
                UiSurfaceStyle::Solid
            } else if !s.liquid_glass_enabled {
                UiSurfaceStyle::FrostedGlass
            } else {
                UiSurfaceStyle::LiquidGlass
            };
            s.set_surface_style(inferred);
        }
        // Migrate legacy single-slot `custom_accent_rgb` into 4-slot palettes when palettes are empty.
        if let Some(acc) = s.custom_accent_rgb {
            if s.custom_theme_dark.accent_rgb.is_none() && s.custom_theme_light.accent_rgb.is_none()
            {
                s.custom_theme_dark.accent_rgb = Some(acc);
                s.custom_theme_light.accent_rgb = Some(acc);
            }
        }
        s.custom_bg_gradient_angle_deg = if s.custom_bg_gradient_angle_deg.is_finite() {
            s.custom_bg_gradient_angle_deg.rem_euclid(360.0)
        } else {
            default_custom_bg_gradient_angle_deg()
        };
        s.frosted_glass_opacity = clamp_frosted_glass_opacity(s.frosted_glass_opacity);
        s.liquid_glass_opacity = clamp_liquid_glass_opacity(s.liquid_glass_opacity);
        s.liquid_glass_blur = clamp_liquid_glass_blur(s.liquid_glass_blur);
        s.frosted_glass_resolution = clamp_frosted_glass_resolution(s.frosted_glass_resolution);
        s.desktop_lyrics_font_size =
            crate::desktop_lyrics::clamp_font_size(s.desktop_lyrics_font_size);
        s.desktop_lyrics_opacity = crate::desktop_lyrics::clamp_opacity(s.desktop_lyrics_opacity);
        s.desktop_lyrics_glow_intensity =
            crate::desktop_lyrics::clamp_glow_intensity(s.desktop_lyrics_glow_intensity);
        s.desktop_lyrics_font_weight =
            crate::desktop_lyrics::clamp_font_weight(s.desktop_lyrics_font_weight);
        s.lyrics_blossom_lift_level = s
            .lyrics_blossom_lift_level
            .min(crate::lyrics_blossom::BLOSSOM_LIFT_LEVEL_MAX);
        s.lyrics_blossom_glow_boost =
            crate::lyrics_blossom::clamp_glow_boost(s.lyrics_blossom_glow_boost);
        if !s.lyrics_motion_v2_migrated {
            s.lyrics_blossom_motion = true;
            if s.lyrics_blossom_echo_mode == crate::lyrics_blossom::BlossomEchoMode::Auto {
                s.lyrics_blossom_echo_mode = crate::lyrics_blossom::BlossomEchoMode::Off;
            }
            s.lyrics_motion_v2_migrated = true;
        }
        s.lyrics_font_style = s.lyrics_font_style.normalized();
        Ok(s)
    }
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            storefront: "cn".to_string(),
            storefront_customized: false,
            user_token: String::new(),
            token_cleared_by_user: false,
            use_builtin_service: true,
            smtc_publish_enabled: true,
            playback_backend: PlaybackBackend::AppleMusicNative,
            web_am_hide_window: true,
            netease_cookie: String::new(),
            netease_uid: 0,
            netease_nickname: String::new(),
            netease_avatar_url: String::new(),
            netease_vip_label: String::new(),
            netease_vip_level: 0,
            netease_is_vip: false,
            netease_quality: NetEaseQuality::ExHigh,
            netease_scrobble: true,
            qq_cookie: String::new(),
            qq_uin: String::new(),
            qq_nickname: String::new(),
            qq_avatar_url: String::new(),
            qq_quality: QQQuality::Mp3_320,
            kugou_cookie: String::new(),
            kugou_uid: 0,
            kugou_nickname: String::new(),
            kugou_avatar_url: String::new(),
            kugou_quality: KuGouQuality::Mp3_320,
            kugou_dfid: String::new(),
            kugou_mid: String::new(),
            local_sources: Vec::new(),
            lyrics_library_dirs: Vec::new(),
            bili_cookie: String::new(),
            bili_nickname: String::new(),
            bili_avatar_url: String::new(),
            bili_uid: 0,
            bili_quality: BilibiliQuality::High192k,
            bili_cdn_pref: BilibiliCdnPref::Auto,
            bili_prefer_dolby: false,
            bili_report_history: true,
            bili_video_hw_accel: true,
            bili_video_codec_pref: crate::bilibili_api::BiliVideoCodecPref::Auto,
            bili_video_max_height: default_bili_video_max_height(),
            spotify_token: String::new(),
            spotify_user_id: String::new(),
            spotify_display_name: String::new(),
            spotify_avatar_url: String::new(),
            spotify_is_premium: false,
            spotify_quality: SpotifyQuality::High256,
            viz_fps_cap: FpsCap::VSync,
            viz_custom_fps: 120,
            lyrics_fps_cap: FpsCap::VSync,
            lyrics_custom_fps: 120,
            lyrics_limit_unfocused_fps: false,
            viz_default_style: VizStyle::AudioInspector,
            sidebar_collapsed: false,
            window_corner_radius: 12.0,
            animation_speed: default_animation_speed(),
            liquid_glass_enabled: true,
            ui_surface_style: UiSurfaceStyle::LiquidGlass,
            frosted_glass_opacity: default_frosted_glass_opacity(),
            frosted_glass_resolution: default_frosted_glass_resolution(),
            frosted_glass_border_light_in_dark: false,
            frosted_glass_border_light_in_light: false,
            liquid_glass_v2_migrated: true,
            liquid_glass_dispersion_zero_migrated: true,
            lyrics_quality_badge_default_off_migrated: true,
            liquid_glass_style: LiquidGlassStyle::Auto,
            liquid_glass_refraction: default_liquid_glass_refraction(),
            liquid_glass_dispersion: default_liquid_glass_dispersion(),
            liquid_glass_opacity: default_liquid_glass_opacity(),
            liquid_glass_blur: default_liquid_glass_blur(),
            liquid_glass_scatter: default_liquid_glass_scatter(),
            page_cache_enabled: true,
            lyrics_left_enlarged: true,
            lyrics_center_axis: false,
            lyrics_latin_by_word: true,
            lyrics_non_emphasis_effect: NonEmphasisLyricsEffect::None,
            lyrics_auto_emphasis: false,
            lyrics_tagged_emphasis_fx: default_tagged_emphasis_fx(),
            lyrics_auto_emphasis_fx: default_auto_emphasis_fx(),
            lyrics_latin_long_word_float: true,
            lyrics_latin_letter_spacing: LyricsLatinLetterSpacing::Compact,
            lyrics_offsets: Vec::new(),
            lyrics_lift_distance: LyricsLiftDistance::Large,
            lyrics_blossom_motion: true,
            lyrics_blossom_lift_level: default_lyrics_blossom_lift_level(),
            lyrics_blossom_emphasis_version: crate::lyrics_blossom::BlossomEmphasisVersion::V1,
            lyrics_blossom_glow_boost: default_lyrics_blossom_glow_boost(),
            lyrics_blossom_base_glow: false,
            lyrics_blossom_echo_mode: crate::lyrics_blossom::BlossomEchoMode::Off,
            lyrics_motion_v2_migrated: true,
            lyrics_frontier_wave: true,
            lyrics_cjk_wave_shear: true,
            lyrics_end_hold_glow: true,
            lyrics_disable_blur: false,
            lyrics_blur_downsample: false,
            perf_policy: PerfPolicyConfig::default(),
            motion_artwork_enabled: true,
            lyrics_cover_clarity: LyricsCoverClarityMode::Auto,
            live_eq_icon_spectrum: true,
            aggressive_memory_release: false,
            perf_monitor_overlay_enabled: false,
            reduce_motion: false,
            reduce_motion_from_windows: false,
            animate_despite_windows: false,
            reduce_transparency: false,
            lyrics_backdrop_style: d2d_renderer::LyricsBackdropStyle::Blossom,
            lyrics_backdrop: crate::lyrics_backdrop_gpu::LyricsBackdropConfig::default(),
            lyrics_backdrop_prev_rich_style: d2d_renderer::LyricsBackdropStyle::Blossom,
            lyrics_antialiasing_enabled: true,
            lyrics_antialiasing_mode: d2d_renderer::LyricsAntialiasingMode::Balanced,
            visual_render_tier: d2d_renderer::VisualRenderTier::Eco,
            lyrics_immersive_mode: false,
            lyrics_audio_quality_badge: d2d_renderer::AudioQualityBadgeConfig::default(),
            lyrics_auto_hide_trad_zh_translation: true,
            lyrics_show_translation: true,
            lyrics_show_romaji: true,
            lyrics_show_furigana: false,
            lyrics_font_style: d2d_renderer::LyricsFontStyle::default(),
            lyrics_view_engine: crate::plugins::lyrics_canvas::LyricsViewEngine::Builtin,
            language: AppLanguage::Auto,
            theme_mode: AppThemeMode::Dark,
            custom_accent_rgb: None,
            custom_theme_dark: CustomThemePalette::default(),
            custom_theme_light: CustomThemePalette::default(),
            liquid_glass_tint_rgb: None,
            liquid_glass_tint_alpha: default_liquid_glass_tint_alpha(),
            playback_volume: default_playback_volume(),
            unmuted_volume: 0.0,
            player_bar_show_progress_time: false,
            player_bar_volume_expanded: false,
            player_bar_toggle_glow: false,
            use_star_like_icon: false,
            taskbar_album_art_preview: true,
            local_music_sort_mode: default_local_music_sort_mode(),
            recent_searches: Vec::new(),
            bili_ui_mode: BiliUiMode::Video,
            bili_danmaku_opacity: default_bili_danmaku_opacity(),
            bili_danmaku_font_scale: default_bili_danmaku_font_scale(),
            bili_danmaku_area: default_bili_danmaku_area(),
            bili_danmaku_speed: default_bili_danmaku_speed(),
            bili_danmaku_max_visible: default_bili_danmaku_max_visible(),
            bili_danmaku_show_scroll: true,
            bili_danmaku_show_top: true,
            bili_danmaku_show_bottom: true,
            bili_danmaku_show_color: true,
            bili_danmaku_show_advanced: true,
            bili_danmaku_prevent_overlap_hud: true,
            bili_video_aspect_mode: BiliVideoAspectMode::Default,
            bili_portrait_scroll_volume: false,
            bili_sponsorblock_enabled: true,
            bili_sponsorblock_auto_skip: true,
            bili_sponsorblock_skip_sponsor: true,
            bili_sponsorblock_skip_selfpromo: true,
            bili_sponsorblock_skip_intro: false,
            bili_sponsorblock_skip_outro: false,
            bili_sponsorblock_skip_interaction: false,
            bili_danmaku_blocklist_enabled: true,
            bili_danmaku_blocklist: Vec::new(),
            hidden_sidebar_keys: Vec::new(),
            sidebar_closed_sections: Vec::new(),
            auto_check_updates: true,
            update_channel: updater::UpdateChannel::Stable,
            playback_proxy_enabled: false,
            playback_proxy_url: String::new(),
            update_proxy_enabled: false,
            update_proxy_url: String::new(),
            auto_download_silent_install: false,
            skipped_update_version: String::new(),
            last_seen_version: String::new(),
            transfer_fallback_am_upload: false,
            transfer_fallback_netease_cloud: false,
            close_window_action: CloseWindowAction::Ask,
            follow_system_default_output: true,
            preferred_output_device_id: String::new(),
            last_seen_diag_log_mtime: 0,
            custom_bg_mode: CustomBgMode::Default,
            custom_bg_color: default_custom_bg_color(),
            custom_bg_gradient_enabled: false,
            custom_bg_gradient_end_color: default_custom_bg_gradient_end_color(),
            custom_bg_gradient_mid_color: None,
            custom_bg_gradient_angle_deg: default_custom_bg_gradient_angle_deg(),
            custom_bg_path: String::new(),
            custom_bg_dim: default_custom_bg_dim(),
            custom_bg_blur: default_custom_bg_blur(),
            custom_bg_fit_mode: crate::custom_bg::CustomBgFitMode::Original,
            custom_bg_scale: default_custom_bg_scale(),
            custom_bg_offset_x: 0.0,
            custom_bg_offset_y: 0.0,
            sidebar_transparency: 0.0,
            kiai_detector_mode: crate::audio_viz::KiaiDetectorMode::Neural,
            kiai_sensitivity: crate::audio_viz::ChorusSensitivity::Aggressive,
            osu_tri_audiolink: true,
            am_exclusive_enabled: false,
            am_exclusive_hardware_buffer_ms: default_am_exclusive_hardware_buffer_ms(),
            am_exclusive_allow_resampling: false,
            local_bitperfect_enabled: false,
            web_am_dolby_binaural: false,
            web_am_dolby_speaker_mode: false,
            web_am_dolby_passthrough: false,
            web_am_dolby_headphone_spatial: false,
            global_hotkeys_enabled: false,
            global_hotkey_play_pause: default_global_hotkey_play_pause(),
            global_hotkey_next: default_global_hotkey_next(),
            global_hotkey_prev: default_global_hotkey_prev(),
            global_hotkey_restart_track: GlobalHotkeyBinding::unbound(),
            global_hotkey_volume_up: default_global_hotkey_volume_up(),
            global_hotkey_volume_down: default_global_hotkey_volume_down(),
            global_hotkey_toggle_mute: default_global_hotkey_toggle_mute(),
            global_hotkey_like_track: default_global_hotkey_like_track(),
            global_hotkey_toggle_window: default_global_hotkey_toggle_window(),
            global_hotkey_toggle_desktop_lyrics: default_global_hotkey_toggle_desktop_lyrics(),
            global_hotkey_toggle_desktop_lyrics_lock: default_global_hotkey_toggle_desktop_lyrics_lock(),
            global_hotkey_toggle_minimal_mode: GlobalHotkeyBinding::unbound(),
            global_hotkey_toggle_lyrics_overlay: GlobalHotkeyBinding::unbound(),
            global_hotkey_disabled: Vec::new(),
            desktop_lyrics_enabled: false,
            desktop_lyrics_locked: false,
            desktop_lyrics_pos: None,
            window_placement: None,
            desktop_lyrics_font_size: default_desktop_lyrics_font_size(),
            desktop_lyrics_opacity: default_desktop_lyrics_opacity(),
            desktop_lyrics_show_translation: true,
            desktop_lyrics_float_enabled: true,
            desktop_lyrics_glow_enabled: true,
            desktop_lyrics_glow_intensity: default_desktop_lyrics_glow_intensity(),
            desktop_lyrics_multi_vocal_enabled: true,
            desktop_lyrics_single_line: false,
            desktop_lyrics_align: crate::desktop_lyrics::DesktopLyricsAlign::Center,
            desktop_lyrics_font_weight: default_desktop_lyrics_font_weight(),
            desktop_lyrics_sung_color: None,
            desktop_lyrics_unsung_color: None,
            desktop_lyrics_outline_enabled: true,
            desktop_lyrics_above_taskbar: false,
            desktop_lyrics_line_transition:
                crate::desktop_lyrics::DesktopLyricsLineTransition::SlideFade,
            liquid_glass_shadow_enabled: true,
            liquid_glass_button_hover_enabled: true,

            sidebar_buttons_recessed: false,
            sidebar_footer_show_user_profile: true,
            sidebar_footer_capsule_button: false,
            search_bar_glass_enabled: false,
            search_bar_recessed: false,
            download_dir: String::new(),
            download_embed_tags: true,
            download_embed_lyrics: true,
            download_export_lrc: false,
            download_apple_music_quality: crate::backends::AppleMusicDownloadQuality::Lossless,
            download_netease_quality: default_download_netease_quality(),
            download_qq_quality: default_download_qq_quality(),
            download_kugou_quality: default_download_kugou_quality(),
            download_bili_quality: default_download_bili_quality(),
            download_spotify_quality: SpotifyQuality::High256,
            download_custom_source_quality: default_download_custom_source_quality(),
            download_custom_source_platform_qualities: std::collections::BTreeMap::new(),
            custom_source_quality: default_custom_source_quality(),
            custom_source_platform_qualities: std::collections::BTreeMap::new(),
            active_theme_pack_id: None,
            active_theme_pack_name: None,
            custom_theme_extended_dark: crate::theme::ExtendedThemeTokens::default(),
            custom_theme_extended_light: crate::theme::ExtendedThemeTokens::default(),
            custom_solid_card_rgb: None,
            companion_gateway_enabled: false,
            companion_gateway_port: default_companion_port(),
            companion_gateway_token_enc: None,
        }
    }
}

impl AppSettings {
    /// Resolves the effective Custom Audio Source playback quality key for `platform`,
    /// preferring any per-platform override before falling back to the unified setting.
    pub fn effective_custom_source_playback_quality(&self, platform: &str) -> &str {
        let canon = crate::custom_sources::canonical_platform_key(platform);
        if let Some((_, v)) = self
            .custom_source_platform_qualities
            .iter()
            .find(|(k, v)| {
                !v.trim().is_empty()
                    && (k.eq_ignore_ascii_case(platform.trim())
                        || crate::custom_sources::canonical_platform_key(k)
                            .eq_ignore_ascii_case(&canon))
            })
        {
            return v.trim();
        }
        let unified = self.custom_source_quality.trim();
        if unified.is_empty() {
            "320k"
        } else {
            unified
        }
    }

    /// Resolves the effective Custom Audio Source download quality key for `platform`,
    /// preferring any per-platform override before falling back to the unified setting.
    pub fn effective_custom_source_download_quality(&self, platform: &str) -> &str {
        let canon = crate::custom_sources::canonical_platform_key(platform);
        if let Some((_, v)) = self
            .download_custom_source_platform_qualities
            .iter()
            .find(|(k, v)| {
                !v.trim().is_empty()
                    && (k.eq_ignore_ascii_case(platform.trim())
                        || crate::custom_sources::canonical_platform_key(k)
                            .eq_ignore_ascii_case(&canon))
            })
        {
            return v.trim();
        }
        let unified = self.download_custom_source_quality.trim();
        if unified.is_empty() {
            "flac"
        } else {
            unified
        }
    }

    /// Projects persisted Bilibili danmaku settings into a live [`DanmakuConfig`].
    #[inline]
    pub fn to_bili_danmaku_config(&self, enabled: bool) -> crate::bili_danmaku::DanmakuConfig {
        crate::bili_danmaku::DanmakuConfig {
            enabled,
            font_scale: self.bili_danmaku_font_scale.clamp(0.65, 1.65),
            opacity: self.bili_danmaku_opacity.clamp(0.20, 1.0),
            max_visible: self.bili_danmaku_max_visible.clamp(8, 96),
            area_fraction: self.bili_danmaku_area.clamp(0.25, 0.95),
            speed_scale: self.bili_danmaku_speed.clamp(0.6, 1.6),
            show_scroll: self.bili_danmaku_show_scroll,
            show_top: self.bili_danmaku_show_top,
            show_bottom: self.bili_danmaku_show_bottom,
            show_color: self.bili_danmaku_show_color,
            show_advanced: self.bili_danmaku_show_advanced,
            prevent_overlap_hud: self.bili_danmaku_prevent_overlap_hud,
        }
    }

    #[inline]
    pub fn bili_sponsorblock_category_enabled(
        &self,
        cat: crate::bili_sponsorblock::SponsorBlockCategory,
    ) -> bool {
        use crate::bili_sponsorblock::SponsorBlockCategory;
        match cat {
            SponsorBlockCategory::Sponsor => self.bili_sponsorblock_skip_sponsor,
            SponsorBlockCategory::SelfPromo => self.bili_sponsorblock_skip_selfpromo,
            SponsorBlockCategory::Intro => self.bili_sponsorblock_skip_intro,
            SponsorBlockCategory::Outro => self.bili_sponsorblock_skip_outro,
            SponsorBlockCategory::Interaction => self.bili_sponsorblock_skip_interaction,
        }
    }

    pub fn enabled_bili_sponsorblock_categories(
        &self,
    ) -> Vec<crate::bili_sponsorblock::SponsorBlockCategory> {
        crate::bili_sponsorblock::SponsorBlockCategory::ALL
            .into_iter()
            .filter(|&cat| self.bili_sponsorblock_category_enabled(cat))
            .collect()
    }

    /// Atomically updates `ui_surface_style` and synchronizes legacy `liquid_glass_enabled` &
    /// `reduce_transparency` fields so old readers and `settings_v2.json` stay consistent.
    #[inline]
    pub fn set_surface_style(&mut self, style: UiSurfaceStyle) {
        self.ui_surface_style = style;
        match style {
            UiSurfaceStyle::LiquidGlass => {
                self.liquid_glass_enabled = true;
                self.reduce_transparency = false;
            }
            UiSurfaceStyle::FrostedGlass => {
                self.liquid_glass_enabled = false;
                self.reduce_transparency = false;
            }
            UiSurfaceStyle::Solid => {
                self.liquid_glass_enabled = false;
                self.reduce_transparency = true;
            }
        }
    }

    /// Resolves the active 3-way [`UiSurfaceStyle`], gracefully honoring direct legacy mutations
    /// of `reduce_transparency` or `liquid_glass_enabled` in existing tests.
    #[inline]
    pub fn effective_surface_style(&self) -> UiSurfaceStyle {
        if self.reduce_transparency || Theme::is_high_contrast() {
            UiSurfaceStyle::Solid
        } else if self.ui_surface_style == UiSurfaceStyle::Solid {
            if self.liquid_glass_enabled {
                UiSurfaceStyle::LiquidGlass
            } else {
                UiSurfaceStyle::FrostedGlass
            }
        } else if !self.liquid_glass_enabled {
            UiSurfaceStyle::FrostedGlass
        } else {
            self.ui_surface_style
        }
    }

    #[inline]
    pub fn theme_palette(&self, is_light: bool) -> &CustomThemePalette {
        if is_light {
            &self.custom_theme_light
        } else {
            &self.custom_theme_dark
        }
    }

    #[inline]
    pub fn theme_palette_mut(&mut self, is_light: bool) -> &mut CustomThemePalette {
        if is_light {
            &mut self.custom_theme_light
        } else {
            &mut self.custom_theme_dark
        }
    }

    /// Synchronizes all 4 custom theme slots (Dark & Light) and any active `.amtheme.json` v2
    /// extended overrides into global atomic `Theme` tokens.
    #[inline]
    pub fn sync_theme_globals(&self) {
        let mut dark = self.custom_theme_dark;
        let mut light = self.custom_theme_light;
        if dark.accent_rgb.is_none() && light.accent_rgb.is_none() {
            if let Some(acc) = self.custom_accent_rgb {
                dark.accent_rgb = Some(acc);
                light.accent_rgb = Some(acc);
            }
        }
        if self.active_theme_pack_id.is_some() {
            Theme::apply_custom_palettes_exact(&dark, &light);
        } else {
            Theme::apply_custom_palettes(&dark, &light);
        }
        let solid_card = if self.effective_surface_style() == UiSurfaceStyle::Solid {
            self.custom_solid_card_rgb
        } else {
            None
        };
        Theme::apply_extended_theme_tokens(
            &self.custom_theme_extended_dark,
            &self.custom_theme_extended_light,
            solid_card,
        );
    }

    /// Clears active `.amtheme.json` v2 pack metadata and extended semantic overrides without
    /// altering the user's 4-slot palettes.
    pub fn clear_active_theme_pack_overrides(&mut self) {
        self.active_theme_pack_id = None;
        self.active_theme_pack_name = None;
        self.custom_theme_extended_dark = crate::theme::ExtendedThemeTokens::default();
        self.custom_theme_extended_light = crate::theme::ExtendedThemeTokens::default();
        self.custom_solid_card_rgb = None;
    }

    /// Validates and applies an `.amtheme.json` v2 dual-appearance theme pack, returning
    /// non-mutating WCAG 2.1 contrast hints while preserving exact author RGB values.
    pub fn apply_theme_pack_v2(
        &mut self,
        pack: &crate::plugins::theme_and_presets::AmThemePackV2,
    ) -> Result<Vec<crate::plugins::theme_and_presets::ContrastHint>, String> {
        crate::plugins::theme_and_presets::apply_theme_pack_v2(self, pack)
    }

    /// Applies the built-in default theme pack, restoring palettes, materials, and background.
    pub fn apply_default_theme_pack(&mut self) {
        crate::plugins::theme_and_presets::reset_to_default_theme_pack(self);
    }

    /// Returns `true` when all theme-pack-controlled styling slots match built-in defaults.
    #[inline]
    pub fn is_default_theme_styling(&self) -> bool {
        self.active_theme_pack_id.is_none()
            && self.custom_theme_dark.is_empty()
            && self.custom_theme_light.is_empty()
            && self.custom_accent_rgb.is_none()
            && self.custom_solid_card_rgb.is_none()
            && self.liquid_glass_tint_rgb.is_none()
            && self.custom_bg_mode == CustomBgMode::Default
    }

    /// Exports current appearance settings into a validated `.amtheme.json` v2 pack.
    pub fn export_theme_pack_v2(
        &self,
        meta: crate::plugins::theme_and_presets::ThemePackMeta,
    ) -> crate::plugins::theme_and_presets::AmThemePackV2 {
        crate::plugins::theme_and_presets::export_theme_pack_v2(self, meta)
    }

    /// Validates and applies an `.amlyrics.json` preset (resolving custom fonts via DirectWrite).
    pub fn apply_lyrics_preset(
        &mut self,
        preset: &crate::plugins::theme_and_presets::AmLyricsPreset,
        preset_dir: Option<&std::path::Path>,
    ) -> Result<crate::plugins::theme_and_presets::LyricsPresetApplyOutcome, String> {
        crate::plugins::theme_and_presets::apply_lyrics_preset(self, preset, preset_dir)
    }

    /// Exports current main and desktop lyrics settings into an `.amlyrics.json` preset.
    pub fn export_lyrics_preset(
        &self,
        meta: crate::plugins::theme_and_presets::LyricsPresetMeta,
    ) -> crate::plugins::theme_and_presets::AmLyricsPreset {
        crate::plugins::theme_and_presets::export_lyrics_preset(self, meta)
    }

    #[inline]
    pub fn blossom_motion_config(&self) -> crate::lyrics_blossom::BlossomMotionConfig {
        crate::lyrics_blossom::BlossomMotionConfig {
            enabled: self.lyrics_blossom_motion,
            lift_level: self
                .lyrics_blossom_lift_level
                .min(crate::lyrics_blossom::BLOSSOM_LIFT_LEVEL_MAX),
            emphasis_version: self.lyrics_blossom_emphasis_version,
            glow_boost: crate::lyrics_blossom::clamp_glow_boost(self.lyrics_blossom_glow_boost),
            base_glow: self.lyrics_blossom_base_glow,
            echo_mode: self.lyrics_blossom_echo_mode,
        }
    }

    #[inline]
    pub fn global_hotkey_for(&self, slot: GlobalHotkeySlot) -> GlobalHotkeyBinding {
        match slot {
            GlobalHotkeySlot::PlayPause => self.global_hotkey_play_pause,
            GlobalHotkeySlot::NextTrack => self.global_hotkey_next,
            GlobalHotkeySlot::PrevTrack => self.global_hotkey_prev,
            GlobalHotkeySlot::RestartTrack => self.global_hotkey_restart_track,
            GlobalHotkeySlot::VolumeUp => self.global_hotkey_volume_up,
            GlobalHotkeySlot::VolumeDown => self.global_hotkey_volume_down,
            GlobalHotkeySlot::ToggleMute => self.global_hotkey_toggle_mute,
            GlobalHotkeySlot::LikeCurrentTrack => self.global_hotkey_like_track,
            GlobalHotkeySlot::ToggleWindow => self.global_hotkey_toggle_window,
            GlobalHotkeySlot::ToggleDesktopLyrics => self.global_hotkey_toggle_desktop_lyrics,
            GlobalHotkeySlot::ToggleDesktopLyricsLock => self.global_hotkey_toggle_desktop_lyrics_lock,
            GlobalHotkeySlot::ToggleMinimalMode => self.global_hotkey_toggle_minimal_mode,
            GlobalHotkeySlot::ToggleLyricsOverlay => self.global_hotkey_toggle_lyrics_overlay,
        }
    }

    #[inline]
    pub fn set_global_hotkey_for(
        &mut self,
        slot: GlobalHotkeySlot,
        binding: GlobalHotkeyBinding,
    ) {
        match slot {
            GlobalHotkeySlot::PlayPause => self.global_hotkey_play_pause = binding,
            GlobalHotkeySlot::NextTrack => self.global_hotkey_next = binding,
            GlobalHotkeySlot::PrevTrack => self.global_hotkey_prev = binding,
            GlobalHotkeySlot::RestartTrack => self.global_hotkey_restart_track = binding,
            GlobalHotkeySlot::VolumeUp => self.global_hotkey_volume_up = binding,
            GlobalHotkeySlot::VolumeDown => self.global_hotkey_volume_down = binding,
            GlobalHotkeySlot::ToggleMute => self.global_hotkey_toggle_mute = binding,
            GlobalHotkeySlot::LikeCurrentTrack => self.global_hotkey_like_track = binding,
            GlobalHotkeySlot::ToggleWindow => self.global_hotkey_toggle_window = binding,
            GlobalHotkeySlot::ToggleDesktopLyrics => self.global_hotkey_toggle_desktop_lyrics = binding,
            GlobalHotkeySlot::ToggleDesktopLyricsLock => self.global_hotkey_toggle_desktop_lyrics_lock = binding,
            GlobalHotkeySlot::ToggleMinimalMode => self.global_hotkey_toggle_minimal_mode = binding,
            GlobalHotkeySlot::ToggleLyricsOverlay => self.global_hotkey_toggle_lyrics_overlay = binding,
        }
    }

    #[inline]
    pub fn all_global_hotkeys(&self) -> [GlobalHotkeyBinding; GlobalHotkeySlot::COUNT] {
        [
            self.global_hotkey_play_pause,
            self.global_hotkey_next,
            self.global_hotkey_prev,
            self.global_hotkey_restart_track,
            self.global_hotkey_volume_up,
            self.global_hotkey_volume_down,
            self.global_hotkey_toggle_mute,
            self.global_hotkey_like_track,
            self.global_hotkey_toggle_window,
            self.global_hotkey_toggle_desktop_lyrics,
            self.global_hotkey_toggle_desktop_lyrics_lock,
            self.global_hotkey_toggle_minimal_mode,
            self.global_hotkey_toggle_lyrics_overlay,
        ]
    }

    #[inline]
    pub fn is_global_hotkey_slot_enabled(&self, slot: GlobalHotkeySlot) -> bool {
        !self.global_hotkey_disabled.contains(&slot)
    }

    pub fn set_global_hotkey_slot_enabled(&mut self, slot: GlobalHotkeySlot, enabled: bool) {
        if enabled {
            self.global_hotkey_disabled.retain(|&s| s != slot);
        } else if !self.global_hotkey_disabled.contains(&slot) {
            self.global_hotkey_disabled.push(slot);
        }
    }

    /// Returns active bindings for OS registration (unbound for individually muted slots).
    pub fn effective_global_hotkeys(&self) -> [GlobalHotkeyBinding; GlobalHotkeySlot::COUNT] {
        let mut out = self.all_global_hotkeys();
        for &slot in &self.global_hotkey_disabled {
            out[slot.index()] = GlobalHotkeyBinding::unbound();
        }
        out
    }

    pub fn reset_global_hotkeys(&mut self) {
        for slot in GlobalHotkeySlot::ALL {
            self.set_global_hotkey_for(slot, slot.default_binding());
        }
        self.global_hotkey_disabled.clear();
    }
}

/// Returns the largest part of `value` that `accepts` takes: the value itself, or a container
/// without its rejected entries.
fn salvage_json(
    value: &serde_json::Value,
    accepts: &dyn Fn(&serde_json::Value) -> bool,
) -> Option<serde_json::Value> {
    use serde_json::Value;
    if accepts(value) {
        return Some(value.clone());
    }
    let reduced = match value {
        Value::Array(items) => Value::Array(
            items
                .iter()
                .filter_map(|item| {
                    salvage_json(item, &|v| accepts(&Value::Array(vec![v.clone()])))
                })
                .collect(),
        ),
        Value::Object(fields) => {
            // Fields without a default need their siblings present, so each one is judged by
            // removing it first and only then on its own.
            for key in fields.keys() {
                let mut rest = fields.clone();
                rest.remove(key);
                let rest = Value::Object(rest);
                if accepts(&rest) {
                    return Some(rest);
                }
            }
            Value::Object(
                fields
                    .iter()
                    .filter_map(|(k, item)| {
                        salvage_json(item, &|v| {
                            accepts(&Value::Object([(k.clone(), v.clone())].into_iter().collect()))
                        })
                        .map(|v| (k.clone(), v))
                    })
                    .collect(),
            )
        }
        _ => return None,
    };
    accepts(&reduced).then_some(reduced)
}

impl AppSettings {
    pub fn config_paths() -> Vec<PathBuf> {
        crate::paths::settings_v2_paths(true)
    }

    pub(in crate::app_ui) fn write_file_atomically_ex(
        path: &PathBuf,
        content: &str,
        durable_sync: bool,
    ) {
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        static TMP_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let seq = TMP_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let tmp_name = format!("settings_v2.{}.{seq}.tmp", std::process::id());
        let tmp_path = path.with_file_name(tmp_name);
        let mut tmp_created = false;
        let wrote_tmp = (|| -> std::io::Result<()> {
            use std::io::Write;
            let mut f = fs::File::create(&tmp_path)?;
            tmp_created = true;
            f.write_all(content.as_bytes())?;
            if durable_sync {
                f.sync_all()?;
            }
            Ok(())
        })();
        if wrote_tmp.is_ok() {
            if fs::rename(&tmp_path, path).is_ok() {
                return;
            }
            // Retry once briefly if antivirus/indexer briefly holds the target handle on Windows
            std::thread::sleep(std::time::Duration::from_millis(18));
            if fs::rename(&tmp_path, path).is_ok() {
                return;
            }
        }
        let _ = fs::remove_file(&tmp_path);
        if let Err(e) = wrote_tmp {
            // Writing in place truncates the file first, so on a full disk it would lose the old
            // content too. It only helps in a folder that refuses new files.
            if tmp_created || e.kind() == std::io::ErrorKind::StorageFull {
                crate::logger::warn("Settings", &format!("could not save {}: {e}", path.display()));
                return;
            }
        }
        if fs::write(path, content).is_err() {
            std::thread::sleep(std::time::Duration::from_millis(24));
            let _ = fs::write(path, content);
        }
    }

    /// Writes the newest snapshot of a debounced save, once every earlier save has reached the
    /// disk. An older snapshot can therefore never land last, and a save made while the window
    /// closes waits for one that is still running.
    pub(in crate::app_ui) fn write_pending<T>(
        dirty: &std::sync::atomic::AtomicBool,
        pending: &std::sync::Mutex<Option<T>>,
        write: impl FnOnce(T),
    ) {
        static DISK: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _disk = DISK.lock().unwrap_or_else(|e| e.into_inner());
        if !dirty.swap(false, std::sync::atomic::Ordering::AcqRel) {
            return;
        }
        let snapshot = pending.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(snapshot) = snapshot {
            write(snapshot);
        }
    }

    /// Parses settings bytes. A field that does not deserialize falls back to its default while
    /// every other field is kept. `None` means the bytes are not a JSON object at all.
    fn parse_lenient(raw: &[u8]) -> Option<Self> {
        let raw = raw.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(raw);
        if let Ok(s) = serde_json::from_slice::<Self>(raw) {
            return Some(s);
        }
        let serde_json::Value::Object(fields) = serde_json::from_slice(raw).ok()? else {
            return None;
        };
        let accepts = |v: &serde_json::Value| serde_json::from_value::<Self>(v.clone()).is_ok();
        let mut kept = serde_json::Map::new();
        for (key, value) in fields {
            let salvaged = salvage_json(&value, &|v| {
                accepts(&serde_json::Value::Object(
                    [(key.clone(), v.clone())].into_iter().collect(),
                ))
            });
            if salvaged.as_ref() != Some(&value) {
                crate::logger::warn("Settings", &format!("unreadable value in \"{key}\" was reset"));
            }
            if let Some(v) = salvaged {
                kept.insert(key, v);
            }
        }
        serde_json::from_value(serde_json::Value::Object(kept)).ok()
    }

    /// Keeps the bytes of an unparseable settings file next to it before a save replaces them.
    fn keep_corrupt_copy(path: &std::path::Path, raw: &[u8]) {
        const MAX_KEPT: usize = 3;
        if raw.iter().all(|b| b.is_ascii_whitespace() || *b == 0) {
            return;
        }
        let (Some(dir), Some(name)) = (path.parent(), path.file_name().and_then(|n| n.to_str()))
        else {
            return;
        };
        let prefix = format!("{name}.corrupt-");
        let mut existing: Vec<PathBuf> = fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().starts_with(&prefix))
            .map(|e| e.path())
            .collect();
        existing.sort();
        if existing.last().and_then(|p| fs::read(p).ok()).as_deref() == Some(raw) {
            return;
        }
        let stamp: String = crate::logger::format_local_timestamp()
            .chars()
            .map(|c| if c.is_ascii_digit() { c } else { '-' })
            .collect();
        if let Err(e) = fs::write(dir.join(format!("{prefix}{stamp}")), raw) {
            crate::logger::warn("Settings", &format!("could not keep the corrupt settings file: {e}"));
            return;
        }
        let excess = (existing.len() + 1).saturating_sub(MAX_KEPT);
        for old in existing.iter().take(excess) {
            let _ = fs::remove_file(old);
        }
    }

    pub(in crate::app_ui) fn load_from_paths_raw(paths: &[PathBuf]) -> Option<Self> {
        let mut parsed_list: Vec<(std::time::SystemTime, Self)> = Vec::new();
        let mut had_legacy_user_token = false;
        for p in paths {
            if let Ok(raw) = fs::read(p) {
                let raw_val = serde_json::from_slice::<serde_json::Value>(&raw).ok();
                if raw_val
                    .as_ref()
                    .and_then(|v| v.as_object().map(|o| o.contains_key("user_token")))
                    .unwrap_or(false)
                {
                    had_legacy_user_token = true;
                }
                let parsed = Self::parse_lenient(&raw);
                if parsed.is_none() {
                    Self::keep_corrupt_copy(p, &raw);
                }
                if let Some(mut s) = parsed {
                    if let Some(obj) = raw_val.as_ref().and_then(|v| v.as_object()) {
                        let legacy_pipe = obj
                            .get("lyrics_aurora_pipeline")
                            .and_then(|v| v.as_str());
                        let raw_style = obj
                            .get("lyrics_backdrop_style")
                            .and_then(|v| v.as_str());
                        if legacy_pipe == Some("Legacy")
                            && matches!(raw_style, None | Some("ArtworkAurora"))
                        {
                            s.lyrics_backdrop_style =
                                d2d_renderer::LyricsBackdropStyle::Lightweight;
                        }
                        if obj
                            .get("lyrics_audiolink_enabled")
                            .and_then(|v| v.as_bool())
                            == Some(false)
                            && !obj.contains_key("lyrics_backdrop")
                        {
                            s.lyrics_backdrop.audio_reactivity = false;
                        }
                    }
                    s.lyrics_backdrop = s.lyrics_backdrop.clamped();
                    s.lyrics_backdrop_prev_rich_style = match s.lyrics_backdrop_style {
                        d2d_renderer::LyricsBackdropStyle::Lightweight => {
                            d2d_renderer::LyricsBackdropStyle::Blossom
                        }
                        other => other,
                    };
                    s.user_token = am_api::normalize_user_token(&s.user_token);
                    s.perf_policy.sanitize();
                    if !s.netease_cookie.trim().is_empty() {
                        let norm_ne = netease_api::normalize_netease_cookie(&s.netease_cookie);
                        if netease_api::has_music_u_cookie(&norm_ne) {
                            s.netease_cookie = norm_ne;
                        }
                    }
                    let mtime = fs::metadata(p)
                        .and_then(|m| m.modified())
                        .unwrap_or(std::time::UNIX_EPOCH);
                    parsed_list.push((mtime, s));
                }
            }
        }
        if parsed_list.is_empty() {
            return None;
        }
        // Prefer the most recently modified valid settings file, while recovering missing
        // credentials from any mirror copy (APPDATA <-> LOCALAPPDATA) if one write was interrupted!
        parsed_list.sort_by(|a, b| b.0.cmp(&a.0));
        let mut primary = parsed_list.remove(0).1;
        for (_, other) in parsed_list {
            if primary.user_token.is_empty()
                && !primary.token_cleared_by_user
                && !other.user_token.is_empty()
            {
                primary.user_token = other.user_token;
            }
            if !netease_api::has_music_u_cookie(&primary.netease_cookie)
                && netease_api::has_music_u_cookie(&other.netease_cookie)
            {
                primary.netease_cookie = other.netease_cookie;
                if primary.netease_uid == 0 {
                    primary.netease_uid = other.netease_uid;
                }
                if primary.netease_nickname.is_empty() {
                    primary.netease_nickname = other.netease_nickname;
                }
                if primary.netease_avatar_url.is_empty() {
                    primary.netease_avatar_url = other.netease_avatar_url;
                }
                if primary.netease_vip_label.is_empty() {
                    primary.netease_vip_label = other.netease_vip_label;
                    primary.netease_vip_level = other.netease_vip_level;
                    primary.netease_is_vip = other.netease_is_vip;
                }
            }
            if primary.qq_cookie.is_empty() && !other.qq_cookie.is_empty() {
                primary.qq_cookie = other.qq_cookie;
                if primary.qq_uin.is_empty() {
                    primary.qq_uin = other.qq_uin;
                }
                if primary.qq_nickname.is_empty() {
                    primary.qq_nickname = other.qq_nickname;
                }
                if primary.qq_avatar_url.is_empty() {
                    primary.qq_avatar_url = other.qq_avatar_url;
                }
            }
        }
        if had_legacy_user_token {
            // Rewrite without the removed secret field on the next load.
            primary.save_to_paths(paths);
        }
        Some(primary)
    }

    pub fn load_from_paths(paths: &[PathBuf]) -> Option<Self> {
        let mut s = Self::load_from_paths_raw(paths)?;
        s.liquid_glass_refraction = if s.liquid_glass_refraction.is_finite() {
            s.liquid_glass_refraction.clamp(0.0, 1.8)
        } else {
            default_liquid_glass_refraction()
        };
        s.liquid_glass_dispersion = if s.liquid_glass_dispersion.is_finite() {
            s.liquid_glass_dispersion.clamp(0.0, 2.0)
        } else {
            default_liquid_glass_dispersion()
        };
        s.liquid_glass_opacity = clamp_liquid_glass_opacity(s.liquid_glass_opacity);
        s.liquid_glass_blur = clamp_liquid_glass_blur(s.liquid_glass_blur);
        s.custom_bg_dim = if s.custom_bg_dim.is_finite() {
            s.custom_bg_dim.clamp(0.0, 0.85)
        } else {
            default_custom_bg_dim()
        };
        s.custom_bg_blur = if s.custom_bg_blur.is_finite() {
            s.custom_bg_blur.clamp(0.0, 24.0)
        } else {
            default_custom_bg_blur()
        };
        s.custom_bg_scale = if s.custom_bg_scale.is_finite() {
            s.custom_bg_scale.clamp(
                crate::custom_bg::CUSTOM_BG_SCALE_MIN,
                crate::custom_bg::CUSTOM_BG_SCALE_MAX,
            )
        } else {
            default_custom_bg_scale()
        };
        s.custom_bg_offset_x = if s.custom_bg_offset_x.is_finite() {
            s.custom_bg_offset_x.clamp(
                -crate::custom_bg::CUSTOM_BG_OFFSET_MAX,
                crate::custom_bg::CUSTOM_BG_OFFSET_MAX,
            )
        } else {
            0.0
        };
        s.custom_bg_offset_y = if s.custom_bg_offset_y.is_finite() {
            s.custom_bg_offset_y.clamp(
                -crate::custom_bg::CUSTOM_BG_OFFSET_MAX,
                crate::custom_bg::CUSTOM_BG_OFFSET_MAX,
            )
        } else {
            0.0
        };
        s.sidebar_transparency = if s.sidebar_transparency.is_finite() {
            s.sidebar_transparency.clamp(0.0, 1.0)
        } else {
            0.0
        };
        s.liquid_glass_tint_alpha = GlassUserTint::clamped_alpha(s.liquid_glass_tint_alpha);
        s.frosted_glass_opacity = clamp_frosted_glass_opacity(s.frosted_glass_opacity);
        s.liquid_glass_opacity = clamp_liquid_glass_opacity(s.liquid_glass_opacity);
        s.liquid_glass_blur = clamp_liquid_glass_blur(s.liquid_glass_blur);
        s.frosted_glass_resolution = clamp_frosted_glass_resolution(s.frosted_glass_resolution);
        if !s.liquid_glass_v2_migrated {
            if s.ui_surface_style != UiSurfaceStyle::Solid {
                s.set_surface_style(UiSurfaceStyle::LiquidGlass);
            }
            s.liquid_glass_v2_migrated = true;
        }
        if !s.liquid_glass_dispersion_zero_migrated {
            s.liquid_glass_dispersion = 0.0;
            s.liquid_glass_dispersion_zero_migrated = true;
        }
        if !s.lyrics_quality_badge_default_off_migrated {
            s.lyrics_audio_quality_badge.enabled = false;
            s.lyrics_quality_badge_default_off_migrated = true;
        }
        Some(s)
    }

    /// Follows "Animation effects" in Windows. Returns whether `reduce_motion` changed.
    pub fn follow_windows_animations(&mut self, windows_on: bool) -> bool {
        if windows_on {
            self.animate_despite_windows = false;
        }
        let was = self.reduce_motion;
        if !windows_on && !self.reduce_motion && !self.animate_despite_windows {
            self.reduce_motion = true;
            self.reduce_motion_from_windows = true;
        } else if windows_on && self.reduce_motion_from_windows {
            self.reduce_motion = false;
            self.reduce_motion_from_windows = false;
        }
        self.reduce_motion != was
    }

    /// The person's own choice. Turning it off against Windows holds until Windows changes.
    pub fn toggle_reduce_motion(&mut self) {
        self.reduce_motion = !self.reduce_motion;
        self.animate_despite_windows = self.reduce_motion_from_windows && !self.reduce_motion;
        self.reduce_motion_from_windows = false;
    }

    pub fn save_to_paths(&self, paths: &[PathBuf]) {
        if self.reduce_motion_from_windows {
            let own = Self {
                reduce_motion: false,
                reduce_motion_from_windows: false,
                ..self.clone()
            };
            return own.save_to_paths(paths);
        }
        if let Ok(txt) = serde_json::to_string_pretty(self) {
            for (idx, p) in paths.iter().enumerate() {
                // Only `sync_all()` the primary settings file; secondary mirror stays atomic
                // (tmp + rename) without stalling the save path on a second NTFS flush.
                Self::write_file_atomically_ex(p, &txt, idx == 0);
            }
        }
    }

    /// Fast non-blocking startup loader: reads `settings_v2.json` immediately without scanning
    /// `%LOCALAPPDATA%\...\INetCache` on the UI thread (official client detection runs asynchronously).
    pub fn load_fast() -> Self {
        let mut s = Self::load_from_paths_raw(&Self::config_paths()).unwrap_or_default();
        s.window_corner_radius = s.window_corner_radius.clamp(0.0, 28.0);
        s.animation_speed = clamp_animation_speed(s.animation_speed);
        s.liquid_glass_refraction = if s.liquid_glass_refraction.is_finite() {
            s.liquid_glass_refraction.clamp(0.0, 1.8)
        } else {
            default_liquid_glass_refraction()
        };
        s.liquid_glass_dispersion = if s.liquid_glass_dispersion.is_finite() {
            s.liquid_glass_dispersion.clamp(0.0, 2.0)
        } else {
            default_liquid_glass_dispersion()
        };
        s.liquid_glass_opacity = clamp_liquid_glass_opacity(s.liquid_glass_opacity);
        s.liquid_glass_blur = clamp_liquid_glass_blur(s.liquid_glass_blur);
        s.custom_bg_dim = if s.custom_bg_dim.is_finite() {
            s.custom_bg_dim.clamp(0.0, 0.85)
        } else {
            default_custom_bg_dim()
        };
        s.custom_bg_blur = if s.custom_bg_blur.is_finite() {
            s.custom_bg_blur.clamp(0.0, 24.0)
        } else {
            default_custom_bg_blur()
        };
        s.custom_bg_scale = if s.custom_bg_scale.is_finite() {
            s.custom_bg_scale.clamp(
                crate::custom_bg::CUSTOM_BG_SCALE_MIN,
                crate::custom_bg::CUSTOM_BG_SCALE_MAX,
            )
        } else {
            default_custom_bg_scale()
        };
        s.custom_bg_offset_x = if s.custom_bg_offset_x.is_finite() {
            s.custom_bg_offset_x.clamp(
                -crate::custom_bg::CUSTOM_BG_OFFSET_MAX,
                crate::custom_bg::CUSTOM_BG_OFFSET_MAX,
            )
        } else {
            0.0
        };
        s.custom_bg_offset_y = if s.custom_bg_offset_y.is_finite() {
            s.custom_bg_offset_y.clamp(
                -crate::custom_bg::CUSTOM_BG_OFFSET_MAX,
                crate::custom_bg::CUSTOM_BG_OFFSET_MAX,
            )
        } else {
            0.0
        };
        s.sidebar_transparency = if s.sidebar_transparency.is_finite() {
            s.sidebar_transparency.clamp(0.0, 1.0)
        } else {
            0.0
        };
        s.liquid_glass_tint_alpha = GlassUserTint::clamped_alpha(s.liquid_glass_tint_alpha);
        s.frosted_glass_opacity = clamp_frosted_glass_opacity(s.frosted_glass_opacity);
        s.liquid_glass_opacity = clamp_liquid_glass_opacity(s.liquid_glass_opacity);
        s.liquid_glass_blur = clamp_liquid_glass_blur(s.liquid_glass_blur);
        s.frosted_glass_resolution = clamp_frosted_glass_resolution(s.frosted_glass_resolution);
        s.viz_custom_fps = s.viz_custom_fps.clamp(30, 360);
        s.lyrics_custom_fps = s.lyrics_custom_fps.clamp(30, 360);
        s.lyrics_backdrop = s.lyrics_backdrop.clamped();
        s.lyrics_backdrop_prev_rich_style = match s.lyrics_backdrop_style {
            d2d_renderer::LyricsBackdropStyle::Lightweight => {
                d2d_renderer::LyricsBackdropStyle::Blossom
            }
            other => other,
        };
        s.playback_volume = if s.playback_volume.is_finite() {
            s.playback_volume.clamp(0.0, 1.0)
        } else {
            default_playback_volume()
        };
        let mut dirty = false;
        if !s.liquid_glass_v2_migrated {
            if s.ui_surface_style != UiSurfaceStyle::Solid {
                s.set_surface_style(UiSurfaceStyle::LiquidGlass);
            }
            s.liquid_glass_v2_migrated = true;
            dirty = true;
        }
        if !s.liquid_glass_dispersion_zero_migrated {
            s.liquid_glass_dispersion = 0.0;
            s.liquid_glass_dispersion_zero_migrated = true;
            dirty = true;
        }
        if !s.lyrics_quality_badge_default_off_migrated {
            s.lyrics_audio_quality_badge.enabled = false;
            s.lyrics_quality_badge_default_off_migrated = true;
            dirty = true;
        }
        am_agent::set_active_storefront(&s.storefront);
        i18n::set_active_language(s.language);
        Theme::set_light_mode(s.theme_mode.resolve_is_light());
        s.sync_theme_globals();
        sync_backend_runtime_globals(&s);
        if dirty {
            s.save();
        }
        s
    }

    pub fn load_with_official() -> (Self, am_api::OfficialClientAccountInfo) {
        let mut s = Self::load_from_paths_raw(&Self::config_paths()).unwrap_or_default();
        s.window_corner_radius = s.window_corner_radius.clamp(0.0, 28.0);
        s.animation_speed = clamp_animation_speed(s.animation_speed);
        s.liquid_glass_refraction = if s.liquid_glass_refraction.is_finite() {
            s.liquid_glass_refraction.clamp(0.0, 1.8)
        } else {
            default_liquid_glass_refraction()
        };
        s.liquid_glass_dispersion = if s.liquid_glass_dispersion.is_finite() {
            s.liquid_glass_dispersion.clamp(0.0, 2.0)
        } else {
            default_liquid_glass_dispersion()
        };
        s.liquid_glass_opacity = clamp_liquid_glass_opacity(s.liquid_glass_opacity);
        s.liquid_glass_blur = clamp_liquid_glass_blur(s.liquid_glass_blur);
        s.custom_bg_dim = if s.custom_bg_dim.is_finite() {
            s.custom_bg_dim.clamp(0.0, 0.85)
        } else {
            default_custom_bg_dim()
        };
        s.custom_bg_blur = if s.custom_bg_blur.is_finite() {
            s.custom_bg_blur.clamp(0.0, 24.0)
        } else {
            default_custom_bg_blur()
        };
        s.custom_bg_scale = if s.custom_bg_scale.is_finite() {
            s.custom_bg_scale.clamp(
                crate::custom_bg::CUSTOM_BG_SCALE_MIN,
                crate::custom_bg::CUSTOM_BG_SCALE_MAX,
            )
        } else {
            default_custom_bg_scale()
        };
        s.custom_bg_offset_x = if s.custom_bg_offset_x.is_finite() {
            s.custom_bg_offset_x.clamp(
                -crate::custom_bg::CUSTOM_BG_OFFSET_MAX,
                crate::custom_bg::CUSTOM_BG_OFFSET_MAX,
            )
        } else {
            0.0
        };
        s.custom_bg_offset_y = if s.custom_bg_offset_y.is_finite() {
            s.custom_bg_offset_y.clamp(
                -crate::custom_bg::CUSTOM_BG_OFFSET_MAX,
                crate::custom_bg::CUSTOM_BG_OFFSET_MAX,
            )
        } else {
            0.0
        };
        s.sidebar_transparency = if s.sidebar_transparency.is_finite() {
            s.sidebar_transparency.clamp(0.0, 1.0)
        } else {
            0.0
        };
        s.liquid_glass_tint_alpha = GlassUserTint::clamped_alpha(s.liquid_glass_tint_alpha);
        s.frosted_glass_opacity = clamp_frosted_glass_opacity(s.frosted_glass_opacity);
        s.liquid_glass_opacity = clamp_liquid_glass_opacity(s.liquid_glass_opacity);
        s.liquid_glass_blur = clamp_liquid_glass_blur(s.liquid_glass_blur);
        s.frosted_glass_resolution = clamp_frosted_glass_resolution(s.frosted_glass_resolution);
        s.viz_custom_fps = s.viz_custom_fps.clamp(30, 360);
        s.lyrics_custom_fps = s.lyrics_custom_fps.clamp(30, 360);
        s.lyrics_backdrop = s.lyrics_backdrop.clamped();
        s.lyrics_backdrop_prev_rich_style = match s.lyrics_backdrop_style {
            d2d_renderer::LyricsBackdropStyle::Lightweight => {
                d2d_renderer::LyricsBackdropStyle::Blossom
            }
            other => other,
        };
        s.playback_volume = if s.playback_volume.is_finite() {
            s.playback_volume.clamp(0.0, 1.0)
        } else {
            default_playback_volume()
        };
        let official = am_api::detect_official_am_account();
        let mut dirty = false;

        // One-time migration for rebuilt iOS 26 optical Liquid Glass: enable by default on upgrade
        // while allowing users to toggle it off permanently afterwards.
        if !s.liquid_glass_v2_migrated {
            if s.ui_surface_style != UiSurfaceStyle::Solid {
                s.set_surface_style(UiSurfaceStyle::LiquidGlass);
            }
            s.liquid_glass_v2_migrated = true;
            dirty = true;
        }
        if !s.liquid_glass_dispersion_zero_migrated {
            s.liquid_glass_dispersion = 0.0;
            s.liquid_glass_dispersion_zero_migrated = true;
            dirty = true;
        }
        if !s.lyrics_quality_badge_default_off_migrated {
            s.lyrics_audio_quality_badge.enabled = false;
            s.lyrics_quality_badge_default_off_migrated = true;
            dirty = true;
        }

        // Auto-adopt official Apple Music desktop client's signed-in storefront when not manually overridden
        if !s.storefront_customized {
            if let Some(ref off_sf) = official.storefront {
                if !off_sf.is_empty() && s.storefront != *off_sf {
                    s.storefront = off_sf.clone();
                    dirty = true;
                }
            }
        }

        // Auto-import Media-User-Token & storefront from previous am-light installation if available
        if s.user_token.is_empty() && !s.token_cleared_by_user {
            let legacy = am_api::import_legacy_amlight_credentials();
            if let Some(tok) = legacy.user_token {
                if !tok.is_empty() {
                    s.user_token = tok;
                    dirty = true;
                }
            }
            if !s.storefront_customized && official.storefront.is_none() {
                if let Some(leg_sf) = legacy.storefront {
                    if !leg_sf.is_empty() && s.storefront != leg_sf {
                        s.storefront = leg_sf;
                        dirty = true;
                    }
                }
            }
        }

        am_agent::set_active_storefront(&s.storefront);
        i18n::set_active_language(s.language);
        Theme::set_light_mode(s.theme_mode.resolve_is_light());
        s.sync_theme_globals();
        sync_backend_runtime_globals(&s);
        if dirty {
            s.save();
        }
        (s, official)
    }

    pub fn load() -> Self {
        Self::load_with_official().0
    }

    pub fn save(&self) {
        am_agent::set_active_storefront(&self.storefront);
        i18n::set_active_language(self.language);
        sync_backend_runtime_globals(self);
        self.save_to_paths(&Self::config_paths());
    }
}

#[cfg(test)]
mod visual_render_tier_settings_tests {
    use super::*;

    #[test]
    fn legacy_settings_v2_json_defaults_visual_render_tier_to_eco() {
        // Legacy settings payload without `visual_render_tier` or emphasis-fx keys
        let legacy_json = r#"{
            "storefront": "cn",
            "liquid_glass_enabled": true,
            "lyrics_aurora_pipeline": "HighPrecision"
        }"#;
        let parsed: AppSettings =
            serde_json::from_str(legacy_json).expect("legacy settings_v2.json must deserialize");
        assert_eq!(
            parsed.lyrics_backdrop,
            crate::lyrics_backdrop_gpu::LyricsBackdropConfig::default()
        );
        assert_eq!(
            parsed.lyrics_backdrop_style,
            d2d_renderer::LyricsBackdropStyle::Blossom
        );
        assert_eq!(parsed.visual_render_tier, crate::VisualRenderTier::Eco);
        assert_eq!(
            AppSettings::default().visual_render_tier,
            VisualRenderTier::Eco
        );
        assert_eq!(VisualRenderTier::default(), VisualRenderTier::Eco);
        assert_eq!(VisualRenderTier::Lossless.label_zh(), "高");
        assert_eq!(VisualRenderTier::Balanced.label_zh(), "中");
        assert_eq!(VisualRenderTier::Eco.label_zh(), "低");
        assert_eq!(
            parsed.lyrics_tagged_emphasis_fx,
            LyricsEmphasisEffectConfig::all_on()
        );
        assert_eq!(
            parsed.lyrics_auto_emphasis_fx,
            LyricsEmphasisEffectConfig::glow_only()
        );
        assert!(!parsed.lyrics_auto_emphasis);
        assert_eq!(
            AppSettings::default().lyrics_tagged_emphasis_fx,
            LyricsEmphasisEffectConfig::all_on()
        );
        assert_eq!(
            AppSettings::default().lyrics_auto_emphasis_fx,
            LyricsEmphasisEffectConfig::glow_only()
        );
    }

    #[test]
    fn legacy_settings_with_auto_emphasis_enabled_preserves_full_effects() {
        // Legacy v0.3.0 config had `lyrics_auto_emphasis: true` without `lyrics_auto_emphasis_fx`:
        // must migrate to `all_on()` (glow + scale + float_lift) so existing users keep prior motion.
        let legacy_enabled = r#"{
            "storefront": "cn",
            "lyrics_auto_emphasis": true
        }"#;
        let parsed: AppSettings =
            serde_json::from_str(legacy_enabled).expect("legacy enabled auto_emphasis must parse");
        assert!(parsed.lyrics_auto_emphasis);
        assert_eq!(
            parsed.lyrics_auto_emphasis_fx,
            LyricsEmphasisEffectConfig::all_on()
        );
        assert_eq!(
            parsed.lyrics_tagged_emphasis_fx,
            LyricsEmphasisEffectConfig::all_on()
        );

        // Explicit user choice in new schema (`glow_only()` even with `lyrics_auto_emphasis: true`)
        // must NEVER be overwritten by legacy migration.
        let explicit_glow_only = r#"{
            "storefront": "cn",
            "lyrics_auto_emphasis": true,
            "lyrics_auto_emphasis_fx": { "glow": true, "scale": false, "float_lift": false }
        }"#;
        let parsed_explicit: AppSettings = serde_json::from_str(explicit_glow_only)
            .expect("explicit auto_emphasis_fx must parse");
        assert!(parsed_explicit.lyrics_auto_emphasis);
        assert_eq!(
            parsed_explicit.lyrics_auto_emphasis_fx,
            LyricsEmphasisEffectConfig::glow_only()
        );

        // Legacy config with `lyrics_auto_emphasis: false` keeps default `glow_only()` for new opt-in.
        let legacy_disabled = r#"{
            "storefront": "cn",
            "lyrics_auto_emphasis": false
        }"#;
        let parsed_off: AppSettings =
            serde_json::from_str(legacy_disabled).expect("legacy disabled must parse");
        assert!(!parsed_off.lyrics_auto_emphasis);
        assert_eq!(
            parsed_off.lyrics_auto_emphasis_fx,
            LyricsEmphasisEffectConfig::glow_only()
        );
    }

    #[test]
    fn app_settings_round_trips_all_three_visual_render_tiers() {
        let dir = std::env::temp_dir().join(format!(
            "amlight_tier_settings_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("settings_v2.json");

        for tier in crate::VisualRenderTier::all() {
            let mut s = AppSettings::default();
            s.visual_render_tier = tier;
            s.lyrics_tagged_emphasis_fx = LyricsEmphasisEffectConfig {
                glow: tier != VisualRenderTier::Eco,
                scale: true,
                float_lift: false,
            };
            s.lyrics_auto_emphasis_fx = LyricsEmphasisEffectConfig {
                glow: true,
                scale: tier == VisualRenderTier::Lossless,
                float_lift: tier == VisualRenderTier::Balanced,
            };

            let json = serde_json::to_string(&s).expect("serialize AppSettings");
            let from_str: AppSettings =
                serde_json::from_str(&json).expect("deserialize AppSettings");
            assert_eq!(from_str.visual_render_tier, tier);
            assert_eq!(
                from_str.lyrics_tagged_emphasis_fx,
                s.lyrics_tagged_emphasis_fx
            );
            assert_eq!(from_str.lyrics_auto_emphasis_fx, s.lyrics_auto_emphasis_fx);

            s.save_to_paths(&[file.clone()]);
            let from_disk = AppSettings::load_from_paths(&[file.clone()])
                .expect("load_from_paths must succeed");
            assert_eq!(from_disk.visual_render_tier, tier);
            assert_eq!(
                from_disk.lyrics_tagged_emphasis_fx,
                s.lyrics_tagged_emphasis_fx
            );
            assert_eq!(from_disk.lyrics_auto_emphasis_fx, s.lyrics_auto_emphasis_fx);
        }

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn lyrics_motion_v2_migration_defaults_new_lyrics_on_and_echo_off() {
        let old_json = serde_json::json!({
            "lyrics_blossom_motion": false,
            "lyrics_blossom_echo_mode": "Auto"
        });
        let migrated: AppSettings = serde_json::from_value(old_json).expect("migrate legacy json");
        assert!(migrated.lyrics_motion_v2_migrated);
        assert!(migrated.lyrics_blossom_motion);
        assert_eq!(
            migrated.lyrics_blossom_echo_mode,
            crate::lyrics_blossom::BlossomEchoMode::Off
        );

        let opt_out_json = serde_json::json!({
            "lyrics_motion_v2_migrated": true,
            "lyrics_blossom_motion": false,
            "lyrics_blossom_echo_mode": "Auto"
        });
        let kept: AppSettings = serde_json::from_value(opt_out_json).expect("keep user opt-out");
        assert!(!kept.lyrics_blossom_motion);
        assert_eq!(
            kept.lyrics_blossom_echo_mode,
            crate::lyrics_blossom::BlossomEchoMode::Auto
        );
    }
}

#[cfg(test)]
mod lenient_settings_load_tests {
    use super::*;

    fn scratch_file(tag: &str) -> (crate::paths::ScopedTestDataDir, PathBuf) {
        let guard = crate::paths::ScopedTestDataDir::temp_unique(tag);
        let dir = crate::paths::roaming_root().expect("test data dir");
        std::fs::create_dir_all(&dir).unwrap();
        (guard, dir.join("settings_v2.json"))
    }

    fn corrupt_copies(file: &std::path::Path) -> usize {
        std::fs::read_dir(file.parent().unwrap())
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().contains(".corrupt-"))
            .count()
    }

    #[test]
    fn one_unknown_value_only_resets_its_own_field() {
        let (_guard, file) = scratch_file("lenient_settings_enum");
        let mut s = AppSettings::default();
        s.storefront = "jp".into();
        s.skipped_update_version = "v9.9.9".into();
        s.lyrics_offsets = vec![("a".into(), 0.5), ("b".into(), -1.0)];
        let mut json = serde_json::to_value(&s).unwrap();
        json["visual_render_tier"] = serde_json::json!("from_a_newer_version");
        json["lyrics_offsets"][0] = serde_json::json!("broken");
        json["lyrics_tagged_emphasis_fx"]["glow"] = serde_json::json!("maybe");
        std::fs::write(&file, serde_json::to_vec(&json).unwrap()).unwrap();

        let loaded = AppSettings::load_from_paths(&[file.clone()]).expect("still loads");
        assert_eq!(loaded.storefront, "jp");
        assert_eq!(loaded.skipped_update_version, "v9.9.9");
        assert_eq!(loaded.visual_render_tier, AppSettings::default().visual_render_tier);
        assert_eq!(loaded.lyrics_offsets, vec![("b".to_string(), -1.0)]);
        assert_eq!(corrupt_copies(&file), 0);
    }

    #[test]
    fn a_byte_order_mark_does_not_reset_settings() {
        let json = serde_json::json!({ "storefront": "jp" }).to_string();
        let loaded = AppSettings::parse_lenient(format!("\u{feff}{json}").as_bytes());
        assert_eq!(loaded.map(|s| s.storefront).as_deref(), Some("jp"));
    }

    #[test]
    fn a_file_that_is_not_json_is_copied_and_copies_stay_limited() {
        let (_guard, file) = scratch_file("lenient_settings_corrupt");
        std::fs::write(&file, b"{\"storefront\": \"jp\", ").unwrap();
        assert!(AppSettings::load_from_paths(&[file.clone()]).is_none());
        assert_eq!(corrupt_copies(&file), 1);
        // The same content again needs no second copy.
        assert!(AppSettings::load_from_paths(&[file.clone()]).is_none());
        assert_eq!(corrupt_copies(&file), 1);
        for i in 0..6 {
            std::fs::write(&file, format!("broken {i}")).unwrap();
            let _ = AppSettings::load_from_paths(&[file.clone()]);
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!((1..=3).contains(&corrupt_copies(&file)));
        std::fs::write(&file, b"").unwrap();
        let before = corrupt_copies(&file);
        let _ = AppSettings::load_from_paths(&[file.clone()]);
        assert_eq!(corrupt_copies(&file), before);
    }

    #[test]
    fn a_debounced_save_waits_for_the_one_before_it() {
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::sync::{Arc, Mutex};
        let dirty = Arc::new(AtomicBool::new(true));
        let pending = Arc::new(Mutex::new(Some(1)));
        let written = Arc::new(Mutex::new(Vec::new()));
        let (d, p, w) = (Arc::clone(&dirty), Arc::clone(&pending), Arc::clone(&written));
        let (started_tx, started_rx) = std::sync::mpsc::channel();
        let slow = std::thread::spawn(move || {
            AppSettings::write_pending(&d, &p, |v| {
                started_tx.send(()).unwrap();
                std::thread::sleep(std::time::Duration::from_millis(60));
                w.lock().unwrap().push(v);
            });
        });
        started_rx.recv().unwrap();
        *pending.lock().unwrap() = Some(2);
        dirty.store(true, Ordering::Release);
        AppSettings::write_pending(&dirty, &pending, |v| written.lock().unwrap().push(v));
        assert_eq!(*written.lock().unwrap(), [1, 2]);
        AppSettings::write_pending(&dirty, &pending, |v| written.lock().unwrap().push(v));
        assert_eq!(written.lock().unwrap().len(), 2);
        slow.join().unwrap();
    }
}
