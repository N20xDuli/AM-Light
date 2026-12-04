use crate::am_agent::AgentTrackInput;
use crate::am_api::{EditorialItem, EditorialShelf, EditorialShelfKind};
use once_cell::sync::Lazy;
use percent_encoding::{utf8_percent_encode, AsciiSet, NON_ALPHANUMERIC};
use regex::Regex;
use reqwest::Method;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const SPOTIFY_API_BASE: &str = "https://api.spotify.com/v1";
const SPOTIFY_UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";
const SPOTIFY_CONNECT_MAX_URIS: usize = 100;
const SPOTIFY_DETAIL_MAX_TRACKS: usize = 300;
const SPOTIFY_SAVED_MAX_TRACKS: usize = 100;
const MAX_ALBUM_PAGES: usize = 40;

fn next_paginated_cursor(
    tracks_len: usize,
    pages_fetched: usize,
    max_pages: usize,
    next_url: Option<String>,
    seen_urls: &mut HashSet<String>,
) -> Option<String> {
    if tracks_len >= SPOTIFY_DETAIL_MAX_TRACKS || pages_fetched >= max_pages {
        return None;
    }
    let next = next_url.filter(|u| u.starts_with("https://"))?;
    if !seen_urls.insert(next.clone()) {
        return None;
    }
    Some(next)
}

const RFC3986_ENCODE_SET: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'_')
    .remove(b'.')
    .remove(b'~');

static SP_HTTP: Lazy<reqwest::Client> = Lazy::new(|| {
    reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(6))
        .timeout(Duration::from_secs(15))
        .pool_max_idle_per_host(16)
        .tcp_nodelay(true)
        .user_agent(SPOTIFY_UA)
        .build()
        .expect("spotify api http client")
});

static SPOTIFY_URL_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(
        r"(?i)https?://(?:open|play)\.spotify\.com/(?:intl-[a-z]{2}(?:-[a-z]{2})?/)?(?:embed/)?(?:user/[^/\s?#]+/)?(track|album|playlist|artist)/([0-9A-Za-z]{8,64})",
    )
    .expect("valid spotify url regex")
});

static SPOTIFY_URI_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"(?i)\bspotify:(?:user:[^:\s]+:)?(track|album|playlist|artist):([0-9A-Za-z]{8,64})\b")
        .expect("valid spotify uri regex")
});

static HTML_TAG_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"<[^>]+>").expect("valid html tag regex"));

// ============================================================================
// Public Types
// ============================================================================

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct SpotifyAccountInfo {
    pub logged_in: bool,
    pub user_id: String,
    pub display_name: String,
    pub product: String,
    pub is_premium: bool,
    pub country: String,
    pub message: String,
}

#[derive(Clone, Debug)]
pub struct SpotifyCard {
    pub id: String,
    pub kind: String, // "sp-playlist", "sp-album", "sp-artist", "sp-liked"
    pub title: String,
    pub subtitle: String,
    pub description: String,
    pub artwork_url: Option<String>,
    pub badge: Option<String>,
    pub track_input: Option<AgentTrackInput>,
}

#[derive(Clone, Debug)]
pub struct SpotifyDetail {
    pub id: String,
    pub kind: String,
    pub title: String,
    pub subtitle: String,
    pub description: String,
    pub artwork_url: Option<String>,
    pub tracks: Vec<AgentTrackInput>,
    pub related_albums: Vec<SpotifyCard>,
}

#[derive(Clone, Debug)]
pub struct SpotifyHomeBundle {
    pub shelves: Vec<EditorialShelf>,
    pub browse_shelves: Vec<EditorialShelf>,
    pub playlists: Vec<SpotifyCard>,
    pub albums: Vec<SpotifyCard>,
    pub songs: Vec<AgentTrackInput>,
}

#[derive(Clone, Debug, Default)]
pub struct SpotifySearchResult {
    pub songs: Vec<AgentTrackInput>,
    pub albums: Vec<SpotifyCard>,
    pub artists: Vec<SpotifyCard>,
    pub playlists: Vec<SpotifyCard>,
    pub direct_detail: Option<SpotifyDetail>,
}

// ============================================================================
// Token, Prefix & URI Helpers
// ============================================================================

/// Normalizes pasted or captured Spotify Bearer tokens (`Authorization: Bearer ...`, `Bearer ...`,
/// quoted strings, or raw token).
pub fn clean_bearer_token(raw: &str) -> Result<String, String> {
    let mut s = raw
        .trim()
        .trim_matches(|c| c == '"' || c == '\'' || c == '`')
        .trim();

    if let Some(rest) = strip_ascii_prefix_ignore_case(s, "authorization:") {
        s = rest.trim();
    }
    if let Some(rest) = strip_ascii_prefix_ignore_case(s, "bearer ") {
        s = rest.trim();
    }
    s = s
        .trim_matches(|c| c == '"' || c == '\'' || c == '`')
        .trim();

    if s.is_empty() {
        return Err(
            "未提供 Spotify 令牌，请在设置中点击「打开 Spotify 登录窗口」自动同步或粘贴 Bearer 令牌"
                .to_string(),
        );
    }
    if s.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err("Spotify 令牌格式无效（包含换行或空白字符），请重新同步或粘贴纯令牌".to_string());
    }
    Ok(s.to_string())
}

fn strip_ascii_prefix_ignore_case<'a>(s: &'a str, prefix: &str) -> Option<&'a str> {
    let n = prefix.len();
    if s.len() >= n && s.is_char_boundary(n) && s[..n].eq_ignore_ascii_case(prefix) {
        Some(&s[n..])
    } else {
        None
    }
}

/// Parses Spotify URLs (`https://open.spotify.com/...`, regional `/intl-xx/...`, legacy `/user/.../playlist/...`)
/// or Spotify URIs (`spotify:track:...`, `spotify:user:...:playlist:...`) into `(kind, id)` where
/// `kind` is one of `"track"`, `"album"`, `"playlist"`, `"artist"`.
pub fn parse_spotify_uri_or_url(raw: &str) -> Option<(String, String)> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(caps) = SPOTIFY_URL_RE.captures(trimmed) {
        let kind = caps.get(1)?.as_str().to_ascii_lowercase();
        let id = caps.get(2)?.as_str().to_string();
        return Some((kind, id));
    }
    if let Some(caps) = SPOTIFY_URI_RE.captures(trimmed) {
        let kind = caps.get(1)?.as_str().to_ascii_lowercase();
        let id = caps.get(2)?.as_str().to_string();
        return Some((kind, id));
    }
    None
}

/// Strips `sp:` / `sp-track:` / `sp-song:` / `spotify:<kind>:` prefixes from an ID.
pub fn strip_sp_prefix(id: &str) -> &str {
    let s = id.trim();
    s.strip_prefix("sp:")
        .or_else(|| s.strip_prefix("sp-track:"))
        .or_else(|| s.strip_prefix("sp-song:"))
        .or_else(|| s.strip_prefix("spotify:track:"))
        .or_else(|| s.strip_prefix("spotify:album:"))
        .or_else(|| s.strip_prefix("spotify:playlist:"))
        .or_else(|| s.strip_prefix("spotify:artist:"))
        .unwrap_or(s)
}

fn encode_query_component(raw: &str) -> String {
    utf8_percent_encode(raw, RFC3986_ENCODE_SET).to_string()
}

fn clean_html_description(raw: &str) -> String {
    let stripped = HTML_TAG_RE.replace_all(raw, "");
    stripped
        .replace("&amp;", "&")
        .replace("&quot;", "\"")
        .replace("&#x27;", "'")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .trim()
        .to_string()
}

fn pick_best_image(images: Option<&Value>) -> Option<String> {
    let arr = images?.as_array()?;
    let mut fallback: Option<String> = None;
    for img in arr {
        let Some(url) = img
            .get("url")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|u| u.starts_with("http://") || u.starts_with("https://"))
        else {
            continue;
        };
        let upgraded = if let Some(rest) = url.strip_prefix("http://") {
            format!("https://{rest}")
        } else {
            url.to_string()
        };
        let width = img.get("width").and_then(Value::as_u64).unwrap_or(0);
        if (300..=640).contains(&width) {
            return Some(upgraded);
        }
        if fallback.is_none() {
            fallback = Some(upgraded);
        }
    }
    fallback
}

