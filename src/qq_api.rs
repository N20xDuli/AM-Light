use crate::am_agent::AgentTrackInput;
use crate::am_api::{EditorialItem, EditorialShelf, EditorialShelfKind};
use crate::backends::{
    edition_tag_mask, HomePageData, HomeSection, HomeSectionLayout, LibraryTabKind, PlatformCard,
    PlatformDetail, PlatformReleaseSection, PlayHistoryBundle, PlayHistoryEntry, QQQuality,
    ResolvedAudioStream, ShelfMoreTarget, EDITION_TAG_CONCERT, EDITION_TAG_EP, EDITION_TAG_LIVE,
    EDITION_TAG_OST, EDITION_TAG_SINGLE, EDITION_TAG_SOUNDTRACK,
};
use crate::lyrics::{self, ParsedLyrics};
use base64::{engine::general_purpose, Engine as _};
use once_cell::sync::Lazy;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const QQ_REFERER: &str = "https://y.qq.com/";
const QQ_ORIGIN: &str = "https://y.qq.com";
const QQ_MUSICU_URL: &str = "https://u.y.qq.com/cgi-bin/musicu.fcg";
const QQ_PLACEHOLDER_ALBUM_MID: &str = "000MkMni19ClKG";
const QQ_DEFAULT_STREAM_SIP: &str = "https://ws.stream.qqmusic.qq.com/";

/// Safe upper cap on tracks hydrated for a single QQ Music playlist (aligned with NetEase's 5,000 cap).
pub const QQ_PLAYLIST_MAX_TRACKS: usize = 5000;
/// Page size requested per `uniform_get_Dissinfo` / `CgiGetDiss` `song_begin` batch.
pub const QQ_PLAYLIST_PAGE_SIZE: usize = 100;
/// Safe upper cap on tracks hydrated for an album detail page.
const QQ_ALBUM_MAX_TRACKS: usize = 500;
/// Safe upper cap on tracks hydrated for a toplist detail page.
const QQ_TOPLIST_MAX_TRACKS: usize = 300;
/// Safe upper cap on albums hydrated for an artist discography page.
const QQ_ARTIST_MAX_ALBUMS: usize = 120;

static QQ_HTTP: Lazy<reqwest::Client> = Lazy::new(|| {
    reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(5))
        .timeout(Duration::from_secs(12))
        .pool_max_idle_per_host(16)
        .tcp_nodelay(true)
        .user_agent("Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36")
        .build()
        .expect("qq music http client")
});

/// Per-process pseudo-random 10-digit numeric GUID used by `musicu.fcg` stream & search requests.
static QQ_SESSION_GUID: Lazy<String> = Lazy::new(|| {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0x5A3C_91D7);
    let pid = std::process::id() as u64;
    let mixed = nanos
        .wrapping_mul(6_364_136_223_846_793_005)
        .wrapping_add(pid.wrapping_mul(1_442_695_040_888_963_407));
    let num = 1_000_000_000u64 + (mixed % 8_999_999_999u64);
    num.to_string()
});

// ============================================================================
// Public Types (Backwards-Compatible + Unified DTO Bridges)
// ============================================================================

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct QQAccountInfo {
    pub logged_in: bool,
    pub uin: String,
    pub nickname: String,
    pub message: String,
}

/// Extended QQ Music account profile including VIP entitlement, avatar, and encrypted UIN.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct QQAccountProfile {
    pub logged_in: bool,
    pub uin: String,
    pub encrypt_uin: String,
    pub nickname: String,
    pub avatar_url: Option<String>,
    pub is_vip: bool,
    pub vip_level: i64,
    pub vip_label: String,
    /// `1` = WeChat, `2` = QQ, `0` = unknown.
    pub login_type: u8,
    pub message: String,
}

impl QQAccountProfile {
    pub fn into_account_info(self) -> QQAccountInfo {
        QQAccountInfo {
            logged_in: self.logged_in,
            uin: self.uin,
            nickname: self.nickname,
            message: self.message,
        }
    }
}

/// Parsed QQ Music cookie credentials extracted from any supported pasted cookie format.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct QQCookieAuth {
    pub uin: String,
    pub keyst: String,
    pub encrypt_uin: String,
    pub p_skey: String,
    pub g_tk: u64,
    /// `1` = WeChat (`wxuin`/`wxopenid`), `2` = QQ (`uin`/`p_uin`), `0` = unknown.
    pub login_type: u8,
    pub normalized_cookie: String,
}

impl QQCookieAuth {
    #[inline]
    pub fn has_auth(&self) -> bool {
        !self.uin.is_empty() && !self.keyst.is_empty()
    }
}

#[derive(Clone, Debug, Default)]
pub struct QQCard {
    pub id: String,
    pub kind: String, // "qq-playlist", "qq-toplist", "qq-album", "qq-artist", "qq-radio", "qq-daily", "qq-liked", "qq-radar", "qq-recent"
    pub title: String,
    pub subtitle: String,
    pub description: String,
    pub artwork_url: Option<String>,
    pub badge: Option<String>,
    pub track_input: Option<AgentTrackInput>,
    pub play_count: Option<u64>,
    pub item_count: Option<u32>,
}

impl QQCard {
    pub fn into_platform_card(self) -> PlatformCard {
        PlatformCard {
            id: self.id,
            kind: self.kind,
            title: self.title,
            subtitle: self.subtitle,
            description: self.description,
            artwork_url: self.artwork_url,
            badge: self.badge,
            track_input: self.track_input,
            play_count: self.play_count,
            item_count: self.item_count,
            motion_video_url: None,
            motion_tall_video_url: None,
        }
    }

