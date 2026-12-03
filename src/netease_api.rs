use crate::am_agent::AgentTrackInput;
use crate::am_api::{EditorialItem, EditorialShelf, EditorialShelfKind};
use crate::backends::{NetEaseQrState, NetEaseQuality, ResolvedAudioStream};
use crate::lyrics::{self, ParsedLyrics};
use base64::{engine::general_purpose, Engine as _};
use once_cell::sync::Lazy;
use qrcode::{Color as QrColor, QrCode};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::time::Duration;

const NE_REFERER: &str = "https://music.163.com/";
const NE_BASE_COOKIE: &str = "os=pc; appver=3.0.18.203152; channel=netease";

/// Maximum song IDs sent per `/api/v3/song/detail` POST chunk.
pub const NE_SONG_DETAIL_CHUNK_SIZE: usize = 300;
/// Safe upper cap on tracks hydrated for a single NetEase playlist or batch request.
pub const NE_PLAYLIST_MAX_TRACKS: usize = 5000;
/// Inline tracks requested from `/api/v6/playlist/detail` before hydrating remaining `trackIds`.
const NE_PLAYLIST_INLINE_N: usize = 1000;
/// Bounded concurrency for `/api/v3/song/detail` chunk waves.
const NE_SONG_DETAIL_CONCURRENCY: usize = 3;
/// Fallback sub-chunk size if a full 300-ID `/api/v3/song/detail` chunk is rejected or times out.
const NE_SONG_DETAIL_FALLBACK_CHUNK_SIZE: usize = 100;
/// Known NetEase generic disc placeholder image ID returned by legacy/unhydrated song nodes.
const NE_PLACEHOLDER_PIC_ID: &str = "5639395138885805";

static NE_HTTP: Lazy<reqwest::Client> = Lazy::new(|| {
    reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(5))
        .timeout(Duration::from_secs(15))
        .pool_max_idle_per_host(16)
        .tcp_nodelay(true)
        .user_agent("Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36")
        .build()
        .expect("netease http client")
});

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct NetEaseAccountInfo {
    pub logged_in: bool,
    pub uid: u64,
    pub nickname: String,
    pub vip_type: i64,
    #[serde(default)]
    pub vip_level: i64,
    #[serde(default)]
    pub vip_label: String,
    #[serde(default)]
    pub is_vip: bool,
    pub message: String,
}

#[derive(Clone, Debug)]
pub struct NetEaseCard {
    pub id: String,
    pub kind: String, // "ne-playlist", "ne-album", "ne-artist", "ne-daily", "ne-station"
    pub title: String,
    pub subtitle: String,
    pub description: String,
    pub artwork_url: Option<String>,
    pub badge: Option<String>,
    pub track_input: Option<AgentTrackInput>,
}

#[derive(Clone, Debug)]
pub struct NetEaseDetail {
    pub id: String,
    pub kind: String,
    pub title: String,
    pub subtitle: String,
    pub description: String,
    pub artwork_url: Option<String>,
    pub tracks: Vec<AgentTrackInput>,
    pub related_albums: Vec<NetEaseCard>,
}

#[derive(Clone, Debug)]
pub struct NetEaseHomeBundle {
    pub shelves: Vec<EditorialShelf>,
    pub browse_shelves: Vec<EditorialShelf>,
    pub playlists: Vec<NetEaseCard>,
    pub albums: Vec<NetEaseCard>,
    pub songs: Vec<AgentTrackInput>,
}

#[derive(Clone, Debug)]
pub struct NetEaseQrPollResult {
    pub code: i64,
    pub message: String,
    pub cookie: Option<String>,
}

/// Returns true if the cookie string contains a non-empty `MUSIC_U=` credential.
pub fn has_music_u_cookie(cookie: &str) -> bool {
    for seg in cookie.split(';') {
        if let Some(val) = seg.trim().strip_prefix("MUSIC_U=") {
            if !val.trim().is_empty() {
                return true;
            }
        }
    }
    false
}

/// Normalizes ANY pasted NetEase cookie format into canonical `"MUSIC_U=<val>"` (plus optional
/// `"; __csrf=<val>"`), returning an empty string if no valid `MUSIC_U` credential is present.
/// Supports:
/// - Full browser cookie strings (`foo=1; MUSIC_U=...; __csrf=...`)
/// - DevTools Request/Response Headers (`Cookie: MUSIC_U=...`, multi-line `Set-Cookie: MUSIC_U=...`)
/// - DevTools Cookie table copy (`MUSIC_U\t<value>` or `MUSIC_U: <value>`)
/// - Bare `MUSIC_U` token values (>= 40 chars without whitespace or `=`)
pub fn normalize_netease_cookie(raw: &str) -> String {
    let trimmed = raw
        .trim()
        .trim_matches(|c| c == '"' || c == '\'' || c == '`')
        .trim();
    if trimmed.is_empty() {
        return String::new();
    }

    let mut music_u = String::new();
    let mut csrf = String::new();

    for line in trimmed.lines() {
        let mut l = line.trim();
        if l.is_empty() {
            continue;
        }
        // Strip leading `Cookie:` or `Set-Cookie:` header prefix (case-insensitive)
        let low = l.to_ascii_lowercase();
        if low.starts_with("set-cookie:") {
            l = l[11..].trim();
        } else if low.starts_with("cookie:") {
            l = l[7..].trim();
        }

        // Handle DevTools Application -> Cookies row copy: `MUSIC_U\t<value>\t.music.163.com...`
        if l.contains('\t') {
            let cols: Vec<&str> = l.split('\t').map(str::trim).filter(|s| !s.is_empty()).collect();
            if cols.len() >= 2 {
                if cols[0].eq_ignore_ascii_case("MUSIC_U") && !cols[1].is_empty() {
                    music_u = cols[1].trim_matches('"').to_string();
                    continue;
                }
                if cols[0].eq_ignore_ascii_case("__csrf") && !cols[1].is_empty() {
                    csrf = cols[1].trim_matches('"').to_string();
                    continue;
                }
            }
        }

        // Handle `MUSIC_U: <value>` colon format
        if let Some((k, v)) = l.split_once(':') {
            let kt = k.trim();
            let vt = v.trim().split(';').next().unwrap_or("").trim().trim_matches('"');
            if kt.eq_ignore_ascii_case("MUSIC_U") && !vt.is_empty() && !vt.contains('=') {
                music_u = vt.to_string();
                continue;
            }
            if kt.eq_ignore_ascii_case("__csrf") && !vt.is_empty() && !vt.contains('=') {
                csrf = vt.to_string();
                continue;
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
                if kt.eq_ignore_ascii_case("MUSIC_U") && !vt.is_empty() {
                    music_u = vt.to_string();
                } else if kt.eq_ignore_ascii_case("__csrf") && !vt.is_empty() {
                    csrf = vt.to_string();
                }
            }
        }
    }

    if !music_u.is_empty() {
        return if csrf.is_empty() {
            format!("MUSIC_U={music_u}")
        } else {
            format!("MUSIC_U={music_u}; __csrf={csrf}")
        };
    }

    // Bare MUSIC_U value pasted directly without `MUSIC_U=` prefix
    if trimmed.len() >= 40
        && !trimmed.contains(char::is_whitespace)
        && !trimmed.contains('=')
        && !trimmed.contains(':')
        && !trimmed.contains('/')
        && trimmed
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | '+' | '~'))
    {
        return format!("MUSIC_U={trimmed}");
    }

    String::new()
}

pub fn build_cookie_header(user_cookie: Option<&str>) -> String {
    match user_cookie.map(str::trim).filter(|s| !s.is_empty()) {
        Some(c) => format!("{NE_BASE_COOKIE}; {c}"),
        None => NE_BASE_COOKIE.to_string(),
    }
}

pub fn strip_ne_id(raw: &str) -> String {
    let t = raw.trim();
    t.strip_prefix("ne:")
        .or_else(|| t.strip_prefix("ne-song:"))
        .or_else(|| t.strip_prefix("ne-playlist:"))
        .unwrap_or(t)
        .trim()
        .to_string()
}

pub fn is_netease_placeholder_cover(url: &str) -> bool {
    let u = url.trim();
    u.is_empty() || u.contains(NE_PLACEHOLDER_PIC_ID)
}

fn upgrade_https_cover(url: &str, dim: u32) -> String {
    let u = url.trim();
    if u.is_empty() {
        return String::new();
    }
    let https = if let Some(rest) = u.strip_prefix("https://") {
        if rest.trim().is_empty() {
            return String::new();
        }
        u.to_string()
    } else if let Some(rest) = u.strip_prefix("http://") {
        if rest.trim().is_empty() {
            return String::new();
        }
        format!("https://{rest}")
    } else if let Some(rest) = u.strip_prefix("//") {
        if rest.trim().is_empty() {
            return String::new();
        }
        format!("https://{rest}")
    } else {
        return String::new();
    };
    if https.contains('?') {
        https
    } else {
        format!("{https}?param={dim}y{dim}")
    }
}

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// Computes the canonical NetEase CDN cover URL from a numeric `pic_str` / `pic` ID
/// when an API song payload omits `al.picUrl`.
pub fn cover_url_from_pic_id(pic_id: &str, dim: u32) -> Option<String> {
    let pid = pic_id.trim();
    if pid.is_empty()
        || pid == "0"
        || pid == NE_PLACEHOLDER_PIC_ID
        || !pid.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    const MAGIC: &[u8] = b"3go8&$8*3*3h0k(2)2";
    let xored: Vec<u8> = pid
        .as_bytes()
        .iter()
        .enumerate()
        .map(|(i, &b)| b ^ MAGIC[i % MAGIC.len()])
        .collect();
    let md5_hex = crate::listen_together::md5_hex(&xored);
    let hex_bytes = md5_hex.as_bytes();
    if hex_bytes.len() != 32 {
        return None;
    }
    let mut digest = [0u8; 16];
    for i in 0..16 {
        let hi = hex_nibble(hex_bytes[i * 2])?;
        let lo = hex_nibble(hex_bytes[i * 2 + 1])?;
        digest[i] = (hi << 4) | lo;
    }
    let enc = general_purpose::STANDARD
        .encode(digest)
        .replace('/', "_")
        .replace('+', "-");
    Some(format!(
        "https://p1.music.126.net/{enc}/{pid}.jpg?param={dim}y{dim}"
    ))
}

fn extract_positive_i64(v: &Value) -> Option<i64> {
    v.as_i64()
        .or_else(|| v.as_u64().and_then(|u| i64::try_from(u).ok()))
        .or_else(|| v.as_str().and_then(|s| s.trim().parse::<i64>().ok()))
        .filter(|&id| id > 0)
}

fn non_placeholder_cover_url(raw: Option<&str>, dim: u32) -> Option<String> {
    let s = raw?.trim();
    if is_netease_placeholder_cover(s) {
        return None;
    }
    let upgraded = upgrade_https_cover(s, dim);
    if upgraded.is_empty() {
        None
    } else {
        Some(upgraded)
    }
}

fn track_numeric_id(tr: &AgentTrackInput) -> Option<i64> {
    strip_ne_id(&tr.id)
        .parse::<i64>()
        .ok()
        .filter(|&id| id > 0)
        .or_else(|| {
            tr.catalog_id
                .as_deref()
                .and_then(|s| strip_ne_id(s).parse::<i64>().ok())
                .filter(|&id| id > 0)
        })
}