fn format_followers_count(n: u64) -> String {
    if n >= 1_000_000 {
        format!("{:.1}M 关注者", n as f64 / 1_000_000.0)
    } else if n >= 10_000 {
        format!("{:.1} 万关注者", n as f64 / 10_000.0)
    } else if n > 0 {
        format!("{n} 关注者")
    } else {
        "Spotify 艺人".to_string()
    }
}

fn album_type_badge(album_type: &str) -> &'static str {
    match album_type.trim().to_ascii_lowercase().as_str() {
        "single" => "单曲",
        "compilation" => "合辑",
        _ => "专辑",
    }
}

// ============================================================================
// HTTP Transport & Error Formatting
// ============================================================================

fn map_spotify_http_error(status: u16, body: &str, retry_after: Option<&str>) -> String {
    let parsed = serde_json::from_str::<Value>(body).ok();
    let api_reason = parsed
        .as_ref()
        .and_then(|v| v.pointer("/error/reason"))
        .and_then(Value::as_str)
        .unwrap_or_default();
    let api_msg = parsed
        .as_ref()
        .and_then(|v| v.pointer("/error/message"))
        .and_then(Value::as_str)
        .unwrap_or_default();

    match status {
        401 => "Spotify 令牌已过期或无效，请在设置中点击「打开 Spotify 登录窗口」重新同步"
            .to_string(),
        403 => {
            if api_reason.eq_ignore_ascii_case("PREMIUM_REQUIRED")
                || api_msg.to_ascii_lowercase().contains("premium")
            {
                "Spotify Connect 远端播控需要 Premium 会员（Free 账号将自动回退至网页端控制）"
                    .to_string()
            } else if !api_msg.is_empty() {
                format!("Spotify API 权限受限 (403)：{api_msg}")
            } else {
                "Spotify API 拒绝访问 (403)：当前令牌缺少所需权限或该接口受限，请重新同步登录窗口"
                    .to_string()
            }
        }
        404 => {
            if api_reason.eq_ignore_ascii_case("NO_ACTIVE_DEVICE")
                || api_msg.to_ascii_lowercase().contains("no active device")
            {
                "未找到活跃的 Spotify 播放设备，请先打开 Spotify 网页窗口激活播放器".to_string()
            } else {
                "Spotify 目标资源不存在或已下架 (404)".to_string()
            }
        }
        429 => {
            if let Some(ra) = retry_after.filter(|s| !s.trim().is_empty()) {
                format!("Spotify API 请求过于频繁 (429 限流)，请等待 {ra} 秒后重试")
            } else {
                "Spotify API 请求过于频繁 (429 限流)，请稍候几秒再试".to_string()
            }
        }
        _ => {
            if !api_msg.is_empty() {
                format!("Spotify API 错误 (HTTP {status})：{api_msg}")
            } else {
                format!("Spotify API 请求失败 (HTTP {status})")
            }
        }
    }
}

async fn spotify_request_json(
    method: Method,
    url: &str,
    bearer_token: &str,
    body: Option<Value>,
) -> Result<Value, String> {
    let token = clean_bearer_token(bearer_token)?;
    let mut req = SP_HTTP
        .request(method.clone(), url)
        .header("Authorization", format!("Bearer {token}"))
        .header("Accept", "application/json");

    if let Some(json_body) = body {
        req = req.json(&json_body);
    } else if matches!(method, Method::PUT | Method::POST) {
        req = req.header("Content-Length", "0").body("");
    }

    let resp = req
        .send()
        .await
        .map_err(|e| format!("连接 Spotify API 失败，请检查网络或代理设置: {e}"))?;

    let status = resp.status().as_u16();
    let retry_after = resp
        .headers()
        .get("retry-after")
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);

    if status == 204 {
        return Ok(Value::Null);
    }

    let text = resp
        .text()
        .await
        .map_err(|e| format!("读取 Spotify API 响应失败: {e}"))?;

    if !(200..300).contains(&status) {
        return Err(map_spotify_http_error(
            status,
            &text,
            retry_after.as_deref(),
        ));
    }

    if text.trim().is_empty() {
        return Ok(Value::Null);
    }

    serde_json::from_str::<Value>(&text)
        .map_err(|e| format!("解析 Spotify API JSON 失败: {e}"))
}

async fn spotify_get_json(url: &str, bearer_token: &str) -> Result<Value, String> {
    spotify_request_json(Method::GET, url, bearer_token, None).await
}

fn is_auth_expired_err(err: &str) -> bool {
    err.contains("令牌已过期") || err.contains("未提供 Spotify 令牌") || err.contains("401")
}

// ============================================================================
// JSON Model Parsers
// ============================================================================

/// Parses a Spotify Track object (full or simplified inside an album) into `AgentTrackInput`
/// with canonical `"sp:<id>"` track IDs.
pub fn parse_spotify_track(
    v: &Value,
    fallback_album: Option<&str>,
    fallback_art: Option<&str>,
) -> Option<AgentTrackInput> {
    if !v.is_object() {
        return None;
    }
    if v.get("is_local").and_then(Value::as_bool) == Some(true) {
        return None;
    }
    // Skip non-track items like podcast episodes if they have a different type.
    if let Some(ty) = v.get("type").and_then(Value::as_str) {
        if !ty.eq_ignore_ascii_case("track") {
            return None;
        }
    }

    let raw_id = v
        .get("id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())?;
    let name = v
        .get("name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())?
        .to_string();

    let artist_name = v
        .get("artists")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|a| a.get("name").and_then(Value::as_str).map(str::trim))
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join(" / ")
        })
        .unwrap_or_default();

    let album_name = v
        .pointer("/album/name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or(fallback_album.map(str::trim).filter(|s| !s.is_empty()))
        .unwrap_or_default()
        .to_string();

    let artwork_url = pick_best_image(v.pointer("/album/images")).or_else(|| {
        fallback_art
            .map(str::trim)
            .filter(|u| u.starts_with("http://") || u.starts_with("https://"))
            .map(str::to_string)
    });

    let duration_sec = v
        .get("duration_ms")
        .and_then(Value::as_f64)
        .map(|ms| (ms / 1000.0).max(0.0))
        .unwrap_or(0.0);

    Some(AgentTrackInput {
        id: format!("sp:{raw_id}"),
        catalog_id: Some(raw_id.to_string()),
        kind: Some("sp-song".to_string()),
        name,
        artist_name,
        album_name,
        duration_sec,
        artwork_url,
        audio_traits: Vec::new(),
    })
}