    pub fn to_editorial_item(&self) -> EditorialItem {
        EditorialItem {
            id: self.id.clone(),
            kind: self.kind.clone(),
            play_kind: self.kind.clone(),
            title: self.title.clone(),
            subtitle: self.subtitle.clone(),
            badge: self.badge.clone().unwrap_or_default(),
            artwork_url: self.artwork_url.clone().unwrap_or_default(),
            motion_video_url: None,
            motion_tall_video_url: None,
            storefront: "qq".to_string(),
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct QQDetail {
    pub id: String,
    pub kind: String,
    pub title: String,
    pub subtitle: String,
    pub description: String,
    pub artwork_url: Option<String>,
    pub tracks: Vec<AgentTrackInput>,
    pub related_albums: Vec<QQCard>,
    pub release_sections: Vec<PlatformReleaseSection>,
    pub similar_artists: Vec<QQCard>,
    pub creator_name: Option<String>,
    pub creator_id: Option<String>,
    pub extra_tags: Vec<String>,
    pub total_track_count: Option<usize>,
}

impl QQDetail {
    pub fn into_platform_detail(self) -> PlatformDetail {
        let mut related_cards: Vec<PlatformCard> = self
            .related_albums
            .into_iter()
            .map(QQCard::into_platform_card)
            .collect();
        for sim in self.similar_artists {
            related_cards.push(sim.into_platform_card());
        }
        let creator_kind = self.creator_id.as_ref().map(|_| "qq-artist".to_string());
        PlatformDetail {
            id: self.id,
            kind: self.kind,
            title: self.title,
            subtitle: self.subtitle,
            description: self.description,
            artwork_url: self.artwork_url,
            motion_video_url: None,
            tracks: self.tracks,
            related_cards,
            release_sections: self.release_sections,
            creator_name: self.creator_name,
            creator_id: self.creator_id,
            creator_kind,
            extra_tags: self.extra_tags,
            initial_track_index: None,
            total_track_count: self.total_track_count,
            is_subscribed: None,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct QQHomeBundle {
    pub shelves: Vec<EditorialShelf>,
    pub browse_shelves: Vec<EditorialShelf>,
    pub home_sections: Vec<HomeSection>,
    pub browse_sections: Vec<HomeSection>,
    pub playlists: Vec<QQCard>,
    pub albums: Vec<QQCard>,
    pub artists: Vec<QQCard>,
    pub songs: Vec<AgentTrackInput>,
    pub recent_tracks: Vec<PlayHistoryEntry>,
}

impl QQHomeBundle {
    pub fn into_home_page_data(self) -> HomePageData {
        HomePageData {
            home_sections: self.home_sections,
            browse_sections: self.browse_sections,
            albums: self
                .albums
                .into_iter()
                .map(QQCard::into_platform_card)
                .collect(),
            playlists: self
                .playlists
                .into_iter()
                .map(QQCard::into_platform_card)
                .collect(),
            songs: self.songs,
        }
    }
}

/// Detailed metadata for a single QQ Music song hydrated via `get_song_detail_yqq`.
#[derive(Clone, Debug, Default)]
pub struct QQSongMeta {
    pub track: AgentTrackInput,
    pub song_id: u64,
    pub song_type: i64,
    pub media_mid: String,
    pub album_mid: String,
    pub singer_mids: Vec<String>,
    pub is_vip: bool,
    pub has_hires: bool,
    pub has_flac: bool,
    pub has_320: bool,
    pub has_128: bool,
    pub publish_date: String,
    pub genre: String,
    pub company: String,
}

/// Hot search keyword entry from QQ Music's Hotkey service.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct QQSearchHotkey {
    pub query: String,
    pub title: String,
    pub description: String,
    pub score: u64,
    pub artwork_url: Option<String>,
}

// ============================================================================
// IDs, Covers, Text Sanitization & Cookie Normalization
// ============================================================================

pub fn strip_qq_id(raw: &str) -> String {
    raw.trim()
        .strip_prefix("qq:")
        .or_else(|| raw.trim().strip_prefix("qq-song:"))
        .unwrap_or(raw.trim())
        .trim()
        .to_string()
}

/// Computes QQ Music's standard hash33 `g_tk` token from `qm_keyst`, `p_skey`, or `skey`.
pub fn compute_qq_gtk(key: &str) -> u64 {
    let mut h: u64 = 5381;
    for &b in key.as_bytes() {
        h = h.wrapping_add(h << 5).wrapping_add(b as u64);
    }
    h & 0x7fff_ffff
}

fn sanitize_uin_digits(raw: &str) -> String {
    let stripped = raw
        .trim()
        .trim_matches('"')
        .trim_start_matches(['o', 'O'])
        .trim_start_matches('0');
    if !stripped.is_empty() && stripped.bytes().all(|b| b.is_ascii_digit()) {
        stripped.to_string()
    } else {
        String::new()
    }
}

/// Parses any pasted QQ Music cookie format (browser cookie string, `Cookie:`/`Set-Cookie:` header,
/// DevTools tab-separated rows, or `key: value` lines) into structured auth credentials.
pub fn parse_qq_cookie_auth(raw_cookie: &str) -> QQCookieAuth {
    let trimmed = raw_cookie
        .trim()
        .trim_matches(|c| c == '"' || c == '\'' || c == '`')
        .trim();
    if trimmed.is_empty() {
        return QQCookieAuth::default();
    }

    let mut pairs: Vec<(String, String)> = Vec::new();

    for line in trimmed.lines() {
        let mut l = line.trim();
        if l.is_empty() {
            continue;
        }
        let low = l.to_ascii_lowercase();
        if low.starts_with("set-cookie:") {
            l = l[11..].trim();
        } else if low.starts_with("cookie:") {
            l = l[7..].trim();
        }

        // DevTools Application -> Cookies table copy (`name\tvalue\tdomain...`)
        if l.contains('\t') {
            let cols: Vec<&str> = l
                .split('\t')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .collect();
            if cols.len() >= 2 && !cols[0].contains(' ') {
                pairs.push((
                    cols[0].to_string(),
                    cols[1].trim_matches('"').trim().to_string(),
                ));
                continue;
            }
        }

        // Single-line `key: value` format when no `=` precedes `:`
        if !l.contains(';') && !l.contains('=') {
            if let Some((k, v)) = l.split_once(':') {
                let kt = k.trim();
                let vt = v.trim().trim_matches('"').trim();
                if !kt.is_empty() && !vt.is_empty() && !kt.contains(' ') {
                    pairs.push((kt.to_string(), vt.to_string()));
                    continue;
                }
            }
        }

        for seg in l.split(';') {
            let mut s = seg.trim();
            let slow = s.to_ascii_lowercase();
            if slow.starts_with("set-cookie:") {
                s = s[11..].trim();
            } else if slow.starts_with("cookie:") {
                s = s[7..].trim();
            }
            if let Some((k, v)) = s.split_once('=') {
                let kt = k.trim();
                let vt = v.trim().trim_matches('"').trim();
                if !kt.is_empty() && !vt.is_empty() {
                    pairs.push((kt.to_string(), vt.to_string()));
                }
            }
        }
    }

    let mut uin_direct = String::new();
    let mut p_uin = String::new();
    let mut o_cookie_uin = String::new();
    let mut wxuin = String::new();
    let mut keyst = String::new();
    let mut encrypt_uin = String::new();
    let mut p_skey = String::new();
    let mut skey = String::new();
    let mut explicit_login_type: Option<u8> = None;
    let mut saw_wx_marker = false;
    let mut norm_parts: Vec<String> = Vec::with_capacity(pairs.len());
    let mut key_index: HashMap<String, usize> = HashMap::with_capacity(pairs.len());

    for (k, v) in pairs {
        if k.bytes()
            .any(|b| b <= 0x20 || b == 0x7f || b == b';' || b == b'=')
            || v.bytes().any(|b| b < 0x20 || b == 0x7f || b == b';')
        {
            continue;
        }
        let kl = k.to_ascii_lowercase();
        match kl.as_str() {
            "uin" => {
                let d = sanitize_uin_digits(&v);
                if !d.is_empty() {
                    uin_direct = d;
                }
            }
            "p_uin" => {
                let d = sanitize_uin_digits(&v);
                if !d.is_empty() {
                    p_uin = d;
                }
            }
            "o_cookie" => {
                let d = sanitize_uin_digits(&v);
                if !d.is_empty() {
                    o_cookie_uin = d;
                }
            }
            "wxuin" => {
                saw_wx_marker = true;
                let d = sanitize_uin_digits(&v);
                if !d.is_empty() {
                    wxuin = d;
                }
            }
            "wxopenid" | "wxrefresh_token" | "wxunionid" => {
                saw_wx_marker = true;
            }
            "qm_keyst" | "qqmusic_key" => {
                if !v.is_empty() {
                    keyst = v.clone();
                }
            }
            "euin" | "encrypt_uin" => {
                if !v.is_empty() {
                    encrypt_uin = v.clone();
                }
            }
            "p_skey" => {
                if !v.is_empty() {
                    p_skey = v.clone();
                }
            }
            "skey" => {
                if !v.is_empty() {
                    skey = v.clone();
                }
            }
            "login_type" | "tmelogintype" => {
                if let Ok(n) = v.parse::<u8>() {
                    if n == 1 || n == 2 {
                        explicit_login_type = Some(n);
                    }
                }
            }
            _ => {}
        }
        // Skip Set-Cookie attribute tokens when assembling canonical Cookie header
        if matches!(
            kl.as_str(),
            "path" | "domain" | "expires" | "max-age" | "samesite" | "secure" | "httponly"
        ) {
            continue;
        }
        // Consistent last-wins deduplication matching `auth.keyst` and other extracted fields
        if let Some(&idx) = key_index.get(&kl) {
            norm_parts[idx] = format!("{k}={v}");
        } else {
            key_index.insert(kl, norm_parts.len());
            norm_parts.push(format!("{k}={v}"));
        }
    }

    let is_wechat_login = explicit_login_type == Some(1)
        || (explicit_login_type.is_none() && (saw_wx_marker || keyst.starts_with("W_X_")));
    let final_uin = if is_wechat_login {
        [&wxuin, &uin_direct, &p_uin, &o_cookie_uin]
            .into_iter()
            .find(|s| !s.is_empty())
            .cloned()
            .unwrap_or_default()
    } else {
        [&uin_direct, &p_uin, &o_cookie_uin, &wxuin]
            .into_iter()
            .find(|s| !s.is_empty())
            .cloned()
            .unwrap_or_default()
    };
    let effective_skey = if !p_skey.is_empty() { p_skey } else { skey };
    let gtk_seed = if !keyst.is_empty() {
        keyst.as_str()
    } else if !effective_skey.is_empty() {
        effective_skey.as_str()
    } else {
        ""
    };
    let g_tk = if gtk_seed.is_empty() {
        5381
    } else {
        compute_qq_gtk(gtk_seed)
    };
    let login_type = explicit_login_type.unwrap_or_else(|| {
        if saw_wx_marker || keyst.starts_with("W_X_") {
            1
        } else if !final_uin.is_empty() || !keyst.is_empty() {
            2
        } else {
            0
        }
    });

    QQCookieAuth {
        uin: final_uin,
        keyst,
        encrypt_uin,
        p_skey: effective_skey,
        g_tk,
        login_type,
        normalized_cookie: norm_parts.join("; "),
    }
}

/// Normalizes any pasted QQ Music cookie string into a canonical `k=v; ...` Cookie header.
/// Returns an empty string if neither `uin` nor `qm_keyst`/`qqmusic_key` is present.
pub fn normalize_qq_cookie(raw_cookie: &str) -> String {
    let auth = parse_qq_cookie_auth(raw_cookie);
    if auth.uin.is_empty() && auth.keyst.is_empty() {
        String::new()
    } else {
        auth.normalized_cookie
    }
}

pub fn parse_qq_cookie_fields(raw_cookie: &str) -> (String, String) {
    let auth = parse_qq_cookie_auth(raw_cookie);
    (auth.uin, auth.keyst)
}

/// Normalizes any raw/multi-line QQ Music cookie into a single-line HTTP-header-safe `Cookie` value.
fn safe_qq_cookie_header(raw_cookie: Option<&str>) -> Option<String> {
    let raw = raw_cookie?.trim();
    if raw.is_empty() {
        return None;
    }
    let norm = parse_qq_cookie_auth(raw).normalized_cookie;
    if norm.is_empty() || norm.bytes().any(|b| b < 0x20 || b == 0x7f) {
        return None;
    }
    Some(norm)
}

/// Builds a clean HTTPS 500×500 QQ Music album cover URL, sanitizing `_N` revision suffixes on
/// `pmid` values and rejecting QQ's generic disc placeholder (`000MkMni19ClKG`).
pub fn qq_album_cover(album_mid: &str) -> Option<String> {
    let raw = album_mid.trim();
    if raw.is_empty() {
        return None;
    }
    let base = raw.split('_').next().unwrap_or(raw).trim();
    if base.is_empty() || base == QQ_PLACEHOLDER_ALBUM_MID {
        None
    } else {
        Some(format!(
            "https://y.gtimg.cn/music/photo_new/T002R500x500M000{base}.jpg"
        ))
    }
}

/// Builds a stock-WIC-compatible HTTPS artist avatar URL (`.jpg`, never `.webp`).
pub fn qq_artist_avatar(singer_mid: &str, raw_pic: Option<&str>) -> Option<String> {
    if let Some(pic) = raw_pic.map(str::trim).filter(|s| !s.is_empty()) {
        let mut https = upgrade_https(pic);
        if let Some(trimmed) = https.strip_suffix(".webp") {
            https = format!("{trimmed}.jpg");
        }
        if !https.is_empty() && !https.contains(QQ_PLACEHOLDER_ALBUM_MID) {
            return Some(https);
        }
    }
    let base = singer_mid
        .trim()
        .split('_')
        .next()
        .unwrap_or("")
        .trim();
    if base.is_empty() {
        None
    } else {
        Some(format!(
            "https://y.gtimg.cn/music/photo_new/T001R500x500M000{base}.jpg"
        ))
    }
}

fn non_placeholder_qq_fallback(fallback_art: Option<&str>) -> Option<String> {
    let u = fallback_art?.trim();
    if u.is_empty() || u.contains(QQ_PLACEHOLDER_ALBUM_MID) {
        None
    } else {
        let mut https = upgrade_https(u);
        if let Some(trimmed) = https.strip_suffix(".webp") {
            https = format!("{trimmed}.jpg");
        }
        Some(https)
    }
}

fn upgrade_https(url: &str) -> String {
    let u = url.trim();
    if let Some(rest) = u.strip_prefix("http://") {
        format!("https://{rest}")
    } else if let Some(rest) = u.strip_prefix("//") {
        format!("https://{rest}")
    } else {
        u.to_string()
    }
}

fn decode_html_entities(s: &str) -> String {
    s.replace("&apos;", "'")
        .replace("&#39;", "'")
        .replace("&#x27;", "'")
        .replace("&quot;", "\"")
        .replace("&nbsp;", " ")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
}

/// Strips QQ Music search highlight tags (`<em>...</em>`, `<br/>`, simple HTML tags) BEFORE
/// decoding HTML entities so literal angle-bracketed titles (`&lt;你的名字。&gt;`) survive intact.
pub fn strip_html_em_tags(s: &str) -> String {
    let has_raw_lt = s.contains('<');
    let stripped = if !has_raw_lt {
        s.to_string()
    } else {
        let mut out = String::with_capacity(s.len());
        let mut in_tag = false;
        let mut tag_buf = String::new();
        for ch in s.chars() {
            if in_tag {
                if ch == '>' {
                    let trimmed_tag = tag_buf.trim();
                    let first_b = trimmed_tag.as_bytes().first().copied();
                    let looks_like_html_tag = matches!(
                        first_b,
                        Some(b) if b.is_ascii_alphabetic() || b == b'/' || b == b'!'
                    );
                    if looks_like_html_tag {
                        let tl = trimmed_tag.to_ascii_lowercase();
                        if tl.starts_with("br") {
                            out.push(' ');
                        }
                    } else {
                        out.push('<');
                        out.push_str(&tag_buf);
                        out.push('>');
                    }
                    tag_buf.clear();
                    in_tag = false;
                } else {
                    tag_buf.push(ch);
                }
            } else if ch == '<' {
                in_tag = true;
                tag_buf.clear();
            } else {
                out.push(ch);
            }
        }
        if in_tag {
            out.push('<');
            out.push_str(&tag_buf);
        }
        out
    };
    let decoded = decode_html_entities(&stripped);
    if has_raw_lt {
        decoded.split_whitespace().collect::<Vec<_>>().join(" ")
    } else {
        decoded.trim().to_string()
    }
}

fn format_compact_count(count: u64) -> String {
    if count >= 100_000_000 {
        format!("{:.1}亿", count as f64 / 100_000_000.0)
    } else if count >= 10_000 {
        format!("{:.1}万", count as f64 / 10_000.0)
    } else {
        count.to_string()
    }
}

fn json_u64(v: &Value) -> Option<u64> {
    v.as_u64()
        .or_else(|| v.as_i64().filter(|&n| n >= 0).map(|n| n as u64))
        .or_else(|| v.as_str().and_then(|s| s.trim().parse::<u64>().ok()))
}

fn json_string_id(v: &Value) -> Option<String> {
    v.as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty() && *s != "0")
        .map(str::to_string)
        .or_else(|| v.as_u64().filter(|&n| n > 0).map(|n| n.to_string()))
        .or_else(|| v.as_i64().filter(|&n| n > 0).map(|n| n.to_string()))
}

// ============================================================================
// Song Parsing & `musicu.fcg` Transport
// ============================================================================

pub fn parse_qq_song_modern(v: &Value, fallback_art: Option<&str>) -> Option<AgentTrackInput> {
    let mid = v
        .get("mid")
        .or_else(|| v.get("songmid"))
        .or_else(|| v.get("song_mid"))
        .and_then(Value::as_str)?
        .trim()
        .to_string();
    if mid.is_empty() {
        return None;
    }
    let raw_name = v
        .get("name")
        .or_else(|| v.get("title"))
        .or_else(|| v.get("songname"))
        .and_then(Value::as_str)?
        .trim();
    let name = strip_html_em_tags(raw_name);
    if name.is_empty() {
        return None;
    }

    let artist_name = v
        .get("singer")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|s| {
                    s.get("name")
                        .or_else(|| s.get("title"))
                        .and_then(Value::as_str)
                        .map(strip_html_em_tags)
                        .filter(|nm| !nm.is_empty())
                })
                .collect::<Vec<_>>()
                .join(" / ")
        })
        .unwrap_or_default();

    let album_name = v
        .pointer("/album/name")
        .or_else(|| v.pointer("/album/title"))
        .or_else(|| v.get("albumname"))
        .and_then(Value::as_str)
        .map(strip_html_em_tags)
        .unwrap_or_default();

    let artwork_url = v
        .pointer("/album/mid")
        .and_then(Value::as_str)
        .and_then(qq_album_cover)
        .or_else(|| {
            v.pointer("/album/pmid")
                .and_then(Value::as_str)
                .and_then(qq_album_cover)
        })
        .or_else(|| {
            v.get("albummid")
                .and_then(Value::as_str)
                .and_then(qq_album_cover)
        })
        .or_else(|| {
            v.get("albumpmid")
                .and_then(Value::as_str)
                .and_then(qq_album_cover)
        })
        .or_else(|| non_placeholder_qq_fallback(fallback_art));

    let media_mid = v
        .pointer("/file/media_mid")
        .or_else(|| v.get("strMediaMid"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&mid)
        .to_string();

    let duration_sec = v
        .get("interval")
        .and_then(Value::as_f64)
        .unwrap_or(0.0);

    let mut audio_traits = Vec::new();
    let has_master_new = v
        .pointer("/file/size_new")
        .and_then(Value::as_array)
        .is_some_and(|arr| arr.iter().take(2).any(|x| json_u64(x).unwrap_or(0) > 0));
    if v.pointer("/file/size_hires").and_then(json_u64).unwrap_or(0) > 0 || has_master_new {
        audio_traits.push("hi-res-lossless".to_string());
    } else if v.pointer("/file/size_flac").and_then(json_u64).unwrap_or(0) > 0
        || v.get("sizeflac").and_then(json_u64).unwrap_or(0) > 0
    {
        audio_traits.push("lossless".to_string());
    }
    if v.pointer("/pay/pay_play").and_then(Value::as_i64).unwrap_or(0) == 1
        || v.pointer("/pay/payplay").and_then(Value::as_i64).unwrap_or(0) == 1
    {
        audio_traits.push("vip".to_string());
    }

    Some(AgentTrackInput {
        id: format!("qq:{mid}"),
        catalog_id: Some(media_mid),
        kind: Some("qq-song".to_string()),
        name,
        artist_name,
        album_name,
        duration_sec,
        artwork_url,
        audio_traits,
    })
}

async fn qq_musicu_with_comm(
    mut body: Value,
    cookie: Option<&str>,
    comm_overrides: Option<Value>,
) -> Result<Value, String> {
    let auth = cookie.map(parse_qq_cookie_auth).unwrap_or_default();

    let mut comm = json!({
        "ct": 11,
        "cv": 1003006,
        "v": 1003006,
        "os_ver": "12",
        "phonetype": "0",
        "devicelevel": "31",
        "tmeAppID": "qqmusiclight",
        "g_tk": auth.g_tk,
        "g_tk_new_20200303": auth.g_tk
    });
    if !auth.uin.is_empty() {
        comm["uin"] = Value::String(auth.uin.clone());
    }
    if !auth.keyst.is_empty() {
        comm["authst"] = Value::String(auth.keyst.clone());
    }
    if auth.login_type > 0 {
        comm["tmeLoginType"] = json!(auth.login_type);
    }
    if let (Some(base_obj), Some(Value::Object(ov))) = (comm.as_object_mut(), comm_overrides) {
        for (k, v) in ov {
            base_obj.insert(k, v);
        }
    }
    if let Some(obj) = body.as_object_mut() {
        obj.insert("comm".to_string(), comm);
    }

    let mut req = QQ_HTTP
        .post(QQ_MUSICU_URL)
        .header("Referer", QQ_REFERER)
        .header("Origin", QQ_ORIGIN)
        .header("Content-Type", "application/json")
        .json(&body);
    if !auth.normalized_cookie.is_empty()
        && !auth.normalized_cookie.bytes().any(|b| b < 0x20 || b == 0x7f)
    {
        req = req.header("Cookie", auth.normalized_cookie.as_str());
    }
    let resp = req
        .send()
        .await
        .map_err(|e| format!("QQ 音乐接口请求失败: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("QQ 音乐接口 HTTP {}", resp.status().as_u16()));
    }
    resp.json::<Value>()
        .await
        .map_err(|e| format!("QQ 音乐响应解析失败: {e}"))
}

async fn qq_musicu(body: Value, cookie: Option<&str>) -> Result<Value, String> {
    qq_musicu_with_comm(body, cookie, None).await
}

// ============================================================================
// Account Verification, VIP Status & Personal Playlists
// ============================================================================

fn parse_vip_summary(vip_v2: &Value, vip_login: &Value, uin: &str) -> (bool, i64, String) {
    // 1. `userInfo.VipQueryServer` / `SRFVipQuery_V2` (`data.v_vip_info[]` or map keyed by uin)
    let entry = vip_v2
        .pointer("/data/v_vip_info")
        .and_then(Value::as_array)
        .and_then(|arr| arr.first())
        .or_else(|| {
            if !uin.is_empty() {
                vip_v2.pointer(&format!("/data/map_vip_info/{uin}"))
            } else {
                None
            }
        })
        .or_else(|| vip_v2.pointer("/data"));

    if let Some(node) = entry {
        let svip_flag = node
            .get("super_vip")
            .or_else(|| node.get("svip"))
            .or_else(|| node.pointer("/svip_info/flag"))
            .and_then(Value::as_i64)
            .unwrap_or(0);
        let green_flag = node
            .get("vip")
            .or_else(|| node.get("green_vip"))
            .or_else(|| node.get("year_flag"))
            .or_else(|| node.pointer("/green_vip_info/flag"))
            .and_then(Value::as_i64)
            .unwrap_or(0);
        let level = node
            .get("vip_level")
            .or_else(|| node.get("level"))
            .or_else(|| node.pointer("/green_vip_info/level"))
            .and_then(Value::as_i64)
            .unwrap_or(0);
        if svip_flag > 0 {
            let lbl = if level > 0 {
                format!("超级会员 SVIP Lv.{level}")
            } else {
                "超级会员 SVIP".to_string()
            };
            return (true, level, lbl);
        }
        if green_flag > 0 {
            let lbl = if level > 0 {
                format!("绿钻豪华版 Lv.{level}")
            } else {
                "绿钻会员 VIP".to_string()
            };
            return (true, level, lbl);
        }
    }

    // 2. Fallback: `VipLogin.VipLoginInter` / `vip_login_base`
    if let Some(node) = vip_login.pointer("/data") {
        let svip = node.get("svip").and_then(Value::as_i64).unwrap_or(0);
        let vip = node
            .get("vip")
            .or_else(|| node.get("music_vip"))
            .and_then(Value::as_i64)
            .unwrap_or(0);
        let level = node.get("level").and_then(Value::as_i64).unwrap_or(0);
        if svip > 0 {
            return (true, level, "超级会员 SVIP".to_string());
        }
        if vip > 0 {
            return (true, level, "绿钻会员 VIP".to_string());
        }
    }

    (false, 0, String::new())
}

fn evaluate_qq_account_profile(
    auth: &QQCookieAuth,
    musicu_res: Result<Value, String>,
    legacy_res: Result<Value, String>,
) -> Result<QQAccountProfile, String> {
    let has_key = auth.has_auth();

    let (musicu_json, legacy_json) = match (musicu_res, legacy_res) {
        (Err(me), Err(_)) => return Err(me),
        (Err(me), Ok(leg)) => {
            let leg_code = leg.get("code").and_then(Value::as_i64);
            if has_key {
                if leg_code.is_some_and(|c| c == 1000 || c == 2000 || c == 4000) {
                    return Ok(QQAccountProfile {
                        logged_in: false,
                        uin: auth.uin.clone(),
                        encrypt_uin: auth.encrypt_uin.clone(),
                        nickname: auth.uin.clone(),
                        login_type: auth.login_type,
                        message: "QQ 音乐登录态已失效或 Cookie 无效，请重新从 y.qq.com 复制完整 Cookie"
                            .to_string(),
                        ..Default::default()
                    });
                }
                return Err(me);
            }
            (Value::Null, leg)
        }
        (Ok(mj), leg_res) => (mj, leg_res.unwrap_or(Value::Null)),
    };

    let header_base = musicu_json
        .pointer("/header/data/Info/BaseInfo")
        .or_else(|| musicu_json.pointer("/header/data/base_info"))
        .unwrap_or(&Value::Null);

    let encrypt_uin = header_base
        .get("EncryptedUin")
        .or_else(|| header_base.get("encrypt_uin"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| (!auth.encrypt_uin.is_empty()).then(|| auth.encrypt_uin.clone()))
        .or_else(|| {
            legacy_json
                .pointer("/data/creator/encrypt_uin")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        })
        .unwrap_or_default();

    let nick = header_base
        .get("Name")
        .or_else(|| header_base.get("nick"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| {
            legacy_json
                .pointer("/data/creator/nick")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
        })
        .unwrap_or(&auth.uin)
        .to_string();

    let avatar_url = header_base
        .get("Avatar")
        .and_then(Value::as_str)
        .or_else(|| {
            legacy_json
                .pointer("/data/creator/headpic")
                .and_then(Value::as_str)
        })
        .map(upgrade_https)
        .filter(|s| !s.is_empty());

    let (parsed_is_vip, parsed_vip_level, parsed_vip_label) = parse_vip_summary(
        musicu_json.get("vip_v2").unwrap_or(&Value::Null),
        musicu_json.get("vip_login").unwrap_or(&Value::Null),
        &auth.uin,
    );

    let logged_in = if !has_key {
        false
    } else {
        let musicu_code = musicu_json.get("code").and_then(Value::as_i64).unwrap_or(-1);
        let vip_login_code = musicu_json.pointer("/vip_login/code").and_then(Value::as_i64);
        let vip_login_data = musicu_json
            .pointer("/vip_login/data")
            .and_then(Value::as_object);
        let vip_login_zero_uin = vip_login_data.and_then(|o| o.get("uin")).is_some_and(|u| {
            u.as_i64() == Some(0)
                || u.as_str().map(str::trim) == Some("")
                || u.as_str().map(str::trim) == Some("0")
        });
        let vip_login_rejected = vip_login_code.is_some_and(|c| c != 0)
            || vip_login_data
                .and_then(|o| o.get("ret"))
                .and_then(Value::as_i64)
                .is_some_and(|r| r != 0)
            || vip_login_zero_uin;
        let vip_login_ok = vip_login_code == Some(0)
            && !vip_login_rejected
            && vip_login_data.is_some_and(|o| !o.is_empty());

        let vip_v2_code = musicu_json.pointer("/vip_v2/code").and_then(Value::as_i64);
        let vip_v2_ok = vip_v2_code == Some(0)
            && (parsed_is_vip
                || musicu_json
                    .pointer("/vip_v2/data/v_vip_info")
                    .and_then(Value::as_array)
                    .is_some_and(|a| !a.is_empty())
                || musicu_json
                    .pointer("/vip_v2/data/map_vip_info")
                    .and_then(Value::as_object)
                    .is_some_and(|m| !m.is_empty()));

        let header_code = musicu_json.pointer("/header/code").and_then(Value::as_i64);
        let header_ok = header_code == Some(0)
            && (header_base
                .get("Name")
                .or_else(|| header_base.get("nick"))
                .and_then(Value::as_str)
                .is_some_and(|s| !s.trim().is_empty())
                || header_base
                    .get("EncryptedUin")
                    .or_else(|| header_base.get("encrypt_uin"))
                    .and_then(Value::as_str)
                    .is_some_and(|s| !s.trim().is_empty()));

        let legacy_code = legacy_json.get("code").and_then(Value::as_i64);
        let legacy_rejected = legacy_code.is_some_and(|c| c == 1000 || c == 2000 || c == 4000);
        let legacy_authed = legacy_code == Some(0)
            && legacy_json
                .pointer("/data/creator/nick")
                .and_then(Value::as_str)
                .is_some_and(|s| !s.trim().is_empty())
            && legacy_json
                .pointer("/data/mymusic")
                .and_then(Value::as_array)
                .is_some_and(|a| !a.is_empty());

        musicu_code == 0
            && !vip_login_rejected
            && (vip_login_ok
                || (vip_login_code.is_none()
                    && !legacy_rejected
                    && ((header_ok && vip_v2_ok) || legacy_authed)))
    };

    let (is_vip, vip_level, vip_label) = if logged_in {
        (parsed_is_vip, parsed_vip_level, parsed_vip_label)
    } else {
        (false, 0, String::new())
    };

    let status = if logged_in && is_vip && !vip_label.is_empty() {
        format!("已连接：{nick} (QQ {} · {vip_label})", auth.uin)
    } else if logged_in {
        format!("已连接：{nick} (QQ {} · 已携带鉴权 Key)", auth.uin)
    } else if has_key {
        "QQ 音乐登录态已失效或 Cookie 无效，请重新从 y.qq.com 复制完整 Cookie".to_string()
    } else {
        format!(
            "已识别账号：{nick} (QQ {} · 未检测到 qm_keyst，仅限公开歌单)",
            auth.uin
        )
    };

    Ok(QQAccountProfile {
        logged_in,
        uin: auth.uin.clone(),
        encrypt_uin,
        nickname: nick,
        avatar_url,
        is_vip,
        vip_level,
        vip_label,
        login_type: auth.login_type,
        message: status,
    })
}

fn build_user_playlists_initial(
    auth: &QQCookieAuth,
    musicu_json: &Value,
    legacy_json: &Value,
) -> (Vec<QQCard>, HashSet<String>) {
    let mut out = Vec::new();
    let mut seen_ids: HashSet<String> = HashSet::new();

    // 1. Liked Songs (`mymusic[0]` with non-zero id, or virtual `qq-liked` dirid=201 whenever `auth.has_auth()`)
    let mut added_liked = false;
    if let Some(fav) = legacy_json.pointer("/data/mymusic/0") {
        if let Some(id) = json_u64(fav.get("id").unwrap_or(&Value::Null)).filter(|&x| x > 0) {
            let id_s = id.to_string();
            let num = fav.get("num0").and_then(json_u64).unwrap_or(0);
            let pic = fav
                .get("laypic")
                .and_then(Value::as_str)
                .map(upgrade_https)
                .filter(|s| !s.is_empty());
            seen_ids.insert(id_s.clone());
            out.push(QQCard {
                id: id_s,
                kind: "qq-playlist".to_string(),
                title: "我喜欢 (QQ音乐)".to_string(),
                subtitle: format!("{num} 首喜爱歌曲"),
                description: String::new(),
                artwork_url: pic,
                badge: Some("我喜欢".to_string()),
                item_count: u32::try_from(num).ok(),
                ..Default::default()
            });
            added_liked = true;
        }
    }
    if !added_liked && auth.has_auth() {
        let num = legacy_json
            .pointer("/data/mymusic/0/num0")
            .and_then(json_u64)
            .unwrap_or(0);
        let pic = legacy_json
            .pointer("/data/mymusic/0/laypic")
            .and_then(Value::as_str)
            .map(upgrade_https)
            .filter(|s| !s.is_empty());
        out.push(QQCard {
            id: "201".to_string(),
            kind: "qq-liked".to_string(),
            title: "我喜欢 (QQ音乐)".to_string(),
            subtitle: if num > 0 {
                format!("{num} 首喜爱歌曲")
            } else {
                "红心喜爱歌曲".to_string()
            },
            description: String::new(),
            artwork_url: pic,
            badge: Some("我喜欢".to_string()),
            item_count: (num > 0).then(|| u32::try_from(num).ok()).flatten(),
            ..Default::default()
        });
    }

    // 2. Created playlists from modern `GetPlaylistByUin`
    if let Some(arr) = musicu_json
        .pointer("/created/data/v_playlist")
        .or_else(|| musicu_json.pointer("/created/data/list"))
        .and_then(Value::as_array)
    {
        for item in arr {
            let dir_id = item.get("dirId").and_then(json_u64).unwrap_or(0);
            if dir_id == 201 || dir_id == 202 {
                continue;
            }
            let Some(id) = item
                .get("tid")
                .or_else(|| item.get("dissid"))
                .and_then(json_string_id)
            else {
                continue;
            };
            if !seen_ids.insert(id.clone()) {
                continue;
            }
            let title = strip_html_em_tags(
                item.get("dirName")
                    .or_else(|| item.get("title"))
                    .and_then(Value::as_str)
                    .unwrap_or("QQ 自建歌单"),
            );
            let cnt = item
                .get("songNum")
                .or_else(|| item.get("songnum"))
                .and_then(json_u64)
                .unwrap_or(0);
            let sub = if cnt > 0 {
                format!("自建歌单 · {cnt} 首")
            } else {
                "自建歌单".to_string()
            };
            let pic = item
                .get("picUrl")
                .or_else(|| item.get("picurl"))
                .and_then(Value::as_str)
                .map(upgrade_https)
                .filter(|s| !s.is_empty());
            out.push(QQCard {
                id,
                kind: "qq-playlist".to_string(),
                title,
                subtitle: sub,
                description: String::new(),
                artwork_url: pic,
                badge: Some("自建歌单".to_string()),
                item_count: u32::try_from(cnt).ok(),
                ..Default::default()
            });
        }
    }

    (out, seen_ids)
}

pub async fn verify_account_profile(raw_cookie: &str) -> Result<QQAccountProfile, String> {
    let trimmed = raw_cookie.trim();
    if trimmed.is_empty() {
        return Ok(QQAccountProfile {
            logged_in: false,
            message: "未配置 QQ 音乐 Cookie（游客模式可浏览全站巅峰榜/歌单并播放免费曲目）"
                .to_string(),
            ..Default::default()
        });
    }
    let auth = parse_qq_cookie_auth(trimmed);
    if auth.uin.is_empty() {
        return Ok(QQAccountProfile {
            logged_in: false,
            message: "未从 Cookie 中解析到 uin 字段，请从 y.qq.com 复制完整 Cookie".to_string(),
            ..Default::default()
        });
    }

    let host_uin = if !auth.encrypt_uin.is_empty() {
        auth.encrypt_uin.clone()
    } else {
        auth.uin.clone()
    };

    // Run modern musicu.fcg VIP + HomepageHeader batch alongside legacy profile endpoint concurrently.
    let musicu_payload = json!({
        "header": {
            "module": "music.UnifiedHomepage.UnifiedHomepageSrv",
            "method": "GetHomepageHeader",
            "param": {"uin": host_uin, "IsQueryTabDetail": 1}
        },
        "vip_v2": {
            "module": "userInfo.VipQueryServer",
            "method": "SRFVipQuery_V2",
            "param": {"uin_list": [auth.uin]}
        },
        "vip_login": {
            "module": "VipLogin.VipLoginInter",
            "method": "vip_login_base",
            "param": {}
        }
    });
    let web_comm = json!({
        "cv": 0,
        "platform": "yqq",
        "tmeAppID": "qqmusic"
    });
    let legacy_url = format!(
        "https://c.y.qq.com/rsc/fcgi-bin/fcg_get_profile_homepage.fcg?cid=205360838&userid={}&reqfrom=1&format=json",
        auth.uin
    );
    let safe_ck = safe_qq_cookie_header(Some(trimmed));

    let musicu_fut = qq_musicu_with_comm(musicu_payload, safe_ck.as_deref(), Some(web_comm));
    let legacy_fut = async {
        let mut req = QQ_HTTP.get(&legacy_url).header("Referer", QQ_REFERER);
        if let Some(ck) = safe_ck.as_deref() {
            req = req.header("Cookie", ck);
        }
        let resp = req
            .send()
            .await
            .map_err(|e| format!("验证 QQ 音乐账号失败: {e}"))?;
        if !resp.status().is_success() {
            return Err(format!("验证 QQ 音乐账号 HTTP {}", resp.status().as_u16()));
        }
        resp.json::<Value>()
            .await
            .map_err(|e| format!("解析 QQ 主页信息失败: {e}"))
    };
    let (musicu_res, legacy_res) = tokio::join!(musicu_fut, legacy_fut);
    evaluate_qq_account_profile(&auth, musicu_res, legacy_res)
}

pub async fn verify_account(raw_cookie: &str) -> Result<QQAccountInfo, String> {
    verify_account_profile(raw_cookie)
        .await
        .map(QQAccountProfile::into_account_info)
}

/// Fetches the user's QQ Music playlists combining Liked Songs (`dirid=201`), Created playlists
/// (`PlaylistBaseRead.GetPlaylistByUin`), and Collected/Favorited playlists
/// (`PlaylistFavRead.CgiGetPlaylistFavInfo`), with legacy `fcg_get_profile_homepage.fcg` fallback.
pub async fn fetch_user_playlists(raw_cookie: &str) -> Result<Vec<QQCard>, String> {
    let auth = parse_qq_cookie_auth(raw_cookie);
    if auth.uin.is_empty() {
        return Ok(Vec::new());
    }
    let safe_ck = safe_qq_cookie_header(Some(raw_cookie));

    let fav_uin = if !auth.encrypt_uin.is_empty() {
        auth.encrypt_uin.clone()
    } else {
        auth.uin.clone()
    };

    let musicu_payload = json!({
        "created": {
            "module": "music.musicasset.PlaylistBaseRead",
            "method": "GetPlaylistByUin",
            "param": {"uin": auth.uin}
        },
        "faved": {
            "module": "music.musicasset.PlaylistFavRead",
            "method": "CgiGetPlaylistFavInfo",
            "param": {"uin": fav_uin, "offset": 0, "size": 100}
        }
    });
    let legacy_url = format!(
        "https://c.y.qq.com/rsc/fcgi-bin/fcg_get_profile_homepage.fcg?cid=205360838&userid={}&reqfrom=1&format=json",
        auth.uin
    );

    let musicu_fut = qq_musicu(musicu_payload, safe_ck.as_deref());
    let legacy_fut = async {
        let mut req = QQ_HTTP.get(&legacy_url).header("Referer", QQ_REFERER);
        if let Some(ck) = safe_ck.as_deref() {
            req = req.header("Cookie", ck);
        }
        let resp = req
            .send()
            .await
            .map_err(|e| format!("获取 QQ 个人歌单失败: {e}"))?;
        resp.json::<Value>()
            .await
            .map_err(|e| format!("解析歌单失败: {e}"))
    };
    let (musicu_res, legacy_res) = tokio::join!(musicu_fut, legacy_fut);
    let musicu_json = musicu_res.unwrap_or(Value::Null);
    let legacy_json = legacy_res.unwrap_or(Value::Null);

    let (mut out, mut seen_ids) = build_user_playlists_initial(&auth, &musicu_json, &legacy_json);

    // 3. Legacy `mydiss/list` supplement (deduped)
    if let Some(arr) = legacy_json
        .pointer("/data/mydiss/list")
        .and_then(Value::as_array)
    {
        for item in arr {
            let Some(id) = item.get("dissid").and_then(json_string_id) else {
                continue;
            };
            if !seen_ids.insert(id.clone()) {
                continue;
            }
            let title = strip_html_em_tags(
                item.get("title")
                    .and_then(Value::as_str)
                    .unwrap_or("QQ 歌单"),
            );
            let sub = item
                .get("subtitle")
                .and_then(Value::as_str)
                .unwrap_or("自建歌单")
                .to_string();
            let pic = item
                .get("picurl")
                .and_then(Value::as_str)
                .map(upgrade_https)
                .filter(|s| !s.is_empty());
            out.push(QQCard {
                id,
                kind: "qq-playlist".to_string(),
                title,
                subtitle: sub,
                description: String::new(),
                artwork_url: pic,
                badge: Some("自建歌单".to_string()),
                ..Default::default()
            });
        }
    }

    // 4. Collected / Favorited playlists from `CgiGetPlaylistFavInfo`
    //    If cookie lacked `euin` and legacy endpoint gave `encrypt_uin`, retry fav list once!
    let mut fav_arr_opt = musicu_json
        .pointer("/faved/data/v_list")
        .or_else(|| musicu_json.pointer("/faved/data/list"))
        .and_then(Value::as_array)
        .cloned();
    if fav_arr_opt.as_ref().is_none_or(Vec::is_empty) && auth.encrypt_uin.is_empty() {
        if let Some(euin) = legacy_json
            .pointer("/data/creator/encrypt_uin")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let fav_payload = json!({
                "faved": {
                    "module": "music.musicasset.PlaylistFavRead",
                    "method": "CgiGetPlaylistFavInfo",
                    "param": {"uin": euin, "offset": 0, "size": 100}
                }
            });
            if let Ok(fj) = qq_musicu(fav_payload, safe_ck.as_deref()).await {
                fav_arr_opt = fj
                    .pointer("/faved/data/v_list")
                    .or_else(|| fj.pointer("/faved/data/list"))
                    .and_then(Value::as_array)
                    .cloned();
            }
        }
    }

    if let Some(arr) = fav_arr_opt {
        for item in arr {
            let Some(id) = item
                .get("tid")
                .or_else(|| item.get("dissid"))
                .or_else(|| item.get("id"))
                .and_then(json_string_id)
            else {
                continue;
            };
            if !seen_ids.insert(id.clone()) {
                continue;
            }
            let title = strip_html_em_tags(
                item.get("name")
                    .or_else(|| item.get("title"))
                    .and_then(Value::as_str)
                    .unwrap_or("收藏歌单"),
            );
            let cnt = item
                .get("songnum")
                .or_else(|| item.get("songNum"))
                .and_then(json_u64)
                .unwrap_or(0);
            let creator = item
                .get("nickname")
                .or_else(|| item.pointer("/creator/nick"))
                .and_then(Value::as_str)
                .unwrap_or("");
            let sub = match (!creator.is_empty(), cnt > 0) {
                (true, true) => format!("{creator} · {cnt} 首"),
                (true, false) => format!("by {creator}"),
                (false, true) => format!("收藏歌单 · {cnt} 首"),
                (false, false) => "收藏歌单".to_string(),
            };
            let pic = item
                .get("logo")
                .or_else(|| item.get("picurl"))
                .or_else(|| item.get("picUrl"))
                .and_then(Value::as_str)
                .map(upgrade_https)
                .filter(|s| !s.is_empty());
            out.push(QQCard {
                id,
                kind: "qq-playlist".to_string(),
                title,
                subtitle: sub,
                description: String::new(),
                artwork_url: pic,
                badge: Some("收藏歌单".to_string()),
                item_count: u32::try_from(cnt).ok(),
                ..Default::default()
            });
        }
    }

    Ok(out)
}

// ============================================================================
// Listening History (Cloud Recent Play) & Personalized Collections
// ============================================================================

/// Pure parser for `music.musicasset.PlayRecentlyRead` / `GetPlayRecentlyInfo` responses.
pub fn parse_qq_recent_plays_response(json: &Value, limit: usize) -> Vec<PlayHistoryEntry> {
    let data = json
        .pointer("/recent/data")
        .or_else(|| json.pointer("/recent_play/data"))
        .or_else(|| json.get("data"))
        .unwrap_or(json);

    let list_opt = data
        .get("songList")
        .or_else(|| data.get("songlist"))
        .or_else(|| data.get("tracks"))
        .or_else(|| data.get("list"))
        .or_else(|| data.get("v_list"))
        .and_then(Value::as_array);

    let Some(arr) = list_opt else {
        return Vec::new();
    };

    let cap = limit.max(1);
    let mut out = Vec::with_capacity(arr.len().min(cap));
    let mut seen: HashSet<String> = HashSet::with_capacity(arr.len().min(cap));

    for item in arr {
        if out.len() >= cap {
            break;
        }
        let song_node = item
            .get("songInfo")
            .or_else(|| item.get("song_info"))
            .or_else(|| item.get("track_info"))
            .or_else(|| item.get("song"))
            .unwrap_or(item);
        let Some(track) = parse_qq_song_modern(song_node, None) else {
            continue;
        };
        if !seen.insert(track.id.clone()) {
            continue;
        }

        let raw_ts = item
            .get("playTime")
            .or_else(|| item.get("play_time"))
            .or_else(|| item.get("lastPlayTime"))
            .or_else(|| item.get("last_play_time"))
            .or_else(|| item.get("time"))
            .or_else(|| item.get("timestamp"))
            .and_then(json_u64);

        let (played_at_unix, played_at_ms) = match raw_ts {
            Some(ts) if ts >= 1_000_000_000_000 => (Some(ts / 1000), Some(ts as i64)),
            Some(ts) if ts > 0 => (Some(ts), Some((ts as i64).saturating_mul(1000))),
            _ => (None, None),
        };

        let play_count = item
            .get("playCount")
            .or_else(|| item.get("play_count"))
            .or_else(|| item.get("cnt"))
            .and_then(json_u64)
            .filter(|&n| n > 0);

        let subtitle_badge = play_count.map(|c| format!("播放 {c} 次"));

        out.push(PlayHistoryEntry {
            track,
            played_at_unix,
            played_at_ms,
            progress_sec: None,
            play_count,
            score: None,
            reason: None,
            subtitle_badge,
            context_kind: None,
            context_id: None,
            context_title: None,
        });
    }

    out
}

/// Fetches the logged-in user's cloud recent plays (`music.musicasset.PlayRecentlyRead.GetPlayRecentlyInfo`).
/// Gracefully returns an empty bundle with a friendly note in guest mode so `arch-ui` can merge local history.
pub async fn fetch_recent_plays(
    cookie: Option<&str>,
    limit: usize,
) -> Result<PlayHistoryBundle, String> {
    let auth = cookie.map(parse_qq_cookie_auth).unwrap_or_default();
    if !auth.has_auth() {
        return Ok(PlayHistoryBundle {
            recent_tracks: Vec::new(),
            recent_containers: Vec::new(),
            top_week: Vec::new(),
            top_all_time: Vec::new(),
            supports_cloud_history: true,
            supports_top_rank: false,
            note: Some(
                "粘贴 QQ 音乐登录 Cookie 可同步云端最近播放，当前仅显示本机听歌记录".to_string(),
            ),
        });
    }

    let payload = json!({
        "recent": {
            "module": "music.musicasset.PlayRecentlyRead",
            "method": "GetPlayRecentlyInfo",
            "param": {}
        }
    });
    let web_comm = json!({ "ct": 24, "cv": 0 });
    let json = qq_musicu_with_comm(payload, cookie, Some(web_comm)).await?;
    let recent_code = json
        .pointer("/recent/code")
        .and_then(Value::as_i64)
        .unwrap_or(-1);
    let recent_tracks = parse_qq_recent_plays_response(&json, limit.clamp(1, 500));

    let note = if recent_code == 1000 {
        Some("QQ 音乐登录态已过期，请重新粘贴 Cookie 以同步云端最近播放".to_string())
    } else if recent_tracks.is_empty() {
        Some("云端暂无最近播放记录，将与本机听歌记录合并展示".to_string())
    } else {
        None
    };

    Ok(PlayHistoryBundle {
        recent_tracks,
        recent_containers: Vec::new(),
        top_week: Vec::new(),
        top_all_time: Vec::new(),
        supports_cloud_history: true,
        supports_top_rank: false,
        note,
    })
}

/// Fetches QQ Music's personalized "Daily 30" (`dirid=202` via `music.srfDissInfo.DissInfo.CgiGetDiss`).
pub async fn fetch_daily_30(cookie: Option<&str>) -> Result<QQDetail, String> {
    let auth = cookie.map(parse_qq_cookie_auth).unwrap_or_default();
    if !auth.has_auth() {
        return Err("每日 30 首需要登录 QQ 音乐账号（请在设置粘贴 Cookie）".to_string());
    }

    let mut param = json!({
        "disstid": 0,
        "dirid": 202,
        "tag": true,
        "song_begin": 0,
        "song_num": 50,
        "userinfo": true,
        "orderlist": true
    });
    if !auth.encrypt_uin.is_empty() {
        param["enc_host_uin"] = Value::String(auth.encrypt_uin.clone());
    }

    let payload = json!({
        "pl": {
            "module": "music.srfDissInfo.DissInfo",
            "method": "CgiGetDiss",
            "param": param
        }
    });
    let json = qq_musicu(payload, cookie).await?;
    let page = parse_qq_playlist_page(&json);
    if page.tracks.is_empty() {
        return Err(
            "未获取到每日 30 首（请确认 QQ 音乐 Cookie 包含有效 qm_keyst 且未过期）".to_string(),
        );
    }

    let dir = json.pointer("/pl/data/dirinfo").unwrap_or(&Value::Null);
    let desc = strip_html_em_tags(
        dir.get("desc")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .unwrap_or("每日依据你的听歌口味智能定制 30 首好歌"),
    );
    let art = dir
        .get("picurl")
        .and_then(Value::as_str)
        .map(upgrade_https)
        .filter(|s| !s.is_empty())
        .or_else(|| page.tracks.first().and_then(|t| t.artwork_url.clone()));
    let total = page.tracks.len();

    Ok(QQDetail {
        id: "202".to_string(),
        kind: "qq-daily".to_string(),
        title: "每日 30 首".to_string(),
        subtitle: format!("QQ 音乐 · {total} 首专属推荐"),
        description: desc,
        artwork_url: art,
        tracks: page.tracks,
        total_track_count: Some(total),
        ..Default::default()
    })
}

/// Fetches the user's "Liked Songs" (`dirid=201`) with full 5,000-track pagination.
pub async fn fetch_liked_songs(cookie: &str) -> Result<QQDetail, String> {
    let auth = parse_qq_cookie_auth(cookie);
    if !auth.has_auth() {
        return Err("查看「我喜欢」需要登录 QQ 音乐账号（请在设置粘贴 Cookie）".to_string());
    }

    let ck_owned = if !auth.normalized_cookie.is_empty() {
        auth.normalized_cookie.clone()
    } else {
        cookie.trim().to_string()
    };
    let euin = auth.encrypt_uin.clone();

    let make_diss_payload = |song_begin: usize, song_num: usize, include_meta: bool| {
        let mut p = json!({
            "disstid": 0,
            "dirid": 201,
            "tag": include_meta,
            "song_begin": song_begin,
            "song_num": song_num,
            "userinfo": include_meta,
            "orderlist": true
        });
        if !euin.is_empty() {
            p["enc_host_uin"] = Value::String(euin.clone());
        }
        json!({
            "pl": {
                "module": "music.srfDissInfo.DissInfo",
                "method": "CgiGetDiss",
                "param": p
            }
        })
    };

    let first_json = qq_musicu(make_diss_payload(0, QQ_PLAYLIST_PAGE_SIZE, true), Some(&ck_owned)).await?;
    let first_page = parse_qq_playlist_page(&first_json);

    if first_page.tracks.is_empty() {
        // Fallback: resolve numeric liked playlist ID via `fetch_user_playlists` and paginate via `uniform_get_Dissinfo`
        if let Ok(pls) = fetch_user_playlists(&ck_owned).await {
            if let Some(liked) = pls
                .into_iter()
                .find(|p| p.kind == "qq-playlist" && p.badge.as_deref() == Some("我喜欢"))
            {
                let mut det =
                    fetch_playlist_detail_by_id(&liked.id, "我喜欢 (QQ音乐)", Some(&ck_owned))
                        .await?;
                det.kind = "qq-liked".to_string();
                return Ok(det);
            }
        }
        return Err("未获取到 QQ 音乐「我喜欢」曲目（请检查 Cookie 是否有效）".to_string());
    }

    let dir = first_json
        .pointer("/pl/data/dirinfo")
        .unwrap_or(&Value::Null);
    let art = dir
        .get("picurl")
        .and_then(Value::as_str)
        .map(upgrade_https)
        .filter(|s| !s.is_empty())
        .or_else(|| first_page.tracks.first().and_then(|t| t.artwork_url.clone()));
    let total_hint = first_page.total_song_num;

    let ck_for_pages = ck_owned.clone();
    let euin_for_pages = auth.encrypt_uin.clone();
    let tracks = paginate_qq_playlist_pages_with_fetcher(
        first_page,
        QQ_PLAYLIST_PAGE_SIZE,
        QQ_PLAYLIST_MAX_TRACKS,
        move |song_begin, song_num| {
            let ck = ck_for_pages.clone();
            let eu = euin_for_pages.clone();
            async move {
                let mut p = json!({
                    "disstid": 0,
                    "dirid": 201,
                    "tag": false,
                    "song_begin": song_begin,
                    "song_num": song_num,
                    "userinfo": false,
                    "orderlist": true
                });
                if !eu.is_empty() {
                    p["enc_host_uin"] = Value::String(eu);
                }
                let page_payload = json!({
                    "pl": {
                        "module": "music.srfDissInfo.DissInfo",
                        "method": "CgiGetDiss",
                        "param": p
                    }
                });
                let page_json = match qq_musicu(page_payload.clone(), Some(&ck)).await {
                    Ok(v) => v,
                    Err(_) => {
                        tokio::time::sleep(Duration::from_millis(150)).await;
                        qq_musicu(page_payload, Some(&ck)).await?
                    }
                };
                Ok(parse_qq_playlist_page(&page_json))
            }
        },
    )
    .await;

    let count = tracks.len();
    Ok(QQDetail {
        id: "201".to_string(),
        kind: "qq-liked".to_string(),
        title: "我喜欢 (QQ音乐)".to_string(),
        subtitle: format!("QQ 音乐 · {count} 首喜爱歌曲"),
        description: "你的 QQ 音乐红心喜爱曲库".to_string(),
        artwork_url: art,
        tracks,
        total_track_count: total_hint.or(Some(count)),
        ..Default::default()
    })
}

/// Fetches personalized "Guess You Like" radar tracks (`music.radioProxy.MbTrackRadioSvr.get_radio_track`,
/// `id=99`) across `rounds` deduplicated batches, falling back to public radio `199` when unauthenticated.
pub async fn fetch_guess_radar_tracks(
    cookie: Option<&str>,
    rounds: usize,
) -> Result<Vec<AgentTrackInput>, String> {
    let auth = cookie.map(parse_qq_cookie_auth).unwrap_or_default();
    if !auth.has_auth() {
        return fetch_legacy_radio_tracks("199", cookie).await;
    }

    let n_rounds = rounds.clamp(1, 5);
    let mut tracks = Vec::with_capacity(n_rounds * 5);
    let mut seen_mids: HashSet<String> = HashSet::new();
    let mut seen_numeric_ids: Vec<u64> = Vec::new();

    for _ in 0..n_rounds {
        let payload = json!({
            "guess": {
                "module": "music.radioProxy.MbTrackRadioSvr",
                "method": "get_radio_track",
                "param": {
                    "id": 99,
                    "num": 5,
                    "from": 0,
                    "scene": 0,
                    "song_ids": seen_numeric_ids
                }
            }
        });
        let Ok(json) = qq_musicu(payload, cookie).await else {
            break;
        };
        let code = json
            .pointer("/guess/code")
            .and_then(Value::as_i64)
            .unwrap_or(-1);
        if code != 0 {
            break;
        }
        let Some(arr) = json
            .pointer("/guess/data/tracks")
            .and_then(Value::as_array)
        else {
            break;
        };
        let mut added = 0usize;
        for v in arr {
            if let Some(num_id) = v.get("id").and_then(json_u64).filter(|&x| x > 0) {
                if !seen_numeric_ids.contains(&num_id) {
                    seen_numeric_ids.push(num_id);
                }
            }
            if let Some(tr) = parse_qq_song_modern(v, None) {
                if seen_mids.insert(tr.id.clone()) {
                    tracks.push(tr);
                    added += 1;
                }
            }
        }
        if added == 0 {
            break;
        }
    }

    if tracks.is_empty() {
        return fetch_legacy_radio_tracks("199", cookie).await;
    }
    Ok(tracks)
}

// ============================================================================
// Playlist & Favorite Write Helpers (Clean-Room Authenticated `musicu.fcg`)
// ============================================================================

#[inline]
fn normalize_qq_write_song_type(read_type: i64) -> i64 {
    match read_type {
        0 | 1 => 0,
        5 | 111 | 112 | 113 => read_type,
        _ => 1,
    }
}

/// Resolves numeric `(song_id, song_type)` pairs for a list of song mids in a single `musicu.fcg` batch.
async fn resolve_song_numeric_refs(
    song_mids: &[String],
    cookie: &str,
) -> Result<Vec<(u64, i64)>, String> {
    let mut payload_map = serde_json::Map::new();
    let mut direct_refs: Vec<(usize, u64, i64)> = Vec::new();
    let mut query_indices: Vec<(usize, String)> = Vec::new();

    for (idx, raw) in song_mids.iter().enumerate() {
        let mid = strip_qq_id(raw);
        if mid.is_empty() {
            continue;
        }
        if mid.bytes().all(|b| b.is_ascii_digit()) {
            if let Ok(id_num) = mid.parse::<u64>() {
                direct_refs.push((idx, id_num, 0));
                continue;
            }
        }
        let key = format!("s_{idx}");
        payload_map.insert(
            key.clone(),
            json!({
                "module": "music.pf_song_detail_svr",
                "method": "get_song_detail_yqq",
                "param": {"song_mid": mid}
            }),
        );
        query_indices.push((idx, key));
    }

    let mut ordered: Vec<(usize, u64, i64)> = direct_refs;
    if !payload_map.is_empty() {
        let res = qq_musicu(Value::Object(payload_map), Some(cookie)).await?;
        for (idx, key) in query_indices {
            if let Some(ti) = res.pointer(&format!("/{key}/data/track_info")) {
                if let Some(sid) = ti.get("id").and_then(json_u64).filter(|&n| n > 0) {
                    let st = ti.get("type").and_then(Value::as_i64).unwrap_or(0);
                    ordered.push((idx, sid, st));
                }
            }
        }
    }

    ordered.sort_by_key(|(idx, _, _)| *idx);
    Ok(ordered
        .into_iter()
        .map(|(_, sid, st)| (sid, normalize_qq_write_song_type(st)))
        .collect())
}

/// Adds or removes tracks in a user's QQ Music playlist (`music.musicasset.PlaylistDetailWrite`).
/// For "Liked Songs", pass `dir_id = 201, tid = 0` (or call `like_or_unlike_song`).
pub async fn add_or_remove_playlist_tracks(
    dir_id: u64,
    tid: u64,
    song_mids: &[String],
    add: bool,
    cookie: &str,
) -> Result<bool, String> {
    let auth = parse_qq_cookie_auth(cookie);
    if !auth.has_auth() {
        return Err("修改 QQ 音乐歌单需要登录账号（请在设置粘贴有效 Cookie）".to_string());
    }
    if song_mids.is_empty() {
        return Ok(false);
    }
    let refs = resolve_song_numeric_refs(song_mids, cookie).await?;
    if refs.is_empty() {
        return Err("未能解析有效的 QQ 音乐歌曲 ID".to_string());
    }
    let v_song_info: Vec<Value> = refs
        .into_iter()
        .map(|(sid, st)| json!({"songId": sid, "songType": st}))
        .collect();
    let method = if add { "AddSonglist" } else { "DelSonglist" };
    let payload = json!({
        "op": {
            "module": "music.musicasset.PlaylistDetailWrite",
            "method": method,
            "param": {
                "dirId": dir_id,
                "tid": tid,
                "bFmtUtf8": true,
                "v_songInfo": v_song_info
            }
        }
    });
    let res = qq_musicu(payload, Some(cookie)).await?;
    let code = res
        .pointer("/op/code")
        .and_then(Value::as_i64)
        .unwrap_or(-1);
    let data_code = res
        .pointer("/op/data/code")
        .and_then(Value::as_i64)
        .unwrap_or(0);
    // 80092 indicates song already exists in playlist (idempotent success for add)
    if code == 0 && (data_code == 0 || (add && data_code == 80092)) {
        Ok(true)
    } else {
        Err(format!(
            "QQ 音乐歌单写操作失败 (code={code}, data_code={data_code})"
        ))
    }
}

/// Hearts or unhearts a QQ Music song (`dir_id = 201`).
pub async fn like_or_unlike_song(
    raw_song_mid: &str,
    like: bool,
    cookie: &str,
) -> Result<bool, String> {
    add_or_remove_playlist_tracks(201, 0, &[raw_song_mid.to_string()], like, cookie).await
}

/// Collects (favorites) or uncollects a QQ Music playlist (`music.musicasset.PlaylistFavWrite`).
pub async fn fav_or_unfav_playlist(
    playlist_id: u64,
    fav: bool,
    cookie: &str,
) -> Result<bool, String> {
    let auth = parse_qq_cookie_auth(cookie);
    if !auth.has_auth() {
        return Err("收藏 QQ 音乐歌单需要登录账号（请在设置粘贴有效 Cookie）".to_string());
    }
    let uin_field = if !auth.encrypt_uin.is_empty() {
        auth.encrypt_uin.clone()
    } else {
        auth.uin.clone()
    };
    let method = if fav {
        "FavPlaylist"
    } else {
        "CancelFavPlaylist"
    };
    let payload = json!({
        "op": {
            "module": "music.musicasset.PlaylistFavWrite",
            "method": method,
            "param": {
                "uin": uin_field,
                "v_playlistId": [playlist_id]
            }
        }
    });
    let res = qq_musicu(payload, Some(cookie)).await?;
    let code = res
        .pointer("/op/code")
        .and_then(Value::as_i64)
        .unwrap_or(-1);
    let failed_empty = res
        .pointer("/op/data/v_failedPlaylistId")
        .and_then(Value::as_array)
        .is_none_or(Vec::is_empty);
    if code == 0 && failed_empty {
        Ok(true)
    } else {
        Err(format!("QQ 音乐收藏歌单操作失败 (code={code})"))
    }
}

// ============================================================================
// Rich 1-RTT Batched Home / Browse / Popular Artists / Radio
// ============================================================================

fn parse_hot_singers_array(arr: &[Value], limit: usize) -> Vec<QQCard> {
    let mut out = Vec::with_capacity(arr.len().min(limit));
    for item in arr.iter().take(limit) {
        let Some(mid) = item
            .get("singer_mid")
            .or_else(|| item.get("singerMid"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let title = strip_html_em_tags(
            item.get("singer_name")
                .or_else(|| item.get("singerName"))
                .and_then(Value::as_str)
                .unwrap_or_default(),
        );
        if title.is_empty() {
            continue;
        }
        let other = item
            .get("other_name")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case(&title))
            .unwrap_or("QQ 音乐人气艺人")
            .to_string();
        let art = qq_artist_avatar(
            mid,
            item.get("singer_pic")
                .or_else(|| item.get("singerPic"))
                .and_then(Value::as_str),
        );
        out.push(QQCard {
            id: mid.to_string(),
            kind: "qq-artist".to_string(),
            title,
            subtitle: other,
            description: String::new(),
            artwork_url: art,
            badge: Some("艺人".to_string()),
            ..Default::default()
        });
    }
    out
}

/// Fetches popular QQ Music artists (`music.musichallSinger.SingerList.GetSingerListIndex`).
/// `area`: `-100` all, `200` Mainland, `2` HK/TW, `5` Western, `4` Japan, `3` Korea.
pub async fn fetch_popular_artists(
    cookie: Option<&str>,
    area: i32,
    limit: usize,
) -> Result<Vec<QQCard>, String> {
    let payload = json!({
        "singers": {
            "module": "music.musichallSinger.SingerList",
            "method": "GetSingerListIndex",
            "param": {
                "area": area,
                "sex": -100,
                "genre": -100,
                "index": -100,
                "sin": 0,
                "cur_page": 1
            }
        }
    });
    let json = qq_musicu(payload, cookie).await?;
    let arr = json
        .pointer("/singers/data/singerlist")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    Ok(parse_hot_singers_array(arr, limit.clamp(1, 80)))
}

fn track_to_platform_card(tr: &AgentTrackInput, badge: &str) -> PlatformCard {
    PlatformCard {
        id: tr.id.clone(),
        kind: "qq-song".to_string(),
        title: tr.name.clone(),
        subtitle: tr.artist_name.clone(),
        description: tr.album_name.clone(),
        artwork_url: tr.artwork_url.clone(),
        badge: (!badge.is_empty()).then(|| badge.to_string()),
        track_input: Some(tr.clone()),
        play_count: None,
        item_count: None,
        motion_video_url: None,
        motion_tall_video_url: None,
    }
}

pub async fn fetch_home_and_browse(cookie: Option<&str>) -> Result<QQHomeBundle, String> {
    let auth = cookie.map(parse_qq_cookie_auth).unwrap_or_default();
    let caller = if !auth.uin.is_empty() {
        auth.uin.clone()
    } else {
        "0".to_string()
    };

    let mut payload = json!({
        "rec_square": {
            "module": "music.playlist.PlaylistSquare",
            "method": "GetRecommendFeed",
            "param": {"From": 0, "Size": 16}
        },
        "ai_pl": {
            "module": "music.playlist.AiPlCategory",
            "method": "get_ai_category_content",
            "param": {
                "caller": caller,
                "category_id": 9527,
                "size": 12,
                "page": 0,
                "use_page": 1
            }
        },
        "hot_pl": {
            "module": "playlist.HotRecommendServer",
            "method": "get_new_hot_recommend",
            "param": {"cmd": 0, "page": 0, "size": 16}
        },
        "new_songs": {
            "module": "newsong.NewSongServer",
            "method": "get_new_song_info",
            "param": {"type": 5}
        },
        "toplist_all": {
            "module": "musicToplist.ToplistInfoServer",
            "method": "GetAll",
            "param": {}
        },
        "hot_songs": {
            "module": "musicToplist.ToplistInfoServer",
            "method": "GetDetail",
            "param": {"topId": 26, "offset": 0, "num": 20}
        },
        "new_albums": {
            "module": "newalbum.NewAlbumServer",
            "method": "get_new_album_info",
            "param": {"area": 1, "sin": 0, "num": 16}
        },
        "hot_singers": {
            "module": "music.musichallSinger.SingerList",
            "method": "GetSingerListIndex",
            "param": {
                "area": -100,
                "sex": -100,
                "genre": -100,
                "index": -100,
                "sin": 0,
                "cur_page": 1
            }
        }
    });

    if auth.has_auth() {
        if let Some(obj) = payload.as_object_mut() {
            let mut daily_param = json!({
                "disstid": 0,
                "dirid": 202,
                "tag": true,
                "song_begin": 0,
                "song_num": 30,
                "userinfo": true,
                "orderlist": true
            });
            if !auth.encrypt_uin.is_empty() {
                daily_param["enc_host_uin"] = Value::String(auth.encrypt_uin.clone());
            }
            obj.insert(
                "daily_30".to_string(),
                json!({
                    "module": "music.srfDissInfo.DissInfo",
                    "method": "CgiGetDiss",
                    "param": daily_param
                }),
            );
            obj.insert(
                "guess_radar".to_string(),
                json!({
                    "module": "music.radioProxy.MbTrackRadioSvr",
                    "method": "get_radio_track",
                    "param": {"id": 99, "num": 5, "from": 0, "scene": 0, "song_ids": []}
                }),
            );
            obj.insert(
                "recent_play".to_string(),
                json!({
                    "module": "music.musicasset.PlayRecentlyRead",
                    "method": "GetPlayRecentlyInfo",
                    "param": {}
                }),
            );
        }
    }

    let json = qq_musicu(payload, cookie).await?;
    let mut home_sections = Vec::new();
    let mut browse_sections = Vec::new();
    let mut playlists = Vec::new();
    let mut albums = Vec::new();
    let mut songs = Vec::new();

    // Parse personalized preview blocks (only populated when logged in)
    let daily_tracks: Vec<AgentTrackInput> = json
        .pointer("/daily_30/data/songlist")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|v| parse_qq_song_modern(v, None))
                .collect()
        })
        .unwrap_or_default();
    let daily_cover = daily_tracks
        .first()
        .and_then(|t| t.artwork_url.clone())
        .or_else(|| {
            json.pointer("/daily_30/data/dirinfo/picurl")
                .and_then(Value::as_str)
                .map(upgrade_https)
                .filter(|s| !s.is_empty())
        });

    let radar_tracks: Vec<AgentTrackInput> = json
        .pointer("/guess_radar/data/tracks")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|v| parse_qq_song_modern(v, None))
                .collect()
        })
        .unwrap_or_default();
    let radar_cover = radar_tracks.first().and_then(|t| t.artwork_url.clone());

    let recent_tracks = parse_qq_recent_plays_response(&json, 20);

    // 1. Recommended Playlists (`rec_square`)
    let mut rec_cards = Vec::new();
    if let Some(arr) = json
        .pointer("/rec_square/data/List")
        .and_then(Value::as_array)
    {
        for entry in arr.iter().take(16) {
            let Some(basic) = entry.pointer("/Playlist/basic") else {
                continue;
            };
            let Some(id) = basic.get("tid").and_then(json_string_id) else {
                continue;
            };
            let title = strip_html_em_tags(
                basic.get("title").and_then(Value::as_str).unwrap_or_default(),
            );
            if title.is_empty() {
                continue;
            }
            let nick = basic
                .pointer("/creator/nick")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .unwrap_or("QQ 音乐达人");
            let play_cnt = basic.get("play_cnt").and_then(json_u64).filter(|&n| n > 0);
            let sub = match play_cnt {
                Some(cnt) => format!("{nick} · {}次播放", format_compact_count(cnt)),
                None => format!("by {nick}"),
            };
            let art = upgrade_https(
                basic
                    .pointer("/cover/default_url")
                    .or_else(|| basic.pointer("/cover/medium_url"))
                    .and_then(Value::as_str)
                    .unwrap_or_default(),
            );
            let card = QQCard {
                id,
                kind: "qq-playlist".to_string(),
                title,
                subtitle: sub,
                description: strip_html_em_tags(
                    basic.get("desc").and_then(Value::as_str).unwrap_or_default(),
                ),
                artwork_url: (!art.is_empty()).then_some(art),
                badge: Some("精选歌单".to_string()),
                play_count: play_cnt,
                item_count: basic
                    .get("song_cnt")
                    .and_then(json_u64)
                    .and_then(|n| u32::try_from(n).ok()),
                ..Default::default()
            };
            playlists.push(card.clone());
            rec_cards.push(card.into_platform_card());
        }
    }

    // 2. AI Personalized Playlists (`ai_pl`, category_id=9527)
    let mut ai_cards = Vec::new();
    if let Some(arr) = json
        .pointer("/ai_pl/data/content/v_item")
        .and_then(Value::as_array)
    {
        for entry in arr.iter().take(12) {
            let Some(basic) = entry.get("basic") else {
                continue;
            };
            let Some(id) = basic.get("tid").and_then(json_string_id) else {
                continue;
            };
            let title = strip_html_em_tags(
                basic.get("title").and_then(Value::as_str).unwrap_or_default(),
            );
            if title.is_empty() {
                continue;
            }
            let play_cnt = basic.get("play_cnt").and_then(json_u64).filter(|&n| n > 0);
            let song_cnt = basic.get("song_cnt").and_then(json_u64).filter(|&n| n > 0);
            let sub = match (play_cnt, song_cnt) {
                (Some(p), Some(s)) => format!("AI 精选 · {}次播放 · {s} 首", format_compact_count(p)),
                (Some(p), None) => format!("AI 精选 · {}次播放", format_compact_count(p)),
                (None, Some(s)) => format!("AI 精选 · {s} 首"),
                (None, None) => "AI 智能推荐歌单".to_string(),
            };
            let art = upgrade_https(
                basic
                    .pointer("/cover/default_url")
                    .or_else(|| basic.pointer("/cover/big_url"))
                    .or_else(|| basic.pointer("/cover/medium_url"))
                    .and_then(Value::as_str)
                    .unwrap_or_default(),
            );
            let card = QQCard {
                id,
                kind: "qq-playlist".to_string(),
                title,
                subtitle: sub,
                description: strip_html_em_tags(
                    basic.get("desc").and_then(Value::as_str).unwrap_or_default(),
                ),
                artwork_url: (!art.is_empty()).then_some(art),
                badge: Some("AI 歌单".to_string()),
                play_count: play_cnt,
                item_count: song_cnt.and_then(|n| u32::try_from(n).ok()),
                ..Default::default()
            };
            if playlists.len() < 24 {
                playlists.push(card.clone());
            }
            ai_cards.push(card.into_platform_card());
        }
    }

    // 3. New Songs Express (`newsong.NewSongServer.get_new_song_info`, type=5)
    let mut new_song_tracks = Vec::new();
    let mut new_song_cards = Vec::new();
    if let Some(arr) = json
        .pointer("/new_songs/data/songlist")
        .and_then(Value::as_array)
    {
        for v in arr.iter().take(20) {
            if let Some(tr) = parse_qq_song_modern(v, None) {
                new_song_cards.push(track_to_platform_card(&tr, "新歌"));
                new_song_tracks.push(tr);
            }
        }
    }

    // 4. Hot Songs (`topId=26`)
    let mut hot_song_cards = Vec::new();
    if let Some(arr) = json
        .pointer("/hot_songs/data/songInfoList")
        .and_then(Value::as_array)
    {
        for v in arr.iter().take(20) {
            if let Some(tr) = parse_qq_song_modern(v, None) {
                hot_song_cards.push(track_to_platform_card(&tr, "热歌"));
                songs.push(tr);
            }
        }
    }

    // 5. Toplists across ALL groups (`toplist_all`)
    let mut featured_charts = Vec::new();
    let mut all_charts = Vec::new();
    let mut seen_top_ids: HashSet<i64> = HashSet::new();
    if let Some(groups) = json
        .pointer("/toplist_all/data/group")
        .and_then(Value::as_array)
    {
        for (gi, g) in groups.iter().enumerate() {
            let group_name = g
                .get("groupName")
                .and_then(Value::as_str)
                .unwrap_or("巅峰榜");
            let Some(list) = g.get("toplist").and_then(Value::as_array) else {
                continue;
            };
            for item in list {
                let Some(tid) = item.get("topId").and_then(Value::as_i64) else {
                    continue;
                };
                if !seen_top_ids.insert(tid) {
                    continue;
                }
                let title = strip_html_em_tags(
                    item.get("title").and_then(Value::as_str).unwrap_or_default(),
                );
                if title.is_empty() {
                    continue;
                }
                let tips = item
                    .get("updateTips")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .or_else(|| {
                        item.get("period")
                            .and_then(Value::as_str)
                            .filter(|s| !s.is_empty())
                    })
                    .unwrap_or(group_name);
                let listen_num = item.get("listenNum").and_then(json_u64).filter(|&n| n > 0);
                let sub = match listen_num {
                    Some(cnt) => format!("{tips} · {}次播放", format_compact_count(cnt)),
                    None => tips.to_string(),
                };
                let art = upgrade_https(
                    item.get("frontPicUrl")
                        .or_else(|| item.get("headPicUrl"))
                        .and_then(Value::as_str)
                        .unwrap_or_default(),
                );
                let card = PlatformCard {
                    id: tid.to_string(),
                    kind: "qq-toplist".to_string(),
                    title,
                    subtitle: sub,
                    description: strip_html_em_tags(
                        item.get("intro").and_then(Value::as_str).unwrap_or_default(),
                    ),
                    artwork_url: (!art.is_empty()).then_some(art),
                    badge: Some(group_name.to_string()),
                    track_input: None,
                    play_count: listen_num,
                    item_count: item
                        .get("totalNum")
                        .and_then(json_u64)
                        .and_then(|n| u32::try_from(n).ok()),
                    motion_video_url: None,
                    motion_tall_video_url: None,
                };
                if gi == 0 || featured_charts.len() < 16 {
                    featured_charts.push(card.clone());
                }
                all_charts.push(card);
            }
        }
    }

    // 6. New Albums (`new_albums`)
    let mut new_alb_cards = Vec::new();
    if let Some(arr) = json
        .pointer("/new_albums/data/albums")
        .and_then(Value::as_array)
    {
        for item in arr.iter().take(16) {
            let Some(mid) = item
                .get("mid")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                continue;
            };
            let title = strip_html_em_tags(
                item.get("name").and_then(Value::as_str).unwrap_or_default(),
            );
            if title.is_empty() {
                continue;
            }
            let artist = item
                .get("singers")
                .and_then(Value::as_array)
                .map(|s| {
                    s.iter()
                        .filter_map(|x| x.get("name").and_then(Value::as_str))
                        .map(strip_html_em_tags)
                        .filter(|nm| !nm.is_empty())
                        .collect::<Vec<_>>()
                        .join(" / ")
                })
                .unwrap_or_default();
            let art = qq_album_cover(mid);
            let card = QQCard {
                id: mid.to_string(),
                kind: "qq-album".to_string(),
                title,
                subtitle: artist,
                description: String::new(),
                artwork_url: art,
                badge: Some("新碟".to_string()),
                ..Default::default()
            };
            albums.push(card.clone());
            new_alb_cards.push(card.into_platform_card());
        }
    }

    // 7. Hot Community Playlists (`hot_pl`)
    let mut hot_pl_cards = Vec::new();
    if let Some(arr) = json
        .pointer("/hot_pl/data/grids")
        .and_then(Value::as_array)
    {
        for item in arr.iter().take(16) {
            let Some(id) = item.get("id").and_then(json_string_id) else {
                continue;
            };
            let title = strip_html_em_tags(
                item.get("title").and_then(Value::as_str).unwrap_or_default(),
            );
            if title.is_empty() {
                continue;
            }
            let sub = item
                .pointer("/creator/nick")
                .or_else(|| item.get("rcmdcontent"))
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .unwrap_or("热门推荐")
                .to_string();
            let art = upgrade_https(
                item.get("cover")
                    .or_else(|| item.get("picurl"))
                    .and_then(Value::as_str)
                    .unwrap_or_default(),
            );
            hot_pl_cards.push(PlatformCard {
                id,
                kind: "qq-playlist".to_string(),
                title,
                subtitle: sub,
                description: String::new(),
                artwork_url: (!art.is_empty()).then_some(art),
                badge: Some("广场".to_string()),
                track_input: None,
                play_count: item.get("listeners").and_then(json_u64),
                item_count: None,
                motion_video_url: None,
                motion_tall_video_url: None,
            });
        }
    }

    // 8. Popular Artists (`hot_singers`)
    let artists = json
        .pointer("/hot_singers/data/singerlist")
        .and_then(Value::as_array)
        .map(|arr| parse_hot_singers_array(arr, 18))
        .unwrap_or_default();
    let artist_cards: Vec<PlatformCard> = artists
        .iter()
        .cloned()
        .map(QQCard::into_platform_card)
        .collect();

    // ---- Assemble Unified Home Sections ----
    // Quick Actions: Daily 30 / Guess You Like Radar / Liked or Hot Chart / Recent or New Songs
    let fallback_art_1 = songs.first().and_then(|t| t.artwork_url.clone());
    let fallback_art_2 = new_song_tracks.first().and_then(|t| t.artwork_url.clone());
    let quick_items = vec![
        PlatformCard {
            id: "202".to_string(),
            kind: "qq-daily".to_string(),
            title: "每日 30 首".to_string(),
            subtitle: if !daily_tracks.is_empty() {
                format!("今日已定制 {} 首", daily_tracks.len())
            } else if auth.has_auth() {
                "每日按口味为你定制".to_string()
            } else {
                "登录后解锁每日 30 首".to_string()
            },
            description: String::new(),
            artwork_url: daily_cover.or_else(|| fallback_art_1.clone()),
            badge: Some("日推".to_string()),
            ..Default::default()
        },
        PlatformCard {
            id: "99".to_string(),
            kind: "qq-radar".to_string(),
            title: "猜你喜欢 · 无限电台".to_string(),
            subtitle: if let Some(first) = radar_tracks.first() {
                format!("{} · {}", first.name, first.artist_name)
            } else {
                "按你的口味持续发现好歌".to_string()
            },
            description: String::new(),
            artwork_url: radar_cover.or_else(|| fallback_art_2.clone()),
            badge: Some("雷达".to_string()),
            ..Default::default()
        },
        if auth.has_auth() {
            PlatformCard {
                id: "201".to_string(),
                kind: "qq-liked".to_string(),
                title: "我喜欢".to_string(),
                subtitle: "红心喜爱曲库".to_string(),
                description: String::new(),
                artwork_url: fallback_art_1.clone(),
                badge: Some("曲库".to_string()),
                ..Default::default()
            }
        } else {
            PlatformCard {
                id: "26".to_string(),
                kind: "qq-toplist".to_string(),
                title: "巅峰热歌榜".to_string(),
                subtitle: "全站热度实时更新".to_string(),
                description: String::new(),
                artwork_url: fallback_art_1.clone(),
                badge: Some("热歌".to_string()),
                ..Default::default()
            }
        },
        if auth.has_auth() {
            PlatformCard {
                id: "recent".to_string(),
                kind: "qq-recent".to_string(),
                title: "最近播放".to_string(),
                subtitle: if !recent_tracks.is_empty() {
                    format!("云端最近 {} 首", recent_tracks.len())
                } else {
                    "查看云端与本机听歌记录".to_string()
                },
                description: String::new(),
                artwork_url: recent_tracks
                    .first()
                    .and_then(|e| e.track.artwork_url.clone())
                    .or_else(|| fallback_art_2.clone()),
                badge: Some("历史".to_string()),
                ..Default::default()
            }
        } else {
            PlatformCard {
                id: "27".to_string(),
                kind: "qq-toplist".to_string(),
                title: "巅峰新歌榜".to_string(),
                subtitle: "每日速递最新发行".to_string(),
                description: String::new(),
                artwork_url: fallback_art_2.clone(),
                badge: Some("新歌".to_string()),
                ..Default::default()
            }
        },
    ];
    home_sections.push(HomeSection {
        id: "qq-quick-start".to_string(),
        title: "快速开始".to_string(),
        subtitle: "每日 30 首 · 猜你喜欢 · 个人曲库".to_string(),
        layout: HomeSectionLayout::QuickActionGrid,
        items: quick_items,
        tracks: Vec::new(),
        more: ShelfMoreTarget::OpenRoute(LibraryTabKind::ForYou),
    });

    if !recent_tracks.is_empty() {
        let rec_tr: Vec<AgentTrackInput> = recent_tracks
            .iter()
            .take(12)
            .map(|e| e.track.clone())
            .collect();
        let rec_items: Vec<PlatformCard> = rec_tr
            .iter()
            .map(|t| track_to_platform_card(t, "最近"))
            .collect();
        home_sections.push(HomeSection {
            id: "qq-recent-plays".to_string(),
            title: "最近听过".to_string(),
            subtitle: "来自 QQ 音乐云端播放记录".to_string(),
            layout: HomeSectionLayout::TrackGrid,
            items: rec_items,
            tracks: rec_tr,
            more: ShelfMoreTarget::OpenRoute(LibraryTabKind::RecentHistory),
        });
    }

    if !rec_cards.is_empty() {
        home_sections.push(HomeSection {
            id: "qq-rec-playlists".to_string(),
            title: "QQ 音乐 · 为你推荐歌单".to_string(),
            subtitle: "广场高赞精选歌单".to_string(),
            layout: HomeSectionLayout::HomeTopPicks,
            items: rec_cards,
            tracks: Vec::new(),
            more: ShelfMoreTarget::ExpandInline,
        });
    }

    if !ai_cards.is_empty() {
        home_sections.push(HomeSection {
            id: "qq-ai-playlists".to_string(),
            title: "AI 歌单".to_string(),
            subtitle: "顺着你的口味智能精选".to_string(),
            layout: HomeSectionLayout::SquareShelf,
            items: ai_cards.clone(),
            tracks: Vec::new(),
            more: ShelfMoreTarget::ExpandInline,
        });
    }

    if !new_song_tracks.is_empty() {
        home_sections.push(HomeSection {
            id: "qq-new-songs".to_string(),
            title: "新歌速递".to_string(),
            subtitle: "QQ 音乐最新发行单曲".to_string(),
            layout: HomeSectionLayout::TrackGrid,
            items: new_song_cards.clone(),
            tracks: new_song_tracks.clone(),
            more: ShelfMoreTarget::ExpandInline,
        });
    }

    if !featured_charts.is_empty() {
        home_sections.push(HomeSection {
            id: "qq-toplists".to_string(),
            title: "QQ 音乐巅峰榜".to_string(),
            subtitle: "飙升榜 · 热歌榜 · 新歌榜 · 流行指数 · 全球榜".to_string(),
            layout: HomeSectionLayout::SquareShelf,
            items: featured_charts,
            tracks: Vec::new(),
            more: ShelfMoreTarget::ExpandInline,
        });
    }

    if !songs.is_empty() {
        home_sections.push(HomeSection {
            id: "qq-hot-songs".to_string(),
            title: "热歌榜精选单曲".to_string(),
            subtitle: "点击直接解码播放整份榜单".to_string(),
            layout: HomeSectionLayout::RankedTracks,
            items: hot_song_cards,
            tracks: songs.clone(),
            more: ShelfMoreTarget::OpenContainer {
                kind: "qq-toplist".to_string(),
                id: "26".to_string(),
                title: "热歌榜".to_string(),
            },
        });
    }

    if !new_alb_cards.is_empty() {
        home_sections.push(HomeSection {
            id: "qq-new-albums".to_string(),
            title: "新碟首发".to_string(),
            subtitle: "QQ 音乐最新发行专辑".to_string(),
            layout: HomeSectionLayout::SquareShelf,
            items: new_alb_cards.clone(),
            tracks: Vec::new(),
            more: ShelfMoreTarget::ExpandInline,
        });
    }

    if !artist_cards.is_empty() {
        home_sections.push(HomeSection {
            id: "qq-popular-artists".to_string(),
            title: "热门歌手".to_string(),
            subtitle: "华语与全球人气艺人".to_string(),
            layout: HomeSectionLayout::CircularArtists,
            items: artist_cards.clone(),
            tracks: Vec::new(),
            more: ShelfMoreTarget::OpenRoute(LibraryTabKind::Artists),
        });
    }

    // ---- Assemble Unified Browse Sections ----
    if !new_alb_cards.is_empty() {
        browse_sections.push(HomeSection {
            id: "qq-browse-new-albums".to_string(),
            title: "新碟首发".to_string(),
            subtitle: "QQ 音乐最新发行专辑".to_string(),
            layout: HomeSectionLayout::NewFeatureHero,
            items: new_alb_cards,
            tracks: Vec::new(),
            more: ShelfMoreTarget::ExpandInline,
        });
    }
    if !ai_cards.is_empty() {
        browse_sections.push(HomeSection {
            id: "qq-browse-ai-playlists".to_string(),
            title: "AI 精选歌单".to_string(),
            subtitle: "官方算法与情绪场景歌单".to_string(),
            layout: HomeSectionLayout::SquareShelf,
            items: ai_cards,
            tracks: Vec::new(),
            more: ShelfMoreTarget::ExpandInline,
        });
    }
    if !hot_pl_cards.is_empty() {
        browse_sections.push(HomeSection {
            id: "qq-browse-hot-playlists".to_string(),
            title: "热门分类歌单".to_string(),
            subtitle: "官方编辑与达人精选".to_string(),
            layout: HomeSectionLayout::SquareShelf,
            items: hot_pl_cards,
            tracks: Vec::new(),
            more: ShelfMoreTarget::ExpandInline,
        });
    }
    if !new_song_tracks.is_empty() {
        browse_sections.push(HomeSection {
            id: "qq-browse-new-songs".to_string(),
            title: "新歌速递".to_string(),
            subtitle: "QQ 音乐实时新歌发行".to_string(),
            layout: HomeSectionLayout::TrackGrid,
            items: new_song_cards,
            tracks: new_song_tracks,
            more: ShelfMoreTarget::ExpandInline,
        });
    }
    if !all_charts.is_empty() {
        browse_sections.push(HomeSection {
            id: "qq-browse-all-toplists".to_string(),
            title: "全站排行榜单".to_string(),
            subtitle: "巅峰榜 · 地区榜 · 特色榜 · 全球榜".to_string(),
            layout: HomeSectionLayout::SquareShelf,
            items: all_charts,
            tracks: Vec::new(),
            more: ShelfMoreTarget::ExpandInline,
        });
    }
    if !artist_cards.is_empty() {
        browse_sections.push(HomeSection {
            id: "qq-browse-artists".to_string(),
            title: "华语与全球热门歌手".to_string(),
            subtitle: "点击查看歌手热门作品与专辑分类".to_string(),
            layout: HomeSectionLayout::CircularArtists,
            items: artist_cards,
            tracks: Vec::new(),
            more: ShelfMoreTarget::OpenRoute(LibraryTabKind::Artists),
        });
    }

    // Populate backwards-compatible EditorialShelf projections from HomeSection
    let home_shelves: Vec<EditorialShelf> = home_sections
        .iter()
        .map(HomeSection::to_editorial_shelf)
        .collect();
    let browse_shelves: Vec<EditorialShelf> = browse_sections
        .iter()
        .map(HomeSection::to_editorial_shelf)
        .collect();

    Ok(QQHomeBundle {
        shelves: home_shelves,
        browse_shelves,
        home_sections,
        browse_sections,
        playlists,
        albums,
        artists,
        songs,
        recent_tracks,
    })
}

