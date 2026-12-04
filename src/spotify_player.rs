#![cfg(target_os = "windows")]

//! Clean-room zero-SPA Spotify playback & login engine for AM-Light:
//! - One-time race-free CDP login window (captures `sp_dc` cookies + `accessToken` +
//!   `client-token`, seals via Windows DPAPI, then closes immediately).
//! - Lightweight localhost HLS + Widevine EME audio micro-host (pure-Rust media resolver,
//!   `.m3u8` parser, CDN mirror failover, 256 MiB encrypted-segment LRU disk cache,
//!   next-track prefetch, Free-tier 256k->128k auto-downgrade, and ~170-line zero-dep
//!   W3C MSE+EME `<audio>` host inside `--headless=new` Edge with `FallbackHiddenWindow`
//!   and 5-minute idle auto-shutdown).

use crate::am_agent::AgentTrackInput;
use crate::audio_viz::WM_APP_AUDIO_WAKE;
use crate::backends::SpotifyQuality;
use crate::smtc::SmtcState;
use crate::spotify_api;
use crate::spotify_api::auth::{self, SpotifyIdentity};
use base64::{engine::general_purpose, Engine as _};
use once_cell::sync::Lazy;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet, VecDeque};
use std::io::{Read as StdRead, Write as StdWrite};
use std::net::{SocketAddr, TcpListener as StdTcpListener, TcpStream as StdTcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicU8, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, Once};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{watch, Notify};
use windows::Win32::Foundation::{HWND, LPARAM, RECT, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetClassNameW, GetWindow, GetWindowLongPtrW, GetWindowRect,
    GetWindowTextLengthW, GetWindowThreadProcessId, IsWindowVisible, PostMessageW,
    SetForegroundWindow, SetWindowLongPtrW, SetWindowPos, ShowWindow, GWL_EXSTYLE, GW_OWNER,
    SWP_NOZORDER, SWP_SHOWWINDOW, SW_HIDE, SW_RESTORE, WS_EX_APPWINDOW, WS_EX_TOOLWINDOW,
};

/// Hard caps for Chromium/Edge HTTP disk cache and media cache.
pub const SPOTIFY_DISK_CACHE_BYTES: u64 = 67_108_864; // 64 MiB
pub const SPOTIFY_MEDIA_CACHE_BYTES: u64 = 67_108_864; // 64 MiB

/// Encrypted segment disk LRU cache limits (`%LOCALAPPDATA%\AMLight\spotify_media_cache`).
pub const MEDIA_CACHE_MAX_BYTES: u64 = 256 * 1024 * 1024;
pub const MEDIA_CACHE_TARGET_BYTES: u64 = 192 * 1024 * 1024;
const IDLE_SHUTDOWN_SECS: u64 = 300; // 5 minutes
const PREFETCH_TTL_SECS: u64 = 600; // 10 minutes
const MIRROR_TTL_SECS: u64 = 23 * 3600;

static CDP_LOCAL_HTTP: Lazy<reqwest::Client> = Lazy::new(|| {
    reqwest::Client::builder()
        .timeout(Duration::from_secs(4))
        .no_proxy()
        .build()
        .expect("spotify local cdp http client")
});

static CDN_HTTP: Lazy<reqwest::Client> = Lazy::new(|| {
    reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(6))
        .timeout(Duration::from_secs(20))
        .pool_max_idle_per_host(8)
        .tcp_nodelay(true)
        .user_agent(auth::SPOTIFY_WEB_UA)
        .build()
        .expect("spotify cdn http client")
});

static WAKE_HWND: AtomicUsize = AtomicUsize::new(0);
static SPOTIFY_ACTIVE: AtomicBool = AtomicBool::new(false);
static SPOTIFY_SEQ: AtomicU64 = AtomicU64::new(0);
static CDP_CMD_ID: AtomicU64 = AtomicU64::new(1);
static DESIRED_VOLUME_BITS: AtomicU32 = AtomicU32::new(0x3f40_0000); // 0.75f32
static DESIRED_QUALITY: AtomicU8 = AtomicU8::new(1); // 0 = Standard128, 1 = High256
static REPEAT_ONE: AtomicBool = AtomicBool::new(false);
static FREE_DOWNGRADE_LATCHED: AtomicBool = AtomicBool::new(false);
static ZERO_RENDER_WIDEVINE_FAILED: AtomicBool = AtomicBool::new(false);
static LIFECYCLE_GEN: AtomicU64 = AtomicU64::new(1);
static HOOK_REGISTERED: Once = Once::new();

static LIFECYCLE_LOCK: Lazy<tokio::sync::Mutex<()>> = Lazy::new(|| tokio::sync::Mutex::new(()));

fn ensure_auth_hook_registered() {
    HOOK_REGISTERED.call_once(|| {
        auth::register_edge_refresh_hook(|| Box::pin(zero_render_edge_refresh_once()));
    });
}

// ============================================================================
// Public Status, Quality, and Pause-Latch Types
// ============================================================================

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct SpotifyWebStatus {
    pub running: bool,
    pub logged_in: bool,
    pub window_visible: bool,
    pub token_captured: bool,
    pub device_id: Option<String>,
    pub device_name: Option<String>,
    pub status_text: String,
    pub last_error: Option<String>,
}

type StatusFingerprint = (
    bool,
    bool,
    bool,
    bool,
    Option<String>,
    Option<String>,
    String,
    Option<String>,
);

#[derive(Clone, Debug, Default)]
pub(crate) struct SpotifyPauseLatch {
    pub track_key: String,
    pub last_playing_pos_sec: Option<f64>,
    pub latched_paused_pos_sec: Option<f64>,
}

impl SpotifyPauseLatch {
    pub(crate) fn reset(&mut self) {
        self.track_key.clear();
        self.last_playing_pos_sec = None;
        self.latched_paused_pos_sec = None;
    }

    #[inline]
    fn track_identity(state: &SmtcState) -> String {
        if let Some(id) = state
            .adam_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return format!("id:{id}");
        }
        format!(
            "meta:{}|{}",
            state.title.trim().to_ascii_lowercase(),
            state.artist.trim().to_ascii_lowercase()
        )
    }

    pub(crate) fn apply(&mut self, state: &mut SmtcState) {
        let tkey = Self::track_identity(state);
        if tkey != self.track_key {
            self.track_key = tkey;
            self.last_playing_pos_sec = None;
            self.latched_paused_pos_sec = None;
        }

        let clamp_dur = |p: f64| -> f64 {
            if state.duration_sec > 0.0 {
                p.clamp(0.0, state.duration_sec)
            } else {
                p.max(0.0)
            }
        };

        match state.status.as_str() {
            "Playing" => {
                let pos = clamp_dur(state.position_sec);
                state.position_sec = pos;
                self.last_playing_pos_sec = Some(pos);
                self.latched_paused_pos_sec = None;
            }
            "Paused" => {
                let raw_pos = clamp_dur(state.position_sec);
                if let Some(latched) = self.latched_paused_pos_sec {
                    let drop = latched - raw_pos;
                    if (0.0..=2.5).contains(&drop)
                        || (raw_pos > latched && (raw_pos - latched) <= 0.25)
                    {
                        let held = clamp_dur(latched);
                        self.latched_paused_pos_sec = Some(held);
                        state.position_sec = held;
                    } else {
                        self.latched_paused_pos_sec = Some(raw_pos);
                        state.position_sec = raw_pos;
                    }
                } else if let Some(prev_play) = self.last_playing_pos_sec.take() {
                    let drop = prev_play - raw_pos;
                    if drop > 0.0 && drop <= 2.5 {
                        let held = clamp_dur(prev_play);
                        self.latched_paused_pos_sec = Some(held);
                        state.position_sec = held;
                    } else {
                        self.latched_paused_pos_sec = Some(raw_pos);
                        state.position_sec = raw_pos;
                    }
                } else {
                    self.latched_paused_pos_sec = Some(raw_pos);
                    state.position_sec = raw_pos;
                }
            }
            _ => {
                self.last_playing_pos_sec = None;
                self.latched_paused_pos_sec = None;
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpotifyLaunchMode {
    ZeroRenderMicroAudio,
    FallbackHiddenWindow,
    InteractiveLogin,
}

// ============================================================================
// Pure-Rust HLS Media Playlist Parser & Media Resolver
// ============================================================================

#[derive(Clone, Debug, PartialEq)]
pub struct HlsSegmentSpec {
    pub index: usize,
    pub url: String,
    pub byte_range: Option<(u64, u64)>, // inclusive (start, end) for HTTP Range header
    pub start_sec: f64,
    pub duration_sec: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ParsedHlsStream {
    pub init_url: Option<String>,
    pub init_byte_range: Option<(u64, u64)>,
    pub pssh_base64: Option<String>,
    pub codec: String,
    pub segments: Vec<HlsSegmentSpec>,
    pub total_duration_sec: f64,
}

#[derive(Clone, Debug)]
struct ResolvedSpotifyMedia {
    track_id: String,
    file_id: String,
    bitrate_bps: u32,
    duration_sec: f64,
    hls: ParsedHlsStream,
    resolved_at: Instant,
}

fn parse_byte_range_spec(spec: &str, prev_end: Option<u64>) -> Option<(u64, u64)> {
    let clean = spec.trim().trim_matches('"');
    if let Some((len_s, off_s)) = clean.split_once('@') {
        let len: u64 = len_s.trim().parse().ok()?;
        let off: u64 = off_s.trim().parse().ok()?;
        if len == 0 {
            return None;
        }
        Some((off, off.saturating_add(len - 1)))
    } else {
        let len: u64 = clean.parse().ok()?;
        let off = prev_end.map(|e| e.saturating_add(1)).unwrap_or(0);
        if len == 0 {
            return None;
        }
        Some((off, off.saturating_add(len - 1)))
    }
}

fn extract_quoted_attr(line: &str, key: &str) -> Option<String> {
    let needle = format!("{key}=\"");
    let start = line.find(&needle)? + needle.len();
    let rest = &line[start..];
    let end = rest.find('"')?;
    Some(rest[..end].to_string())
}

fn resolve_maybe_relative_url(raw: &str, base: Option<&url::Url>) -> String {
    let trimmed = raw.trim();
    if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
        return trimmed.to_string();
    }
    if let Some(b) = base {
        if let Ok(joined) = b.join(trimmed) {
            return joined.to_string();
        }
    }
    trimmed.to_string()
}

/// Clean-room RFC 8216 HLS media playlist parser extracting fMP4 init map, Widevine PSSH
/// (if present in `#EXT-X-KEY`), and per-segment byte ranges & timeline timestamps.
pub fn parse_hls_media_playlist(
    m3u8: &str,
    base_url: Option<&str>,
) -> Result<ParsedHlsStream, String> {
    let parsed_base = base_url.and_then(|u| url::Url::parse(u).ok());
    let mut init_url: Option<String> = None;
    let mut init_byte_range: Option<(u64, u64)> = None;
    let mut pssh_base64: Option<String> = None;
    let mut segments: Vec<HlsSegmentSpec> = Vec::new();

    let mut pending_dur: Option<f64> = None;
    let mut pending_br: Option<String> = None;
    let mut cursor_sec = 0.0f64;
    let mut last_end_by_url: HashMap<String, u64> = HashMap::new();

    for raw_line in m3u8.lines() {
        let line = raw_line.trim();
        if line.is_empty() {
            continue;
        }
        if let Some(rest) = line.strip_prefix("#EXT-X-MAP:") {
            if let Some(uri) = extract_quoted_attr(rest, "URI") {
                let resolved = resolve_maybe_relative_url(&uri, parsed_base.as_ref());
                let br = extract_quoted_attr(rest, "BYTERANGE")
                    .and_then(|s| parse_byte_range_spec(&s, None));
                if let Some((_, end)) = br {
                    last_end_by_url.insert(resolved.clone(), end);
                }
                init_url = Some(resolved);
                init_byte_range = br;
            }
        } else if let Some(rest) = line.strip_prefix("#EXT-X-KEY:") {
            // Capture Widevine PSSH if advertised directly in `#EXT-X-KEY`.
            if rest
                .to_ascii_lowercase()
                .contains("edef8ba9-79d6-4ace-a3c8-27dcd51d21ed")
            {
                if let Some(uri) = extract_quoted_attr(rest, "URI") {
                    if let Some((_, b64)) = uri.split_once("base64,") {
                        let clean = b64.trim();
                        if !clean.is_empty() {
                            pssh_base64 = Some(clean.to_string());
                        }
                    }
                }
            }
        } else if let Some(rest) = line.strip_prefix("#EXTINF:") {
            let dur_str = rest.split(',').next().unwrap_or("0").trim();
            if let Ok(d) = dur_str.parse::<f64>() {
                if d.is_finite() && d > 0.0 {
                    pending_dur = Some(d);
                }
            }
        } else if let Some(rest) = line.strip_prefix("#EXT-X-BYTERANGE:") {
            pending_br = Some(rest.trim().to_string());
        } else if !line.starts_with('#') {
            let seg_url = resolve_maybe_relative_url(line, parsed_base.as_ref());
            let prev_end = last_end_by_url.get(&seg_url).copied();
            let br = pending_br
                .take()
                .and_then(|s| parse_byte_range_spec(&s, prev_end));
            if let Some((_, end)) = br {
                last_end_by_url.insert(seg_url.clone(), end);
            }
            let dur = pending_dur.take().unwrap_or(5.0);
            segments.push(HlsSegmentSpec {
                index: segments.len(),
                url: seg_url,
                byte_range: br,
                start_sec: cursor_sec,
                duration_sec: dur,
            });
            cursor_sec += dur;
        }
    }

    if segments.is_empty() {
        return Err("Spotify HLS 清单未包含可播放分段".to_string());
    }

    Ok(ParsedHlsStream {
        init_url,
        init_byte_range,
        pssh_base64,
        codec: "audio/mp4; codecs=\"mp4a.40.2\"".to_string(),
        segments,
        total_duration_sec: cursor_sec,
    })
}

fn parse_loose_u32(v: Option<&Value>) -> u32 {
    match v {
        Some(Value::Number(n)) => n.as_u64().unwrap_or(0) as u32,
        Some(Value::String(s)) => s.trim().parse::<u32>().unwrap_or(0),
        _ => 0,
    }
}

static DENIED_HIGH_QUALITY_URIS: Lazy<Mutex<HashSet<String>>> =
    Lazy::new(|| Mutex::new(HashSet::new()));
static PREFETCH_CACHE: Lazy<Mutex<HashMap<String, ResolvedSpotifyMedia>>> =
    Lazy::new(|| Mutex::new(HashMap::new()));
static CDN_MIRRORS: Lazy<Mutex<HashMap<String, (Vec<String>, Instant)>>> =
    Lazy::new(|| Mutex::new(HashMap::new()));
static WIDEVINE_CERT_CACHE: Lazy<Mutex<Option<Vec<u8>>>> = Lazy::new(|| Mutex::new(None));

async fn resolve_track_media(
    clean_track_id: &str,
    quality: SpotifyQuality,
    explicit_cred: Option<&str>,
) -> Result<ResolvedSpotifyMedia, String> {
    let uri = format!("spotify:track:{clean_track_id}");
    let allow_high = quality == SpotifyQuality::High256
        && !FREE_DOWNGRADE_LATCHED.load(Ordering::Acquire)
        && DENIED_HIGH_QUALITY_URIS
            .lock()
            .map(|s| !s.contains(&uri))
            .unwrap_or(true);

    let cache_key = format!("{clean_track_id}:{}", if allow_high { "hi" } else { "std" });
    if let Ok(mut g) = PREFETCH_CACHE.lock() {
        if let Some(hit) = g.get(&cache_key) {
            if hit.resolved_at.elapsed() < Duration::from_secs(PREFETCH_TTL_SECS) {
                return Ok(hit.clone());
            }
            g.remove(&cache_key);
        }
    }

    let media_path = format!(
        "/track-playback/v1/media/{uri}?manifestFileFormat=file_ids_mp4&manifestFileFormat=file_ids_mp4_dual"
    );
    let (status, bytes, retry_after) =
        spotify_api::spclient_get_raw(&media_path, "application/json", true, explicit_cred).await?;
    if status == 429 {
        return Err(match retry_after {
            Some(ra) => format!("Spotify 媒体接口限流 (429)，请等待 {ra} 秒后重试"),
            None => "Spotify 媒体接口限流 (429)，请稍后重试".to_string(),
        });
    }
    if status != 200 {
        return Err(format!("获取 Spotify 音频清单失败 (HTTP {status})"));
    }

    let val: Value =
        serde_json::from_slice(&bytes).map_err(|e| format!("解析 Spotify 媒体响应失败: {e}"))?;
    let media_map = val
        .get("media")
        .and_then(Value::as_object)
        .ok_or_else(|| "Spotify 媒体响应缺少 media 字段".to_string())?;

    let entry = media_map
        .get(&uri)
        .or_else(|| {
            media_map.values().find(|e| {
                e.pointer("/item/track_type")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    != "VIDEO"
            })
        })
        .ok_or_else(|| "该 Spotify 曲目在当前区域不可播放".to_string())?;

    let duration_ms = entry
        .pointer("/item/metadata/duration")
        .and_then(Value::as_f64)
        .unwrap_or(0.0);
    let manifest_obj = entry
        .pointer("/item/manifest")
        .and_then(Value::as_object)
        .ok_or_else(|| "Spotify 曲目缺少加密 MP4 清单".to_string())?;

    let mut candidates: Vec<(u32, String)> = Vec::new();
    for fmt_key in ["file_ids_mp4", "file_ids_mp4_dual"] {
        if let Some(arr) = manifest_obj.get(fmt_key).and_then(Value::as_array) {
            for f in arr {
                let tt = f
                    .get("track_type")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                if !tt.is_empty() && tt != "AUDIO" {
                    continue;
                }
                let Some(fid) = f
                    .get("file_id")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| s.len() >= 16 && s.bytes().all(|b| b.is_ascii_hexdigit()))
                else {
                    continue;
                };
                let br = parse_loose_u32(f.get("bitrate"));
                candidates.push((br, fid.to_ascii_lowercase()));
            }
        }
        if !candidates.is_empty() {
            break;
        }
    }
    if candidates.is_empty() {
        return Err("未找到该曲目可用的 Widevine AAC 音频流".to_string());
    }

    candidates.sort_by_key(|(br, _)| *br);
    let (bitrate_bps, file_id) = if allow_high {
        candidates.last().cloned().unwrap()
    } else {
        candidates.first().cloned().unwrap()
    };

    let hls_path = format!("/sneaktables/v2/hls/1/{file_id}/audio.m3u8");
    let (h_status, h_bytes, _) = spotify_api::spclient_get_raw(
        &hls_path,
        "application/vnd.apple.mpegurl",
        true,
        explicit_cred,
    )
    .await?;
    if h_status != 200 {
        return Err(format!("获取 Spotify HLS 音频清单失败 (HTTP {h_status})"));
    }
    let m3u8_text = String::from_utf8_lossy(&h_bytes);
    let hls = parse_hls_media_playlist(&m3u8_text, None)?;
    let duration_sec = if duration_ms > 0.0 {
        duration_ms / 1000.0
    } else {
        hls.total_duration_sec
    };

    let resolved = ResolvedSpotifyMedia {
        track_id: clean_track_id.to_string(),
        file_id,
        bitrate_bps,
        duration_sec,
        hls,
        resolved_at: Instant::now(),
    };
    if let Ok(mut g) = PREFETCH_CACHE.lock() {
        if g.len() >= 8 {
            g.retain(|_, v| v.resolved_at.elapsed() < Duration::from_secs(PREFETCH_TTL_SECS));
        }
        g.insert(cache_key, resolved.clone());
    }
    Ok(resolved)
}

async fn resolve_cdn_mirrors(file_id: &str, explicit_cred: Option<&str>) -> Vec<String> {
    let key = file_id.to_ascii_lowercase();
    if let Ok(g) = CDN_MIRRORS.lock() {
        if let Some((urls, at)) = g.get(&key) {
            if at.elapsed() < Duration::from_secs(MIRROR_TTL_SECS) {
                return urls.clone();
            }
        }
    }
    let path = format!(
        "/storage-resolve/v2/files/audio/interactive/10/{key}?version=10000000&product=9&platform=39&alt=json"
    );
    let Ok((200, bytes, _)) =
        spotify_api::spclient_get_raw(&path, "application/json", true, explicit_cred).await
    else {
        return Vec::new();
    };
    let Ok(val) = serde_json::from_slice::<Value>(&bytes) else {
        return Vec::new();
    };
    let urls: Vec<String> = val
        .get("cdnurl")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(str::trim)
                .filter(|u| u.starts_with("https://") || u.starts_with("http://"))
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();

    if !urls.is_empty() {
        if let Ok(mut g) = CDN_MIRRORS.lock() {
            if g.len() > 48 {
                g.retain(|_, (_, at)| at.elapsed() < Duration::from_secs(MIRROR_TTL_SECS));
            }
            g.insert(key, (urls.clone(), Instant::now()));
        }
    }
    urls
}

// ============================================================================
// Encrypted-Segment On-Disk LRU Cache (256 MiB Cap, Query-Signature Independent)
// ============================================================================

fn media_cache_dir() -> PathBuf {
    let dir = auth::spotify_data_dir().join("spotify_media_cache");
    let _ = std::fs::create_dir_all(&dir);
    dir
}

/// Deterministic cache key built ONLY from the CDN URL's path + byte range, ignoring
/// daily-rotating query signatures so cached tracks replay from disk across sessions.
pub fn segment_cache_key(cdn_url: &str, byte_range: Option<(u64, u64)>) -> String {
    let path_part = url::Url::parse(cdn_url)
        .map(|u| u.path().to_string())
        .unwrap_or_else(|_| cdn_url.split('?').next().unwrap_or(cdn_url).to_string());
    let range_part = match byte_range {
        Some((s, e)) => format!("{s}-{e}"),
        None => "full".to_string(),
    };
    let hash = crate::updater::sha256_hex(format!("{path_part}\n{range_part}").as_bytes());
    hash[..32].to_string()
}

fn read_cached_segment(key: &str) -> Option<Vec<u8>> {
    let path = media_cache_dir().join(format!("{key}.seg"));
    let bytes = std::fs::read(&path).ok()?;
    if bytes.is_empty() {
        return None;
    }
    // Touch mtime for LRU ordering (best-effort).
    let _ = std::fs::OpenOptions::new()
        .write(true)
        .open(&path)
        .and_then(|f| f.set_modified(SystemTime::now()));
    Some(bytes)
}

static CACHE_PRUNE_BUSY: AtomicBool = AtomicBool::new(false);
static CACHE_WRITE_COUNTER: AtomicU64 = AtomicU64::new(0);

fn write_cached_segment(key: &str, bytes: &[u8]) {
    if bytes.is_empty() || bytes.len() as u64 > MEDIA_CACHE_MAX_BYTES / 16 {
        return;
    }
    let path = media_cache_dir().join(format!("{key}.seg"));
    let _ = auth::write_file_atomic(&path, bytes);
    let n = CACHE_WRITE_COUNTER.fetch_add(1, Ordering::Relaxed);
    if n % 24 == 0 && !CACHE_PRUNE_BUSY.swap(true, Ordering::AcqRel) {
        std::thread::spawn(|| {
            prune_media_cache_dir(&media_cache_dir(), MEDIA_CACHE_MAX_BYTES, MEDIA_CACHE_TARGET_BYTES);
            CACHE_PRUNE_BUSY.store(false, Ordering::Release);
        });
    }
}

pub fn prune_media_cache_dir(dir: &Path, max_bytes: u64, target_bytes: u64) -> usize {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return 0;
    };
    let mut files: Vec<(PathBuf, SystemTime, u64)> = Vec::new();
    let mut total = 0u64;
    let mut removed = 0usize;
    for entry in rd.flatten() {
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }
        let p = entry.path();
        let mt = meta.modified().unwrap_or(UNIX_EPOCH);
        if p.extension().and_then(|e| e.to_str()) == Some("tmp") {
            let _ = std::fs::remove_file(&p);
            removed += 1;
            continue;
        }
        let len = meta.len();
        total = total.saturating_add(len);
        files.push((p, mt, len));
    }
    if total > max_bytes {
        files.sort_by_key(|(_, mt, _)| *mt);
        for (p, _, len) in files {
            if total <= target_bytes {
                break;
            }
            if std::fs::remove_file(&p).is_ok() {
                total = total.saturating_sub(len);
                removed += 1;
            }
        }
    }
    removed
}

