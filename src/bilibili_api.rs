use crate::am_agent::AgentTrackInput;
use crate::am_api::{EditorialItem, EditorialShelf, EditorialShelfKind};
use crate::backends::{BilibiliQuality, NetEaseQrState, ResolvedAudioStream};
use crate::listen_together::md5_hex;
use once_cell::sync::Lazy;
use percent_encoding::{utf8_percent_encode, AsciiSet, NON_ALPHANUMERIC};
use qrcode::{Color as QrColor, QrCode};
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashSet;
use std::sync::RwLock;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const BILI_UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";
const BILI_REFERER: &str = "https://www.bilibili.com";
const BILI_ORIGIN: &str = "https://www.bilibili.com";
const WBI_CACHE_TTL: Duration = Duration::from_secs(6 * 3600);
const BUVID_CACHE_TTL: Duration = Duration::from_secs(12 * 3600);

/// Official Bilibili WBI mixin permutation table (64 entries -> first 32 characters form `mixin_key`).
const MIXIN_KEY_ENC_TAB: [usize; 64] = [
    46, 47, 18, 2, 53, 8, 23, 32, 15, 50, 10, 31, 58, 3, 45, 35,
    27, 43, 5, 49, 33, 9, 42, 19, 29, 28, 14, 39, 12, 38, 41, 13,
    37, 48, 7, 16, 24, 55, 40, 61, 26, 17, 0, 1, 60, 51, 30, 4,
    22, 25, 54, 21, 56, 59, 6, 63, 57, 62, 11, 36, 20, 34, 44, 52,
];

/// RFC 3986 unreserved characters (`A-Z`, `a-z`, `0-9`, `-`, `_`, `.`, `~`) left unencoded;
/// spaces encode as `%20` (required by Bilibili WBI signature verification).
const RFC3986_ENCODE_SET: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'_')
    .remove(b'.')
    .remove(b'~');

static BILI_HTTP: Lazy<reqwest::Client> = Lazy::new(|| {
    reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(6))
        .timeout(Duration::from_secs(15))
        .pool_max_idle_per_host(16)
        .tcp_nodelay(true)
        .user_agent(BILI_UA)
        .build()
        .expect("bilibili http client")
});

static BILI_REDIRECT_HTTP: Lazy<reqwest::Client> = Lazy::new(|| {
    reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(5))
        .timeout(Duration::from_secs(8))
        .redirect(reqwest::redirect::Policy::none())
        .tcp_nodelay(true)
        .user_agent(BILI_UA)
        .build()
        .expect("bilibili redirect http client")
});

#[derive(Clone, Debug)]
struct CachedBuvid {
    buvid3: String,
    buvid4: String,
    b_nut: String,
    fetched_at: Instant,
}

#[derive(Clone, Debug)]
struct CachedWbiKey {
    mixin_key: String,
    fetched_at: Instant,
}

static BUVID_CACHE: Lazy<RwLock<Option<CachedBuvid>>> = Lazy::new(|| RwLock::new(None));
static BUVID_FETCH_LOCK: Lazy<tokio::sync::Mutex<()>> = Lazy::new(|| tokio::sync::Mutex::new(()));

static WBI_KEY_CACHE: Lazy<RwLock<Option<CachedWbiKey>>> = Lazy::new(|| RwLock::new(None));
static WBI_FETCH_LOCK: Lazy<tokio::sync::Mutex<()>> = Lazy::new(|| tokio::sync::Mutex::new(()));

static SHORT_LINK_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"(?i)https?://(?:b23\.tv|bili2233\.cn)/[0-9A-Za-z_-]+")
        .expect("valid b23 short link regex")
});
static SEASON_URL_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"(?i)space\.bilibili\.com/(\d+)/(?:channel/collectiondetail\?[^#\s]*?sid=|lists/)(\d+)")
        .expect("valid season url regex")
});
static FAV_FID_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"(?i)[?&]fid=(\d+)").expect("valid fav fid regex")
});
static FAV_ML_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"(?i)(?:^|[^0-9A-Za-z_])ml(\d+)(?:$|[^0-9A-Za-z_])").expect("valid fav ml regex")
});
static BV_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"(?:^|[^0-9A-Za-z_])([Bb][Vv][0-9A-Za-z]{10})(?:$|[^0-9A-Za-z_])")
        .expect("valid bvid regex")
});
static AV_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"(?i)(?:^|[^0-9A-Za-z_])av(\d+)(?:$|[^0-9A-Za-z_])").expect("valid aid regex")
});
static PAGE_QUERY_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"(?i)[?&]p=(\d+)").expect("valid page query regex")
});
static SPACE_URL_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"(?i)space\.bilibili\.com/(\d+)").expect("valid space url regex")
});
static UID_PREFIX_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"(?i)^\s*uid\s*[:：]\s*(\d+)\s*$").expect("valid uid prefix regex")
});

// ============================================================================
// Exact Public API Types
// ============================================================================

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct BiliAccountInfo {
    pub logged_in: bool,
    pub uid: u64,
    pub nickname: String,
    pub is_vip: bool,
    pub vip_label: String,
    pub avatar_url: Option<String>,
    pub message: String,
}

#[derive(Clone, Debug)]
pub struct BiliQrPollResult {
    pub code: i64, // 0=success, 86101=not scanned, 86090=scanned waiting confirm, 86038=expired
    pub message: String,
    pub cookie: Option<String>,
}

#[derive(Clone, Debug)]
pub struct BiliCard {
    pub id: String,
    pub kind: String, // "bili-video", "bili-fav", "bili-up", "bili-season", "bili-channel"
    pub title: String,
    pub subtitle: String,
    pub description: String,
    pub artwork_url: Option<String>,
    pub badge: Option<String>,
    pub track_input: Option<AgentTrackInput>,
}

#[derive(Clone, Debug)]
pub struct BiliDetail {
    pub id: String,
    pub kind: String,
    pub title: String,
    pub subtitle: String,
    pub description: String,
    pub artwork_url: Option<String>,
    pub tracks: Vec<AgentTrackInput>,
    pub related_cards: Vec<BiliCard>,
}

#[derive(Clone, Debug)]
pub struct BiliHomeBundle {
    pub shelves: Vec<EditorialShelf>,
    pub browse_shelves: Vec<EditorialShelf>,
    pub fav_folders: Vec<BiliCard>,
    pub tracks: Vec<AgentTrackInput>,
}

#[derive(Clone, Debug, Default)]
pub struct BiliSearchResult {
    pub songs: Vec<AgentTrackInput>,
    pub cards: Vec<BiliCard>,
    pub direct_detail: Option<BiliDetail>, // populated when user pastes BV/av/b23.tv/ml/space URL directly!
}

/// Parsed direct link / ID target from the Search box.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BiliInputTarget {
    VideoBv { bvid: String, page: Option<u32> },
    VideoAv { aid: u64, page: Option<u32> },
    ShortLink { url: String },
    Favorite { media_id: String },
    UpSpace { mid: String },
    Season { mid: String, season_id: String },
}

/// Curated Browse audio-only channels tailored to sleep / focus / radio listening.
struct BiliChannelPreset {
    id: &'static str,
    title: &'static str,
    subtitle: &'static str,
    badge: &'static str,
    keyword: &'static str,
}

const BILI_CHANNEL_PRESETS: &[BiliChannelPreset] = &[
    BiliChannelPreset {
        id: "ASMR 助眠",
        title: "ASMR 助眠",
        subtitle: "沉浸触发音 · 轻柔耳语与助眠音声",
        badge: "ASMR",
        keyword: "ASMR 助眠 无人声",
    },
    BiliChannelPreset {
        id: "雨声白噪音",
        title: "雨声白噪音",
        subtitle: "窗外落雨 · 雷雨夜与温柔环境音",
        badge: "白噪音",
        keyword: "雨声 白噪音 助眠 长音频",
    },
    BiliChannelPreset {
        id: "壁炉与自然声",
        title: "壁炉与自然声",
        subtitle: "木柴噼啪 · 溪流森林与海浪氛围",
        badge: "自然声",
        keyword: "壁炉 篝火 自然白噪音 助眠",
    },
    BiliChannelPreset {
        id: "睡前有声故事",
        title: "睡前有声故事",
        subtitle: "晚安有声书 · 温和朗读伴你入眠",
        badge: "有声书",
        keyword: "睡前故事 有声书 助眠",
    },
    BiliChannelPreset {
        id: "深夜情感电台",
        title: "深夜情感电台",
        subtitle: "城市夜话 · 陪伴解忧治愈播客",
        badge: "电台",
        keyword: "深夜电台 情感电台 治愈 助眠",
    },
    BiliChannelPreset {
        id: "Lo-Fi 专注学习",
        title: "Lo-Fi 专注学习",
        subtitle: "工作学习背景音 · 柔和节拍不打扰",
        badge: "专注",
        keyword: "lofi 纯音乐 学习 专注",
    },
    BiliChannelPreset {
        id: "国风纯音乐",
        title: "国风纯音乐",
        subtitle: "古筝竹笛 · 江南烟雨与禅意轻音",
        badge: "国风",
        keyword: "国风 纯音乐 古筝 助眠",
    },
    BiliChannelPreset {
        id: "相声评书与播客",
        title: "相声评书与播客",
        subtitle: "经典单口 · 历史评书与趣味闲谈",
        badge: "播客",
        keyword: "相声 评书 睡前 助眠",
    },
];

// ============================================================================
// Pure Helpers: Time, Cover URL, HTML Cleaning, Duration, Cookies, WBI, Input
// ============================================================================

fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Normalizes Bilibili artwork/avatar URLs (`//i0.hdslb.com/...`, `http://...`) to `https://...`.
pub fn normalize_bili_cover_url(raw: Option<&str>) -> Option<String> {
    let s = raw?.trim();
    if s.is_empty() {
        return None;
    }
    if let Some(rest) = s.strip_prefix("https://") {
        if rest.trim().is_empty() {
            None
        } else {
            Some(s.to_string())
        }
    } else if let Some(rest) = s.strip_prefix("http://") {
        if rest.trim().is_empty() {
            None
        } else {
            Some(format!("https://{rest}"))
        }
    } else if let Some(rest) = s.strip_prefix("//") {
        if rest.trim().is_empty() {
            None
        } else {
            Some(format!("https://{rest}"))
        }
    } else {
        None
    }
}

/// Strips HTML tags (such as `<em class="keyword">...</em>`) and decodes named/numeric HTML entities.
pub fn strip_html_and_unescape(raw: &str) -> String {
    let mut no_tags = String::with_capacity(raw.len());
    let mut in_tag = false;
    for ch in raw.chars() {
        match ch {
            '<' => in_tag = true,
            '>' if in_tag => in_tag = false,
            _ if !in_tag => no_tags.push(ch),
            _ => {}
        }
    }

    let mut decoded = String::with_capacity(no_tags.len());
    let mut rest = no_tags.as_str();
    while let Some(amp_idx) = rest.find('&') {
        decoded.push_str(&rest[..amp_idx]);
        let after = &rest[amp_idx..];
        if let Some(semi) = after.find(';') {
            if semi <= 12 {
                let entity = &after[1..semi];
                if let Some(ch) = decode_html_entity(entity) {
                    decoded.push(ch);
                    rest = &after[semi + 1..];
                    continue;
                }
            }
        }
        decoded.push('&');
        rest = &after[1..];
    }
    decoded.push_str(rest);

    let mut collapsed = String::with_capacity(decoded.len());
    let mut prev_ws = false;
    for ch in decoded.chars() {
        if ch.is_whitespace() {
            if !prev_ws && !collapsed.is_empty() {
                collapsed.push(' ');
            }
            prev_ws = true;
        } else {
            prev_ws = false;
            collapsed.push(ch);
        }
    }
    collapsed.trim().to_string()
}

fn decode_html_entity(entity: &str) -> Option<char> {
    match entity {
        "amp" => Some('&'),
        "quot" => Some('"'),
        "apos" => Some('\''),
        "lt" => Some('<'),
        "gt" => Some('>'),
        "nbsp" => Some(' '),
        _ => {
            if let Some(hex) = entity
                .strip_prefix("#x")
                .or_else(|| entity.strip_prefix("#X"))
            {
                u32::from_str_radix(hex, 16).ok().and_then(char::from_u32)
            } else if let Some(dec) = entity.strip_prefix('#') {
                dec.parse::<u32>().ok().and_then(char::from_u32)
            } else {
                None
            }
        }
    }
}

/// Parses Bilibili duration strings (`"MM:SS"`, `"HH:MM:SS"`, `"120:05"`, `"360"`) into seconds.
pub fn parse_duration_str(raw: &str) -> f64 {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return 0.0;
    }
    if let Ok(secs) = trimmed.parse::<f64>() {
        return if secs.is_finite() && secs >= 0.0 {
            secs
        } else {
            0.0
        };
    }
    let parts: Vec<&str> = trimmed.split(':').map(str::trim).collect();
    match parts.as_slice() {
        [m, s] => {
            let mm = m.parse::<u64>().unwrap_or(0);
            let ss = s.parse::<u64>().unwrap_or(0);
            (mm.saturating_mul(60).saturating_add(ss)) as f64
        }
        [h, m, s] => {
            let hh = h.parse::<u64>().unwrap_or(0);
            let mm = m.parse::<u64>().unwrap_or(0);
            let ss = s.parse::<u64>().unwrap_or(0);
            (hh.saturating_mul(3600)
                .saturating_add(mm.saturating_mul(60))
                .saturating_add(ss)) as f64
        }
        _ => 0.0,
    }
}

fn parse_duration_value(v: Option<&Value>) -> f64 {
    match v {
        Some(Value::Number(n)) => n.as_f64().filter(|x| x.is_finite() && *x >= 0.0).unwrap_or(0.0),
        Some(Value::String(s)) => parse_duration_str(s),
        _ => 0.0,
    }
}

fn format_duration_brief(sec: f64) -> String {
    let total = sec.max(0.0).round() as u64;
    let h = total / 3600;
    let m = (total % 3600) / 60;
    let s = total % 60;
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else if total > 0 {
        format!("{m:02}:{s:02}")
    } else {
        String::new()
    }
}

fn format_play_count(n: u64) -> String {
    if n >= 100_000_000 {
        format!("{:.1}亿播放", n as f64 / 100_000_000.0)
    } else if n >= 10_000 {
        format!("{:.1}万播放", n as f64 / 10_000.0)
    } else if n > 0 {
        format!("{n}播放")
    } else {
        String::new()
    }
}