/// Fetches unified `HomePageData` directly for `arch-ui`.
pub async fn fetch_home_page_data(cookie: Option<&str>) -> Result<HomePageData, String> {
    fetch_home_and_browse(cookie)
        .await
        .map(QQHomeBundle::into_home_page_data)
}

pub async fn fetch_radio_shelves(
    cookie: Option<&str>,
) -> Result<(Vec<EditorialShelf>, Vec<QQCard>), String> {
    let payload = json!({
        "radio": {
            "module": "pf.radiosvr",
            "method": "GetRadiolist",
            "param": {"ct": "24"}
        }
    });
    let json = qq_musicu(payload, cookie).await?;
    let mut shelves = Vec::new();
    let mut cards = Vec::new();

    if let Some(groups) = json
        .pointer("/radio/data/radio_list")
        .and_then(Value::as_array)
    {
        for (gi, g) in groups.iter().take(4).enumerate() {
            let gtitle = g
                .get("title")
                .and_then(Value::as_str)
                .unwrap_or("QQ 音乐电台")
                .to_string();
            let mut items = Vec::new();
            if let Some(list) = g.get("list").and_then(Value::as_array) {
                for r in list.iter().take(12) {
                    let Some(rid) = r.get("id").and_then(Value::as_i64) else {
                        continue;
                    };
                    let title = r
                        .get("title")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string();
                    let sub = r
                        .get("listenDesc")
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                        .unwrap_or("QQ 音乐精选电台")
                        .to_string();
                    let art = upgrade_https(
                        r.get("pic_url").and_then(Value::as_str).unwrap_or_default(),
                    );
                    let rkind = if rid == 99 { "qq-radar" } else { "qq-radio" };
                    items.push(EditorialItem {
                        id: rid.to_string(),
                        kind: rkind.to_string(),
                        play_kind: rkind.to_string(),
                        title: title.clone(),
                        subtitle: sub.clone(),
                        badge: "电台".to_string(),
                        artwork_url: art.clone(),
                        motion_video_url: None,
                        motion_tall_video_url: None,
                        storefront: "qq".to_string(),
                    });
                    if cards.len() < 18 {
                        cards.push(QQCard {
                            id: rid.to_string(),
                            kind: rkind.to_string(),
                            title,
                            subtitle: sub,
                            description: String::new(),
                            artwork_url: (!art.is_empty()).then_some(art),
                            badge: Some("电台".to_string()),
                            ..Default::default()
                        });
                    }
                }
            }
            if !items.is_empty() {
                shelves.push(EditorialShelf {
                    title: format!("QQ 电台 · {gtitle}"),
                    subtitle: "点击立即加载电台曲目流并播放".to_string(),
                    kind: if gi == 0 {
                        EditorialShelfKind::RadioStationRow
                    } else {
                        EditorialShelfKind::SquareShelf
                    },
                    items,
                });
            }
        }
    }

    Ok((shelves, cards))
}

