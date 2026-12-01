use crate::theme::Color;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
pub enum PlaybackBackend {
    /// Apple Music 原生内置播放服务 (`AMPLibraryAgent`) / 官方桌面端
    #[default]
    AppleMusicNative,
    /// 网页版 Apple Music (Edge MusicKit JS v3 引擎，免装商店版客户端)
    AppleMusicWeb,
    /// 网易云音乐 (原生 MediaFoundation + WASAPI 直出播放，支持扫码登录与 YRC 逐字歌词)
    NetEase,
    /// QQ 音乐 (原生 MediaFoundation + WASAPI 直出播放，支持巅峰榜/电台与 Cookie 高音质)
    QQMusic,
    /// 本地硬盘与 NAS 曲库 (SMB / WebDAV / Subsonic / Navidrome，原生 MediaFoundation + WASAPI 直出)
    Local,
    /// B 站纯音频流播放 (仅拉取 DASH 音频轨，适合 ASMR、白噪音、故事电台与多 P 合集)
    Bilibili,
    /// Spotify 网页播放引擎 (实验性：内置 Edge Widevine 网页播放器 + Spotify Web API)
    Spotify,
    /// 通用外置播放器接管 (Windows SMTC：兼容任意桌面/网页播放器 + 歌词与可视化)
    ExternalSmtc,
}

impl PlaybackBackend {
    pub const ALL: [PlaybackBackend; 8] = [
        PlaybackBackend::AppleMusicNative,
        PlaybackBackend::AppleMusicWeb,
        PlaybackBackend::NetEase,
        PlaybackBackend::QQMusic,
        PlaybackBackend::Local,
        PlaybackBackend::Bilibili,
        PlaybackBackend::Spotify,
        PlaybackBackend::ExternalSmtc,
    ];