fn format_video_subtitle(author: &str, duration_sec: f64, play_count: u64) -> String {
    let mut parts = Vec::new();
    let clean_author = author.trim();
    if !clean_author.is_empty() {
        parts.push(clean_author.to_string());
    }
    let dur = format_duration_brief(duration_sec);
    if !dur.is_empty() {
        parts.push(dur);
    }
    let plays = format_play_count(play_count);
    if !plays.is_empty() {
        parts.push(plays);
    }
    if parts.is_empty() {
        "B 站音频".to_string()
    } else {
        parts.join(" · ")
    }
}

/// Returns true if the cookie string contains a non-empty `SESSDATA` value.
pub fn has_sessdata_cookie(cookie: &str) -> bool {
    for seg in cookie.split(';') {
        if let Some((k, v)) = seg.trim().split_once('=') {
            if k.trim().eq_ignore_ascii_case("SESSDATA") && !v.trim().is_empty() {
                return true;
            }
        }
    }
    false
}

/// Extracts `DedeUserID` from a Bilibili cookie string when present.
fn extract_uid_from_cookie(cookie: &str) -> Option<u64> {
    for seg in cookie.split(';') {
        if let Some((k, v)) = seg.trim().split_once('=') {
            if k.trim().eq_ignore_ascii_case("DedeUserID") {
                if let Ok(uid) = v.trim().parse::<u64>() {
                    if uid > 0 {
                        return Some(uid);
                    }
                }
            }
        }
    }
    None
}

fn is_cookie_attribute_key(k: &str) -> bool {
    matches!(
        k.to_ascii_lowercase().as_str(),
        "path" | "domain" | "expires" | "max-age" | "samesite" | "priority"
    )
}

fn canonical_bili_cookie_key(k: &str) -> Option<&'static str> {
    match k.to_ascii_lowercase().as_str() {
        "sessdata" => Some("SESSDATA"),
        "bili_jct" => Some("bili_jct"),
        "dedeuserid" => Some("DedeUserID"),
        "dedeuserid__ckmd5" => Some("DedeUserID__ckMd5"),
        "sid" => Some("sid"),
        "buvid3" => Some("buvid3"),
        "buvid4" => Some("buvid4"),
        "b_nut" => Some("b_nut"),
        _ => None,
    }
}

/// Normalizes pasted Bilibili Cookie / Set-Cookie / DevTools cookie table text into a clean
/// `SESSDATA=...; bili_jct=...; DedeUserID=...` header value (stripping cookie attributes).
pub fn normalize_bili_cookie(raw: &str) -> String {
    let trimmed = raw
        .trim()
        .trim_matches(|c| c == '"' || c == '\'' || c == '`')
        .trim();
    if trimmed.is_empty() {
        return String::new();
    }

    let mut pairs: Vec<(&'static str, String)> = Vec::new();
    let mut upsert = |key: &'static str, val: &str| {
        let v = val.trim().trim_matches('"').trim();
        if v.is_empty() {
            return;
        }
        if let Some(slot) = pairs.iter_mut().find(|(k, _)| *k == key) {
            slot.1 = v.to_string();
        } else {
            pairs.push((key, v.to_string()));
        }
    };

    for line in trimmed.lines() {
        let mut l = line.trim();
        if l.is_empty() {
            continue;
        }
        let is_set_cookie = if let Some(rest) = strip_prefix_ignore_ascii_case(l, b"set-cookie:") {
            l = rest.trim();
            true
        } else {
            if let Some(rest) = strip_prefix_ignore_ascii_case(l, b"cookie:") {
                l = rest.trim();
            }
            false
        };

        // DevTools Application -> Cookies tab-separated row copy
        if l.contains('\t') {
            let cols: Vec<&str> = l.split('\t').map(str::trim).filter(|s| !s.is_empty()).collect();
            if cols.len() >= 2 {
                if let Some(ck) = canonical_bili_cookie_key(cols[0]) {
                    upsert(ck, cols[1]);
                    continue;
                }
            }
        }

        // For Set-Cookie lines, only inspect the first segment before `;` so attributes are ignored
        let iter_str = if is_set_cookie {
            l.split(';').next().unwrap_or("")
        } else {
            l
        };

        for seg in iter_str.split(';') {
            let mut s = seg.trim();
            if let Some(rest) = strip_prefix_ignore_ascii_case(s, b"set-cookie:") {
                s = rest.trim();
            } else if let Some(rest) = strip_prefix_ignore_ascii_case(s, b"cookie:") {
                s = rest.trim();
            }
            if let Some((k, v)) = s.split_once('=') {
                let kt = k.trim();
                if is_cookie_attribute_key(kt) {
                    continue;
                }
                if let Some(ck) = canonical_bili_cookie_key(kt) {
                    upsert(ck, v);
                }
            }
        }
    }

    if pairs.is_empty()
        && trimmed.len() >= 24
        && !trimmed.contains(char::is_whitespace)
        && !trimmed.contains('=')
        && !trimmed.contains(';')
    {
        return format!("SESSDATA={trimmed}");
    }

    pairs
        .into_iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect::<Vec<_>>()
        .join("; ")
}

/// Merges optional user cookie with bootstrapped `buvid3`/`buvid4`/`b_nut` cleanly without duplicating keys.
fn merge_cookies_with_buvid(user_cookie: Option<&str>, buvid: Option<&CachedBuvid>) -> String {
    let mut ordered: Vec<(String, String)> = Vec::new();
    let mut upsert = |k: &str, v: &str, overwrite: bool| {
        let kt = k.trim();
        let vt = v.trim();
        if kt.is_empty() || vt.is_empty() || is_cookie_attribute_key(kt) {
            return;
        }
        if let Some(slot) = ordered
            .iter_mut()
            .find(|(ek, _)| ek.eq_ignore_ascii_case(kt))
        {
            if overwrite {
                slot.1 = vt.to_string();
            }
        } else {
            ordered.push((kt.to_string(), vt.to_string()));
        }
    };

    if let Some(raw) = user_cookie.map(str::trim).filter(|s| !s.is_empty()) {
        let norm = normalize_bili_cookie(raw);
        let source = if norm.is_empty() { raw } else { norm.as_str() };
        for seg in source.split(';') {
            if let Some((k, v)) = seg.trim().split_once('=') {
                upsert(k, v, true);
            }
        }
    }

    if let Some(b) = buvid {
        upsert("buvid3", &b.buvid3, false);
        upsert("buvid4", &b.buvid4, false);
        upsert("b_nut", &b.b_nut, false);
    }

    ordered
        .into_iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect::<Vec<_>>()
        .join("; ")
}

/// Extracts filename stem from a WBI `img_url` or `sub_url`, e.g.
/// `"https://i0.hdslb.com/bfs/wbi/7cd084941338484aae1ad9425b84077c.png"` -> `"7cd084941338484aae1ad9425b84077c"`.
pub fn extract_wbi_key_stem(url: &str) -> String {
    let without_query = url.split('?').next().unwrap_or(url).trim();
    let file = without_query.rsplit('/').next().unwrap_or(without_query);
    file.split('.').next().unwrap_or(file).trim().to_string()
}

/// Computes the 32-character WBI `mixin_key` from `img_key` and `sub_key` using `MIXIN_KEY_ENC_TAB`.
pub fn compute_wbi_mixin_key(img_key: &str, sub_key: &str) -> String {
    let orig = format!("{img_key}{sub_key}");
    let bytes = orig.as_bytes();
    MIXIN_KEY_ENC_TAB
        .iter()
        .filter_map(|&idx| bytes.get(idx).map(|&b| b as char))
        .take(32)
        .collect()
}

fn filter_wbi_value(raw: &str) -> String {
    raw.chars()
        .filter(|c| !matches!(c, '!' | '\'' | '(' | ')' | '*'))
        .collect()
}

/// Deterministic WBI query signer: appends `wts`, sorts parameters by key, strips `!'()*` from
/// values, RFC 3986 percent-encodes (` ` -> `%20`), computes `w_rid = md5(query + mixin_key)`,
/// appends `w_rid` to `params`, and returns the final encoded query string.
pub fn sign_wbi_params_with_key(
    params: &mut Vec<(String, String)>,
    mixin_key: &str,
    wts: u64,
) -> String {
    params.retain(|(k, _)| k != "wts" && k != "w_rid");
    params.push(("wts".to_string(), wts.to_string()));
    params.sort_by(|a, b| a.0.cmp(&b.0));

    let query = params
        .iter()
        .map(|(k, v)| {
            let ek = utf8_percent_encode(k, RFC3986_ENCODE_SET);
            let clean_v = filter_wbi_value(v);
            let ev = utf8_percent_encode(&clean_v, RFC3986_ENCODE_SET);
            format!("{ek}={ev}")
        })
        .collect::<Vec<_>>()
        .join("&");

    let w_rid = md5_hex(format!("{query}{mixin_key}").as_bytes());
    params.push(("w_rid".to_string(), w_rid.clone()));
    format!("{query}&w_rid={w_rid}")
}

/// Signs WBI parameters using the cached WBI `mixin_key` (if already loaded) and current unix time.
/// Async callers should call [`ensure_wbi_mixin_key`] beforehand or use [`bili_get_wbi_json`].
pub fn sign_wbi_params(params: &mut Vec<(String, String)>, mixin_key: &str) -> String {
    sign_wbi_params_with_key(params, mixin_key, now_unix_secs())
}

fn extract_page_param(input: &str) -> Option<u32> {
    PAGE_QUERY_RE
        .captures(input)
        .and_then(|c| c.get(1))
        .and_then(|m| m.as_str().parse::<u32>().ok())
        .filter(|&p| p >= 1)
}

/// Parses direct Bilibili links and IDs pasted into Search:
/// - `https://b23.tv/...` short links (including inside mobile share text)
/// - `space.bilibili.com/{mid}/channel/collectiondetail?sid={id}` / `.../lists/{id}`
/// - `ml{id}` or `?fid={id}` favorite folders
/// - `BV...` (bare or inside URL, optional `?p=N`)
/// - `av{id}` (bare or inside URL, optional `?p=N`)
/// - `space.bilibili.com/{mid}` or `uid:{mid}` UP space
pub fn parse_bili_input(raw: &str) -> Option<BiliInputTarget> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }

    if let Some(m) = SHORT_LINK_RE.find(trimmed) {
        return Some(BiliInputTarget::ShortLink {
            url: m.as_str().to_string(),
        });
    }

    if let Some(caps) = SEASON_URL_RE.captures(trimmed) {
        return Some(BiliInputTarget::Season {
            mid: caps[1].to_string(),
            season_id: caps[2].to_string(),
        });
    }

    if let Some(caps) = FAV_FID_RE.captures(trimmed) {
        return Some(BiliInputTarget::Favorite {
            media_id: caps[1].to_string(),
        });
    }

    if let Some(caps) = FAV_ML_RE.captures(trimmed) {
        return Some(BiliInputTarget::Favorite {
            media_id: caps[1].to_string(),
        });
    }

    if let Some(caps) = BV_RE.captures(trimmed) {
        let matched = &caps[1];
        // Normalize leading "bv" -> "BV" while preserving case-sensitive base58 suffix
        let bvid = format!("BV{}", &matched[2..]);
        return Some(BiliInputTarget::VideoBv {
            bvid,
            page: extract_page_param(trimmed),
        });
    }

    if let Some(caps) = AV_RE.captures(trimmed) {
        if let Ok(aid) = caps[1].parse::<u64>() {
            if aid > 0 {
                return Some(BiliInputTarget::VideoAv {
                    aid,
                    page: extract_page_param(trimmed),
                });
            }
        }
    }

    if let Some(caps) = SPACE_URL_RE.captures(trimmed) {
        return Some(BiliInputTarget::UpSpace {
            mid: caps[1].to_string(),
        });
    }

    if let Some(caps) = UID_PREFIX_RE.captures(trimmed) {
        return Some(BiliInputTarget::UpSpace {
            mid: caps[1].to_string(),
        });
    }

    None
}

// ============================================================================
// Anti-Bot Bootstrap (buvid3/buvid4) & WBI Key Cache + HTTP Helpers
// ============================================================================

async fn ensure_buvid() -> Option<CachedBuvid> {
    if let Ok(guard) = BUVID_CACHE.read() {
        if let Some(c) = guard.as_ref() {
            if c.fetched_at.elapsed() < BUVID_CACHE_TTL {
                return Some(c.clone());
            }
        }
    }

    let _lock = BUVID_FETCH_LOCK.lock().await;
    if let Ok(guard) = BUVID_CACHE.read() {
        if let Some(c) = guard.as_ref() {
            if c.fetched_at.elapsed() < BUVID_CACHE_TTL {
                return Some(c.clone());
            }
        }
    }

    let resp = BILI_HTTP
        .get("https://api.bilibili.com/x/frontend/finger/spi")
        .header("Referer", BILI_REFERER)
        .header("Origin", BILI_ORIGIN)
        .send()
        .await
        .ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let json = resp.json::<Value>().await.ok()?;
    let b3 = json
        .pointer("/data/b_3")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_string();
    let b4 = json
        .pointer("/data/b_4")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_string();
    if b3.is_empty() {
        return None;
    }
    let cached = CachedBuvid {
        buvid3: b3,
        buvid4: b4,
        b_nut: now_unix_secs().to_string(),
        fetched_at: Instant::now(),
    };
    if let Ok(mut guard) = BUVID_CACHE.write() {
        *guard = Some(cached.clone());
    }
    Some(cached)
}

fn cache_wbi_from_nav_json(json: &Value) -> Option<String> {
    let img_url = json.pointer("/data/wbi_img/img_url").and_then(Value::as_str)?;
    let sub_url = json.pointer("/data/wbi_img/sub_url").and_then(Value::as_str)?;
    let img_key = extract_wbi_key_stem(img_url);
    let sub_key = extract_wbi_key_stem(sub_url);
    if img_key.is_empty() || sub_key.is_empty() {
        return None;
    }
    let mixin = compute_wbi_mixin_key(&img_key, &sub_key);
    if mixin.len() < 16 {
        return None;
    }
    if let Ok(mut guard) = WBI_KEY_CACHE.write() {
        *guard = Some(CachedWbiKey {
            mixin_key: mixin.clone(),
            fetched_at: Instant::now(),
        });
    }
    Some(mixin)
}