async fn fetch_legacy_radio_tracks(
    label_id: &str,
    cookie: Option<&str>,
) -> Result<Vec<AgentTrackInput>, String> {
    let trimmed = label_id.trim();
    let lid = if trimmed == "99" { "199" } else { trimmed };
    let encoded_lid =
        percent_encoding::utf8_percent_encode(lid, percent_encoding::NON_ALPHANUMERIC).to_string();
    let url = format!(
        "https://c.y.qq.com/v8/fcg-bin/fcg_v8_radiosonglist.fcg?labelid={encoded_lid}&format=json"
    );
    let mut req = QQ_HTTP.get(&url).header("Referer", QQ_REFERER);
    if let Some(ck) = safe_qq_cookie_header(cookie) {
        req = req.header("Cookie", ck);
    }
    let resp = req
        .send()
        .await
        .map_err(|e| format!("拉取 QQ 电台曲目失败: {e}"))?;
    let json: Value = resp
        .json()
        .await
        .map_err(|e| format!("解析 QQ 电台曲目失败: {e}"))?;
    let mut tracks = Vec::new();
    if let Some(arr) = json.get("data").and_then(Value::as_array) {
        for v in arr {
            if let Some(tr) = parse_qq_song_modern(v, None) {
                tracks.push(tr);
            }
        }
    }
    if tracks.is_empty() {
        let det = fetch_toplist_detail("26", "热歌电台", cookie).await?;
        return Ok(det.tracks);
    }
    Ok(tracks)
}

pub async fn fetch_radio_tracks(
    label_id: &str,
    cookie: Option<&str>,
) -> Result<Vec<AgentTrackInput>, String> {
    let trimmed = label_id.trim();
    if trimmed == "99" && cookie.map(parse_qq_cookie_auth).is_some_and(|a| a.has_auth()) {
        if let Ok(radar) = fetch_guess_radar_tracks(cookie, 3).await {
            if !radar.is_empty() {
                return Ok(radar);
            }
        }
    }
    fetch_legacy_radio_tracks(trimmed, cookie).await
}

// ============================================================================
// Search (Paginated + Mobile Fallback + `<em>` Stripping + Hotkeys + SmartBox)
// ============================================================================