pub fn parse_spotify_playlist_card(v: &Value) -> Option<SpotifyCard> {
    if !v.is_object() {
        return None;
    }
    let id = v
        .get("id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())?
        .to_string();
    let title = v
        .get("name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())?
        .to_string();
    let owner = v
        .pointer("/owner/display_name")
        .or_else(|| v.pointer("/owner/id"))
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("Spotify");
    let total = v
        .pointer("/tracks/total")
        .or_else(|| v.pointer("/items/total"))
        .and_then(Value::as_u64);
    let subtitle = match total {
        Some(n) if n > 0 => format!("{owner} · {n} 首"),
        _ => owner.to_string(),
    };
    let description = v
        .get("description")
        .and_then(Value::as_str)
        .map(clean_html_description)
        .unwrap_or_default();
    let artwork_url = pick_best_image(v.get("images"));

    Some(SpotifyCard {
        id,
        kind: "sp-playlist".to_string(),
        title,
        subtitle,
        description,
        artwork_url,
        badge: Some("歌单".to_string()),
        track_input: None,
    })
}

pub fn parse_spotify_album_card(v: &Value) -> Option<SpotifyCard> {
    if !v.is_object() {
        return None;
    }
    let id = v
        .get("id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())?
        .to_string();
    let title = v
        .get("name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())?
        .to_string();
    let artists = v
        .get("artists")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|a| a.get("name").and_then(Value::as_str).map(str::trim))
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join(" / ")
        })
        .unwrap_or_default();
    let year = v
        .get("release_date")
        .and_then(Value::as_str)
        .and_then(|s| s.get(..4))
        .unwrap_or_default();
    let subtitle = match (!artists.is_empty(), !year.is_empty()) {
        (true, true) => format!("{artists} · {year}"),
        (true, false) => artists,
        (false, true) => year.to_string(),
        (false, false) => "Spotify 专辑".to_string(),
    };
    let badge = album_type_badge(
        v.get("album_type")
            .and_then(Value::as_str)
            .unwrap_or("album"),
    );
    let total_tracks = v.get("total_tracks").and_then(Value::as_u64).unwrap_or(0);
    let description = if total_tracks > 0 {
        format!("{badge} · 共 {total_tracks} 首")
    } else {
        badge.to_string()
    };

    Some(SpotifyCard {
        id,
        kind: "sp-album".to_string(),
        title,
        subtitle,
        description,
        artwork_url: pick_best_image(v.get("images")),
        badge: Some(badge.to_string()),
        track_input: None,
    })
}

pub fn parse_spotify_artist_card(v: &Value) -> Option<SpotifyCard> {
    if !v.is_object() {
        return None;
    }
    let id = v
        .get("id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())?
        .to_string();
    let title = v
        .get("name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())?
        .to_string();
    let genres = v
        .get("genres")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .take(2)
                .collect::<Vec<_>>()
                .join(" / ")
        })
        .unwrap_or_default();
    let followers = v
        .pointer("/followers/total")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let subtitle = if !genres.is_empty() {
        genres
    } else {
        format_followers_count(followers)
    };
    let description = format_followers_count(followers);

    Some(SpotifyCard {
        id,
        kind: "sp-artist".to_string(),
        title,
        subtitle,
        description,
        artwork_url: pick_best_image(v.get("images")),
        badge: Some("艺人".to_string()),
        track_input: None,
    })
}

pub fn parse_account_info(v: &Value) -> SpotifyAccountInfo {
    let user_id = v
        .get("id")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_string();
    let display_name = v
        .get("display_name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| user_id.clone());
    let product = v
        .get("product")
        .and_then(Value::as_str)
        .unwrap_or("free")
        .trim()
        .to_string();
    let is_premium = product.eq_ignore_ascii_case("premium");
    let country = v
        .get("country")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_string();
    let logged_in = !user_id.is_empty();
    let plan_tag = if is_premium { "Premium" } else { "Free" };
    let message = if logged_in {
        if country.is_empty() {
            format!("已登录 Spotify · {display_name} ({plan_tag})")
        } else {
            format!("已登录 Spotify · {display_name} ({plan_tag} · {country})")
        }
    } else {
        "未获取到有效的 Spotify 账号信息".to_string()
    };

    SpotifyAccountInfo {
        logged_in,
        user_id,
        display_name,
        product,
        is_premium,
        country,
        message,
    }
}

pub fn parse_connect_devices(v: &Value) -> Vec<(String, String, bool)> {
    let Some(arr) = v.get("devices").and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for dev in arr {
        if dev.get("is_restricted").and_then(Value::as_bool) == Some(true) {
            continue;
        }
        let Some(id) = dev
            .get("id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let name = dev
            .get("name")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("Spotify Device")
            .to_string();
        let is_active = dev
            .get("is_active")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        out.push((id.to_string(), name, is_active));
    }
    out
}

pub fn parse_search_response(v: &Value) -> SpotifySearchResult {
    let songs = v
        .pointer("/tracks/items")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|it| parse_spotify_track(it, None, None))
                .collect()
        })
        .unwrap_or_default();

    let albums = v
        .pointer("/albums/items")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(parse_spotify_album_card)
                .collect()
        })
        .unwrap_or_default();

    let artists = v
        .pointer("/artists/items")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(parse_spotify_artist_card)
                .collect()
        })
        .unwrap_or_default();

    // Note: Spotify's search API frequently embeds `null` elements inside `playlists.items`.
    let playlists = v
        .pointer("/playlists/items")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter(|it| it.is_object())
                .filter_map(parse_spotify_playlist_card)
                .collect()
        })
        .unwrap_or_default();

    SpotifySearchResult {
        songs,
        albums,
        artists,
        playlists,
        direct_detail: None,
    }
}

fn card_to_editorial_item(card: &SpotifyCard) -> EditorialItem {
    EditorialItem {
        id: card.id.clone(),
        kind: card.kind.clone(),
        play_kind: card.kind.clone(),
        title: card.title.clone(),
        subtitle: card.subtitle.clone(),
        badge: card.badge.clone().unwrap_or_else(|| "Spotify".to_string()),
        artwork_url: card.artwork_url.clone().unwrap_or_default(),
        motion_video_url: None,
        motion_tall_video_url: None,
        storefront: "sp".to_string(),
    }
}

fn track_to_editorial_item(track: &AgentTrackInput, badge: &str) -> EditorialItem {
    EditorialItem {
        id: track.id.clone(),
        kind: "sp-song".to_string(),
        play_kind: "sp-song".to_string(),
        title: track.name.clone(),
        subtitle: if track.album_name.is_empty() {
            track.artist_name.clone()
        } else {
            format!("{} · {}", track.artist_name, track.album_name)
        },
        badge: badge.to_string(),
        artwork_url: track.artwork_url.clone().unwrap_or_default(),
        motion_video_url: None,
        motion_tall_video_url: None,
        storefront: "sp".to_string(),
    }
}

fn liked_songs_virtual_card(count: Option<usize>, artwork_url: Option<String>) -> SpotifyCard {
    let subtitle = match count {
        Some(n) if n > 0 => format!("已收藏 {n} 首喜爱歌曲"),
        _ => "你的 Spotify 喜爱歌曲".to_string(),
    };
    SpotifyCard {
        id: "liked".to_string(),
        kind: "sp-liked".to_string(),
        title: "已点赞的歌曲".to_string(),
        subtitle,
        description: "你在 Spotify 收藏的所有喜爱单曲".to_string(),
        artwork_url,
        badge: Some("喜欢".to_string()),
        track_input: None,
    }
}

fn parse_wrapped_tracks(v: &Value, wrapper_keys: &[&str]) -> Vec<AgentTrackInput> {
    let Some(items) = v.get("items").and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut out = Vec::with_capacity(items.len());
    for entry in items {
        let mut parsed = None;
        for key in wrapper_keys {
            if let Some(inner) = entry.get(*key) {
                parsed = parse_spotify_track(inner, None, None);
                if parsed.is_some() {
                    break;
                }
            }
        }
        if parsed.is_none() {
            parsed = parse_spotify_track(entry, None, None);
        }
        if let Some(tr) = parsed {
            out.push(tr);
        }
    }
    out
}

fn pseudo_shuffle_tracks(tracks: &mut [AgentTrackInput]) {
    if tracks.len() <= 1 {
        return;
    }
    let mut seed = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0x9e37_79b9_7f4a_7c15);
    if seed == 0 {
        seed = 0x9e37_79b9_7f4a_7c15;
    }
    for i in (1..tracks.len()).rev() {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        let j = (seed as usize) % (i + 1);
        tracks.swap(i, j);
    }
}

// ============================================================================
// Public Spotify Web API Operations
// ============================================================================

pub async fn verify_account(bearer_token: &str) -> Result<SpotifyAccountInfo, String> {
    let url = format!("{SPOTIFY_API_BASE}/me");
    let json = spotify_get_json(&url, bearer_token).await?;
    let info = parse_account_info(&json);
    if !info.logged_in {
        return Err("Spotify 账号验证失败：响应缺少用户 ID".to_string());
    }
    Ok(info)
}