async fn ensure_wbi_mixin_key(cookie: Option<&str>, force_refresh: bool) -> Result<String, String> {
    if !force_refresh {
        if let Ok(guard) = WBI_KEY_CACHE.read() {
            if let Some(c) = guard.as_ref() {
                if c.fetched_at.elapsed() < WBI_CACHE_TTL {
                    return Ok(c.mixin_key.clone());
                }
            }
        }
    }

    let _lock = WBI_FETCH_LOCK.lock().await;
    if !force_refresh {
        if let Ok(guard) = WBI_KEY_CACHE.read() {
            if let Some(c) = guard.as_ref() {
                if c.fetched_at.elapsed() < WBI_CACHE_TTL {
                    return Ok(c.mixin_key.clone());
                }
            }
        }
    }

    let buvid = ensure_buvid().await;
    let cookie_hdr = merge_cookies_with_buvid(cookie, buvid.as_ref());
    let mut req = BILI_HTTP
        .get("https://api.bilibili.com/x/web-interface/nav")
        .header("Referer", BILI_REFERER)
        .header("Origin", BILI_ORIGIN);
    if !cookie_hdr.is_empty() {
        req = req.header("Cookie", cookie_hdr);
    }
    let resp = req
        .send()
        .await
        .map_err(|e| format!("获取 B 站 WBI 密钥失败: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("B 站 nav 接口 HTTP {}", resp.status().as_u16()));
    }
    let json = resp
        .json::<Value>()
        .await
        .map_err(|e| format!("解析 B 站 nav 响应失败: {e}"))?;
    // Note: even when unauthenticated (`code == -101`), `data.wbi_img` is present and valid!
    cache_wbi_from_nav_json(&json)
        .ok_or_else(|| "未能从 B 站 nav 接口提取 WBI 签名密钥".to_string())
}

async fn bili_get_json(url: &str, cookie: Option<&str>) -> Result<Value, String> {
    let buvid = ensure_buvid().await;
    let cookie_hdr = merge_cookies_with_buvid(cookie, buvid.as_ref());
    let mut req = BILI_HTTP
        .get(url)
        .header("Referer", BILI_REFERER)
        .header("Origin", BILI_ORIGIN)
        .header("Accept", "application/json, text/plain, */*")
        .header("Accept-Language", "zh-CN,zh;q=0.9,en;q=0.8");
    if !cookie_hdr.is_empty() {
        req = req.header("Cookie", cookie_hdr);
    }
    let resp = req
        .send()
        .await
        .map_err(|e| format!("B 站请求失败: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("B 站接口 HTTP {}", resp.status().as_u16()));
    }
    resp.json::<Value>()
        .await
        .map_err(|e| format!("B 站 JSON 解析失败: {e}"))
}

async fn bili_get_wbi_json(
    base_url: &str,
    params: &[(&str, String)],
    cookie: Option<&str>,
) -> Result<Value, String> {
    for attempt in 0..2 {
        let mixin_key = ensure_wbi_mixin_key(cookie, attempt == 1).await?;
        let mut owned: Vec<(String, String)> = params
            .iter()
            .map(|(k, v)| ((*k).to_string(), v.clone()))
            .collect();
        let query = sign_wbi_params(&mut owned, &mixin_key);
        let full_url = format!("{base_url}?{query}");
        let json = bili_get_json(&full_url, cookie).await?;
        let code = json.get("code").and_then(Value::as_i64).unwrap_or(0);
        if (code == -352 || code == -403) && attempt == 0 {
            continue;
        }
        if code == -799 && attempt == 0 {
            tokio::time::sleep(Duration::from_millis(280)).await;
            continue;
        }
        return Ok(json);
    }
    Err("B 站 WBI 签名请求失败".to_string())
}

// ============================================================================
// QR Code Login & Account Verification
// ============================================================================

pub async fn generate_qr_login() -> Result<NetEaseQrState, String> {
    let json = bili_get_json(
        "https://passport.bilibili.com/x/passport-login/web/qrcode/generate",
        None,
    )
    .await?;
    let code = json.get("code").and_then(Value::as_i64).unwrap_or(-1);
    if code != 0 {
        let msg = json
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("未知错误");
        return Err(format!("获取 B 站登录二维码失败 ({code}): {msg}"));
    }
    let url = json
        .pointer("/data/url")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "B 站二维码 URL 为空".to_string())?
        .to_string();
    let qrcode_key = json
        .pointer("/data/qrcode_key")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "B 站 qrcode_key 为空".to_string())?
        .to_string();

    let qr = QrCode::new(url.as_bytes()).map_err(|e| format!("生成 B 站二维码矩阵失败: {e}"))?;
    let w = qr.width();
    let mut modules = Vec::with_capacity(w * w);
    for y in 0..w {
        for x in 0..w {
            modules.push(qr[(x, y)] == QrColor::Dark);
        }
    }

    Ok(NetEaseQrState {
        unikey: qrcode_key,
        qr_url: url,
        qr_width: w,
        qr_modules: modules,
        status_code: 86101,
        status_text: "请使用哔哩哔哩 App 扫码登录".to_string(),
    })
}