pub fn get_media_cache_bytes() -> u64 {
    let Ok(rd) = std::fs::read_dir(media_cache_dir()) else {
        return 0;
    };
    let mut total = 0u64;
    for entry in rd.flatten() {
        if let Ok(m) = entry.metadata() {
            if m.is_file() {
                total = total.saturating_add(m.len());
            }
        }
    }
    total
}

pub fn clear_media_cache() -> Result<u64, String> {
    let dir = media_cache_dir();
    let mut freed = 0u64;
    if let Ok(rd) = std::fs::read_dir(&dir) {
        for entry in rd.flatten() {
            if let Ok(m) = entry.metadata() {
                if m.is_file() && std::fs::remove_file(entry.path()).is_ok() {
                    freed = freed.saturating_add(m.len());
                }
            }
        }
    }
    Ok(freed)
}

async fn fetch_segment_bytes(
    file_id: &str,
    primary_url: &str,
    byte_range: Option<(u64, u64)>,
    explicit_cred: Option<&str>,
) -> Result<Vec<u8>, String> {
    let key = segment_cache_key(primary_url, byte_range);
    if let Some(hit) = tokio::task::spawn_blocking({
        let k = key.clone();
        move || read_cached_segment(&k)
    })
    .await
    .ok()
    .flatten()
    {
        return Ok(hit);
    }

    let range_hdr = byte_range.map(|(s, e)| format!("bytes={s}-{e}"));

    let try_url = |u: String, rh: Option<String>| async move {
        let mut req = CDN_HTTP.get(&u);
        if let Some(r) = rh {
            req = req.header("Range", r);
        }
        let resp = req.send().await.map_err(|e| e.to_string())?;
        let st = resp.status().as_u16();
        if st == 200 || st == 206 {
            resp.bytes()
                .await
                .map(|b| b.to_vec())
                .map_err(|e| e.to_string())
        } else {
            Err(format!("CDN HTTP {st}"))
        }
    };

    match try_url(primary_url.to_string(), range_hdr.clone()).await {
        Ok(bytes) => {
            let bytes_c = bytes.clone();
            tokio::task::spawn_blocking(move || write_cached_segment(&key, &bytes_c));
            return Ok(bytes);
        }
        Err(first_err) => {
            // Fail over to `storage-resolve` mirror CDNs for the same file_id.
            let mirrors = resolve_cdn_mirrors(file_id, explicit_cred).await;
            let primary_host = url::Url::parse(primary_url)
                .ok()
                .and_then(|u| u.host_str().map(str::to_string));
            for mirror in mirrors {
                let mhost = url::Url::parse(&mirror)
                    .ok()
                    .and_then(|u| u.host_str().map(str::to_string));
                if mhost.is_some() && mhost == primary_host {
                    continue;
                }
                if let Ok(bytes) = try_url(mirror, range_hdr.clone()).await {
                    let bytes_c = bytes.clone();
                    tokio::task::spawn_blocking(move || write_cached_segment(&key, &bytes_c));
                    return Ok(bytes);
                }
            }
            Err(format!("拉取 Spotify 音频分段失败: {first_err}"))
        }
    }
}

// ============================================================================
// Clean-Room Zero-Dependency W3C MSE + Widevine EME Micro-Player HTML
// ============================================================================