pub async fn fetch_user_library_playlists(bearer_token: &str) -> Result<Vec<SpotifyCard>, String> {
    let url = format!("{SPOTIFY_API_BASE}/me/playlists?limit=50");
    let json = spotify_get_json(&url, bearer_token).await?;
    let mut cards = vec![liked_songs_virtual_card(None, None)];
    if let Some(items) = json.get("items").and_then(Value::as_array) {
        for item in items {
            if let Some(card) = parse_spotify_playlist_card(item) {
                cards.push(card);
            }
        }
    }
    Ok(cards)
}

pub async fn fetch_user_library_albums(bearer_token: &str) -> Result<Vec<SpotifyCard>, String> {
    let url = format!("{SPOTIFY_API_BASE}/me/albums?limit=50");
    let json = spotify_get_json(&url, bearer_token).await?;
    let mut cards = Vec::new();
    if let Some(items) = json.get("items").and_then(Value::as_array) {
        for item in items {
            let alb = item.get("album").unwrap_or(item);
            if let Some(card) = parse_spotify_album_card(alb) {
                cards.push(card);
            }
        }
    }
    Ok(cards)
}

pub async fn fetch_user_library_artists(bearer_token: &str) -> Result<Vec<SpotifyCard>, String> {
    let follow_url = format!("{SPOTIFY_API_BASE}/me/following?type=artist&limit=50");
    match spotify_get_json(&follow_url, bearer_token).await {
        Ok(json) => {
            let mut cards = Vec::new();
            if let Some(items) = json.pointer("/artists/items").and_then(Value::as_array) {
                for item in items {
                    if let Some(card) = parse_spotify_artist_card(item) {
                        cards.push(card);
                    }
                }
            }
            if !cards.is_empty() {
                return Ok(cards);
            }
        }
        Err(e) if is_auth_expired_err(&e) => return Err(e),
        Err(_) => {}
    }

    // Graceful fallback to user's top artists if `user-follow-read` scope is missing or empty.
    let top_url = format!("{SPOTIFY_API_BASE}/me/top/artists?limit=20&time_range=medium_term");
    match spotify_get_json(&top_url, bearer_token).await {
        Ok(json) => {
            let cards = json
                .get("items")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(parse_spotify_artist_card)
                        .collect()
                })
                .unwrap_or_default();
            Ok(cards)
        }
        Err(e) if is_auth_expired_err(&e) => Err(e),
        Err(_) => Ok(Vec::new()),
    }
}

pub async fn fetch_user_saved_tracks(bearer_token: &str) -> Result<Vec<AgentTrackInput>, String> {
    let mut tracks = Vec::new();
    let mut offset = 0usize;

    while tracks.len() < SPOTIFY_SAVED_MAX_TRACKS {
        let url = format!("{SPOTIFY_API_BASE}/me/tracks?limit=50&offset={offset}");
        let json = spotify_get_json(&url, bearer_token).await?;
        let batch = parse_wrapped_tracks(&json, &["track", "item"]);
        let count = batch.len();
        tracks.extend(batch);
        let has_next = json
            .get("next")
            .and_then(Value::as_str)
            .is_some_and(|s| !s.is_empty());
        if count == 0 || !has_next {
            break;
        }
        offset += 50;
    }

    Ok(tracks)
}

pub async fn fetch_home_bundle(bearer_token: &str) -> Result<SpotifyHomeBundle, String> {
    // Validate token format upfront before fanning out requests.
    let clean_tok = clean_bearer_token(bearer_token)?;

    let playlists_url = format!("{SPOTIFY_API_BASE}/me/playlists?limit=20");
    let saved_url = format!("{SPOTIFY_API_BASE}/me/tracks?limit=25");
    let recent_url = format!("{SPOTIFY_API_BASE}/me/player/recently-played?limit=20");
    let albums_url = format!("{SPOTIFY_API_BASE}/me/albums?limit=20");
    let top_tracks_url = format!("{SPOTIFY_API_BASE}/me/top/tracks?limit=20&time_range=short_term");
    let top_artists_url =
        format!("{SPOTIFY_API_BASE}/me/top/artists?limit=12&time_range=short_term");
    let new_releases_url = format!("{SPOTIFY_API_BASE}/browse/new-releases?limit=20");

    let (
        playlists_res,
        saved_res,
        recent_res,
        albums_res,
        top_tracks_res,
        top_artists_res,
        new_releases_res,
    ) = tokio::join!(
        spotify_get_json(&playlists_url, &clean_tok),
        spotify_get_json(&saved_url, &clean_tok),
        spotify_get_json(&recent_url, &clean_tok),
        spotify_get_json(&albums_url, &clean_tok),
        spotify_get_json(&top_tracks_url, &clean_tok),
        spotify_get_json(&top_artists_url, &clean_tok),
        spotify_get_json(&new_releases_url, &clean_tok),
    );

    // If every single core endpoint rejected the token with 401, bubble up the auth error cleanly.
    let core_results = [&playlists_res, &saved_res, &recent_res, &albums_res];
    if core_results.iter().all(|r| r.is_err()) {
        if let Some(Err(auth_err)) = core_results
            .iter()
            .find(|r| r.as_ref().err().is_some_and(|e| is_auth_expired_err(e)))
        {
            return Err(auth_err.clone());
        }
    }

    let saved_tracks = saved_res
        .as_ref()
        .map(|v| parse_wrapped_tracks(v, &["track", "item"]))
        .unwrap_or_default();
    let saved_total = saved_res
        .as_ref()
        .ok()
        .and_then(|v| v.get("total").and_then(Value::as_u64))
        .map(|n| n as usize)
        .or_else(|| {
            if saved_tracks.is_empty() {
                None
            } else {
                Some(saved_tracks.len())
            }
        });

    let mut playlists = Vec::new();
    let liked_art = saved_tracks.first().and_then(|t| t.artwork_url.clone());
    if !saved_tracks.is_empty() || playlists_res.is_ok() {
        playlists.push(liked_songs_virtual_card(saved_total, liked_art));
    }
    if let Ok(v) = &playlists_res {
        if let Some(items) = v.get("items").and_then(Value::as_array) {
            for item in items {
                if let Some(card) = parse_spotify_playlist_card(item) {
                    playlists.push(card);
                }
            }
        }
    }

    let recent_tracks = recent_res
        .as_ref()
        .map(|v| parse_wrapped_tracks(v, &["track"]))
        .unwrap_or_default();

    let top_tracks = top_tracks_res
        .as_ref()
        .map(|v| parse_wrapped_tracks(v, &["track"]))
        .unwrap_or_default();

    let albums: Vec<SpotifyCard> = albums_res
        .as_ref()
        .ok()
        .and_then(|v| v.get("items").and_then(Value::as_array))
        .map(|arr| {
            arr.iter()
                .filter_map(|it| parse_spotify_album_card(it.get("album").unwrap_or(it)))
                .collect()
        })
        .unwrap_or_default();

    let top_artists: Vec<SpotifyCard> = top_artists_res
        .as_ref()
        .ok()
        .and_then(|v| v.get("items").and_then(Value::as_array))
        .map(|arr| {
            arr.iter()
                .filter_map(parse_spotify_artist_card)
                .collect()
        })
        .unwrap_or_default();

    let new_release_albums: Vec<SpotifyCard> = new_releases_res
        .as_ref()
        .ok()
        .and_then(|v| v.pointer("/albums/items").and_then(Value::as_array))
        .map(|arr| {
            arr.iter()
                .filter_map(parse_spotify_album_card)
                .collect()
        })
        .unwrap_or_default();

    // Deduplicated song pool for quick playback.
    let mut songs = Vec::new();
    let mut seen_ids = HashSet::new();
    for tr in recent_tracks
        .iter()
        .chain(top_tracks.iter())
        .chain(saved_tracks.iter())
    {
        if seen_ids.insert(tr.id.clone()) {
            songs.push(tr.clone());
        }
    }

    // Build Home shelves.
    let mut shelves = Vec::new();
    if !playlists.is_empty() {
        shelves.push(EditorialShelf {
            title: "我的 Spotify 歌单".to_string(),
            subtitle: "已同步你的喜爱歌曲与个人歌单（实验性）".to_string(),
            kind: EditorialShelfKind::HomeTopPicks,
            items: playlists.iter().take(12).map(card_to_editorial_item).collect(),
        });
    }

    if !recent_tracks.is_empty() {
        let mut uniq_recent = Vec::new();
        let mut rseen = HashSet::new();
        for tr in &recent_tracks {
            if rseen.insert(tr.id.clone()) {
                uniq_recent.push(track_to_editorial_item(tr, "最近播放"));
            }
            if uniq_recent.len() >= 12 {
                break;
            }
        }
        shelves.push(EditorialShelf {
            title: "最近播放".to_string(),
            subtitle: "继续收听你最近在 Spotify 播放过的单曲".to_string(),
            kind: EditorialShelfKind::TrackGrid,
            items: uniq_recent,
        });
    }

    if !top_tracks.is_empty() {
        shelves.push(EditorialShelf {
            title: "近期常听单曲".to_string(),
            subtitle: "根据你近期的 Spotify 听歌记录整理".to_string(),
            kind: EditorialShelfKind::TrackGrid,
            items: top_tracks
                .iter()
                .take(12)
                .map(|t| track_to_editorial_item(t, "常听"))
                .collect(),
        });
    } else if !saved_tracks.is_empty() {
        shelves.push(EditorialShelf {
            title: "已点赞的歌曲".to_string(),
            subtitle: "来自你的 Spotify 喜爱曲库".to_string(),
            kind: EditorialShelfKind::TrackGrid,
            items: saved_tracks
                .iter()
                .take(12)
                .map(|t| track_to_editorial_item(t, "喜欢"))
                .collect(),
        });
    }

    if !albums.is_empty() {
        shelves.push(EditorialShelf {
            title: "收藏的专辑".to_string(),
            subtitle: "你的 Spotify 专辑资料库".to_string(),
            kind: EditorialShelfKind::SquareShelf,
            items: albums.iter().take(12).map(card_to_editorial_item).collect(),
        });
    }

    if !top_artists.is_empty() {
        shelves.push(EditorialShelf {
            title: "常听艺人".to_string(),
            subtitle: "点击进入艺人主页查看热门歌曲与专辑".to_string(),
            kind: EditorialShelfKind::SquareShelf,
            items: top_artists
                .iter()
                .take(12)
                .map(card_to_editorial_item)
                .collect(),
        });
    }

    // Build Browse shelves (gracefully degrades if `browse/new-releases` returns 403/404).
    let mut browse_shelves = Vec::new();
    if !new_release_albums.is_empty() {
        browse_shelves.push(EditorialShelf {
            title: "最新发行".to_string(),
            subtitle: "Spotify 全球新碟与最新单曲".to_string(),
            kind: EditorialShelfKind::NewFeatureHero,
            items: new_release_albums
                .iter()
                .take(12)
                .map(card_to_editorial_item)
                .collect(),
        });
    }
    if !top_artists.is_empty() {
        browse_shelves.push(EditorialShelf {
            title: "推荐关注艺人".to_string(),
            subtitle: "探索你喜爱艺人的完整发行目录".to_string(),
            kind: EditorialShelfKind::SquareShelf,
            items: top_artists
                .iter()
                .take(12)
                .map(card_to_editorial_item)
                .collect(),
        });
    }
    if !albums.is_empty() {
        browse_shelves.push(EditorialShelf {
            title: "曲库精选专辑".to_string(),
            subtitle: "来自你收藏的专辑与单曲".to_string(),
            kind: EditorialShelfKind::SquareShelf,
            items: albums.iter().take(12).map(card_to_editorial_item).collect(),
        });
    }
    if browse_shelves.is_empty() && !playlists.is_empty() {
        browse_shelves.push(EditorialShelf {
            title: "精选歌单".to_string(),
            subtitle: "Spotify 歌单精选".to_string(),
            kind: EditorialShelfKind::SquareShelf,
            items: playlists.iter().take(12).map(card_to_editorial_item).collect(),
        });
    }

    Ok(SpotifyHomeBundle {
        shelves,
        browse_shelves,
        playlists,
        albums,
        songs,
    })
}