pub async fn poll_qr_login(qrcode_key: &str) -> Result<BiliQrPollResult, String> {
    let clean_key = qrcode_key.trim();
    if clean_key.is_empty() {
        return Err("无效的 B 站二维码 Key".to_string());
    }
    let encoded_key = utf8_percent_encode(clean_key, RFC3986_ENCODE_SET);
    let url = format!(
        "https://passport.bilibili.com/x/passport-login/web/qrcode/poll?qrcode_key={encoded_key}"
    );
    let buvid = ensure_buvid().await;
    let cookie_hdr = merge_cookies_with_buvid(None, buvid.as_ref());
    let mut req = BILI_HTTP
        .get(&url)
        .header("Referer", BILI_REFERER)
        .header("Origin", BILI_ORIGIN);
    if !cookie_hdr.is_empty() {
        req = req.header("Cookie", cookie_hdr);
    }
    let resp = req
        .send()
        .await
        .map_err(|e| format!("轮询 B 站扫码状态失败: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("B 站扫码轮询 HTTP {}", resp.status().as_u16()));
    }

    let mut cookie_lines = Vec::new();
    for val in resp.headers().get_all(reqwest::header::SET_COOKIE) {
        if let Ok(s) = val.to_str() {
            cookie_lines.push(format!("Set-Cookie: {s}"));
        }
    }

    let json = resp
        .json::<Value>()
        .await
        .map_err(|e| format!("解析 B 站扫码响应失败: {e}"))?;

    let poll_code = json
        .pointer("/data/code")
        .and_then(Value::as_i64)
        .unwrap_or_else(|| json.get("code").and_then(Value::as_i64).unwrap_or(86101));

    // Fallback: Bilibili also embeds auth tokens in `data.url` query parameters on code == 0
    if poll_code == 0 {
        if let Some(cross_url) = json.pointer("/data/url").and_then(Value::as_str) {
            if let Ok(parsed) = url::Url::parse(cross_url) {
                for (k, v) in parsed.query_pairs() {
                    if let Some(ck) = canonical_bili_cookie_key(&k) {
                        cookie_lines.push(format!("{ck}={v}"));
                    }
                }
            }
        }
    }

    let normalized = normalize_bili_cookie(&cookie_lines.join("\n"));
    let cookie = if poll_code == 0 && has_sessdata_cookie(&normalized) {
        Some(normalized)
    } else {
        None
    };

    let message = match poll_code {
        0 => "登录成功！正在同步 B 站账号与收藏夹...".to_string(),
        86101 => "请使用哔哩哔哩 App 扫码登录".to_string(),
        86090 => "已扫码，请在手机端确认登录".to_string(),
        86038 => "二维码已过期，请点击刷新".to_string(),
        _ => json
            .pointer("/data/message")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .unwrap_or("等待扫码响应...")
            .to_string(),
    };

    Ok(BiliQrPollResult {
        code: poll_code,
        message,
        cookie,
    })
}

pub async fn verify_account(cookie: &str) -> Result<BiliAccountInfo, String> {
    let norm = normalize_bili_cookie(cookie);
    if !has_sessdata_cookie(&norm) {
        return Ok(BiliAccountInfo {
            logged_in: false,
            message: "未登录 B 站账号（免登录可正常收听纯音频流；登录大会员可解锁无损 FLAC / 杜比与个人收藏夹）".to_string(),
            ..Default::default()
        });
    }

    let json = bili_get_json("https://api.bilibili.com/x/web-interface/nav", Some(&norm)).await?;
    let _ = cache_wbi_from_nav_json(&json);

    let data = json.get("data").unwrap_or(&Value::Null);
    let is_login = data
        .get("isLogin")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let uid = data.get("mid").and_then(Value::as_u64).unwrap_or(0);

    if is_login && uid > 0 {
        let nickname = data
            .get("uname")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .unwrap_or("B 站用户")
            .to_string();
        let is_vip = data
            .get("vipStatus")
            .and_then(Value::as_i64)
            .or_else(|| data.pointer("/vip/status").and_then(Value::as_i64))
            .unwrap_or(0)
            == 1;
        let vip_label = data
            .pointer("/vip_label/text")
            .and_then(Value::as_str)
            .or_else(|| data.pointer("/vip/label/text").and_then(Value::as_str))
            .filter(|s| !s.trim().is_empty())
            .map(|s| s.trim().to_string())
            .unwrap_or_else(|| {
                if is_vip {
                    "大会员".to_string()
                } else {
                    "普通用户".to_string()
                }
            });
        let avatar_url = normalize_bili_cover_url(data.get("face").and_then(Value::as_str));
        let message = format!("已登录：{nickname} · {vip_label} (UID {uid})");

        Ok(BiliAccountInfo {
            logged_in: true,
            uid,
            nickname,
            is_vip,
            vip_label,
            avatar_url,
            message,
        })
    } else {
        Ok(BiliAccountInfo {
            logged_in: false,
            message: "Cookie 已过期或无效，请重新扫码登录或粘贴最新 SESSDATA".to_string(),
            ..Default::default()
        })
    }
}

// ============================================================================
// Video Search, Ranking, Favorites, Home, Browse, Radio
// ============================================================================

#[derive(Clone, Debug)]
struct ParsedVideoItem {
    bvid: String,
    cid: Option<u64>,
    title: String,
    author: String,
    description: String,
    artwork_url: Option<String>,
    duration_sec: f64,
    play_count: u64,
}

impl ParsedVideoItem {
    fn to_track(&self) -> AgentTrackInput {
        let id = match self.cid.filter(|&c| c > 0) {
            Some(cid) => format!("bili:{}:{cid}", self.bvid),
            None => format!("bili:{}", self.bvid),
        };
        AgentTrackInput {
            id,
            catalog_id: Some(self.bvid.clone()),
            kind: Some("bili-video".to_string()),
            name: self.title.clone(),
            artist_name: self.author.clone(),
            album_name: self.title.clone(),
            duration_sec: self.duration_sec,
            artwork_url: self.artwork_url.clone(),
            audio_traits: Vec::new(),
        }
    }

    fn to_card(&self, badge: Option<&str>) -> BiliCard {
        BiliCard {
            id: self.bvid.clone(),
            kind: "bili-video".to_string(),
            title: self.title.clone(),
            subtitle: format_video_subtitle(&self.author, self.duration_sec, self.play_count),
            description: self.description.clone(),
            artwork_url: self.artwork_url.clone(),
            badge: badge.map(|b| b.to_string()),
            track_input: Some(self.to_track()),
        }
    }

    fn to_editorial_item(&self, badge: &str) -> EditorialItem {
        EditorialItem {
            id: self.bvid.clone(),
            kind: "bili-video".to_string(),
            play_kind: "bili-video".to_string(),
            title: self.title.clone(),
            subtitle: format_video_subtitle(&self.author, self.duration_sec, self.play_count),
            badge: badge.to_string(),
            artwork_url: self.artwork_url.clone().unwrap_or_default(),
            motion_video_url: None,
            motion_tall_video_url: None,
            storefront: "bili".to_string(),
        }
    }
}

fn parse_search_video_node(v: &Value) -> Option<ParsedVideoItem> {
    let bvid = v.get("bvid").and_then(Value::as_str)?.trim().to_string();
    if bvid.is_empty() {
        return None;
    }
    let raw_title = v.get("title").and_then(Value::as_str).unwrap_or_default();
    let title = strip_html_and_unescape(raw_title);
    if title.is_empty() {
        return None;
    }
    let author = strip_html_and_unescape(
        v.get("author")
            .and_then(Value::as_str)
            .unwrap_or("B 站 UP 主"),
    );
    let description = strip_html_and_unescape(
        v.get("description")
            .and_then(Value::as_str)
            .unwrap_or_default(),
    );
    let artwork_url = normalize_bili_cover_url(v.get("pic").and_then(Value::as_str));
    let duration_sec = parse_duration_value(v.get("duration"));
    let play_count = v
        .get("play")
        .and_then(Value::as_u64)
        .or_else(|| {
            v.get("play")
                .and_then(Value::as_str)
                .and_then(|s| s.parse::<u64>().ok())
        })
        .unwrap_or(0);

    Some(ParsedVideoItem {
        bvid,
        cid: None,
        title,
        author,
        description,
        artwork_url,
        duration_sec,
        play_count,
    })
}

fn parse_ranking_video_node(v: &Value) -> Option<ParsedVideoItem> {
    let bvid = v.get("bvid").and_then(Value::as_str)?.trim().to_string();
    if bvid.is_empty() {
        return None;
    }
    let title = strip_html_and_unescape(v.get("title").and_then(Value::as_str).unwrap_or_default());
    if title.is_empty() {
        return None;
    }
    let cid = v.get("cid").and_then(Value::as_u64).filter(|&c| c > 0);
    let author = strip_html_and_unescape(
        v.pointer("/owner/name")
            .and_then(Value::as_str)
            .unwrap_or("B 站音乐人"),
    );
    let description = strip_html_and_unescape(v.get("desc").and_then(Value::as_str).unwrap_or_default());
    let artwork_url = normalize_bili_cover_url(v.get("pic").and_then(Value::as_str));
    let duration_sec = parse_duration_value(v.get("duration"));
    let play_count = v.pointer("/stat/view").and_then(Value::as_u64).unwrap_or(0);

    Some(ParsedVideoItem {
        bvid,
        cid,
        title,
        author,
        description,
        artwork_url,
        duration_sec,
        play_count,
    })
}

async fn search_videos_wbi(
    keyword: &str,
    page: u32,
    page_size: u32,
    cookie: Option<&str>,
) -> Result<Vec<ParsedVideoItem>, String> {
    let clean_kw = keyword.trim();
    if clean_kw.is_empty() {
        return Ok(Vec::new());
    }
    let params = [
        ("search_type", "video".to_string()),
        ("keyword", clean_kw.to_string()),
        ("page", page.max(1).to_string()),
        ("page_size", page_size.clamp(1, 50).to_string()),
        ("order", "totalrank".to_string()),
    ];
    let json = bili_get_wbi_json(
        "https://api.bilibili.com/x/web-interface/wbi/search/type",
        &params,
        cookie,
    )
    .await?;
    let code = json.get("code").and_then(Value::as_i64).unwrap_or(0);
    if code != 0 {
        let msg = json
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("未知错误");
        return Err(format!("B 站搜索接口返回错误 ({code}): {msg}"));
    }

    let mut out = Vec::new();
    let mut seen = HashSet::new();
    if let Some(arr) = json.pointer("/data/result").and_then(Value::as_array) {
        for node in arr {
            if let Some(item) = parse_search_video_node(node) {
                if seen.insert(item.bvid.clone()) {
                    out.push(item);
                }
            }
        }
    }
    Ok(out)
}

async fn fetch_music_ranking(cookie: Option<&str>) -> Result<Vec<ParsedVideoItem>, String> {
    let params = [("rid", "3".to_string()), ("type", "all".to_string())];
    let json = match bili_get_wbi_json(
        "https://api.bilibili.com/x/web-interface/ranking/v2",
        &params,
        cookie,
    )
    .await
    {
        Ok(v) if v.get("code").and_then(Value::as_i64) == Some(0) => v,
        _ => {
            bili_get_json(
                "https://api.bilibili.com/x/web-interface/ranking/v2?rid=3&type=all",
                cookie,
            )
            .await?
        }
    };
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    if let Some(arr) = json.pointer("/data/list").and_then(Value::as_array) {
        for node in arr.iter().take(16) {
            if let Some(item) = parse_ranking_video_node(node) {
                if seen.insert(item.bvid.clone()) {
                    out.push(item);
                }
            }
        }
    }
    Ok(out)
}

pub async fn fetch_user_favorites(cookie: &str) -> Result<Vec<BiliCard>, String> {
    let norm = normalize_bili_cookie(cookie);
    if !has_sessdata_cookie(&norm) {
        return Ok(Vec::new());
    }

    let uid = match extract_uid_from_cookie(&norm) {
        Some(id) => id,
        None => {
            let info = verify_account(&norm).await?;
            if !info.logged_in || info.uid == 0 {
                return Ok(Vec::new());
            }
            info.uid
        }
    };

    let created_url = format!(
        "https://api.bilibili.com/x/v3/fav/folder/created/list?pn=1&ps=20&up_mid={uid}"
    );
    let created_all_url = format!(
        "https://api.bilibili.com/x/v3/fav/folder/created/list-all?up_mid={uid}"
    );
    let collected_url = format!(
        "https://api.bilibili.com/x/v3/fav/folder/collected/list?pn=1&ps=20&up_mid={uid}&platform=web"
    );

    let (created_res, collected_res) = tokio::join!(
        bili_get_json(&created_url, Some(&norm)),
        bili_get_json(&collected_url, Some(&norm)),
    );

    let mut cards = Vec::new();
    let mut seen_ids = HashSet::new();

    let created_list = created_res
        .ok()
        .and_then(|j| j.pointer("/data/list").and_then(Value::as_array).cloned());
    let created_list = match created_list {
        Some(list) if !list.is_empty() => list,
        _ => bili_get_json(&created_all_url, Some(&norm))
            .await
            .ok()
            .and_then(|j| j.pointer("/data/list").and_then(Value::as_array).cloned())
            .unwrap_or_default(),
    };

    for f in created_list {
        let Some(id) = f.get("id").and_then(Value::as_u64).filter(|&x| x > 0) else {
            continue;
        };
        let id_str = id.to_string();
        if !seen_ids.insert(format!("fav:{id_str}")) {
            continue;
        }
        let title = strip_html_and_unescape(
            f.get("title")
                .and_then(Value::as_str)
                .unwrap_or("我的收藏夹"),
        );
        let count = f.get("media_count").and_then(Value::as_u64).unwrap_or(0);
        let cover = normalize_bili_cover_url(f.get("cover").and_then(Value::as_str));
        let intro = strip_html_and_unescape(f.get("intro").and_then(Value::as_str).unwrap_or_default());
        cards.push(BiliCard {
            id: id_str,
            kind: "bili-fav".to_string(),
            title,
            subtitle: format!("创建的收藏夹 · {count} 个内容"),
            description: intro,
            artwork_url: cover,
            badge: Some("收藏夹".to_string()),
            track_input: None,
        });
    }

    if let Ok(cj) = collected_res {
        if let Some(arr) = cj.pointer("/data/list").and_then(Value::as_array) {
            for item in arr {
                let Some(id) = item.get("id").and_then(Value::as_u64).filter(|&x| x > 0) else {
                    continue;
                };
                let item_type = item.get("type").and_then(Value::as_i64).unwrap_or(11);
                let title = strip_html_and_unescape(
                    item.get("title").and_then(Value::as_str).unwrap_or("订阅收藏"),
                );
                let count = item.get("media_count").and_then(Value::as_u64).unwrap_or(0);
                let owner_name = item
                    .pointer("/upper/name")
                    .and_then(Value::as_str)
                    .unwrap_or("B 站");
                let owner_mid = item
                    .get("mid")
                    .and_then(Value::as_u64)
                    .or_else(|| item.pointer("/upper/mid").and_then(Value::as_u64))
                    .unwrap_or(0);
                let cover = normalize_bili_cover_url(item.get("cover").and_then(Value::as_str));
                let intro = strip_html_and_unescape(
                    item.get("intro").and_then(Value::as_str).unwrap_or_default(),
                );

                if item_type == 21 && owner_mid > 0 {
                    let season_key = format!("{owner_mid}:{id}");
                    if !seen_ids.insert(format!("season:{season_key}")) {
                        continue;
                    }
                    cards.push(BiliCard {
                        id: season_key,
                        kind: "bili-season".to_string(),
                        title,
                        subtitle: format!("订阅合集 · {owner_name} · {count} 集"),
                        description: intro,
                        artwork_url: cover,
                        badge: Some("合集".to_string()),
                        track_input: None,
                    });
                } else {
                    let id_str = id.to_string();
                    if !seen_ids.insert(format!("fav:{id_str}")) {
                        continue;
                    }
                    cards.push(BiliCard {
                        id: id_str,
                        kind: "bili-fav".to_string(),
                        title,
                        subtitle: format!("订阅收藏夹 · {owner_name} · {count} 个内容"),
                        description: intro,
                        artwork_url: cover,
                        badge: Some("收藏夹".to_string()),
                        track_input: None,
                    });
                }
            }
        }
    }

    Ok(cards)
}

pub async fn fetch_home_bundle(cookie: Option<&str>) -> Result<BiliHomeBundle, String> {
    // Pre-warm buvid + WBI keys once before parallel fetches so we avoid thundering-herd nav calls
    let _ = ensure_buvid().await;
    let _ = ensure_wbi_mixin_key(cookie, false).await;

    let norm_cookie = cookie.map(normalize_bili_cookie);
    let logged_in_cookie = norm_cookie.as_deref().filter(|c| has_sessdata_cookie(c));

    let (asmr_res, rain_res, radio_res, study_res, music_res, fav_res) = tokio::join!(
        search_videos_wbi("ASMR 助眠", 1, 12, cookie),
        search_videos_wbi("白噪音 雨声 助眠", 1, 12, cookie),
        search_videos_wbi("深夜电台 睡前故事 有声书", 1, 12, cookie),
        search_videos_wbi("纯音乐 学习 专注", 1, 12, cookie),
        fetch_music_ranking(cookie),
        async {
            if let Some(c) = logged_in_cookie {
                fetch_user_favorites(c).await
            } else {
                Ok(Vec::new())
            }
        }
    );

    let asmr = asmr_res.unwrap_or_default();
    let rain = rain_res.unwrap_or_default();
    let radio = radio_res.unwrap_or_default();
    let study = study_res.unwrap_or_default();
    let music = music_res.unwrap_or_default();
    let fav_folders = fav_res.unwrap_or_default();

    let mut shelves = Vec::new();
    let mut tracks = Vec::new();
    let mut seen_bv = HashSet::new();

    let mut collect_tracks = |items: &[ParsedVideoItem], limit: usize| {
        for item in items.iter().take(limit) {
            if seen_bv.insert(item.bvid.clone()) {
                tracks.push(item.to_track());
            }
        }
    };

    if !fav_folders.is_empty() {
        let fav_items: Vec<EditorialItem> = fav_folders
            .iter()
            .take(12)
            .map(|c| EditorialItem {
                id: c.id.clone(),
                kind: c.kind.clone(),
                play_kind: c.kind.clone(),
                title: c.title.clone(),
                subtitle: c.subtitle.clone(),
                badge: c.badge.clone().unwrap_or_else(|| "收藏夹".to_string()),
                artwork_url: c.artwork_url.clone().unwrap_or_default(),
                motion_video_url: None,
                motion_tall_video_url: None,
                storefront: "bili".to_string(),
            })
            .collect();
        shelves.push(EditorialShelf {
            title: "我的收藏夹".to_string(),
            subtitle: "已同步你的 B 站收藏夹与订阅合集".to_string(),
            kind: EditorialShelfKind::SquareShelf,
            items: fav_items,
        });
    }

    if !asmr.is_empty() {
        collect_tracks(&asmr, 8);
        shelves.push(EditorialShelf {
            title: "助眠 ASMR".to_string(),
            subtitle: "仅提取纯音频流 · 轻柔触发音与沉浸助眠".to_string(),
            kind: EditorialShelfKind::NewFeatureHero,
            items: asmr
                .iter()
                .take(10)
                .map(|v| v.to_editorial_item("ASMR"))
                .collect(),
        });
    }

    if !rain.is_empty() {
        collect_tracks(&rain, 8);
        shelves.push(EditorialShelf {
            title: "白噪音 · 雨声与环境音".to_string(),
            subtitle: "雷雨壁炉与自然氛围 · 即点即播支持长音频拖动".to_string(),
            kind: EditorialShelfKind::SquareShelf,
            items: rain
                .iter()
                .take(10)
                .map(|v| v.to_editorial_item("白噪音"))
                .collect(),
        });
    }

    if !radio.is_empty() {
        collect_tracks(&radio, 8);
        shelves.push(EditorialShelf {
            title: "有声故事 · 深夜电台".to_string(),
            subtitle: "睡前故事、晚安电台与温和有声书".to_string(),
            kind: EditorialShelfKind::SquareShelf,
            items: radio
                .iter()
                .take(10)
                .map(|v| v.to_editorial_item("深夜电台"))
                .collect(),
        });
    }

    if !study.is_empty() {
        collect_tracks(&study, 8);
        shelves.push(EditorialShelf {
            title: "轻音乐 · 专注学习".to_string(),
            subtitle: "纯音乐与 Lo-Fi 学习工作伴音".to_string(),
            kind: EditorialShelfKind::SquareShelf,
            items: study
                .iter()
                .take(10)
                .map(|v| v.to_editorial_item("专注"))
                .collect(),
        });
    }

    if !music.is_empty() {
        collect_tracks(&music, 8);
        shelves.push(EditorialShelf {
            title: "音乐区热门".to_string(),
            subtitle: "B 站音乐区排行榜 · 点击可展开多分 P".to_string(),
            kind: EditorialShelfKind::SquareShelf,
            items: music
                .iter()
                .take(10)
                .map(|v| v.to_editorial_item("音乐热门"))
                .collect(),
        });
    }

    // Build Browse quick-scene channel cards using real artwork sampled from the fetched shelves
    let cover_pool: Vec<String> = [
        asmr.first().and_then(|v| v.artwork_url.clone()),
        rain.first().and_then(|v| v.artwork_url.clone()),
        rain.get(1).and_then(|v| v.artwork_url.clone()),
        radio.first().and_then(|v| v.artwork_url.clone()),
        radio.get(1).and_then(|v| v.artwork_url.clone()),
        study.first().and_then(|v| v.artwork_url.clone()),
        study.get(1).and_then(|v| v.artwork_url.clone()),
        music.first().and_then(|v| v.artwork_url.clone()),
    ]
    .into_iter()
    .map(|opt| opt.unwrap_or_default())
    .collect();

    let channel_items: Vec<EditorialItem> = BILI_CHANNEL_PRESETS
        .iter()
        .enumerate()
        .map(|(idx, preset)| EditorialItem {
            id: preset.id.to_string(),
            kind: "bili-channel".to_string(),
            play_kind: "bili-channel".to_string(),
            title: preset.title.to_string(),
            subtitle: preset.subtitle.to_string(),
            badge: preset.badge.to_string(),
            artwork_url: cover_pool.get(idx).cloned().unwrap_or_default(),
            motion_video_url: None,
            motion_tall_video_url: None,
            storefront: "bili".to_string(),
        })
        .collect();

    let mut browse_shelves = vec![EditorialShelf {
        title: "场景电台与助眠频道".to_string(),
        subtitle: "ASMR · 白噪音 · 睡前故事 · 专注学习 · 一键打开纯音频播单".to_string(),
        kind: EditorialShelfKind::SquareShelf,
        items: channel_items,
    }];

    // Secondary Browse shelf: curated long-form picks (preferring videos >= 10 min)
    let mut long_picks: Vec<&ParsedVideoItem> = asmr
        .iter()
        .chain(rain.iter())
        .chain(radio.iter())
        .chain(study.iter())
        .filter(|v| v.duration_sec >= 600.0)
        .collect();
    if long_picks.is_empty() {
        long_picks = asmr.iter().chain(rain.iter()).chain(radio.iter()).collect();
    }
    let mut browse_seen = HashSet::new();
    let long_items: Vec<EditorialItem> = long_picks
        .into_iter()
        .filter(|v| browse_seen.insert(v.bvid.clone()))
        .take(12)
        .map(|v| v.to_editorial_item("长音频"))
        .collect();
    if !long_items.is_empty() {
        browse_shelves.push(EditorialShelf {
            title: "长时沉浸 · 助眠与陪伴精选".to_string(),
            subtitle: "10 分钟以上长音频 · Range 分段秒开不卡顿".to_string(),
            kind: EditorialShelfKind::SquareShelf,
            items: long_items,
        });
    }

    if shelves.is_empty() && tracks.is_empty() && fav_folders.is_empty() {
        return Err("暂时无法获取 B 站音频推荐，请检查网络后重试".to_string());
    }

    Ok(BiliHomeBundle {
        shelves,
        browse_shelves,
        fav_folders,
        tracks,
    })
}

pub async fn fetch_radio_tracks(
    cookie: Option<&str>,
    channel: Option<&str>,
) -> Result<Vec<AgentTrackInput>, String> {
    let _ = ensure_buvid().await;
    let _ = ensure_wbi_mixin_key(cookie, false).await;

    if let Some(ch) = channel.map(str::trim).filter(|s| !s.is_empty()) {
        let kw = BILI_CHANNEL_PRESETS
            .iter()
            .find(|p| p.id.eq_ignore_ascii_case(ch) || p.title.eq_ignore_ascii_case(ch))
            .map(|p| p.keyword)
            .unwrap_or(ch);
        let items = search_videos_wbi(kw, 1, 24, cookie).await?;
        let tracks: Vec<AgentTrackInput> = items.iter().map(ParsedVideoItem::to_track).collect();
        if tracks.is_empty() {
            return Err(format!("未找到「{ch}」频道的 B 站音频内容"));
        }
        return Ok(tracks);
    }

    let (r1, r2, r3) = tokio::join!(
        search_videos_wbi("ASMR 助眠", 1, 12, cookie),
        search_videos_wbi("白噪音 雨声 助眠", 1, 12, cookie),
        search_videos_wbi("深夜电台 睡前故事", 1, 12, cookie),
    );
    let a = r1.unwrap_or_default();
    let b = r2.unwrap_or_default();
    let c = r3.unwrap_or_default();

    let mut tracks = Vec::new();
    let mut seen = HashSet::new();
    let max_len = a.len().max(b.len()).max(c.len());
    for i in 0..max_len {
        for list in [&a, &b, &c] {
            if let Some(item) = list.get(i) {
                if seen.insert(item.bvid.clone()) {
                    tracks.push(item.to_track());
                }
            }
        }
    }

    if tracks.is_empty() {
        return Err("暂时无法加载 B 站声音电台，请稍后重试".to_string());
    }
    Ok(tracks)
}

// ============================================================================
// Smart Search & Short-Link Resolution
// ============================================================================

fn is_allowed_bili_redirect_host(host: &str) -> bool {
    let h = host.to_ascii_lowercase();
    h == "b23.tv"
        || h.ends_with(".b23.tv")
        || h == "bili2233.cn"
        || h.ends_with(".bili2233.cn")
        || h == "bilibili.com"
        || h.ends_with(".bilibili.com")
}

async fn resolve_short_link_target(short_url: &str) -> Result<BiliInputTarget, String> {
    let mut current = short_url.trim().to_string();
    for _ in 0..5 {
        let parsed_url = url::Url::parse(&current)
            .map_err(|e| format!("无效的 B 站短链接: {e}"))?;
        let host = parsed_url.host_str().unwrap_or_default();
        if !is_allowed_bili_redirect_host(host) {
            return Err(format!("不支持跳转到非 B 站域名: {host}"));
        }

        let resp = BILI_REDIRECT_HTTP
            .get(&current)
            .header("Referer", BILI_REFERER)
            .send()
            .await
            .map_err(|e| format!("解析 b23.tv 短链接失败: {e}"))?;

        let status = resp.status();
        if status.is_redirection() {
            let Some(loc) = resp
                .headers()
                .get(reqwest::header::LOCATION)
                .and_then(|v| v.to_str().ok())
            else {
                break;
            };
            let next_url = parsed_url
                .join(loc)
                .map(|u| u.to_string())
                .unwrap_or_else(|_| loc.to_string());

            if let Some(target) = parse_bili_input(&next_url) {
                if !matches!(target, BiliInputTarget::ShortLink { .. }) {
                    return Ok(target);
                }
            }
            current = next_url;
        } else {
            break;
        }
    }

    Err(format!("未能从短链接提取有效的 B 站视频/收藏夹/UP主地址: {short_url}"))
}

pub async fn search(query: &str, cookie: Option<&str>) -> Result<BiliSearchResult, String> {
    let q = query.trim();
    if q.is_empty() {
        return Ok(BiliSearchResult::default());
    }

    // 1. Direct link / ID resolution (BV / av / b23.tv / ml / fid / space / season)
    if let Some(mut target) = parse_bili_input(q) {
        if let BiliInputTarget::ShortLink { ref url } = target {
            target = resolve_short_link_target(url).await?;
        }
        let detail = match target {
            BiliInputTarget::VideoBv { bvid, .. } => {
                fetch_detail("bili-video", &bvid, cookie).await?
            }
            BiliInputTarget::VideoAv { aid, .. } => {
                fetch_detail("bili-video", &format!("av{aid}"), cookie).await?
            }
            BiliInputTarget::Favorite { media_id } => {
                fetch_detail("bili-fav", &media_id, cookie).await?
            }
            BiliInputTarget::UpSpace { mid } => {
                fetch_detail("bili-up", &mid, cookie).await?
            }
            BiliInputTarget::Season { mid, season_id } => {
                fetch_detail("bili-season", &format!("{mid}:{season_id}"), cookie).await?
            }
            BiliInputTarget::ShortLink { url } => {
                return Err(format!("无法继续解析短链接: {url}"));
            }
        };
        return Ok(BiliSearchResult {
            songs: detail.tracks.clone(),
            cards: detail.related_cards.clone(),
            direct_detail: Some(detail),
        });
    }

    // 2. Normal WBI video keyword search
    let items = search_videos_wbi(q, 1, 24, cookie).await?;
    let songs: Vec<AgentTrackInput> = items.iter().map(ParsedVideoItem::to_track).collect();
    let cards: Vec<BiliCard> = items
        .iter()
        .map(|item| item.to_card(Some("音频")))
        .collect();

    Ok(BiliSearchResult {
        songs,
        cards,
        direct_detail: None,
    })
}

// ============================================================================
// Detail Views: bili-video (分P + 合集 + UP主), bili-fav, bili-up, bili-season, bili-channel
// ============================================================================

#[inline]
fn strip_prefix_ignore_ascii_case<'a>(s: &'a str, prefix: &[u8]) -> Option<&'a str> {
    debug_assert!(prefix.is_ascii());
    if s.as_bytes()
        .get(..prefix.len())
        .is_some_and(|b| b.eq_ignore_ascii_case(prefix))
    {
        s.get(prefix.len()..)
    } else {
        None
    }
}