fn parse_search_artists(arr: &[Value]) -> Vec<QQCard> {
    let mut artists = Vec::new();
    for v in arr {
        let Some(mid) = v
            .get("singerMID")
            .or_else(|| v.get("singerMid"))
            .or_else(|| v.get("singer_mid"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let title = strip_html_em_tags(
            v.get("singerName")
                .or_else(|| v.get("singer_name"))
                .and_then(Value::as_str)
                .unwrap_or_default(),
        );
        if title.is_empty() {
            continue;
        }
        let song_num = v
            .get("songNum")
            .or_else(|| v.get("song_num"))
            .and_then(json_u64)
            .filter(|&n| n > 0);
        let sub = match song_num {
            Some(n) => format!("QQ 音乐艺人 · {n} 首作品"),
            None => "QQ 音乐艺人".to_string(),
        };
        let art = qq_artist_avatar(
            mid,
            v.get("singerPic")
                .or_else(|| v.get("singer_pic"))
                .and_then(Value::as_str),
        );
        artists.push(QQCard {
            id: mid.to_string(),
            kind: "qq-artist".to_string(),
            title,
            subtitle: sub,
            description: String::new(),
            artwork_url: art,
            badge: Some("艺人".to_string()),
            item_count: song_num.and_then(|n| u32::try_from(n).ok()),
            ..Default::default()
        });
    }
    artists
}

fn parse_search_albums(arr: &[Value]) -> Vec<QQCard> {
    let mut albums = Vec::new();
    for v in arr {
        let Some(mid) = v
            .get("albumMID")
            .or_else(|| v.get("albumMid"))
            .or_else(|| v.get("album_mid"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let title = strip_html_em_tags(
            v.get("albumName")
                .or_else(|| v.get("album_name"))
                .and_then(Value::as_str)
                .unwrap_or_default(),
        );
        if title.is_empty() {
            continue;
        }
        let artist = strip_html_em_tags(
            v.get("singerName")
                .or_else(|| v.get("singer_name"))
                .and_then(Value::as_str)
                .unwrap_or("QQ 音乐专辑"),
        );
        let pdate = v
            .get("publicTime")
            .or_else(|| v.get("publishDate"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let sub = match pdate {
            Some(d) => format!("{artist} · {d}"),
            None => artist,
        };
        let art = v
            .get("albumPic")
            .or_else(|| v.get("album_pic"))
            .and_then(Value::as_str)
            .and_then(|s| non_placeholder_qq_fallback(Some(s)))
            .or_else(|| qq_album_cover(mid));
        albums.push(QQCard {
            id: mid.to_string(),
            kind: "qq-album".to_string(),
            title,
            subtitle: sub,
            description: String::new(),
            artwork_url: art,
            badge: Some("专辑".to_string()),
            ..Default::default()
        });
    }
    albums
}

fn parse_search_playlists(arr: &[Value]) -> Vec<QQCard> {
    let mut playlists = Vec::new();
    for v in arr {
        let Some(id) = v
            .get("dissid")
            .or_else(|| v.get("tid"))
            .and_then(json_string_id)
        else {
            continue;
        };
        let title = strip_html_em_tags(
            v.get("dissname")
                .or_else(|| v.get("title"))
                .and_then(Value::as_str)
                .unwrap_or_default(),
        );
        if title.is_empty() {
            continue;
        }
        let creator = strip_html_em_tags(
            v.pointer("/creator/name")
                .or_else(|| v.pointer("/creator/nick"))
                .and_then(Value::as_str)
                .unwrap_or("QQ 歌单"),
        );
        let song_cnt = v
            .get("song_count")
            .or_else(|| v.get("songnum"))
            .and_then(json_u64)
            .filter(|&n| n > 0);
        let play_cnt = v.get("listennum").and_then(json_u64).filter(|&n| n > 0);
        let sub = match (song_cnt, play_cnt) {
            (Some(s), Some(p)) => format!("{creator} · {s} 首 · {}次播放", format_compact_count(p)),
            (Some(s), None) => format!("{creator} · {s} 首"),
            (None, Some(p)) => format!("{creator} · {}次播放", format_compact_count(p)),
            (None, None) => creator,
        };
        let art = v
            .get("imgurl")
            .or_else(|| v.get("picurl"))
            .and_then(Value::as_str)
            .map(upgrade_https)
            .filter(|s| !s.is_empty());
        playlists.push(QQCard {
            id,
            kind: "qq-playlist".to_string(),
            title,
            subtitle: sub,
            description: String::new(),
            artwork_url: art,
            badge: Some("歌单".to_string()),
            play_count: play_cnt,
            item_count: song_cnt.and_then(|n| u32::try_from(n).ok()),
            ..Default::default()
        });
    }
    playlists
}

/// Paginated multi-type catalog search (`DoSearchForQQMusicDesktop` with automatic fallback to
/// `DoSearchForQQMusicMobile`) returning `(artists, albums, playlists, songs)`.
pub async fn search_catalog_page(
    query: &str,
    page: usize,
    per_page: usize,
    cookie: Option<&str>,
) -> Result<(Vec<QQCard>, Vec<QQCard>, Vec<QQCard>, Vec<AgentTrackInput>), String> {
    let q = query.trim();
    if q.is_empty() {
        return Ok((Vec::new(), Vec::new(), Vec::new(), Vec::new()));
    }
    let page_num = page.max(1);
    let song_num = per_page.clamp(10, 50);
    let card_num = (per_page / 2).clamp(8, 24);

    let payload = json!({
        "s_song": {
            "module": "music.search.SearchCgiService",
            "method": "DoSearchForQQMusicDesktop",
            "param": {"query": q, "search_type": 0, "num_per_page": song_num, "page_num": page_num, "grp": 1}
        },
        "s_art": {
            "module": "music.search.SearchCgiService",
            "method": "DoSearchForQQMusicDesktop",
            "param": {"query": q, "search_type": 1, "num_per_page": card_num, "page_num": page_num}
        },
        "s_alb": {
            "module": "music.search.SearchCgiService",
            "method": "DoSearchForQQMusicDesktop",
            "param": {"query": q, "search_type": 2, "num_per_page": card_num, "page_num": page_num, "grp": 1}
        },
        "s_pl": {
            "module": "music.search.SearchCgiService",
            "method": "DoSearchForQQMusicDesktop",
            "param": {"query": q, "search_type": 3, "num_per_page": card_num, "page_num": page_num}
        }
    });

    let json = qq_musicu(payload, cookie).await?;
    let mut songs: Vec<AgentTrackInput> = json
        .pointer("/s_song/data/body/song/list")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|v| parse_qq_song_modern(v, None))
                .collect()
        })
        .unwrap_or_default();

    let mut artists = json
        .pointer("/s_art/data/body/singer/list")
        .and_then(Value::as_array)
        .map(|a| parse_search_artists(a))
        .unwrap_or_default();

    let mut albums = json
        .pointer("/s_alb/data/body/album/list")
        .and_then(Value::as_array)
        .map(|a| parse_search_albums(a))
        .unwrap_or_default();

    let mut playlists = json
        .pointer("/s_pl/data/body/songlist/list")
        .and_then(Value::as_array)
        .map(|a| parse_search_playlists(a))
        .unwrap_or_default();

    // Fallback to `DoSearchForQQMusicMobile` if desktop search returned empty across all buckets
    if songs.is_empty() && artists.is_empty() && albums.is_empty() && playlists.is_empty() {
        let mob_payload = json!({
            "s_song": {
                "module": "music.search.SearchCgiService",
                "method": "DoSearchForQQMusicMobile",
                "param": {"query": q, "search_type": 0, "num_per_page": song_num, "page_num": page_num, "grp": 1}
            },
            "s_art": {
                "module": "music.search.SearchCgiService",
                "method": "DoSearchForQQMusicMobile",
                "param": {"query": q, "search_type": 1, "num_per_page": card_num, "page_num": page_num}
            },
            "s_alb": {
                "module": "music.search.SearchCgiService",
                "method": "DoSearchForQQMusicMobile",
                "param": {"query": q, "search_type": 2, "num_per_page": card_num, "page_num": page_num, "grp": 1}
            },
            "s_pl": {
                "module": "music.search.SearchCgiService",
                "method": "DoSearchForQQMusicMobile",
                "param": {"query": q, "search_type": 3, "num_per_page": card_num, "page_num": page_num}
            }
        });
        if let Ok(mj) = qq_musicu(mob_payload, cookie).await {
            songs = mj
                .pointer("/s_song/data/body/item_song")
                .or_else(|| mj.pointer("/s_song/data/body/song/list"))
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(|v| parse_qq_song_modern(v, None))
                        .collect()
                })
                .unwrap_or_default();
            artists = mj
                .pointer("/s_art/data/body/singer")
                .or_else(|| mj.pointer("/s_art/data/body/singer/list"))
                .and_then(Value::as_array)
                .map(|a| parse_search_artists(a))
                .unwrap_or_default();
            albums = mj
                .pointer("/s_alb/data/body/item_album")
                .or_else(|| mj.pointer("/s_alb/data/body/album/list"))
                .and_then(Value::as_array)
                .map(|a| parse_search_albums(a))
                .unwrap_or_default();
            playlists = mj
                .pointer("/s_pl/data/body/item_songlist")
                .or_else(|| mj.pointer("/s_pl/data/body/songlist/list"))
                .and_then(Value::as_array)
                .map(|a| parse_search_playlists(a))
                .unwrap_or_default();
        }
    }

    Ok((artists, albums, playlists, songs))
}

pub async fn search_catalog(
    query: &str,
    cookie: Option<&str>,
) -> Result<(Vec<QQCard>, Vec<QQCard>, Vec<QQCard>, Vec<AgentTrackInput>), String> {
    search_catalog_page(query, 1, 24, cookie).await
}

/// Fetches trending QQ Music search keywords (`music.musicsearch.HotkeyService.GetHotkeyForQQMusicMobile`).
pub async fn fetch_search_hotkeys(cookie: Option<&str>) -> Result<Vec<QQSearchHotkey>, String> {
    let payload = json!({
        "hotkey": {
            "module": "music.musicsearch.HotkeyService",
            "method": "GetHotkeyForQQMusicMobile",
            "param": {"search_id": *QQ_SESSION_GUID}
        }
    });
    let json = qq_musicu(payload, cookie).await?;
    let mut out = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    if let Some(arr) = json
        .pointer("/hotkey/data/vec_hotkey")
        .and_then(Value::as_array)
    {
        for item in arr.iter().take(20) {
            let query = strip_html_em_tags(
                item.get("query")
                    .or_else(|| item.get("title"))
                    .and_then(Value::as_str)
                    .unwrap_or_default(),
            );
            if query.is_empty() || !seen.insert(query.clone()) {
                continue;
            }
            let title = strip_html_em_tags(
                item.get("title")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .unwrap_or(&query),
            );
            let description = strip_html_em_tags(
                item.get("description")
                    .and_then(Value::as_str)
                    .unwrap_or_default(),
            );
            let score = item.get("score").and_then(json_u64).unwrap_or(0);
            let artwork_url = item
                .get("cover_pic_url")
                .or_else(|| item.get("pic_url"))
                .and_then(Value::as_str)
                .map(upgrade_https)
                .filter(|s| !s.is_empty());
            out.push(QQSearchHotkey {
                query,
                title,
                description,
                score,
                artwork_url,
            });
        }
    }
    Ok(out)
}

/// Fetches search autocomplete suggestions (`music.smartboxCgi.SmartBoxCgi.GetSmartBoxResult`
/// with fallback to `c.y.qq.com/splcloud/fcgi-bin/smartbox_new.fcg`).
pub async fn fetch_search_suggest(
    query: &str,
    cookie: Option<&str>,
) -> Result<Vec<String>, String> {
    let q = query.trim();
    if q.is_empty() {
        return Ok(Vec::new());
    }
    let payload = json!({
        "sb": {
            "module": "music.smartboxCgi.SmartBoxCgi",
            "method": "GetSmartBoxResult",
            "param": {
                "search_id": *QQ_SESSION_GUID,
                "query": q,
                "num_per_page": 10,
                "page_idx": 1
            }
        }
    });
    let mut out = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();

    if let Ok(json) = qq_musicu(payload, cookie).await {
        if let Some(arr) = json.pointer("/sb/data/items").and_then(Value::as_array) {
            for item in arr.iter().take(12) {
                let hint = strip_html_em_tags(
                    item.get("hint")
                        .or_else(|| item.get("hint_hilight"))
                        .and_then(Value::as_str)
                        .unwrap_or_default(),
                );
                if !hint.is_empty() && seen.insert(hint.to_ascii_lowercase()) {
                    out.push(hint);
                }
            }
        }
    }

    if out.is_empty() {
        let encoded =
            percent_encoding::utf8_percent_encode(q, percent_encoding::NON_ALPHANUMERIC).to_string();
        let url = format!(
            "https://c.y.qq.com/splcloud/fcgi-bin/smartbox_new.fcg?key={encoded}&format=json"
        );
        if let Ok(resp) = QQ_HTTP.get(&url).header("Referer", QQ_REFERER).send().await {
            if let Ok(j) = resp.json::<Value>().await {
                for ptr in [
                    "/data/song/itemlist",
                    "/data/singer/itemlist",
                    "/data/album/itemlist",
                ] {
                    if let Some(arr) = j.pointer(ptr).and_then(Value::as_array) {
                        for item in arr.iter().take(4) {
                            let name = strip_html_em_tags(
                                item.get("name").and_then(Value::as_str).unwrap_or_default(),
                            );
                            if !name.is_empty() && seen.insert(name.to_ascii_lowercase()) {
                                out.push(name);
                            }
                        }
                    }
                }
            }
        }
    }

    Ok(out)
}

// ============================================================================
// Playlist Pagination Engine (5,000 Tracks, Deduped & Loop-Guarded)
// ============================================================================

#[derive(Clone, Debug, Default)]
pub struct QqPlaylistPage {
    pub tracks: Vec<AgentTrackInput>,
    pub total_song_num: Option<usize>,
    pub raw_count: usize,
}

fn extract_positive_usize(v: &Value) -> Option<usize> {
    v.as_u64()
        .and_then(|n| usize::try_from(n).ok())
        .or_else(|| {
            v.as_i64()
                .filter(|&n| n > 0)
                .and_then(|n| usize::try_from(n).ok())
        })
        .or_else(|| v.as_str().and_then(|s| s.trim().parse::<usize>().ok()))
        .filter(|&n| n > 0)
}

/// Parses one `uniform_get_Dissinfo` / `CgiGetDiss` JSON response page
/// (never stamping the playlist cover onto individual tracks).
pub fn parse_qq_playlist_page(json: &Value) -> QqPlaylistPage {
    let data = json.pointer("/pl/data").unwrap_or(json);
    let total_song_num = data
        .get("total_song_num")
        .and_then(extract_positive_usize)
        .or_else(|| {
            data.pointer("/dirinfo/songnum")
                .and_then(extract_positive_usize)
        })
        .or_else(|| data.get("songnum").and_then(extract_positive_usize));
    let songlist = data.get("songlist").and_then(Value::as_array);
    let raw_count = songlist.map(|a| a.len()).unwrap_or(0);
    let tracks = songlist
        .map(|arr| {
            arr.iter()
                .filter_map(|v| parse_qq_song_modern(v, None))
                .collect()
        })
        .unwrap_or_default();
    QqPlaylistPage {
        tracks,
        total_song_num,
        raw_count,
    }
}

fn qq_page_fingerprint(tracks: &[AgentTrackInput]) -> Option<(usize, String, String)> {
    let first = tracks.first()?;
    let last = tracks.last()?;
    Some((tracks.len(), first.id.clone(), last.id.clone()))
}

/// Decoupled QQ Music playlist pagination engine over `song_begin` offsets up to `max_tracks`
/// (5,000 in production), deduplicating by track ID and guarding against empty/repeated pages.
pub async fn paginate_qq_playlist_pages_with_fetcher<F, Fut>(
    first_page: QqPlaylistPage,
    page_size: usize,
    max_tracks: usize,
    fetcher: F,
) -> Vec<AgentTrackInput>
where
    F: Fn(usize, usize) -> Fut,
    Fut: std::future::Future<Output = Result<QqPlaylistPage, String>>,
{
    if max_tracks == 0 {
        return Vec::new();
    }
    let step_size = page_size.max(1);
    let mut total_hint = first_page.total_song_num.filter(|&n| n > 0);
    let initial_cap = total_hint
        .unwrap_or(first_page.tracks.len())
        .min(max_tracks);
    let mut out = Vec::with_capacity(initial_cap);
    let mut seen_ids: HashSet<String> = HashSet::with_capacity(initial_cap);
    let mut seen_page_fps: HashSet<(usize, String, String)> = HashSet::new();

    if let Some(fp) = qq_page_fingerprint(&first_page.tracks) {
        seen_page_fps.insert(fp);
    }
    let first_raw_len = first_page.raw_count.max(first_page.tracks.len());
    for tr in first_page.tracks {
        if out.len() >= max_tracks {
            break;
        }
        if seen_ids.insert(tr.id.clone()) {
            out.push(tr);
        }
    }

    if first_raw_len == 0 || out.len() >= max_tracks {
        return out;
    }

    let mut song_begin = first_raw_len;
    if total_hint.is_some_and(|t| song_begin >= t) {
        return out;
    }
    if total_hint.is_none() && first_raw_len < step_size {
        return out;
    }

    let max_extra_pages = max_tracks.saturating_add(16);
    let mut pages_fetched = 0usize;

    while out.len() < max_tracks && pages_fetched < max_extra_pages {
        if total_hint.is_some_and(|t| song_begin >= t) {
            break;
        }
        pages_fetched += 1;
        let page = match fetcher(song_begin, step_size).await {
            Ok(p) => p,
            Err(_) => break,
        };
        if total_hint.is_none() {
            if let Some(t) = page.total_song_num.filter(|&n| n > 0) {
                total_hint = Some(t);
            }
        }
        let raw_len = page.raw_count.max(page.tracks.len());
        if raw_len == 0 || page.tracks.is_empty() {
            break;
        }
        if let Some(fp) = qq_page_fingerprint(&page.tracks) {
            if !seen_page_fps.insert(fp) {
                break;
            }
        }
        let mut added = 0usize;
        for tr in page.tracks {
            if out.len() >= max_tracks {
                break;
            }
            if seen_ids.insert(tr.id.clone()) {
                out.push(tr);
                added += 1;
            }
        }
        if added == 0 {
            break;
        }
        song_begin = song_begin.saturating_add(raw_len);
        if total_hint.is_some_and(|t| song_begin >= t) {
            break;
        }
        if total_hint.is_none() && raw_len < step_size {
            break;
        }
    }

    out
}

fn parse_qq_toplist_page(resp: &Value) -> QqPlaylistPage {
    let total_song_num = resp
        .pointer("/top/data/data/totalNum")
        .and_then(extract_positive_usize);
    let arr = resp
        .pointer("/top/data/songInfoList")
        .and_then(Value::as_array);
    let raw_count = arr.map(|a| a.len()).unwrap_or(0);
    let tracks = arr
        .map(|a| a.iter().filter_map(|v| parse_qq_song_modern(v, None)).collect())
        .unwrap_or_default();
    QqPlaylistPage {
        tracks,
        total_song_num,
        raw_count,
    }
}

fn parse_qq_album_page(resp: &Value, fallback_art: Option<&str>) -> QqPlaylistPage {
    let total_song_num = resp
        .pointer("/songs/data/totalNum")
        .and_then(extract_positive_usize);
    let arr = resp
        .pointer("/songs/data/songList")
        .and_then(Value::as_array);
    let raw_count = arr.map(|a| a.len()).unwrap_or(0);
    let tracks = arr
        .map(|a| {
            a.iter()
                .filter_map(|v| {
                    let s = v.get("songInfo").unwrap_or(v);
                    parse_qq_song_modern(s, fallback_art)
                })
                .collect()
        })
        .unwrap_or_default();
    QqPlaylistPage {
        tracks,
        total_song_num,
        raw_count,
    }
}

/// Offset-based paginator for QQ toplist & album endpoints: always advances `offset += raw_len`
/// (never `added`), and stops only on `raw_len == 0`, `offset >= total`, repeated page
/// fingerprint, `out.len() >= max_tracks`, or `max_pages` reached (never on `added < page_size`).
async fn paginate_qq_offset_pages_with_fetcher<F, Fut>(
    first_page: QqPlaylistPage,
    max_tracks: usize,
    max_pages: usize,
    fetcher: F,
) -> Vec<AgentTrackInput>
where
    F: Fn(usize) -> Fut,
    Fut: std::future::Future<Output = Result<QqPlaylistPage, String>>,
{
    if max_tracks == 0 || max_pages == 0 {
        return Vec::new();
    }
    let mut total_hint = first_page.total_song_num.filter(|&n| n > 0);
    let mut out: Vec<AgentTrackInput> = Vec::new();
    let mut seen_ids: HashSet<String> = HashSet::new();
    let mut seen_page_fps: HashSet<(usize, String, String)> = HashSet::new();

    if let Some(fp) = qq_page_fingerprint(&first_page.tracks) {
        seen_page_fps.insert(fp);
    }
    let first_raw_len = first_page.raw_count.max(first_page.tracks.len());
    for tr in first_page.tracks {
        if out.len() >= max_tracks {
            break;
        }
        if seen_ids.insert(tr.id.clone()) {
            out.push(tr);
        }
    }
    if first_raw_len == 0 || out.len() >= max_tracks {
        return out;
    }

    let mut offset = first_raw_len;
    if total_hint.is_some_and(|t| offset >= t) {
        return out;
    }

    let mut pages_fetched = 1usize;
    while out.len() < max_tracks && pages_fetched < max_pages {
        if total_hint.is_some_and(|t| offset >= t) {
            break;
        }
        pages_fetched += 1;
        let page = match fetcher(offset).await {
            Ok(p) => p,
            Err(_) => break,
        };
        if total_hint.is_none() {
            if let Some(t) = page.total_song_num.filter(|&n| n > 0) {
                total_hint = Some(t);
            }
        }
        let raw_len = page.raw_count.max(page.tracks.len());
        if raw_len == 0 {
            break;
        }
        if let Some(fp) = qq_page_fingerprint(&page.tracks) {
            if !seen_page_fps.insert(fp) {
                break;
            }
        }
        for tr in page.tracks {
            if out.len() >= max_tracks {
                break;
            }
            if seen_ids.insert(tr.id.clone()) {
                out.push(tr);
            }
        }
        offset = offset.saturating_add(raw_len);
        if total_hint.is_some_and(|t| offset >= t) {
            break;
        }
    }

    out
}

// ============================================================================
// Single Song Detail, Artist Discography Categorization & Container Details
// ============================================================================

/// Fetches full metadata for a single QQ Music song (`music.pf_song_detail_svr.get_song_detail_yqq`).
pub async fn fetch_song_detail(
    raw_song_mid: &str,
    cookie: Option<&str>,
) -> Result<QQSongMeta, String> {
    let mid = strip_qq_id(raw_song_mid);
    if mid.is_empty() {
        return Err("无效的 QQ 音乐歌曲 ID".to_string());
    }
    let param = if mid.bytes().all(|b| b.is_ascii_digit()) {
        json!({"song_id": mid.parse::<u64>().unwrap_or(0)})
    } else {
        json!({"song_mid": mid})
    };
    let payload = json!({
        "detail": {
            "module": "music.pf_song_detail_svr",
            "method": "get_song_detail_yqq",
            "param": param
        }
    });
    let web_comm = json!({"ct": 24, "cv": 0});
    let json = qq_musicu_with_comm(payload, cookie, Some(web_comm)).await?;
    let ti = json
        .pointer("/detail/data/track_info")
        .ok_or_else(|| "QQ 音乐歌曲详情响应为空".to_string())?;
    let track = parse_qq_song_modern(ti, None)
        .ok_or_else(|| "解析 QQ 音乐歌曲详情失败".to_string())?;

    let song_id = ti.get("id").and_then(json_u64).unwrap_or(0);
    let song_type = ti.get("type").and_then(Value::as_i64).unwrap_or(0);
    let media_mid = ti
        .pointer("/file/media_mid")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| track.catalog_id.clone())
        .unwrap_or_else(|| strip_qq_id(&track.id));
    let album_mid = ti
        .pointer("/album/mid")
        .or_else(|| ti.pointer("/album/pmid"))
        .and_then(Value::as_str)
        .map(|s| s.split('_').next().unwrap_or(s).trim().to_string())
        .unwrap_or_default();
    let singer_mids = ti
        .get("singer")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|s| s.get("mid").and_then(Value::as_str))
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();

    let is_vip = ti
        .pointer("/pay/pay_play")
        .and_then(Value::as_i64)
        .unwrap_or(0)
        == 1;
    let has_master = ti
        .pointer("/file/size_new")
        .and_then(Value::as_array)
        .is_some_and(|arr| arr.iter().take(2).any(|x| json_u64(x).unwrap_or(0) > 0));
    let has_hires =
        ti.pointer("/file/size_hires").and_then(json_u64).unwrap_or(0) > 0 || has_master;
    let has_flac = ti.pointer("/file/size_flac").and_then(json_u64).unwrap_or(0) > 0;
    let has_320 = ti
        .pointer("/file/size_320mp3")
        .and_then(json_u64)
        .unwrap_or(0)
        > 0;
    let has_128 = ti
        .pointer("/file/size_128mp3")
        .and_then(json_u64)
        .unwrap_or(0)
        > 0;

    let info = json.pointer("/detail/data/info").unwrap_or(&Value::Null);
    let extract_info_text = |key: &str| -> String {
        info.pointer(&format!("/{key}/content/0/value"))
            .and_then(Value::as_str)
            .map(strip_html_em_tags)
            .unwrap_or_default()
    };

    Ok(QQSongMeta {
        track,
        song_id,
        song_type,
        media_mid,
        album_mid,
        singer_mids,
        is_vip,
        has_hires,
        has_flac,
        has_320,
        has_128,
        publish_date: extract_info_text("pub_time"),
        genre: extract_info_text("genre"),
        company: extract_info_text("company"),
    })
}

/// Categorizes QQ artist albums into discography sections (`full-albums`, `singles-eps`,
/// `live-albums`, `compilations`) matching AM-Light's tabbed artist detail view.
pub fn categorize_qq_artist_releases(
    albums: &[(QQCard, String)],
) -> Vec<PlatformReleaseSection> {
    let mut full_albums = Vec::new();
    let mut singles_eps = Vec::new();
    let mut live_albums = Vec::new();
    let mut compilations = Vec::new();

    for (card, raw_type) in albums {
        let tl = raw_type.trim().to_ascii_lowercase();
        let tags = edition_tag_mask(&card.title);
        let pcard = card.clone().into_platform_card();

        if tl.contains("live")
            || raw_type.contains("现场")
            || raw_type.contains("演唱会")
            || (tags & (EDITION_TAG_LIVE | EDITION_TAG_CONCERT)) != 0
        {
            live_albums.push(pcard);
        } else if tl.contains("single")
            || tl.contains("ep")
            || raw_type.contains("单曲")
            || (tags & (EDITION_TAG_EP | EDITION_TAG_SINGLE)) != 0
        {
            singles_eps.push(pcard);
        } else if tl.contains("compilation")
            || tl.contains("ost")
            || tl.contains("soundtrack")
            || raw_type.contains("精选")
            || raw_type.contains("合辑")
            || raw_type.contains("原声")
            || (tags & (EDITION_TAG_OST | EDITION_TAG_SOUNDTRACK)) != 0
        {
            compilations.push(pcard);
        } else {
            full_albums.push(pcard);
        }
    }

    let mut sections = Vec::new();
    if !full_albums.is_empty() {
        sections.push(PlatformReleaseSection {
            key: "full-albums".to_string(),
            title: "录音室专辑".to_string(),
            items: full_albums,
        });
    }
    if !singles_eps.is_empty() {
        sections.push(PlatformReleaseSection {
            key: "singles-eps".to_string(),
            title: "单曲与 EP".to_string(),
            items: singles_eps,
        });
    }
    if !live_albums.is_empty() {
        sections.push(PlatformReleaseSection {
            key: "live-albums".to_string(),
            title: "现场专辑".to_string(),
            items: live_albums,
        });
    }
    if !compilations.is_empty() {
        sections.push(PlatformReleaseSection {
            key: "compilations".to_string(),
            title: "原声与合辑".to_string(),
            items: compilations,
        });
    }
    sections
}