pub async fn fetch_radio_tracks(bearer_token: &str) -> Result<Vec<AgentTrackInput>, String> {
    let clean_tok = clean_bearer_token(bearer_token)?;
    let top_url = format!("{SPOTIFY_API_BASE}/me/top/tracks?limit=25&time_range=short_term");
    let recent_url = format!("{SPOTIFY_API_BASE}/me/player/recently-played?limit=20");
    let saved_url = format!("{SPOTIFY_API_BASE}/me/tracks?limit=30");
    let top_artists_url =
        format!("{SPOTIFY_API_BASE}/me/top/artists?limit=3&time_range=short_term");

    let (top_res, recent_res, saved_res, artists_res) = tokio::join!(
        spotify_get_json(&top_url, &clean_tok),
        spotify_get_json(&recent_url, &clean_tok),
        spotify_get_json(&saved_url, &clean_tok),
        spotify_get_json(&top_artists_url, &clean_tok),
    );

    if top_res.is_err() && recent_res.is_err() && saved_res.is_err() {
        for r in [&top_res, &recent_res, &saved_res] {
            if let Err(e) = r {
                if is_auth_expired_err(e) {
                    return Err(e.clone());
                }
            }
        }
    }

    let mut tracks = Vec::new();
    let mut seen = HashSet::new();
    let mut push_unique = |list: Vec<AgentTrackInput>| {
        for tr in list {
            if seen.insert(tr.id.clone()) {
                tracks.push(tr);
            }
        }
    };

    if let Ok(v) = top_res {
        push_unique(parse_wrapped_tracks(&v, &["track"]));
    }
    if let Ok(v) = recent_res {
        push_unique(parse_wrapped_tracks(&v, &["track"]));
    }
    if let Ok(v) = saved_res {
        push_unique(parse_wrapped_tracks(&v, &["track", "item"]));
    }

    // Mix in top tracks from user's favorite artists to make radio feel fresh.
    if let Ok(v) = artists_res {
        if let Some(arr) = v.get("items").and_then(Value::as_array) {
            for art in arr.iter().take(2) {
                if let Some(aid) = art.get("id").and_then(Value::as_str).filter(|s| !s.is_empty()) {
                    let url = format!("{SPOTIFY_API_BASE}/artists/{aid}/top-tracks");
                    if let Ok(tv) = spotify_get_json(&url, &clean_tok).await {
                        if let Some(tarr) = tv.get("tracks").and_then(Value::as_array) {
                            let parsed: Vec<AgentTrackInput> = tarr
                                .iter()
                                .filter_map(|t| parse_spotify_track(t, None, None))
                                .collect();
                            push_unique(parsed);
                        }
                    }
                }
            }
        }
    }

    if tracks.is_empty() {
        return Err("未能获取 Spotify 随心听曲目，请确认账号已有收藏或听歌记录".to_string());
    }

    pseudo_shuffle_tracks(&mut tracks);
    tracks.truncate(40);
    Ok(tracks)
}

pub async fn search(query: &str, bearer_token: &str) -> Result<SpotifySearchResult, String> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return Ok(SpotifySearchResult::default());
    }
    let clean_tok = clean_bearer_token(bearer_token)?;

    // Direct URI / URL resolution (pasted `open.spotify.com/...` or `spotify:...`).
    if let Some((kind, id)) = parse_spotify_uri_or_url(trimmed) {
        if kind == "track" {
            let url = format!("{SPOTIFY_API_BASE}/tracks/{id}");
            let json = spotify_get_json(&url, &clean_tok).await?;
            let mut result = SpotifySearchResult::default();
            if let Some(track) = parse_spotify_track(&json, None, None) {
                if let Some(alb) = json.get("album").and_then(parse_spotify_album_card) {
                    result.albums.push(alb);
                }
                result.songs.push(track);
                return Ok(result);
            }
            return Err("无法解析该 Spotify 歌曲链接".to_string());
        } else {
            let sp_kind = match kind.as_str() {
                "album" => "sp-album",
                "playlist" => "sp-playlist",
                "artist" => "sp-artist",
                _ => "sp-playlist",
            };
            let detail = fetch_detail(sp_kind, &id, &clean_tok).await?;
            return Ok(SpotifySearchResult {
                songs: detail.tracks.clone(),
                albums: detail.related_albums.clone(),
                artists: Vec::new(),
                playlists: Vec::new(),
                direct_detail: Some(detail),
            });
        }
    }

    let encoded_q = encode_query_component(trimmed);
    let url = format!(
        "{SPOTIFY_API_BASE}/search?q={encoded_q}&type=track,album,artist,playlist&limit=20"
    );
    let json = spotify_get_json(&url, &clean_tok).await?;
    Ok(parse_search_response(&json))
}