fn extract_video_lookup_query(raw_id: &str) -> Result<(String, String), String> {
    let clean = raw_id
        .trim()
        .strip_prefix("bili:")
        .unwrap_or(raw_id.trim());
    let first_part = clean.split(':').next().unwrap_or(clean).trim();
    if first_part.len() == 12 {
        if let Some(rest) = strip_prefix_ignore_ascii_case(first_part, b"bv") {
            if rest.bytes().all(|b| b.is_ascii_alphanumeric()) {
                let bvid = format!("BV{rest}");
                return Ok(("bvid".to_string(), bvid));
            }
        }
    }
    if let Some(rest) = first_part
        .strip_prefix("av")
        .or_else(|| first_part.strip_prefix("AV"))
    {
        if !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit()) {
            return Ok(("aid".to_string(), rest.to_string()));
        }
    }
    if !first_part.is_empty() && first_part.bytes().all(|b| b.is_ascii_digit()) {
        return Ok(("aid".to_string(), first_part.to_string()));
    }
    Err(format!("无效的 B 站视频 ID: {raw_id}"))
}

async fn fetch_video_detail(id: &str, cookie: Option<&str>) -> Result<BiliDetail, String> {
    let (param_key, param_val) = extract_video_lookup_query(id)?;
    let url = format!(
        "https://api.bilibili.com/x/web-interface/view?{param_key}={}",
        utf8_percent_encode(&param_val, RFC3986_ENCODE_SET)
    );
    let json = bili_get_json(&url, cookie).await?;
    let code = json.get("code").and_then(Value::as_i64).unwrap_or(-1);
    if code != 0 {
        let msg = json
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("稿件不可用");
        return Err(format!("获取 B 站视频详情失败 ({code}): {msg}"));
    }

    let data = json
        .get("data")
        .filter(|v| v.is_object())
        .ok_or_else(|| "B 站视频详情为空".to_string())?;

    let bvid = data
        .get("bvid")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .unwrap_or(&param_val)
        .to_string();
    let title = strip_html_and_unescape(
        data.get("title")
            .and_then(Value::as_str)
            .unwrap_or("B 站音频"),
    );
    let description = strip_html_and_unescape(
        data.get("desc")
            .and_then(Value::as_str)
            .unwrap_or_default(),
    );
    let artwork_url = normalize_bili_cover_url(data.get("pic").and_then(Value::as_str));
    let owner_mid = data.pointer("/owner/mid").and_then(Value::as_u64).unwrap_or(0);
    let owner_name = strip_html_and_unescape(
        data.pointer("/owner/name")
            .and_then(Value::as_str)
            .unwrap_or("B 站 UP 主"),
    );
    let owner_face = normalize_bili_cover_url(data.pointer("/owner/face").and_then(Value::as_str));
    let total_dur = parse_duration_value(data.get("duration"));
    let view_count = data.pointer("/stat/view").and_then(Value::as_u64).unwrap_or(0);

    // Expand all 分P (pages[]) into playable audio tracks
    let mut tracks = Vec::new();
    if let Some(pages) = data.get("pages").and_then(Value::as_array) {
        let multi = pages.len() > 1;
        for (idx, p) in pages.iter().enumerate() {
            let cid = p.get("cid").and_then(Value::as_u64).unwrap_or(0);
            if cid == 0 {
                continue;
            }
            let page_num = p
                .get("page")
                .and_then(Value::as_u64)
                .unwrap_or((idx + 1) as u64);
            let part = strip_html_and_unescape(p.get("part").and_then(Value::as_str).unwrap_or_default());
            let name = if multi {
                if part.is_empty() {
                    format!("P{page_num} {title}")
                } else {
                    format!("P{page_num} {part}")
                }
            } else {
                title.clone()
            };
            let dur = parse_duration_value(p.get("duration"));
            tracks.push(AgentTrackInput {
                id: format!("bili:{bvid}:{cid}"),
                catalog_id: Some(bvid.clone()),
                kind: Some("bili-video".to_string()),
                name,
                artist_name: owner_name.clone(),
                album_name: title.clone(),
                duration_sec: if dur > 0.0 { dur } else { total_dur },
                artwork_url: artwork_url.clone(),
                audio_traits: Vec::new(),
            });
        }
    }

    if tracks.is_empty() {
        let fallback_cid = data.get("cid").and_then(Value::as_u64).unwrap_or(0);
        let track_id = if fallback_cid > 0 {
            format!("bili:{bvid}:{fallback_cid}")
        } else {
            format!("bili:{bvid}")
        };
        tracks.push(AgentTrackInput {
            id: track_id,
            catalog_id: Some(bvid.clone()),
            kind: Some("bili-video".to_string()),
            name: title.clone(),
            artist_name: owner_name.clone(),
            album_name: title.clone(),
            duration_sec: total_dur,
            artwork_url: artwork_url.clone(),
            audio_traits: Vec::new(),
        });
    }

    let mut related_cards = Vec::new();
    if owner_mid > 0 {
        related_cards.push(BiliCard {
            id: owner_mid.to_string(),
            kind: "bili-up".to_string(),
            title: format!("UP 主 · {owner_name}"),
            subtitle: "点击查看该 UP 主的全部投稿音频".to_string(),
            description: String::new(),
            artwork_url: owner_face,
            badge: Some("UP主".to_string()),
            track_input: None,
        });
    }

    // Append 合集 (ugc_season) card + episodes when present
    if let Some(season) = data.get("ugc_season").filter(|v| v.is_object()) {
        let season_id = season.get("id").and_then(Value::as_u64).unwrap_or(0);
        let season_mid = season
            .get("mid")
            .and_then(Value::as_u64)
            .filter(|&m| m > 0)
            .unwrap_or(owner_mid);
        let season_title = strip_html_and_unescape(
            season
                .get("title")
                .and_then(Value::as_str)
                .unwrap_or("视频合集"),
        );
        let season_cover = normalize_bili_cover_url(season.get("cover").and_then(Value::as_str))
            .or_else(|| artwork_url.clone());
        let season_intro = strip_html_and_unescape(
            season
                .get("intro")
                .and_then(Value::as_str)
                .unwrap_or_default(),
        );
        let ep_count = season.get("ep_count").and_then(Value::as_u64).unwrap_or(0);

        if season_id > 0 {
            related_cards.push(BiliCard {
                id: format!("{season_mid}:{season_id}"),
                kind: "bili-season".to_string(),
                title: format!("合集 · {season_title}"),
                subtitle: if ep_count > 0 {
                    format!("{owner_name} · 共 {ep_count} 集")
                } else {
                    format!("{owner_name} · 打开完整合集")
                },
                description: season_intro,
                artwork_url: season_cover,
                badge: Some("合集".to_string()),
                track_input: None,
            });
        }

        if let Some(sections) = season.get("sections").and_then(Value::as_array) {
            let mut ep_added = 0usize;
            for sec in sections {
                if let Some(eps) = sec.get("episodes").and_then(Value::as_array) {
                    for ep in eps {
                        if ep_added >= 30 {
                            break;
                        }
                        let ep_bvid = ep
                            .get("bvid")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .trim()
                            .to_string();
                        if ep_bvid.is_empty() {
                            continue;
                        }
                        let ep_cid = ep.get("cid").and_then(Value::as_u64).unwrap_or(0);
                        let ep_title = strip_html_and_unescape(
                            ep.get("title")
                                .or_else(|| ep.pointer("/arc/title"))
                                .and_then(Value::as_str)
                                .unwrap_or("合集分集"),
                        );
                        let ep_cover = normalize_bili_cover_url(
                            ep.pointer("/arc/pic").and_then(Value::as_str),
                        )
                        .or_else(|| artwork_url.clone());
                        let ep_dur = parse_duration_value(
                            ep.pointer("/arc/duration")
                                .or_else(|| ep.pointer("/page/duration")),
                        );
                        let ep_views = ep
                            .pointer("/arc/stat/view")
                            .and_then(Value::as_u64)
                            .unwrap_or(0);
                        let ep_track_id = if ep_cid > 0 {
                            format!("bili:{ep_bvid}:{ep_cid}")
                        } else {
                            format!("bili:{ep_bvid}")
                        };
                        related_cards.push(BiliCard {
                            id: ep_bvid.clone(),
                            kind: "bili-video".to_string(),
                            title: ep_title.clone(),
                            subtitle: format_video_subtitle(&owner_name, ep_dur, ep_views),
                            description: String::new(),
                            artwork_url: ep_cover.clone(),
                            badge: Some("合集分集".to_string()),
                            track_input: Some(AgentTrackInput {
                                id: ep_track_id,
                                catalog_id: Some(ep_bvid),
                                kind: Some("bili-video".to_string()),
                                name: ep_title,
                                artist_name: owner_name.clone(),
                                album_name: season_title.clone(),
                                duration_sec: ep_dur,
                                artwork_url: ep_cover,
                                audio_traits: Vec::new(),
                            }),
                        });
                        ep_added += 1;
                    }
                }
            }
        }
    }

    let subtitle = if tracks.len() > 1 {
        format!(
            "{} · 共 {} P",
            format_video_subtitle(&owner_name, total_dur, view_count),
            tracks.len()
        )
    } else {
        format_video_subtitle(&owner_name, total_dur, view_count)
    };

    Ok(BiliDetail {
        id: bvid,
        kind: "bili-video".to_string(),
        title,
        subtitle,
        description,
        artwork_url,
        tracks,
        related_cards,
    })
}