fn parse_artist_album_entries(arr: &[Value], fallback_sub: &str) -> Vec<(QQCard, String)> {
    let mut out = Vec::new();
    for a in arr {
        let amid = a
            .get("albumMid")
            .or_else(|| a.get("album_mid"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim();
        if amid.is_empty() {
            continue;
        }
        let aname = strip_html_em_tags(
            a.get("albumName")
                .or_else(|| a.get("album_name"))
                .and_then(Value::as_str)
                .unwrap_or("未知专辑"),
        );
        let pdate = a
            .get("publishDate")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(fallback_sub);
        let alb_type = a
            .get("albumType")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or_default()
            .to_string();
        let sub = if !alb_type.is_empty() && pdate != fallback_sub {
            format!("{pdate} · {alb_type}")
        } else {
            pdate.to_string()
        };
        let pmid = a.get("pmid").and_then(Value::as_str);
        let art = qq_album_cover(amid).or_else(|| pmid.and_then(qq_album_cover));
        out.push((
            QQCard {
                id: amid.to_string(),
                kind: "qq-album".to_string(),
                title: aname,
                subtitle: sub,
                description: String::new(),
                artwork_url: art,
                badge: (!alb_type.is_empty()).then(|| alb_type.clone()),
                ..Default::default()
            },
            alb_type,
        ));
    }
    out
}

async fn fetch_toplist_detail(
    id: &str,
    title_hint: &str,
    cookie: Option<&str>,
) -> Result<QQDetail, String> {
    // Supports `"26"` or `"26@2026_12"` for historical period lookup
    let (raw_top_id, period_opt) = match id.split_once('@') {
        Some((tid_s, per)) => (tid_s.trim(), Some(per.trim()).filter(|s| !s.is_empty())),
        None => (id.trim(), None),
    };
    let top_id = raw_top_id.parse::<i64>().unwrap_or(26);
    let page_size = 100usize;
    let build_param = |offset: usize| {
        let mut p = json!({
            "topId": top_id,
            "offset": offset,
            "num": page_size
        });
        if let Some(per) = period_opt {
            p["period"] = Value::String(per.to_string());
        }
        json!({
            "top": {
                "module": "musicToplist.ToplistInfoServer",
                "method": "GetDetail",
                "param": p
            }
        })
    };

    let json = qq_musicu(build_param(0), cookie).await?;
    let meta = json.pointer("/top/data/data").unwrap_or(&Value::Null);
    let title = strip_html_em_tags(
        meta.get("title").and_then(Value::as_str).unwrap_or(title_hint),
    );
    let period = meta.get("period").and_then(Value::as_str).unwrap_or("");
    let update_tips = meta
        .get("updateTips")
        .or_else(|| meta.get("titleDetail"))
        .and_then(Value::as_str)
        .unwrap_or("QQ 音乐巅峰榜");
    let total_num = meta
        .get("totalNum")
        .and_then(extract_positive_usize)
        .unwrap_or(0);
    let listen_num = meta.get("listenNum").and_then(json_u64).filter(|&n| n > 0);
    let description = strip_html_em_tags(
        meta.get("intro").and_then(Value::as_str).unwrap_or_default(),
    );
    let artwork_url = meta
        .get("frontPicUrl")
        .or_else(|| meta.get("headPicUrl"))
        .and_then(Value::as_str)
        .map(upgrade_https)
        .filter(|s| !s.is_empty());

    let first_page = parse_qq_toplist_page(&json);
    let tracks = paginate_qq_offset_pages_with_fetcher(
        first_page,
        QQ_TOPLIST_MAX_TRACKS,
        16,
        |offset| {
            let payload = build_param(offset);
            async move {
                let next_j = qq_musicu(payload, cookie).await?;
                Ok(parse_qq_toplist_page(&next_j))
            }
        },
    )
    .await;

    let mut sub_parts = vec![update_tips.to_string()];
    if !period.is_empty() && !update_tips.contains(period) {
        sub_parts.push(period.to_string());
    }
    if let Some(cnt) = listen_num {
        sub_parts.push(format!("{}次播放", format_compact_count(cnt)));
    }
    sub_parts.push(format!("{} 首", tracks.len()));

    Ok(QQDetail {
        id: id.to_string(),
        kind: "qq-toplist".to_string(),
        title,
        subtitle: sub_parts.join(" · "),
        description,
        artwork_url,
        total_track_count: Some(total_num.max(tracks.len())),
        tracks,
        ..Default::default()
    })
}

async fn fetch_playlist_detail_by_id(
    id: &str,
    title_hint: &str,
    cookie: Option<&str>,
) -> Result<QQDetail, String> {
    // Paginate `uniform_get_Dissinfo` up to 5,000 tracks with automatic fallback to
    // `music.srfDissInfo.DissInfo.CgiGetDiss` if empty.
    let disstid = id.parse::<u64>().unwrap_or(0);
    let payload = json!({
        "pl": {
            "module": "music.srfDissInfo.aiDissInfo",
            "method": "uniform_get_Dissinfo",
            "param": {
                "disstid": disstid,
                "userinfo": 1,
                "tag": 1,
                "song_begin": 0,
                "song_num": QQ_PLAYLIST_PAGE_SIZE
            }
        }
    });
    let mut json = qq_musicu(payload, cookie).await?;
    let mut use_cgi_get_diss = false;
    let mut first_page = parse_qq_playlist_page(&json);

    if first_page.tracks.is_empty() && disstid > 0 {
        let fb_payload = json!({
            "pl": {
                "module": "music.srfDissInfo.DissInfo",
                "method": "CgiGetDiss",
                "param": {
                    "disstid": disstid,
                    "dirid": 0,
                    "tag": true,
                    "song_begin": 0,
                    "song_num": QQ_PLAYLIST_PAGE_SIZE,
                    "userinfo": true,
                    "orderlist": true
                }
            }
        });
        if let Ok(fb_json) = qq_musicu(fb_payload, cookie).await {
            let fb_page = parse_qq_playlist_page(&fb_json);
            if !fb_page.tracks.is_empty() {
                json = fb_json;
                first_page = fb_page;
                use_cgi_get_diss = true;
            }
        }
    }

    let dir = json.pointer("/pl/data/dirinfo").unwrap_or(&Value::Null);
    let title = decode_html_entities(
        dir.get("title")
            .and_then(Value::as_str)
            .unwrap_or(title_hint),
    );
    let creator = dir
        .pointer("/creator/nick")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .unwrap_or("QQ 音乐歌单")
        .to_string();
    let description = strip_html_em_tags(
        dir.get("desc").and_then(Value::as_str).unwrap_or_default(),
    );
    let artwork_url = dir
        .get("picurl")
        .and_then(Value::as_str)
        .map(upgrade_https)
        .filter(|s| !s.is_empty());
    let visit_num = dir.get("visitnum").and_then(json_u64).filter(|&n| n > 0);
    let extra_tags: Vec<String> = dir
        .get("tag")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|t| t.get("name").and_then(Value::as_str))
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();

    let total_hint = first_page.total_song_num;
    let cookie_owned = cookie.map(str::to_string);
    let tracks = paginate_qq_playlist_pages_with_fetcher(
        first_page,
        QQ_PLAYLIST_PAGE_SIZE,
        QQ_PLAYLIST_MAX_TRACKS,
        move |song_begin, song_num| {
            let ck = cookie_owned.clone();
            async move {
                let page_payload = if use_cgi_get_diss {
                    json!({
                        "pl": {
                            "module": "music.srfDissInfo.DissInfo",
                            "method": "CgiGetDiss",
                            "param": {
                                "disstid": disstid,
                                "dirid": 0,
                                "tag": false,
                                "song_begin": song_begin,
                                "song_num": song_num,
                                "userinfo": false,
                                "orderlist": true
                            }
                        }
                    })
                } else {
                    json!({
                        "pl": {
                            "module": "music.srfDissInfo.aiDissInfo",
                            "method": "uniform_get_Dissinfo",
                            "param": {
                                "disstid": disstid,
                                "userinfo": 0,
                                "tag": 0,
                                "song_begin": song_begin,
                                "song_num": song_num
                            }
                        }
                    })
                };
                let page_json = match qq_musicu(page_payload.clone(), ck.as_deref()).await {
                    Ok(v) => v,
                    Err(_) => {
                        tokio::time::sleep(Duration::from_millis(150)).await;
                        qq_musicu(page_payload, ck.as_deref()).await?
                    }
                };
                Ok(parse_qq_playlist_page(&page_json))
            }
        },
    )
    .await;

    let sub = match visit_num {
        Some(v) => format!(
            "{creator} · {} 首歌曲 · {}次播放",
            tracks.len(),
            format_compact_count(v)
        ),
        None => format!("{creator} · {} 首歌曲", tracks.len()),
    };

    Ok(QQDetail {
        id: id.to_string(),
        kind: "qq-playlist".to_string(),
        title,
        subtitle: sub,
        description,
        artwork_url,
        total_track_count: total_hint.or(Some(tracks.len())),
        tracks,
        creator_name: Some(creator),
        extra_tags,
        ..Default::default()
    })
}

pub async fn fetch_container_detail(
    kind: &str,
    id: &str,
    title_hint: &str,
    cookie: Option<&str>,
) -> Result<QQDetail, String> {
    if kind == "qq-daily" {
        return fetch_daily_30(cookie).await;
    }

    if kind == "qq-liked" {
        return match cookie.map(str::trim).filter(|s| !s.is_empty()) {
            Some(ck) => fetch_liked_songs(ck).await,
            None => Err("查看「我喜欢」需要登录 QQ 音乐账号（请在设置粘贴 Cookie）".to_string()),
        };
    }

    if kind == "qq-radar" {
        let tracks = fetch_guess_radar_tracks(cookie, 3).await?;
        let art = tracks.first().and_then(|t| t.artwork_url.clone());
        let cnt = tracks.len();
        return Ok(QQDetail {
            id: "99".to_string(),
            kind: "qq-radar".to_string(),
            title: if title_hint.is_empty() {
                "猜你喜欢 · 无限电台".to_string()
            } else {
                title_hint.to_string()
            },
            subtitle: format!("QQ 音乐个性雷达 · {cnt} 首推荐"),
            description: "根据你的听歌偏好持续为你发现相似曲目".to_string(),
            artwork_url: art,
            tracks,
            total_track_count: Some(cnt),
            ..Default::default()
        });
    }

    if kind == "qq-recent" {
        let hist = fetch_recent_plays(cookie, 100).await?;
        let tracks: Vec<AgentTrackInput> = hist
            .recent_tracks
            .into_iter()
            .map(|e| e.track)
            .collect();
        let art = tracks.first().and_then(|t| t.artwork_url.clone());
        let cnt = tracks.len();
        return Ok(QQDetail {
            id: "recent".to_string(),
            kind: "qq-recent".to_string(),
            title: "最近播放 (QQ音乐)".to_string(),
            subtitle: format!("QQ 音乐云端播放历史 · {cnt} 首"),
            description: hist.note.unwrap_or_default(),
            artwork_url: art,
            tracks,
            total_track_count: Some(cnt),
            ..Default::default()
        });
    }

    if kind == "qq-toplist" {
        return fetch_toplist_detail(id, title_hint, cookie).await;
    }

    if kind == "qq-album" {
        let alb_page_size = 100usize;
        let payload = json!({
            "info": {
                "module": "music.musichallAlbum.AlbumInfoServer",
                "method": "GetAlbumDetail",
                "param": {"albumMid": id}
            },
            "songs": {
                "module": "music.musichallAlbum.AlbumSongList",
                "method": "GetAlbumSongList",
                "param": {"albumMid": id, "begin": 0, "num": alb_page_size}
            }
        });
        let json = qq_musicu(payload, cookie).await?;
        let basic = json.pointer("/info/data/basicInfo").unwrap_or(&Value::Null);
        let title = strip_html_em_tags(
            basic
                .get("albumName")
                .and_then(Value::as_str)
                .unwrap_or(title_hint),
        );
        let singers_arr = json
            .pointer("/info/data/singer/singerList")
            .and_then(Value::as_array);
        let singer = singers_arr
            .map(|arr| {
                arr.iter()
                    .filter_map(|s| s.get("name").and_then(Value::as_str))
                    .map(strip_html_em_tags)
                    .filter(|s| !s.is_empty())
                    .collect::<Vec<_>>()
                    .join(" / ")
            })
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "QQ 音乐专辑".to_string());
        let first_singer_mid = singers_arr
            .and_then(|arr| arr.first())
            .and_then(|s| s.get("mid").and_then(Value::as_str))
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let pub_date = basic
            .get("publishDate")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let company = json
            .pointer("/info/data/company/name")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());

        let mut sub_parts = vec![singer.clone()];
        if let Some(d) = pub_date {
            sub_parts.push(d.to_string());
        }
        if let Some(c) = company {
            sub_parts.push(c.to_string());
        }

        let mut extra_tags = Vec::new();
        for key in ["albumType", "language", "genre"] {
            if let Some(val) = basic
                .get(key)
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                if !extra_tags.iter().any(|t| t == val) {
                    extra_tags.push(val.to_string());
                }
            }
        }

        let description = decode_html_entities(
            basic
                .get("desc")
                .and_then(Value::as_str)
                .unwrap_or_default(),
        );
        let artwork_url = basic
            .get("pmid")
            .and_then(Value::as_str)
            .and_then(qq_album_cover)
            .or_else(|| qq_album_cover(id));

        let total_num = json
            .pointer("/songs/data/totalNum")
            .and_then(extract_positive_usize)
            .unwrap_or(0);

        let first_page = parse_qq_album_page(&json, artwork_url.as_deref());
        let alb_art = artwork_url.clone();
        let tracks = paginate_qq_offset_pages_with_fetcher(
            first_page,
            QQ_ALBUM_MAX_TRACKS,
            24,
            |begin| {
                let page_payload = json!({
                    "songs": {
                        "module": "music.musichallAlbum.AlbumSongList",
                        "method": "GetAlbumSongList",
                        "param": {"albumMid": id, "begin": begin, "num": alb_page_size}
                    }
                });
                let art_ref = alb_art.clone();
                async move {
                    let next_j = qq_musicu(page_payload, cookie).await?;
                    Ok(parse_qq_album_page(&next_j, art_ref.as_deref()))
                }
            },
        )
        .await;

        return Ok(QQDetail {
            id: id.to_string(),
            kind: kind.to_string(),
            title,
            subtitle: sub_parts.join(" · "),
            description,
            artwork_url,
            total_track_count: Some(total_num.max(tracks.len())),
            tracks,
            creator_name: Some(singer),
            creator_id: first_singer_mid,
            extra_tags,
            ..Default::default()
        });
    }

    if kind == "qq-artist" {
        // Single 1-RTT batch for header, bio, hot songs, latest songs, discography, and similar artists!
        let payload = json!({
            "header": {
                "module": "music.UnifiedHomepage.UnifiedHomepageSrv",
                "method": "GetHomepageHeader",
                "param": {"SingerMid": id}
            },
            "desc": {
                "module": "music.musichallSinger.SingerInfoInter",
                "method": "GetSingerDetail",
                "param": {
                    "singer_mids": [id],
                    "group_singer": 1,
                    "wiki_singer": 1,
                    "ex_singer": 1,
                    "pic": 1
                }
            },
            "songs": {
                "module": "musichall.song_list_server",
                "method": "GetSingerSongList",
                "param": {"singerMid": id, "begin": 0, "num": 50, "order": 1}
            },
            "new_songs": {
                "module": "musichall.song_list_server",
                "method": "GetSingerSongList",
                "param": {"singerMid": id, "begin": 0, "num": 20, "order": 2}
            },
            "albums": {
                "module": "music.musichallAlbum.AlbumListServer",
                "method": "GetAlbumList",
                "param": {"singerMid": id, "begin": 0, "num": 60, "order": 0}
            },
            "similar": {
                "module": "music.SimilarSingerSvr",
                "method": "GetSimilarSingerList",
                "param": {"singerMid": id, "number": 12}
            }
        });
        let json = qq_musicu(payload, cookie).await?;

        let hdr_base = json
            .pointer("/header/data/Info/BaseInfo")
            .unwrap_or(&Value::Null);
        let desc_node = json
            .pointer("/desc/data/singer_list/0")
            .unwrap_or(&Value::Null);
        let real_name = hdr_base
            .get("Name")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .or_else(|| {
                desc_node
                    .pointer("/basic_info/name")
                    .and_then(Value::as_str)
                    .filter(|s| !s.trim().is_empty())
            })
            .unwrap_or(title_hint)
            .to_string();

        let artwork_url = qq_artist_avatar(
            id,
            hdr_base
                .get("Avatar")
                .and_then(Value::as_str)
                .or_else(|| hdr_base.get("BackgroundImage").and_then(Value::as_str)),
        );

        let description = decode_html_entities(
            desc_node
                .pointer("/ex_info/desc")
                .and_then(Value::as_str)
                .unwrap_or_default(),
        );

        let mut tracks: Vec<AgentTrackInput> = Vec::new();
        let mut seen_tracks: HashSet<String> = HashSet::new();
        if let Some(arr) = json
            .pointer("/songs/data/songList")
            .and_then(Value::as_array)
        {
            for v in arr {
                let s = v.get("songInfo").unwrap_or(v);
                if let Some(tr) = parse_qq_song_modern(s, None) {
                    if seen_tracks.insert(tr.id.clone()) {
                        tracks.push(tr);
                    }
                }
            }
        }
        // Append deduped newest tracks if hot list was short
        if tracks.len() < 30 {
            if let Some(arr) = json
                .pointer("/new_songs/data/songList")
                .and_then(Value::as_array)
            {
                for v in arr {
                    let s = v.get("songInfo").unwrap_or(v);
                    if let Some(tr) = parse_qq_song_modern(s, None) {
                        if seen_tracks.insert(tr.id.clone()) {
                            tracks.push(tr);
                        }
                    }
                }
            }
        }

        let mut album_entries = json
            .pointer("/albums/data/albumList")
            .and_then(Value::as_array)
            .map(|arr| parse_artist_album_entries(arr, &real_name))
            .unwrap_or_default();

        let total_albums = json
            .pointer("/albums/data/total")
            .and_then(extract_positive_usize)
            .unwrap_or(album_entries.len());

        // Fetch page 2 for prolific artists (up to 120 albums)
        if total_albums > album_entries.len() && album_entries.len() < QQ_ARTIST_MAX_ALBUMS {
            let page2_payload = json!({
                "albums": {
                    "module": "music.musichallAlbum.AlbumListServer",
                    "method": "GetAlbumList",
                    "param": {
                        "singerMid": id,
                        "begin": album_entries.len(),
                        "num": (QQ_ARTIST_MAX_ALBUMS - album_entries.len()).min(60),
                        "order": 0
                    }
                }
            });
            if let Ok(p2) = qq_musicu(page2_payload, cookie).await {
                if let Some(arr) = p2
                    .pointer("/albums/data/albumList")
                    .and_then(Value::as_array)
                {
                    let mut seen_alb: HashSet<String> =
                        album_entries.iter().map(|(c, _)| c.id.clone()).collect();
                    for entry in parse_artist_album_entries(arr, &real_name) {
                        if seen_alb.insert(entry.0.id.clone()) {
                            album_entries.push(entry);
                        }
                    }
                }
            }
        }

        let release_sections = categorize_qq_artist_releases(&album_entries);
        let related_albums: Vec<QQCard> = album_entries.into_iter().map(|(c, _)| c).collect();

        let mut similar_artists = Vec::new();
        if let Some(arr) = json
            .pointer("/similar/data/singerlist")
            .and_then(Value::as_array)
        {
            for item in arr.iter().take(12) {
                let Some(smid) = item
                    .get("singerMid")
                    .or_else(|| item.get("singer_mid"))
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                else {
                    continue;
                };
                let sname = strip_html_em_tags(
                    item.get("singerName")
                        .or_else(|| item.get("singer_name"))
                        .and_then(Value::as_str)
                        .unwrap_or_default(),
                );
                if sname.is_empty() {
                    continue;
                }
                let art = qq_artist_avatar(
                    smid,
                    item.get("singerPic")
                        .or_else(|| item.get("singer_pic"))
                        .and_then(Value::as_str),
                );
                similar_artists.push(QQCard {
                    id: smid.to_string(),
                    kind: "qq-artist".to_string(),
                    title: sname,
                    subtitle: "相似艺人".to_string(),
                    description: String::new(),
                    artwork_url: art,
                    badge: Some("相似".to_string()),
                    ..Default::default()
                });
            }
        }

        let total_songs = json
            .pointer("/songs/data/totalNum")
            .and_then(extract_positive_usize)
            .unwrap_or(tracks.len());

        return Ok(QQDetail {
            id: id.to_string(),
            kind: kind.to_string(),
            title: real_name,
            subtitle: format!(
                "QQ 音乐 · {} 首作品 · {} 张专辑",
                total_songs,
                total_albums.max(related_albums.len())
            ),
            description,
            artwork_url,
            total_track_count: Some(total_songs),
            tracks,
            related_albums,
            release_sections,
            similar_artists,
            ..Default::default()
        });
    }

    // Default: qq-playlist (`disstid`)
    fetch_playlist_detail_by_id(id, title_hint, cookie).await
}

/// Fetches unified `PlatformDetail` directly for `arch-ui`.
pub async fn fetch_platform_detail(
    kind: &str,
    id: &str,
    title_hint: &str,
    cookie: Option<&str>,
) -> Result<PlatformDetail, String> {
    fetch_container_detail(kind, id, title_hint, cookie)
        .await
        .map(QQDetail::into_platform_detail)
}

pub async fn resolve_artist_by_name(name: &str, cookie: Option<&str>) -> Option<(String, String)> {
    let clean = name.trim();
    if clean.is_empty() {
        return None;
    }
    let mut queries = vec![clean.to_string()];
    let parsed = crate::backends::split_artist_names(clean, None);
    if let Some(first) = parsed.first() {
        if !first.eq_ignore_ascii_case(clean) {
            queries.push(first.clone());
        }
    }
    for term in queries {
        let payload = json!({
            "search": {
                "module": "music.search.SearchCgiService",
                "method": "DoSearchForQQMusicDesktop",
                "param": {
                    "query": term,
                    "page_num": 1,
                    "num_per_page": 10,
                    "search_type": 1
                }
            }
        });
        let Ok(json) = qq_musicu(payload, cookie).await else {
            continue;
        };
        let Some(arr) = json
            .pointer("/search/data/body/singer/list")
            .and_then(Value::as_array)
        else {
            continue;
        };
        if arr.is_empty() {
            continue;
        }
        let want_ed = crate::backends::normalize_edition_preserving_text(&term);
        let want = crate::backends::normalize_match_text(&term);
        fn singer_name_of(v: &Value) -> Option<String> {
            v.get("singerName")
                .or_else(|| v.get("singer_name"))
                .and_then(Value::as_str)
                .map(strip_html_em_tags)
                .filter(|s| !s.is_empty())
        }
        let best = arr
            .iter()
            .find(|v| {
                singer_name_of(v).is_some_and(|nm| {
                    !want_ed.is_empty()
                        && crate::backends::normalize_edition_preserving_text(&nm) == want_ed
                })
            })
            .or_else(|| {
                arr.iter().find(|v| {
                    singer_name_of(v).is_some_and(|nm| {
                        !want.is_empty() && crate::backends::normalize_match_text(&nm) == want
                    })
                })
            })
            .or_else(|| arr.first());
        let Some(best) = best else {
            continue;
        };
        let Some(mid) = best
            .get("singerMID")
            .or_else(|| best.get("singerMid"))
            .or_else(|| best.get("singer_mid"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
        else {
            continue;
        };
        let nm = singer_name_of(best).unwrap_or_else(|| term.clone());
        return Some((mid, nm));
    }
    None
}

pub async fn resolve_album_by_name(
    album_name: &str,
    artist_name: &str,
    cookie: Option<&str>,
) -> Option<(String, String)> {
    let alb = album_name.trim();
    if alb.is_empty() {
        return None;
    }
    let q = if artist_name.trim().is_empty() {
        alb.to_string()
    } else {
        format!("{alb} {}", artist_name.trim())
    };
    let payload = json!({
        "search": {
            "module": "music.search.SearchCgiService",
            "method": "DoSearchForQQMusicDesktop",
            "param": {
                "query": q,
                "page_num": 1,
                "num_per_page": 6,
                "search_type": 2
            }
        }
    });
    let json = qq_musicu(payload, cookie).await.ok()?;
    let arr = json
        .pointer("/search/data/body/album/list")
        .and_then(Value::as_array)?;
    let want = crate::backends::normalize_match_text(alb);
    let best = arr
        .iter()
        .find(|v| {
            v.get("albumName")
                .and_then(Value::as_str)
                .map(strip_html_em_tags)
                .is_some_and(|nm| crate::backends::normalize_match_text(&nm) == want)
        })
        .or_else(|| arr.first())?;
    let mid = best
        .get("albumMID")
        .and_then(Value::as_str)?
        .trim()
        .to_string();
    if mid.is_empty() {
        return None;
    }
    let nm = best
        .get("albumName")
        .and_then(Value::as_str)
        .map(strip_html_em_tags)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| alb.to_string());
    Some((mid, nm))
}

pub async fn search_best_song_match(
    title: &str,
    artist: &str,
    duration_sec: f64,
    cookie: Option<&str>,
) -> Option<AgentTrackInput> {
    let clean_t = title.trim();
    if clean_t.is_empty() {
        return None;
    }
    let primary_artist = artist
        .split(&['/', ',', '&', '、', '，'][..])
        .next()
        .unwrap_or(artist)
        .trim();
    let q = if primary_artist.is_empty() {
        clean_t.to_string()
    } else {
        format!("{clean_t} {primary_artist}")
    };
    let payload = json!({
        "search": {
            "module": "music.search.SearchCgiService",
            "method": "DoSearchForQQMusicDesktop",
            "param": {
                "query": q,
                "page_num": 1,
                "num_per_page": 8,
                "search_type": 0
            }
        }
    });
    let json = qq_musicu(payload, cookie).await.ok()?;
    let arr = json
        .pointer("/search/data/body/song/list")
        .and_then(Value::as_array)?;
    let mut best: Option<(f32, AgentTrackInput)> = None;
    for node in arr {
        let Some(tr) = parse_qq_song_modern(node, None) else {
            continue;
        };
        let sc = crate::backends::match_track_score(
            clean_t,
            artist,
            duration_sec,
            &tr.name,
            &tr.artist_name,
            tr.duration_sec,
        );
        if sc >= 0.54 && best.as_ref().is_none_or(|(bs, _)| sc > *bs) {
            best = Some((sc, tr));
        }
    }
    best.map(|(_, tr)| tr)
}

// ============================================================================
// 1-RTT Batched Audio Stream Resolver (`UrlGetVkey` / `CgiGetVkey`)
// ============================================================================

#[inline]
fn is_encrypted_qq_filename(filename_or_purl: &str) -> bool {
    let lower = filename_or_purl.to_ascii_lowercase();
    lower.contains(".mflac")
        || lower.contains(".mgg")
        || lower.contains(".qmc")
        || lower.contains(".mmp4")
        || lower.starts_with("f0m0")
        || lower.starts_with("o6m0")
        || lower.starts_with("o8m0")
}

#[inline]
fn codec_for_ext(ext: &str) -> &'static str {
    match ext {
        "flac" => "flac",
        "mp3" => "mp3",
        "m4a" | "mp4" | "aac" => "aac",
        "ogg" => "ogg",
        _ => "",
    }
}

fn is_allowed_qq_cdn_host(host: &str) -> bool {
    let h = host.trim_end_matches('.').to_ascii_lowercase();
    h == "qq.com"
        || h.ends_with(".qq.com")
        || h == "gtimg.cn"
        || h.ends_with(".gtimg.cn")
}

/// Validates and upgrades an official QQ Music CDN URL to HTTPS.
/// Rejects non-HTTP/HTTPS schemes, userinfo, non-standard ports, raw IPv4/IPv6 (loopback/private),
/// and non-official third-party domains.
pub fn sanitize_qq_stream_url(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.bytes().any(|b| b < 0x20 || b == 0x7f) {
        return None;
    }
    let mut parsed = url::Url::parse(trimmed).ok()?;
    let scheme = parsed.scheme();
    if scheme != "http" && scheme != "https" {
        return None;
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return None;
    }
    let host_domain = match parsed.host()? {
        url::Host::Domain(d) => d.trim_end_matches('.').to_ascii_lowercase(),
        url::Host::Ipv4(_) | url::Host::Ipv6(_) => return None,
    };
    if !is_allowed_qq_cdn_host(&host_domain) {
        return None;
    }
    match (scheme, parsed.port()) {
        ("http", None | Some(80)) => {
            let _ = parsed.set_port(None);
            let _ = parsed.set_scheme("https");
        }
        ("https", None | Some(443)) => {
            if parsed.port() == Some(443) {
                let _ = parsed.set_port(None);
            }
        }
        _ => return None,
    }
    Some(parsed.to_string())
}