pub async fn fetch_detail(
    kind: &str,
    id: &str,
    bearer_token: &str,
) -> Result<SpotifyDetail, String> {
    let clean_tok = clean_bearer_token(bearer_token)?;
    let norm_kind = kind.trim().to_ascii_lowercase();
    let clean_id = strip_sp_prefix(id);

    if norm_kind == "sp-liked" || norm_kind == "liked" || clean_id.eq_ignore_ascii_case("liked") {
        let tracks = fetch_user_saved_tracks(&clean_tok).await?;
        let artwork_url = tracks.first().and_then(|t| t.artwork_url.clone());
        return Ok(SpotifyDetail {
            id: "liked".to_string(),
            kind: "sp-liked".to_string(),
            title: "已点赞的歌曲".to_string(),
            subtitle: format!("Spotify 喜爱歌曲 · {} 首", tracks.len()),
            description: "你在 Spotify 收藏的喜爱歌曲曲库".to_string(),
            artwork_url,
            tracks,
            related_albums: Vec::new(),
        });
    }

    if clean_id.is_empty() {
        return Err("Spotify 资源 ID 为空".to_string());
    }

    match norm_kind.as_str() {
        "sp-playlist" | "playlist" => {
            let url = format!("{SPOTIFY_API_BASE}/playlists/{clean_id}");
            let json = spotify_get_json(&url, &clean_tok).await?;
            let title = json
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("Spotify 歌单")
                .to_string();
            let owner = json
                .pointer("/owner/display_name")
                .or_else(|| json.pointer("/owner/id"))
                .and_then(Value::as_str)
                .unwrap_or("Spotify");
            let description = json
                .get("description")
                .and_then(Value::as_str)
                .map(clean_html_description)
                .unwrap_or_default();
            let artwork_url = pick_best_image(json.get("images"));

            let tracks_obj = json.get("tracks").or_else(|| json.get("items"));
            let mut tracks = tracks_obj
                .map(|t| parse_wrapped_tracks(t, &["track", "item"]))
                .unwrap_or_default();
            let mut next_url = tracks_obj
                .and_then(|t| t.get("next"))
                .and_then(Value::as_str)
                .map(str::to_string);
            let mut pages_fetched = 0usize;
            let mut seen_next = HashSet::new();

            while let Some(next) = next_paginated_cursor(
                tracks.len(),
                pages_fetched,
                MAX_ALBUM_PAGES,
                next_url.take(),
                &mut seen_next,
            ) {
                pages_fetched += 1;
                match spotify_get_json(&next, &clean_tok).await {
                    Ok(page) => {
                        let batch = parse_wrapped_tracks(&page, &["track", "item"]);
                        if batch.is_empty() {
                            break;
                        }
                        tracks.extend(batch);
                        next_url = page
                            .get("next")
                            .and_then(Value::as_str)
                            .map(str::to_string);
                    }
                    Err(_) => break,
                }
            }

            let total_reported = tracks_obj
                .and_then(|t| t.get("total"))
                .and_then(Value::as_u64)
                .unwrap_or(tracks.len() as u64);

            Ok(SpotifyDetail {
                id: clean_id.to_string(),
                kind: "sp-playlist".to_string(),
                title,
                subtitle: format!("{owner} · {total_reported} 首"),
                description,
                artwork_url,
                tracks,
                related_albums: Vec::new(),
            })
        }
        "sp-album" | "album" => {
            let url = format!("{SPOTIFY_API_BASE}/albums/{clean_id}");
            let json = spotify_get_json(&url, &clean_tok).await?;
            let title = json
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("Spotify 专辑")
                .to_string();
            let artists = json
                .get("artists")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(|a| a.get("name").and_then(Value::as_str))
                        .collect::<Vec<_>>()
                        .join(" / ")
                })
                .unwrap_or_default();
            let release_date = json
                .get("release_date")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let label = json
                .get("label")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let artwork_url = pick_best_image(json.get("images"));

            let mut tracks = Vec::new();
            let tracks_obj = json.get("tracks");
            if let Some(items) = tracks_obj
                .and_then(|t| t.get("items"))
                .and_then(Value::as_array)
            {
                for item in items {
                    if let Some(tr) = parse_spotify_track(item, Some(&title), artwork_url.as_deref())
                    {
                        tracks.push(tr);
                    }
                }
            }
            let mut next_url = tracks_obj
                .and_then(|t| t.get("next"))
                .and_then(Value::as_str)
                .map(str::to_string);
            let mut pages_fetched = 0usize;
            let mut seen_next = HashSet::new();
            while let Some(next) = next_paginated_cursor(
                tracks.len(),
                pages_fetched,
                MAX_ALBUM_PAGES,
                next_url.take(),
                &mut seen_next,
            ) {
                pages_fetched += 1;
                match spotify_get_json(&next, &clean_tok).await {
                    Ok(page) => {
                        let Some(items) = page.get("items").and_then(Value::as_array) else {
                            break;
                        };
                        if items.is_empty() {
                            break;
                        }
                        for item in items {
                            if let Some(tr) =
                                parse_spotify_track(item, Some(&title), artwork_url.as_deref())
                            {
                                tracks.push(tr);
                            }
                        }
                        next_url = page
                            .get("next")
                            .and_then(Value::as_str)
                            .map(str::to_string);
                    }
                    Err(_) => break,
                }
            }

            let subtitle = match (!artists.is_empty(), !release_date.is_empty()) {
                (true, true) => format!("{artists} · {release_date}"),
                (true, false) => artists,
                (false, true) => release_date.to_string(),
                (false, false) => format!("{} 首曲目", tracks.len()),
            };
            let description = if !label.is_empty() {
                format!("{label} · {} 首曲目", tracks.len())
            } else {
                format!("共 {} 首曲目", tracks.len())
            };

            Ok(SpotifyDetail {
                id: clean_id.to_string(),
                kind: "sp-album".to_string(),
                title,
                subtitle,
                description,
                artwork_url,
                tracks,
                related_albums: Vec::new(),
            })
        }
        "sp-artist" | "artist" => {
            let artist_url = format!("{SPOTIFY_API_BASE}/artists/{clean_id}");
            let top_url = format!("{SPOTIFY_API_BASE}/artists/{clean_id}/top-tracks");
            let albums_url = format!(
                "{SPOTIFY_API_BASE}/artists/{clean_id}/albums?include_groups=album,single&limit=20"
            );

            let (artist_res, top_res, albums_res) = tokio::join!(
                spotify_get_json(&artist_url, &clean_tok),
                spotify_get_json(&top_url, &clean_tok),
                spotify_get_json(&albums_url, &clean_tok),
            );
            let artist_json = artist_res?;
            let title = artist_json
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("Spotify 艺人")
                .to_string();
            let followers = artist_json
                .pointer("/followers/total")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            let genres = artist_json
                .get("genres")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(Value::as_str)
                        .take(3)
                        .collect::<Vec<_>>()
                        .join(" · ")
                })
                .unwrap_or_default();
            let artwork_url = pick_best_image(artist_json.get("images"));

            let tracks: Vec<AgentTrackInput> = top_res
                .ok()
                .and_then(|v| v.get("tracks").and_then(Value::as_array).cloned())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|t| parse_spotify_track(t, None, artwork_url.as_deref()))
                        .collect()
                })
                .unwrap_or_default();

            let mut related_albums = Vec::new();
            let mut seen_album_names = HashSet::new();
            if let Ok(v) = albums_res {
                if let Some(arr) = v.get("items").and_then(Value::as_array) {
                    for item in arr {
                        if let Some(card) = parse_spotify_album_card(item) {
                            let dedup_key = format!(
                                "{}::{}",
                                card.title.to_ascii_lowercase(),
                                card.badge.as_deref().unwrap_or("")
                            );
                            if seen_album_names.insert(dedup_key) {
                                related_albums.push(card);
                            }
                        }
                    }
                }
            }

            let subtitle = if !genres.is_empty() {
                format!("{} · {genres}", format_followers_count(followers))
            } else {
                format_followers_count(followers)
            };

            Ok(SpotifyDetail {
                id: clean_id.to_string(),
                kind: "sp-artist".to_string(),
                title,
                subtitle,
                description: format!("热门歌曲 {} 首 · 专辑与单曲 {} 张", tracks.len(), related_albums.len()),
                artwork_url,
                tracks,
                related_albums,
            })
        }
        "sp-song" | "sp-track" | "track" => {
            let url = format!("{SPOTIFY_API_BASE}/tracks/{clean_id}");
            let json = spotify_get_json(&url, &clean_tok).await?;
            let track = parse_spotify_track(&json, None, None)
                .ok_or_else(|| "解析 Spotify 单曲详情失败".to_string())?;
            Ok(SpotifyDetail {
                id: clean_id.to_string(),
                kind: "sp-song".to_string(),
                title: track.name.clone(),
                subtitle: track.artist_name.clone(),
                description: track.album_name.clone(),
                artwork_url: track.artwork_url.clone(),
                tracks: vec![track],
                related_albums: Vec::new(),
            })
        }
        _ => Err(format!("不支持的 Spotify 详情类型: {kind}")),
    }
}