async fn fetch_fav_detail(media_id: &str, cookie: Option<&str>) -> Result<BiliDetail, String> {
    let clean_id = media_id
        .trim()
        .strip_prefix("ml")
        .or_else(|| media_id.trim().strip_prefix("ML"))
        .unwrap_or(media_id.trim());
    if clean_id.is_empty() || !clean_id.bytes().all(|b| b.is_ascii_digit()) {
        return Err(format!("无效的 B 站收藏夹 ID: {media_id}"));
    }

    let mut title = format!("B 站收藏夹 ml{clean_id}");
    let mut description = String::new();
    let mut owner_name = "B 站用户".to_string();
    let mut owner_mid = 0u64;
    let mut artwork_url = None;
    let mut total_count = 0u64;
    let mut tracks = Vec::new();
    let mut related_cards = Vec::new();
    let mut seen_bv = HashSet::new();

    for pn in 1..=3u32 {
        let url = format!(
            "https://api.bilibili.com/x/v3/fav/resource/list?media_id={clean_id}&pn={pn}&ps=40&platform=web"
        );
        let json = bili_get_json(&url, cookie).await?;
        let code = json.get("code").and_then(Value::as_i64).unwrap_or(-1);
        if code != 0 {
            if pn == 1 {
                let msg = json
                    .get("message")
                    .and_then(Value::as_str)
                    .unwrap_or("收藏夹不可访问");
                return Err(format!("获取 B 站收藏夹失败 ({code}): {msg}"));
            }
            break;
        }

        if pn == 1 {
            if let Some(info) = json.pointer("/data/info").filter(|v| v.is_object()) {
                if let Some(t) = info.get("title").and_then(Value::as_str).filter(|s| !s.is_empty()) {
                    title = strip_html_and_unescape(t);
                }
                description = strip_html_and_unescape(
                    info.get("intro").and_then(Value::as_str).unwrap_or_default(),
                );
                if let Some(u) = info.pointer("/upper/name").and_then(Value::as_str) {
                    owner_name = strip_html_and_unescape(u);
                }
                owner_mid = info.pointer("/upper/mid").and_then(Value::as_u64).unwrap_or(0);
                artwork_url = normalize_bili_cover_url(info.get("cover").and_then(Value::as_str));
                total_count = info.get("media_count").and_then(Value::as_u64).unwrap_or(0);
            }
        }

        if let Some(medias) = json.pointer("/data/medias").and_then(Value::as_array) {
            for m in medias {
                let bvid = m
                    .get("bvid")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .trim()
                    .to_string();
                let item_title = strip_html_and_unescape(
                    m.get("title").and_then(Value::as_str).unwrap_or_default(),
                );
                let attr = m.get("attr").and_then(Value::as_i64).unwrap_or(0);
                if bvid.is_empty() || item_title.is_empty() || item_title == "已失效视频" || attr == 9 {
                    continue;
                }
                if !seen_bv.insert(bvid.clone()) {
                    continue;
                }
                let upper = strip_html_and_unescape(
                    m.pointer("/upper/name")
                        .and_then(Value::as_str)
                        .unwrap_or(&owner_name),
                );
                let cover = normalize_bili_cover_url(m.get("cover").and_then(Value::as_str));
                if artwork_url.is_none() {
                    artwork_url = cover.clone();
                }
                let dur = parse_duration_value(m.get("duration"));
                let page_count = m.get("page").and_then(Value::as_u64).unwrap_or(1);
                let play_count = m.pointer("/cnt_info/play").and_then(Value::as_u64).unwrap_or(0);
                let first_cid = m.pointer("/ugc/first_cid").and_then(Value::as_u64).unwrap_or(0);
                let track_id = if first_cid > 0 {
                    format!("bili:{bvid}:{first_cid}")
                } else {
                    format!("bili:{bvid}")
                };

                let tr = AgentTrackInput {
                    id: track_id,
                    catalog_id: Some(bvid.clone()),
                    kind: Some("bili-video".to_string()),
                    name: item_title.clone(),
                    artist_name: upper.clone(),
                    album_name: title.clone(),
                    duration_sec: dur,
                    artwork_url: cover.clone(),
                    audio_traits: Vec::new(),
                };
                tracks.push(tr.clone());

                if related_cards.len() < 24 {
                    let badge = if page_count > 1 {
                        format!("共 {page_count} P")
                    } else {
                        "展开详情".to_string()
                    };
                    related_cards.push(BiliCard {
                        id: bvid,
                        kind: "bili-video".to_string(),
                        title: item_title,
                        subtitle: format_video_subtitle(&upper, dur, play_count),
                        description: strip_html_and_unescape(
                            m.get("intro").and_then(Value::as_str).unwrap_or_default(),
                        ),
                        artwork_url: cover,
                        badge: Some(badge),
                        track_input: Some(tr),
                    });
                }
            }
        }

        let has_more = json
            .pointer("/data/has_more")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if !has_more {
            break;
        }
    }

    if owner_mid > 0 {
        related_cards.insert(
            0,
            BiliCard {
                id: owner_mid.to_string(),
                kind: "bili-up".to_string(),
                title: format!("创建者 · {owner_name}"),
                subtitle: "查看 UP 主投稿音频".to_string(),
                description: String::new(),
                artwork_url: None,
                badge: Some("UP主".to_string()),
                track_input: None,
            },
        );
    }

    let subtitle = if total_count > 0 {
        format!("{owner_name} · 共 {total_count} 项（已加载 {} 首）", tracks.len())
    } else {
        format!("{owner_name} · 已加载 {} 首音频", tracks.len())
    };

    Ok(BiliDetail {
        id: clean_id.to_string(),
        kind: "bili-fav".to_string(),
        title,
        subtitle,
        description,
        artwork_url,
        tracks,
        related_cards,
    })
}

async fn fetch_up_detail(mid: &str, cookie: Option<&str>) -> Result<BiliDetail, String> {
    let clean_mid = mid.trim();
    if clean_mid.is_empty() || !clean_mid.bytes().all(|b| b.is_ascii_digit()) {
        return Err(format!("无效的 B 站 UP 主 UID: {mid}"));
    }

    let card_url = format!("https://api.bilibili.com/x/web-interface/card?mid={clean_mid}");
    let arc_params = [
        ("mid", clean_mid.to_string()),
        ("ps", "30".to_string()),
        ("pn", "1".to_string()),
        ("order", "pubdate".to_string()),
    ];

    let (card_res, arc_res) = tokio::join!(
        bili_get_json(&card_url, cookie),
        bili_get_wbi_json(
            "https://api.bilibili.com/x/space/wbi/arc/search",
            &arc_params,
            cookie
        ),
    );

    let mut up_name = format!("UP 主 {clean_mid}");
    let mut up_sign = String::new();
    let mut up_face = None;
    let mut fans = 0u64;

    if let Ok(cj) = card_res {
        if let Some(card) = cj.pointer("/data/card").filter(|v| v.is_object()) {
            if let Some(name) = card.get("name").and_then(Value::as_str).filter(|s| !s.is_empty()) {
                up_name = strip_html_and_unescape(name);
            }
            up_sign = strip_html_and_unescape(
                card.get("sign").and_then(Value::as_str).unwrap_or_default(),
            );
            up_face = normalize_bili_cover_url(card.get("face").and_then(Value::as_str));
            fans = card
                .get("fans")
                .and_then(Value::as_u64)
                .or_else(|| cj.pointer("/data/follower").and_then(Value::as_u64))
                .unwrap_or(0);
        }
    }

    let mut tracks = Vec::new();
    let mut related_cards = Vec::new();
    let mut seen_bv = HashSet::new();

    if let Ok(aj) = arc_res {
        if aj.get("code").and_then(Value::as_i64) == Some(0) {
            if let Some(vlist) = aj.pointer("/data/list/vlist").and_then(Value::as_array) {
                for v in vlist {
                    let bvid = v
                        .get("bvid")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .trim()
                        .to_string();
                    let title = strip_html_and_unescape(
                        v.get("title").and_then(Value::as_str).unwrap_or_default(),
                    );
                    if bvid.is_empty() || title.is_empty() || !seen_bv.insert(bvid.clone()) {
                        continue;
                    }
                    let author = strip_html_and_unescape(
                        v.get("author")
                            .and_then(Value::as_str)
                            .filter(|s| !s.is_empty())
                            .unwrap_or(&up_name),
                    );
                    if up_name.starts_with("UP 主 ") && !author.is_empty() {
                        up_name = author.clone();
                    }
                    let cover = normalize_bili_cover_url(v.get("pic").and_then(Value::as_str));
                    let dur = parse_duration_value(v.get("length"));
                    let play_count = v.get("play").and_then(Value::as_u64).unwrap_or(0);
                    let desc = strip_html_and_unescape(
                        v.get("description")
                            .and_then(Value::as_str)
                            .unwrap_or_default(),
                    );
                    let tr = AgentTrackInput {
                        id: format!("bili:{bvid}"),
                        catalog_id: Some(bvid.clone()),
                        kind: Some("bili-video".to_string()),
                        name: title.clone(),
                        artist_name: author.clone(),
                        album_name: up_name.clone(),
                        duration_sec: dur,
                        artwork_url: cover.clone(),
                        audio_traits: Vec::new(),
                    };
                    tracks.push(tr.clone());
                    if related_cards.len() < 24 {
                        related_cards.push(BiliCard {
                            id: bvid,
                            kind: "bili-video".to_string(),
                            title,
                            subtitle: format_video_subtitle(&author, dur, play_count),
                            description: desc,
                            artwork_url: cover,
                            badge: Some("投稿".to_string()),
                            track_input: Some(tr),
                        });
                    }
                }
            }
        }
    }

    // Fallback when unauthenticated `/x/space/wbi/arc/search` hits anti-bot risk control
    if tracks.is_empty() && !up_name.starts_with("UP 主 ") {
        if let Ok(found) = search_videos_wbi(&up_name, 1, 20, cookie).await {
            for item in found {
                if seen_bv.insert(item.bvid.clone()) {
                    tracks.push(item.to_track());
                    if related_cards.len() < 24 {
                        related_cards.push(item.to_card(Some("投稿")));
                    }
                }
            }
        }
    }

    let subtitle = if fans > 0 {
        format!(
            "UID {clean_mid} · {} 粉丝 · {} 个投稿",
            format_play_count(fans).replace("播放", ""),
            tracks.len()
        )
    } else {
        format!("UID {clean_mid} · {} 个投稿音频", tracks.len())
    };

    Ok(BiliDetail {
        id: clean_mid.to_string(),
        kind: "bili-up".to_string(),
        title: up_name,
        subtitle,
        description: up_sign,
        artwork_url: up_face,
        tracks,
        related_cards,
    })
}

async fn fetch_season_detail(raw_id: &str, cookie: Option<&str>) -> Result<BiliDetail, String> {
    let (mid, season_id) = match raw_id.trim().split_once(':') {
        Some((m, s)) => (m.trim(), s.trim()),
        None => ("0", raw_id.trim()),
    };
    if season_id.is_empty() || !season_id.bytes().all(|b| b.is_ascii_digit()) {
        return Err(format!("无效的 B 站合集 ID: {raw_id}"));
    }
    let url = format!(
        "https://api.bilibili.com/x/polymer/web-space/seasons_archives_list?mid={mid}&season_id={season_id}&sort_reverse=false&page_num=1&page_size=50"
    );
    let json = bili_get_json(&url, cookie).await?;
    let code = json.get("code").and_then(Value::as_i64).unwrap_or(-1);
    if code != 0 {
        let msg = json
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("合集不可访问");
        return Err(format!("获取 B 站合集失败 ({code}): {msg}"));
    }

    let meta = json.pointer("/data/meta").unwrap_or(&Value::Null);
    let title = strip_html_and_unescape(
        meta.get("name")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .unwrap_or("B 站音频合集"),
    );
    let description = strip_html_and_unescape(
        meta.get("description")
            .and_then(Value::as_str)
            .unwrap_or_default(),
    );
    let mut artwork_url = normalize_bili_cover_url(meta.get("cover").and_then(Value::as_str));
    let owner_mid = meta
        .get("mid")
        .and_then(Value::as_u64)
        .filter(|&m| m > 0)
        .or_else(|| mid.parse::<u64>().ok().filter(|&m| m > 0))
        .unwrap_or(0);
    let total = meta.get("total").and_then(Value::as_u64).unwrap_or(0);

    let mut tracks = Vec::new();
    let mut related_cards = Vec::new();
    let mut seen_bv = HashSet::new();

    if owner_mid > 0 {
        related_cards.push(BiliCard {
            id: owner_mid.to_string(),
            kind: "bili-up".to_string(),
            title: format!("查看 UP 主空间 (UID {owner_mid})"),
            subtitle: "浏览该 UP 主全部投稿音频".to_string(),
            description: String::new(),
            artwork_url: None,
            badge: Some("UP主".to_string()),
            track_input: None,
        });
    }

    if let Some(archives) = json.pointer("/data/archives").and_then(Value::as_array) {
        for item in archives {
            let bvid = item
                .get("bvid")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .trim()
                .to_string();
            let ep_title = strip_html_and_unescape(
                item.get("title").and_then(Value::as_str).unwrap_or_default(),
            );
            if bvid.is_empty() || ep_title.is_empty() || !seen_bv.insert(bvid.clone()) {
                continue;
            }
            let cover = normalize_bili_cover_url(item.get("pic").and_then(Value::as_str));
            if artwork_url.is_none() {
                artwork_url = cover.clone();
            }
            let dur = parse_duration_value(item.get("duration"));
            let views = item.pointer("/stat/view").and_then(Value::as_u64).unwrap_or(0);
            let tr = AgentTrackInput {
                id: format!("bili:{bvid}"),
                catalog_id: Some(bvid.clone()),
                kind: Some("bili-video".to_string()),
                name: ep_title.clone(),
                artist_name: title.clone(),
                album_name: title.clone(),
                duration_sec: dur,
                artwork_url: cover.clone(),
                audio_traits: Vec::new(),
            };
            tracks.push(tr.clone());
            if related_cards.len() < 30 {
                related_cards.push(BiliCard {
                    id: bvid,
                    kind: "bili-video".to_string(),
                    title: ep_title,
                    subtitle: format_video_subtitle(&title, dur, views),
                    description: String::new(),
                    artwork_url: cover,
                    badge: Some("合集".to_string()),
                    track_input: Some(tr),
                });
            }
        }
    }

    let subtitle = if total > 0 {
        format!("B 站合集 · 共 {total} 集（已加载 {} 集）", tracks.len())
    } else {
        format!("B 站合集 · 共 {} 集", tracks.len())
    };

    Ok(BiliDetail {
        id: format!("{owner_mid}:{season_id}"),
        kind: "bili-season".to_string(),
        title,
        subtitle,
        description,
        artwork_url,
        tracks,
        related_cards,
    })
}