/// Minimal clean-room HTML5 `<audio>` + W3C MSE (`MediaSource` / `SourceBuffer`) +
/// Widevine EME (`com.widevine.alpha`) segment feeder. Zero third-party JS bundles,
/// zero Spotify SPA, zero DOM scraping.
const MICRO_PLAYER_HTML: &str = r#"<!doctype html>
<meta charset="utf-8">
<title>AM-Light Spotify Audio Engine</title>
<script>
(() => {
  const hashMatch = /^#k=([0-9a-f]{32,64})$/i.exec(location.hash || '');
  const AUTH_KEY = hashMatch ? hashMatch[1] : '';
  try { history.replaceState(null, '', '/'); } catch (_) {}

  const HDRS = { 'X-AMLight-Key': AUTH_KEY };
  const postEvent = (ev) => {
    fetch('/event', {
      method: 'POST',
      headers: Object.assign({ 'Content-Type': 'application/json' }, HDRS),
      body: JSON.stringify(ev),
    }).catch(() => {});
  };

  let cur = null;
  let desiredVol = 0.75;
  let widevineCert = null;

  async function ensureCert() {
    if (widevineCert) return widevineCert;
    const r = await fetch('/cert', { headers: HDRS });
    if (!r.ok) return null;
    widevineCert = new Uint8Array(await r.arrayBuffer());
    return widevineCert;
  }

  function b64ToBytes(b64) {
    const bin = atob(b64);
    const out = new Uint8Array(bin.length);
    for (let i = 0; i < bin.length; i++) out[i] = bin.charCodeAt(i);
    return out;
  }

  function waitUpdateEnd(sb) {
    if (!sb.updating) return Promise.resolve();
    return new Promise((res) => sb.addEventListener('updateend', res, { once: true }));
  }

  function teardown(session) {
    if (!session) return;
    session.alive = false;
    try { session.abort.abort(); } catch (_) {}
    clearInterval(session.pumpTimer);
    clearInterval(session.timeTimer);
    if (session.audio) {
      try { session.audio.pause(); } catch (_) {}
      try { session.audio.removeAttribute('src'); session.audio.load(); } catch (_) {}
      try { session.audio.remove(); } catch (_) {}
    }
    if (session.objUrl) {
      try { URL.revokeObjectURL(session.objUrl); } catch (_) {}
    }
  }

  async function setupWidevine(session, codec, psshBase64) {
    const access = await navigator.requestMediaKeySystemAccess('com.widevine.alpha', [{
      initDataTypes: ['cenc'],
      audioCapabilities: [{ contentType: codec, robustness: '' }],
      distinctiveIdentifier: 'optional',
      persistentState: 'optional',
    }]);
    const keys = await access.createMediaKeys();
    const cert = await ensureCert();
    if (cert && cert.byteLength > 0) {
      try { await keys.setServerCertificate(cert); } catch (_) {}
    }
    await session.audio.setMediaKeys(keys);

    const requestLicense = async (initDataType, initData) => {
      if (!session.alive || session.licenseRequested) return;
      session.licenseRequested = true;
      const ks = keys.createSession('temporary');
      ks.addEventListener('message', async (me) => {
        if (!session.alive) return;
        try {
          const resp = await fetch('/license?gen=' + session.gen, {
            method: 'POST',
            headers: Object.assign({ 'Content-Type': 'application/octet-stream' }, HDRS),
            body: me.message,
          });
          if (!resp.ok) {
            postEvent({ gen: session.gen, type: 'error', t: session.audio.currentTime || 0, code: resp.status, msg: 'license http=' + resp.status });
            return;
          }
          const lic = new Uint8Array(await resp.arrayBuffer());
          await ks.update(lic);
        } catch (err) {
          postEvent({ gen: session.gen, type: 'error', t: session.audio.currentTime || 0, code: 0, msg: 'license err: ' + err });
        }
      });
      await ks.generateRequest(initDataType || 'cenc', initData);
    };

    session.audio.addEventListener('encrypted', (ev) => {
      requestLicense(ev.initDataType, ev.initData).catch((err) => {
        postEvent({ gen: session.gen, type: 'error', t: 0, code: 0, msg: 'eme req err: ' + err });
      });
    });

    if (psshBase64) {
      requestLicense('cenc', b64ToBytes(psshBase64)).catch(() => {});
    }
  }

  function findSegmentIndex(segments, sec) {
    for (let i = 0; i < segments.length; i++) {
      const s = segments[i];
      if (sec < s.start + s.dur - 0.05) return i;
    }
    return Math.max(0, segments.length - 1);
  }

  async function loadTrack(gen, startSec, wantPlay) {
    teardown(cur);
    const metaResp = await fetch('/m/' + gen + '/meta.json', { headers: HDRS });
    if (!metaResp.ok) {
      postEvent({ gen, type: 'error', t: 0, code: metaResp.status, msg: 'meta http=' + metaResp.status });
      return;
    }
    const meta = await metaResp.json();
    const audio = document.createElement('audio');
    audio.volume = desiredVol;
    audio.preload = 'auto';
    document.body.appendChild(audio);

    const ms = new MediaSource();
    const objUrl = URL.createObjectURL(ms);
    const session = {
      gen,
      meta,
      audio,
      ms,
      sb: null,
      objUrl,
      alive: true,
      wantPlay: !!wantPlay,
      abort: new AbortController(),
      nextIdx: findSegmentIndex(meta.segments, startSec || 0),
      fetching: false,
      endedStream: false,
      endedSent: false,
      licenseRequested: false,
      lastPos: 0,
      stallTicks: 0,
      pumpTimer: null,
      timeTimer: null,
    };
    cur = session;

    try {
      await setupWidevine(session, meta.codec, meta.psshBase64 || '');
    } catch (err) {
      postEvent({ gen, type: 'error', t: 0, code: 0, msg: 'widevine init failed: ' + err });
      return;
    }

    const sendEnded = (reason) => {
      if (!session.alive || session.endedSent) return;
      session.endedSent = true;
      postEvent({ gen, type: 'ended', t: audio.currentTime || meta.duration || 0, code: 0, msg: reason });
    };

    for (const evName of ['playing', 'pause', 'waiting', 'seeked']) {
      audio.addEventListener(evName, () => {
        if (cur === session && session.alive) {
          postEvent({ gen, type: evName, t: audio.currentTime || 0, code: 0, msg: '' });
        }
      });
    }
    audio.addEventListener('ended', () => sendEnded('media_ended'));
    audio.addEventListener('error', () => {
      const code = audio.error ? audio.error.code : 0;
      const msg = audio.error ? (audio.error.message || ('media_err_' + code)) : 'media_err';
      postEvent({ gen, type: 'error', t: audio.currentTime || 0, code, msg });
    });

    const pump = async () => {
      if (!session.alive || !session.sb || session.fetching || session.endedStream) return;
      if (ms.readyState === 'closed') return;
      const tNow = audio.currentTime || 0;
      let bufEnd = tNow;
      for (let i = 0; i < audio.buffered.length; i++) {
        if (audio.buffered.start(i) <= tNow + 1.0 && audio.buffered.end(i) > bufEnd) {
          bufEnd = audio.buffered.end(i);
        }
      }
      if (bufEnd - tNow >= 28 && session.nextIdx > 0) return;
      if (session.nextIdx >= meta.segments.length) {
        try {
          await waitUpdateEnd(session.sb);
          if (session.alive && ms.readyState === 'open' && !session.endedStream) {
            session.endedStream = true;
            ms.endOfStream();
          }
        } catch (_) {}
        return;
      }
      session.fetching = true;
      const idx = session.nextIdx;
      try {
        const resp = await fetch('/m/' + gen + '/' + idx, { headers: HDRS, signal: session.abort.signal });
        if (!resp.ok) throw new Error('seg http=' + resp.status);
        const buf = await resp.arrayBuffer();
        if (!session.alive) return;
        await waitUpdateEnd(session.sb);
        if (!session.alive || ms.readyState === 'closed') return;
        // Evict far back-buffer (>35s behind playhead) to keep RAM tiny.
        if (ms.readyState === 'open' && tNow > 40 && audio.buffered.length > 0 && audio.buffered.start(0) < tNow - 35) {
          try {
            session.sb.remove(0, tNow - 32);
            await waitUpdateEnd(session.sb);
          } catch (_) {}
        }
        session.sb.appendBuffer(buf);
        await waitUpdateEnd(session.sb);
        session.nextIdx = idx + 1;
        if (session.wantPlay && audio.paused && !audio.ended) {
          audio.play().catch(() => {});
        }
      } catch (err) {
        if (err && err.name !== 'AbortError' && session.alive) {
          postEvent({ gen, type: 'error', t: audio.currentTime || 0, code: 0, msg: 'seg_err: ' + err });
        }
      } finally {
        session.fetching = false;
      }
    };

    session.pump = pump;

    ms.addEventListener('sourceopen', async () => {
      if (!session.alive) return;
      try {
        const sb = ms.addSourceBuffer(meta.codec);
        sb.mode = 'segments';
        session.sb = sb;
        if (meta.duration > 0) {
          try { ms.duration = meta.duration; } catch (_) {}
        }
        if (meta.hasInit) {
          const ir = await fetch('/m/' + gen + '/init', { headers: HDRS, signal: session.abort.signal });
          if (!ir.ok) throw new Error('init http=' + ir.status);
          const ibuf = await ir.arrayBuffer();
          if (!session.alive) return;
          sb.appendBuffer(ibuf);
          await waitUpdateEnd(sb);
        }
        if (startSec > 0.25) {
          try { audio.currentTime = startSec; } catch (_) {}
        }
        await pump();
        if (session.wantPlay) {
          audio.play().catch(() => {});
        }
        session.pumpTimer = setInterval(() => { pump(); }, 500);
        session.timeTimer = setInterval(() => {
          if (!session.alive) return;
          const pos = audio.currentTime || 0;
          if (!audio.paused) {
            postEvent({ gen, type: 'time', t: pos, code: 0, msg: '' });
          }
          // Tail-stall watchdog in case Chromium skips native `ended`.
          const dur = Number.isFinite(audio.duration) && audio.duration > 0 ? audio.duration : (meta.duration || 0);
          const nearEnd = dur > 0 && pos >= dur - 0.35;
          const moved = Math.abs(pos - session.lastPos) > 0.01;
          session.lastPos = pos;
          if (session.wantPlay && !audio.paused && (session.endedStream || ms.readyState === 'ended') && nearEnd && !moved) {
            if (++session.stallTicks >= 8) sendEnded('tail_stall');
          } else {
            session.stallTicks = 0;
          }
        }, 500);
      } catch (err) {
        if (err && err.name !== 'AbortError' && session.alive) {
          postEvent({ gen, type: 'error', t: 0, code: 0, msg: 'sourceopen_err: ' + err });
        }
      }
    }, { once: true });

    audio.src = objUrl;
  }

  async function seekTrack(gen, sec) {
    if (!cur || cur.gen !== gen || !cur.alive) return;
    const target = Math.max(0, Math.min(sec, cur.meta.duration || sec));
    cur.endedSent = false;
    cur.endedStream = false;
    cur.stallTicks = 0;
    try { cur.abort.abort(); } catch (_) {}
    cur.abort = new AbortController();
    cur.fetching = false;
    if (cur.sb && cur.ms && cur.ms.readyState === 'open') {
      try { cur.sb.abort(); } catch (_) {}
    }
    cur.nextIdx = findSegmentIndex(cur.meta.segments, target);
    try { cur.audio.currentTime = target; } catch (_) {}
    if (cur.pump) cur.pump();
    if (cur.wantPlay && cur.audio.paused && !cur.audio.ended) {
      cur.audio.play().catch(() => {});
    }
  }

  function handleCommand(cmd) {
    if (!cmd || !cmd.op) return;
    if (cmd.op === 'load') {
      loadTrack(cmd.gen, cmd.pos || 0, cmd.play !== false).catch((e) => {
        postEvent({ gen: cmd.gen || 0, type: 'error', t: 0, code: 0, msg: String(e) });
      });
    } else if (cmd.op === 'play') {
      if (cur && (!cmd.gen || cur.gen === cmd.gen)) {
        cur.wantPlay = true;
        cur.audio.play().catch(() => {});
      }
    } else if (cmd.op === 'pause') {
      if (cur && (!cmd.gen || cur.gen === cmd.gen)) {
        cur.wantPlay = false;
        cur.audio.pause();
      }
    } else if (cmd.op === 'seek') {
      seekTrack(cmd.gen || (cur ? cur.gen : 0), Number(cmd.pos || 0));
    } else if (cmd.op === 'volume') {
      desiredVol = Math.max(0, Math.min(1, Number(cmd.val)));
      if (cur && cur.audio) cur.audio.volume = desiredVol;
    } else if (cmd.op === 'unload') {
      teardown(cur);
      cur = null;
    }
  }

  // Boot probe: verify Widevine EME access immediately.
  (async () => {
    try {
      if (!navigator.requestMediaKeySystemAccess) throw new Error('NO_EME');
      await navigator.requestMediaKeySystemAccess('com.widevine.alpha', [{
        initDataTypes: ['cenc'],
        audioCapabilities: [{ contentType: 'audio/mp4; codecs="mp4a.40.2"', robustness: '' }],
      }]);
      postEvent({ gen: 0, type: 'eme_ok', t: 0, code: 0, msg: '' });
    } catch (e) {
      postEvent({ gen: 0, type: 'eme_fail', t: 0, code: 0, msg: String(e) });
    }
    postEvent({ gen: 0, type: 'ready', t: 0, code: 0, msg: '' });
  })();

  // Command long-poll loop.
  (async () => {
    for (;;) {
      try {
        const r = await fetch('/commands', { headers: HDRS });
        if (r.status === 410 || r.status === 403) return;
        if (r.ok) {
          const list = await r.json();
          if (Array.isArray(list)) {
            for (const cmd of list) handleCommand(cmd);
          }
        }
      } catch (_) {
        await new Promise((res) => setTimeout(res, 250));
      }
    }
  })();
})();
</script>
"#;

// ============================================================================
// Runtime State & Micro-Host Local Server
// ============================================================================

struct ActiveGenMedia {
    gen: u64,
    track: AgentTrackInput,
    media: ResolvedSpotifyMedia,
    explicit_cred: Option<String>,
}

struct MicroHostState {
    server_port: u16,
    auth_key: String,
    child: Mutex<Option<Child>>,
    child_pid: Option<u32>,
    launch_mode: SpotifyLaunchMode,
    server_stop: Option<watch::Sender<bool>>,
    cmd_queue: Mutex<VecDeque<Value>>,
    cmd_notify: Arc<Notify>,
    ready_notify: Arc<Notify>,
    page_ready: AtomicBool,
    eme_status: AtomicU8, // 0=pending, 1=ok, 2=fail
    gens: Mutex<HashMap<u64, Arc<ActiveGenMedia>>>,
}

impl MicroHostState {
    fn is_process_alive(&self) -> bool {
        let Ok(mut g) = self.child.lock() else {
            return false;
        };
        match g.as_mut() {
            Some(ch) => ch.try_wait().ok().flatten().is_none(),
            None => false,
        }
    }

    fn push_command(&self, cmd: Value) {
        if let Ok(mut q) = self.cmd_queue.lock() {
            // Coalesce consecutive volume commands to avoid flooding.
            if cmd.get("op").and_then(Value::as_str) == Some("volume") {
                q.retain(|c| c.get("op").and_then(Value::as_str) != Some("volume"));
            }
            q.push_back(cmd);
        }
        self.cmd_notify.notify_waiters();
    }

    fn drain_commands(&self) -> Vec<Value> {
        self.cmd_queue
            .lock()
            .map(|mut q| q.drain(..).collect())
            .unwrap_or_default()
    }
}

struct LoginWindowState {
    child: Option<Child>,
    child_pid: Option<u32>,
    cdp_port: u16,
    last_ws_url: Option<String>,
    window_visible: bool,
}

struct SpotifyRuntime {
    micro_host: Option<Arc<MicroHostState>>,
    login_win: Option<LoginWindowState>,
    logged_in: bool,
    captured_bearer_token: Option<String>,
    active_gen: u64,
    queue: Vec<AgentTrackInput>,
    queue_index: usize,
    explicit_cred: Option<String>,
    last_state: SmtcState,
    raw_pos_sec: f64,
    raw_pos_at: Option<Instant>,
    is_playing_live: bool,
    saved_resume_pos_sec: f64,
    idle_since: Option<Instant>,
    pause_latch: SpotifyPauseLatch,
    last_emitted_status_fp: Option<StatusFingerprint>,
    last_error: Option<String>,
    active_bitrate_kbps: u32,
}

impl SpotifyRuntime {
    #[inline]
    fn apply_pause_latch(&mut self) {
        self.pause_latch.apply(&mut self.last_state);
    }
}

impl Default for SpotifyRuntime {
    fn default() -> Self {
        Self {
            micro_host: None,
            login_win: None,
            logged_in: false,
            captured_bearer_token: None,
            active_gen: 0,
            queue: Vec::new(),
            queue_index: 0,
            explicit_cred: None,
            last_state: SmtcState::default(),
            raw_pos_sec: 0.0,
            raw_pos_at: None,
            is_playing_live: false,
            saved_resume_pos_sec: 0.0,
            idle_since: None,
            pause_latch: SpotifyPauseLatch::default(),
            last_emitted_status_fp: None,
            last_error: None,
            active_bitrate_kbps: 0,
        }
    }
}

static RUNTIME: Lazy<Mutex<SpotifyRuntime>> = Lazy::new(|| Mutex::new(SpotifyRuntime::default()));

// ============================================================================
// Public Accessors & Settings Helpers
// ============================================================================

pub fn set_wake_hwnd(hwnd: usize) {
    WAKE_HWND.store(hwnd, Ordering::Release);
}

#[inline]
pub fn state_seq() -> u64 {
    SPOTIFY_SEQ.load(Ordering::Acquire)
}

#[inline]
pub fn is_active() -> bool {
    SPOTIFY_ACTIVE.load(Ordering::Acquire)
}

fn wake_ui() {
    SPOTIFY_SEQ.fetch_add(1, Ordering::AcqRel);
    let h = WAKE_HWND.load(Ordering::Acquire);
    if h != 0 {
        unsafe {
            let _ = PostMessageW(
                Some(HWND(h as *mut std::ffi::c_void)),
                WM_APP_AUDIO_WAKE,
                WPARAM(0),
                LPARAM(0),
            );
        }
    }
}

pub fn set_saved_volume(vol: f64) {
    let v = if vol.is_finite() {
        vol.clamp(0.0, 1.0) as f32
    } else {
        0.75f32
    };
    DESIRED_VOLUME_BITS.store(v.to_bits(), Ordering::Release);
}

pub fn get_saved_volume() -> f64 {
    f32::from_bits(DESIRED_VOLUME_BITS.load(Ordering::Acquire)) as f64
}

pub fn set_quality(q: SpotifyQuality) {
    let v = match q {
        SpotifyQuality::Standard128 => 0,
        SpotifyQuality::High256 => 1,
    };
    DESIRED_QUALITY.store(v, Ordering::Release);
}

pub fn get_quality() -> SpotifyQuality {
    match DESIRED_QUALITY.load(Ordering::Acquire) {
        0 => SpotifyQuality::Standard128,
        _ => SpotifyQuality::High256,
    }
}

pub fn set_repeat_one(enabled: bool) {
    REPEAT_ONE.store(enabled, Ordering::Release);
}

pub fn get_queue_tracks() -> Vec<AgentTrackInput> {
    RUNTIME.lock().map(|g| g.queue.clone()).unwrap_or_default()
}

pub fn get_playback_state() -> SmtcState {
    let Ok(mut g) = RUNTIME.lock() else {
        return SmtcState::default();
    };
    let mut st = g.last_state.clone();
    if g.is_playing_live {
        if let Some(at) = g.raw_pos_at {
            let mut pos = g.raw_pos_sec + at.elapsed().as_secs_f64();
            if st.duration_sec > 0.0 {
                pos = pos.clamp(0.0, st.duration_sec);
            }
            st.position_sec = pos;
            st.sampled_at = Some(Instant::now());
        }
    }
    g.pause_latch.apply(&mut st);
    st
}

pub fn take_captured_bearer_token() -> Option<String> {
    RUNTIME
        .lock()
        .ok()
        .and_then(|mut g| g.captured_bearer_token.take())
}

fn build_status_from_runtime(g: &SpotifyRuntime) -> SpotifyWebStatus {
    let micro_running = g.micro_host.is_some();
    let login_open = g.login_win.is_some();
    let running = micro_running || login_open;
    let logged_in = g.logged_in || auth::has_user_session();
    let token_captured = logged_in || g.captured_bearer_token.is_some();
    let window_visible = g.login_win.as_ref().is_some_and(|w| w.window_visible);

    let device_name = g.micro_host.as_ref().map(|host| {
        let kbps = if g.active_bitrate_kbps > 0 {
            format!("{}k AAC", g.active_bitrate_kbps)
        } else {
            get_quality().short_label().to_string()
        };
        let mode_tag = match host.launch_mode {
            SpotifyLaunchMode::ZeroRenderMicroAudio => "零渲染",
            SpotifyLaunchMode::FallbackHiddenWindow => "后台窗口",
            SpotifyLaunchMode::InteractiveLogin => "交互窗口",
        };
        format!("Widevine 本地音频引擎 ({mode_tag}) · {kbps}")
    });

    let status_text = if let Some(ref e) = g.last_error {
        format!("播放异常：{e}")
    } else if login_open {
        "请在弹出的登录窗口中完成 Spotify 登录（完成后将自动安全保存并关闭窗口）".to_string()
    } else if micro_running && logged_in {
        format!(
            "Spotify 本地音频引擎运行中 · {}",
            device_name.as_deref().unwrap_or("Widevine AAC")
        )
    } else if logged_in {
        "已登录 Spotify（自动静默续签，播放时按需启动轻量音频引擎）".to_string()
    } else {
        "游客浏览模式已就绪（点击「登录 Spotify」或粘贴 sp_dc Cookie 解锁完整播放与资料库）"
            .to_string()
    };

    SpotifyWebStatus {
        running,
        logged_in,
        window_visible,
        token_captured,
        device_id: micro_running.then(|| "amlight-widevine-micro".to_string()),
        device_name,
        status_text,
        last_error: g.last_error.clone(),
    }
}

fn status_fingerprint(st: &SpotifyWebStatus) -> StatusFingerprint {
    (
        st.running,
        st.logged_in,
        st.window_visible,
        st.token_captured,
        st.device_id.clone(),
        st.device_name.clone(),
        st.status_text.clone(),
        st.last_error.clone(),
    )
}

pub fn get_status() -> SpotifyWebStatus {
    let Ok(g) = RUNTIME.lock() else {
        return SpotifyWebStatus::default();
    };
    build_status_from_runtime(&g)
}

pub fn take_status_if_changed() -> Option<SpotifyWebStatus> {
    let Ok(mut g) = RUNTIME.lock() else {
        return None;
    };
    let st = build_status_from_runtime(&g);
    let fp = status_fingerprint(&st);
    if g.last_emitted_status_fp.as_ref() == Some(&fp) {
        return None;
    }
    g.last_emitted_status_fp = Some(fp);
    Some(st)
}