fn format_play_count(n: u64) -> String {
    if n >= 100_000_000 {
        format!("{:.1}亿次播放", n as f64 / 100_000_000.0)
    } else if n >= 10_000 {
        format!("{:.1}万次播放", n as f64 / 10_000.0)
    } else if n > 0 {
        format!("{n}次播放")
    } else {
        "网易云精选".to_string()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NePlayAccess {
    Full,
    TrialOnly,
    Unavailable,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NeDownloadAccess {
    Downloadable,
    Restricted,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NetEaseTrackAccess {
    pub is_netease: bool,
    pub requires_vip: bool,
    pub is_paid_album: bool,
    pub play: NePlayAccess,
    pub download: NeDownloadAccess,
}

impl NetEaseTrackAccess {
    /// Short pill label displayed on track rows when notable (returns `None` for normal free tracks).
    pub fn row_badge_text(self) -> Option<&'static str> {
        if !self.is_netease {
            return None;
        }
        match (self.play, self.download, self.requires_vip, self.is_paid_album) {
            (NePlayAccess::Unavailable, _, _, _) => Some("无版权"),
            (NePlayAccess::TrialOnly, _, _, true) => Some("付费试听"),
            (NePlayAccess::TrialOnly, _, _, false) => Some("VIP 试听"),
            (NePlayAccess::Full, NeDownloadAccess::Restricted, true, true) => Some("付费·不可下"),
            (NePlayAccess::Full, NeDownloadAccess::Restricted, true, false) => Some("VIP·不可下"),
            (NePlayAccess::Full, NeDownloadAccess::Restricted, false, _) => Some("不可下载"),
            (NePlayAccess::Full, NeDownloadAccess::Downloadable, true, true) => Some("数字专辑"),
            (NePlayAccess::Full, NeDownloadAccess::Downloadable, true, false) => Some("VIP"),
            (NePlayAccess::Full, NeDownloadAccess::Downloadable, false, _) => None,
        }
    }

    /// Detailed Chinese status summary for context menus and user reminders.
    pub fn detail_summary(self) -> &'static str {
        if !self.is_netease {
            return "";
        }
        match (self.play, self.download, self.requires_vip, self.is_paid_album) {
            (NePlayAccess::Unavailable, _, _, _) => "网易云音源 · 暂无版权 / 不可播放 / 不可下载",
            (NePlayAccess::TrialOnly, _, _, true) => "网易云数字专辑 · 仅可试听片段 · 不可下载",
            (NePlayAccess::TrialOnly, _, _, false) => "网易云 VIP · 仅可试听片段 · 不可下载",
            (NePlayAccess::Full, NeDownloadAccess::Restricted, true, true) => {
                "网易云数字专辑 · 可完整播放 · 不可下载"
            }
            (NePlayAccess::Full, NeDownloadAccess::Restricted, true, false) => {
                "网易云 VIP · 可完整播放 · 不可下载"
            }
            (NePlayAccess::Full, NeDownloadAccess::Restricted, false, _) => {
                "网易云音源 · 可完整播放 · 不可下载"
            }
            (NePlayAccess::Full, NeDownloadAccess::Downloadable, true, true) => {
                "网易云数字专辑 · 可完整播放 · 可下载"
            }
            (NePlayAccess::Full, NeDownloadAccess::Downloadable, true, false) => {
                "网易云 VIP · 可完整播放 · 可下载"
            }
            (NePlayAccess::Full, NeDownloadAccess::Downloadable, false, _) => {
                "网易云音源 · 可完整播放 · 可下载"
            }
        }
    }
}

/// Inspects structured NetEase VIP / playback / download privilege traits embedded on a track.
pub fn inspect_ne_track_access(tr: &AgentTrackInput) -> NetEaseTrackAccess {
    let is_ne = tr.id.starts_with("ne:") || tr.kind.as_deref() == Some("ne-song");
    if !is_ne {
        return NetEaseTrackAccess {
            is_netease: false,
            requires_vip: false,
            is_paid_album: false,
            play: NePlayAccess::Full,
            download: NeDownloadAccess::Downloadable,
        };
    }
    let has = |tag: &str| tr.audio_traits.iter().any(|t| t == tag);
    let requires_vip = has("vip") || has("ne:paid-album");
    let is_paid_album = has("ne:paid-album");
    let play = if has("ne:play-none") {
        NePlayAccess::Unavailable
    } else if has("ne:play-trial") {
        NePlayAccess::TrialOnly
    } else {
        NePlayAccess::Full
    };
    let download = if has("ne:dl-none") || play != NePlayAccess::Full {
        NeDownloadAccess::Restricted
    } else {
        NeDownloadAccess::Downloadable
    };
    NetEaseTrackAccess {
        is_netease: true,
        requires_vip,
        is_paid_album,
        play,
        download,
    }
}

pub fn parse_ne_song(v: &Value, fallback_art: Option<&str>) -> Option<AgentTrackInput> {
    parse_ne_song_with_privilege(v, v.get("privilege"), fallback_art)
}

pub fn parse_ne_song_with_privilege(
    v: &Value,
    privilege_opt: Option<&Value>,
    fallback_art: Option<&str>,
) -> Option<AgentTrackInput> {
    let raw_id = v.get("id").and_then(extract_positive_i64)?;
    let name = v.get("name").and_then(Value::as_str)?.trim().to_string();
    if name.is_empty() {
        return None;
    }
    let artists_arr = v
        .get("ar")
        .or_else(|| v.get("artists"))
        .and_then(Value::as_array);
    let artist_name = artists_arr
        .map(|arr| {
            arr.iter()
                .filter_map(|a| a.get("name").and_then(Value::as_str))
                .collect::<Vec<_>>()
                .join(" / ")
        })
        .unwrap_or_default();

    let album_obj = v.get("al").or_else(|| v.get("album"));
    let album_name = album_obj
        .and_then(|a| a.get("name"))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();

    let artwork_url = album_obj
        .and_then(|a| non_placeholder_cover_url(a.get("picUrl").and_then(Value::as_str), 480))
        .or_else(|| {
            album_obj.and_then(|a| {
                non_placeholder_cover_url(a.get("blurPicUrl").and_then(Value::as_str), 480)
            })
        })
        .or_else(|| {
            album_obj
                .and_then(|a| a.get("pic_str").and_then(Value::as_str))
                .and_then(|pid| cover_url_from_pic_id(pid, 480))
        })
        .or_else(|| {
            album_obj
                .and_then(|a| a.get("pic"))
                .and_then(|p| {
                    p.as_u64()
                        .filter(|&n| n > 0)
                        .map(|n| n.to_string())
                        .or_else(|| p.as_i64().filter(|&n| n > 0).map(|n| n.to_string()))
                        .or_else(|| p.as_str().map(|s| s.to_string()))
                })
                .and_then(|pid| cover_url_from_pic_id(&pid, 480))
        })
        .or_else(|| non_placeholder_cover_url(v.get("picUrl").and_then(Value::as_str), 480))
        .or_else(|| non_placeholder_cover_url(fallback_art, 480));

    let dur_ms = v
        .get("dt")
        .or_else(|| v.get("duration"))
        .and_then(Value::as_f64)
        .unwrap_or(0.0);
    let duration_sec = if dur_ms > 1000.0 { dur_ms / 1000.0 } else { dur_ms };

    let mut audio_traits = Vec::new();
    if v.get("hr").is_some_and(|x| !x.is_null()) {
        audio_traits.push("hi-res-lossless".to_string());
    } else if v.get("sq").is_some_and(|x| !x.is_null()) {
        audio_traits.push("lossless".to_string());
    }

    let priv_v = privilege_opt.filter(|p| p.is_object());
    let fee = priv_v
        .and_then(|p| p.get("fee").and_then(Value::as_i64))
        .or_else(|| v.get("fee").and_then(Value::as_i64))
        .unwrap_or(0);
    let no_copyright = v.get("noCopyrightRcmd").is_some_and(|x| !x.is_null());

    if fee == 1 || fee == 4 {
        audio_traits.push("vip".to_string());
    }
    if fee == 4 {
        audio_traits.push("ne:paid-album".to_string());
    }

    let (play_tag, dl_tag) = if let Some(p) = priv_v {
        let st = p.get("st").and_then(Value::as_i64).unwrap_or(0);
        let pl = p.get("pl").and_then(Value::as_i64).unwrap_or(-1);
        let dl = p.get("dl").and_then(Value::as_i64).unwrap_or(-1);
        let payed = p.get("payed").and_then(Value::as_i64).unwrap_or(0);
        let has_trial_priv = p
            .get("freeTrialPrivilege")
            .and_then(Value::as_object)
            .is_some_and(|ft| {
                ft.get("resConsumable").and_then(Value::as_bool) != Some(true)
                    || ft.get("listenType").is_some_and(|x| !x.is_null())
            });

        if st < 0 || (no_copyright && pl <= 0) {
            ("ne:play-none", "ne:dl-none")
        } else if pl > 0 {
            let can_dl = if dl > 0 {
                true
            } else if dl == 0 {
                fee == 0 || fee == 8 || payed > 0
            } else {
                true
            };
            ("ne:play-full", if can_dl { "ne:dl-ok" } else { "ne:dl-none" })
        } else if pl == 0 {
            if (fee == 1 || fee == 4) && payed == 0 {
                if has_trial_priv || !no_copyright {
                    ("ne:play-trial", "ne:dl-none")
                } else {
                    ("ne:play-none", "ne:dl-none")
                }
            } else {
                ("ne:play-none", "ne:dl-none")
            }
        } else if fee == 1 || fee == 4 {
            ("ne:play-trial", "ne:dl-none")
        } else {
            ("ne:play-full", "ne:dl-ok")
        }
    } else if no_copyright {
        ("ne:play-none", "ne:dl-none")
    } else if fee == 1 || fee == 4 {
        ("ne:play-trial", "ne:dl-none")
    } else {
        ("ne:play-full", "ne:dl-ok")
    };

    audio_traits.push(play_tag.to_string());
    audio_traits.push(dl_tag.to_string());

    Some(AgentTrackInput {
        id: format!("ne:{raw_id}"),
        catalog_id: Some(raw_id.to_string()),
        kind: Some("ne-song".to_string()),
        name,
        artist_name,
        album_name,
        duration_sec,
        artwork_url,
        audio_traits,
    })
}

async fn ne_get_json(url: &str, cookie: Option<&str>) -> Result<Value, String> {
    let resp = NE_HTTP
        .get(url)
        .header("Referer", NE_REFERER)
        .header("Origin", "https://music.163.com")
        .header("Cookie", build_cookie_header(cookie))
        .send()
        .await
        .map_err(|e| format!("网易云请求失败: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("网易云接口 HTTP {}", resp.status().as_u16()));
    }
    resp.json::<Value>()
        .await
        .map_err(|e| format!("网易云 JSON 解析失败: {e}"))
}

async fn ne_post_form_json(
    url: &str,
    form: &[(&str, String)],
    cookie: Option<&str>,
) -> Result<Value, String> {
    let resp = NE_HTTP
        .post(url)
        .header("Referer", NE_REFERER)
        .header("Origin", "https://music.163.com")
        .header("Cookie", build_cookie_header(cookie))
        .form(form)
        .send()
        .await
        .map_err(|e| format!("网易云请求失败: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("网易云接口 HTTP {}", resp.status().as_u16()));
    }
    resp.json::<Value>()
        .await
        .map_err(|e| format!("网易云 JSON 解析失败: {e}"))
}

// ============================================================================
// Account & Native QR Code Login (Rendered in Direct2D!)
// ============================================================================

pub async fn start_qr_login() -> Result<NetEaseQrState, String> {
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let url = format!("https://music.163.com/api/login/qrcode/unikey?type=1&timestamp={ts}");
    let json = ne_get_json(&url, None).await?;
    let unikey = json
        .get("unikey")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "获取网易云登录二维码 Key 失败".to_string())?
        .to_string();
    let qr_url = format!("https://music.163.com/login?codekey={unikey}");
    let code = QrCode::new(qr_url.as_bytes()).map_err(|e| format!("生成二维码矩阵失败: {e}"))?;
    let w = code.width();
    let mut modules = Vec::with_capacity(w * w);
    for y in 0..w {
        for x in 0..w {
            modules.push(code[(x, y)] == QrColor::Dark);
        }
    }
    Ok(NetEaseQrState {
        unikey,
        qr_url,
        qr_width: w,
        qr_modules: modules,
        status_code: 801,
        status_text: "请使用网易云音乐 App 扫码登录".to_string(),
    })
}

pub async fn poll_qr_login(unikey: &str) -> Result<NetEaseQrPollResult, String> {
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let url = format!(
        "https://music.163.com/api/login/qrcode/client/login?key={unikey}&type=1&timestamp={ts}"
    );
    let resp = NE_HTTP
        .get(&url)
        .header("Referer", NE_REFERER)
        .header("Cookie", NE_BASE_COOKIE)
        .send()
        .await
        .map_err(|e| format!("轮询扫码状态失败: {e}"))?;

    // Extract MUSIC_U & __csrf cookies from Set-Cookie headers AND JSON `cookie` field on login success
    let mut raw_cookie_lines = Vec::new();
    for val in resp.headers().get_all(reqwest::header::SET_COOKIE) {
        if let Ok(s) = val.to_str() {
            raw_cookie_lines.push(s.to_string());
        }
    }
    let json = resp
        .json::<Value>()
        .await
        .map_err(|e| format!("解析扫码响应失败: {e}"))?;
    if let Some(jc) = json.get("cookie").and_then(Value::as_str) {
        if !jc.trim().is_empty() {
            raw_cookie_lines.push(jc.to_string());
        }
    }
    let code = json.get("code").and_then(Value::as_i64).unwrap_or(0);
    let msg = json
        .get("message")
        .and_then(Value::as_str)
        .unwrap_or(match code {
            800 => "二维码已过期，请点击刷新",
            801 => "等待网易云 App 扫码...",
            802 => "已扫码，请在手机端确认登录",
            803 => "登录成功！正在同步个人歌单...",
            _ => "等待扫码响应...",
        })
        .to_string();

    let normalized_cookie = normalize_netease_cookie(&raw_cookie_lines.join("\n"));
    let cookie = if code == 803 && has_music_u_cookie(&normalized_cookie) {
        Some(normalized_cookie)
    } else {
        None
    };

    Ok(NetEaseQrPollResult {
        code,
        message: msg,
        cookie,
    })
}

pub fn parse_vip_info_json(vip_json: &Value, fallback_vip_type: i64) -> (bool, i64, String) {
    let data = vip_json.get("data").unwrap_or(vip_json);
    let red_lvl = data
        .get("redVipLevel")
        .and_then(Value::as_i64)
        .unwrap_or(0)
        .max(0);
    let redplus_rights = data
        .pointer("/redplus/rights")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let assoc_rights = data
        .pointer("/associator/rights")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let pkg_rights = data
        .pointer("/musicPackage/rights")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let assoc_code = data
        .pointer("/associator/vipCode")
        .and_then(Value::as_i64)
        .unwrap_or(0);
    let is_vip = redplus_rights || assoc_rights || pkg_rights || fallback_vip_type >= 11;

    let base_name = if redplus_rights {
        "黑胶 SVIP"
    } else if assoc_rights || fallback_vip_type >= 11 || assoc_code >= 100 {
        "黑胶 VIP"
    } else if pkg_rights || fallback_vip_type > 0 {
        "音乐包"
    } else {
        "普通用户"
    };
    let label = if red_lvl > 0 && is_vip {
        format!("{base_name} Lv.{red_lvl}")
    } else if red_lvl > 0 {
        format!("{base_name} (CVIP Lv.{red_lvl})")
    } else {
        base_name.to_string()
    };
    (is_vip, red_lvl, label)
}

pub async fn verify_account(cookie: &str) -> Result<NetEaseAccountInfo, String> {
    let norm = normalize_netease_cookie(cookie);
    if !has_music_u_cookie(&norm) {
        return Ok(NetEaseAccountInfo {
            logged_in: false,
            message: "未登录网易云账号（游客模式仍可浏览全部榜单并试听免费曲目）".to_string(),
            ..Default::default()
        });
    }
    let (acct_res, vip_res) = tokio::join!(
        ne_get_json("https://music.163.com/api/nuser/account/get", Some(&norm)),
        ne_get_json(
            "https://music.163.com/api/music-vip-membership/front/vip/info",
            Some(&norm)
        ),
    );
    let mut json = match acct_res {
        Ok(v) if v.get("profile").is_some_and(Value::is_object) => v,
        _ => match crate::listen_together::fetch_account_eapi(&norm).await {
            Ok(ev) => ev,
            Err(e) => return Err(e),
        },
    };
    let code = json.get("code").and_then(Value::as_i64).unwrap_or(200);
    if code != 200 && code != 301 {
        // Retry once via EAPI if direct GET hit transient risk-control (-460 / 5xx)
        if let Ok(ev) = crate::listen_together::fetch_account_eapi(&norm).await {
            json = ev;
        } else {
            return Err(format!("网易云账号状态校验暂时受限 (code {code})"));
        }
    }
    let final_code = json.get("code").and_then(Value::as_i64).unwrap_or(200);
    if final_code != 200 && final_code != 301 {
        return Err(format!("网易云账号状态校验暂时受限 (code {final_code})"));
    }

    let profile = json.get("profile").filter(|v| v.is_object());
    let account = json.get("account").filter(|v| v.is_object());
    let is_anon = account
        .and_then(|a| a.get("anonimousUser"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let uid = profile
        .and_then(|p| p.get("userId").and_then(Value::as_u64))
        .or_else(|| {
            if !is_anon {
                account.and_then(|a| a.get("id").and_then(Value::as_u64))
            } else {
                None
            }
        })
        .unwrap_or(0);

    if uid > 0 {
        let nickname = profile
            .and_then(|p| p.get("nickname").and_then(Value::as_str))
            .or_else(|| account.and_then(|a| a.get("userName").and_then(Value::as_str)))
            .unwrap_or("网易云用户")
            .to_string();
        let vip_type = profile
            .and_then(|p| p.get("vipType").and_then(Value::as_i64))
            .or_else(|| account.and_then(|a| a.get("vipType").and_then(Value::as_i64)))
            .unwrap_or(0);
        let mut vip_json = vip_res.unwrap_or(Value::Null);
        if vip_json.get("data").filter(|v| v.is_object()).is_none() {
            if let Ok(eapi_vip) = crate::listen_together::fetch_vip_info_eapi(uid, &norm).await {
                vip_json = eapi_vip;
            }
        }
        let (is_vip, vip_level, vip_label) = parse_vip_info_json(&vip_json, vip_type);
        Ok(NetEaseAccountInfo {
            logged_in: true,
            uid,
            nickname: nickname.clone(),
            vip_type,
            vip_level,
            vip_label: vip_label.clone(),
            is_vip,
            message: format!("已登录：{nickname} · {vip_label} (UID {uid})"),
        })
    } else {
        Ok(NetEaseAccountInfo {
            logged_in: false,
            message: "Cookie 已过期或无效，请重新扫码登录或粘贴最新 MUSIC_U".to_string(),
            ..Default::default()
        })
    }
}

// ============================================================================
// Home / Discover / Radio / Search / Library / Details
// ============================================================================

pub async fn fetch_home_and_browse(cookie: Option<&str>) -> Result<NetEaseHomeBundle, String> {
    let has_login = cookie.is_some_and(|c| c.contains("MUSIC_U="));

    let (pers_res, top_res, newsong_res, newalb_res, hotpl_res, hotchart_res) = tokio::join!(
        ne_post_form_json("https://music.163.com/api/personalized/playlist?limit=12", &[], cookie),
        ne_get_json("https://music.163.com/api/toplist", cookie),
        ne_post_form_json("https://music.163.com/api/personalized/newsong?limit=16", &[], cookie),
        ne_get_json("https://music.163.com/api/album/new?limit=12&offset=0", cookie),
        ne_get_json("https://music.163.com/api/playlist/list?cat=%E5%85%A8%E9%83%A8&order=hot&limit=12&offset=0", cookie),
        ne_get_json("https://music.163.com/api/v6/playlist/detail?id=3778678&n=16", cookie),
    );

    let mut home_shelves = Vec::new();
    let mut browse_shelves = Vec::new();
    let mut playlists = Vec::new();
    let mut albums = Vec::new();
    let mut songs = Vec::new();

    // 1. Top Picks Shelf (Personal Daily Recommendation + Personalized Playlists)
    let mut top_pick_items = Vec::new();
    if has_login {
        top_pick_items.push(EditorialItem {
            id: "daily".to_string(),
            kind: "ne-daily".to_string(),
            play_kind: "ne-daily".to_string(),
            title: "每日歌曲推荐".to_string(),
            subtitle: "根据你的网易云听歌口味定制".to_string(),
            badge: "每日推荐".to_string(),
            artwork_url: "https://p1.music.126.net/6y-UleORITEDbvrOLV0Q8A==/5639395138885805.jpg?param=480y480".to_string(),
            motion_video_url: None,
            motion_tall_video_url: None,
            storefront: "ne".to_string(),
        });
    }
    if let Ok(j) = pers_res {
        if let Some(arr) = j.get("result").and_then(Value::as_array) {
            for item in arr.iter().take(12) {
                let Some(id) = item.get("id").and_then(Value::as_i64) else { continue };
                let title = item.get("name").and_then(Value::as_str).unwrap_or_default().to_string();
                let pic = item.get("picUrl").and_then(Value::as_str).unwrap_or_default();
                let art = upgrade_https_cover(pic, 480);
                let pc = item.get("playCount").and_then(Value::as_f64).unwrap_or(0.0) as u64;
                let cw = item
                    .get("copywriter")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .map(|s| s.to_string())
                    .unwrap_or_else(|| format_play_count(pc));
                top_pick_items.push(EditorialItem {
                    id: id.to_string(),
                    kind: "ne-playlist".to_string(),
                    play_kind: "ne-playlist".to_string(),
                    title: title.clone(),
                    subtitle: cw.clone(),
                    badge: "推荐歌单".to_string(),
                    artwork_url: art.clone(),
                    motion_video_url: None,
                    motion_tall_video_url: None,
                    storefront: "ne".to_string(),
                });
                playlists.push(NetEaseCard {
                    id: id.to_string(),
                    kind: "ne-playlist".to_string(),
                    title,
                    subtitle: cw,
                    description: String::new(),
                    artwork_url: if art.is_empty() { None } else { Some(art) },
                    badge: Some("歌单".to_string()),
                    track_input: None,
                });
            }
        }
    }
    if !top_pick_items.is_empty() {
        home_shelves.push(EditorialShelf {
            title: "为你推荐 · 网易云精选".to_string(),
            subtitle: "热门精选歌单与个性化推荐".to_string(),
            kind: EditorialShelfKind::HomeTopPicks,
            items: top_pick_items,
        });
    }

    // 2. Official Toplists Shelf
    if let Ok(j) = top_res {
        if let Some(arr) = j.get("list").and_then(Value::as_array) {
            let mut chart_items = Vec::new();
            for item in arr.iter().take(12) {
                let Some(id) = item.get("id").and_then(Value::as_i64) else { continue };
                let title = item.get("name").and_then(Value::as_str).unwrap_or_default().to_string();
                let sub = item
                    .get("updateFrequency")
                    .and_then(Value::as_str)
                    .unwrap_or("官方榜单")
                    .to_string();
                let art = upgrade_https_cover(
                    item.get("coverImgUrl").and_then(Value::as_str).unwrap_or_default(),
                    480,
                );
                chart_items.push(EditorialItem {
                    id: id.to_string(),
                    kind: "ne-playlist".to_string(),
                    play_kind: "ne-playlist".to_string(),
                    title,
                    subtitle: sub,
                    badge: "官方榜".to_string(),
                    artwork_url: art,
                    motion_video_url: None,
                    motion_tall_video_url: None,
                    storefront: "ne".to_string(),
                });
            }
            if !chart_items.is_empty() {
                home_shelves.push(EditorialShelf {
                    title: "官方排行榜".to_string(),
                    subtitle: "飙升榜 · 新歌榜 · 热歌榜 · 原创榜".to_string(),
                    kind: EditorialShelfKind::SquareShelf,
                    items: chart_items,
                });
            }
        }
    }

    // 3. Recommended New Songs
    if let Ok(j) = newsong_res {
        if let Some(arr) = j.get("result").and_then(Value::as_array) {
            let mut tr_items = Vec::new();
            for item in arr.iter().take(12) {
                let Some(song_v) = item.get("song") else { continue };
                let fallback = item
                    .get("picUrl")
                    .and_then(Value::as_str)
                    .map(|u| upgrade_https_cover(u, 480));
                if let Some(tr) = parse_ne_song(song_v, fallback.as_deref()) {
                    tr_items.push(EditorialItem {
                        id: tr.id.clone(),
                        kind: "ne-song".to_string(),
                        play_kind: "ne-song".to_string(),
                        title: tr.name.clone(),
                        subtitle: tr.artist_name.clone(),
                        badge: "新歌".to_string(),
                        artwork_url: tr.artwork_url.clone().unwrap_or_default(),
                        motion_video_url: None,
                        motion_tall_video_url: None,
                        storefront: "ne".to_string(),
                    });
                    songs.push(tr);
                }
            }
            if !tr_items.is_empty() {
                home_shelves.push(EditorialShelf {
                    title: "推荐新音乐".to_string(),
                    subtitle: "最新上线单曲 · 点击即播".to_string(),
                    kind: EditorialShelfKind::TrackGrid,
                    items: tr_items,
                });
            }
        }
    }

    // Fallback hot songs from 热歌榜 if newsong empty
    if songs.is_empty() {
        if let Ok(j) = hotchart_res {
            if let Some(arr) = j.pointer("/playlist/tracks").and_then(Value::as_array) {
                for v in arr.iter().take(16) {
                    if let Some(tr) = parse_ne_song(v, None) {
                        songs.push(tr);
                    }
                }
            }
        }
    }

    // 4. New Albums (Browse Hero + Home fallback albums)
    if let Ok(j) = newalb_res {
        if let Some(arr) = j.get("albums").and_then(Value::as_array) {
            let mut alb_items = Vec::new();
            for item in arr.iter().take(12) {
                let Some(id) = item.get("id").and_then(Value::as_i64) else { continue };
                let title = item.get("name").and_then(Value::as_str).unwrap_or_default().to_string();
                let artist = item
                    .pointer("/artist/name")
                    .and_then(Value::as_str)
                    .unwrap_or("新碟首发")
                    .to_string();
                let art = upgrade_https_cover(
                    item.get("picUrl")
                        .or_else(|| item.get("blurPicUrl"))
                        .and_then(Value::as_str)
                        .unwrap_or_default(),
                    480,
                );
                alb_items.push(EditorialItem {
                    id: id.to_string(),
                    kind: "ne-album".to_string(),
                    play_kind: "ne-album".to_string(),
                    title: title.clone(),
                    subtitle: artist.clone(),
                    badge: "新碟".to_string(),
                    artwork_url: art.clone(),
                    motion_video_url: None,
                    motion_tall_video_url: None,
                    storefront: "ne".to_string(),
                });
                albums.push(NetEaseCard {
                    id: id.to_string(),
                    kind: "ne-album".to_string(),
                    title,
                    subtitle: artist,
                    description: String::new(),
                    artwork_url: if art.is_empty() { None } else { Some(art) },
                    badge: Some("新碟".to_string()),
                    track_input: None,
                });
            }
            if !alb_items.is_empty() {
                browse_shelves.push(EditorialShelf {
                    title: "新碟上架".to_string(),
                    subtitle: "网易云最新发行专辑".to_string(),
                    kind: EditorialShelfKind::NewFeatureHero,
                    items: alb_items.clone(),
                });
                home_shelves.push(EditorialShelf {
                    title: "新碟首发".to_string(),
                    subtitle: String::new(),
                    kind: EditorialShelfKind::SquareShelf,
                    items: alb_items,
                });
            }
        }
    }

    // 5. Hot Community Playlists (Browse Shelf 2)
    if let Ok(j) = hotpl_res {
        if let Some(arr) = j.get("playlists").and_then(Value::as_array) {
            let mut pl_items = Vec::new();
            for item in arr.iter().take(12) {
                let Some(id) = item.get("id").and_then(Value::as_i64) else { continue };
                let title = item.get("name").and_then(Value::as_str).unwrap_or_default().to_string();
                let creator = item
                    .pointer("/creator/nickname")
                    .and_then(Value::as_str)
                    .unwrap_or("网友精选")
                    .to_string();
                let art = upgrade_https_cover(
                    item.get("coverImgUrl").and_then(Value::as_str).unwrap_or_default(),
                    480,
                );
                pl_items.push(EditorialItem {
                    id: id.to_string(),
                    kind: "ne-playlist".to_string(),
                    play_kind: "ne-playlist".to_string(),
                    title,
                    subtitle: format!("by {creator}"),
                    badge: "热歌单".to_string(),
                    artwork_url: art,
                    motion_video_url: None,
                    motion_tall_video_url: None,
                    storefront: "ne".to_string(),
                });
            }
            if !pl_items.is_empty() {
                browse_shelves.push(EditorialShelf {
                    title: "网友精选碟 · 歌单广场".to_string(),
                    subtitle: "按热度实时更新".to_string(),
                    kind: EditorialShelfKind::SquareShelf,
                    items: pl_items,
                });
            }
        }
    }

    Ok(NetEaseHomeBundle {
        shelves: home_shelves,
        browse_shelves,
        playlists,
        albums,
        songs,
    })
}

pub async fn fetch_radio_shelves(cookie: Option<&str>) -> Result<(Vec<EditorialShelf>, Vec<NetEaseCard>), String> {
    let mut shelves = Vec::new();
    let mut cards = Vec::new();

    // Fixed personal FM & curated NetEase station channels (all directly playable!)
    let stations = [
        ("fm", "私人 FM", "实时随机推送符合口味的单曲流", "https://p2.music.126.net/6y-UleORITEDbvrOLV0Q8A==/5639395138885805.jpg?param=480y480"),
        ("19723756", "云音乐飙升电台", "全网实时飙升热曲连播", "https://p2.music.126.net/pcYHpMkdC69VVvWiynNklA==/109951166952713766.jpg?param=480y480"),
        ("3778678", "热歌连播电台", "网易云热门单曲不间断", "https://p1.music.126.net/ZyUjc7K_GDpD8MO1-GQkmA==/109951166952706664.jpg?param=480y480"),
        ("2884035", "独立原创电台", "发掘宝藏独立音乐人作品", "https://p1.music.126.net/iFZ_nw2V86IFk90dc50kdQ==/109951166961388699.jpg?param=480y480"),
        ("3779629", "新歌速递电台", "第一时间听见华语与全球新声", "https://p2.music.126.net/wVmyNS6b_0Nn-y6AX8UbpQ==/109951166952686384.jpg?param=480y480"),
    ];
    let mut st_items = Vec::new();
    for (id, title, sub, art) in stations {
        st_items.push(EditorialItem {
            id: id.to_string(),
            kind: "ne-station".to_string(),
            play_kind: "ne-station".to_string(),
            title: title.to_string(),
            subtitle: sub.to_string(),
            badge: "电台".to_string(),
            artwork_url: art.to_string(),
            motion_video_url: None,
            motion_tall_video_url: None,
            storefront: "ne".to_string(),
        });
        cards.push(NetEaseCard {
            id: id.to_string(),
            kind: "ne-station".to_string(),
            title: title.to_string(),
            subtitle: sub.to_string(),
            description: String::new(),
            artwork_url: Some(art.to_string()),
            badge: Some("电台".to_string()),
            track_input: None,
        });
    }
    shelves.push(EditorialShelf {
        title: "私人 FM 与主题电台".to_string(),
        subtitle: "点击立即播放连续电台曲目流".to_string(),
        kind: EditorialShelfKind::RadioStationRow,
        items: st_items,
    });

    if let Ok(j) = ne_get_json("https://music.163.com/api/personalized/djprogram", cookie).await {
        if let Some(arr) = j.get("result").and_then(Value::as_array) {
            let mut dj_items = Vec::new();
            for item in arr.iter().take(10) {
                let main_song = item.pointer("/program/mainSong");
                let Some(song_id) = main_song.and_then(|s| s.get("id")).and_then(Value::as_i64) else {
                    continue;
                };
                let title = item.get("name").and_then(Value::as_str).unwrap_or_default().to_string();
                let sub = item
                    .pointer("/program/radio/name")
                    .and_then(Value::as_str)
                    .or_else(|| item.get("copywriter").and_then(Value::as_str))
                    .unwrap_or("播客电台")
                    .to_string();
                let art = upgrade_https_cover(
                    item.get("picUrl").and_then(Value::as_str).unwrap_or_default(),
                    480,
                );
                dj_items.push(EditorialItem {
                    id: format!("ne:{song_id}"),
                    kind: "ne-song".to_string(),
                    play_kind: "ne-song".to_string(),
                    title,
                    subtitle: sub,
                    badge: "播客".to_string(),
                    artwork_url: art,
                    motion_video_url: None,
                    motion_tall_video_url: None,
                    storefront: "ne".to_string(),
                });
            }
            if !dj_items.is_empty() {
                shelves.push(EditorialShelf {
                    title: "推荐播客节目".to_string(),
                    subtitle: "网易云精选声音电台".to_string(),
                    kind: EditorialShelfKind::SquareShelf,
                    items: dj_items,
                });
            }
        }
    }

    Ok((shelves, cards))
}

/// Parses tracks from a single `/api/v1/radio/get` JSON payload.
pub fn parse_personal_fm_response(json: &Value) -> Vec<AgentTrackInput> {
    json.get("data")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|v| parse_ne_song_with_privilege(v, v.get("privilege"), None))
                .collect()
        })
        .unwrap_or_default()
}

/// Filters and appends fresh tracks from one FM batch into `out`, skipping any track whose
/// canonical ID is already in `seen_ids` (supporting both `"ne:123"` and `"123"`),
/// returning how many new unique tracks were added.
pub fn merge_fresh_fm_tracks(
    incoming: Vec<AgentTrackInput>,
    seen_ids: &mut HashSet<String>,
    out: &mut Vec<AgentTrackInput>,
) -> usize {
    let mut added = 0usize;
    for tr in incoming {
        let key = strip_ne_id(&tr.id);
        if key.is_empty() {
            continue;
        }
        if seen_ids.insert(key) {
            out.push(tr);
            added += 1;
        }
    }
    added
}

/// Builds a canonical exclusion set from mixed `"ne:123"` / `"123"` IDs.
fn build_fm_seen_set(exclude_ids: &[String], extra_cap: usize) -> HashSet<String> {
    let mut seen = HashSet::with_capacity(exclude_ids.len().saturating_add(extra_cap));
    for raw in exclude_ids {
        let key = strip_ne_id(raw);
        if !key.is_empty() {
            seen.insert(key);
        }
    }
    seen
}

/// Fetches a deduplicated batch of NetEase Personal FM tracks (`/api/v1/radio/get`),
/// calling the endpoint multiple times (with short ~80ms spacing so NetEase rotates recommendations)
/// until `target_count` fresh tracks (not in `exclude_ids`) are gathered or max rounds (5) reached.
pub async fn fetch_personal_fm_batch(
    cookie: Option<&str>,
    exclude_ids: &[String],
    target_count: usize,
) -> Result<Vec<AgentTrackInput>, String> {
    if target_count == 0 {
        return Ok(Vec::new());
    }
    const MAX_ROUNDS: usize = 5;
    let target = target_count.min(30);

    let norm_cookie = cookie
        .map(normalize_netease_cookie)
        .filter(|s| !s.is_empty());
    let eff_cookie = norm_cookie
        .as_deref()
        .or_else(|| cookie.map(str::trim).filter(|s| !s.is_empty()));

    let mut seen_ids = build_fm_seen_set(exclude_ids, target);
    let mut out = Vec::with_capacity(target);
    let mut last_err: Option<String> = None;
    let mut consecutive_errs = 0usize;

    for round in 0..MAX_ROUNDS {
        if round > 0 {
            tokio::time::sleep(Duration::from_millis(80)).await;
        }
        let ts = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0);
        let url = format!("https://music.163.com/api/v1/radio/get?timestamp={ts}&r={round}");
        match ne_get_json(&url, eff_cookie).await {
            Ok(j) => {
                consecutive_errs = 0;
                let batch = parse_personal_fm_response(&j);
                if batch.is_empty() {
                    let code = j.get("code").and_then(Value::as_i64).unwrap_or(200);
                    if code == 301 {
                        last_err = Some("请先登录网易云音乐账号以获取私人 FM 推荐".to_string());
                    } else if code != 200 {
                        last_err = Some(format!("网易云私人 FM 接口返回异常 (code {code})"));
                    }
                } else {
                    merge_fresh_fm_tracks(batch, &mut seen_ids, &mut out);
                }
                if out.len() >= target {
                    break;
                }
            }
            Err(e) => {
                if last_err.is_none() {
                    last_err = Some(e);
                }
                consecutive_errs += 1;
                if out.is_empty() && consecutive_errs >= 2 {
                    break;
                }
            }
        }
    }

    if out.is_empty() {
        if let Some(err) = last_err {
            return Err(err);
        }
        return Ok(Vec::new());
    }

    Ok(enrich_tracks_missing_artwork(out, eff_cookie).await)
}

pub async fn fetch_station_tracks(station_id: &str, cookie: Option<&str>) -> Result<Vec<AgentTrackInput>, String> {
    if station_id == "fm" {
        let tracks = fetch_personal_fm_batch(cookie, &[], 9).await?;
        if !tracks.is_empty() {
            return Ok(tracks);
        }
        return Err("未能获取网易云私人 FM 曲目，请稍后重试".to_string());
    }
    // Numeric playlist-backed radio channel (e.g. 19723756 / 3778678)
    let det = fetch_container_detail("ne-playlist", station_id, "网易云电台", cookie).await?;
    Ok(det.tracks)
}

/// Returns `true` if a NetEase playlist represents the user's "我喜欢的音乐" (Liked Songs).
/// NetEase marks the user's liked playlist with `specialType == 5`.
/// When `special_type` is `None`, falls back to matching standard NetEase liked-playlist titles.
pub fn is_liked_music_playlist(title: &str, special_type: Option<i64>) -> bool {
    if let Some(st) = special_type {
        return st == 5;
    }
    let t = title.trim();
    if t.is_empty() || t.contains("不喜欢") || t.contains("不喜歡") {
        return false;
    }
    if t == "我喜欢的音乐"
        || t == "我喜歡的音樂"
        || t.ends_with("喜欢的音乐")
        || t.ends_with("喜歡的音樂")
        || t == "お気に入りの音楽"
        || t == "좋아요 표시한 음악"
    {
        return true;
    }
    let low = t.to_ascii_lowercase();
    low == "my favorite music" || low == "liked songs" || low == "favorite songs"
}

fn extract_cookie_kv_value(cookie: &str, key: &str) -> String {
    let prefix = format!("{key}=");
    for seg in cookie.split(';') {
        let t = seg.trim();
        if let Some(v) = t.strip_prefix(&prefix) {
            return v.trim().to_string();
        }
    }
    String::new()
}

fn parse_heartbeat_response_with_meta(
    json: &Value,
) -> Result<(Vec<AgentTrackInput>, Vec<i64>, HashSet<i64>), String> {
    let code = json.get("code").and_then(Value::as_i64).unwrap_or(200);
    if code == 301 {
        return Err("请先登录网易云音乐账号后再开启心动模式".to_string());
    }
    let arr_opt = json
        .get("data")
        .and_then(Value::as_array)
        .or_else(|| json.pointer("/data/list").and_then(Value::as_array));

    let Some(arr) = arr_opt else {
        if code != 200 {
            let msg = json
                .get("message")
                .or_else(|| json.get("msg"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("网易云心动模式接口返回异常");
            return Err(format!("开启心动模式失败 (code {code}): {msg}"));
        }
        return Ok((Vec::new(), Vec::new(), HashSet::new()));
    };

    if arr.is_empty() && code != 200 {
        let msg = json
            .get("message")
            .or_else(|| json.get("msg"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("网易云心动模式接口返回异常");
        return Err(format!("开启心动模式失败 (code {code}): {msg}"));
    }

    let mut seen_ids = HashSet::with_capacity(arr.len());
    let mut tracks = Vec::with_capacity(arr.len());
    let mut need_enrich_ids = Vec::new();
    let mut missing_priv_ids = HashSet::new();

    for item in arr {
        let song_v = if let Some(si) = item.get("songInfo") {
            if si.is_object() {
                si
            } else if item.get("name").is_some() {
                item
            } else {
                continue;
            }
        } else {
            item
        };
        let priv_v = song_v
            .get("privilege")
            .filter(|p| p.is_object())
            .or_else(|| item.get("privilege").filter(|p| p.is_object()));

        let Some(tr) = parse_ne_song_with_privilege(song_v, priv_v, None) else {
            continue;
        };
        let key = strip_ne_id(&tr.id);
        if key.is_empty() || !seen_ids.insert(key) {
            continue;
        }
        let lacking_priv = priv_v.is_none();
        let lacking_art = tr.artwork_url.is_none();
        if lacking_priv || lacking_art {
            if let Some(num_id) = track_numeric_id(&tr) {
                need_enrich_ids.push(num_id);
                if lacking_priv {
                    missing_priv_ids.insert(num_id);
                }
            }
        }
        tracks.push(tr);
    }

    Ok((tracks, need_enrich_ids, missing_priv_ids))
}

/// Parses a `/api/playmode/intelligence/list` JSON response into deduplicated tracks,
/// supporting both wrapped `data[].songInfo` entries and direct song objects.
pub fn parse_heartbeat_tracks_json(json: &Value) -> Result<Vec<AgentTrackInput>, String> {
    parse_heartbeat_response_with_meta(json).map(|(tracks, _, _)| tracks)
}

async fn enrich_heartbeat_tracks(
    tracks: Vec<AgentTrackInput>,
    need_enrich_ids: &[i64],
    missing_priv_ids: &HashSet<i64>,
    cookie: Option<&str>,
) -> Vec<AgentTrackInput> {
    if need_enrich_ids.is_empty() {
        return tracks;
    }
    let Ok(fetched) = fetch_songs_detail_batch(need_enrich_ids, cookie).await else {
        return tracks;
    };
    let mut by_id: HashMap<i64, AgentTrackInput> = HashMap::with_capacity(fetched.len());
    for tr in fetched {
        if let Some(id) = track_numeric_id(&tr) {
            by_id.insert(id, tr);
        }
    }
    tracks
        .into_iter()
        .map(|mut tr| {
            if let Some(id) = track_numeric_id(&tr) {
                if let Some(rich) = by_id.get(&id) {
                    if tr.artwork_url.is_none() && rich.artwork_url.is_some() {
                        tr.artwork_url = rich.artwork_url.clone();
                    }
                    if missing_priv_ids.contains(&id) && !rich.audio_traits.is_empty() {
                        tr.audio_traits = rich.audio_traits.clone();
                    }
                    if tr.artist_name.trim().is_empty() && !rich.artist_name.trim().is_empty() {
                        tr.artist_name = rich.artist_name.clone();
                    }
                    if tr.album_name.trim().is_empty() && !rich.album_name.trim().is_empty() {
                        tr.album_name = rich.album_name.clone();
                    }
                    if tr.duration_sec <= 0.5 && rich.duration_sec > 0.5 {
                        tr.duration_sec = rich.duration_sec;
                    }
                }
            }
            tr
        })
        .collect()
}

async fn fetch_heartbeat_eapi_fallback(
    clean_sid: &str,
    clean_pid: &str,
    clean_start: &str,
    norm_cookie: &str,
) -> Result<Value, String> {
    let music_u = extract_cookie_kv_value(norm_cookie, "MUSIC_U");
    let csrf = extract_cookie_kv_value(norm_cookie, "__csrf");
    let now_ms = crate::listen_together::now_unix_ms();
    let req_id = format!("{}_{:04}", now_ms, now_ms % 10_000);
    let body = serde_json::json!({
        "songId": clean_sid,
        "type": "fromPlayOne",
        "playlistId": clean_pid,
        "startMusicId": clean_start,
        "count": 1,
        "header": {
            "osver": "Microsoft-Windows-10-Professional-build-22631-64bit",
            "deviceId": "amlight-win-desktop",
            "os": "pc",
            "appver": "3.0.18.203152",
            "versioncode": "140",
            "mobilename": "",
            "buildver": (now_ms / 1000).to_string(),
            "resolution": "1920x1080",
            "__csrf": csrf,
            "channel": "netease",
            "requestId": req_id,
            "MUSIC_U": music_u,
        }
    });
    let payload_str =
        serde_json::to_string(&body).map_err(|e| format!("序列化心动模式请求失败: {e}"))?;
    let params_hex =
        crate::listen_together::eapi_encrypt_params("/api/playmode/intelligence/list", &payload_str);

    let mut last_err = String::from("网易云心动模式 EAPI 请求失败");
    for endpoint in [
        "https://interfacepc.music.163.com/eapi/playmode/intelligence/list",
        "https://interface.music.163.com/eapi/playmode/intelligence/list",
    ] {
        match ne_post_form_json(endpoint, &[("params", params_hex.clone())], Some(norm_cookie))
            .await
        {
            Ok(v) => return Ok(v),
            Err(e) => last_err = e,
        }
    }
    Err(last_err)
}

/// Fetches NetEase Heartbeat / Intelligence Mode tracks (`/api/playmode/intelligence/list`).
/// Requires logged-in NetEase cookie + liked playlist ID (`pid`) + seed song ID (`song_id`, raw numeric or `ne:...`).
pub async fn fetch_heartbeat_tracks(
    song_id: &str,
    playlist_id: &str,
    start_song_id: Option<&str>,
    cookie: &str,
) -> Result<Vec<AgentTrackInput>, String> {
    let norm_cookie = normalize_netease_cookie(cookie);
    if !has_music_u_cookie(&norm_cookie) {
        return Err("请先登录网易云音乐账号后再开启心动模式".to_string());
    }

    let clean_sid = strip_ne_id(song_id);
    let clean_pid = strip_ne_id(playlist_id);
    if clean_pid.is_empty() || !clean_pid.chars().all(|c| c.is_ascii_digit()) {
        return Err("未找到有效的「我喜欢的音乐」歌单 ID".to_string());
    }
    if clean_sid.is_empty() || !clean_sid.chars().all(|c| c.is_ascii_digit()) {
        return Err("「我喜欢的音乐」歌单中暂无可用于开启心动模式的歌曲".to_string());
    }
    let clean_start = start_song_id
        .map(strip_ne_id)
        .filter(|s| !s.is_empty() && s.chars().all(|c| c.is_ascii_digit()))
        .unwrap_or_else(|| clean_sid.clone());

    let mut last_err: Option<String> = None;

    // 1. Primary: POST form to `/api/playmode/intelligence/list`
    let form = [
        ("songId", clean_sid.clone()),
        ("type", "fromPlayOne".to_string()),
        ("playlistId", clean_pid.clone()),
        ("startMusicId", clean_start.clone()),
        ("count", "1".to_string()),
    ];
    match ne_post_form_json(
        "https://music.163.com/api/playmode/intelligence/list",
        &form,
        Some(&norm_cookie),
    )
    .await
    {
        Ok(json) => match parse_heartbeat_response_with_meta(&json) {
            Ok((tracks, enrich_ids, missing_priv)) if !tracks.is_empty() => {
                return Ok(
                    enrich_heartbeat_tracks(tracks, &enrich_ids, &missing_priv, Some(&norm_cookie))
                        .await,
                );
            }
            Ok(_) => {}
            Err(e) => {
                if json.get("code").and_then(Value::as_i64) == Some(301) {
                    return Err(e);
                }
                last_err = Some(e);
            }
        },
        Err(e) => {
            last_err = Some(e);
        }
    }

    // 2. Fallback: GET `/api/playmode/intelligence/list` with `id`/`pid`/`sid` query params
    let query_url = format!(
        "https://music.163.com/api/playmode/intelligence/list?id={clean_sid}&pid={clean_pid}&sid={clean_start}&songId={clean_sid}&playlistId={clean_pid}&startMusicId={clean_start}&type=fromPlayOne&count=1"
    );
    match ne_get_json(&query_url, Some(&norm_cookie)).await {
        Ok(json) => match parse_heartbeat_response_with_meta(&json) {
            Ok((tracks, enrich_ids, missing_priv)) if !tracks.is_empty() => {
                return Ok(
                    enrich_heartbeat_tracks(tracks, &enrich_ids, &missing_priv, Some(&norm_cookie))
                        .await,
                );
            }
            Ok(_) => {}
            Err(e) => {
                if json.get("code").and_then(Value::as_i64) == Some(301) {
                    return Err(e);
                }
                if last_err.is_none() {
                    last_err = Some(e);
                }
            }
        },
        Err(e) => {
            if last_err.is_none() {
                last_err = Some(e);
            }
        }
    }

    // 3. Fallback: PC EAPI `/eapi/playmode/intelligence/list`
    match fetch_heartbeat_eapi_fallback(&clean_sid, &clean_pid, &clean_start, &norm_cookie).await {
        Ok(json) => match parse_heartbeat_response_with_meta(&json) {
            Ok((tracks, enrich_ids, missing_priv)) if !tracks.is_empty() => {
                return Ok(
                    enrich_heartbeat_tracks(tracks, &enrich_ids, &missing_priv, Some(&norm_cookie))
                        .await,
                );
            }
            Ok(_) => {}
            Err(e) => {
                if json.get("code").and_then(Value::as_i64) == Some(301) {
                    return Err(e);
                }
                if last_err.is_none() {
                    last_err = Some(e);
                }
            }
        },
        Err(e) => {
            if last_err.is_none() {
                last_err = Some(e);
            }
        }
    }

    Err(last_err.unwrap_or_else(|| {
        "未能获取心动模式歌单，请确认已登录且「我喜欢的音乐」中有歌曲".to_string()
    }))
}

fn extract_liked_playlist_id_from_user_playlists(json: &Value, uid: u64) -> Option<String> {
    let arr = json.get("playlist").and_then(Value::as_array)?;
    let item_uid = |item: &Value| item.pointer("/creator/userId").and_then(Value::as_u64);
    let item_id = |item: &Value| item.get("id").and_then(extract_positive_i64).map(|n| n.to_string());
    let item_st = |item: &Value| item.get("specialType").and_then(Value::as_i64);
    fn item_name(item: &Value) -> &str {
        item.get("name").and_then(Value::as_str).unwrap_or_default()
    }

    // 1. Owned playlist with specialType == 5
    if let Some(found) = arr.iter().find(|it| item_st(it) == Some(5) && item_uid(it) == Some(uid)) {
        if let Some(id) = item_id(found) {
            return Some(id);
        }
    }
    // 2. Any playlist with specialType == 5
    if let Some(found) = arr.iter().find(|it| item_st(it) == Some(5)) {
        if let Some(id) = item_id(found) {
            return Some(id);
        }
    }
    // 3. Owned playlist matching liked title
    if let Some(found) = arr
        .iter()
        .find(|it| item_uid(it) == Some(uid) && is_liked_music_playlist(item_name(it), None))
    {
        if let Some(id) = item_id(found) {
            return Some(id);
        }
    }
    // 4. Fallback title match
    arr.iter()
        .find(|it| is_liked_music_playlist(item_name(it), None))
        .and_then(item_id)
}

/// Finds the logged-in user's "我喜欢的音乐" (`specialType == 5`) playlist ID + first song ID for 1-click Heartbeat launch.
pub async fn fetch_user_liked_playlist_seed(
    uid: u64,
    cookie: &str,
) -> Result<Option<(String, Option<String>)>, String> {
    let norm_cookie = normalize_netease_cookie(cookie);
    if !has_music_u_cookie(&norm_cookie) {
        return Err("请先登录网易云音乐账号后再开启心动模式".to_string());
    }
    let effective_uid = if uid > 0 {
        uid
    } else {
        let acct = verify_account(&norm_cookie).await?;
        if !acct.logged_in || acct.uid == 0 {
            return Err("请先登录网易云音乐账号后再开启心动模式".to_string());
        }
        acct.uid
    };

    let url = format!("https://music.163.com/api/user/playlist?uid={effective_uid}&limit=50&offset=0");
    let json = ne_get_json(&url, Some(&norm_cookie)).await?;
    if json.get("code").and_then(Value::as_i64) == Some(301) {
        return Err("请先登录网易云音乐账号后再开启心动模式".to_string());
    }
    let Some(liked_pid) = extract_liked_playlist_id_from_user_playlists(&json, effective_uid)
    else {
        return Ok(None);
    };

    let det_url = format!("https://music.163.com/api/v6/playlist/detail?id={liked_pid}&n=10&s=0");
    let first_song_id = match ne_get_json(&det_url, Some(&norm_cookie)).await {
        Ok(det_json) => det_json.get("playlist").and_then(|pl| {
            // Prefer first inline track with non-negative privilege status, falling back to first track or trackIds[0]
            if let Some(tracks) = pl.get("tracks").and_then(Value::as_array) {
                if let Some(id) = tracks
                    .iter()
                    .find(|t| {
                        t.pointer("/privilege/st")
                            .and_then(Value::as_i64)
                            .unwrap_or(0)
                            >= 0
                    })
                    .and_then(|t| t.get("id").and_then(extract_positive_i64))
                {
                    return Some(id.to_string());
                }
                if let Some(id) = tracks
                    .iter()
                    .find_map(|t| t.get("id").and_then(extract_positive_i64))
                {
                    return Some(id.to_string());
                }
            }
            extract_playlist_track_ids(pl, 1)
                .first()
                .map(|id| id.to_string())
        }),
        Err(_) => None,
    };

    Ok(Some((liked_pid, first_song_id)))
}

/// Fast single-roundtrip NetEase song search used when merging NetEase songs into Apple Music search.
pub async fn search_songs_only(
    query: &str,
    limit: usize,
    cookie: Option<&str>,
) -> Result<Vec<AgentTrackInput>, String> {
    let clean = query.trim();
    if clean.is_empty() {
        return Ok(Vec::new());
    }
    let lim = limit.clamp(1, 30);
    let enc: String = url::form_urlencoded::byte_serialize(clean.as_bytes()).collect();
    let u_songs = format!("https://music.163.com/api/cloudsearch/pc?s={enc}&type=1&limit={lim}&offset=0");
    let mut songs = Vec::new();
    if let Ok(j) = ne_post_form_json(&u_songs, &[], cookie).await {
        if let Some(arr) = j.pointer("/result/songs").and_then(Value::as_array) {
            for v in arr {
                if let Some(tr) = parse_ne_song(v, None) {
                    songs.push(tr);
                }
            }
        }
    }
    if songs.is_empty() {
        let u_legacy = format!("https://music.163.com/api/search/get/?s={enc}&type=1&limit={lim}&offset=0");
        if let Ok(j) = ne_post_form_json(&u_legacy, &[], cookie).await {
            if let Some(arr) = j.pointer("/result/songs").and_then(Value::as_array) {
                let ids: Vec<i64> = arr
                    .iter()
                    .filter_map(|v| v.get("id").and_then(Value::as_i64))
                    .take(lim)
                    .collect();
                if !ids.is_empty() {
                    if let Ok(enriched) = fetch_songs_detail_batch(&ids, cookie).await {
                        if !enriched.is_empty() {
                            return Ok(enriched);
                        }
                    }
                }
                for v in arr {
                    if let Some(tr) = parse_ne_song(v, None) {
                        songs.push(tr);
                    }
                }
            }
        }
    }
    Ok(songs)
}

pub async fn search_catalog(
    query: &str,
    cookie: Option<&str>,
) -> Result<(Vec<NetEaseCard>, Vec<NetEaseCard>, Vec<NetEaseCard>, Vec<AgentTrackInput>), String> {
    let enc: String = url::form_urlencoded::byte_serialize(query.trim().as_bytes()).collect();
    // Use `/api/cloudsearch/pc` so song results ALREADY carry full album cover (`al.picUrl`),
    // duration (`dt`), and Hi-Res/Lossless flags in ONE single round-trip (eliminating the
    // previous blocking sequential `/api/v3/song/detail` round-trip!).
    let u_songs = format!("https://music.163.com/api/cloudsearch/pc?s={enc}&type=1&limit=15&offset=0");
    let u_artists = format!("https://music.163.com/api/cloudsearch/pc?s={enc}&type=100&limit=8&offset=0");
    let u_albums = format!("https://music.163.com/api/cloudsearch/pc?s={enc}&type=10&limit=10&offset=0");
    let u_pls = format!("https://music.163.com/api/cloudsearch/pc?s={enc}&type=1000&limit=10&offset=0");

    let (r_s, r_ar, r_a, r_p) = tokio::join!(
        ne_post_form_json(&u_songs, &[], cookie),
        ne_post_form_json(&u_artists, &[], cookie),
        ne_post_form_json(&u_albums, &[], cookie),
        ne_post_form_json(&u_pls, &[], cookie),
    );

    let mut songs = Vec::new();
    if let Ok(j) = r_s {
        if let Some(arr) = j.pointer("/result/songs").and_then(Value::as_array) {
            for v in arr {
                if let Some(tr) = parse_ne_song(v, None) {
                    songs.push(tr);
                }
            }
        }
    }
    // Graceful fallback to legacy `/api/search/get` only if `cloudsearch/pc` yielded zero songs
    if songs.is_empty() {
        let u_legacy = format!("https://music.163.com/api/search/get/?s={enc}&type=1&limit=15&offset=0");
        if let Ok(j) = ne_post_form_json(&u_legacy, &[], cookie).await {
            if let Some(arr) = j.pointer("/result/songs").and_then(Value::as_array) {
                let ids: Vec<i64> = arr
                    .iter()
                    .filter_map(|v| v.get("id").and_then(Value::as_i64))
                    .take(15)
                    .collect();
                if !ids.is_empty() {
                    if let Ok(enriched) = fetch_songs_detail_batch(&ids, cookie).await {
                        if !enriched.is_empty() {
                            songs = enriched;
                        }
                    }
                }
                if songs.is_empty() {
                    for v in arr {
                        if let Some(tr) = parse_ne_song(v, None) {
                            songs.push(tr);
                        }
                    }
                }
            }
        }
    }

    let mut artists = Vec::new();
    if let Ok(j) = r_ar {
        if let Some(arr) = j.pointer("/result/artists").and_then(Value::as_array) {
            for v in arr {
                let Some(id) = v.get("id").and_then(Value::as_i64) else { continue };
                let title = v.get("name").and_then(Value::as_str).unwrap_or_default().to_string();
                let alb_cnt = v.get("albumSize").and_then(Value::as_u64).unwrap_or(0);
                let subtitle = if alb_cnt > 0 {
                    format!("艺人 · {alb_cnt} 张专辑")
                } else {
                    "网易云艺人".to_string()
                };
                let art = upgrade_https_cover(
                    v.get("img1v1Url")
                        .or_else(|| v.get("picUrl"))
                        .and_then(Value::as_str)
                        .unwrap_or_default(),
                    480,
                );
                artists.push(NetEaseCard {
                    id: id.to_string(),
                    kind: "ne-artist".to_string(),
                    title,
                    subtitle,
                    description: String::new(),
                    artwork_url: if art.is_empty() { None } else { Some(art) },
                    badge: Some("艺人".to_string()),
                    track_input: None,
                });
            }
        }
    }

    let mut albums = Vec::new();
    if let Ok(j) = r_a {
        if let Some(arr) = j.pointer("/result/albums").and_then(Value::as_array) {
            for v in arr {
                let Some(id) = v.get("id").and_then(Value::as_i64) else { continue };
                let title = v.get("name").and_then(Value::as_str).unwrap_or_default().to_string();
                let artist = v
                    .pointer("/artist/name")
                    .and_then(Value::as_str)
                    .unwrap_or("网易云专辑")
                    .to_string();
                let art = upgrade_https_cover(
                    v.get("picUrl")
                        .or_else(|| v.get("blurPicUrl"))
                        .and_then(Value::as_str)
                        .unwrap_or_default(),
                    480,
                );
                albums.push(NetEaseCard {
                    id: id.to_string(),
                    kind: "ne-album".to_string(),
                    title,
                    subtitle: artist,
                    description: String::new(),
                    artwork_url: if art.is_empty() { None } else { Some(art) },
                    badge: Some("专辑".to_string()),
                    track_input: None,
                });
            }
        }
    }

    let mut playlists = Vec::new();
    if let Ok(j) = r_p {
        if let Some(arr) = j.pointer("/result/playlists").and_then(Value::as_array) {
            for v in arr {
                let Some(id) = v.get("id").and_then(Value::as_i64) else { continue };
                let title = v.get("name").and_then(Value::as_str).unwrap_or_default().to_string();
                let creator = v
                    .pointer("/creator/nickname")
                    .and_then(Value::as_str)
                    .unwrap_or("网易云歌单")
                    .to_string();
                let art = upgrade_https_cover(
                    v.get("coverImgUrl").and_then(Value::as_str).unwrap_or_default(),
                    480,
                );
                playlists.push(NetEaseCard {
                    id: id.to_string(),
                    kind: "ne-playlist".to_string(),
                    title,
                    subtitle: creator,
                    description: String::new(),
                    artwork_url: if art.is_empty() { None } else { Some(art) },
                    badge: Some("歌单".to_string()),
                    track_input: None,
                });
            }
        }
    }

    Ok((artists, albums, playlists, songs))
}

/// Extracts ordered, deduplicated positive numeric track IDs from a NetEase
/// `/api/v6/playlist/detail` `playlist` object's `trackIds` array, capped at `max_tracks`.
pub fn extract_playlist_track_ids(playlist: &Value, max_tracks: usize) -> Vec<i64> {
    if max_tracks == 0 {
        return Vec::new();
    }
    let Some(arr) = playlist.get("trackIds").and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut seen = HashSet::with_capacity(arr.len().min(max_tracks));
    let mut out = Vec::with_capacity(arr.len().min(max_tracks));
    for item in arr {
        let Some(id) = item.get("id").and_then(extract_positive_i64) else {
            continue;
        };
        if seen.insert(id) {
            out.push(id);
            if out.len() >= max_tracks {
                break;
            }
        }
    }
    out
}

/// Splits an ordered slice of NetEase song IDs into deduplicated request chunks
/// (skipping non-positive IDs and capping total IDs at `max_tracks`).
pub fn plan_song_detail_chunks(ids: &[i64], chunk_size: usize, max_tracks: usize) -> Vec<Vec<i64>> {
    if ids.is_empty() || max_tracks == 0 {
        return Vec::new();
    }
    let step = chunk_size.max(1);
    let mut seen = HashSet::with_capacity(ids.len().min(max_tracks));
    let mut unique = Vec::with_capacity(ids.len().min(max_tracks));
    for &id in ids {
        if id > 0 && seen.insert(id) {
            unique.push(id);
            if unique.len() >= max_tracks {
                break;
            }
        }
    }
    unique.chunks(step).map(|c| c.to_vec()).collect()
}

/// Builds the `/api/v3/song/detail` `c` form parameter JSON array for one chunk of song IDs.
pub fn build_song_detail_c_param(chunk_ids: &[i64]) -> String {
    let mut out = String::with_capacity(chunk_ids.len() * 18 + 2);
    out.push('[');
    for (idx, &id) in chunk_ids.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        out.push_str(r#"{"id":"#);
        out.push_str(&id.to_string());
        out.push('}');
    }
    out.push(']');
    out
}

/// Parses tracks from a `/api/v3/song/detail` JSON response (never stamping a shared fallback cover)
/// and joins matching entries from the sibling `privileges` array for accurate VIP/play/download status.
pub fn parse_song_detail_response(json: &Value) -> Vec<AgentTrackInput> {
    let mut priv_by_id: HashMap<i64, &Value> = HashMap::new();
    if let Some(parr) = json.get("privileges").and_then(Value::as_array) {
        for p in parr {
            if let Some(pid) = p.get("id").and_then(extract_positive_i64) {
                priv_by_id.insert(pid, p);
            }
        }
    }
    json.get("songs")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|v| {
                    let pid = v.get("id").and_then(extract_positive_i64);
                    let priv_opt = v
                        .get("privilege")
                        .or_else(|| pid.and_then(|id| priv_by_id.get(&id).copied()));
                    parse_ne_song_with_privilege(v, priv_opt, None)
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Reorders a collection of parsed NetEase tracks to match `ordered_ids` exactly
/// (deduplicating repeated IDs and keeping whichever duplicate carries valid artwork).
pub fn order_tracks_by_ids(
    ordered_ids: &[i64],
    tracks: Vec<AgentTrackInput>,
) -> Vec<AgentTrackInput> {
    if ordered_ids.is_empty() {
        return tracks;
    }
    let mut by_id: HashMap<i64, AgentTrackInput> = HashMap::with_capacity(tracks.len());
    for tr in tracks {
        let Some(id) = track_numeric_id(&tr) else {
            continue;
        };
        match by_id.get(&id) {
            Some(existing) if existing.artwork_url.is_some() || tr.artwork_url.is_none() => {}
            _ => {
                by_id.insert(id, tr);
            }
        }
    }
    let mut seen = HashSet::with_capacity(ordered_ids.len());
    let mut out = Vec::with_capacity(ordered_ids.len().min(by_id.len()));
    for &id in ordered_ids {
        if seen.insert(id) {
            if let Some(tr) = by_id.remove(&id) {
                out.push(tr);
            }
        }
    }
    out
}

/// Computes which ordered playlist track IDs still need `/api/v3/song/detail` hydration:
/// any ID absent from `inline_tracks` OR present inline without a valid album cover URL.
pub fn compute_missing_playlist_track_ids(
    ordered_ids: &[i64],
    inline_tracks: &[AgentTrackInput],
) -> Vec<i64> {
    if ordered_ids.is_empty() {
        return Vec::new();
    }
    let mut hydrated_with_art: HashSet<i64> = HashSet::with_capacity(inline_tracks.len());
    for tr in inline_tracks {
        if tr.artwork_url.is_some() {
            if let Some(id) = track_numeric_id(tr) {
                hydrated_with_art.insert(id);
            }
        }
    }
    let mut seen = HashSet::new();
    let mut missing = Vec::new();
    for &id in ordered_ids {
        if id > 0 && !hydrated_with_art.contains(&id) && seen.insert(id) {
            missing.push(id);
        }
    }
    missing
}

/// Merges inline `playlist.tracks` with batch-hydrated `song/detail` tracks in exact `ordered_ids`
/// order, preferring entries that have valid album cover artwork and gracefully preserving
/// available tracks on partial batch failure.
pub fn merge_playlist_tracks_in_order(
    ordered_ids: &[i64],
    inline_tracks: Vec<AgentTrackInput>,
    fetched_tracks: Vec<AgentTrackInput>,
) -> Vec<AgentTrackInput> {
    if ordered_ids.is_empty() {
        return if !inline_tracks.is_empty() {
            inline_tracks
        } else {
            fetched_tracks
        };
    }
    let mut by_id: HashMap<i64, AgentTrackInput> =
        HashMap::with_capacity(inline_tracks.len() + fetched_tracks.len());
    for tr in inline_tracks {
        if let Some(id) = track_numeric_id(&tr) {
            by_id.entry(id).or_insert(tr);
        }
    }
    for tr in fetched_tracks {
        let Some(id) = track_numeric_id(&tr) else {
            continue;
        };
        match by_id.get(&id) {
            Some(existing) if existing.artwork_url.is_some() => {}
            Some(_) if tr.artwork_url.is_none() => {}
            _ => {
                by_id.insert(id, tr);
            }
        }
    }
    let mut seen = HashSet::with_capacity(ordered_ids.len());
    let mut out = Vec::with_capacity(ordered_ids.len().min(by_id.len()));
    for &id in ordered_ids {
        if seen.insert(id) {
            if let Some(tr) = by_id.remove(&id) {
                out.push(tr);
            }
        }
    }
    out
}

async fn fetch_songs_detail_single_chunk(
    chunk_ids: &[i64],
    cookie: Option<&str>,
) -> Result<Vec<AgentTrackInput>, String> {
    if chunk_ids.is_empty() {
        return Ok(Vec::new());
    }
    let c_param = build_song_detail_c_param(chunk_ids);
    let json = ne_post_form_json(
        "https://music.163.com/api/v3/song/detail",
        &[("c", c_param)],
        cookie,
    )
    .await?;
    let parsed = parse_song_detail_response(&json);
    if parsed.is_empty() {
        if let Some(code) = json.get("code").and_then(Value::as_i64) {
            if code != 200 {
                return Err(format!("网易云曲目详情接口返回异常 (code {code})"));
            }
        }
    }
    Ok(parsed)
}

async fn fetch_songs_detail_chunk_with_retry(
    chunk_ids: &[i64],
    cookie: Option<&str>,
) -> Result<Vec<AgentTrackInput>, String> {
    let first_err = match fetch_songs_detail_single_chunk(chunk_ids, cookie).await {
        Ok(tracks) => return Ok(tracks),
        Err(e) => e,
    };
    tokio::time::sleep(Duration::from_millis(180)).await;
    if let Ok(tracks) = fetch_songs_detail_single_chunk(chunk_ids, cookie).await {
        return Ok(tracks);
    }
    if chunk_ids.len() > NE_SONG_DETAIL_FALLBACK_CHUNK_SIZE {
        let mut partial = Vec::new();
        let mut sub_err: Option<String> = None;
        for sub in chunk_ids.chunks(NE_SONG_DETAIL_FALLBACK_CHUNK_SIZE) {
            match fetch_songs_detail_single_chunk(sub, cookie).await {
                Ok(batch) => partial.extend(batch),
                Err(e) => {
                    if sub_err.is_none() {
                        sub_err = Some(e);
                    }
                }
            }
        }
        if !partial.is_empty() {
            return Ok(partial);
        }
        if let Some(e) = sub_err {
            return Err(e);
        }
    }
    Err(first_err)
}

async fn enrich_tracks_missing_artwork(
    tracks: Vec<AgentTrackInput>,
    cookie: Option<&str>,
) -> Vec<AgentTrackInput> {
    let missing_ids: Vec<i64> = tracks
        .iter()
        .filter(|t| t.artwork_url.is_none())
        .filter_map(track_numeric_id)
        .collect();
    if missing_ids.is_empty() {
        return tracks;
    }
    let Ok(fetched) = fetch_songs_detail_batch(&missing_ids, cookie).await else {
        return tracks;
    };
    let mut fetched_art: HashMap<i64, String> = HashMap::with_capacity(fetched.len());
    for tr in fetched {
        if let (Some(id), Some(art)) = (track_numeric_id(&tr), tr.artwork_url) {
            fetched_art.insert(id, art);
        }
    }
    tracks
        .into_iter()
        .map(|mut tr| {
            if tr.artwork_url.is_none() {
                if let Some(id) = track_numeric_id(&tr) {
                    if let Some(art) = fetched_art.get(&id) {
                        tr.artwork_url = Some(art.clone());
                    }
                }
            }
            tr
        })
        .collect()
}

pub async fn fetch_songs_detail_batch(
    ids: &[i64],
    cookie: Option<&str>,
) -> Result<Vec<AgentTrackInput>, String> {
    let chunks = plan_song_detail_chunks(ids, NE_SONG_DETAIL_CHUNK_SIZE, NE_PLAYLIST_MAX_TRACKS);
    if chunks.is_empty() {
        return Ok(Vec::new());
    }
    let ordered_ids: Vec<i64> = chunks.iter().flat_map(|c| c.iter().copied()).collect();
    if chunks.len() == 1 {
        let tracks = fetch_songs_detail_chunk_with_retry(&chunks[0], cookie).await?;
        return Ok(order_tracks_by_ids(&ordered_ids, tracks));
    }

    let cookie_owned = cookie.map(|s| s.to_string());
    let mut collected = Vec::with_capacity(ordered_ids.len());
    let mut first_err: Option<String> = None;

    for wave in chunks.chunks(NE_SONG_DETAIL_CONCURRENCY) {
        let mut handles = Vec::with_capacity(wave.len());
        for chunk in wave {
            let chunk_ids = chunk.clone();
            let ck = cookie_owned.clone();
            handles.push(tokio::spawn(async move {
                fetch_songs_detail_chunk_with_retry(&chunk_ids, ck.as_deref()).await
            }));
        }
        for handle in handles {
            match handle.await {
                Ok(Ok(batch)) => collected.extend(batch),
                Ok(Err(e)) => {
                    if first_err.is_none() {
                        first_err = Some(e);
                    }
                }
                Err(e) => {
                    if first_err.is_none() {
                        first_err = Some(format!("网易云曲目详情并发任务失败: {e}"));
                    }
                }
            }
        }
    }

    if collected.is_empty() {
        if let Some(err) = first_err {
            return Err(err);
        }
    }
    Ok(order_tracks_by_ids(&ordered_ids, collected))
}

pub async fn fetch_user_playlists(uid: u64, cookie: &str) -> Result<Vec<NetEaseCard>, String> {
    if uid == 0 || cookie.trim().is_empty() {
        return Ok(Vec::new());
    }
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    let mut offset = 0usize;
    for _page in 0..20 {
        let url = format!("https://music.163.com/api/user/playlist?uid={uid}&limit=100&offset={offset}");
        let json = match ne_get_json(&url, Some(cookie)).await {
            Ok(j) => j,
            Err(e) if out.is_empty() => return Err(e),
            Err(_) => break,
        };
        let Some(arr) = json.get("playlist").and_then(Value::as_array) else {
            break;
        };
        if arr.is_empty() {
            break;
        }
        let batch_len = arr.len();
        for item in arr {
            let Some(id) = item.get("id").and_then(Value::as_i64) else { continue };
            if !seen.insert(id) {
                continue;
            }
            let title = item.get("name").and_then(Value::as_str).unwrap_or_default().to_string();
            let cnt = item.get("trackCount").and_then(Value::as_u64).unwrap_or(0);
            let art = upgrade_https_cover(
                item.get("coverImgUrl").and_then(Value::as_str).unwrap_or_default(),
                480,
            );
            out.push(NetEaseCard {
                id: id.to_string(),
                kind: "ne-playlist".to_string(),
                title,
                subtitle: format!("{cnt} 首歌曲"),
                description: item
                    .get("description")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
                artwork_url: if art.is_empty() { None } else { Some(art) },
                badge: Some("网易云歌单".to_string()),
                track_input: None,
            });
        }
        let more = json.get("more").and_then(Value::as_bool).unwrap_or(false);
        if !more || batch_len < 100 {
            break;
        }
        offset += batch_len;
    }
    Ok(out)
}

pub async fn fetch_daily_songs(cookie: &str) -> Result<Vec<AgentTrackInput>, String> {
    if cookie.trim().is_empty() {
        return Err("请先在设置中扫码或粘贴 MUSIC_U 登录网易云账号".to_string());
    }
    let json = ne_get_json("https://music.163.com/api/v3/discovery/recommend/songs", Some(cookie)).await?;
    let mut out = Vec::new();
    if let Some(arr) = json
        .pointer("/data/dailySongs")
        .or_else(|| json.get("recommend"))
        .and_then(Value::as_array)
    {
        for v in arr {
            if let Some(tr) = parse_ne_song(v, None) {
                out.push(tr);
            }
        }
    }
    if out.is_empty() {
        return Err("未能拉取每日推荐，请检查网易云登录 Cookie 是否有效".to_string());
    }
    Ok(out)
}

pub async fn fetch_container_detail(
    kind: &str,
    id: &str,
    title_hint: &str,
    cookie: Option<&str>,
) -> Result<NetEaseDetail, String> {
    if kind == "ne-daily" {
        let tracks = fetch_daily_songs(cookie.unwrap_or_default()).await?;
        let art = tracks.first().and_then(|t| t.artwork_url.clone());
        return Ok(NetEaseDetail {
            id: "daily".to_string(),
            kind: "ne-daily".to_string(),
            title: "每日歌曲推荐".to_string(),
            subtitle: format!("网易云每日定制 · {} 首歌曲", tracks.len()),
            description: "根据你的网易云听歌偏好每日 6:00 更新".to_string(),
            artwork_url: art,
            tracks,
            related_albums: Vec::new(),
        });
    }

    if kind == "ne-album" {
        let url = format!("https://music.163.com/api/v1/album/{id}");
        let json = ne_get_json(&url, cookie).await?;
        let alb = json.get("album").unwrap_or(&Value::Null);
        let title = alb
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or(title_hint)
            .to_string();
        let subtitle = alb
            .pointer("/artist/name")
            .and_then(Value::as_str)
            .unwrap_or("网易云专辑")
            .to_string();
        let description = alb
            .get("description")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let artwork_url = alb
            .get("picUrl")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(|u| upgrade_https_cover(u, 600))
            .filter(|s| !s.is_empty());
        let tracks = json
            .get("songs")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| parse_ne_song(v, artwork_url.as_deref()))
                    .collect()
            })
            .unwrap_or_default();
        return Ok(NetEaseDetail {
            id: id.to_string(),
            kind: kind.to_string(),
            title,
            subtitle,
            description,
            artwork_url,
            tracks,
            related_albums: Vec::new(),
        });
    }

    if kind == "ne-artist" {
        let url = format!("https://music.163.com/api/v1/artist/{id}");
        let alb_url = format!("https://music.163.com/api/artist/albums/{id}?offset=0&limit=24");
        let (artist_res, albums_res) = tokio::join!(
            ne_get_json(&url, cookie),
            ne_get_json(&alb_url, cookie)
        );
        let json = artist_res?;
        let artist = json.get("artist").unwrap_or(&Value::Null);
        let title = artist
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or(title_hint)
            .to_string();
        let description = artist
            .get("briefDesc")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let artwork_url = artist
            .get("picUrl")
            .or_else(|| artist.get("img1v1Url"))
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(|u| upgrade_https_cover(u, 600))
            .filter(|s| !s.is_empty());
        let tracks: Vec<AgentTrackInput> = json
            .get("hotSongs")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| parse_ne_song(v, None))
                    .collect()
            })
            .unwrap_or_default();
        let tracks = enrich_tracks_missing_artwork(tracks, cookie).await;
        let mut related_albums = Vec::new();
        if let Ok(aj) = albums_res {
            if let Some(arr) = aj.get("hotAlbums").and_then(Value::as_array) {
                for a in arr.iter().take(24) {
                    let Some(aid) = a.get("id").and_then(Value::as_i64) else {
                        continue;
                    };
                    let aname = a
                        .get("name")
                        .and_then(Value::as_str)
                        .unwrap_or("未知专辑")
                        .to_string();
                    let aart = a
                        .get("picUrl")
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                        .map(|u| upgrade_https_cover(u, 360))
                        .filter(|s| !s.is_empty());
                    let sz = a.get("size").and_then(Value::as_u64).unwrap_or(0);
                    related_albums.push(NetEaseCard {
                        id: aid.to_string(),
                        kind: "ne-album".to_string(),
                        title: aname,
                        subtitle: if sz > 0 { format!("{sz} 首歌曲") } else { title.clone() },
                        description: String::new(),
                        artwork_url: aart,
                        badge: None,
                        track_input: None,
                    });
                }
            }
        }
        return Ok(NetEaseDetail {
            id: id.to_string(),
            kind: kind.to_string(),
            title,
            subtitle: format!("网易云音乐 · {} 首热门 · {} 张专辑", tracks.len(), related_albums.len()),
            description,
            artwork_url,
            tracks,
            related_albums,
        });
    }

    // Default: ne-playlist / toplist
    let url = format!(
        "https://music.163.com/api/v6/playlist/detail?id={id}&n={NE_PLAYLIST_INLINE_N}&s=0"
    );
    let json = ne_get_json(&url, cookie).await?;
    let pl = json
        .get("playlist")
        .filter(|v| v.is_object())
        .ok_or_else(|| "未能加载网易云歌单详情".to_string())?;
    let title = pl
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or(title_hint)
        .to_string();
    let creator = pl
        .pointer("/creator/nickname")
        .and_then(Value::as_str)
        .unwrap_or("网易云歌单");
    let description = pl
        .get("description")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let artwork_url = pl
        .get("coverImgUrl")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(|u| upgrade_https_cover(u, 600))
        .filter(|s| !s.is_empty());

    // Never stamp the playlist's coverImgUrl onto individual tracks — each track must carry its own album cover.
    let inline_tracks: Vec<AgentTrackInput> = pl
        .get("tracks")
        .and_then(Value::as_array)
        .map(|arr| arr.iter().filter_map(|v| parse_ne_song(v, None)).collect())
        .unwrap_or_default();

    let ordered_ids = extract_playlist_track_ids(pl, NE_PLAYLIST_MAX_TRACKS);
    let missing_ids = compute_missing_playlist_track_ids(&ordered_ids, &inline_tracks);
    let fetched_tracks = if !missing_ids.is_empty() {
        match fetch_songs_detail_batch(&missing_ids, cookie).await {
            Ok(batch) => batch,
            Err(e) if inline_tracks.is_empty() => return Err(e),
            Err(_) => Vec::new(),
        }
    } else {
        Vec::new()
    };
    let tracks = merge_playlist_tracks_in_order(&ordered_ids, inline_tracks, fetched_tracks);

    Ok(NetEaseDetail {
        id: id.to_string(),
        kind: "ne-playlist".to_string(),
        title,
        subtitle: format!("{creator} · {} 首歌曲", tracks.len()),
        description,
        artwork_url,
        tracks,
        related_albums: Vec::new(),
    })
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
        let Ok(json) = ne_post_form_json(
            "https://music.163.com/api/cloudsearch/pc",
            &[
                ("s", term.clone()),
                ("type", "100".to_string()),
                ("limit", "10".to_string()),
                ("offset", "0".to_string()),
            ],
            cookie,
        )
        .await
        else {
            continue;
        };
        let Some(arr) = json.pointer("/result/artists").and_then(Value::as_array) else {
            continue;
        };
        if arr.is_empty() {
            continue;
        }
        let want_ed = crate::backends::normalize_edition_preserving_text(&term);
        let want = crate::backends::normalize_match_text(&term);
        let best = arr
            .iter()
            .find(|v| {
                v.get("name").and_then(Value::as_str).is_some_and(|nm| {
                    !want_ed.is_empty()
                        && crate::backends::normalize_edition_preserving_text(nm) == want_ed
                })
            })
            .or_else(|| {
                arr.iter().find(|v| {
                    v.get("name").and_then(Value::as_str).is_some_and(|nm| {
                        !want.is_empty() && crate::backends::normalize_match_text(nm) == want
                    })
                })
            })
            .or_else(|| arr.first());
        let Some(best) = best else {
            continue;
        };
        let Some(id) = best.get("id").and_then(Value::as_i64).map(|i| i.to_string()) else {
            continue;
        };
        let nm = best
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or(&term)
            .to_string();
        return Some((id, nm));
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
    let json = ne_post_form_json(
        "https://music.163.com/api/cloudsearch/pc",
        &[
            ("s", q),
            ("type", "10".to_string()),
            ("limit", "5".to_string()),
            ("offset", "0".to_string()),
        ],
        cookie,
    )
    .await
    .ok()?;
    let arr = json.pointer("/result/albums").and_then(Value::as_array)?;
    let want = crate::backends::normalize_match_text(alb);
    let best = arr
        .iter()
        .find(|v| {
            v.get("name")
                .and_then(Value::as_str)
                .is_some_and(|nm| crate::backends::normalize_match_text(nm) == want)
        })
        .or_else(|| arr.first())?;
    let id = best.get("id").and_then(Value::as_i64)?.to_string();
    let nm = best
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or(alb)
        .to_string();
    Some((id, nm))
}

pub async fn create_playlist(name: &str, cookie: &str) -> Result<String, String> {
    if cookie.trim().is_empty() {
        return Err("创建网易云歌单需要先扫码或粘贴 Cookie 登录网易云账号".to_string());
    }
    let json = ne_post_form_json(
        "https://music.163.com/api/playlist/create",
        &[
            ("name", name.trim().to_string()),
            ("privacy", "0".to_string()),
            ("type", "NORMAL".to_string()),
        ],
        Some(cookie),
    )
    .await?;
    let code = json.get("code").and_then(Value::as_i64).unwrap_or(-1);
    if code != 200 {
        let msg = json
            .get("message")
            .or_else(|| json.get("msg"))
            .and_then(Value::as_str)
            .unwrap_or("创建歌单失败，请确认 Cookie 登录态有效");
        return Err(format!("网易云创建歌单失败 ({code}): {msg}"));
    }
    let pid = json
        .get("id")
        .and_then(Value::as_i64)
        .or_else(|| json.pointer("/playlist/id").and_then(Value::as_i64))
        .ok_or_else(|| "网易云未返回新建歌单 ID".to_string())?;
    Ok(pid.to_string())
}

pub async fn add_tracks_to_playlist(
    playlist_id: &str,
    song_ids: &[String],
    cookie: &str,
) -> Result<(), String> {
    if cookie.trim().is_empty() {
        return Err("收藏歌曲到网易云歌单需要先登录网易云账号".to_string());
    }
    let mut seen = HashSet::new();
    let clean_ids: Vec<String> = song_ids
        .iter()
        .map(|s| strip_ne_id(s))
        .filter(|s| !s.is_empty() && s.chars().all(|c| c.is_ascii_digit()))
        .filter(|s| seen.insert(s.clone()))
        .collect();
    if clean_ids.is_empty() {
        return Err("没有有效的网易云歌曲 ID".to_string());
    }
    for (idx, chunk) in clean_ids.chunks(50).enumerate() {
        if idx > 0 {
            tokio::time::sleep(Duration::from_millis(120)).await;
        }
        let arr_str = format!("[{}]", chunk.join(","));
        let mut last_err: Option<String> = None;
        let mut ok = false;
        for attempt in 0..2 {
            if attempt > 0 {
                tokio::time::sleep(Duration::from_millis(300)).await;
            }
            match ne_post_form_json(
                "https://music.163.com/api/playlist/tracks",
                &[
                    ("op", "add".to_string()),
                    ("pid", playlist_id.trim().to_string()),
                    ("trackIds", arr_str.clone()),
                    ("imme", "true".to_string()),
                ],
                Some(cookie),
            )
            .await
            {
                Ok(json) => {
                    let code = json
                        .get("code")
                        .or_else(|| json.pointer("/body/code"))
                        .and_then(Value::as_i64)
                        .unwrap_or(-1);
                    if code == 200 || code == 502 {
                        ok = true;
                        break;
                    }
                    let msg = json
                        .get("message")
                        .or_else(|| json.get("msg"))
                        .and_then(Value::as_str)
                        .unwrap_or("写入歌单曲目失败");
                    last_err = Some(format!("网易云写入歌单失败 ({code}): {msg}"));
                }
                Err(e) => {
                    last_err = Some(e);
                }
            }
        }
        if !ok {
            return Err(last_err.unwrap_or_else(|| "网易云写入歌单失败".to_string()));
        }
    }
    Ok(())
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
    let json = ne_post_form_json(
        "https://music.163.com/api/cloudsearch/pc",
        &[
            ("s", q),
            ("type", "1".to_string()),
            ("limit", "8".to_string()),
            ("offset", "0".to_string()),
        ],
        cookie,
    )
    .await
    .ok()?;
    let arr = json.pointer("/result/songs").and_then(Value::as_array)?;
    let mut best: Option<(f32, AgentTrackInput)> = None;
    for node in arr {
        let Some(tr) = parse_ne_song(node, None) else {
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
// Audio Stream URL Resolver & Direct Exact-ID YRC Lyrics
// ============================================================================

pub async fn resolve_song_stream(
    raw_song_id: &str,
    quality: NetEaseQuality,
    cookie: Option<&str>,
) -> Result<ResolvedAudioStream, String> {
    let sid = strip_ne_id(raw_song_id);
    if sid.is_empty() || !sid.chars().all(|c| c.is_ascii_digit()) {
        return Err(format!("无效的网易云歌曲 ID: {raw_song_id}"));
    }

    let encode_type = match quality {
        NetEaseQuality::Lossless | NetEaseQuality::HiRes => "flac",
        _ => "mp3",
    };
    let ids_json = format!("[{sid}]");

    // Primary: interface3 player/url/v1 (supports standard/exhigh/lossless/hires + VIP cookie)
    for endpoint in [
        "https://interface3.music.163.com/api/song/enhance/player/url/v1",
        "https://music.163.com/api/song/enhance/player/url/v1",
    ] {
        if let Ok(json) = ne_post_form_json(
            endpoint,
            &[
                ("ids", ids_json.clone()),
                ("level", quality.api_level().to_string()),
                ("encodeType", encode_type.to_string()),
            ],
            cookie,
        )
        .await
        {
            if let Some(d) = json.pointer("/data/0") {
                if let Some(url) = d.get("url").and_then(Value::as_str).filter(|u| u.starts_with("http")) {
                    let br = d.get("br").and_then(Value::as_u64).unwrap_or(128_000) as u32;
                    let ext = d
                        .get("type")
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                        .unwrap_or(encode_type)
                        .to_ascii_lowercase();
                    let is_trial = d.get("freeTrialInfo").is_some_and(|v| !v.is_null());
                    let qlabel = if is_trial {
                        "VIP 试听".to_string()
                    } else if ext == "flac" && br >= 1_200_000 {
                        "Hi-Res 无损".to_string()
                    } else if ext == "flac" {
                        "无损 FLAC".to_string()
                    } else if br >= 300_000 {
                        "极高 320k".to_string()
                    } else {
                        "标准音质".to_string()
                    };
                    return Ok(ResolvedAudioStream {
                        url: url.to_string(),
                        referer: NE_REFERER.to_string(),
                        cookie: cookie.map(|s| s.to_string()),
                        file_ext: ext,
                        quality_label: qlabel,
                        nominal_bitrate_kbps: (br / 1000).max(128),
                        is_trial,
                        ..Default::default()
                    });
                }
            }
        }
    }

    // Secondary: legacy player/url with br parameter
    let legacy_url = format!(
        "https://music.163.com/api/song/enhance/player/url?ids=[{sid}]&br={}",
        quality.bitrate_param()
    );
    if let Ok(json) = ne_get_json(&legacy_url, cookie).await {
        if let Some(d) = json.pointer("/data/0") {
            if let Some(url) = d.get("url").and_then(Value::as_str).filter(|u| u.starts_with("http")) {
                let br = d.get("br").and_then(Value::as_u64).unwrap_or(128_000) as u32;
                let ext = d
                    .get("type")
                    .and_then(Value::as_str)
                    .unwrap_or("mp3")
                    .to_ascii_lowercase();
                let is_trial = d.get("freeTrialInfo").is_some_and(|v| !v.is_null());
                return Ok(ResolvedAudioStream {
                    url: url.to_string(),
                    referer: NE_REFERER.to_string(),
                    cookie: cookie.map(|s| s.to_string()),
                    file_ext: ext,
                    quality_label: if is_trial { "VIP 试听".to_string() } else { quality.label().to_string() },
                    nominal_bitrate_kbps: (br / 1000).max(128),
                    is_trial,
                    ..Default::default()
                });
            }
        }
    }

    Err("该曲目在网易云需要 VIP 或暂无版权音源（可在设置登录黑胶 VIP 账号）".to_string())
}

/// Fetches exact NetEase YRC syllable-synced lyrics + Chinese translation directly by song ID!
pub async fn fetch_lyrics_by_id(raw_song_id: &str, cookie: Option<&str>) -> Option<ParsedLyrics> {
    let sid = strip_ne_id(raw_song_id);
    if sid.is_empty() || !sid.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let url = format!(
        "https://music.163.com/api/song/lyric?os=pc&id={sid}&lv=-1&kv=-1&tv=-1&yv=-1"
    );
    let json = ne_get_json(&url, cookie).await.ok()?;
    let tlyric = json
        .pointer("/tlyric/lyric")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty());

    if let Some(yrc) = json
        .pointer("/yrc/lyric")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
    {
        if let Some(mut parsed) = lyrics::parse_yrc_lyrics(yrc, tlyric) {
            parsed.source_name = "网易云逐字歌词 (YRC)".to_string();
            return Some(parsed);
        }
    }
    if let Some(lrc) = json
        .pointer("/lrc/lyric")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
    {
        if let Some(parsed) = lyrics::parse_lrc_lyrics(lrc, tlyric, "网易云歌词 (LRC)") {
            return Some(parsed);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn liked_music_playlist_detection_matches_special_type_and_titles() {
        assert!(is_liked_music_playlist("自定义歌单名", Some(5)));
        assert!(!is_liked_music_playlist("我喜欢的音乐", Some(0)));
        assert!(!is_liked_music_playlist("飙升榜", Some(10)));

        assert!(is_liked_music_playlist("我喜欢的音乐", None));
        assert!(is_liked_music_playlist("小明喜欢的音乐", None));
        assert!(is_liked_music_playlist("小美喜歡的音樂", None));
        assert!(is_liked_music_playlist("My Favorite Music", None));
        assert!(is_liked_music_playlist("Liked Songs", None));

        assert!(!is_liked_music_playlist("我不喜欢的音乐", None));
        assert!(!is_liked_music_playlist("华语流行热歌榜", None));
        assert!(!is_liked_music_playlist("   ", None));
    }

    #[test]
    fn parse_heartbeat_response_handles_song_info_direct_and_dedup() {
        let payload = json!({
            "code": 200,
            "message": "success",
            "data": [
                {
                    "id": 186016,
                    "recommended": false,
                    "songInfo": {
                        "id": 186016,
                        "name": "晴天",
                        "ar": [{"id": 6452, "name": "周杰伦"}],
                        "al": {
                            "id": 18905,
                            "name": "叶惠美",
                            "picUrl": "http://p1.music.126.net/abc/109951165.jpg"
                        },
                        "dt": 269000,
                        "fee": 1,
                        "privilege": {
                            "id": 186016,
                            "fee": 1,
                            "payed": 0,
                            "st": 0,
                            "pl": 320000,
                            "dl": 0
                        }
                    }
                },
                {
                    "id": 999999,
                    "recommended": true,
                    "songInfo": null
                },
                {
                    "id": 186016,
                    "recommended": true,
                    "songInfo": {
                        "id": 186016,
                        "name": "晴天 (duplicate)",
                        "ar": [{"name": "周杰伦"}],
                        "al": {"name": "叶惠美"},
                        "dt": 269000
                    }
                },
                {
                    "id": 27591651,
                    "recommended": true,
                    "privilege": {
                        "id": 27591651,
                        "fee": 0,
                        "st": 0,
                        "pl": 320000,
                        "dl": 320000
                    },
                    "songInfo": {
                        "id": 27591651,
                        "name": "夜曲",
                        "ar": [{"name": "周杰伦"}],
                        "al": {
                            "name": "十一月的萧邦",
                            "picUrl": "https://p2.music.126.net/def/209951165.jpg"
                        },
                        "dt": 226000,
                        "fee": 0
                    }
                },
                {
                    "id": 300123,
                    "name": "直出单曲",
                    "artists": [{"name": "测试歌手"}],
                    "album": {
                        "name": "测试专辑",
                        "picUrl": "https://p1.music.126.net/xyz/309951165.jpg"
                    },
                    "duration": 180000,
                    "fee": 0
                }
            ]
        });

        let tracks = parse_heartbeat_tracks_json(&payload).expect("parse heartbeat");
        assert_eq!(tracks.len(), 3);
        assert_eq!(tracks[0].id, "ne:186016");
        assert_eq!(tracks[0].name, "晴天");
        assert_eq!(tracks[0].artist_name, "周杰伦");
        assert_eq!(
            tracks[0].artwork_url.as_deref(),
            Some("https://p1.music.126.net/abc/109951165.jpg?param=480y480")
        );
        let access0 = inspect_ne_track_access(&tracks[0]);
        assert!(access0.requires_vip);
        assert_eq!(access0.play, NePlayAccess::Full);
        assert_eq!(access0.download, NeDownloadAccess::Restricted);

        assert_eq!(tracks[1].id, "ne:27591651");
        assert_eq!(tracks[1].name, "夜曲");
        let access1 = inspect_ne_track_access(&tracks[1]);
        assert!(!access1.requires_vip);
        assert_eq!(access1.play, NePlayAccess::Full);
        assert_eq!(access1.download, NeDownloadAccess::Downloadable);

        assert_eq!(tracks[2].id, "ne:300123");
        assert_eq!(tracks[2].name, "直出单曲");
        assert_eq!(tracks[2].artist_name, "测试歌手");
    }

    #[test]
    fn parse_heartbeat_response_handles_login_required_and_error_codes() {
        let unauth = json!({ "code": 301, "msg": "需要登录" });
        let err = parse_heartbeat_tracks_json(&unauth).unwrap_err();
        assert!(err.contains("请先登录网易云音乐账号"));

        let failed = json!({ "code": 400, "message": "参数错误" });
        let err2 = parse_heartbeat_tracks_json(&failed).unwrap_err();
        assert!(err2.contains("400"));
        assert!(err2.contains("参数错误"));
    }

    #[test]
    fn extract_liked_playlist_prefers_owned_special_type_5() {
        let playlists = json!({
            "code": 200,
            "playlist": [
                {
                    "id": 1111,
                    "name": "朋友喜欢的音乐",
                    "specialType": 5,
                    "creator": { "userId": 99999 }
                },
                {
                    "id": 2222,
                    "name": "我的红心歌单",
                    "specialType": 5,
                    "creator": { "userId": 42 }
                },
                {
                    "id": 3333,
                    "name": "通勤歌单",
                    "specialType": 0,
                    "creator": { "userId": 42 }
                }
            ]
        });
        assert_eq!(
            extract_liked_playlist_id_from_user_playlists(&playlists, 42).as_deref(),
            Some("2222")
        );
    }

    #[test]
    fn personal_fm_batch_dedup_excludes_both_prefixed_and_raw_ids() {
        let r1 = json!({
            "code": 200,
            "data": [
                { "id": 101, "name": "Song 101", "artists": [{"name": "A"}], "album": {"name": "Alb"}, "duration": 200000 },
                { "id": 102, "name": "Song 102", "artists": [{"name": "A"}], "album": {"name": "Alb"}, "duration": 200000 },
                { "id": 103, "name": "Song 103", "artists": [{"name": "A"}], "album": {"name": "Alb"}, "duration": 200000 }
            ]
        });
        let r2 = json!({
            "code": 200,
            "data": [
                { "id": 102, "name": "Song 102 dup", "artists": [{"name": "A"}], "album": {"name": "Alb"}, "duration": 200000 },
                { "id": 104, "name": "Song 104", "artists": [{"name": "B"}], "album": {"name": "Alb"}, "duration": 210000 },
                { "id": 105, "name": "Song 105", "artists": [{"name": "B"}], "album": {"name": "Alb"}, "duration": 210000 }
            ]
        });
        let r3 = json!({
            "code": 200,
            "data": [
                { "id": 105, "name": "Song 105 dup", "artists": [{"name": "B"}], "album": {"name": "Alb"}, "duration": 210000 },
                { "id": 106, "name": "Song 106", "artists": [{"name": "C"}], "album": {"name": "Alb"}, "duration": 220000 },
                { "id": 107, "name": "Song 107", "artists": [{"name": "C"}], "album": {"name": "Alb"}, "duration": 220000 }
            ]
        });

        let exclude = vec!["ne:101".to_string(), "103".to_string()];
        let mut seen = build_fm_seen_set(&exclude, 9);
        let mut out = Vec::new();

        assert_eq!(merge_fresh_fm_tracks(parse_personal_fm_response(&r1), &mut seen, &mut out), 1);
        assert_eq!(merge_fresh_fm_tracks(parse_personal_fm_response(&r2), &mut seen, &mut out), 2);
        assert_eq!(merge_fresh_fm_tracks(parse_personal_fm_response(&r3), &mut seen, &mut out), 2);

        let ids: Vec<&str> = out.iter().map(|t| t.id.as_str()).collect();
        assert_eq!(ids, vec!["ne:102", "ne:104", "ne:105", "ne:106", "ne:107"]);
    }

    #[test]
    fn fetch_heartbeat_rejects_empty_cookie_immediately() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("rt");
        let err = rt
            .block_on(fetch_heartbeat_tracks("ne:186016", "12345", None, ""))
            .unwrap_err();
        assert!(err.contains("请先登录网易云音乐账号"));
    }
}