async fn fetch_channel_detail(channel_id: &str, cookie: Option<&str>) -> Result<BiliDetail, String> {
    let clean = channel_id.trim();
    if clean.is_empty() {
        return Err("频道关键词为空".to_string());
    }
    let preset = BILI_CHANNEL_PRESETS
        .iter()
        .find(|p| p.id.eq_ignore_ascii_case(clean) || p.title.eq_ignore_ascii_case(clean));
    let (title, subtitle, keyword) = match preset {
        Some(p) => (p.title.to_string(), p.subtitle.to_string(), p.keyword),
        None => (
            clean.to_string(),
            "B 站纯音频精选频道 · Range 秒开播放".to_string(),
            clean,
        ),
    };

    let items = search_videos_wbi(keyword, 1, 24, cookie).await?;
    let artwork_url = items.first().and_then(|v| v.artwork_url.clone());
    let tracks: Vec<AgentTrackInput> = items.iter().map(ParsedVideoItem::to_track).collect();
    let related_cards: Vec<BiliCard> = items
        .iter()
        .take(20)
        .map(|v| v.to_card(Some("展开分P")))
        .collect();

    Ok(BiliDetail {
        id: clean.to_string(),
        kind: "bili-channel".to_string(),
        title,
        subtitle: format!("{subtitle} · {} 个音频", tracks.len()),
        description: "仅提取纯音频流播放，不下载视频画面；点击任意条目的卡片可展开多分 P 与 UP 主合集。".to_string(),
        artwork_url,
        tracks,
        related_cards,
    })
}

pub async fn fetch_detail(kind: &str, id: &str, cookie: Option<&str>) -> Result<BiliDetail, String> {
    match kind.trim().to_ascii_lowercase().as_str() {
        "bili-video" | "video" => fetch_video_detail(id, cookie).await,
        "bili-fav" | "fav" => fetch_fav_detail(id, cookie).await,
        "bili-up" | "up" => fetch_up_detail(id, cookie).await,
        "bili-season" | "season" => fetch_season_detail(id, cookie).await,
        "bili-channel" | "channel" => fetch_channel_detail(id, cookie).await,
        other => Err(format!("不支持的 B 站详情类型: {other}")),
    }
}

// ============================================================================
// Audio-Only DASH Stream Extraction (NEVER touches dash.video / video streams!)
// ============================================================================

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DashAudioCandidate {
    pub id: u32,
    pub base_url: String,
    pub backup_urls: Vec<String>,
    pub bandwidth: u64,
    pub codecs: String,
    pub mime_type: String,
}

fn parse_dash_audio_node(node: &Value) -> Option<DashAudioCandidate> {
    let id = node.get("id").and_then(Value::as_u64)? as u32;
    let base_url = node
        .get("baseUrl")
        .or_else(|| node.get("base_url"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|u| u.starts_with("http://") || u.starts_with("https://"))?
        .to_string();

    let mut backup_urls = Vec::new();
    let backup_arr = node
        .get("backupUrl")
        .or_else(|| node.get("backup_url"))
        .and_then(Value::as_array);
    if let Some(arr) = backup_arr {
        for v in arr {
            if let Some(u) = v
                .as_str()
                .map(str::trim)
                .filter(|u| u.starts_with("http://") || u.starts_with("https://"))
            {
                if u != base_url && !backup_urls.iter().any(|existing| existing == u) {
                    backup_urls.push(u.to_string());
                }
            }
        }
    }

    let bandwidth = node.get("bandwidth").and_then(Value::as_u64).unwrap_or(0);
    let codecs = node
        .get("codecs")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_string();
    let mime_type = node
        .get("mimeType")
        .or_else(|| node.get("mime_type"))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_string();

    Some(DashAudioCandidate {
        id,
        base_url,
        backup_urls,
        bandwidth,
        codecs,
        mime_type,
    })
}

/// Extracts ONLY audio-only DASH streams (`dash.audio[]`, `dash.dolby.audio[]`, `dash.flac.audio`)
/// from a Bilibili playurl JSON payload. Video streams (`dash.video[]`) are NEVER read or returned.
pub fn extract_dash_audio_candidates(playurl_json: &Value) -> Vec<DashAudioCandidate> {
    let Some(dash) = playurl_json
        .pointer("/data/dash")
        .or_else(|| playurl_json.get("dash"))
        .filter(|v| v.is_object())
    else {
        return Vec::new();
    };

    let mut out = Vec::new();

    if let Some(arr) = dash.get("audio").and_then(Value::as_array) {
        for node in arr {
            if let Some(c) = parse_dash_audio_node(node) {
                out.push(c);
            }
        }
    }

    if let Some(arr) = dash.pointer("/dolby/audio").and_then(Value::as_array) {
        for node in arr {
            if let Some(c) = parse_dash_audio_node(node) {
                out.push(c);
            }
        }
    }

    if let Some(flac_audio) = dash.pointer("/flac/audio") {
        if let Some(arr) = flac_audio.as_array() {
            for node in arr {
                if let Some(c) = parse_dash_audio_node(node) {
                    out.push(c);
                }
            }
        } else if flac_audio.is_object() {
            if let Some(c) = parse_dash_audio_node(flac_audio) {
                out.push(c);
            }
        }
    }

    out
}

/// Selects the best audio-only DASH stream matching the requested [`BilibiliQuality`].
pub fn select_best_dash_audio<'a>(
    candidates: &'a [DashAudioCandidate],
    quality: BilibiliQuality,
) -> Option<&'a DashAudioCandidate> {
    if candidates.is_empty() {
        return None;
    }

    let pref_order: &[u32] = match quality {
        BilibiliQuality::HiResFlac => &[30251, 30250, 30280, 30232, 30216],
        BilibiliQuality::High192k => &[30280, 30232, 30216, 30250, 30251],
        BilibiliQuality::Standard132k => &[30232, 30280, 30216, 30250, 30251],
        BilibiliQuality::Low64k => &[30216, 30232, 30280, 30250, 30251],
    };

    for &want_id in pref_order {
        if let Some(best) = candidates
            .iter()
            .filter(|c| c.id == want_id)
            .max_by_key(|c| c.bandwidth)
        {
            return Some(best);
        }
    }

    // Fallback for any non-standard audio IDs
    match quality {
        BilibiliQuality::Low64k => candidates.iter().min_by_key(|c| c.bandwidth),
        _ => candidates.iter().max_by_key(|c| c.bandwidth),
    }
}

fn dash_candidate_to_stream(
    cand: &DashAudioCandidate,
    merged_cookie: Option<String>,
) -> ResolvedAudioStream {
    let codecs_low = cand.codecs.to_ascii_lowercase();
    let mime_low = cand.mime_type.to_ascii_lowercase();
    let is_flac = cand.id == 30251 && (codecs_low.contains("flac") || mime_low.contains("flac"));
    let is_dolby = cand.id == 30250
        || codecs_low.contains("ec-3")
        || codecs_low.contains("ac-3")
        || codecs_low.contains("eac3");

    let file_ext = if is_flac && mime_low.contains("flac") && !mime_low.contains("mp4") {
        "flac".to_string()
    } else {
        // Bilibili DASH .m4s (including MP4-wrapped 30251 fLaC) is ISO-BMFF audio (`ftypiso5`);
        // serving it as `.m4a` (`audio/mp4`) lets Windows MF demux the MP4 container cleanly!
        "m4a".to_string()
    };

    let codec = if is_flac || cand.id == 30251 {
        "FLAC".to_string()
    } else if is_dolby {
        "Dolby".to_string()
    } else {
        "AAC".to_string()
    };

    let nominal_bitrate_kbps = if cand.bandwidth >= 1000 {
        (cand.bandwidth / 1000) as u32
    } else {
        match cand.id {
            30251 => 1000,
            30250 => 384,
            30280 => 192,
            30232 => 132,
            30216 => 64,
            _ => 192,
        }
    };

    let quality_label = match cand.id {
        30251 => "B站无损 FLAC".to_string(),
        30250 => "B站杜比音频".to_string(),
        30280 => "B站音频 192k".to_string(),
        30232 => "B站音频 132k".to_string(),
        30216 => "B站音频 64k".to_string(),
        _ => format!("B站音频 {nominal_bitrate_kbps}k"),
    };

    ResolvedAudioStream {
        url: cand.base_url.clone(),
        referer: BILI_REFERER.to_string(),
        cookie: merged_cookie,
        file_ext,
        quality_label,
        nominal_bitrate_kbps,
        is_trial: false,
        codec,
        extra_headers: vec![("Origin".to_string(), BILI_ORIGIN.to_string())],
        fallback_urls: cand.backup_urls.clone(),
        local_path: None,
        use_range_stream: true,
        ..Default::default()
    }
}

fn parse_track_id_bvid_cid(track_id: &str) -> Result<(String, Option<u64>), String> {
    let stripped = track_id
        .trim()
        .strip_prefix("bili:")
        .unwrap_or(track_id.trim());
    let mut parts = stripped.split(':');
    let first = parts.next().unwrap_or_default().trim();
    if first.is_empty() {
        return Err(format!("无效的 B 站音频曲目 ID: {track_id}"));
    }
    let cid = parts
        .next()
        .and_then(|s| s.trim().parse::<u64>().ok())
        .filter(|&c| c > 0);
    let normalized_vid = if first.len() == 12 {
        if let Some(rest) = strip_prefix_ignore_ascii_case(first, b"bv") {
            if rest.bytes().all(|b| b.is_ascii_alphanumeric()) {
                format!("BV{rest}")
            } else {
                first.to_string()
            }
        } else {
            first.to_string()
        }
    } else {
        first.to_string()
    };
    Ok((normalized_vid, cid))
}

async fn resolve_bvid_and_cid(
    vid: &str,
    cid_opt: Option<u64>,
    cookie: Option<&str>,
) -> Result<(String, u64), String> {
    if vid.starts_with("BV") {
        if let Some(cid) = cid_opt {
            return Ok((vid.to_string(), cid));
        }
    }
    let (param_key, param_val) = extract_video_lookup_query(vid)?;
    let url = format!(
        "https://api.bilibili.com/x/web-interface/view?{param_key}={}",
        utf8_percent_encode(&param_val, RFC3986_ENCODE_SET)
    );
    let json = bili_get_json(&url, cookie).await?;
    let code = json.get("code").and_then(Value::as_i64).unwrap_or(-1);
    if code != 0 {
        let msg = json
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("稿件不可用");
        return Err(format!("解析 B 站稿件 cid 失败 ({code}): {msg}"));
    }
    let bvid = json
        .pointer("/data/bvid")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .unwrap_or(&param_val)
        .to_string();
    let cid = cid_opt
        .or_else(|| json.pointer("/data/cid").and_then(Value::as_u64))
        .or_else(|| json.pointer("/data/pages/0/cid").and_then(Value::as_u64))
        .filter(|&c| c > 0)
        .ok_or_else(|| format!("稿件 {bvid} 缺少可播放的分 P cid"))?;
    Ok((bvid, cid))
}

pub async fn resolve_audio_stream(
    track_id: &str,
    cookie: Option<&str>,
    quality: BilibiliQuality,
) -> Result<ResolvedAudioStream, String> {
    let (raw_vid, cid_opt) = parse_track_id_bvid_cid(track_id)?;
    let (bvid, cid) = resolve_bvid_and_cid(&raw_vid, cid_opt, cookie).await?;

    let params = [
        ("bvid", bvid.clone()),
        ("cid", cid.to_string()),
        ("fnval", "4048".to_string()),
        ("fnver", "0".to_string()),
        ("fourk", "1".to_string()),
        ("qn", "80".to_string()),
        ("try_look", "1".to_string()),
    ];

    let mut playurl_json = bili_get_wbi_json(
        "https://api.bilibili.com/x/player/wbi/playurl",
        &params,
        cookie,
    )
    .await
    .ok();

    let mut candidates = playurl_json
        .as_ref()
        .map(extract_dash_audio_candidates)
        .unwrap_or_default();

    // Fallback to unsigned playurl endpoint if WBI endpoint returned empty DASH audio
    if candidates.is_empty() {
        let fallback_url = format!(
            "https://api.bilibili.com/x/player/playurl?bvid={}&cid={cid}&fnval=4048&fnver=0&fourk=1&qn=80&try_look=1",
            utf8_percent_encode(&bvid, RFC3986_ENCODE_SET)
        );
        let fb_json = bili_get_json(&fallback_url, cookie).await?;
        let fb_code = fb_json.get("code").and_then(Value::as_i64).unwrap_or(0);
        if fb_code != 0 {
            let msg = fb_json
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("无法获取音频流");
            return Err(format!("获取 B 站音频流失败 ({fb_code}): {msg}"));
        }
        candidates = extract_dash_audio_candidates(&fb_json);
        playurl_json = Some(fb_json);
    }

    let Some(best) = select_best_dash_audio(&candidates, quality) else {
        let api_msg = playurl_json
            .as_ref()
            .and_then(|j| j.get("message").and_then(Value::as_str))
            .unwrap_or("无可用纯音频 DASH 流");
        return Err(format!("稿件 {bvid} 未返回纯音频流（{api_msg}）"));
    };

    let buvid = ensure_buvid().await;
    let merged = merge_cookies_with_buvid(cookie, buvid.as_ref());
    let merged_opt = if merged.is_empty() {
        None
    } else {
        Some(merged)
    };

    Ok(dash_candidate_to_stream(best, merged_opt))
}