// ============================================================================
// Browser Discovery, Launch Arguments & Window Visibility Helpers
// ============================================================================

fn find_chromium_browser() -> Option<PathBuf> {
    let mut candidates = vec![
        PathBuf::from(r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe"),
        PathBuf::from(r"C:\Program Files\Microsoft\Edge\Application\msedge.exe"),
        PathBuf::from(r"C:\Program Files\Google\Chrome\Application\chrome.exe"),
        PathBuf::from(r"C:\Program Files (x86)\Google\Chrome\Application\chrome.exe"),
    ];
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        let base = PathBuf::from(local);
        candidates.push(base.join(r"Microsoft\Edge\Application\msedge.exe"));
        candidates.push(base.join(r"Google\Chrome\Application\chrome.exe"));
    }
    candidates.into_iter().find(|p| p.is_file())
}

fn spotify_login_profile_dir() -> PathBuf {
    let dir = auth::spotify_data_dir().join("spotify_edge_profile");
    let _ = std::fs::create_dir_all(&dir);
    dir
}

fn spotify_audio_profile_dir() -> PathBuf {
    let dir = auth::spotify_data_dir().join("spotify_audio_profile");
    let _ = std::fs::create_dir_all(&dir);
    dir
}

fn allocate_local_port() -> Result<u16, String> {
    let listener = StdTcpListener::bind("127.0.0.1:0")
        .map_err(|e| format!("无法分配 Spotify 本地端口: {e}"))?;
    let port = listener
        .local_addr()
        .map_err(|e| format!("读取本地端口失败: {e}"))?
        .port();
    drop(listener);
    Ok(port)
}

/// Builds Chromium/Edge launch arguments for a given `SpotifyLaunchMode`.
/// Preserves Widevine CDM (never passes `--disable-component-update`).
pub fn build_edge_launch_args_for_mode(
    profile: &Path,
    cdp_port: Option<u16>,
    start_url: &str,
    mode: SpotifyLaunchMode,
) -> Vec<String> {
    let mut args = match mode {
        SpotifyLaunchMode::ZeroRenderMicroAudio => vec![
            "--headless=new".to_string(),
            format!("--user-data-dir={}", profile.display()),
            format!("--disk-cache-size={SPOTIFY_DISK_CACHE_BYTES}"),
            format!("--media-cache-size={SPOTIFY_MEDIA_CACHE_BYTES}"),
            "--autoplay-policy=no-user-gesture-required".to_string(),
            "--no-first-run".to_string(),
            "--no-default-browser-check".to_string(),
            "--disable-extensions".to_string(),
            "--disable-sync".to_string(),
            "--disable-default-apps".to_string(),
            "--disable-translate".to_string(),
            "--disable-component-extensions-with-background-pages".to_string(),
            "--disable-background-timer-throttling".to_string(),
            "--disable-renderer-backgrounding".to_string(),
            "--disable-gpu".to_string(),
            "--renderer-process-limit=1".to_string(),
            "--disable-features=HardwareMediaKeyHandling,MediaSessionService,msEdgeSidebarV2,EdgeDiscover,Translate,OptimizationHints,MediaRouter".to_string(),
            "--window-size=320,240".to_string(),
            start_url.to_string(),
        ],
        SpotifyLaunchMode::FallbackHiddenWindow => vec![
            format!("--user-data-dir={}", profile.display()),
            format!("--app={start_url}"),
            format!("--disk-cache-size={SPOTIFY_DISK_CACHE_BYTES}"),
            format!("--media-cache-size={SPOTIFY_MEDIA_CACHE_BYTES}"),
            "--autoplay-policy=no-user-gesture-required".to_string(),
            "--no-first-run".to_string(),
            "--no-default-browser-check".to_string(),
            "--disable-extensions".to_string(),
            "--disable-sync".to_string(),
            "--disable-default-apps".to_string(),
            "--disable-translate".to_string(),
            "--disable-component-extensions-with-background-pages".to_string(),
            "--disable-background-timer-throttling".to_string(),
            "--disable-renderer-backgrounding".to_string(),
            "--renderer-process-limit=1".to_string(),
            "--disable-features=HardwareMediaKeyHandling,MediaSessionService,msEdgeSidebarV2,EdgeDiscover,Translate,OptimizationHints,MediaRouter".to_string(),
            "--window-position=-2400,-2400".to_string(),
            "--window-size=320,240".to_string(),
        ],
        SpotifyLaunchMode::InteractiveLogin => vec![
            format!("--user-data-dir={}", profile.display()),
            format!("--app={start_url}"),
            format!("--disk-cache-size={SPOTIFY_DISK_CACHE_BYTES}"),
            format!("--media-cache-size={SPOTIFY_MEDIA_CACHE_BYTES}"),
            "--autoplay-policy=no-user-gesture-required".to_string(),
            "--no-first-run".to_string(),
            "--no-default-browser-check".to_string(),
            "--window-size=980,720".to_string(),
        ],
    };
    if let Some(p) = cdp_port {
        args.insert(1, format!("--remote-debugging-port={p}"));
    }
    args
}

/// Backwards-compatible helper preserved for external callers/tests.
pub fn build_edge_launch_args(
    profile: &Path,
    port: u16,
    start_url: &str,
    show_window: bool,
) -> Vec<String> {
    let mode = if show_window {
        SpotifyLaunchMode::InteractiveLogin
    } else {
        SpotifyLaunchMode::FallbackHiddenWindow
    };
    build_edge_launch_args_for_mode(profile, Some(port), start_url, mode)
}

fn hide_or_show_pid_windows(pid: u32, visible: bool) -> bool {
    struct EnumCtx {
        pid: u32,
        visible: bool,
        matched: bool,
    }
    let mut ctx = EnumCtx {
        pid,
        visible,
        matched: false,
    };

    unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> windows::core::BOOL {
        let ctx = &mut *(lparam.0 as *mut EnumCtx);
        let mut wpid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut wpid));
        if wpid != ctx.pid {
            return windows::core::BOOL(1);
        }
        let mut cls_buf = [0u16; 64];
        let cls_len = GetClassNameW(hwnd, &mut cls_buf);
        if cls_len <= 0 {
            return windows::core::BOOL(1);
        }
        if String::from_utf16_lossy(&cls_buf[..cls_len as usize]) != "Chrome_WidgetWin_1" {
            return windows::core::BOOL(1);
        }
        if let Ok(owner) = GetWindow(hwnd, GW_OWNER) {
            if !owner.0.is_null() {
                return windows::core::BOOL(1);
            }
        }
        if GetWindowTextLengthW(hwnd) <= 0 {
            return windows::core::BOOL(1);
        }

        ctx.matched = true;
        if ctx.visible {
            let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
            let new_ex = (ex & !(WS_EX_TOOLWINDOW.0 as isize)) | (WS_EX_APPWINDOW.0 as isize);
            let _ = SetWindowLongPtrW(hwnd, GWL_EXSTYLE, new_ex);
            let mut rc = RECT::default();
            if GetWindowRect(hwnd, &mut rc).is_ok()
                && (rc.left < -500 || rc.top < -500 || rc.right < 80 || rc.bottom < 80)
            {
                let _ = SetWindowPos(
                    hwnd,
                    None,
                    140,
                    80,
                    980,
                    720,
                    SWP_NOZORDER | SWP_SHOWWINDOW,
                );
            }
            let _ = ShowWindow(hwnd, SW_RESTORE);
            let _ = SetForegroundWindow(hwnd);
        } else {
            let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
            let new_ex = (ex | (WS_EX_TOOLWINDOW.0 as isize)) & !(WS_EX_APPWINDOW.0 as isize);
            let _ = SetWindowLongPtrW(hwnd, GWL_EXSTYLE, new_ex);
            if IsWindowVisible(hwnd).as_bool() {
                let _ = ShowWindow(hwnd, SW_HIDE);
            }
        }
        windows::core::BOOL(1)
    }

    unsafe {
        let _ = EnumWindows(Some(enum_proc), LPARAM(&mut ctx as *mut EnumCtx as isize));
    }
    ctx.matched
}

// ============================================================================
// Localhost HTTP/1.1 Server for Zero-SPA Micro-Player
// ============================================================================

const MAX_LOCAL_HTTP_BODY_BYTES: usize = 2 * 1024 * 1024;
const LOCAL_HTTP_BODY_TIMEOUT_SECS: u64 = 15;

fn generate_auth_key_64() -> Result<String, String> {
    use windows::Win32::Security::Cryptography::{
        BCryptGenRandom, BCRYPT_USE_SYSTEM_PREFERRED_RNG,
    };
    let mut bytes = [0u8; 32];
    unsafe {
        BCryptGenRandom(None, &mut bytes, BCRYPT_USE_SYSTEM_PREFERRED_RNG)
            .ok()
            .map_err(|e| format!("生成本地音频通信密钥失败 (BCryptGenRandom): {e}"))?;
    }
    let mut out = String::with_capacity(64);
    for b in bytes {
        out.push_str(&format!("{b:02x}"));
    }
    Ok(out)
}

async fn write_http_response_with_conn(
    stream: &mut TcpStream,
    status_line: &str,
    content_type: &str,
    body: &[u8],
    close_conn: bool,
) -> Result<(), std::io::Error> {
    let conn = if close_conn { "close" } else { "keep-alive" };
    let header = format!(
        "HTTP/1.1 {status_line}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: {conn}\r\n\r\n",
        body.len()
    );
    stream.write_all(header.as_bytes()).await?;
    if !body.is_empty() {
        stream.write_all(body).await?;
    }
    stream.flush().await
}

async fn write_http_response(
    stream: &mut TcpStream,
    status_line: &str,
    content_type: &str,
    body: &[u8],
) -> Result<(), std::io::Error> {
    write_http_response_with_conn(stream, status_line, content_type, body, false).await
}

async fn write_http_error_close(
    stream: &mut TcpStream,
    status_line: &str,
    body: &[u8],
) -> Result<(), std::io::Error> {
    write_http_response_with_conn(stream, status_line, "text/plain", body, true).await
}

async fn handle_micro_http_connection(
    mut stream: TcpStream,
    host: Arc<MicroHostState>,
    mut stop_rx: watch::Receiver<bool>,
) {
    let _ = stream.set_nodelay(true);
    let expected_host = format!("127.0.0.1:{}", host.server_port);

    loop {
        let mut head_buf = Vec::with_capacity(1024);
        let mut byte = [0u8; 1];
        let read_ok = tokio::select! {
            _ = stop_rx.changed() => false,
            res = async {
                loop {
                    match stream.read(&mut byte).await {
                        Ok(0) => return false,
                        Ok(_) => {
                            head_buf.push(byte[0]);
                            if head_buf.ends_with(b"\r\n\r\n") {
                                return true;
                            }
                            if head_buf.len() > 16384 {
                                return false;
                            }
                        }
                        Err(_) => return false,
                    }
                }
            } => res,
        };
        if !read_ok {
            break;
        }

        let head_str = String::from_utf8_lossy(&head_buf);
        let mut lines = head_str.lines();
        let Some(req_line) = lines.next() else {
            break;
        };
        let mut parts = req_line.split_whitespace();
        let method = parts.next().unwrap_or("GET").to_string();
        let target = parts.next().unwrap_or("/").to_string();

        let mut req_host = String::new();
        let mut req_key = String::new();
        let mut content_len: Option<usize> = None;
        let mut bad_content_len = false;
        let mut payload_too_large = false;
        let mut wants_close = false;
        for line in lines {
            if let Some((k, v)) = line.split_once(':') {
                let kl = k.trim().to_ascii_lowercase();
                let vv = v.trim();
                match kl.as_str() {
                    "host" => req_host = vv.to_string(),
                    "x-amlight-key" => req_key = vv.to_string(),
                    "content-length" => match vv.parse::<usize>() {
                        Ok(n) if n > MAX_LOCAL_HTTP_BODY_BYTES => {
                            payload_too_large = true;
                        }
                        Ok(n) => {
                            if content_len.is_some_and(|prev| prev != n) {
                                bad_content_len = true;
                            } else {
                                content_len = Some(n);
                            }
                        }
                        Err(_) => {
                            bad_content_len = true;
                        }
                    },
                    "connection" if vv.eq_ignore_ascii_case("close") => wants_close = true,
                    _ => {}
                }
            }
        }

        if bad_content_len {
            let _ = write_http_error_close(&mut stream, "400 Bad Request", b"bad content-length")
                .await;
            break;
        }

        // Strict Host header validation prevents DNS rebinding attacks.
        if req_host != expected_host {
            let _ = write_http_error_close(&mut stream, "403 Forbidden", b"forbidden").await;
            break;
        }

        if payload_too_large {
            let _ = write_http_error_close(
                &mut stream,
                "413 Payload Too Large",
                b"payload too large",
            )
            .await;
            break;
        }

        let content_len = content_len.unwrap_or(0);
        let mut req_body = vec![0u8; content_len];
        if content_len > 0 {
            let body_ok = tokio::select! {
                _ = stop_rx.changed() => false,
                res = tokio::time::timeout(
                    Duration::from_secs(LOCAL_HTTP_BODY_TIMEOUT_SECS),
                    stream.read_exact(&mut req_body),
                ) => matches!(res, Ok(Ok(_))),
            };
            if !body_ok {
                break;
            }
        }

        let (path, query) = target.split_once('?').unwrap_or((target.as_str(), ""));

        // Root HTML page is served without header key (hash fragment carries key to JS).
        if method == "GET" && path == "/" {
            if write_http_response(
                &mut stream,
                "200 OK",
                "text/html; charset=utf-8",
                MICRO_PLAYER_HTML.as_bytes(),
            )
            .await
            .is_err()
            {
                break;
            }
            if wants_close {
                break;
            }
            continue;
        }

        // All API endpoints require the per-run secret key.
        if req_key != host.auth_key {
            let _ = write_http_error_close(&mut stream, "403 Forbidden", b"forbidden").await;
            break;
        }

        let write_res = match (method.as_str(), path) {
            ("GET", "/commands") => {
                let mut cmds = host.drain_commands();
                if cmds.is_empty() {
                    let notified = host.cmd_notify.notified();
                    tokio::select! {
                        _ = notified => { cmds = host.drain_commands(); }
                        _ = tokio::time::sleep(Duration::from_secs(20)) => {}
                        _ = stop_rx.changed() => {
                            let _ = write_http_response(&mut stream, "410 Gone", "application/json", b"[]").await;
                            break;
                        }
                    }
                }
                let body = serde_json::to_vec(&cmds).unwrap_or_else(|_| b"[]".to_vec());
                write_http_response(&mut stream, "200 OK", "application/json", &body).await
            }
            ("POST", "/event") => {
                if let Ok(ev) = serde_json::from_slice::<Value>(&req_body) {
                    handle_micro_player_event(&host, &ev);
                }
                write_http_response(&mut stream, "204 No Content", "text/plain", b"").await
            }
            ("GET", "/cert") => {
                let cert_res = fetch_widevine_certificate().await;
                match cert_res {
                    Ok(bytes) => {
                        write_http_response(
                            &mut stream,
                            "200 OK",
                            "application/octet-stream",
                            &bytes,
                        )
                        .await
                    }
                    Err(e) => {
                        write_http_response(
                            &mut stream,
                            "502 Bad Gateway",
                            "text/plain",
                            e.as_bytes(),
                        )
                        .await
                    }
                }
            }
            ("POST", "/license") => {
                let gen_id = parse_query_u64(query, "gen").unwrap_or(0);
                let active = host
                    .gens
                    .lock()
                    .ok()
                    .and_then(|m| m.get(&gen_id).cloned());
                match active {
                    None => {
                        write_http_response(&mut stream, "410 Gone", "text/plain", b"stale gen")
                            .await
                    }
                    Some(gmedia) => {
                        match spotify_api::spclient_post_bytes(
                            "/widevine-license/v1/audio/license",
                            &req_body,
                            "application/octet-stream",
                            gmedia.explicit_cred.as_deref(),
                        )
                        .await
                        {
                            Ok((200, bytes, _)) => {
                                write_http_response(
                                    &mut stream,
                                    "200 OK",
                                    "application/octet-stream",
                                    &bytes,
                                )
                                .await
                            }
                            Ok((status, bytes, retry_after)) => {
                                handle_license_rejection(&gmedia, status, retry_after.as_deref());
                                let status_line = match status {
                                    401 => "401 Unauthorized",
                                    403 => "403 Forbidden",
                                    429 => "429 Too Many Requests",
                                    _ => "502 Bad Gateway",
                                };
                                write_http_response(
                                    &mut stream,
                                    status_line,
                                    "application/octet-stream",
                                    &bytes,
                                )
                                .await
                            }
                            Err(e) => {
                                write_http_response(
                                    &mut stream,
                                    "502 Bad Gateway",
                                    "text/plain",
                                    e.as_bytes(),
                                )
                                .await
                            }
                        }
                    }
                }
            }
            ("GET", p) if p.starts_with("/m/") => {
                let rest = &p[3..];
                if let Some((gen_s, part)) = rest.split_once('/') {
                    let gen_id: u64 = gen_s.parse().unwrap_or(0);
                    let active = host
                        .gens
                        .lock()
                        .ok()
                        .and_then(|m| m.get(&gen_id).cloned());
                    match active {
                        None => {
                            write_http_response(&mut stream, "404 Not Found", "text/plain", b"")
                                .await
                        }
                        Some(gmedia) => match part {
                            "meta.json" => {
                                let segs: Vec<Value> = gmedia
                                    .media
                                    .hls
                                    .segments
                                    .iter()
                                    .map(|s| {
                                        json!({
                                            "i": s.index,
                                            "start": s.start_sec,
                                            "dur": s.duration_sec
                                        })
                                    })
                                    .collect();
                                let meta = json!({
                                    "duration": gmedia.media.duration_sec,
                                    "codec": gmedia.media.hls.codec,
                                    "psshBase64": gmedia.media.hls.pssh_base64,
                                    "hasInit": gmedia.media.hls.init_url.is_some(),
                                    "segments": segs
                                });
                                let body = serde_json::to_vec(&meta).unwrap_or_default();
                                write_http_response(&mut stream, "200 OK", "application/json", &body)
                                    .await
                            }
                            "init" => {
                                if let Some(ref init_u) = gmedia.media.hls.init_url {
                                    match fetch_segment_bytes(
                                        &gmedia.media.file_id,
                                        init_u,
                                        gmedia.media.hls.init_byte_range,
                                        gmedia.explicit_cred.as_deref(),
                                    )
                                    .await
                                    {
                                        Ok(bytes) => {
                                            write_http_response(
                                                &mut stream,
                                                "200 OK",
                                                "application/octet-stream",
                                                &bytes,
                                            )
                                            .await
                                        }
                                        Err(e) => {
                                            write_http_response(
                                                &mut stream,
                                                "502 Bad Gateway",
                                                "text/plain",
                                                e.as_bytes(),
                                            )
                                            .await
                                        }
                                    }
                                } else {
                                    write_http_response(
                                        &mut stream,
                                        "404 Not Found",
                                        "text/plain",
                                        b"",
                                    )
                                    .await
                                }
                            }
                            idx_str => {
                                if let Ok(idx) = idx_str.parse::<usize>() {
                                    if let Some(seg) = gmedia.media.hls.segments.get(idx) {
                                        match fetch_segment_bytes(
                                            &gmedia.media.file_id,
                                            &seg.url,
                                            seg.byte_range,
                                            gmedia.explicit_cred.as_deref(),
                                        )
                                        .await
                                        {
                                            Ok(bytes) => {
                                                write_http_response(
                                                    &mut stream,
                                                    "200 OK",
                                                    "application/octet-stream",
                                                    &bytes,
                                                )
                                                .await
                                            }
                                            Err(e) => {
                                                write_http_response(
                                                    &mut stream,
                                                    "502 Bad Gateway",
                                                    "text/plain",
                                                    e.as_bytes(),
                                                )
                                                .await
                                            }
                                        }
                                    } else {
                                        write_http_response(
                                            &mut stream,
                                            "404 Not Found",
                                            "text/plain",
                                            b"",
                                        )
                                        .await
                                    }
                                } else {
                                    write_http_response(
                                        &mut stream,
                                        "404 Not Found",
                                        "text/plain",
                                        b"",
                                    )
                                    .await
                                }
                            }
                        },
                    }
                } else {
                    write_http_response(&mut stream, "404 Not Found", "text/plain", b"").await
                }
            }
            _ => write_http_response(&mut stream, "404 Not Found", "text/plain", b"").await,
        };

        if write_res.is_err() || wants_close {
            break;
        }
    }
}