fn sanitize_qq_stream_base_url(raw: &str) -> Option<String> {
    let sanitized = sanitize_qq_stream_url(raw)?;
    let mut parsed = url::Url::parse(&sanitized).ok()?;
    parsed.set_query(None);
    parsed.set_fragment(None);
    let mut out = parsed.to_string();
    if !out.ends_with('/') {
        out.push('/');
    }
    Some(out)
}

fn collect_https_sip_mirrors(data: &Value) -> Vec<String> {
    let mut mirrors: Vec<String> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    if let Some(arr) = data.get("sip").and_then(Value::as_array) {
        for v in arr {
            if let Some(https) = v.as_str().and_then(sanitize_qq_stream_base_url) {
                if seen.insert(https.clone()) {
                    mirrors.push(https);
                }
            }
        }
    }
    if seen.insert(QQ_DEFAULT_STREAM_SIP.to_string()) {
        mirrors.push(QQ_DEFAULT_STREAM_SIP.to_string());
    }
    mirrors
}

fn build_stream_urls(sip_mirrors: &[String], purl: &str) -> Option<(String, Vec<String>)> {
    let clean_purl = purl.trim();
    if clean_purl.is_empty() || clean_purl.bytes().any(|b| b < 0x20 || b == 0x7f) {
        return None;
    }
    if clean_purl.starts_with("http://") || clean_purl.starts_with("https://") {
        let primary = sanitize_qq_stream_url(clean_purl)?;
        return Some((primary, Vec::new()));
    }
    if clean_purl.starts_with("//") {
        let primary = sanitize_qq_stream_url(&format!("https:{clean_purl}"))?;
        return Some((primary, Vec::new()));
    }
    // Reject scheme-prefixed non-HTTP URLs (e.g. `file://...`, `ftp://...`) or backslash tricks
    if clean_purl.contains("://") || clean_purl.contains('\\') {
        return None;
    }
    let rel = clean_purl.trim_start_matches('/');
    let mut all: Vec<String> = sip_mirrors
        .iter()
        .filter_map(|sip| sanitize_qq_stream_url(&format!("{sip}{rel}")))
        .collect();
    if all.is_empty() {
        let fallback = sanitize_qq_stream_url(&format!("{QQ_DEFAULT_STREAM_SIP}{rel}"))?;
        return Some((fallback, Vec::new()));
    }
    let primary = all.remove(0);
    Some((primary, all))
}

/// Derives the actual `(file_ext, quality_label, nominal_bitrate_kbps)` from the returned `purl`
/// path basename/extension/prefix so MP3/M4A downgrades are never cached as `.flac` or mislabeled.
fn infer_qq_stream_format_from_purl(
    purl: &str,
    fallback_ext: &str,
    fallback_qlabel: &str,
    fallback_kbps: u32,
) -> (String, String, u32) {
    let path_part = purl.split(['?', '#']).next().unwrap_or(purl).trim();
    let base = path_part.rsplit('/').next().unwrap_or(path_part).trim();
    let upper = base.to_ascii_uppercase();
    let purl_ext = base
        .rsplit_once('.')
        .map(|(_, e)| e.trim().to_ascii_lowercase())
        .filter(|e| {
            matches!(
                e.as_str(),
                "flac" | "mp3" | "m4a" | "mp4" | "aac" | "ogg" | "wav" | "ape"
            )
        });

    let effective_ext = purl_ext
        .as_deref()
        .unwrap_or(fallback_ext)
        .to_ascii_lowercase();

    // 1. Authoritative prefix directly present in `purl` basename (when consistent with actual ext)
    if upper.starts_with("AI00") && effective_ext == "flac" {
        return ("flac".to_string(), "臻品母带 FLAC".to_string(), 2304);
    }
    if upper.starts_with("Q000") && effective_ext == "flac" {
        return ("flac".to_string(), "Hi-Res FLAC".to_string(), 1920);
    }
    if upper.starts_with("F000") && effective_ext == "flac" {
        return ("flac".to_string(), "SQ 无损 FLAC".to_string(), 960);
    }
    if upper.starts_with("M800") && effective_ext == "mp3" {
        return ("mp3".to_string(), "HQ 320k MP3".to_string(), 320);
    }
    if upper.starts_with("M500") && effective_ext == "mp3" {
        return ("mp3".to_string(), "标准 128k MP3".to_string(), 128);
    }
    if upper.starts_with("C600") && matches!(effective_ext.as_str(), "m4a" | "mp4" | "aac") {
        return (effective_ext, "M4A 192k".to_string(), 192);
    }
    if upper.starts_with("C400") && matches!(effective_ext.as_str(), "m4a" | "mp4" | "aac") {
        return (effective_ext, "M4A 96k".to_string(), 96);
    }

    // 2. If `purl` is a trial clip (`RS02`) or its actual extension differs from requested `fallback_ext`,
    //    recompute label & bitrate strictly from the actual extension (never keep a stale FLAC label!).
    let ext_mismatch = purl_ext
        .as_deref()
        .is_some_and(|pe| !pe.eq_ignore_ascii_case(fallback_ext));
    if upper.starts_with("RS02") || ext_mismatch {
        return match effective_ext.as_str() {
            "flac" => ("flac".to_string(), "SQ 无损 FLAC".to_string(), 960),
            "mp3" => ("mp3".to_string(), "标准 128k MP3".to_string(), 128),
            "m4a" | "mp4" => ("m4a".to_string(), "M4A 标准".to_string(), 96),
            "aac" => ("aac".to_string(), "AAC 标准".to_string(), 128),
            "ogg" => ("ogg".to_string(), "OGG 标准".to_string(), 192),
            other => (other.to_string(), "标准音频".to_string(), 128),
        };
    }

    (
        effective_ext,
        fallback_qlabel.to_string(),
        fallback_kbps,
    )
}