    pub fn short_label(self) -> &'static str {
        match self {
            Self::AppleMusicNative => "Apple Music 原生",
            Self::AppleMusicWeb => "Apple Music 网页",
            Self::NetEase => "网易云音乐",
            Self::QQMusic => "QQ 音乐",
            Self::Local => "本地与 NAS",
            Self::Bilibili => "B 站音频",
            Self::Spotify => "Spotify (实验性)",
            Self::ExternalSmtc => "外置 SMTC",
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            Self::AppleMusicNative => "Apple Music",
            Self::AppleMusicWeb => "Apple Music 网页版",
            Self::NetEase => "网易云音乐",
            Self::QQMusic => "QQ 音乐",
            Self::Local => "本地与 NAS",
            Self::Bilibili => "B 站音频",
            Self::Spotify => "Spotify (实验性)",
            Self::ExternalSmtc => "外置媒体接管",
        }
    }

    pub fn mode_tag(self) -> &'static str {
        match self {
            Self::AppleMusicNative => "agent",
            Self::AppleMusicWeb => "web-am",
            Self::NetEase => "netease",
            Self::QQMusic => "qqmusic",
            Self::Local => "local",
            Self::Bilibili => "bilibili",
            Self::Spotify => "spotify",
            Self::ExternalSmtc => "smtc",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Self::AppleMusicNative => "通过本机 Apple Music 后台服务播放 Hi-Res / 无损 ALAC，主页与资料库同步官方目录",
            Self::AppleMusicWeb => "通过内置 Edge MusicKit JS 网页引擎播放 Apple Music 完整曲库与电台，无需微软商店原版客户端",
            Self::NetEase => "原生流媒体解码直出，主页/发现/电台/搜索全面切换为网易云曲库，支持内置扫码登录与 YRC 逐字歌词",
            Self::QQMusic => "原生流媒体解码直出，主页/发现/电台/搜索全面切换为 QQ 音乐巅峰榜与歌单，支持 Cookie 解锁高音质",
            Self::Local => "播放本机硬盘、SMB 共享 (\\\\nas\\share)、WebDAV 与 Subsonic/Navidrome 曲库，原生 MediaFoundation + WASAPI 直出",
            Self::Bilibili => "仅提取纯音频流播放（不下载视频画面），适合 ASMR、白噪音、故事电台与多 P 合集，支持扫码同步收藏夹",
            Self::Spotify => "实验性功能：通过内置 Edge 网页引擎（Widevine）与 Spotify Web API 播放与控制曲库，目前处于测试阶段，可能存在较多 Bug",
            Self::ExternalSmtc => "只读/控制当前系统正在播放的任意音乐软件（Spotify / 客户端 / 浏览器），专注歌词与音频可视化",
        }
    }

    pub fn accent_color(self) -> Color {
        match self {
            Self::AppleMusicNative | Self::AppleMusicWeb => Color::rgba(250, 45, 72, 1.0),
            Self::NetEase => Color::rgba(236, 65, 65, 1.0),
            Self::QQMusic => Color::rgba(34, 197, 94, 1.0),
            Self::Local => Color::rgba(20, 184, 166, 1.0),
            Self::Bilibili => Color::rgba(251, 114, 153, 1.0),
            Self::Spotify => Color::rgba(29, 185, 84, 1.0),
            Self::ExternalSmtc => Color::rgba(56, 189, 248, 1.0),
        }
    }

    pub fn is_apple_music(self) -> bool {
        matches!(self, Self::AppleMusicNative | Self::AppleMusicWeb)
    }

    pub fn uses_native_stream_player(self) -> bool {
        matches!(self, Self::NetEase | Self::QQMusic | Self::Local | Self::Bilibili)
    }

    pub fn supports_motion_artwork(self) -> bool {
        self.is_apple_music()
    }

    pub fn search_placeholder(self) -> &'static str {
        match self {
            Self::AppleMusicNative | Self::AppleMusicWeb => "搜索 Apple Music",
            Self::NetEase => "搜索网易云歌曲、专辑、歌单",
            Self::QQMusic => "搜索 QQ 音乐歌曲、专辑、歌单",
            Self::Local => "搜索本地与 NAS 歌曲、专辑、艺人、目录",
            Self::Bilibili => "搜索 B 站音频，或粘贴 BV 号 / b23.tv / 收藏夹 / UP 主链接",
            Self::Spotify => "搜索 Spotify 歌曲、专辑、艺人，或粘贴 Spotify 链接",
            Self::ExternalSmtc => "搜索曲库（切换对应后端播放）",
        }
    }

    pub fn home_heading(self) -> &'static str {
        match self {
            Self::AppleMusicNative | Self::AppleMusicWeb => "主页",
            Self::NetEase => "网易云 · 发现主页",
            Self::QQMusic => "QQ 音乐 · 推荐主页",
            Self::Local => "本地与 NAS 音乐库",
            Self::Bilibili => "B 站音频 · 助眠与电台",
            Self::Spotify => "Spotify (实验性) · 主页",
            Self::ExternalSmtc => "主页",
        }
    }

    pub fn browse_heading(self) -> &'static str {
        match self {
            Self::AppleMusicNative | Self::AppleMusicWeb => "新发现",
            Self::NetEase => "新碟与热歌广场",
            Self::QQMusic => "新碟首发与广场",
            Self::Local => "目录与网络源",
            Self::Bilibili => "ASMR · 白噪音 · 故事电台",
            Self::Spotify => "Spotify · 发现与新发行",
            Self::ExternalSmtc => "新发现",
        }
    }

    pub fn radio_heading(self) -> &'static str {
        match self {
            Self::AppleMusicNative | Self::AppleMusicWeb => "广播",
            Self::NetEase => "私人 FM 与电台",
            Self::QQMusic => "QQ 音乐电台",
            Self::Local => "本地随机漫游",
            Self::Bilibili => "B 站声音电台",
            Self::Spotify => "Spotify · 随心听",
            Self::ExternalSmtc => "广播",
        }
    }

    pub fn next_backend(self) -> Self {
        match self {
            Self::AppleMusicNative => Self::AppleMusicWeb,
            Self::AppleMusicWeb => Self::NetEase,
            Self::NetEase => Self::QQMusic,
            Self::QQMusic => Self::Local,
            Self::Local => Self::Bilibili,
            Self::Bilibili => Self::Spotify,
            Self::Spotify => Self::ExternalSmtc,
            Self::ExternalSmtc => Self::AppleMusicNative,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum NetEaseQuality {
    Standard,
    #[default]
    ExHigh,
    Lossless,
    HiRes,
}

impl NetEaseQuality {
    pub const ALL: [NetEaseQuality; 4] = [
        NetEaseQuality::Standard,
        NetEaseQuality::ExHigh,
        NetEaseQuality::Lossless,
        NetEaseQuality::HiRes,
    ];

    pub fn api_level(self) -> &'static str {
        match self {
            Self::Standard => "standard",
            Self::ExHigh => "exhigh",
            Self::Lossless => "lossless",
            Self::HiRes => "hires",
        }
    }

    pub fn bitrate_param(self) -> u32 {
        match self {
            Self::Standard => 128_000,
            Self::ExHigh => 320_000,
            Self::Lossless => 999_000,
            Self::HiRes => 1_999_000,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Standard => "标准 128k",
            Self::ExHigh => "极高 320k",
            Self::Lossless => "无损 FLAC",
            Self::HiRes => "Hi-Res 无损",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum QQQuality {
    M4a,
    Mp3_128,
    #[default]
    Mp3_320,
    Flac,
}

impl QQQuality {
    pub const ALL: [QQQuality; 4] = [
        QQQuality::M4a,
        QQQuality::Mp3_128,
        QQQuality::Mp3_320,
        QQQuality::Flac,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::M4a => "M4A 标准",
            Self::Mp3_128 => "MP3 128k",
            Self::Mp3_320 => "HQ 320k",
            Self::Flac => "SQ 无损 FLAC",
        }
    }

    /// Ordered fallback chain `(prefix, ext, label, nominal_kbps)` so VIP-gated qualities degrade smoothly.
    pub fn fallback_chain(self) -> &'static [(&'static str, &'static str, &'static str, u32)] {
        match self {
            Self::Flac => &[
                ("F000", "flac", "SQ 无损 FLAC", 960),
                ("M800", "mp3", "HQ 320k MP3", 320),
                ("M500", "mp3", "标准 128k MP3", 128),
                ("C400", "m4a", "M4A 96k", 96),
            ],
            Self::Mp3_320 => &[
                ("M800", "mp3", "HQ 320k MP3", 320),
                ("M500", "mp3", "标准 128k MP3", 128),
                ("C400", "m4a", "M4A 96k", 96),
            ],
            Self::Mp3_128 => &[
                ("M500", "mp3", "标准 128k MP3", 128),
                ("C400", "m4a", "M4A 96k", 96),
            ],
            Self::M4a => &[
                ("C400", "m4a", "M4A 96k", 96),
                ("M500", "mp3", "标准 128k MP3", 128),
            ],
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum BilibiliQuality {
    Low64k,
    Standard132k,
    #[default]
    High192k,
    HiResFlac,
}

impl BilibiliQuality {
    pub const ALL: [BilibiliQuality; 4] = [
        BilibiliQuality::Low64k,
        BilibiliQuality::Standard132k,
        BilibiliQuality::High192k,
        BilibiliQuality::HiResFlac,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Low64k => "省流 64k",
            Self::Standard132k => "标准 132k",
            Self::High192k => "极高 192k",
            Self::HiResFlac => "无损 FLAC · 杜比",
        }
    }

    pub fn short_label(self) -> &'static str {
        match self {
            Self::Low64k => "省流",
            Self::Standard132k => "标准",
            Self::High192k => "极高",
            Self::HiResFlac => "无损",
        }
    }

    pub fn preferred_dash_id(self) -> u32 {
        match self {
            Self::Low64k => 30216,
            Self::Standard132k => 30232,
            Self::High192k => 30280,
            Self::HiResFlac => 30251,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum LocalSourceKind {
    #[default]
    LocalFolder,
    SmbShare,
    WebDav,
    Subsonic,
}

impl LocalSourceKind {
    pub const ALL: [LocalSourceKind; 4] = [
        LocalSourceKind::LocalFolder,
        LocalSourceKind::SmbShare,
        LocalSourceKind::WebDav,
        LocalSourceKind::Subsonic,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::LocalFolder => "本地文件夹",
            Self::SmbShare => "SMB 共享",
            Self::WebDav => "WebDAV",
            Self::Subsonic => "Subsonic / Navidrome",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LocalNasSource {
    pub id: String,
    pub name: String,
    pub kind: LocalSourceKind,
    pub path_or_url: String,
    pub username: String,
    pub password: String,
    pub enabled: bool,
    pub recursive: bool,
}

/// Resolved direct-playable audio stream metadata returned by NetEase / QQ Music / Local & NAS / Bilibili resolvers.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ResolvedAudioStream {
    pub url: String,
    pub referer: String,
    pub cookie: Option<String>,
    pub file_ext: String,
    pub quality_label: String,
    pub nominal_bitrate_kbps: u32,
    pub is_trial: bool,
    #[serde(default)]
    pub codec: String,
    #[serde(default)]
    pub extra_headers: Vec<(String, String)>,
    #[serde(default)]
    pub fallback_urls: Vec<String>,
    #[serde(default)]
    pub local_path: Option<String>,
    #[serde(default)]
    pub use_range_stream: bool,
}

#[derive(Clone, Debug, Default)]
pub struct NetEaseQrState {
    pub unikey: String,
    pub qr_url: String,
    /// Flattened `(width, modules_bool)` rendered natively via Direct2D rectangles!
    pub qr_width: usize,
    pub qr_modules: Vec<bool>,
    pub status_code: i64, // 800 expired, 801 waiting, 802 scanned, 803 logged in
    pub status_text: String,
}

#[derive(Clone, Debug, Default)]
pub struct WebAmStatus {
    pub running: bool,
    pub ready: bool,
    pub authorized: bool,
    pub window_visible: bool,
    pub storefront: String,
    pub status_text: String,
}

/// Bitmask flags representing distinguishing release/edition qualifiers across track and album names.
pub const EDITION_TAG_LIVE: u32 = 1 << 0;
pub const EDITION_TAG_VEVO: u32 = 1 << 1;
pub const EDITION_TAG_ACOUSTIC: u32 = 1 << 2;
pub const EDITION_TAG_UNPLUGGED: u32 = 1 << 3;
pub const EDITION_TAG_DELUXE: u32 = 1 << 4;
pub const EDITION_TAG_EDITION: u32 = 1 << 5;
pub const EDITION_TAG_REMIX: u32 = 1 << 6;
pub const EDITION_TAG_SESSION: u32 = 1 << 7;
pub const EDITION_TAG_CONCERT: u32 = 1 << 8;
pub const EDITION_TAG_TOUR: u32 = 1 << 9;
pub const EDITION_TAG_INSTRUMENTAL: u32 = 1 << 10;
pub const EDITION_TAG_KARAOKE: u32 = 1 << 11;
pub const EDITION_TAG_SOUNDTRACK: u32 = 1 << 12;
pub const EDITION_TAG_OST: u32 = 1 << 13;
pub const EDITION_TAG_DEMO: u32 = 1 << 14;
pub const EDITION_TAG_EP: u32 = 1 << 15;
pub const EDITION_TAG_SINGLE: u32 = 1 << 16;

#[inline]
fn fold_fullwidth_char(ch: char) -> char {
    match ch {
        '\u{3000}' => ' ',
        '\u{FF01}'..='\u{FF5E}' => char::from_u32(ch as u32 - 0xFEE0).unwrap_or(ch),
        _ => ch,
    }
}

/// Normalizes a title or album name for strict edition-preserving comparison:
/// - Folds fullwidth ASCII and ideographic space to ASCII
/// - Case-folds Unicode letters
/// - Normalizes apostrophes/quotes (omitting apostrophes so `Don't` == `Don’t`) and treats
///   punctuation/brackets/dashes as single-space token separators WITHOUT stripping words inside
///   `(...)` / `[...]` / `（...）` / `【...】` or `- EP` / `- Single` suffixes.
pub fn normalize_edition_preserving_text(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut pending_space = false;

    for ch in raw.chars() {
        let folded = fold_fullwidth_char(ch);
        if matches!(
            folded,
            '\'' | '\u{2018}' | '\u{2019}' | '\u{2032}' | '\u{02BC}' | '`'
        ) {
            continue;
        }
        for lc in folded.to_lowercase() {
            if lc.is_alphanumeric() {
                if pending_space && !out.is_empty() {
                    out.push(' ');
                }
                pending_space = false;
                out.push(lc);
            } else {
                pending_space = true;
            }
        }
    }

    if out.is_empty() {
        raw.trim().to_lowercase()
    } else {
        out
    }
}

/// Extracts a bitmask of distinguishing edition/release qualifiers (`live`, `vevo`, `acoustic`,
/// `unplugged`, `deluxe`, `edition`, `remix`/`remixed`, `session`/`sessions`, `concert`, `tour`,
/// `instrumental`, `karaoke`, `soundtrack`, `ost`, `demo`, `ep`, `single`, and CJK equivalents).
///
/// ASCII qualifiers are matched on ASCII-alphanumeric word boundaries (preventing false hits on
/// `"alive"`, `"deep"`, `"ghost"`, `"demon"`, etc., while still extracting `"live"` from `"Live版"`).
pub fn edition_tag_mask(raw: &str) -> u32 {
    let mut mask = 0u32;
    let mut ascii_tok = String::new();
    let flush_ascii = |tok: &mut String, mask: &mut u32| {
        if tok.is_empty() {
            return;
        }
        match tok.as_str() {
            "live" => *mask |= EDITION_TAG_LIVE,
            "vevo" => *mask |= EDITION_TAG_VEVO,
            "acoustic" => *mask |= EDITION_TAG_ACOUSTIC,
            "unplugged" => *mask |= EDITION_TAG_UNPLUGGED,
            "deluxe" => *mask |= EDITION_TAG_DELUXE,
            "edition" => *mask |= EDITION_TAG_EDITION,
            "remix" | "remixed" | "remixes" => *mask |= EDITION_TAG_REMIX,
            "session" | "sessions" => *mask |= EDITION_TAG_SESSION,
            "concert" => *mask |= EDITION_TAG_CONCERT,
            "tour" => *mask |= EDITION_TAG_TOUR,
            "instrumental" => *mask |= EDITION_TAG_INSTRUMENTAL,
            "karaoke" => *mask |= EDITION_TAG_KARAOKE,
            "soundtrack" => *mask |= EDITION_TAG_SOUNDTRACK,
            "ost" => *mask |= EDITION_TAG_OST,
            "demo" => *mask |= EDITION_TAG_DEMO,
            "ep" => *mask |= EDITION_TAG_EP,
            "single" => *mask |= EDITION_TAG_SINGLE,
            _ => {}
        }
        tok.clear();
    };

    for ch in raw.chars() {
        let folded = fold_fullwidth_char(ch);
        if folded.is_ascii_alphanumeric() {
            ascii_tok.push(folded.to_ascii_lowercase());
        } else {
            flush_ascii(&mut ascii_tok, &mut mask);
        }
    }
    flush_ascii(&mut ascii_tok, &mut mask);

    if raw.contains("现场") || raw.contains("現場") {
        mask |= EDITION_TAG_LIVE;
    }
    if raw.contains("演唱会") || raw.contains("演唱會") {
        mask |= EDITION_TAG_CONCERT;
    }
    if raw.contains("不插电") || raw.contains("不插電") {
        mask |= EDITION_TAG_UNPLUGGED;
    }
    if raw.contains("伴奏") || raw.contains("纯音乐") || raw.contains("純音樂") {
        mask |= EDITION_TAG_INSTRUMENTAL;
    }
    if raw.contains("豪华版") || raw.contains("豪華版") {
        mask |= EDITION_TAG_DELUXE;
    }
    mask
}

fn has_ascii_word(raw: &str, target_lower: &str) -> bool {
    let mut tok = String::new();
    for ch in raw.chars() {
        let folded = fold_fullwidth_char(ch);
        if folded.is_ascii_alphanumeric() {
            tok.push(folded.to_ascii_lowercase());
        } else if !tok.is_empty() {
            if tok == target_lower {
                return true;
            }
            tok.clear();
        }
    }
    tok == target_lower
}

/// Normalizes a song title or artist name for accurate cross-platform playlist transfer matching:
/// lowercases ASCII, folds common CJK/fullwidth punctuation, strips parenthetical decorations like
/// `(feat. ...)` / `（Live）`, and collapses whitespace.
pub fn normalize_match_text(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut depth_paren = 0u32;
    for ch in raw.chars() {
        match ch {
            '(' | '（' | '[' | '【' => {
                depth_paren = depth_paren.saturating_add(1);
                continue;
            }
            ')' | '）' | ']' | '】' => {
                depth_paren = depth_paren.saturating_sub(1);
                continue;
            }
            _ if depth_paren > 0 => continue,
            _ => {}
        }
        let lower = ch.to_ascii_lowercase();
        if lower.is_alphanumeric() || ('\u{4e00}'..='\u{9fff}').contains(&lower) || ('\u{3040}'..='\u{30ff}').contains(&lower) || ('\u{ac00}'..='\u{d7af}').contains(&lower) {
            out.push(lower);
        }
    }
    if out.is_empty() {
        raw.trim().to_ascii_lowercase()
    } else {
        out
    }
}

/// Scores how well a candidate track on a target platform matches a source track during
/// cross-platform playlist transfer (`>= 0.55` is a solid match; higher is better).
pub fn match_track_score(
    src_title: &str,
    src_artist: &str,
    src_dur: f64,
    cand_title: &str,
    cand_artist: &str,
    cand_dur: f64,
) -> f32 {
    let st = normalize_match_text(src_title);
    let ct = normalize_match_text(cand_title);
    if st.is_empty() || ct.is_empty() {
        return 0.0;
    }

    let mut score = if st == ct {
        0.65f32
    } else if ct.contains(&st) || st.contains(&ct) {
        let min_l = st.chars().count().min(ct.chars().count()) as f32;
        let max_l = st.chars().count().max(ct.chars().count()).max(1) as f32;
        0.42 + 0.18 * (min_l / max_l)
    } else {
        // Character overlap ratio
        let st_chars: Vec<char> = st.chars().collect();
        let ct_chars: Vec<char> = ct.chars().collect();
        let hits = st_chars.iter().filter(|c| ct_chars.contains(c)).count() as f32;
        let denom = st_chars.len().max(ct_chars.len()).max(1) as f32;
        0.45 * (hits / denom)
    };

    let sa = normalize_match_text(src_artist);
    let ca = normalize_match_text(cand_artist);
    if !sa.is_empty() && !ca.is_empty() {
        if sa == ca || ca.contains(&sa) || sa.contains(&ca) {
            score += 0.28;
        } else {
            // Check individual artist tokens split by `/`, `,`, `&`, `、`
            let src_parts: Vec<String> = src_artist
                .split(&['/', ',', '&', '、', '，'][..])
                .map(normalize_match_text)
                .filter(|s| !s.is_empty())
                .collect();
            let cand_parts: Vec<String> = cand_artist
                .split(&['/', ',', '&', '、', '，'][..])
                .map(normalize_match_text)
                .filter(|s| !s.is_empty())
                .collect();
            if src_parts
                .iter()
                .any(|sp| cand_parts.iter().any(|cp| cp == sp || cp.contains(sp) || sp.contains(cp)))
            {
                score += 0.24;
            }
        }
    }

    if src_dur > 10.0 && cand_dur > 10.0 {
        let diff = (src_dur - cand_dur).abs();
        if diff <= 3.5 {
            score += 0.12;
        } else if diff <= 8.0 {
            score += 0.06;
        } else if diff > 25.0 {
            score -= 0.18;
        }
    }

    // Bidirectionally penalize edition mismatches (DJ/remix/instrumental/karaoke/cover/live/
    // vevo/acoustic/unplugged/session/demo) in BOTH directions so live/remix/acoustic tracks
    // never tie with studio versions and studio tracks never tie with live/remix/acoustic ones.
    let src_tags = edition_tag_mask(src_title);
    let cand_tags = edition_tag_mask(cand_title);

    if has_ascii_word(src_title, "dj") != has_ascii_word(cand_title, "dj") {
        score -= 0.25;
    }
    if ((src_tags ^ cand_tags) & EDITION_TAG_REMIX) != 0 {
        score -= 0.25;
    }
    if ((src_tags ^ cand_tags) & EDITION_TAG_INSTRUMENTAL) != 0 {
        score -= 0.25;
    }
    if ((src_tags ^ cand_tags) & EDITION_TAG_KARAOKE) != 0 {
        score -= 0.25;
    }
    let src_cover = has_ascii_word(src_title, "cover") || src_title.contains("翻唱");
    let cand_cover = has_ascii_word(cand_title, "cover") || cand_title.contains("翻唱");
    if src_cover != cand_cover {
        score -= 0.25;
    }

    let src_live = (src_tags & (EDITION_TAG_LIVE | EDITION_TAG_CONCERT)) != 0;
    let cand_live = (cand_tags & (EDITION_TAG_LIVE | EDITION_TAG_CONCERT)) != 0;
    if src_live != cand_live {
        score -= 0.15;
    }
    if ((src_tags ^ cand_tags) & EDITION_TAG_VEVO) != 0 {
        score -= 0.15;
    }
    let src_acoustic = (src_tags & (EDITION_TAG_ACOUSTIC | EDITION_TAG_UNPLUGGED)) != 0;
    let cand_acoustic = (cand_tags & (EDITION_TAG_ACOUSTIC | EDITION_TAG_UNPLUGGED)) != 0;
    if src_acoustic != cand_acoustic {
        score -= 0.15;
    }
    if ((src_tags ^ cand_tags) & EDITION_TAG_SESSION) != 0 {
        score -= 0.12;
    }
    if ((src_tags ^ cand_tags) & EDITION_TAG_DEMO) != 0 {
        score -= 0.12;
    }

    score.clamp(0.0, 1.15)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edition_preserving_normalizer_retains_qualifiers_and_folds_punctuation() {
        assert_eq!(
            normalize_edition_preserving_text("Positions (Deluxe)"),
            normalize_edition_preserving_text("positions（Deluxe）")
        );
        assert_eq!(
            normalize_edition_preserving_text("Positions (Vevo Live Performances) - EP"),
            normalize_edition_preserving_text("Positions (Vevo Live Performances) – EP")
        );
        assert_eq!(
            normalize_edition_preserving_text("1989 (Taylor's Version)"),
            normalize_edition_preserving_text("1989 (Taylor’s Version)")
        );
        assert_ne!(
            normalize_edition_preserving_text("Positions"),
            normalize_edition_preserving_text("Positions (Deluxe)")
        );
        assert_ne!(
            normalize_edition_preserving_text("Positions (Vevo Live Performances) - EP"),
            normalize_edition_preserving_text("Positions")
        );
        assert_ne!(
            normalize_edition_preserving_text("Midnights"),
            normalize_edition_preserving_text("Midnights (3am Edition)")
        );
        assert_ne!(
            normalize_edition_preserving_text("叶惠美"),
            normalize_edition_preserving_text("叶惠美（豪华版）")
        );
    }

    #[test]
    fn edition_tag_mask_extracts_all_qualifiers_without_substring_false_positives() {
        let vevo_ep = edition_tag_mask("Positions (Vevo Live Performances) - EP");
        assert_ne!(vevo_ep & EDITION_TAG_VEVO, 0);
        assert_ne!(vevo_ep & EDITION_TAG_LIVE, 0);
        assert_ne!(vevo_ep & EDITION_TAG_EP, 0);
        assert_eq!(vevo_ep & EDITION_TAG_DELUXE, 0);

        let live_track = edition_tag_mask("safety net (feat. Ty Dolla $ign) [live from Vevo]");
        assert_ne!(live_track & EDITION_TAG_LIVE, 0);
        assert_ne!(live_track & EDITION_TAG_VEVO, 0);
        assert_eq!(edition_tag_mask("safety net (feat. Ty Dolla $ign)"), 0);

        // CJK + mixed CJK/ASCII tokens
        assert_ne!(edition_tag_mask("晴天 (Live版)") & EDITION_TAG_LIVE, 0);
        assert_ne!(edition_tag_mask("七里香 (现场)") & EDITION_TAG_LIVE, 0);
        assert_ne!(edition_tag_mask("地表最強演唱會") & EDITION_TAG_CONCERT, 0);
        assert_ne!(edition_tag_mask("情歌（不插电）") & EDITION_TAG_UNPLUGGED, 0);
        assert_ne!(edition_tag_mask("晴天（伴奏）") & EDITION_TAG_INSTRUMENTAL, 0);
        assert_ne!(edition_tag_mask("夜曲 (纯音乐)") & EDITION_TAG_INSTRUMENTAL, 0);
        assert_ne!(edition_tag_mask("叶惠美（豪华版）") & EDITION_TAG_DELUXE, 0);
        assert_ne!(edition_tag_mask("Song (Remixed)") & EDITION_TAG_REMIX, 0);
        assert_ne!(edition_tag_mask("Abbey Road Sessions") & EDITION_TAG_SESSION, 0);

        // Word-boundary protection: normal English words must not false-trigger
        assert_eq!(edition_tag_mask("Alive and Deep Ghost Demon"), 0);
        assert_eq!(edition_tag_mask("Deliver Keep Detour"), 0);
    }

    #[test]
    fn match_track_score_penalizes_edition_mismatches_bidirectionally() {
        let live_title = "safety net (feat. Ty Dolla $ign) [live from Vevo]";
        let studio_title = "safety net (feat. Ty Dolla $ign)";

        // Live source must prefer live candidate over studio candidate (even when duration is within 3.5s)
        let live_to_live =
            match_track_score(live_title, "Ariana Grande", 211.9, live_title, "Ariana Grande", 211.9);
        let live_to_studio =
            match_track_score(live_title, "Ariana Grande", 211.9, studio_title, "Ariana Grande", 208.5);
        assert!(
            live_to_live > live_to_studio + 0.25,
            "live source must penalize studio candidate: live={live_to_live}, studio={live_to_studio}"
        );

        // Studio source must equally penalize live candidate
        let studio_to_studio = match_track_score(
            studio_title,
            "Ariana Grande",
            208.5,
            studio_title,
            "Ariana Grande",
            208.5,
        );
        let studio_to_live = match_track_score(
            studio_title,
            "Ariana Grande",
            208.5,
            live_title,
            "Ariana Grande",
            211.9,
        );
        assert!((live_to_studio - studio_to_live).abs() < 1e-5);
        assert!(studio_to_studio > studio_to_live + 0.25);

        // Bidirectional remix / acoustic / instrumental penalties
        let remix_to_studio = match_track_score(
            "Positions (Remix)",
            "Ariana Grande",
            172.0,
            "Positions",
            "Ariana Grande",
            172.0,
        );
        let studio_to_remix = match_track_score(
            "Positions",
            "Ariana Grande",
            172.0,
            "Positions (Remix)",
            "Ariana Grande",
            172.0,
        );
        assert!((remix_to_studio - studio_to_remix).abs() < 1e-5);
        assert!(remix_to_studio < 0.85);

        let acoustic_to_studio = match_track_score(
            "Hello (Acoustic)",
            "Adele",
            295.0,
            "Hello",
            "Adele",
            295.0,
        );
        let studio_to_acoustic = match_track_score(
            "Hello",
            "Adele",
            295.0,
            "Hello (Acoustic)",
            "Adele",
            295.0,
        );
        assert!((acoustic_to_studio - studio_to_acoustic).abs() < 1e-5);
        assert!(acoustic_to_studio < 0.95);
    }

    #[test]
    fn playback_backend_cycle_and_native_stream_flags() {
        assert_eq!(PlaybackBackend::ALL.len(), 8);
        let mut cur = PlaybackBackend::AppleMusicNative;
        for expected in PlaybackBackend::ALL {
            assert_eq!(cur, expected);
            assert!(!cur.short_label().is_empty());
            assert!(!cur.display_name().is_empty());
            assert!(!cur.mode_tag().is_empty());
            assert!(!cur.description().is_empty());
            assert!(!cur.search_placeholder().is_empty());
            assert!(!cur.home_heading().is_empty());
            assert!(!cur.browse_heading().is_empty());
            assert!(!cur.radio_heading().is_empty());
            cur = cur.next_backend();
        }
        assert_eq!(cur, PlaybackBackend::AppleMusicNative);

        assert!(PlaybackBackend::NetEase.uses_native_stream_player());
        assert!(PlaybackBackend::QQMusic.uses_native_stream_player());
        assert!(PlaybackBackend::Local.uses_native_stream_player());
        assert!(PlaybackBackend::Bilibili.uses_native_stream_player());
        assert!(!PlaybackBackend::AppleMusicNative.uses_native_stream_player());
        assert!(!PlaybackBackend::AppleMusicWeb.uses_native_stream_player());
        assert!(!PlaybackBackend::Spotify.uses_native_stream_player());
        assert!(!PlaybackBackend::ExternalSmtc.uses_native_stream_player());

        assert!(!PlaybackBackend::Spotify.is_apple_music());
        assert!(!PlaybackBackend::Spotify.supports_motion_artwork());
        assert_eq!(PlaybackBackend::Local.mode_tag(), "local");
        assert_eq!(PlaybackBackend::Bilibili.mode_tag(), "bilibili");
        assert_eq!(PlaybackBackend::Spotify.mode_tag(), "spotify");
        assert_eq!(PlaybackBackend::Spotify.short_label(), "Spotify (实验性)");
        assert_eq!(PlaybackBackend::Spotify.display_name(), "Spotify (实验性)");
        assert_eq!(
            PlaybackBackend::Spotify.home_heading(),
            "Spotify (实验性) · 主页"
        );
        assert_eq!(
            PlaybackBackend::Spotify.browse_heading(),
            "Spotify · 发现与新发行"
        );
        assert_eq!(PlaybackBackend::Spotify.radio_heading(), "Spotify · 随心听");
        assert_eq!(
            PlaybackBackend::Spotify.accent_color(),
            Color::rgba(29, 185, 84, 1.0)
        );
    }

    #[test]
    fn bilibili_quality_and_local_nas_source_defaults() {
        assert_eq!(BilibiliQuality::ALL.len(), 4);
        assert_eq!(BilibiliQuality::default(), BilibiliQuality::High192k);
        assert_eq!(BilibiliQuality::Low64k.preferred_dash_id(), 30216);
        assert_eq!(BilibiliQuality::Standard132k.preferred_dash_id(), 30232);
        assert_eq!(BilibiliQuality::High192k.preferred_dash_id(), 30280);
        assert_eq!(BilibiliQuality::HiResFlac.preferred_dash_id(), 30251);
        assert_eq!(BilibiliQuality::HiResFlac.short_label(), "无损");

        let src: LocalNasSource = serde_json::from_str(r#"{"id":"s1","path_or_url":"\\\\nas\\music"}"#)
            .expect("LocalNasSource serde default");
        assert_eq!(src.id, "s1");
        assert_eq!(src.kind, LocalSourceKind::LocalFolder);
        assert!(!src.enabled);
        assert_eq!(LocalSourceKind::Subsonic.label(), "Subsonic / Navidrome");

        let legacy_stream: ResolvedAudioStream = serde_json::from_str(
            r#"{"url":"https://example.com/a.m4a","referer":"","cookie":null,"file_ext":"m4a","quality_label":"192k","nominal_bitrate_kbps":192,"is_trial":false}"#,
        )
        .expect("ResolvedAudioStream serde default");
        assert!(legacy_stream.codec.is_empty());
        assert!(legacy_stream.extra_headers.is_empty());
        assert!(legacy_stream.fallback_urls.is_empty());
        assert!(legacy_stream.local_path.is_none());
        assert!(!legacy_stream.use_range_stream);
    }
}