fn parse_query_u64(query: &str, key: &str) -> Option<u64> {
    for pair in query.split('&') {
        if let Some((k, v)) = pair.split_once('=') {
            if k == key {
                return v.parse::<u64>().ok();
            }
        }
    }
    None
}

async fn fetch_widevine_certificate() -> Result<Vec<u8>, String> {
    if let Ok(g) = WIDEVINE_CERT_CACHE.lock() {
        if let Some(ref c) = *g {
            return Ok(c.clone());
        }
    }
    let (status, bytes, _) = spotify_api::spclient_get_raw(
        "/widevine-license/v1/application-certificate",
        "application/octet-stream",
        false,
        None,
    )
    .await?;
    if status != 200 || bytes.is_empty() {
        return Err(format!("获取 Widevine 证书失败 (HTTP {status})"));
    }
    if let Ok(mut g) = WIDEVINE_CERT_CACHE.lock() {
        *g = Some(bytes.clone());
    }
    Ok(bytes)
}

fn handle_license_rejection(gmedia: &Arc<ActiveGenMedia>, status: u16, retry_after: Option<&str>) {
    if status == 403 && gmedia.media.bitrate_bps > 128_000 {
        // Free account cannot license 256k: latch downgrade to 128k and reload seamlessly!
        let uri = format!("spotify:track:{}", gmedia.media.track_id);
        FREE_DOWNGRADE_LATCHED.store(true, Ordering::Release);
        if let Ok(mut s) = DENIED_HIGH_QUALITY_URIS.lock() {
            s.insert(uri);
        }
        let gen_expected = gmedia.gen;
        let track = gmedia.track.clone();
        let cred = gmedia.explicit_cred.clone();
        tokio::spawn(async move {
            let still_current = RUNTIME
                .lock()
                .map(|g| g.active_gen == gen_expected)
                .unwrap_or(false);
            if still_current {
                let _ = load_and_play_single_track(track, 0.0, true, cred.as_deref()).await;
            }
        });
        return;
    }

    let err_msg = match status {
        401 => "Spotify Widevine 授权认证失败 (401)，请重新登录".to_string(),
        403 => "当前 Spotify 账号或地区无权播放此曲目 (403)".to_string(),
        429 => match retry_after {
            Some(ra) => format!("Spotify 播放授权请求过于频繁 (429)，请等待 {ra} 秒后重试"),
            None => "Spotify 播放授权请求过于频繁 (429)，请稍后再试".to_string(),
        },
        _ => format!("Spotify Widevine 授权失败 (HTTP {status})"),
    };
    if let Ok(mut g) = RUNTIME.lock() {
        if g.active_gen == gmedia.gen {
            g.last_error = Some(err_msg);
            g.is_playing_live = false;
            g.last_state.status = "Paused".to_string();
        }
    }
    wake_ui();
}

fn handle_micro_player_event(host: &Arc<MicroHostState>, ev: &Value) {
    let ev_type = ev.get("type").and_then(Value::as_str).unwrap_or_default();
    let gen = ev.get("gen").and_then(Value::as_u64).unwrap_or(0);
    let pos_sec = ev.get("t").and_then(Value::as_f64).unwrap_or(0.0).max(0.0);
    let code = ev.get("code").and_then(Value::as_u64).unwrap_or(0);
    let msg = ev.get("msg").and_then(Value::as_str).unwrap_or_default();

    match ev_type {
        "ready" => {
            host.page_ready.store(true, Ordering::Release);
            host.ready_notify.notify_waiters();
            return;
        }
        "eme_ok" => {
            host.eme_status.store(1, Ordering::Release);
            host.ready_notify.notify_waiters();
            return;
        }
        "eme_fail" => {
            host.eme_status.store(2, Ordering::Release);
            host.ready_notify.notify_waiters();
            return;
        }
        _ => {}
    }

    let mut auto_advance_next: Option<(AgentTrackInput, Option<String>)> = None;

    if let Ok(mut g) = RUNTIME.lock() {
        if gen != 0 && gen != g.active_gen {
            return;
        }
        match ev_type {
            "playing" => {
                g.is_playing_live = true;
                g.idle_since = None;
                g.raw_pos_sec = pos_sec;
                g.raw_pos_at = Some(Instant::now());
                g.saved_resume_pos_sec = pos_sec;
                g.last_error = None;
                g.last_state.status = "Playing".to_string();
                g.last_state.position_sec = pos_sec;
                g.last_state.sampled_at = Some(Instant::now());
                g.apply_pause_latch();
            }
            "pause" => {
                g.is_playing_live = false;
                g.idle_since = Some(Instant::now());
                g.raw_pos_sec = pos_sec;
                g.raw_pos_at = Some(Instant::now());
                g.saved_resume_pos_sec = pos_sec;
                g.last_state.status = "Paused".to_string();
                g.last_state.position_sec = pos_sec;
                g.last_state.sampled_at = Some(Instant::now());
                g.apply_pause_latch();
            }
            "waiting" => {
                g.raw_pos_sec = pos_sec;
                g.raw_pos_at = Some(Instant::now());
            }
            "time" | "seeked" => {
                g.raw_pos_sec = pos_sec;
                g.raw_pos_at = Some(Instant::now());
                g.saved_resume_pos_sec = pos_sec;
                g.last_state.position_sec = pos_sec;
                g.last_state.sampled_at = Some(Instant::now());
                if ev_type == "seeked" {
                    g.pause_latch.reset();
                }
                g.apply_pause_latch();
            }
            "ended" => {
                g.is_playing_live = false;
                g.idle_since = Some(Instant::now());
                g.last_state.status = "Paused".to_string();
                g.saved_resume_pos_sec = 0.0;
                if REPEAT_ONE.load(Ordering::Acquire) {
                    if let Some(tr) = g.queue.get(g.queue_index).cloned() {
                        auto_advance_next = Some((tr, g.explicit_cred.clone()));
                    }
                } else if g.queue_index + 1 < g.queue.len() {
                    g.queue_index += 1;
                    if let Some(tr) = g.queue.get(g.queue_index).cloned() {
                        auto_advance_next = Some((tr, g.explicit_cred.clone()));
                    }
                }
            }
            "error" => {
                // Ignore transient 403 when Free downgrade reload is already running.
                if !(code == 403 && FREE_DOWNGRADE_LATCHED.load(Ordering::Acquire)) {
                    g.is_playing_live = false;
                    g.idle_since = Some(Instant::now());
                    g.last_state.status = "Paused".to_string();
                    if g.last_error.is_none() && !msg.is_empty() {
                        g.last_error = Some(format!("Spotify 播放错误: {msg}"));
                    }
                }
            }
            _ => {}
        }
    }

    wake_ui();

    if let Some((next_track, cred)) = auto_advance_next {
        tokio::spawn(async move {
            let _ = load_and_play_single_track(next_track, 0.0, true, cred.as_deref()).await;
        });
    }
}

// ============================================================================
// Micro-Host Lifecycle (Zero-Render -> FallbackHiddenWindow + 5-min Idle Reap)
// ============================================================================

async fn ensure_micro_host_started() -> Result<Arc<MicroHostState>, String> {
    ensure_auth_hook_registered();

    {
        let Ok(mut g) = RUNTIME.lock() else {
            return Err("Spotify 运行时锁异常".to_string());
        };
        if let Some(ref host) = g.micro_host {
            if host.page_ready.load(Ordering::Acquire) && host.is_process_alive() {
                return Ok(host.clone());
            }
            if let Some(dead) = g.micro_host.take() {
                teardown_micro_host_instance(dead);
            }
        }
        g.last_error = None;
    }

    let _guard = LIFECYCLE_LOCK.lock().await;
    let expected_gen = LIFECYCLE_GEN.load(Ordering::Acquire);

    if let Ok(g) = RUNTIME.lock() {
        if let Some(ref host) = g.micro_host {
            if host.page_ready.load(Ordering::Acquire) && host.is_process_alive() {
                return Ok(host.clone());
            }
        }
    }

    let browser = find_chromium_browser().ok_or_else(|| {
        "未在本机找到 Microsoft Edge 或 Chrome，无法启动 Spotify Widevine 音频引擎".to_string()
    })?;

    let mut attempt_mode = if ZERO_RENDER_WIDEVINE_FAILED.load(Ordering::Acquire) {
        SpotifyLaunchMode::FallbackHiddenWindow
    } else {
        SpotifyLaunchMode::ZeroRenderMicroAudio
    };

    for attempt in 0..2u8 {
        if LIFECYCLE_GEN.load(Ordering::Acquire) != expected_gen {
            return Err("Spotify 引擎已关闭".to_string());
        }

        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .map_err(|e| format!("绑定 Spotify 本地音频代理端口失败: {e}"))?;
        let port = listener
            .local_addr()
            .map_err(|e| format!("读取本地音频代理端口失败: {e}"))?
            .port();
        let auth_key = generate_auth_key_64()?;
        let (stop_tx, stop_rx) = watch::channel(false);

        let url = format!("http://127.0.0.1:{port}/#k={auth_key}");
        let profile = spotify_audio_profile_dir();
        let args = build_edge_launch_args_for_mode(&profile, None, &url, attempt_mode);

        let mut cmd = Command::new(&browser);
        for a in args {
            cmd.arg(a);
        }
        cmd.stdout(Stdio::null()).stderr(Stdio::null());
        let child = cmd
            .spawn()
            .map_err(|e| format!("启动 Spotify Widevine 轻量音频引擎失败: {e}"))?;
        let pid = child.id();

        let host = Arc::new(MicroHostState {
            server_port: port,
            auth_key,
            child: Mutex::new(Some(child)),
            child_pid: Some(pid),
            launch_mode: attempt_mode,
            server_stop: Some(stop_tx),
            cmd_queue: Mutex::new(VecDeque::new()),
            cmd_notify: Arc::new(Notify::new()),
            ready_notify: Arc::new(Notify::new()),
            page_ready: AtomicBool::new(false),
            eme_status: AtomicU8::new(0),
            gens: Mutex::new(HashMap::new()),
        });

        // Spawn localhost HTTP accept loop.
        let host_srv = host.clone();
        let mut accept_stop = stop_rx.clone();
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = accept_stop.changed() => break,
                    acc = listener.accept() => {
                        match acc {
                            Ok((stream, _)) => {
                                let h = host_srv.clone();
                                let sr = accept_stop.clone();
                                tokio::spawn(handle_micro_http_connection(stream, h, sr));
                            }
                            Err(_) => break,
                        }
                    }
                }
            }
        });

        // Wait up to 8 seconds for `ready` + Widevine EME probe.
        let deadline = Instant::now() + Duration::from_secs(8);
        let mut hid_once = false;
        while Instant::now() < deadline {
            if LIFECYCLE_GEN.load(Ordering::Acquire) != expected_gen {
                teardown_micro_host_instance(host);
                return Err("Spotify 引擎已关闭".to_string());
            }
            if attempt_mode == SpotifyLaunchMode::FallbackHiddenWindow && !hid_once {
                hid_once = hide_or_show_pid_windows(pid, false);
            }
            let ready = host.page_ready.load(Ordering::Acquire);
            let eme = host.eme_status.load(Ordering::Acquire);
            if ready && eme != 0 {
                break;
            }
            let _ = tokio::time::timeout(
                Duration::from_millis(150),
                host.ready_notify.notified(),
            )
            .await;
        }

        let ready = host.page_ready.load(Ordering::Acquire);
        let eme = host.eme_status.load(Ordering::Acquire);
        if ready && eme == 1 {
            if attempt_mode == SpotifyLaunchMode::FallbackHiddenWindow {
                let _ = hide_or_show_pid_windows(pid, false);
            }
            host.push_command(json!({ "op": "volume", "val": get_saved_volume() }));
            if let Ok(mut g) = RUNTIME.lock() {
                g.micro_host = Some(host.clone());
                g.last_error = None;
            }
            SPOTIFY_ACTIVE.store(true, Ordering::Release);
            spawn_idle_reaper(expected_gen);
            wake_ui();
            return Ok(host);
        }

        // Teardown failed attempt and retry once with FallbackHiddenWindow if zero-render Widevine failed.
        teardown_micro_host_instance(host);
        if attempt == 0 && attempt_mode == SpotifyLaunchMode::ZeroRenderMicroAudio {
            if ready && eme == 2 {
                ZERO_RENDER_WIDEVINE_FAILED.store(true, Ordering::Release);
            }
            attempt_mode = SpotifyLaunchMode::FallbackHiddenWindow;
            continue;
        }
        return Err("Spotify Widevine 音频引擎启动超时或浏览器不支持 Widevine DRM".to_string());
    }

    Err("无法启动 Spotify Widevine 音频引擎".to_string())
}

fn teardown_micro_host_instance(host: Arc<MicroHostState>) {
    if let Some(ref tx) = host.server_stop {
        let _ = tx.send(true);
    }
    host.cmd_notify.notify_waiters();
    if let Some(pid) = host.child_pid {
        // Kill the specific Edge micro-audio process tree cleanly without flashing a console window.
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let _ = Command::new("taskkill")
            .args(["/PID", &pid.to_string(), "/T", "/F"])
            .creation_flags(CREATE_NO_WINDOW)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    if let Ok(mut ch_g) = host.child.lock() {
        if let Some(mut ch) = ch_g.take() {
            let _ = ch.kill();
            let _ = ch.wait();
        }
    }
}

fn spawn_idle_reaper(expected_gen: u64) {
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_secs(30));
        interval.tick().await;
        loop {
            interval.tick().await;
            if LIFECYCLE_GEN.load(Ordering::Acquire) != expected_gen {
                break;
            }
            let should_reap = RUNTIME
                .lock()
                .map(|g| {
                    g.micro_host.is_some()
                        && !g.is_playing_live
                        && g.idle_since
                            .is_some_and(|t| t.elapsed() >= Duration::from_secs(IDLE_SHUTDOWN_SECS))
                })
                .unwrap_or(false);
            if should_reap {
                let host_opt = RUNTIME.lock().ok().and_then(|mut g| {
                    if !g.is_playing_live {
                        g.micro_host.take()
                    } else {
                        None
                    }
                });
                if let Some(h) = host_opt {
                    teardown_micro_host_instance(h);
                    wake_ui();
                }
                break;
            }
        }
    });
}