/// Pure parser selecting the highest-priority plaintext stream from a batched `UrlGetVkey` /
/// `CgiGetVkey` response while populating HTTPS CDN `fallback_urls`, `expires_at_unix`, and trial flags.
///
/// Security: validates `sip`/`purl` against official QQ CDN domains and ALWAYS sets `cookie: None`
/// on the returned `ResolvedAudioStream` so session cookies never leak to media CDNs.
pub fn parse_qq_vkey_batch_response(
    json: &Value,
    chain: &[(&'static str, &'static str, &'static str, u32)],
    _cookie: Option<&str>,
    now_unix: u64,
) -> Option<ResolvedAudioStream> {
    let data = json.pointer("/req_0/data").unwrap_or(json);
    let midurlinfo = data.get("midurlinfo").and_then(Value::as_array)?;
    if midurlinfo.is_empty() {
        return None;
    }

    let sip_mirrors = collect_https_sip_mirrors(data);
    let expiration_secs = data.get("expiration").and_then(json_u64).unwrap_or(0);
    let expires_at_unix = (expiration_secs > 0).then(|| now_unix.saturating_add(expiration_secs));

    let make_stream = |entry: &Value,
                       fallback_ext: &str,
                       fallback_qlabel: &str,
                       fallback_kbps: u32|
     -> Option<ResolvedAudioStream> {
        let purl = entry.get("purl").and_then(Value::as_str)?.trim();
        if purl.is_empty() {
            return None;
        }
        let fname = entry
            .get("filename")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim();
        // Strictly reject QMC encrypted files (plaintext streams only)
        if is_encrypted_qq_filename(fname) || is_encrypted_qq_filename(purl) {
            return None;
        }

        let (url, fallback_urls) = build_stream_urls(&sip_mirrors, purl)?;
        let (actual_ext, actual_qlabel, actual_kbps) =
            infer_qq_stream_format_from_purl(purl, fallback_ext, fallback_qlabel, fallback_kbps);

        let try_begin = entry
            .get("trybegin")
            .or_else(|| entry.get("try_begin"))
            .and_then(json_u64)
            .filter(|&n| n > 0);
        let try_end = entry
            .get("tryend")
            .or_else(|| entry.get("try_end"))
            .and_then(json_u64)
            .filter(|&n| n > 0);
        let lower_fname = fname.to_ascii_lowercase();
        let lower_purl = purl.to_ascii_lowercase();
        let is_trial = lower_fname.starts_with("rs02")
            || lower_purl.contains("/rs02")
            || lower_purl.starts_with("rs02")
            || try_end.is_some();

        Some(ResolvedAudioStream {
            url,
            referer: QQ_REFERER.to_string(),
            cookie: None,
            file_ext: actual_ext.clone(),
            quality_label: if is_trial {
                format!("{actual_qlabel} (试听)")
            } else {
                actual_qlabel
            },
            nominal_bitrate_kbps: actual_kbps,
            is_trial,
            codec: codec_for_ext(&actual_ext).to_string(),
            fallback_urls,
            expires_at_unix,
            trial_start_ms: try_begin,
            trial_end_ms: try_end,
            ..Default::default()
        })
    };

    let mut best_trial: Option<ResolvedAudioStream> = None;

    // Match entries in requested quality priority order (by filename prefix first, then positional
    // ONLY when the entry's filename is absent or matches the expected prefix — preventing mislabeling
    // when upstream omits unavailable quality slots). Always prefer any full non-trial stream over a
    // trial/preview clip already present in the same batch (0 extra RTT).
    for (idx, &(prefix, ext, qlabel, kbps)) in chain.iter().enumerate() {
        let by_prefix = midurlinfo.iter().find(|item| {
            item.get("filename")
                .and_then(Value::as_str)
                .is_some_and(|f| f.starts_with(prefix))
                && item
                    .get("purl")
                    .and_then(Value::as_str)
                    .is_some_and(|p| !p.trim().is_empty())
        });
        let candidate = by_prefix.or_else(|| {
            midurlinfo.get(idx).filter(|item| {
                let f = item
                    .get("filename")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .trim();
                f.is_empty() || f.starts_with(prefix)
            })
        });
        if let Some(entry) = candidate {
            if let Some(stream) = make_stream(entry, ext, qlabel, kbps) {
                if !stream.is_trial {
                    return Some(stream);
                }
                best_trial = Some(pick_better_qq_trial(best_trial, stream));
            }
        }
    }

    // Fallback: inspect any remaining entry with a non-empty plaintext purl (e.g. server auto-selected)
    for entry in midurlinfo {
        let fname = entry
            .get("filename")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let (ext, qlabel, kbps) = if fname.starts_with("AI00") {
            ("flac", "臻品母带 FLAC", 2304)
        } else if fname.starts_with("Q000") {
            ("flac", "Hi-Res FLAC", 1920)
        } else if fname.ends_with(".flac") {
            ("flac", "SQ 无损 FLAC", 960)
        } else if fname.starts_with("M800") {
            ("mp3", "HQ 320k MP3", 320)
        } else if fname.ends_with(".mp3") {
            ("mp3", "标准 128k MP3", 128)
        } else {
            ("m4a", "M4A 标准", 96)
        };
        if let Some(stream) = make_stream(entry, ext, qlabel, kbps) {
            if !stream.is_trial {
                return Some(stream);
            }
            best_trial = Some(pick_better_qq_trial(best_trial, stream));
        }
    }

    best_trial
}

fn pick_better_qq_trial(
    current: Option<ResolvedAudioStream>,
    candidate: ResolvedAudioStream,
) -> ResolvedAudioStream {
    match current {
        None => candidate,
        Some(prev) => {
            if candidate.nominal_bitrate_kbps > prev.nominal_bitrate_kbps {
                candidate
            } else {
                prev
            }
        }
    }
}

async fn request_vkey_batch(
    module: &str,
    method: &str,
    song_mid: &str,
    media_mid: &str,
    chain: &[(&'static str, &'static str, &'static str, u32)],
    uin_param: &str,
    cookie: Option<&str>,
) -> Option<ResolvedAudioStream> {
    let filenames: Vec<String> = chain
        .iter()
        .map(|&(prefix, ext, _, _)| format!("{prefix}{media_mid}.{ext}"))
        .collect();
    let songmids: Vec<&str> = vec![song_mid; chain.len()];
    let songtypes: Vec<u8> = vec![0; chain.len()];

    let payload = json!({
        "req_0": {
            "module": module,
            "method": method,
            "param": {
                "guid": *QQ_SESSION_GUID,
                "songmid": songmids,
                "songtype": songtypes,
                "uin": uin_param,
                "loginflag": 1,
                "platform": "20",
                "filename": filenames
            }
        }
    });
    let vj = qq_musicu(payload, cookie).await.ok()?;
    let now_unix = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    parse_qq_vkey_batch_response(&vj, chain, None, now_unix)
}

/// Orchestrates the 4-stage QQ stream resolution pipeline without short-circuiting on trial clips:
/// any trial returned by an earlier stage is saved in `best_trial_fallback` while subsequent stages
/// (`CgiGetVkey`, `file.media_mid` hydration, default `CgiGetVkey`) still attempt to find a full stream.
async fn resolve_qq_stream_pipeline<F1, Fut1, F2, Fut2, F3, Fut3, F4, Fut4>(
    should_hydrate_media_mid: bool,
    initial_media_mid: &str,
    probe_url_vkey: F1,
    probe_cgi_vkey: F2,
    hydrate_media_mid: F3,
    probe_default_cgi: F4,
) -> Option<ResolvedAudioStream>
where
    F1: Fn(String) -> Fut1,
    Fut1: std::future::Future<Output = Option<ResolvedAudioStream>>,
    F2: Fn(String) -> Fut2,
    Fut2: std::future::Future<Output = Option<ResolvedAudioStream>>,
    F3: FnOnce() -> Fut3,
    Fut3: std::future::Future<Output = Option<String>>,
    F4: FnOnce() -> Fut4,
    Fut4: std::future::Future<Output = Option<ResolvedAudioStream>>,
{
    let mut best_trial_fallback: Option<ResolvedAudioStream> = None;

    // 1. Primary 1-RTT batched `music.vkey.GetVkey.UrlGetVkey`
    if let Some(stream) = probe_url_vkey(initial_media_mid.to_string()).await {
        if !stream.is_trial {
            return Some(stream);
        }
        best_trial_fallback = Some(pick_better_qq_trial(best_trial_fallback, stream));
    }

    // 2. Fallback 1-RTT batched `vkey.GetVkeyServer.CgiGetVkey`
    if let Some(stream) = probe_cgi_vkey(initial_media_mid.to_string()).await {
        if !stream.is_trial {
            return Some(stream);
        }
        best_trial_fallback = Some(pick_better_qq_trial(best_trial_fallback, stream));
    }

    // 3. Auto-hydrate real `file.media_mid` when caller didn't know it (or it matched `song_mid`)
    if should_hydrate_media_mid {
        if let Some(real_media_mid) = hydrate_media_mid().await {
            if !real_media_mid.is_empty() && real_media_mid != initial_media_mid {
                if let Some(stream) = probe_url_vkey(real_media_mid.clone()).await {
                    if !stream.is_trial {
                        return Some(stream);
                    }
                    best_trial_fallback = Some(pick_better_qq_trial(best_trial_fallback, stream));
                }
                if let Some(stream) = probe_cgi_vkey(real_media_mid).await {
                    if !stream.is_trial {
                        return Some(stream);
                    }
                    best_trial_fallback = Some(pick_better_qq_trial(best_trial_fallback, stream));
                }
            }
        }
    }

    // 4. Final default `CgiGetVkey` without explicit filename
    if let Some(stream) = probe_default_cgi().await {
        if !stream.is_trial {
            return Some(stream);
        }
        best_trial_fallback = Some(pick_better_qq_trial(best_trial_fallback, stream));
    }

    best_trial_fallback
}

/// Resolves a direct-playable QQ Music plaintext audio stream in **1 RTT** by batching the full
/// `QQQuality::fallback_chain()` into a single `music.vkey.GetVkey.UrlGetVkey` call (with
/// `vkey.GetVkeyServer.CgiGetVkey` fallback, automatic `media_mid` recovery, HTTPS CDN mirrors in
/// `fallback_urls`, and trial stream detection).
pub async fn resolve_song_stream(
    raw_song_mid: &str,
    media_mid_opt: Option<&str>,
    quality: QQQuality,
    cookie: Option<&str>,
) -> Result<ResolvedAudioStream, String> {
    let song_mid = strip_qq_id(raw_song_mid);
    if song_mid.is_empty() {
        return Err("无效的 QQ 音乐 songmid".to_string());
    }
    let explicit_media_mid = media_mid_opt
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let media_mid = explicit_media_mid.unwrap_or(&song_mid);
    let should_hydrate =
        explicit_media_mid.is_none() || explicit_media_mid == Some(song_mid.as_str());

    let auth = cookie.map(parse_qq_cookie_auth).unwrap_or_default();
    let uin_param = if auth.uin.is_empty() {
        "0".to_string()
    } else {
        auth.uin.clone()
    };
    let chain = quality.fallback_chain();

    let resolved = resolve_qq_stream_pipeline(
        should_hydrate,
        media_mid,
        |mm| {
            let sm = song_mid.clone();
            let uin = uin_param.clone();
            async move {
                request_vkey_batch(
                    "music.vkey.GetVkey",
                    "UrlGetVkey",
                    &sm,
                    &mm,
                    chain,
                    &uin,
                    cookie,
                )
                .await
            }
        },
        |mm| {
            let sm = song_mid.clone();
            let uin = uin_param.clone();
            async move {
                request_vkey_batch(
                    "vkey.GetVkeyServer",
                    "CgiGetVkey",
                    &sm,
                    &mm,
                    chain,
                    &uin,
                    cookie,
                )
                .await
            }
        },
        || {
            let sm = song_mid.clone();
            async move {
                fetch_song_detail(&sm, cookie)
                    .await
                    .ok()
                    .map(|m| m.media_mid)
                    .filter(|s| !s.is_empty())
            }
        },
        || {
            let sm = song_mid.clone();
            let uin = uin_param.clone();
            async move {
                let fallback_payload = json!({
                    "req_0": {
                        "module": "vkey.GetVkeyServer",
                        "method": "CgiGetVkey",
                        "param": {
                            "guid": *QQ_SESSION_GUID,
                            "songmid": [sm],
                            "songtype": [0],
                            "uin": uin,
                            "loginflag": 1,
                            "platform": "20"
                        }
                    }
                });
                let vj = qq_musicu(fallback_payload, cookie).await.ok()?;
                let now_unix = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map(|d| d.as_secs())
                    .unwrap_or(0);
                parse_qq_vkey_batch_response(&vj, &[], None, now_unix)
            }
        },
    )
    .await;

    resolved.ok_or_else(|| {
        "该曲目在 QQ 音乐需要绿钻 VIP 或受版权限制（可在设置粘贴 QQ 音乐 Cookie 解锁）"
            .to_string()
    })
}

// ============================================================================
// Direct Lyrics (`GetPlayLyricInfo` Base64 LRC/Trans/Roma + Legacy Fallback)
// ============================================================================

fn decode_maybe_base64_text(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    // Already plain LRC text
    if trimmed.starts_with('[') || trimmed.contains("\n[") {
        return decode_html_entities(trimmed);
    }
    // Try standard Base64 decoding (QQ `GetPlayLyricInfo` returns Base64-encoded UTF-8 LRC)
    let compact: String = trimmed.chars().filter(|c| !c.is_whitespace()).collect();
    if let Ok(bytes) = general_purpose::STANDARD.decode(compact.as_bytes()) {
        if let Ok(text) = String::from_utf8(bytes) {
            if text.contains('[') {
                return decode_html_entities(&text);
            }
        }
    }
    decode_html_entities(trimmed)
}

/// Strips QQ Music's empty `//` translation placeholders (e.g. `[00:12.34]//`) so untranslated
/// lines don't render literal slashes underneath lyrics.
fn clean_qq_secondary_lrc(raw: &str) -> Option<String> {
    let mut kept = Vec::new();
    let mut has_real_text = false;
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        // Inspect text after the last `]` timestamp tag
        if let Some(pos) = trimmed.rfind(']') {
            let body = trimmed[pos + 1..].trim();
            if body == "//" || body == "/" {
                continue;
            }
            if !body.is_empty() {
                has_real_text = true;
            }
        }
        kept.push(trimmed);
    }
    if has_real_text {
        Some(kept.join("\n"))
    } else {
        None
    }
}

/// Pure parser for both `music.musichallSong.PlayLyricInfo.GetPlayLyricInfo` (`crypt=0, qrc=0`)
/// and legacy `fcg_query_lyric_new.fcg` JSON payloads.
pub fn parse_qq_lyric_payload(json: &Value) -> Option<ParsedLyrics> {
    let node = json.pointer("/lyr/data").unwrap_or(json);
    let raw_lrc = node
        .get("lyric")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())?;
    let lrc = decode_maybe_base64_text(raw_lrc);
    if !lrc.contains('[') {
        return None;
    }

    let trans_clean = node
        .get("trans")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .map(decode_maybe_base64_text)
        .and_then(|s| clean_qq_secondary_lrc(&s));

    let roma_clean = node
        .get("roma")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .map(decode_maybe_base64_text)
        .and_then(|s| clean_qq_secondary_lrc(&s));

    let (secondary, label) = if trans_clean.is_some() {
        (trans_clean, "QQ 音乐歌词 (LRC + 翻译)")
    } else if roma_clean.is_some() {
        (roma_clean, "QQ 音乐歌词 (LRC + 音译)")
    } else {
        (None, "QQ 音乐歌词 (LRC)")
    };

    lyrics::parse_lrc_lyrics(&lrc, secondary.as_deref(), label)
}

/// Fetches direct QQ Music LRC + translation / romanization by exact `songmid` using modern
/// `music.musichallSong.PlayLyricInfo.GetPlayLyricInfo` (`crypt=0, qrc=0, trans=1, roma=1`)
/// with fallback to `c.y.qq.com/lyric/fcgi-bin/fcg_query_lyric_new.fcg`.
pub async fn fetch_lyrics_by_mid(raw_song_mid: &str, cookie: Option<&str>) -> Option<ParsedLyrics> {
    let mid = strip_qq_id(raw_song_mid);
    if mid.is_empty() {
        return None;
    }

    // 1. Primary: `music.musichallSong.PlayLyricInfo.GetPlayLyricInfo` (supports LRC + trans + roma)
    let param = if mid.bytes().all(|b| b.is_ascii_digit()) {
        json!({
            "crypt": 0,
            "lrc_t": 0,
            "qrc": 0,
            "qrc_t": 0,
            "roma": 1,
            "roma_t": 0,
            "trans": 1,
            "trans_t": 0,
            "type": 0,
            "songId": mid.parse::<u64>().unwrap_or(0)
        })
    } else {
        json!({
            "crypt": 0,
            "lrc_t": 0,
            "qrc": 0,
            "qrc_t": 0,
            "roma": 1,
            "roma_t": 0,
            "trans": 1,
            "trans_t": 0,
            "type": 0,
            "songMid": mid
        })
    };
    let payload = json!({
        "lyr": {
            "module": "music.musichallSong.PlayLyricInfo",
            "method": "GetPlayLyricInfo",
            "param": param
        }
    });
    if let Ok(json) = qq_musicu(payload, cookie).await {
        if let Some(parsed) = parse_qq_lyric_payload(&json) {
            return Some(parsed);
        }
    }

    // 2. Fallback: legacy `fcg_query_lyric_new.fcg` (validate & percent-encode `mid` cleanly)
    if !mid
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        return None;
    }
    let encoded_mid =
        percent_encoding::utf8_percent_encode(&mid, percent_encoding::NON_ALPHANUMERIC).to_string();
    let url = format!(
        "https://c.y.qq.com/lyric/fcgi-bin/fcg_query_lyric_new.fcg?songmid={encoded_mid}&format=json&nobase64=1"
    );
    let mut req = QQ_HTTP.get(&url).header("Referer", QQ_REFERER);
    if let Some(ck) = safe_qq_cookie_header(cookie) {
        req = req.header("Cookie", ck);
    }
    let resp = req.send().await.ok()?;
    let json: Value = resp.json().await.ok()?;
    parse_qq_lyric_payload(&json)
}

// ============================================================================
// Unit Tests (Offline, Pure-Rust, Zero Network Flakiness)
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_qq_cookie_multi_format_and_gtk() {
        // Standard browser cookie with QQ login
        let auth = parse_qq_cookie_auth(
            "Cookie: pgv_pvid=1; uin=o012345678; euin=7eoP7e4koi4qNn**; p_skey=abc123; qm_keyst=Q_H_L_5XYZ999; foo=bar",
        );
        assert_eq!(auth.uin, "12345678");
        assert_eq!(auth.keyst, "Q_H_L_5XYZ999");
        assert_eq!(auth.encrypt_uin, "7eoP7e4koi4qNn**");
        assert_eq!(auth.p_skey, "abc123");
        assert_eq!(auth.login_type, 2);
        assert!(auth.has_auth());
        assert_eq!(auth.g_tk, compute_qq_gtk("Q_H_L_5XYZ999"));
        assert_eq!(compute_qq_gtk(""), 5381);

        // WeChat cookie format (`wxuin` + `qqmusic_key` + DevTools tab format)
        let wx = parse_qq_cookie_auth(
            "wxuin\t1152921504606846976\t.qq.com\nqqmusic_key\tW_X_6ABC888\t.qq.com",
        );
        assert_eq!(wx.uin, "1152921504606846976");
        assert_eq!(wx.keyst, "W_X_6ABC888");
        assert_eq!(wx.login_type, 1);
        assert!(wx.has_auth());

        // Backwards-compatible tuple helper
        let (u, k) = parse_qq_cookie_fields("uin=o0998877; qm_keyst=Q_H_L_DEMO");
        assert_eq!(u, "998877");
        assert_eq!(k, "Q_H_L_DEMO");

        // Reject unrelated text
        assert!(normalize_qq_cookie("hello=world; foo=bar").is_empty());
    }

    #[test]
    fn test_qq_cover_pmid_sanitization_and_html_em_strip() {
        assert_eq!(
            qq_album_cover("003RMaRI1iFoYd_1").as_deref(),
            Some("https://y.gtimg.cn/music/photo_new/T002R500x500M000003RMaRI1iFoYd.jpg")
        );
        assert_eq!(qq_album_cover("000MkMni19ClKG"), None);
        assert_eq!(qq_album_cover("000MkMni19ClKG_2"), None);
        assert_eq!(
            qq_artist_avatar(
                "0025NhlN2yWrP4",
                Some("http://y.gtimg.cn/music/photo_new/T001R300x300M0000025NhlN2yWrP4.webp")
            )
            .as_deref(),
            Some("https://y.gtimg.cn/music/photo_new/T001R300x300M0000025NhlN2yWrP4.jpg")
        );
        assert_eq!(
            strip_html_em_tags("<em>晴天</em> &amp; <em>周杰伦</em>&#39;s Live<br/>2026"),
            "晴天 & 周杰伦's Live 2026"
        );
    }

    #[test]
    fn test_vkey_batch_priority_fallback_mirrors_and_trial() {
        let resp = json!({
            "req_0": {
                "code": 0,
                "data": {
                    "expiration": 80400,
                    "sip": [
                        "http://aqqmusic.tc.qq.com/",
                        "http://ws.stream.qqmusic.qq.com/"
                    ],
                    "midurlinfo": [
                        {"filename": "AI00002Test.flac", "purl": "", "result": 104003},
                        {"filename": "Q000002Test.flac", "purl": "", "result": 104003},
                        {"filename": "F000002Test.flac", "purl": "F000002Test.flac?vkey=AAA", "result": 0},
                        {"filename": "M800002Test.mp3", "purl": "M800002Test.mp3?vkey=BBB", "result": 0}
                    ]
                }
            }
        });
        let stream = parse_qq_vkey_batch_response(
            &resp,
            QQQuality::HiRes.fallback_chain(),
            None,
            1_700_000_000,
        )
        .expect("should pick highest available F000 FLAC");
        assert_eq!(stream.file_ext, "flac");
        assert_eq!(stream.codec, "flac");
        assert_eq!(stream.nominal_bitrate_kbps, 960);
        assert!(!stream.is_trial);
        assert_eq!(
            stream.url,
            "https://aqqmusic.tc.qq.com/F000002Test.flac?vkey=AAA"
        );
        assert_eq!(
            stream.fallback_urls,
            vec!["https://ws.stream.qqmusic.qq.com/F000002Test.flac?vkey=AAA".to_string()]
        );
        assert_eq!(stream.expires_at_unix, Some(1_700_080_400));

        // Encrypted QMC filename MUST be rejected; RS02 trial MUST be flagged `is_trial = true`
        let enc_and_trial = json!({
            "req_0": {
                "code": 0,
                "data": {
                    "sip": ["http://ws.stream.qqmusic.qq.com/"],
                    "midurlinfo": [
                        {"filename": "F0M0002Test.mflac", "purl": "F0M0002Test.mflac?vkey=ENC", "result": 0},
                        {"filename": "RS02002Test.mp3", "purl": "RS02002Test.mp3?vkey=TRY", "result": 0, "trybegin": 1000, "tryend": 31000}
                    ]
                }
            }
        });
        let trial_stream = parse_qq_vkey_batch_response(&enc_and_trial, &[], None, 1_700_000_000)
            .expect("should fall through encrypted file to trial");
        assert!(trial_stream.is_trial);
        assert_eq!(trial_stream.trial_start_ms, Some(1000));
        assert_eq!(trial_stream.trial_end_ms, Some(31000));
        assert!(trial_stream.quality_label.contains("试听"));
    }

    #[test]
    fn test_lyric_base64_trans_roma_and_slash_cleanup() {
        let lrc = "[00:01.00]Hello World\n[00:05.00]Second Line\n";
        let trans = "[00:01.00]你好世界\n[00:05.00]//\n";
        let roma = "[00:01.00]he lo wo rld\n[00:05.00]se kond la in\n";

        let payload = json!({
            "lyr": {
                "code": 0,
                "data": {
                    "lyric": general_purpose::STANDARD.encode(lrc),
                    "trans": general_purpose::STANDARD.encode(trans),
                    "roma": general_purpose::STANDARD.encode(roma)
                }
            }
        });
        let parsed = parse_qq_lyric_payload(&payload).expect("parse base64 qq lyric");
        assert_eq!(parsed.source_name, "QQ 音乐歌词 (LRC + 翻译)");
        assert_eq!(parsed.lines.len(), 2);
        assert_eq!(parsed.lines[0].translation.as_deref(), Some("你好世界"));
        // Line 2 had `//` placeholder -> stripped cleanly so translation is None
        assert_eq!(parsed.lines[1].translation, None);

        // When `trans` is only `//`, fall back to `roma`
        let roma_only_payload = json!({
            "lyr": {
                "code": 0,
                "data": {
                    "lyric": general_purpose::STANDARD.encode(lrc),
                    "trans": general_purpose::STANDARD.encode("[00:01.00]//\n"),
                    "roma": general_purpose::STANDARD.encode(roma)
                }
            }
        });
        let parsed_roma =
            parse_qq_lyric_payload(&roma_only_payload).expect("parse roma fallback lyric");
        assert_eq!(parsed_roma.source_name, "QQ 音乐歌词 (LRC + 音译)");
        assert_eq!(
            parsed_roma.lines[0].translation.as_deref(),
            Some("he lo wo rld")
        );
    }

    #[test]
    fn test_recent_plays_parser_and_artist_release_categorization() {
        let recent_json = json!({
            "recent": {
                "code": 0,
                "data": {
                    "songList": [
                        {
                            "playTime": 1_710_000_000u64,
                            "playCount": 7,
                            "songInfo": {
                                "mid": "001SongA",
                                "name": "Song A",
                                "singer": [{"name": "Artist A"}],
                                "album": {"mid": "002AlbA", "name": "Album A"},
                                "interval": 210
                            }
                        },
                        {
                            "playTime": 1_710_000_000u64,
                            "songInfo": {
                                "mid": "001SongA",
                                "name": "Song A Duplicate",
                                "singer": [{"name": "Artist A"}],
                                "album": {"mid": "002AlbA", "name": "Album A"},
                                "interval": 210
                            }
                        }
                    ]
                }
            }
        });
        let entries = parse_qq_recent_plays_response(&recent_json, 10);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].track.id, "qq:001SongA");
        assert_eq!(entries[0].played_at_unix, Some(1_710_000_000));
        assert_eq!(entries[0].play_count, Some(7));
        assert_eq!(entries[0].subtitle_badge.as_deref(), Some("播放 7 次"));

        let sample_albums = vec![
            (
                QQCard {
                    id: "a1".into(),
                    kind: "qq-album".into(),
                    title: "床边故事".into(),
                    ..Default::default()
                },
                "录音室专辑".to_string(),
            ),
            (
                QQCard {
                    id: "a2".into(),
                    kind: "qq-album".into(),
                    title: "说好不哭".into(),
                    ..Default::default()
                },
                "Single".to_string(),
            ),
            (
                QQCard {
                    id: "a3".into(),
                    kind: "qq-album".into(),
                    title: "地表最强演唱会 Live".into(),
                    ..Default::default()
                },
                "Live".to_string(),
            ),
            (
                QQCard {
                    id: "a4".into(),
                    kind: "qq-album".into(),
                    title: "不能说的秘密 电影原声带".into(),
                    ..Default::default()
                },
                "原声带".to_string(),
            ),
        ];
        let sections = categorize_qq_artist_releases(&sample_albums);
        assert_eq!(sections.len(), 4);
        assert_eq!(sections[0].key, "full-albums");
        assert_eq!(sections[1].key, "singles-eps");
        assert_eq!(sections[2].key, "live-albums");
        assert_eq!(sections[3].key, "compilations");
    }

    #[test]
    fn test_vkey_batch_never_mislabels_sparse_midurlinfo_and_handles_hires() {
        // Server omitted AI00/Q000/F000 slots and only returned index 0 = M800 MP3
        let sparse = json!({
            "req_0": {
                "code": 0,
                "data": {
                    "sip": ["http://aqqmusic.tc.qq.com/"],
                    "midurlinfo": [
                        {"filename": "M800002Test.mp3", "purl": "M800002Test.mp3?vkey=MP3OK", "result": 0}
                    ]
                }
            }
        });
        let stream = parse_qq_vkey_batch_response(
            &sparse,
            QQQuality::HiRes.fallback_chain(),
            None,
            1_700_000_000,
        )
        .expect("should match M800 accurately");
        assert_eq!(stream.file_ext, "mp3");
        assert_eq!(stream.codec, "mp3");
        assert_eq!(stream.nominal_bitrate_kbps, 320);
        assert_eq!(stream.quality_label, "HQ 320k MP3");

        // Hi-Res AI00 plaintext master selected first when available
        let master = json!({
            "req_0": {
                "code": 0,
                "data": {
                    "sip": ["https://ws.stream.qqmusic.qq.com/"],
                    "midurlinfo": [
                        {"filename": "AI00002Test.flac", "purl": "AI00002Test.flac?vkey=MASTER", "result": 0},
                        {"filename": "F000002Test.flac", "purl": "F000002Test.flac?vkey=SQ", "result": 0}
                    ]
                }
            }
        });
        let hi_stream = parse_qq_vkey_batch_response(
            &master,
            QQQuality::HiRes.fallback_chain(),
            None,
            1_700_000_000,
        )
        .expect("should pick AI00 master");
        assert_eq!(hi_stream.file_ext, "flac");
        assert_eq!(hi_stream.nominal_bitrate_kbps, 2304);
        assert_eq!(hi_stream.quality_label, "臻品母带 FLAC");
    }

    #[test]
    fn test_vip_summary_and_write_song_type_normalization() {
        let svip_v2 = json!({
            "data": {
                "v_vip_info": [{"super_vip": 1, "vip_level": 8}]
            }
        });
        let (is_vip, lvl, lbl) = parse_vip_summary(&svip_v2, &Value::Null, "12345");
        assert!(is_vip);
        assert_eq!(lvl, 8);
        assert_eq!(lbl, "超级会员 SVIP Lv.8");

        let login_fb = json!({"data": {"vip": 1, "level": 3}});
        let (is_vip2, _, lbl2) = parse_vip_summary(&Value::Null, &login_fb, "12345");
        assert!(is_vip2);
        assert_eq!(lbl2, "绿钻会员 VIP");

        let (is_vip3, _, _) = parse_vip_summary(&Value::Null, &Value::Null, "12345");
        assert!(!is_vip3);

        assert_eq!(normalize_qq_write_song_type(0), 0);
        assert_eq!(normalize_qq_write_song_type(1), 0);
        assert_eq!(normalize_qq_write_song_type(5), 5);
        assert_eq!(normalize_qq_write_song_type(111), 111);
        assert_eq!(normalize_qq_write_song_type(99), 1);
    }

    #[test]
    fn test_modern_song_parser_hires_traits_and_em_stripping() {
        let node = json!({
            "mid": "002TestHiRes",
            "name": "<em>夜曲</em>",
            "singer": [{"name": "<em>周杰伦</em>"}],
            "album": {"mid": "003RMaRI1iFoYd", "pmid": "003RMaRI1iFoYd_1", "name": "<em>十一月的萧邦</em>"},
            "file": {"media_mid": "009RealMedia", "size_hires": 0, "size_new": [12345678, 0, 0]},
            "pay": {"pay_play": 1},
            "interval": 226
        });
        let tr = parse_qq_song_modern(&node, None).expect("parse modern song");
        assert_eq!(tr.id, "qq:002TestHiRes");
        assert_eq!(tr.catalog_id.as_deref(), Some("009RealMedia"));
        assert_eq!(tr.name, "夜曲");
        assert_eq!(tr.artist_name, "周杰伦");
        assert_eq!(tr.album_name, "十一月的萧邦");
        assert!(tr.audio_traits.iter().any(|t| t == "hi-res-lossless"));
        assert!(tr.audio_traits.iter().any(|t| t == "vip"));
    }

    #[test]
    fn test_vkey_batch_prefers_full_lower_tier_over_higher_tier_trial() {
        let resp = json!({
            "req_0": {
                "code": 0,
                "data": {
                    "sip": ["https://ws.stream.qqmusic.qq.com/"],
                    "midurlinfo": [
                        {
                            "filename": "F000002Test.flac",
                            "purl": "F000002Test.flac?vkey=TRIAL",
                            "result": 0,
                            "trybegin": 0,
                            "tryend": 30000
                        },
                        {
                            "filename": "M500002Test.mp3",
                            "purl": "M500002Test.mp3?vkey=FULL128",
                            "result": 0
                        }
                    ]
                }
            }
        });
        let stream = parse_qq_vkey_batch_response(
            &resp,
            QQQuality::Flac.fallback_chain(),
            None,
            1_700_000_000,
        )
        .expect("full M500 must beat trial F000 in same batch");
        assert!(!stream.is_trial);
        assert_eq!(stream.file_ext, "mp3");
        assert_eq!(stream.nominal_bitrate_kbps, 128);
        assert!(stream.url.contains("vkey=FULL128"));

        // When only a trial stream exists across the batch, return `best_trial`
        let trial_only = json!({
            "req_0": {
                "code": 0,
                "data": {
                    "sip": ["https://ws.stream.qqmusic.qq.com/"],
                    "midurlinfo": [
                        {
                            "filename": "F000002Test.flac",
                            "purl": "F000002Test.flac?vkey=TRIAL_ONLY",
                            "result": 0,
                            "trybegin": 1000,
                            "tryend": 31000
                        }
                    ]
                }
            }
        });
        let fallback_trial = parse_qq_vkey_batch_response(
            &trial_only,
            QQQuality::Flac.fallback_chain(),
            None,
            1_700_000_000,
        )
        .expect("should return best_trial when no full tier exists");
        assert!(fallback_trial.is_trial);
        assert_eq!(fallback_trial.file_ext, "flac");
        assert_eq!(fallback_trial.trial_end_ms, Some(31000));
    }

    #[test]
    fn test_stream_cookie_stripped_cdn_allowlisted_and_multiline_cookie_normalized() {
        let multiline = "uin=o0123456\r\nqm_keyst=Q_H_L_SECRET\nfoo=bar";
        let resp = json!({
            "req_0": {
                "code": 0,
                "data": {
                    "sip": [
                        "http://127.0.0.1:8080/",
                        "http://192.168.1.9/",
                        "https://evil.example.com/",
                        "http://aqqmusic.tc.qq.com/"
                    ],
                    "midurlinfo": [
                        {"filename": "M500002Test.mp3", "purl": "M500002Test.mp3?vkey=OK", "result": 0}
                    ]
                }
            }
        });
        let stream = parse_qq_vkey_batch_response(
            &resp,
            QQQuality::Mp3_128.fallback_chain(),
            Some(multiline),
            1_700_000_000,
        )
        .expect("should keep official QQ mirror and strip untrusted SIPs");
        assert_eq!(stream.cookie, None, "QQ stream must never carry session cookie");
        assert_eq!(stream.url, "https://aqqmusic.tc.qq.com/M500002Test.mp3?vkey=OK");
        assert_eq!(
            stream.fallback_urls,
            vec!["https://ws.stream.qqmusic.qq.com/M500002Test.mp3?vkey=OK".to_string()]
        );

        // Untrusted absolute or protocol-relative `purl` must be rejected
        for bad_purl in [
            "http://127.0.0.1/evil.mp3",
            "https://evil.example.com/evil.mp3",
            "//evil.example.com/evil.mp3",
            "file:///C:/Windows/win.ini",
        ] {
            let bad_resp = json!({
                "req_0": {
                    "code": 0,
                    "data": {
                        "sip": ["https://ws.stream.qqmusic.qq.com/"],
                        "midurlinfo": [{"filename": "M500002Test.mp3", "purl": bad_purl, "result": 0}]
                    }
                }
            });
            assert!(
                parse_qq_vkey_batch_response(&bad_resp, &[], None, 0).is_none(),
                "must reject untrusted purl: {bad_purl}"
            );
        }

        // Multi-line pasted cookie normalizes cleanly into a valid single-line HTTP header
        let hdr = safe_qq_cookie_header(Some(multiline)).expect("normalized header");
        assert!(!hdr.contains('\n') && !hdr.contains('\r'));
        assert!(reqwest::header::HeaderValue::from_str(&hdr).is_ok());
    }

    #[test]
    fn test_vkey_purl_derives_actual_ext_codec_and_label_on_downgrade() {
        // Requested F000 FLAC, server downgraded to RS02 MP3 trial clip
        let downgraded_trial = json!({
            "req_0": {
                "code": 0,
                "data": {
                    "sip": ["https://ws.stream.qqmusic.qq.com/"],
                    "midurlinfo": [{
                        "filename": "F000002Test.flac",
                        "purl": "RS02002Test.mp3?vkey=TRYMP3",
                        "trybegin": 0,
                        "tryend": 30000
                    }]
                }
            }
        });
        let s = parse_qq_vkey_batch_response(
            &downgraded_trial,
            QQQuality::Flac.fallback_chain(),
            None,
            1_700_000_000,
        )
        .expect("downgraded trial parsed");
        assert!(s.is_trial);
        assert_eq!(s.file_ext, "mp3");
        assert_eq!(s.codec, "mp3");
        assert_eq!(s.nominal_bitrate_kbps, 128);
        assert!(!s.quality_label.contains("FLAC"));
        assert!(s.quality_label.contains("MP3"));

        // Requested AI00 FLAC, server returned C400 M4A
        let downgraded_m4a = json!({
            "req_0": {
                "code": 0,
                "data": {
                    "sip": ["https://ws.stream.qqmusic.qq.com/"],
                    "midurlinfo": [{
                        "filename": "AI00002Test.flac",
                        "purl": "amobile.music.tc.qq.com/C400002Test.m4a?vkey=M4AOK"
                    }]
                }
            }
        });
        let s2 = parse_qq_vkey_batch_response(
            &downgraded_m4a,
            QQQuality::HiRes.fallback_chain(),
            None,
            1_700_000_000,
        )
        .expect("downgraded m4a parsed");
        assert!(!s2.is_trial);
        assert_eq!(s2.file_ext, "m4a");
        assert_eq!(s2.codec, "aac");
        assert_eq!(s2.nominal_bitrate_kbps, 96);
        assert!(!s2.quality_label.contains("FLAC"));
    }

    #[test]
    fn test_resolve_qq_stream_pipeline_does_not_short_circuit_on_trial() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("rt");

        let trial_stream = ResolvedAudioStream {
            url: "https://ws.stream.qqmusic.qq.com/RS02001.mp3?vkey=T".to_string(),
            file_ext: "mp3".to_string(),
            nominal_bitrate_kbps: 128,
            is_trial: true,
            ..Default::default()
        };
        let full_stream = ResolvedAudioStream {
            url: "https://ws.stream.qqmusic.qq.com/F000REAL.flac?vkey=F".to_string(),
            file_ext: "flac".to_string(),
            nominal_bitrate_kbps: 960,
            is_trial: false,
            ..Default::default()
        };

        // Step 1 returns trial; Step 3 hydrates real media_mid and finds full FLAC -> must return full!
        let ts = trial_stream.clone();
        let fs = full_stream.clone();
        let picked = rt
            .block_on(resolve_qq_stream_pipeline(
                true,
                "songMidA",
                move |mm| {
                    let t = ts.clone();
                    let f = fs.clone();
                    async move {
                        if mm == "realMediaMidB" {
                            Some(f)
                        } else {
                            Some(t)
                        }
                    }
                },
                |_mm| async { None },
                || async { Some("realMediaMidB".to_string()) },
                || async { None },
            ))
            .expect("should resolve full stream after media_mid hydration");
        assert!(!picked.is_trial);
        assert_eq!(picked.url, full_stream.url);

        // When no step finds a full stream, return `best_trial_fallback`
        let ts2 = trial_stream.clone();
        let fallback = rt
            .block_on(resolve_qq_stream_pipeline(
                true,
                "songMidA",
                move |_mm| {
                    let t = ts2.clone();
                    async move { Some(t) }
                },
                |_mm| async { None },
                || async { None },
                || async { None },
            ))
            .expect("should fall back to trial when no full stream exists");
        assert!(fallback.is_trial);
        assert_eq!(fallback.url, trial_stream.url);
    }

    #[test]
    fn test_qq_cookie_last_wins_and_wechat_wxuin_precedence() {
        let dup = parse_qq_cookie_auth("uin=12345; qm_keyst=OLD_EXPIRED; qm_keyst=NEW_VALID");
        assert_eq!(dup.keyst, "NEW_VALID");
        assert!(dup.normalized_cookie.contains("qm_keyst=NEW_VALID"));
        assert!(!dup.normalized_cookie.contains("OLD_EXPIRED"));

        let wx = parse_qq_cookie_auth(
            "o_cookie=999888777; tmeLoginType=1; wxuin=1152921504606846976; qm_keyst=W_X_TOKEN",
        );
        assert_eq!(wx.uin, "1152921504606846976");
        assert_eq!(wx.login_type, 1);
        assert!(wx.has_auth());
    }

    #[test]
    fn test_verify_account_profile_failures_and_auth_confirmation() {
        let authed = parse_qq_cookie_auth("uin=123456; qm_keyst=Q_H_L_TOKEN");
        let public_only = parse_qq_cookie_auth("uin=123456");

        // Offline / transport failures MUST return Err (never logged_in: true)
        assert!(evaluate_qq_account_profile(
            &authed,
            Err("network timeout".to_string()),
            Err("network timeout".to_string()),
        )
        .is_err());

        // musicu transport error with public legacy response cannot claim logged_in: true
        assert!(evaluate_qq_account_profile(
            &authed,
            Err("dns failure".to_string()),
            Ok(json!({"code": 0, "data": {"creator": {"nick": "PublicUser"}}})),
        )
        .is_err());

        // Public-only uin (no qm_keyst) MUST report logged_in: false
        let pub_prof = evaluate_qq_account_profile(
            &public_only,
            Ok(json!({
                "code": 0,
                "header": {"code": 0, "data": {"Info": {"BaseInfo": {"Name": "PublicNick"}}}}
            })),
            Ok(json!({"code": 0, "data": {"creator": {"nick": "PublicNick"}}})),
        )
        .expect("public profile Ok");
        assert!(!pub_prof.logged_in);

        // Expired/bogus qm_keyst (`vip_login.code == 1000`) MUST report logged_in: false
        let expired_prof = evaluate_qq_account_profile(
            &authed,
            Ok(json!({
                "code": 0,
                "header": {"code": 0, "data": {"Info": {"BaseInfo": {"Name": "Alice"}}}},
                "vip_login": {"code": 1000}
            })),
            Ok(json!({"code": 1000})),
        )
        .expect("expired profile Ok");
        assert!(!expired_prof.logged_in);
        assert!(!expired_prof.is_vip);

        // Confirmed authenticated response reports logged_in: true
        let ok_prof = evaluate_qq_account_profile(
            &authed,
            Ok(json!({
                "code": 0,
                "header": {"code": 0, "data": {"Info": {"BaseInfo": {"Name": "Alice", "EncryptedUin": "e123"}}}},
                "vip_v2": {"code": 0, "data": {"v_vip_info": [{"vip": 1, "vip_level": 6}]}},
                "vip_login": {"code": 0, "data": {"vip": 1, "uin": 123456}}
            })),
            Ok(json!({"code": 0})),
        )
        .expect("confirmed auth Ok");
        assert!(ok_prof.logged_in);
        assert!(ok_prof.is_vip);
        assert_eq!(ok_prof.nickname, "Alice");
    }

    #[test]
    fn test_offset_pagination_advances_by_raw_len_not_added() {
        use std::sync::{Arc, Mutex};

        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("rt");

        let make_tr = |idx: usize| AgentTrackInput {
            id: format!("qq:MID{idx:04}"),
            name: format!("Track {idx}"),
            ..Default::default()
        };

        // Page 1: server caps page size at 50 (< 100) and 2 entries were unparseable -> raw_count=50, tracks=48
        let first_page = QqPlaylistPage {
            tracks: (0..48).map(make_tr).collect(),
            total_song_num: Some(120),
            raw_count: 50,
        };
        let requested_offsets: Arc<Mutex<Vec<usize>>> = Arc::new(Mutex::new(Vec::new()));
        let req_clone = requested_offsets.clone();

        let all = rt.block_on(paginate_qq_offset_pages_with_fetcher(
            first_page,
            300,
            16,
            move |offset| {
                let log = req_clone.clone();
                async move {
                    log.lock().unwrap().push(offset);
                    match offset {
                        50 => Ok(QqPlaylistPage {
                            tracks: (50..100).map(make_tr).collect(),
                            total_song_num: Some(120),
                            raw_count: 50,
                        }),
                        100 => Ok(QqPlaylistPage {
                            tracks: (100..120).map(make_tr).collect(),
                            total_song_num: Some(120),
                            raw_count: 20,
                        }),
                        _ => Ok(QqPlaylistPage::default()),
                    }
                }
            },
        ));

        assert_eq!(*requested_offsets.lock().unwrap(), vec![50, 100]);
        assert_eq!(all.len(), 118);
    }

    #[test]
    fn test_strip_html_em_tags_preserves_angle_bracketed_titles() {
        assert_eq!(strip_html_em_tags("&lt;你的名字。&gt;"), "<你的名字。>");
        assert_eq!(
            strip_html_em_tags("<em>&lt;你的名字。&gt;</em> 主题曲"),
            "<你的名字。> 主题曲"
        );
        assert_eq!(strip_html_em_tags("<你的名字。>"), "<你的名字。>");
        assert_eq!(
            strip_html_em_tags("<em>晴天</em> &amp;lt;Live&amp;gt;"),
            "晴天 &lt;Live&gt;"
        );
    }

    #[test]
    fn test_user_playlists_includes_liked_when_legacy_mymusic_id_is_zero() {
        let auth = parse_qq_cookie_auth("uin=123456; qm_keyst=Q_H_L_TOKEN");
        let legacy = json!({
            "data": {
                "mymusic": [{ "id": 0, "num0": 25 }]
            }
        });
        let musicu = json!({
            "created": {
                "data": {
                    "v_playlist": [
                        { "dirId": 201, "tid": "0", "dirName": "我喜欢" },
                        { "dirId": 1, "tid": "8888", "dirName": "通勤歌单", "songNum": 12 }
                    ]
                }
            }
        });
        let (cards, _) = build_user_playlists_initial(&auth, &musicu, &legacy);
        assert_eq!(cards.len(), 2);
        assert_eq!(cards[0].title, "我喜欢 (QQ音乐)");
        assert_eq!(cards[0].kind, "qq-liked");
        assert_eq!(cards[0].id, "201");
        assert_eq!(cards[0].item_count, Some(25));
        assert_eq!(cards[1].id, "8888");
    }
}