// ============================================================================
// Spotify Connect API
// ============================================================================

pub async fn fetch_connect_devices(
    bearer_token: &str,
) -> Result<Vec<(String, String, bool)>, String> {
    let url = format!("{SPOTIFY_API_BASE}/me/player/devices");
    let json = spotify_get_json(&url, bearer_token).await?;
    Ok(parse_connect_devices(&json))
}

fn append_device_query(base_url: &str, device_id: Option<&str>) -> String {
    match device_id.map(str::trim).filter(|s| !s.is_empty()) {
        Some(dev) => {
            let sep = if base_url.contains('?') { '&' } else { '?' };
            format!("{base_url}{sep}device_id={}", encode_query_component(dev))
        }
        None => base_url.to_string(),
    }
}

pub async fn connect_play_uris(
    bearer_token: &str,
    device_id: Option<&str>,
    uris: &[String],
    offset_index: usize,
) -> Result<(), String> {
    if uris.is_empty() {
        return Err("Spotify 播放 URI 列表为空".to_string());
    }

    let normalized: Vec<String> = uris
        .iter()
        .filter_map(|raw| {
            let s = raw.trim();
            if s.is_empty() {
                return None;
            }
            if s.starts_with("spotify:") {
                Some(s.to_string())
            } else {
                let clean = strip_sp_prefix(s);
                if clean.is_empty() {
                    None
                } else {
                    Some(format!("spotify:track:{clean}"))
                }
            }
        })
        .collect();

    if normalized.is_empty() {
        return Err("未找到有效的 Spotify 曲目 URI".to_string());
    }

    let clamped_offset = offset_index.min(normalized.len() - 1);
    let (window_uris, rel_offset) = if normalized.len() > SPOTIFY_CONNECT_MAX_URIS {
        let start = clamped_offset.saturating_sub(10);
        let end = (start + SPOTIFY_CONNECT_MAX_URIS).min(normalized.len());
        (normalized[start..end].to_vec(), clamped_offset - start)
    } else {
        (normalized, clamped_offset)
    };

    let url = append_device_query(&format!("{SPOTIFY_API_BASE}/me/player/play"), device_id);
    let payload = json!({
        "uris": window_uris,
        "offset": { "position": rel_offset }
    });
    let _ = spotify_request_json(Method::PUT, &url, bearer_token, Some(payload)).await?;
    Ok(())
}

pub async fn connect_control(
    bearer_token: &str,
    device_id: Option<&str>,
    action: &str,
    value: Option<f64>,
) -> Result<(), String> {
    let act = action.trim().to_ascii_lowercase();
    match act.as_str() {
        "play" => {
            let url = append_device_query(&format!("{SPOTIFY_API_BASE}/me/player/play"), device_id);
            let _ = spotify_request_json(Method::PUT, &url, bearer_token, None).await?;
            Ok(())
        }
        "pause" | "stop" => {
            let url =
                append_device_query(&format!("{SPOTIFY_API_BASE}/me/player/pause"), device_id);
            let _ = spotify_request_json(Method::PUT, &url, bearer_token, None).await?;
            Ok(())
        }
        "toggle" => {
            let state_url = format!("{SPOTIFY_API_BASE}/me/player");
            let playing = spotify_get_json(&state_url, bearer_token)
                .await
                .ok()
                .and_then(|v| v.get("is_playing").and_then(Value::as_bool))
                .unwrap_or(false);
            let sub = if playing { "pause" } else { "play" };
            let url = append_device_query(&format!("{SPOTIFY_API_BASE}/me/player/{sub}"), device_id);
            let _ = spotify_request_json(Method::PUT, &url, bearer_token, None).await?;
            Ok(())
        }
        "next" => {
            let url = append_device_query(&format!("{SPOTIFY_API_BASE}/me/player/next"), device_id);
            let _ = spotify_request_json(Method::POST, &url, bearer_token, None).await?;
            Ok(())
        }
        "prev" | "previous" => {
            let url =
                append_device_query(&format!("{SPOTIFY_API_BASE}/me/player/previous"), device_id);
            let _ = spotify_request_json(Method::POST, &url, bearer_token, None).await?;
            Ok(())
        }
        "seek" => {
            let pos_ms = (value.unwrap_or(0.0).max(0.0) * 1000.0).round() as u64;
            let url = append_device_query(
                &format!("{SPOTIFY_API_BASE}/me/player/seek?position_ms={pos_ms}"),
                device_id,
            );
            let _ = spotify_request_json(Method::PUT, &url, bearer_token, None).await?;
            Ok(())
        }
        "volume" => {
            let vol_pct = (value.unwrap_or(0.75).clamp(0.0, 1.0) * 100.0).round() as u32;
            let url = append_device_query(
                &format!("{SPOTIFY_API_BASE}/me/player/volume?volume_percent={vol_pct}"),
                device_id,
            );
            let _ = spotify_request_json(Method::PUT, &url, bearer_token, None).await?;
            Ok(())
        }
        _ => Ok(()),
    }
}