// ============================================================================
// Playback & Queue Control
// ============================================================================

async fn load_and_play_single_track(
    track: AgentTrackInput,
    start_pos_sec: f64,
    want_play: bool,
    explicit_cred: Option<&str>,
) -> Result<SmtcState, String> {
    let clean_id = track
        .catalog_id
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .map(spotify_api::strip_sp_prefix)
        .unwrap_or_else(|| spotify_api::strip_sp_prefix(&track.id))
        .to_string();
    if clean_id.is_empty() {
        return Err("无效的 Spotify 曲目 ID".to_string());
    }

    let quality = get_quality();
    let (host, media) = tokio::try_join!(
        ensure_micro_host_started(),
        resolve_track_media(&clean_id, quality, explicit_cred)
    )?;

    let kbps = (media.bitrate_bps / 1000).max(96);
    let dur = if media.duration_sec > 0.0 {
        media.duration_sec
    } else {
        track.duration_sec
    };
    let pos_clamped = if dur > 0.0 {
        start_pos_sec.clamp(0.0, dur)
    } else {
        start_pos_sec.max(0.0)
    };

    let next_gen = {
        let mut g = RUNTIME
            .lock()
            .map_err(|_| "Spotify 运行时锁异常".to_string())?;
        g.active_gen = g.active_gen.wrapping_add(1).max(1);
        g.active_bitrate_kbps = kbps;
        g.raw_pos_sec = pos_clamped;
        g.raw_pos_at = Some(Instant::now());
        g.saved_resume_pos_sec = pos_clamped;
        g.is_playing_live = want_play;
        g.idle_since = if want_play { None } else { Some(Instant::now()) };
        g.last_error = None;
        g.pause_latch.reset();
        g.last_state = SmtcState {
            active: true,
            app_id: "AMLight.Spotify".to_string(),
            title: track.name.clone(),
            artist: track.artist_name.clone(),
            album: track.album_name.clone(),
            status: if want_play {
                "Playing".to_string()
            } else {
                "Paused".to_string()
            },
            position_sec: pos_clamped,
            duration_sec: dur,
            thumbnail_base64: None,
            artwork_url: track.artwork_url.clone(),
            backend_mode: "spotify".to_string(),
            audio_quality: Some(format!("Spotify AAC {kbps}k")),
            volume: Some(get_saved_volume()),
            agent_pid: None,
            adam_id: Some(format!("sp:{clean_id}")),
            stream_specs: None,
            sampled_at: Some(Instant::now()),
            timeline_updated_univ: 0,
            position_is_calibrated: true,
        };
        g.active_gen
    };

    let active_media = Arc::new(ActiveGenMedia {
        gen: next_gen,
        track: track.clone(),
        media: media.clone(),
        explicit_cred: explicit_cred.map(str::to_string),
    });

    if let Ok(mut gm) = host.gens.lock() {
        gm.clear();
        gm.insert(next_gen, active_media);
    }

    host.push_command(json!({
        "op": "load",
        "gen": next_gen,
        "pos": pos_clamped,
        "play": want_play
    }));

    // Kick off non-blocking prefetch of the next track's manifest + init + first segment.
    schedule_next_track_prefetch(explicit_cred.map(str::to_string));

    wake_ui();
    Ok(get_playback_state())
}

fn schedule_next_track_prefetch(explicit_cred: Option<String>) {
    let next_track_id = RUNTIME.lock().ok().and_then(|g| {
        g.queue.get(g.queue_index + 1).map(|tr| {
            tr.catalog_id
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .map(spotify_api::strip_sp_prefix)
                .unwrap_or_else(|| spotify_api::strip_sp_prefix(&tr.id))
                .to_string()
        })
    });
    let Some(tid) = next_track_id.filter(|s| !s.is_empty()) else {
        return;
    };
    tokio::spawn(async move {
        let quality = get_quality();
        if let Ok(media) = resolve_track_media(&tid, quality, explicit_cred.as_deref()).await {
            if let Some(ref init_u) = media.hls.init_url {
                let _ = fetch_segment_bytes(
                    &media.file_id,
                    init_u,
                    media.hls.init_byte_range,
                    explicit_cred.as_deref(),
                )
                .await;
            }
            if let Some(seg0) = media.hls.segments.first() {
                let _ = fetch_segment_bytes(
                    &media.file_id,
                    &seg0.url,
                    seg0.byte_range,
                    explicit_cred.as_deref(),
                )
                .await;
            }
        }
    });
}

pub async fn play_tracks(
    tracks: Vec<AgentTrackInput>,
    start_index: usize,
    bearer_token: Option<&str>,
) -> Result<SmtcState, String> {
    if tracks.is_empty() {
        return Err("Spotify 播放队列为空".to_string());
    }
    ensure_auth_hook_registered();

    let clamped_idx = start_index.min(tracks.len() - 1);
    let target = tracks[clamped_idx].clone();
    let cred_opt = bearer_token
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    if let Ok(mut g) = RUNTIME.lock() {
        g.queue = tracks;
        g.queue_index = clamped_idx;
        g.explicit_cred = cred_opt.clone();
    }

    load_and_play_single_track(target, 0.0, true, cred_opt.as_deref()).await
}

pub async fn control(
    action: &str,
    value: Option<f64>,
    bearer_token: Option<&str>,
) -> Result<SmtcState, String> {
    let act = action.trim().to_ascii_lowercase();
    if act == "volume" {
        if let Some(v) = value {
            set_saved_volume(v);
        }
    }

    let (host_opt, cur_gen, was_playing, resume_track, resume_pos, cred_opt) = {
        let mut g = RUNTIME
            .lock()
            .map_err(|_| "Spotify 运行时锁异常".to_string())?;
        if matches!(act.as_str(), "seek" | "next" | "prev" | "previous" | "stop") {
            g.pause_latch.reset();
        }
        let eff_cred = bearer_token
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or_else(|| g.explicit_cred.clone());
        let tr = g.queue.get(g.queue_index).cloned();
        (
            g.micro_host.clone(),
            g.active_gen,
            g.is_playing_live,
            tr,
            g.saved_resume_pos_sec,
            eff_cred,
        )
    };

    match act.as_str() {
        "volume" => {
            let v = value.unwrap_or_else(get_saved_volume).clamp(0.0, 1.0);
            if let Some(host) = host_opt {
                host.push_command(json!({ "op": "volume", "val": v }));
            }
            if let Ok(mut g) = RUNTIME.lock() {
                g.last_state.volume = Some(v);
            }
            wake_ui();
            return Ok(get_playback_state());
        }
        "next" | "prev" | "previous" => {
            let next_track = {
                let Ok(mut g) = RUNTIME.lock() else {
                    return Err("Spotify 运行时锁异常".to_string());
                };
                if g.queue.is_empty() {
                    return Err("Spotify 播放队列为空".to_string());
                }
                let next_i = if act == "next" {
                    (g.queue_index + 1) % g.queue.len()
                } else if g.queue_index == 0 {
                    g.queue.len() - 1
                } else {
                    g.queue_index - 1
                };
                g.queue_index = next_i;
                g.queue[next_i].clone()
            };
            return load_and_play_single_track(next_track, 0.0, true, cred_opt.as_deref()).await;
        }
        "play" | "toggle" => {
            let want_play = if act == "play" { true } else { !was_playing };
            if let Some(host) = host_opt {
                if want_play {
                    host.push_command(json!({ "op": "play", "gen": cur_gen }));
                    if let Ok(mut g) = RUNTIME.lock() {
                        g.is_playing_live = true;
                        g.idle_since = None;
                        g.raw_pos_at = Some(Instant::now());
                        g.last_state.status = "Playing".to_string();
                    }
                } else {
                    host.push_command(json!({ "op": "pause", "gen": cur_gen }));
                    if let Ok(mut g) = RUNTIME.lock() {
                        let cur_pos = if let Some(at) = g.raw_pos_at {
                            g.raw_pos_sec + at.elapsed().as_secs_f64()
                        } else {
                            g.raw_pos_sec
                        };
                        g.is_playing_live = false;
                        g.idle_since = Some(Instant::now());
                        g.raw_pos_sec = cur_pos;
                        g.saved_resume_pos_sec = cur_pos;
                        g.last_state.status = "Paused".to_string();
                        g.last_state.position_sec = cur_pos;
                        g.apply_pause_latch();
                    }
                }
                wake_ui();
                return Ok(get_playback_state());
            } else if want_play {
                // Idle micro-host was auto-reaped: transparently resume from saved position!
                if let Some(tr) = resume_track {
                    return load_and_play_single_track(tr, resume_pos, true, cred_opt.as_deref())
                        .await;
                }
                return Err("Spotify 尚未加载曲目".to_string());
            }
            return Ok(get_playback_state());
        }
        "pause" | "stop" => {
            if let Some(host) = host_opt {
                host.push_command(json!({ "op": "pause", "gen": cur_gen }));
            }
            if let Ok(mut g) = RUNTIME.lock() {
                if g.is_playing_live {
                    if let Some(at) = g.raw_pos_at {
                        g.raw_pos_sec += at.elapsed().as_secs_f64();
                    }
                }
                g.is_playing_live = false;
                g.idle_since = Some(Instant::now());
                g.saved_resume_pos_sec = g.raw_pos_sec;
                g.last_state.status = if act == "stop" {
                    "Stopped".to_string()
                } else {
                    "Paused".to_string()
                };
                g.last_state.position_sec = g.raw_pos_sec;
                g.apply_pause_latch();
            }
            wake_ui();
            return Ok(get_playback_state());
        }
        "seek" => {
            let target_sec = value.unwrap_or(0.0).max(0.0);
            if let Some(host) = host_opt {
                host.push_command(json!({ "op": "seek", "gen": cur_gen, "pos": target_sec }));
                if let Ok(mut g) = RUNTIME.lock() {
                    g.raw_pos_sec = target_sec;
                    g.raw_pos_at = Some(Instant::now());
                    g.saved_resume_pos_sec = target_sec;
                    g.last_state.position_sec = target_sec;
                    g.last_state.sampled_at = Some(Instant::now());
                }
                wake_ui();
                return Ok(get_playback_state());
            } else if let Some(tr) = resume_track {
                return load_and_play_single_track(tr, target_sec, was_playing, cred_opt.as_deref())
                    .await;
            }
            return Ok(get_playback_state());
        }
        _ => Ok(get_playback_state()),
    }
}

// ============================================================================
// One-Time Race-Free CDP Login Window & Zero-Render Fallback Renewal
// ============================================================================

/// Clean-room script injected via `Page.addScriptToEvaluateOnNewDocument` BEFORE navigating
/// from `about:blank` to `accounts.spotify.com/login` -> `open.spotify.com`. Captures the
/// `/api/token` JSON payload (including `isAnonymous` and `accessTokenExpirationTimestampMs`)
/// and `client-token`.
const LOGIN_CAPTURE_SCRIPT: &str = r#"(() => {
  if (window.__amLightSpAuthHooked) return;
  window.__amLightSpAuthHooked = true;
  const store = (window.__amLightSpAuth = window.__amLightSpAuth || {
    tokenObj: null,
    clientToken: "",
    bearer: ""
  });

  const inspectJson = (url, text) => {
    try {
      const u = String(url || '');
      if (u.includes('/api/token')) {
        const j = JSON.parse(text);
        if (j && typeof j.accessToken === 'string' && j.accessToken.length >= 40) {
          store.tokenObj = {
            accessToken: j.accessToken,
            expiresMs: Number(j.accessTokenExpirationTimestampMs || 0),
            isAnonymous: !!j.isAnonymous,
            clientId: String(j.clientId || '')
          };
        }
      } else if (u.includes('clienttoken')) {
        const j = JSON.parse(text);
        const ct = j && j.granted_token && j.granted_token.token;
        if (typeof ct === 'string' && ct.length >= 20) {
          store.clientToken = ct;
        }
      }
    } catch (_) {}
  };

  const inspectHeader = (k, v) => {
    if (!k || !v) return;
    const kl = String(k).toLowerCase();
    const vs = String(v);
    if (kl === 'client-token' && vs.length >= 20) store.clientToken = vs;
    if (kl === 'authorization' && /^bearer\s+\S{40,}/i.test(vs)) {
      store.bearer = vs.replace(/^bearer\s+/i, '').trim();
    }
  };

  const origFetch = window.fetch;
  if (typeof origFetch === 'function') {
    window.fetch = function(input, init) {
      try {
        const url = typeof input === 'string' ? input : (input && input.url) || '';
        const hlist = [init && init.headers, input && input.headers];
        for (const h of hlist) {
          if (!h) continue;
          if (h instanceof Headers) {
            inspectHeader('client-token', h.get('client-token'));
            inspectHeader('authorization', h.get('authorization'));
          } else if (Array.isArray(h)) {
            for (const p of h) if (Array.isArray(p) && p.length >= 2) inspectHeader(p[0], p[1]);
          } else if (typeof h === 'object') {
            for (const k of Object.keys(h)) inspectHeader(k, h[k]);
          }
        }
        const p = origFetch.apply(this, arguments);
        if (url.includes('/api/token') || url.includes('clienttoken')) {
          p.then((r) => r.clone().text()).then((t) => inspectJson(url, t)).catch(() => {});
        }
        return p;
      } catch (_) {
        return origFetch.apply(this, arguments);
      }
    };
  }

  if (typeof XMLHttpRequest !== 'undefined' && XMLHttpRequest.prototype) {
    const origOpen = XMLHttpRequest.prototype.open;
    const origSet = XMLHttpRequest.prototype.setRequestHeader;
    XMLHttpRequest.prototype.open = function(method, url) {
      const u = String(url || '');
      if (u.includes('/api/token') || u.includes('clienttoken')) {
        this.addEventListener('load', () => {
          try { inspectJson(u, this.responseText); } catch (_) {}
        });
      }
      return origOpen.apply(this, arguments);
    };
    XMLHttpRequest.prototype.setRequestHeader = function(k, v) {
      try { inspectHeader(k, v); } catch (_) {}
      return origSet.apply(this, arguments);
    };
  }
})();"#;

pub async fn start_login_window() -> Result<SpotifyWebStatus, String> {
    ensure_started(true).await
}

pub async fn ensure_started(visible: bool) -> Result<SpotifyWebStatus, String> {
    ensure_auth_hook_registered();

    if !visible {
        // Non-visible `ensure_started(false)` ensures the lightweight audio micro-host is ready.
        let _ = ensure_micro_host_started().await?;
        return Ok(get_status());
    }

    let _guard = LIFECYCLE_LOCK.lock().await;

    // If login window is already open, bring it to foreground.
    let existing_pid = RUNTIME.lock().ok().and_then(|mut g| {
        if let Some(ref mut lw) = g.login_win {
            if let Some(ref mut ch) = lw.child {
                if ch.try_wait().ok().flatten().is_some() {
                    g.login_win = None;
                    return None;
                }
            }
            lw.window_visible = true;
            return lw.child_pid;
        }
        None
    });
    if let Some(pid) = existing_pid {
        let _ = hide_or_show_pid_windows(pid, true);
        wake_ui();
        return Ok(get_status());
    }

    let browser = find_chromium_browser()
        .ok_or_else(|| "未在本机找到 Microsoft Edge 或 Chrome，无法打开 Spotify 登录窗口".to_string())?;
    let port = allocate_local_port()?;
    let profile = spotify_login_profile_dir();
    let epoch = auth::current_cookie_epoch();

    // Launch at `about:blank` FIRST so CDP hooks arm BEFORE navigating to Spotify login!
    let args = build_edge_launch_args_for_mode(
        &profile,
        Some(port),
        "about:blank",
        SpotifyLaunchMode::InteractiveLogin,
    );
    let mut cmd = Command::new(&browser);
    for a in args {
        cmd.arg(a);
    }
    cmd.stdout(Stdio::null()).stderr(Stdio::null());
    let child = cmd
        .spawn()
        .map_err(|e| format!("启动 Spotify 登录窗口失败: {e}"))?;
    let pid = child.id();

    if let Ok(mut g) = RUNTIME.lock() {
        g.login_win = Some(LoginWindowState {
            child: Some(child),
            child_pid: Some(pid),
            cdp_port: port,
            last_ws_url: None,
            window_visible: true,
        });
        g.last_error = None;
    }
    SPOTIFY_ACTIVE.store(true, Ordering::Release);

    // Wait up to 6s for CDP page, arm `Page.addScriptToEvaluateOnNewDocument` + `Network.enable`,
    // then navigate to Spotify login page!
    for _ in 0..30 {
        tokio::time::sleep(Duration::from_millis(200)).await;
        if let Ok(ws_url) = find_page_ws_url(port).await {
            if let Ok(mut cdp) = CdpConn::connect(&ws_url).await {
                if let Ok(mut g) = RUNTIME.lock() {
                    if let Some(ref mut lw) = g.login_win {
                        lw.last_ws_url = Some(ws_url);
                    }
                }
                let _ = cdp.send("Page.enable", json!({}), 4).await;
                let _ = cdp.send("Network.enable", json!({}), 4).await;
                let _ = cdp
                    .send(
                        "Page.addScriptToEvaluateOnNewDocument",
                        json!({ "source": LOGIN_CAPTURE_SCRIPT }),
                        4,
                    )
                    .await;
                let _ = cdp
                    .send("Page.navigate", json!({ "url": auth::SPOTIFY_LOGIN_URL }), 6)
                    .await;
                break;
            }
        }
    }

    // Spawn background login watcher that seals cookies via DPAPI and closes the window once signed in!
    let expected_gen = LIFECYCLE_GEN.load(Ordering::Acquire);
    tokio::spawn(async move {
        monitor_login_window(port, epoch, expected_gen).await;
    });

    wake_ui();
    Ok(get_status())
}