// ============================================================================
// Pure-Rust Unit Tests
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn wbi_mixin_key_and_signing_are_deterministic_and_spec_compliant() {
        // Official Bilibili WBI reference vector from bilibili-API-collect
        let img = extract_wbi_key_stem(
            "https://i0.hdslb.com/bfs/wbi/7cd084941338484aae1ad9425b84077c.png",
        );
        let sub = extract_wbi_key_stem(
            "https://i0.hdslb.com/bfs/wbi/4932caff0ff746eab6f01bf08b70ac45.png",
        );
        assert_eq!(img, "7cd084941338484aae1ad9425b84077c");
        assert_eq!(sub, "4932caff0ff746eab6f01bf08b70ac45");

        let mixin = compute_wbi_mixin_key(&img, &sub);
        assert_eq!(mixin, "ea1db124af3c7062474693fa704f4ff8");
        assert_eq!(mixin.len(), 32);

        // Verify sorting, filtering `!'()*`, space -> `%20` (not `+`), and determinism
        let mut p1 = vec![
            ("keyword".to_string(), "ASMR (助眠)!* '雨声'".to_string()),
            ("search_type".to_string(), "video".to_string()),
            ("page".to_string(), "1".to_string()),
        ];
        let mut p2 = vec![
            ("page".to_string(), "1".to_string()),
            ("search_type".to_string(), "video".to_string()),
            ("keyword".to_string(), "ASMR (助眠)!* '雨声'".to_string()),
        ];

        let q1 = sign_wbi_params_with_key(&mut p1, &mixin, 1700000000);
        let q2 = sign_wbi_params_with_key(&mut p2, &mixin, 1700000000);
        assert_eq!(q1, q2);
        assert!(q1.contains("keyword=ASMR%20%E5%8A%A9%E7%9C%A0%20%E9%9B%A8%E5%A3%B0"));
        assert!(!q1.contains('+'));
        assert!(q1.contains("&wts=1700000000&w_rid="));
        let expected_base = "keyword=ASMR%20%E5%8A%A9%E7%9C%A0%20%E9%9B%A8%E5%A3%B0&page=1&search_type=video&wts=1700000000";
        let expected_rid = md5_hex(format!("{expected_base}{mixin}").as_bytes());
        assert_eq!(q1, format!("{expected_base}&w_rid={expected_rid}"));
    }

    #[test]
    fn parse_bili_input_handles_bv_av_shortlink_fav_space_and_season() {
        assert_eq!(
            parse_bili_input("BV1xx411c7mD"),
            Some(BiliInputTarget::VideoBv {
                bvid: "BV1xx411c7mD".to_string(),
                page: None,
            })
        );
        assert_eq!(
            parse_bili_input("https://www.bilibili.com/video/BV1GJ411x7h7/?p=3&spm_id_from=333"),
            Some(BiliInputTarget::VideoBv {
                bvid: "BV1GJ411x7h7".to_string(),
                page: Some(3),
            })
        );
        assert_eq!(
            parse_bili_input("bv1Ab411c7mD"),
            Some(BiliInputTarget::VideoBv {
                bvid: "BV1Ab411c7mD".to_string(),
                page: None,
            })
        );
        assert_eq!(
            parse_bili_input("av170001"),
            Some(BiliInputTarget::VideoAv {
                aid: 170001,
                page: None,
            })
        );
        assert_eq!(
            parse_bili_input("https://www.bilibili.com/video/av170001?p=2"),
            Some(BiliInputTarget::VideoAv {
                aid: 170001,
                page: Some(2),
            })
        );
        assert_eq!(
            parse_bili_input("【助眠ASMR】超放松雨声 https://b23.tv/AbCd123 快来看看"),
            Some(BiliInputTarget::ShortLink {
                url: "https://b23.tv/AbCd123".to_string(),
            })
        );
        assert_eq!(
            parse_bili_input("ml987654321"),
            Some(BiliInputTarget::Favorite {
                media_id: "987654321".to_string(),
            })
        );
        assert_eq!(
            parse_bili_input("https://space.bilibili.com/123456/favlist?fid=654321&ftype=create"),
            Some(BiliInputTarget::Favorite {
                media_id: "654321".to_string(),
            })
        );
        assert_eq!(
            parse_bili_input("https://space.bilibili.com/45678901/video"),
            Some(BiliInputTarget::UpSpace {
                mid: "45678901".to_string(),
            })
        );
        assert_eq!(
            parse_bili_input("uid:45678901"),
            Some(BiliInputTarget::UpSpace {
                mid: "45678901".to_string(),
            })
        );
        assert_eq!(
            parse_bili_input("https://space.bilibili.com/12345/channel/collectiondetail?sid=998877"),
            Some(BiliInputTarget::Season {
                mid: "12345".to_string(),
                season_id: "998877".to_string(),
            })
        );
        // Plain search keywords must NOT false-trigger direct input parsing
        assert_eq!(parse_bili_input("ASMR 助眠 雨声"), None);
        assert_eq!(parse_bili_input("have a nice sleep 2026"), None);
    }

    #[test]
    fn strip_html_and_unescape_cleans_search_highlights_and_entities() {
        let raw = r#"【<em class="keyword">ASMR</em>】Rain &amp; Thunder &#39;Sleep&#39; &quot;100%&quot; &lt;3&gt; &#x266A;"#;
        assert_eq!(
            strip_html_and_unescape(raw),
            r#"【ASMR】Rain & Thunder 'Sleep' "100%" <3> ♪"#
        );
        assert_eq!(
            normalize_bili_cover_url(Some("//i0.hdslb.com/bfs/archive/test.jpg")),
            Some("https://i0.hdslb.com/bfs/archive/test.jpg".to_string())
        );
        assert_eq!(
            normalize_bili_cover_url(Some("http://i1.hdslb.com/bfs/face/avatar.jpg")),
            Some("https://i1.hdslb.com/bfs/face/avatar.jpg".to_string())
        );
        assert_eq!(normalize_bili_cover_url(Some("   ")), None);
    }

    #[test]
    fn parse_duration_str_handles_mmss_hhmmss_and_long_minutes() {
        assert_eq!(parse_duration_str("03:45"), 225.0);
        assert_eq!(parse_duration_str("45:12"), 2712.0);
        assert_eq!(parse_duration_str("120:05"), 7205.0);
        assert_eq!(parse_duration_str("1:30:45"), 5445.0);
        assert_eq!(parse_duration_str("360"), 360.0);
        assert_eq!(parse_duration_str(""), 0.0);
    }

    #[test]
    fn dash_audio_extraction_and_quality_selection_ignores_video_and_preserves_backups() {
        let sample_playurl = json!({
            "code": 0,
            "data": {
                "dash": {
                    "video": [
                        {
                            "id": 80,
                            "baseUrl": "https://cdn.bilivideo.com/video-1080p.m4s",
                            "backupUrl": ["https://cdn2.bilivideo.com/video-1080p.m4s"],
                            "bandwidth": 4_000_000,
                            "codecs": "avc1.640028",
                            "mimeType": "video/mp4"
                        }
                    ],
                    "audio": [
                        {
                            "id": 30216,
                            "baseUrl": "https://cdn1.bilivideo.com/audio-64k.m4s",
                            "backupUrl": ["https://cdn2.bilivideo.com/audio-64k.m4s"],
                            "bandwidth": 66_000,
                            "codecs": "mp4a.40.2",
                            "mimeType": "audio/mp4"
                        },
                        {
                            "id": 30232,
                            "baseUrl": "https://cdn1.bilivideo.com/audio-132k.m4s",
                            "backupUrl": ["https://cdn2.bilivideo.com/audio-132k.m4s"],
                            "bandwidth": 134_000,
                            "codecs": "mp4a.40.2",
                            "mimeType": "audio/mp4"
                        },
                        {
                            "id": 30280,
                            "baseUrl": "https://cdn1.bilivideo.com/audio-192k.m4s",
                            "backupUrl": [
                                "https://cdn2.bilivideo.com/audio-192k.m4s",
                                "https://cdn3.bilivideo.com/audio-192k.m4s"
                            ],
                            "bandwidth": 195_000,
                            "codecs": "mp4a.40.2",
                            "mimeType": "audio/mp4"
                        }
                    ],
                    "dolby": {
                        "type": 2,
                        "audio": [
                            {
                                "id": 30250,
                                "base_url": "https://cdn1.bilivideo.com/audio-dolby.m4s",
                                "backup_url": ["https://cdn2.bilivideo.com/audio-dolby.m4s"],
                                "bandwidth": 388_000,
                                "codecs": "ec-3",
                                "mime_type": "audio/mp4"
                            }
                        ]
                    },
                    "flac": {
                        "display": true,
                        "audio": {
                            "id": 30251,
                            "baseUrl": "https://cdn1.bilivideo.com/audio-flac.m4s",
                            "backupUrl": ["https://cdn2.bilivideo.com/audio-flac.m4s"],
                            "bandwidth": 1_240_000,
                            "codecs": "fLaC",
                            "mimeType": "audio/mp4"
                        }
                    }
                }
            }
        });

        let cands = extract_dash_audio_candidates(&sample_playurl);
        assert_eq!(cands.len(), 5);
        assert!(cands.iter().all(|c| !c.base_url.contains("video-1080p")));

        // HiResFlac -> 30251 FLAC (MP4-wrapped ISO-BMFF `.m4s` must use `.m4a` so MF demuxes `audio/mp4`)
        let hires = select_best_dash_audio(&cands, BilibiliQuality::HiResFlac).unwrap();
        assert_eq!(hires.id, 30251);
        let hires_stream = dash_candidate_to_stream(hires, None);
        assert_eq!(hires_stream.file_ext, "m4a");
        assert_eq!(hires_stream.codec, "FLAC");
        assert_eq!(hires_stream.quality_label, "B站无损 FLAC");
        assert_eq!(hires_stream.nominal_bitrate_kbps, 1240);
        assert_eq!(hires_stream.referer, "https://www.bilibili.com");
        assert!(hires_stream.use_range_stream);
        assert_eq!(
            hires_stream.fallback_urls,
            vec!["https://cdn2.bilivideo.com/audio-flac.m4s".to_string()]
        );

        // Raw native FLAC stream (`mimeType: "audio/flac"`) still uses `.flac`
        let raw_flac_cand = DashAudioCandidate {
            id: 30251,
            base_url: "https://cdn1.bilivideo.com/audio-raw.flac".to_string(),
            backup_urls: Vec::new(),
            bandwidth: 1_240_000,
            codecs: "flac".to_string(),
            mime_type: "audio/flac".to_string(),
        };
        let raw_flac_stream = dash_candidate_to_stream(&raw_flac_cand, None);
        assert_eq!(raw_flac_stream.file_ext, "flac");
        assert_eq!(raw_flac_stream.codec, "FLAC");
        assert_eq!(raw_flac_stream.quality_label, "B站无损 FLAC");

        // HiResFlac without 30251 -> degrades to 30250 Dolby
        let no_flac: Vec<DashAudioCandidate> =
            cands.iter().filter(|c| c.id != 30251).cloned().collect();
        let dolby = select_best_dash_audio(&no_flac, BilibiliQuality::HiResFlac).unwrap();
        assert_eq!(dolby.id, 30250);
        let dolby_stream = dash_candidate_to_stream(dolby, None);
        assert_eq!(dolby_stream.file_ext, "m4a");
        assert_eq!(dolby_stream.codec, "Dolby");
        assert_eq!(dolby_stream.quality_label, "B站杜比音频");
        assert_eq!(dolby_stream.fallback_urls.len(), 1);

        // High192k -> 30280 with 2 backup URLs
        let high = select_best_dash_audio(&cands, BilibiliQuality::High192k).unwrap();
        assert_eq!(high.id, 30280);
        let high_stream = dash_candidate_to_stream(high, None);
        assert_eq!(high_stream.file_ext, "m4a");
        assert_eq!(high_stream.codec, "AAC");
        assert_eq!(high_stream.nominal_bitrate_kbps, 195);
        assert_eq!(high_stream.quality_label, "B站音频 192k");
        assert_eq!(high_stream.fallback_urls.len(), 2);

        // Standard132k -> 30232
        let std_q = select_best_dash_audio(&cands, BilibiliQuality::Standard132k).unwrap();
        assert_eq!(std_q.id, 30232);
        let std_stream = dash_candidate_to_stream(std_q, None);
        assert_eq!(std_stream.quality_label, "B站音频 132k");

        // Low64k -> 30216
        let low = select_best_dash_audio(&cands, BilibiliQuality::Low64k).unwrap();
        assert_eq!(low.id, 30216);
        let low_stream = dash_candidate_to_stream(low, None);
        assert_eq!(low_stream.quality_label, "B站音频 64k");
    }

    #[test]
    fn cookie_normalization_and_buvid_merge_strip_attributes() {
        let raw_set_cookies = "\
Set-Cookie: SESSDATA=abc%2C123%2Cxyz; Path=/; Domain=.bilibili.com; HttpOnly; Secure
Set-Cookie: bili_jct=csrf999; Path=/; Domain=.bilibili.com
Set-Cookie: DedeUserID=424242; Path=/; Domain=.bilibili.com
Set-Cookie: DedeUserID__ckMd5=deadbeef; Path=/";
        let norm = normalize_bili_cookie(raw_set_cookies);
        assert!(has_sessdata_cookie(&norm));
        assert_eq!(extract_uid_from_cookie(&norm), Some(424242));
        assert!(!norm.contains("Path="));
        assert!(!norm.contains("Domain="));
        assert!(!norm.contains("HttpOnly"));

        let buvid = CachedBuvid {
            buvid3: "TEST-BUVID3-infoc".to_string(),
            buvid4: "TEST-BUVID4".to_string(),
            b_nut: "1700000000".to_string(),
            fetched_at: Instant::now(),
        };
        let merged = merge_cookies_with_buvid(Some(&norm), Some(&buvid));
        assert!(merged.contains("SESSDATA=abc%2C123%2Cxyz"));
        assert!(merged.contains("buvid3=TEST-BUVID3-infoc"));
        assert!(merged.contains("buvid4=TEST-BUVID4"));
        assert!(merged.contains("b_nut=1700000000"));
    }

    #[test]
    fn video_id_and_track_id_parsers_do_not_panic_on_four_cjk_char_12_byte_strings() {
        // 4 CJK characters = 12 UTF-8 bytes; byte index 2 falls inside `'中'` (0..3)!
        let four_cjk = "中文测试";
        assert_eq!(four_cjk.len(), 12);

        assert!(extract_video_lookup_query(four_cjk).is_err());
        assert!(extract_video_lookup_query(&format!("bili:{four_cjk}:12345")).is_err());

        let (vid, cid) = parse_track_id_bvid_cid(four_cjk).expect("no slice panic");
        assert_eq!(vid, four_cjk);
        assert_eq!(cid, None);

        let (vid2, cid2) = parse_track_id_bvid_cid(&format!("bili:{four_cjk}:98765"))
            .expect("no slice panic with cid");
        assert_eq!(vid2, four_cjk);
        assert_eq!(cid2, Some(98765));

        // Valid lowercase bv IDs still normalize to uppercase BV prefix
        assert_eq!(
            extract_video_lookup_query("bili:bv1GJ411x7h7:12345").expect("valid bvid"),
            ("bvid".to_string(), "BV1GJ411x7h7".to_string())
        );
        assert_eq!(
            parse_track_id_bvid_cid("bili:bv1GJ411x7h7:12345").expect("valid track id"),
            ("BV1GJ411x7h7".to_string(), Some(12345))
        );

        // Multi-byte cookie string straddling byte index 7 / 11 must not panic
        assert_eq!(normalize_bili_cookie("中文测试全部媒体测试=123"), "");
    }
}