// ============================================================================
// Unit Tests
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_spotify_uri_and_url_variants() {
        assert_eq!(
            parse_spotify_uri_or_url("https://open.spotify.com/track/4cOdK2wGLETKBW3PvgPWqT?si=12345"),
            Some(("track".to_string(), "4cOdK2wGLETKBW3PvgPWqT".to_string()))
        );
        assert_eq!(
            parse_spotify_uri_or_url("https://open.spotify.com/intl-zh/album/1DFixLWuPkv3KT3TnV35m3"),
            Some(("album".to_string(), "1DFixLWuPkv3KT3TnV35m3".to_string()))
        );
        assert_eq!(
            parse_spotify_uri_or_url(
                "https://open.spotify.com/user/spotify/playlist/37i9dQZF1DXcBWIGoYBM5M?si=xyz"
            ),
            Some(("playlist".to_string(), "37i9dQZF1DXcBWIGoYBM5M".to_string()))
        );
        assert_eq!(
            parse_spotify_uri_or_url("https://play.spotify.com/artist/0OdUWJ0sBjDrqHygGUXeCF"),
            Some(("artist".to_string(), "0OdUWJ0sBjDrqHygGUXeCF".to_string()))
        );
        assert_eq!(
            parse_spotify_uri_or_url("spotify:track:4cOdK2wGLETKBW3PvgPWqT"),
            Some(("track".to_string(), "4cOdK2wGLETKBW3PvgPWqT".to_string()))
        );
        assert_eq!(
            parse_spotify_uri_or_url("spotify:user:someone:playlist:37i9dQZF1DXcBWIGoYBM5M"),
            Some(("playlist".to_string(), "37i9dQZF1DXcBWIGoYBM5M".to_string()))
        );
        assert_eq!(
            parse_spotify_uri_or_url("听这首歌 https://open.spotify.com/intl-ja/track/6rqhFgbbKwnb9MLmUQDhG6 很棒"),
            Some(("track".to_string(), "6rqhFgbbKwnb9MLmUQDhG6".to_string()))
        );
        assert_eq!(parse_spotify_uri_or_url("Daft Punk Get Lucky"), None);
        assert_eq!(parse_spotify_uri_or_url(""), None);
    }

    #[test]
    fn strip_sp_prefix_and_clean_bearer_token() {
        assert_eq!(strip_sp_prefix("sp:4cOdK2wGLETKBW3PvgPWqT"), "4cOdK2wGLETKBW3PvgPWqT");
        assert_eq!(strip_sp_prefix("sp-song:abc123456789"), "abc123456789");
        assert_eq!(strip_sp_prefix("spotify:track:abc123456789"), "abc123456789");
        assert_eq!(strip_sp_prefix("  rawid123  "), "rawid123");

        assert_eq!(
            clean_bearer_token("Authorization: Bearer BQDtestToken12345").unwrap(),
            "BQDtestToken12345"
        );
        assert_eq!(
            clean_bearer_token("  \"bearer BQDtestToken12345\" ").unwrap(),
            "BQDtestToken12345"
        );
        assert!(clean_bearer_token("   ").is_err());
        assert!(clean_bearer_token("BQDbad\ntoken").is_err());
    }

    #[test]
    fn parse_spotify_web_api_json_models() {
        let me_json = json!({
            "id": "u_alice",
            "display_name": "Alice",
            "product": "premium",
            "country": "JP"
        });
        let acct = parse_account_info(&me_json);
        assert!(acct.logged_in);
        assert_eq!(acct.user_id, "u_alice");
        assert_eq!(acct.display_name, "Alice");
        assert!(acct.is_premium);
        assert_eq!(acct.country, "JP");
        assert!(acct.message.contains("Premium"));

        let track_json = json!({
            "id": "4cOdK2wGLETKBW3PvgPWqT",
            "type": "track",
            "name": "Never Gonna Give You Up",
            "duration_ms": 213573,
            "artists": [{"name": "Rick Astley"}],
            "album": {
                "name": "Whenever You Need Somebody",
                "images": [
                    {"url": "https://i.scdn.co/image/big", "width": 640, "height": 640},
                    {"url": "https://i.scdn.co/image/med", "width": 300, "height": 300}
                ]
            }
        });
        let tr = parse_spotify_track(&track_json, None, None).expect("track parsed");
        assert_eq!(tr.id, "sp:4cOdK2wGLETKBW3PvgPWqT");
        assert_eq!(tr.catalog_id.as_deref(), Some("4cOdK2wGLETKBW3PvgPWqT"));
        assert_eq!(tr.kind.as_deref(), Some("sp-song"));
        assert_eq!(tr.artist_name, "Rick Astley");
        assert_eq!(tr.album_name, "Whenever You Need Somebody");
        assert!((tr.duration_sec - 213.573).abs() < 0.01);
        assert_eq!(
            tr.artwork_url.as_deref(),
            Some("https://i.scdn.co/image/big")
        );

        // Local tracks are skipped.
        let local_track = json!({"id": "local1", "is_local": true, "name": "Local.mp3"});
        assert!(parse_spotify_track(&local_track, None, None).is_none());

        // Search response with null playlist entry must not panic or fail.
        let search_json = json!({
            "tracks": { "items": [track_json] },
            "albums": { "items": [{
                "id": "alb12345678",
                "name": "Discovery",
                "album_type": "album",
                "release_date": "2001-03-12",
                "total_tracks": 14,
                "artists": [{"name": "Daft Punk"}],
                "images": [{"url": "https://i.scdn.co/image/alb", "width": 640}]
            }]},
            "artists": { "items": [{
                "id": "art12345678",
                "name": "Daft Punk",
                "genres": ["french house", "electronic"],
                "followers": {"total": 10200000},
                "images": [{"url": "https://i.scdn.co/image/art", "width": 640}]
            }]},
            "playlists": { "items": [
                null,
                {
                    "id": "pl12345678",
                    "name": "Electronic Classics",
                    "description": "Best <a href=\"x\">beats</a> &amp; vibes",
                    "owner": {"display_name": "Spotify"},
                    "tracks": {"total": 50},
                    "images": [{"url": "https://i.scdn.co/image/pl", "width": 640}]
                }
            ]}
        });
        let res = parse_search_response(&search_json);
        assert_eq!(res.songs.len(), 1);
        assert_eq!(res.albums.len(), 1);
        assert_eq!(res.albums[0].kind, "sp-album");
        assert_eq!(res.artists.len(), 1);
        assert_eq!(res.artists[0].kind, "sp-artist");
        assert_eq!(res.playlists.len(), 1);
        assert_eq!(res.playlists[0].kind, "sp-playlist");
        assert_eq!(res.playlists[0].description, "Best beats & vibes");

        // Connect devices parser skips restricted devices.
        let devices_json = json!({
            "devices": [
                {"id": "dev1", "name": "Web Player (Edge)", "is_active": true, "is_restricted": false},
                {"id": "dev2", "name": "Restricted TV", "is_active": false, "is_restricted": true}
            ]
        });
        let devs = parse_connect_devices(&devices_json);
        assert_eq!(
            devs,
            vec![("dev1".to_string(), "Web Player (Edge)".to_string(), true)]
        );
    }

    #[test]
    fn http_error_messages_are_clear_chinese() {
        let e401 = map_spotify_http_error(401, r#"{"error":{"status":401,"message":"The access token expired"}}"#, None);
        assert!(e401.contains("令牌已过期"));

        let e403_prem = map_spotify_http_error(
            403,
            r#"{"error":{"status":403,"message":"Player command failed: Premium required","reason":"PREMIUM_REQUIRED"}}"#,
            None,
        );
        assert!(e403_prem.contains("Premium"));

        let e429 = map_spotify_http_error(429, "", Some("5"));
        assert!(e429.contains("429") && e429.contains("5"));
    }

    #[test]
    fn album_pagination_caps_at_max_pages_and_breaks_self_referencing_cursor() {
        assert_eq!(MAX_ALBUM_PAGES, 40);

        // 1. Self-referencing `next` cursor stops immediately on the second iteration
        let mut seen = HashSet::new();
        let cyclic = "https://api.spotify.com/v1/albums/abc/tracks?offset=50";
        let first = next_paginated_cursor(0, 0, MAX_ALBUM_PAGES, Some(cyclic.to_string()), &mut seen);
        assert_eq!(first.as_deref(), Some(cyclic));
        let second = next_paginated_cursor(0, 1, MAX_ALBUM_PAGES, Some(cyclic.to_string()), &mut seen);
        assert!(second.is_none(), "self-referencing cursor must break immediately");

        // 2. Distinct cursors stop strictly at MAX_ALBUM_PAGES (40) even if tracks_len stays 0
        let mut seen_many = HashSet::new();
        let mut count = 0usize;
        for page in 0..100 {
            let url = format!("https://api.spotify.com/v1/albums/abc/tracks?offset={page}");
            if next_paginated_cursor(0, count, MAX_ALBUM_PAGES, Some(url), &mut seen_many).is_none()
            {
                break;
            }
            count += 1;
        }
        assert_eq!(count, MAX_ALBUM_PAGES);

        // 3. Non-HTTPS cursors are rejected
        let mut seen_http = HashSet::new();
        assert!(next_paginated_cursor(
            0,
            0,
            MAX_ALBUM_PAGES,
            Some("http://api.spotify.com/v1/albums/abc/tracks?offset=50".to_string()),
            &mut seen_http
        )
        .is_none());
    }
}