async fn monitor_login_window(port: u16, epoch: u64, expected_gen: u64) {
    loop {
        tokio::time::sleep(Duration::from_millis(750)).await;
        if LIFECYCLE_GEN.load(Ordering::Acquire) != expected_gen {
            return;
        }
        let still_open = RUNTIME.lock().ok().is_some_and(|mut g| {
            if let Some(ref mut lw) = g.login_win {
                if lw.cdp_port != port {
                    return false;
                }
                if let Some(ref mut ch) = lw.child {
                    if ch.try_wait().ok().flatten().is_some() {
                        g.login_win = None;
                        return false;
                    }
                }
                true
            } else {
                false
            }
        });
        if !still_open {
            wake_ui();
            return;
        }

        if let Ok(Some((identity, cookie_hdr))) = try_harvest_cdp_login(port).await {
            if identity.is_valid_user() {
                auth::install_captured_identity(identity.clone(), cookie_hdr.clone(), epoch);
                if let Ok(mut g) = RUNTIME.lock() {
                    g.logged_in = true;
                    g.last_error = None;
                    // Pass cookie if captured (so app_ui saves/verifies renewable session) or token.
                    g.captured_bearer_token = Some(
                        cookie_hdr.unwrap_or_else(|| identity.access_token.clone()),
                    );
                }
                close_login_window_sync();
                wake_ui();
                return;
            }
        }
    }
}

async fn try_harvest_cdp_login(
    port: u16,
) -> Result<Option<(SpotifyIdentity, Option<String>)>, String> {
    let ws_url = find_page_ws_url(port).await?;
    let mut cdp = CdpConn::connect(&ws_url).await?;

    let eval_res = cdp
        .send(
            "Runtime.evaluate",
            json!({
                "expression": "JSON.stringify({ href: String(location.href || ''), auth: window.__amLightSpAuth || null })",
                "returnByValue": true
            }),
            3,
        )
        .await?;
    let raw = eval_res
        .pointer("/result/value")
        .and_then(Value::as_str)
        .unwrap_or("{}");
    let parsed: Value = serde_json::from_str(raw).unwrap_or(Value::Null);
    let href = parsed.get("href").and_then(Value::as_str).unwrap_or("");
    if !href.contains("open.spotify.com") {
        return Ok(None);
    }

    // Extract cookies via CDP `Network.getCookies` (includes HttpOnly `sp_dc`!).
    let cookie_res = cdp
        .send(
            "Network.getCookies",
            json!({ "urls": ["https://open.spotify.com", "https://accounts.spotify.com"] }),
            4,
        )
        .await
        .ok();

    let mut has_sp_dc = false;
    let mut cookie_pairs = Vec::new();
    if let Some(arr) = cookie_res
        .as_ref()
        .and_then(|v| v.get("cookies"))
        .and_then(Value::as_array)
    {
        for c in arr {
            let name = c.get("name").and_then(Value::as_str).unwrap_or("");
            let val = c.get("value").and_then(Value::as_str).unwrap_or("");
            if !name.is_empty() && !val.is_empty() {
                if name == "sp_dc" && val.len() >= 24 {
                    has_sp_dc = true;
                }
                if matches!(name, "sp_dc" | "sp_key" | "sp_t" | "sp_landing") {
                    cookie_pairs.push(format!("{name}={val}"));
                }
            }
        }
    }

    let cookie_hdr = if has_sp_dc {
        Some(cookie_pairs.join("; "))
    } else {
        None
    };

    let auth_obj = parsed.get("auth").unwrap_or(&Value::Null);
    let client_token = auth_obj
        .get("clientToken")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();

    if let Some(tok_obj) = auth_obj.get("tokenObj").filter(|v| v.is_object()) {
        let is_anon = tok_obj
            .get("isAnonymous")
            .and_then(Value::as_bool)
            .unwrap_or(true);
        let access_token = tok_obj
            .get("accessToken")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_string();
        if !is_anon && access_token.len() >= 40 {
            let exp_ms = tok_obj
                .get("expiresMs")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            let now_s = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0);
            let expires_at_unix = if exp_ms > 1_000_000_000_000 {
                exp_ms / 1000
            } else {
                now_s + 2700
            };
            let client_id = tok_obj
                .get("clientId")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .to_string();
            return Ok(Some((
                SpotifyIdentity {
                    access_token,
                    client_token,
                    expires_at_unix,
                    is_anonymous: false,
                    client_id,
                },
                cookie_hdr,
            )));
        }
    }

    // If cookies already contain `sp_dc` on open.spotify.com, we can immediately mint via `/api/token`!
    if let Some(ref chdr) = cookie_hdr {
        if let Ok(mut id) = auth::import_sp_dc_cookie(chdr).await {
            if !client_token.is_empty() && id.client_token.is_empty() {
                id.client_token = client_token;
            }
            return Ok(Some((id, cookie_hdr)));
        }
    }

    Ok(None)
}

/// Self-healing zero-render Edge cookie/token refresh fallback invoked by `spotify_auth` ONLY if
/// Spotify rotates the Web Player TOTP scheme before dynamic bundle extraction catches up.
async fn zero_render_edge_refresh_once() -> Result<(SpotifyIdentity, Option<String>), String> {
    let browser =
        find_chromium_browser().ok_or_else(|| "未找到 Edge/Chrome 进行静默令牌刷新".to_string())?;
    let port = allocate_local_port()?;
    let profile = spotify_login_profile_dir();

    let args = build_edge_launch_args_for_mode(
        &profile,
        Some(port),
        "about:blank",
        SpotifyLaunchMode::ZeroRenderMicroAudio,
    );
    let mut cmd = Command::new(&browser);
    for a in args {
        cmd.arg(a);
    }
    cmd.stdout(Stdio::null()).stderr(Stdio::null());
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("启动静默令牌刷新进程失败: {e}"))?;

    let mut result = Err("静默刷新未捕获到已登录 Spotify 令牌".to_string());
    let deadline = Instant::now() + Duration::from_secs(9);
    let mut navigated = false;

    while Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(250)).await;
        if !navigated {
            if let Ok(ws) = find_page_ws_url(port).await {
                if let Ok(mut cdp) = CdpConn::connect(&ws).await {
                    let _ = cdp.send("Page.enable", json!({}), 3).await;
                    let _ = cdp.send("Network.enable", json!({}), 3).await;
                    let _ = cdp
                        .send(
                            "Page.addScriptToEvaluateOnNewDocument",
                            json!({ "source": LOGIN_CAPTURE_SCRIPT }),
                            3,
                        )
                        .await;
                    let _ = cdp
                        .send(
                            "Page.navigate",
                            json!({ "url": auth::SPOTIFY_WEB_ORIGIN }),
                            5,
                        )
                        .await;
                    navigated = true;
                }
            }
            continue;
        }
        if let Ok(Some((id, cookies))) = try_harvest_cdp_login(port).await {
            if id.is_valid_user() {
                result = Ok((id, cookies));
                break;
            }
        }
    }

    try_send_cdp_browser_close_sync(port, None);
    let _ = child.kill();
    let _ = child.wait();
    result
}

fn close_login_window_sync() {
    let lw_opt = RUNTIME.lock().ok().and_then(|mut g| g.login_win.take());
    if let Some(mut lw) = lw_opt {
        if lw.cdp_port != 0 {
            try_send_cdp_browser_close_sync(lw.cdp_port, lw.last_ws_url.as_deref());
        }
        if let Some(mut ch) = lw.child.take() {
            let mut exited = false;
            for _ in 0..10 {
                if ch.try_wait().ok().flatten().is_some() {
                    exited = true;
                    break;
                }
                std::thread::sleep(Duration::from_millis(30));
            }
            if !exited {
                let _ = ch.kill();
                let _ = ch.wait();
            }
        }
    }
}

pub fn toggle_window_visibility() -> Result<bool, String> {
    let (pid, next_vis) = {
        let mut g = RUNTIME
            .lock()
            .map_err(|_| "Spotify 运行时锁异常".to_string())?;
        let Some(ref mut lw) = g.login_win else {
            return Err("当前未打开 Spotify 登录窗口（音频播放已在后台轻量无界面运行）".to_string());
        };
        let Some(pid) = lw.child_pid else {
            return Err("Spotify 登录窗口未就绪".to_string());
        };
        lw.window_visible = !lw.window_visible;
        (pid, lw.window_visible)
    };
    let _ = hide_or_show_pid_windows(pid, next_vis);
    wake_ui();
    Ok(next_vis)
}

/// Zero-cost cached playback state snapshot (during playback, events are pushed over
/// localhost HTTP `/event` -> `wake_ui()`, with zero CDP polling!).
pub async fn poll_and_sync_state() -> Result<SmtcState, String> {
    Ok(get_playback_state())
}

/// Shuts down both the lightweight audio micro-host and any open login window cleanly.
pub fn shutdown() {
    LIFECYCLE_GEN.fetch_add(1, Ordering::AcqRel);
    close_login_window_sync();

    let host_opt = {
        let Ok(mut g) = RUNTIME.lock() else {
            return;
        };
        g.active_gen = g.active_gen.wrapping_add(1);
        g.is_playing_live = false;
        g.idle_since = None;
        g.last_state = SmtcState::default();
        g.pause_latch.reset();
        g.last_emitted_status_fp = None;
        g.last_error = None;
        SPOTIFY_ACTIVE.store(false, Ordering::Release);
        g.micro_host.take()
    };

    if let Some(host) = host_opt {
        teardown_micro_host_instance(host);
    }
    wake_ui();
}

/// Logs out of Spotify completely: shuts down playback/login processes, clears DPAPI cookies,
/// resets cached quality denials, and clears runtime state.
pub fn logout() {
    shutdown();
    spotify_api::logout_account();
    FREE_DOWNGRADE_LATCHED.store(false, Ordering::Release);
    if let Ok(mut s) = DENIED_HIGH_QUALITY_URIS.lock() {
        s.clear();
    }
    if let Ok(mut p) = PREFETCH_CACHE.lock() {
        p.clear();
    }
    if let Ok(mut g) = RUNTIME.lock() {
        g.logged_in = false;
        g.captured_bearer_token = None;
        g.explicit_cred = None;
        g.queue.clear();
        g.queue_index = 0;
        g.saved_resume_pos_sec = 0.0;
    }
    wake_ui();
}

// ============================================================================
// Minimal Local Loopback CDP WebSocket Client (Used ONLY for One-Time Login)
// ============================================================================

async fn find_page_ws_url(port: u16) -> Result<String, String> {
    let url = format!("http://127.0.0.1:{port}/json");
    let resp = CDP_LOCAL_HTTP
        .get(&url)
        .send()
        .await
        .map_err(|e| format!("Spotify 登录 CDP 端口不可达: {e}"))?;
    let tabs: Vec<Value> = resp
        .json()
        .await
        .map_err(|e| format!("解析 CDP 页面列表失败: {e}"))?;
    for tab in &tabs {
        if tab.get("type").and_then(Value::as_str) == Some("page") {
            let turl = tab.get("url").and_then(Value::as_str).unwrap_or("");
            if turl.contains("spotify.com") || turl == "about:blank" {
                if let Some(ws) = tab.get("webSocketDebuggerUrl").and_then(Value::as_str) {
                    return Ok(ws.to_string());
                }
            }
        }
    }
    for tab in &tabs {
        if tab.get("type").and_then(Value::as_str) == Some("page") {
            if let Some(ws) = tab.get("webSocketDebuggerUrl").and_then(Value::as_str) {
                return Ok(ws.to_string());
            }
        }
    }
    Err("未找到已打开的登录页面标签".to_string())
}

struct CdpConn {
    reader: tokio::io::BufReader<tokio::net::tcp::OwnedReadHalf>,
    writer: tokio::net::tcp::OwnedWriteHalf,
}

impl CdpConn {
    async fn connect(ws_url: &str) -> Result<Self, String> {
        let stripped = ws_url
            .strip_prefix("ws://")
            .ok_or_else(|| format!("无效 CDP WS 地址: {ws_url}"))?;
        let (host_port, path) = stripped
            .split_once('/')
            .ok_or_else(|| "无效 CDP WS 路径".to_string())?;
        let mut stream =
            tokio::time::timeout(Duration::from_secs(3), TcpStream::connect(host_port))
                .await
                .map_err(|_| "连接 CDP 超时".to_string())?
                .map_err(|e| format!("连接 CDP 失败: {e}"))?;
        let _ = stream.set_nodelay(true);

        let ws_key = general_purpose::STANDARD.encode(b"amlight-sp-auth!");
        let req = format!(
            "GET /{path} HTTP/1.1\r\nHost: {host_port}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: {ws_key}\r\nSec-WebSocket-Version: 13\r\n\r\n"
        );
        stream
            .write_all(req.as_bytes())
            .await
            .map_err(|e| format!("CDP 握手发送失败: {e}"))?;

        let (read_half, writer) = stream.into_split();
        let mut reader = tokio::io::BufReader::with_capacity(2048, read_half);
        let mut hdr_buf = Vec::with_capacity(512);
        loop {
            let mut line = Vec::with_capacity(128);
            let n = tokio::time::timeout(
                Duration::from_secs(3),
                reader.read_until(b'\n', &mut line),
            )
            .await
            .map_err(|_| "CDP 握手读取超时".to_string())?
            .map_err(|e| format!("CDP 握手读取失败: {e}"))?;
            if n == 0 {
                break;
            }
            hdr_buf.extend_from_slice(&line);
            if hdr_buf.ends_with(b"\r\n\r\n") || hdr_buf.len() > 8192 {
                break;
            }
        }
        if !String::from_utf8_lossy(&hdr_buf).contains("101") {
            return Err("CDP WebSocket 握手被拒绝".to_string());
        }
        Ok(Self { reader, writer })
    }

    async fn send(&mut self, method: &str, params: Value, timeout_sec: u64) -> Result<Value, String> {
        let id = CDP_CMD_ID.fetch_add(1, Ordering::Relaxed);
        let payload = json!({ "id": id, "method": method, "params": params }).to_string();
        ws_write_frame(&mut self.writer, 0x81, payload.as_bytes()).await?;

        let deadline = Instant::now() + Duration::from_secs(timeout_sec);
        loop {
            let rem = deadline.saturating_duration_since(Instant::now());
            if rem.is_zero() {
                return Err(format!("CDP 命令超时 ({method})"));
            }
            let txt = tokio::time::timeout(
                rem,
                ws_read_text(&mut self.reader, &mut self.writer),
            )
            .await
            .map_err(|_| format!("CDP 响应超时 ({method})"))??;
            let Ok(resp) = serde_json::from_str::<Value>(&txt) else {
                continue;
            };
            if resp.get("id").and_then(Value::as_u64) != Some(id) {
                continue;
            }
            if let Some(err) = resp.pointer("/error/message").and_then(Value::as_str) {
                return Err(format!("CDP 错误: {err}"));
            }
            return Ok(resp.get("result").cloned().unwrap_or(Value::Null));
        }
    }
}

fn build_masked_ws_frame(first_byte: u8, payload: &[u8]) -> Vec<u8> {
    let mask = [0x37u8, 0xFA, 0x21, 0x9C];
    let mut frame = Vec::with_capacity(payload.len() + 14);
    frame.push(first_byte);
    let n = payload.len();
    if n < 126 {
        frame.push(0x80 | (n as u8));
    } else if n < 65536 {
        frame.push(0x80 | 126);
        frame.extend_from_slice(&(n as u16).to_be_bytes());
    } else {
        frame.push(0x80 | 127);
        frame.extend_from_slice(&(n as u64).to_be_bytes());
    }
    frame.extend_from_slice(&mask);
    for (i, &b) in payload.iter().enumerate() {
        frame.push(b ^ mask[i & 3]);
    }
    frame
}

async fn ws_write_frame<W: AsyncWriteExt + Unpin>(
    stream: &mut W,
    first_byte: u8,
    payload: &[u8],
) -> Result<(), String> {
    let frame = build_masked_ws_frame(first_byte, payload);
    stream
        .write_all(&frame)
        .await
        .map_err(|e| format!("CDP 发送失败: {e}"))
}

async fn ws_read_text<R, W>(reader: &mut R, writer: &mut W) -> Result<String, String>
where
    R: AsyncReadExt + Unpin,
    W: AsyncWriteExt + Unpin,
{
    let mut acc = Vec::new();
    loop {
        let mut hdr = [0u8; 2];
        reader
            .read_exact(&mut hdr)
            .await
            .map_err(|e| format!("CDP 帧头读取失败: {e}"))?;
        let fin = (hdr[0] & 0x80) != 0;
        let opcode = hdr[0] & 0x0F;
        let masked = (hdr[1] & 0x80) != 0;
        let mut len = (hdr[1] & 0x7F) as u64;
        if len == 126 {
            let mut ext = [0u8; 2];
            reader
                .read_exact(&mut ext)
                .await
                .map_err(|e| format!("CDP 长度读取失败: {e}"))?;
            len = u16::from_be_bytes(ext) as u64;
        } else if len == 127 {
            let mut ext = [0u8; 8];
            reader
                .read_exact(&mut ext)
                .await
                .map_err(|e| format!("CDP 长度读取失败: {e}"))?;
            len = u64::from_be_bytes(ext);
        }
        let mut mask_key = [0u8; 4];
        if masked {
            reader
                .read_exact(&mut mask_key)
                .await
                .map_err(|e| format!("CDP 掩码读取失败: {e}"))?;
        }
        // Reject abnormally large frames cleanly instead of silently truncating & desyncing.
        if len > 16 * 1024 * 1024 {
            return Err("CDP 帧超过 16 MiB 上限".to_string());
        }
        let mut buf = vec![0u8; len as usize];
        if !buf.is_empty() {
            reader
                .read_exact(&mut buf)
                .await
                .map_err(|e| format!("CDP 载荷读取失败: {e}"))?;
        }
        if masked {
            for (i, b) in buf.iter_mut().enumerate() {
                *b ^= mask_key[i & 3];
            }
        }
        match opcode {
            0x8 => return Err("CDP 连接已关闭".to_string()),
            0x9 => {
                let _ = ws_write_frame(writer, 0x8A, &buf).await;
                continue;
            }
            0xA => continue,
            _ => {
                acc.extend_from_slice(&buf);
                if fin {
                    return Ok(String::from_utf8_lossy(&acc).to_string());
                }
            }
        }
    }
}

fn try_send_cdp_browser_close_sync(port: u16, fallback_ws_url: Option<&str>) {
    let ws_url = fetch_browser_ws_url_sync(port).or_else(|| fallback_ws_url.map(str::to_string));
    let Some(ws) = ws_url else {
        return;
    };
    let Some(stripped) = ws.strip_prefix("ws://") else {
        return;
    };
    let Some((host_port, path)) = stripped.split_once('/') else {
        return;
    };
    let Ok(addr) = host_port.parse::<SocketAddr>() else {
        return;
    };
    let Ok(mut stream) = StdTcpStream::connect_timeout(&addr, Duration::from_millis(250)) else {
        return;
    };
    let _ = stream.set_read_timeout(Some(Duration::from_millis(250)));
    let _ = stream.set_write_timeout(Some(Duration::from_millis(250)));

    let ws_key = general_purpose::STANDARD.encode(b"amlight-sp-quit!");
    let req = format!(
        "GET /{path} HTTP/1.1\r\nHost: {host_port}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: {ws_key}\r\nSec-WebSocket-Version: 13\r\n\r\n"
    );
    if stream.write_all(req.as_bytes()).is_err() {
        return;
    }
    let mut hdr_buf = [0u8; 1024];
    let n = stream.read(&mut hdr_buf).unwrap_or(0);
    if n == 0 || !String::from_utf8_lossy(&hdr_buf[..n]).contains("101") {
        return;
    }
    let close_cmd = r#"{"id":999999,"method":"Browser.close","params":{}}"#;
    let frame = build_masked_ws_frame(0x81, close_cmd.as_bytes());
    let _ = stream.write_all(&frame);
    let _ = stream.flush();
}

fn fetch_browser_ws_url_sync(port: u16) -> Option<String> {
    let addr: SocketAddr = format!("127.0.0.1:{port}").parse().ok()?;
    let mut stream = StdTcpStream::connect_timeout(&addr, Duration::from_millis(250)).ok()?;
    let _ = stream.set_read_timeout(Some(Duration::from_millis(250)));
    let _ = stream.set_write_timeout(Some(Duration::from_millis(250)));
    let req = format!(
        "GET /json/version HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"
    );
    stream.write_all(req.as_bytes()).ok()?;
    let mut resp = Vec::with_capacity(1024);
    let _ = stream.read_to_end(&mut resp);
    let txt = String::from_utf8_lossy(&resp);
    let (_, body) = txt.split_once("\r\n\r\n")?;
    let val: Value = serde_json::from_str(body).ok()?;
    val.get("webSocketDebuggerUrl")
        .and_then(Value::as_str)
        .map(str::to_string)
}

/// Parses `"mm:ss"` or `"hh:mm:ss"` strings into seconds.
pub fn parse_clock_time_sec(raw: &str) -> Option<f64> {
    let s = raw.trim();
    if s.is_empty() {
        return None;
    }
    let parts: Vec<&str> = s.split(':').collect();
    match parts.len() {
        2 => {
            let m = parts[0].trim().parse::<u64>().ok()?;
            let sec = parts[1].trim().parse::<u64>().ok()?;
            Some((m * 60 + sec) as f64)
        }
        3 => {
            let h = parts[0].trim().parse::<u64>().ok()?;
            let m = parts[1].trim().parse::<u64>().ok()?;
            let sec = parts[2].trim().parse::<u64>().ok()?;
            Some((h * 3600 + m * 60 + sec) as f64)
        }
        _ => None,
    }
}

// ============================================================================
// Unit Tests
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hls_media_playlist_parser_handles_map_byteranges_and_widevine_key() {
        let sample_m3u8 = r#"#EXTM3U
#EXT-X-VERSION:7
#EXT-X-TARGETDURATION:6
#EXT-X-KEY:METHOD=SAMPLE-AES-CTR,URI="data:text/plain;base64,AAAAPnBzc2gAAAAA7e+LqXnWSs6jyCfc1R0h7QAAAB4iFnNwb3RpZnktZmlsZS1pZC10ZXN0SG9sZGVy",KEYFORMAT="urn:uuid:edef8ba9-79d6-4ace-a3c8-27dcd51d21ed"
#EXT-X-MAP:URI="https://audio-ak-spotify-com.akamaized.net/audio/0123456789abcdef?token=sig1",BYTERANGE="1024@0"
#EXTINF:5.500,
#EXT-X-BYTERANGE:16384@1024
https://audio-ak-spotify-com.akamaized.net/audio/0123456789abcdef?token=sig1
#EXTINF:5.250,
#EXT-X-BYTERANGE:20480
https://audio-ak-spotify-com.akamaized.net/audio/0123456789abcdef?token=sig1
#EXT-X-ENDLIST
"#;
        let parsed = parse_hls_media_playlist(sample_m3u8, None).expect("parse hls");
        assert_eq!(
            parsed.init_url.as_deref(),
            Some("https://audio-ak-spotify-com.akamaized.net/audio/0123456789abcdef?token=sig1")
        );
        assert_eq!(parsed.init_byte_range, Some((0, 1023)));
        assert!(parsed.pssh_base64.is_some());
        assert_eq!(parsed.segments.len(), 2);
        assert_eq!(parsed.segments[0].byte_range, Some((1024, 17407)));
        assert!((parsed.segments[0].start_sec - 0.0).abs() < 1e-6);
        assert!((parsed.segments[0].duration_sec - 5.5).abs() < 1e-6);
        // Second segment omitted `@offset`, so it continues at 17408..=37887 per RFC 8216.
        assert_eq!(parsed.segments[1].byte_range, Some((17408, 37887)));
        assert!((parsed.segments[1].start_sec - 5.5).abs() < 1e-6);
        assert!((parsed.total_duration_sec - 10.75).abs() < 1e-6);
    }

    #[test]
    fn segment_cache_key_ignores_daily_cdn_query_signatures() {
        let u1 = "https://cdn-a.spotifycdn.com/audio/abcdef1234567890?__token__=exp=1700000000~hmac=aaa";
        let u2 = "https://cdn-b.spotifycdn.com/audio/abcdef1234567890?__token__=exp=1700099999~hmac=bbb";
        let k1 = segment_cache_key(u1, Some((1024, 17407)));
        let k2 = segment_cache_key(u2, Some((1024, 17407)));
        let k3 = segment_cache_key(u1, Some((17408, 37887)));
        assert_eq!(k1, k2, "different CDN hosts/signatures with same path & range must share cache key");
        assert_ne!(k1, k3, "different byte ranges must produce distinct cache keys");
        assert_eq!(k1.len(), 32);
    }

    #[test]
    fn launch_args_preserve_widevine_and_isolate_profiles() {
        let audio_prof = PathBuf::from(r"C:\Users\Test\AppData\Local\AMLight\spotify_audio_profile");
        let zero_render = build_edge_launch_args_for_mode(
            &audio_prof,
            None,
            "http://127.0.0.1:45678/#k=abc",
            SpotifyLaunchMode::ZeroRenderMicroAudio,
        );
        assert!(zero_render.iter().any(|a| a == "--headless=new"));
        assert!(zero_render.iter().any(|a| a == "--disable-gpu"));
        assert!(!zero_render.iter().any(|a| a.contains("--disable-component-update")));
        assert!(zero_render.iter().any(|a| a.contains("spotify_audio_profile")));

        let login = build_edge_launch_args_for_mode(
            &audio_prof,
            Some(54321),
            "about:blank",
            SpotifyLaunchMode::InteractiveLogin,
        );
        assert!(!login.iter().any(|a| a == "--headless=new"));
        assert!(login.iter().any(|a| a == "--remote-debugging-port=54321"));
        assert!(login.iter().any(|a| a == "--app=about:blank"));
    }

    #[test]
    fn pause_latch_holds_extrapolated_position_and_clears_on_seek_resume_or_track_change() {
        let mut latch = SpotifyPauseLatch::default();
        let make_state = |id: &str, status: &str, pos: f64| SmtcState {
            active: true,
            title: format!("Track {id}"),
            artist: "Artist".to_string(),
            status: status.to_string(),
            position_sec: pos,
            duration_sec: 210.0,
            adam_id: Some(id.to_string()),
            backend_mode: "spotify".to_string(),
            ..SmtcState::default()
        };

        let mut s_play = make_state("sp:aaa", "Playing", 42.8);
        latch.apply(&mut s_play);
        assert!((s_play.position_sec - 42.8).abs() < 1e-9);

        let mut s_pause1 = make_state("sp:aaa", "Paused", 41.0);
        latch.apply(&mut s_pause1);
        assert!((s_pause1.position_sec - 42.8).abs() < 1e-9);

        let mut s_seek_back = make_state("sp:aaa", "Paused", 20.0);
        latch.apply(&mut s_seek_back);
        assert!((s_seek_back.position_sec - 20.0).abs() < 1e-9);

        let mut s_new_track = make_state("sp:bbb", "Paused", 0.5);
        latch.apply(&mut s_new_track);
        assert!((s_new_track.position_sec - 0.5).abs() < 1e-9);
    }

    #[test]
    fn parse_clock_time_variants() {
        assert_eq!(parse_clock_time_sec("0:42"), Some(42.0));
        assert_eq!(parse_clock_time_sec("3:33"), Some(213.0));
        assert_eq!(parse_clock_time_sec("1:02:03"), Some(3723.0));
        assert_eq!(parse_clock_time_sec("invalid"), None);
    }

    #[test]
    fn hls_parser_handles_relative_urls_and_rejects_empty_playlist() {
        let rel = "#EXTM3U\n#EXT-X-MAP:URI=\"init.mp4\"\n#EXTINF:4.0,\nseg0.m4s\n#EXTINF:4.5,\nseg1.m4s\n";
        let parsed = parse_hls_media_playlist(rel, Some("https://cdn.example.com/tracks/1/audio.m3u8"))
            .expect("relative m3u8");
        assert_eq!(
            parsed.init_url.as_deref(),
            Some("https://cdn.example.com/tracks/1/init.mp4")
        );
        assert_eq!(parsed.segments[0].url, "https://cdn.example.com/tracks/1/seg0.m4s");
        assert_eq!(parsed.segments[1].url, "https://cdn.example.com/tracks/1/seg1.m4s");
        assert!(parsed.segments[0].byte_range.is_none());
        assert!((parsed.total_duration_sec - 8.5).abs() < 1e-6);

        assert!(parse_hls_media_playlist("#EXTM3U\n#EXT-X-ENDLIST\n", None).is_err());
    }

    #[test]
    fn media_cache_lru_pruner_evicts_oldest_files_to_target() {
        let tmp_dir = std::env::temp_dir().join(format!(
            "amlight_sp_cache_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp_dir);
        std::fs::create_dir_all(&tmp_dir).expect("create temp cache dir");

        let p1 = tmp_dir.join("a.seg");
        let p2 = tmp_dir.join("b.seg");
        let p3 = tmp_dir.join("c.seg");
        let stale_tmp = tmp_dir.join("leftover.tmp");
        std::fs::write(&p1, vec![1u8; 60]).unwrap();
        std::thread::sleep(Duration::from_millis(20));
        std::fs::write(&p2, vec![2u8; 60]).unwrap();
        std::thread::sleep(Duration::from_millis(20));
        std::fs::write(&p3, vec![3u8; 60]).unwrap();
        std::fs::write(&stale_tmp, b"partial").unwrap();

        let removed = prune_media_cache_dir(&tmp_dir, 150, 100);
        assert!(removed >= 3, "must remove .tmp + 2 oldest segments");
        assert!(!stale_tmp.exists());
        assert!(!p1.exists());
        assert!(!p2.exists());
        assert!(p3.exists());
        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn csprng_auth_key_is_64_hex_and_unique() {
        let k1 = generate_auth_key_64().expect("csprng key 1");
        let k2 = generate_auth_key_64().expect("csprng key 2");
        assert_eq!(k1.len(), 64);
        assert_eq!(k2.len(), 64);
        assert!(k1.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')));
        assert!(k2.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')));
        assert_ne!(k1, k2);
    }

    #[test]
    fn micro_player_html_allows_seek_when_mediasource_ended() {
        assert!(
            !MICRO_PLAYER_HTML.contains("ms.readyState !== 'open'"),
            "pump() must allow readyState === 'ended' so seeking back re-opens MediaSource"
        );
        assert!(MICRO_PLAYER_HTML.contains("ms.readyState === 'closed'"));
        assert!(MICRO_PLAYER_HTML.contains("cur.sb && cur.ms && cur.ms.readyState === 'open'"));
    }

    #[test]
    fn micro_http_server_rejects_oversized_body_with_413_and_closes() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("tokio rt");
        rt.block_on(async {
            let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
            let port = listener.local_addr().expect("addr").port();
            let (stop_tx, stop_rx) = watch::channel(false);
            let auth_key = generate_auth_key_64().expect("key");
            let host = Arc::new(MicroHostState {
                server_port: port,
                auth_key: auth_key.clone(),
                child: Mutex::new(None),
                child_pid: None,
                launch_mode: SpotifyLaunchMode::ZeroRenderMicroAudio,
                server_stop: Some(stop_tx.clone()),
                cmd_queue: Mutex::new(VecDeque::new()),
                cmd_notify: Arc::new(Notify::new()),
                ready_notify: Arc::new(Notify::new()),
                page_ready: AtomicBool::new(false),
                eme_status: AtomicU8::new(0),
                gens: Mutex::new(HashMap::new()),
            });

            let srv = tokio::spawn(async move {
                if let Ok((stream, _)) = listener.accept().await {
                    handle_micro_http_connection(stream, host, stop_rx).await;
                }
            });

            let mut client = TcpStream::connect(("127.0.0.1", port))
                .await
                .expect("connect");
            let req = format!(
                "POST /event HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nX-AMLight-Key: {auth_key}\r\nContent-Length: 3000000\r\n\r\n"
            );
            client.write_all(req.as_bytes()).await.expect("write");
            let mut resp = Vec::new();
            client.read_to_end(&mut resp).await.expect("read");
            let resp_str = String::from_utf8_lossy(&resp);
            assert!(
                resp_str.starts_with("HTTP/1.1 413 Payload Too Large"),
                "unexpected response: {resp_str}"
            );
            assert!(resp_str.contains("Connection: close"));
            let _ = stop_tx.send(true);
            let _ = srv.await;
        });
    }
}
