use crate::am_agent::AgentTrackInput;
use crate::am_api::{
    cache_local_artwork_bytes, local_artwork_cache_exists, register_artwork_auth_header,
    EditorialItem, EditorialShelf, EditorialShelfKind,
};
use crate::backends::{LocalNasSource, LocalSourceKind, ResolvedAudioStream};
use crate::listen_together::md5_hex;
use crate::lyrics::{register_local_track_path, sync_local_track_paths};
use base64::{engine::general_purpose, Engine as _};
use once_cell::sync::Lazy;
use percent_encoding::{percent_decode_str, utf8_percent_encode, NON_ALPHANUMERIC};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, RwLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use url::Url;

pub const LOCAL_AUDIO_EXTENSIONS: &[&str] = &[
    "mp3", "flac", "wav", "m4a", "aac", "alac", "mp4", "ogg", "opus", "wma", "m4b",
];

pub const LOCAL_LYRICS_EXTENSIONS: &[&str] = &["ttml", "yrc", "lrc"];

const LYRICS_SUBFOLDER_NAMES: &[&str] = &["lyrics", "lrc", "歌词", "歌詞"];
const MAX_EMBEDDED_LYRICS_TAG_BYTES: usize = 2 * 1024 * 1024;

const SIDECAR_ARTWORK_NAMES: &[&str] = &[
    "cover.jpg",
    "cover.jpeg",
    "cover.png",
    "cover.webp",
    "folder.jpg",
    "folder.jpeg",
    "folder.png",
    "folder.webp",
    "front.jpg",
    "front.jpeg",
    "front.png",
    "front.webp",
    "album.jpg",
    "album.jpeg",
    "album.png",
    "album.webp",
    "artwork.jpg",
    "artwork.jpeg",
    "artwork.png",
    "artwork.webp",
    "albumart.jpg",
    "albumart.jpeg",
    "albumart.png",
    "albumart.webp",
];

const SIDECAR_ARTWORK_EXTS: &[&str] = &["jpg", "jpeg", "png", "webp"];
const DISK_INDEX_VERSION: u32 = 3;
const LOCAL_COVER_CACHE_VERSION: u32 = 1;
const LOCAL_COVER_CACHE_MAX_ENTRIES: usize = 4_000;
const LOCAL_COVER_NEGATIVE_TTL_SECS: u64 = 24 * 3600;
const LOCAL_COVER_POSITIVE_TTL_SECS: u64 = 180 * 24 * 3600;
const LOCAL_COVER_TRANSIENT_COOLDOWN_SECS: u64 = 5 * 60;
const ONLINE_COVER_MATCH_THRESHOLD: f32 = 0.72;
const ONLINE_COVER_MATCH_NO_ARTIST_THRESHOLD: f32 = 0.74;
const ONLINE_COVER_ALBUM_MATCH_THRESHOLD: f32 = 0.80;

const MAX_LOCAL_SCAN_DEPTH: usize = 16;
const MAX_LOCAL_FILES_PER_SOURCE: usize = 20_000;
const MAX_WEBDAV_DEPTH: usize = 5;
const MAX_WEBDAV_FILES: usize = 2_000;
const MAX_EMBEDDED_ART_BYTES: usize = 12 * 1024 * 1024;
const MAX_TAG_READ_BYTES: usize = 16 * 1024 * 1024;
const SUBSONIC_API_VERSION: &str = "1.16.1";
const SUBSONIC_CLIENT_NAME: &str = "AM-Light";

static LOCAL_HTTP: Lazy<reqwest::Client> = Lazy::new(|| {
    reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(8))
        .timeout(Duration::from_secs(20))
        .pool_max_idle_per_host(12)
        .tcp_nodelay(true)
        .user_agent("AM-Light/0.2.13 (Local-NAS-Client)")
        .build()
        .expect("local_media http client")
});

static SALT_COUNTER: AtomicU64 = AtomicU64::new(1);

// ============================================================================
// Public Data Structures (Contract with ui-integrator)
// ============================================================================

#[derive(Clone, Debug, Default)]
pub struct LocalCard {
    pub id: String,
    pub kind: String, // "local-album", "local-artist", "local-folder", "local-playlist", "subsonic-album", "subsonic-artist", "subsonic-playlist", "webdav-folder"
    pub title: String,
    pub subtitle: String,
    pub description: String,
    pub artwork_url: Option<String>,
    pub badge: Option<String>,
    pub track_input: Option<AgentTrackInput>,
}

#[derive(Clone, Debug, Default)]
pub struct LocalDetail {
    pub id: String,
    pub kind: String,
    pub title: String,
    pub subtitle: String,
    pub description: String,
    pub artwork_url: Option<String>,
    pub tracks: Vec<AgentTrackInput>,
    pub related_albums: Vec<LocalCard>,
}

#[derive(Clone, Debug, Default)]
pub struct LocalHomeBundle {
    pub shelves: Vec<EditorialShelf>,
    pub browse_shelves: Vec<EditorialShelf>,
    pub albums: Vec<LocalCard>,
    pub artists: Vec<LocalCard>,
    pub playlists: Vec<LocalCard>,
    pub folders: Vec<LocalCard>,
    pub songs: Vec<AgentTrackInput>,
    pub summary_note: String,
}

#[derive(Clone, Debug, Default)]
pub struct LocalSearchResult {
    pub songs: Vec<AgentTrackInput>,
    pub albums: Vec<LocalCard>,
    pub artists: Vec<LocalCard>,
    pub playlists: Vec<LocalCard>,
}

/// Public lightweight metadata extracted from a local audio file (ID3v2/ID3v1, FLAC, MP4/M4A, WAV, AIFF, Ogg/Opus).
#[derive(Clone, Debug, Default)]
pub struct LocalAudioMeta {
    pub title: String,
    pub artist: String,
    pub album: String,
    pub duration_sec: f64,
    pub artwork_url: Option<String>,
    pub audio_traits: Vec<String>,
}

// ============================================================================
// Internal Runtime State & Disk Index
// ============================================================================

#[derive(Clone, Debug, Default)]
struct TrackRecord {
    track: AgentTrackInput,
    source_id: String,
    source_kind: LocalSourceKind,
    file_ext: String,
    codec: String,
    bitrate_kbps: u32,
    sample_rate: u32,
    bit_depth: u32,
    track_number: Option<u32>,
    mtime_secs: u64,
    folder_id: String,
    folder_name: String,
    folder_kind: String, // "local-folder" or "webdav-folder"
    album_from_tag: bool,
    local_path: Option<PathBuf>,
    webdav_url: Option<String>,
}

#[derive(Clone, Debug)]
struct PlaylistRecord {
    card: LocalCard,
    source_id: String,
    tracks: Vec<AgentTrackInput>,
}

#[derive(Clone, Debug)]
struct CachedSnapshot {
    sources_fingerprint: String,
    bundle: LocalHomeBundle,
    records: Vec<TrackRecord>,
    local_playlists: HashMap<String, PlaylistRecord>,
    album_tracks: HashMap<String, (LocalCard, Vec<AgentTrackInput>)>,
    artist_tracks: HashMap<String, (LocalCard, Vec<AgentTrackInput>, Vec<LocalCard>)>,
    folder_tracks: HashMap<String, (LocalCard, Vec<AgentTrackInput>)>,
    subsonic_albums_by_id: HashMap<String, LocalCard>,
    subsonic_artists_by_id: HashMap<String, LocalCard>,
    subsonic_playlists_by_id: HashMap<String, LocalCard>,
    subsonic_songs: Vec<AgentTrackInput>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct DiskIndexFile {
    version: u32,
    entries: HashMap<String, DiskIndexEntry>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct DiskIndexEntry {
    file_size: u64,
    mtime_secs: u64,
    title: String,
    artist: String,
    album: String,
    track_number: Option<u32>,
    year: Option<String>,
    duration_sec: f64,
    sample_rate: u32,
    bit_depth: u32,
    bitrate_kbps: u32,
    codec: String,
    audio_traits: Vec<String>,
    artwork_url: Option<String>,
    #[serde(default)]
    album_from_tag: bool,
}

static LOCAL_TRACK_PATHS: Lazy<RwLock<HashMap<String, PathBuf>>> =
    Lazy::new(|| RwLock::new(HashMap::new()));
static TRACK_RECORDS_BY_ID: Lazy<RwLock<HashMap<String, TrackRecord>>> =
    Lazy::new(|| RwLock::new(HashMap::new()));
static LAST_SNAPSHOT: Lazy<RwLock<Option<CachedSnapshot>>> = Lazy::new(|| RwLock::new(None));

pub(crate) fn is_test_sandbox() -> bool {
    if cfg!(test) {
        return true;
    }
    if std::env::var_os("AM_LIGHT_TEST_SANDBOX").is_some()
        || std::env::var_os("RUST_TEST_THREADS").is_some()
    {
        return true;
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(parent) = exe.parent().and_then(|p| p.file_name()).and_then(|s| s.to_str()) {
            if parent.eq_ignore_ascii_case("deps") {
                return true;
            }
        }
    }
    false
}

fn local_disk_index_path() -> Option<PathBuf> {
    if is_test_sandbox() {
        return None;
    }
    let base = std::env::var_os("LOCALAPPDATA")
        .or_else(|| std::env::var_os("APPDATA"))
        .map(PathBuf::from)?;
    let dir = base.join("AMLight");
    let _ = fs::create_dir_all(&dir);
    Some(dir.join("local_library.json"))
}

#[cfg(test)]
static TEST_LYRICS_DIR_OVERRIDE: Lazy<Mutex<Option<PathBuf>>> = Lazy::new(|| Mutex::new(None));

#[cfg(test)]
pub(crate) fn set_test_lyrics_library_dir_override(dir: Option<PathBuf>) {
    if let Ok(mut g) = TEST_LYRICS_DIR_OVERRIDE.lock() {
        *g = dir;
    }
}

/// Returns the default AM-Light local lyrics library directory (`%LOCALAPPDATA%\AMLight\lyrics`),
/// creating it lazily when needed (sandbox-isolated under tests).
pub fn default_lyrics_library_dir() -> Option<PathBuf> {
    #[cfg(test)]
    if let Ok(g) = TEST_LYRICS_DIR_OVERRIDE.lock() {
        if let Some(ref custom) = *g {
            let _ = fs::create_dir_all(custom);
            return Some(custom.clone());
        }
    }
    if is_test_sandbox() {
        return None;
    }
    let base = std::env::var_os("LOCALAPPDATA")
        .or_else(|| std::env::var_os("APPDATA"))
        .map(PathBuf::from)?;
    let dir = base.join("AMLight").join("lyrics");
    let _ = fs::create_dir_all(&dir);
    Some(dir)
}

fn is_lyrics_subfolder_name(name: &str) -> bool {
    let low = name.trim().to_lowercase();
    LYRICS_SUBFOLDER_NAMES.iter().any(|&n| n == low)
}

/// Discovers sibling/child `Lyrics/` / `LRC/` / `歌词/` folders inside enabled `LocalFolder` sources.
pub fn discover_lyrics_subfolders(sources: &[LocalNasSource]) -> Vec<PathBuf> {
    const MAX_DISCOVERY_DEPTH: usize = 3;
    const MAX_DIRS_PER_SOURCE: usize = 512;

    let mut out = Vec::new();
    let mut seen_keys: HashSet<String> = HashSet::new();

    for src in sources {
        if !src.enabled || src.kind != LocalSourceKind::LocalFolder {
            continue;
        }
        let root = normalize_local_or_smb_path(&src.path_or_url);
        if !root.is_dir() {
            continue;
        }
        let max_depth = if src.recursive { MAX_DISCOVERY_DEPTH } else { 1 };
        let mut stack: Vec<(PathBuf, usize)> = vec![(root, 0)];
        let mut visited = 0usize;

        while let Some((dir, depth)) = stack.pop() {
            if visited >= MAX_DIRS_PER_SOURCE {
                break;
            }
            let Ok(rd) = fs::read_dir(&dir) else {
                continue;
            };
            for entry in rd.flatten() {
                let path = entry.path();
                let Ok(ft) = entry.file_type() else {
                    continue;
                };
                if !ft.is_dir() {
                    continue;
                }
                let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
                    continue;
                };
                if should_skip_dir_name(name) {
                    continue;
                }
                visited += 1;
                if is_lyrics_subfolder_name(name) {
                    let key = canonical_path_key(&path);
                    if seen_keys.insert(key) {
                        out.push(path);
                    }
                    continue;
                }
                if depth + 1 < max_depth && visited < MAX_DIRS_PER_SOURCE {
                    stack.push((path, depth + 1));
                }
            }
        }
    }

    out.sort();
    out
}

fn load_disk_index_from_path(path: &Path) -> DiskIndexFile {
    let Ok(text) = fs::read_to_string(path) else {
        return DiskIndexFile {
            version: DISK_INDEX_VERSION,
            entries: HashMap::new(),
        };
    };
    match serde_json::from_str::<DiskIndexFile>(&text) {
        Ok(idx) if idx.version == DISK_INDEX_VERSION => idx,
        _ => DiskIndexFile {
            version: DISK_INDEX_VERSION,
            entries: HashMap::new(),
        },
    }
}

fn save_disk_index_to_path(path: &Path, index: &DiskIndexFile) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let json = serde_json::to_string(index)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    let seq = SALT_COUNTER.fetch_add(1, Ordering::Relaxed);
    let tmp = path.with_file_name(format!("local_library.{}.{seq}.tmp", std::process::id()));
    fs::write(&tmp, json.as_bytes())?;
    match fs::rename(&tmp, path) {
        Ok(()) => Ok(()),
        Err(_) => {
            let _ = fs::remove_file(path);
            let res = fs::rename(&tmp, path);
            if res.is_err() {
                let _ = fs::remove_file(&tmp);
            }
            res
        }
    }
}

// ============================================================================
// Path, Source ID & Extension Helpers
// ============================================================================

fn normalize_local_or_smb_path(raw: &str) -> PathBuf {
    let trimmed = raw.trim().trim_matches('"').trim();
    if let Some(rest) = trimmed
        .strip_prefix("smb://")
        .or_else(|| trimmed.strip_prefix("SMB://"))
    {
        let converted = rest.replace('/', "\\");
        return PathBuf::from(format!("\\\\{}", converted.trim_start_matches('\\')));
    }
    if trimmed.starts_with("//") {
        let converted = trimmed[2..].replace('/', "\\");
        return PathBuf::from(format!("\\\\{}", converted.trim_start_matches('\\')));
    }
    PathBuf::from(trimmed)
}

fn normalize_http_base_url(raw: &str) -> String {
    let trimmed = raw.trim().trim_matches('"').trim();
    let replaced = if let Some(rest) = trimmed.strip_prefix("davs://") {
        format!("https://{rest}")
    } else if let Some(rest) = trimmed.strip_prefix("dav://") {
        format!("http://{rest}")
    } else if !trimmed.contains("://") && !trimmed.is_empty() {
        format!("http://{trimmed}")
    } else {
        trimmed.to_string()
    };
    replaced.trim_end_matches('/').to_string()
}

fn canonical_path_key(path: &Path) -> String {
    let raw = path.to_string_lossy();
    let stripped = if let Some(unc) = raw.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{unc}")
    } else if let Some(ver) = raw.strip_prefix(r"\\?\") {
        ver.to_string()
    } else {
        raw.to_string()
    };
    let mut normalized = stripped.replace('/', "\\");
    // Preserve drive root `C:\` and UNC prefix `\\server\share`
    while normalized.len() > 3 && normalized.ends_with('\\') {
        normalized.pop();
    }
    normalized.to_ascii_lowercase()
}

pub fn make_source_id(kind: LocalSourceKind, path_or_url: &str) -> String {
    let (prefix, norm) = match kind {
        LocalSourceKind::LocalFolder => (
            "local",
            canonical_path_key(&normalize_local_or_smb_path(path_or_url)),
        ),
        LocalSourceKind::SmbShare => (
            "smb",
            canonical_path_key(&normalize_local_or_smb_path(path_or_url)),
        ),
        LocalSourceKind::WebDav => (
            "webdav",
            normalize_http_base_url(path_or_url).to_ascii_lowercase(),
        ),
        LocalSourceKind::Subsonic => (
            "subsonic",
            normalize_subsonic_base_url(path_or_url).to_ascii_lowercase(),
        ),
    };
    let hash = md5_hex(format!("{prefix}|{norm}").as_bytes());
    format!("{prefix}-{}", &hash[..16])
}

fn make_local_track_id(path: &Path) -> String {
    let key = canonical_path_key(path);
    let hash = md5_hex(key.as_bytes());
    format!("local:{}", &hash[..20])
}

fn is_audio_extension(ext: &str) -> bool {
    let lower = ext.trim().trim_start_matches('.').to_ascii_lowercase();
    LOCAL_AUDIO_EXTENSIONS.iter().any(|&e| e == lower)
}

fn path_ext_lower(path: &Path) -> String {
    path.extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
}

fn codec_from_ext(ext: &str) -> String {
    match ext.to_ascii_lowercase().as_str() {
        "flac" => "FLAC".to_string(),
        "alac" => "ALAC".to_string(),
        "wav" => "WAV".to_string(),
        "mp3" => "MP3".to_string(),
        "m4a" | "mp4" | "m4b" | "aac" => "AAC".to_string(),
        "ogg" => "Vorbis".to_string(),
        "opus" => "Opus".to_string(),
        "wma" => "WMA".to_string(),
        other => other.to_ascii_uppercase(),
    }
}

fn format_quality_label(
    prefix: &str,
    codec: &str,
    sample_rate: u32,
    bit_depth: u32,
    bitrate_kbps: u32,
) -> String {
    let upper = codec.to_ascii_uppercase();
    let is_lossless = matches!(upper.as_str(), "FLAC" | "ALAC" | "WAV" | "PCM");
    if is_lossless {
        if sample_rate > 0 && bit_depth > 0 {
            let khz = if sample_rate % 1000 == 0 {
                format!("{}kHz", sample_rate / 1000)
            } else {
                format!("{:.1}kHz", sample_rate as f64 / 1000.0)
            };
            if sample_rate > 48_000 || bit_depth >= 24 {
                return format!("{prefix} Hi-Res {upper} {bit_depth}bit/{khz}");
            }
            return format!("{prefix} 无损 {upper} {bit_depth}bit/{khz}");
        }
        return format!("{prefix} 无损 {upper}");
    }
    if bitrate_kbps > 0 {
        format!("{prefix} {upper} {bitrate_kbps}k")
    } else if !upper.is_empty() {
        format!("{prefix} {upper}")
    } else {
        prefix.to_string()
    }
}

fn register_local_path_and_lyrics(track_id: &str, path: &Path) {
    if let Ok(mut guard) = LOCAL_TRACK_PATHS.write() {
        guard.insert(track_id.to_string(), path.to_path_buf());
    }
    register_local_track_path(track_id, path.to_path_buf());
}

fn store_track_record(rec: &TrackRecord) {
    if let Ok(mut guard) = TRACK_RECORDS_BY_ID.write() {
        guard.insert(rec.track.id.clone(), rec.clone());
    }
}

pub fn find_local_track_path(track_id: &str) -> Option<PathBuf> {
    LOCAL_TRACK_PATHS
        .read()
        .ok()
        .and_then(|g| g.get(track_id).cloned())
}

fn sources_fingerprint(sources: &[LocalNasSource]) -> String {
    let mut parts: Vec<String> = sources
        .iter()
        .filter(|s| s.enabled)
        .map(|s| {
            format!(
                "{}|{:?}|{}|{}|{}|{}",
                s.id,
                s.kind,
                s.path_or_url.trim(),
                s.username.trim(),
                s.recursive,
                s.name.trim()
            )
        })
        .collect();
    parts.sort();
    md5_hex(parts.join("\n").as_bytes())
}

fn source_display_name(source: &LocalNasSource) -> String {
    let n = source.name.trim();
    if !n.is_empty() {
        return n.to_string();
    }
    match source.kind {
        LocalSourceKind::LocalFolder | LocalSourceKind::SmbShare => {
            let p = normalize_local_or_smb_path(&source.path_or_url);
            p.file_name()
                .and_then(|s| s.to_str())
                .filter(|s| !s.trim().is_empty())
                .map(|s| s.to_string())
                .unwrap_or_else(|| source.path_or_url.trim().to_string())
        }
        LocalSourceKind::WebDav | LocalSourceKind::Subsonic => {
            Url::parse(&normalize_http_base_url(&source.path_or_url))
                .ok()
                .and_then(|u| u.host_str().map(|h| h.to_string()))
                .unwrap_or_else(|| source.path_or_url.trim().to_string())
        }
    }
}

fn mtime_secs_from_meta(meta: &fs::Metadata) -> u64 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn looks_like_image_bytes(bytes: &[u8]) -> bool {
    if bytes.len() < 16 {
        return false;
    }
    // JPEG
    if bytes[0] == 0xFF && bytes[1] == 0xD8 && bytes[2] == 0xFF {
        return true;
    }
    // PNG
    if bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        return true;
    }
    // GIF
    if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        return true;
    }
    // WebP
    if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return true;
    }
    // BMP
    if bytes.starts_with(b"BM") {
        return true;
    }
    false
}

/// Scans up to `max_scan` bytes for a known image magic header (JPEG/PNG/GIF/WebP/BMP).
/// Used as a resilient fallback when ID3v2 APIC/PIC taggers write malformed description terminators.
fn find_embedded_image_start(bytes: &[u8], max_scan: usize) -> Option<usize> {
    if bytes.len() < 16 {
        return None;
    }
    let limit = bytes.len().saturating_sub(16).min(max_scan);
    for i in 0..=limit {
        let s = &bytes[i..];
        if (s[0] == 0xFF && s[1] == 0xD8 && s[2] == 0xFF)
            || s.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A])
            || s.starts_with(b"GIF87a")
            || s.starts_with(b"GIF89a")
            || (&s[0..4] == b"RIFF" && &s[8..12] == b"WEBP")
        {
            return Some(i);
        }
    }
    None
}

// ============================================================================
// Pure-Rust Audio Tag, Duration & Artwork Parsers (Zero External Crates)
// ============================================================================

#[derive(Clone, Debug, Default)]
struct ParsedAudioMeta {
    title: Option<String>,
    artist: Option<String>,
    album: Option<String>,
    track_number: Option<u32>,
    year: Option<String>,
    duration_sec: f64,
    sample_rate: u32,
    bit_depth: u32,
    channels: u32,
    bitrate_kbps: u32,
    codec: String,
    audio_traits: Vec<String>,
    embedded_artwork: Option<Vec<u8>>,
}

fn push_unique_trait(traits: &mut Vec<String>, label: &str) {
    if !traits.iter().any(|t| t == label) {
        traits.push(label.to_string());
    }
}

fn clean_tag_string(raw: &str) -> Option<String> {
    let trimmed = raw.trim_matches(|c: char| c == '\0' || c.is_whitespace());
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

fn parse_track_number_str(raw: &str) -> Option<u32> {
    let first = raw.trim().split('/').next()?.trim();
    let digits: String = first.chars().take_while(|c| c.is_ascii_digit()).collect();
    digits.parse::<u32>().ok().filter(|&n| n > 0)
}

fn parse_year_str(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.len() >= 4 && trimmed.as_bytes()[..4].iter().all(|b| b.is_ascii_digit()) {
        Some(trimmed[..4].to_string())
    } else {
        clean_tag_string(trimmed)
    }
}

/// Filename fallback parser supporting:
/// - `"Artist - Title"` / `"Artist – Title"`
/// - `"01. Title"` / `"01 - Title"` / `"01_Title"` / `"[01] Title"`
/// - `"01. Artist - Title"` / `"01 - Artist - Title"`
fn parse_filename_fallback(stem: &str) -> (Option<u32>, Option<String>, String) {
    let trimmed = stem.trim();
    if trimmed.is_empty() {
        return (None, None, "未知曲目".to_string());
    }

    let mut work = trimmed;
    let mut track_no: Option<u32> = None;

    // Handle leading `[01] ` or `(01) `
    if (work.starts_with('[') || work.starts_with('(')) && work.len() >= 4 {
        let close = if work.starts_with('[') { ']' } else { ')' };
        if let Some(pos) = work.find(close) {
            let inner = work[1..pos].trim();
            if !inner.is_empty() && inner.len() <= 3 && inner.bytes().all(|b| b.is_ascii_digit()) {
                track_no = inner.parse::<u32>().ok().filter(|&n| n > 0);
                work = work[pos + 1..].trim_start_matches(|c: char| {
                    c.is_whitespace() || c == '.' || c == '-' || c == '_'
                });
            }
        }
    }

    // Handle leading `01. `, `01 - `, `01-`, `01_`, `01 `
    if track_no.is_none() {
        let digits_len = work.bytes().take_while(|b| b.is_ascii_digit()).count();
        if (1..=3).contains(&digits_len) && digits_len < work.len() {
            let after = &work[digits_len..];
            let sep_matched = if let Some(rest) = after.strip_prefix(". ") {
                Some(rest)
            } else if let Some(rest) = after.strip_prefix('.') {
                Some(rest.trim_start())
            } else if let Some(rest) = after.strip_prefix(" - ") {
                Some(rest)
            } else if let Some(rest) = after.strip_prefix(" – ") {
                Some(rest)
            } else if let Some(rest) = after.strip_prefix('-') {
                Some(rest.trim_start())
            } else if let Some(rest) = after.strip_prefix('_') {
                Some(rest.trim_start())
            } else if after.starts_with(' ') && digits_len == 2 {
                // `01 Song Title` (2-digit track prefix + space, avoid eating years like `2024`)
                Some(after.trim_start())
            } else {
                None
            };
            if let Some(rest) = sep_matched {
                if !rest.is_empty() {
                    track_no = work[..digits_len].parse::<u32>().ok().filter(|&n| n > 0);
                    work = rest.trim();
                }
            }
        }
    }

    // Split `Artist - Title` (or `Artist – Title`, `Artist — Title`, `Artist － Title`)
    for sep in [" - ", " – ", " — ", " － "] {
        if let Some((left, right)) = work.split_once(sep) {
            let l = left.trim();
            let r = right.trim();
            if !l.is_empty() && !r.is_empty() {
                if l.len() <= 3 && l.bytes().all(|b| b.is_ascii_digit()) && track_no.is_none() {
                    track_no = l.parse::<u32>().ok().filter(|&n| n > 0);
                    return (track_no, None, r.to_string());
                }
                return (track_no, Some(l.to_string()), r.to_string());
            }
        }
    }

    // Compact `Artist-Title` (no spaces) when CJK is present and not a hyphenated compound/date
    if work.matches('-').count() == 1 {
        if let Some((left, right)) = work.split_once('-') {
            let l = left.trim();
            let r = right.trim();
            let l_low = l.to_ascii_lowercase();
            let r_low = r.to_ascii_lowercase();
            let is_compound = matches!(
                (l_low.as_str(), r_low.as_str()),
                ("hi", "res")
                    | ("lo", "fi")
                    | ("k", "pop")
                    | ("j", "pop")
                    | ("c", "pop")
                    | ("r", "b")
                    | ("ac", "dc")
                    | ("tv", "size")
                    | ("off", "vocal")
                    | ("non", "stop")
                    | ("x", "mas")
            ) || (l.bytes().all(|b| b.is_ascii_digit())
                && r.bytes().all(|b| b.is_ascii_digit()));
            if !is_compound
                && !l.is_empty()
                && !r.is_empty()
                && (contains_cjk(l) || contains_cjk(r))
            {
                return (track_no, Some(l.to_string()), r.to_string());
            }
        }
    }

    // Compact `Artist_Title` (single underscore with CJK so snake_case English files stay intact)
    if work.matches('_').count() == 1 {
        if let Some((left, right)) = work.split_once('_') {
            let l = left.trim();
            let r = right.trim();
            if !l.is_empty()
                && !r.is_empty()
                && !(l.len() <= 3 && l.bytes().all(|b| b.is_ascii_digit()))
                && (contains_cjk(l) || contains_cjk(r))
            {
                return (track_no, Some(l.to_string()), r.to_string());
            }
        }
    }

    let title = if work.is_empty() {
        trimmed.to_string()
    } else {
        work.to_string()
    };
    (track_no, None, title)
}

pub(crate) fn split_artist_title_from_stem(stem: &str) -> (Option<u32>, Option<String>, String) {
    parse_filename_fallback(stem)
}

#[inline]
fn has_cjk_or_kana_or_cjk_punct(s: &str) -> bool {
    s.chars().any(|c| {
        ('\u{4E00}'..='\u{9FFF}').contains(&c)
            || ('\u{3400}'..='\u{4DBF}').contains(&c)
            || ('\u{3040}'..='\u{30FF}').contains(&c)
            || ('\u{3000}'..='\u{303F}').contains(&c)
            || ('\u{FF01}'..='\u{FF60}').contains(&c)
    })
}

#[inline]
fn looks_like_gbk_multibyte(slice: &[u8]) -> bool {
    let mut i = 0usize;
    let mut gb2312_pairs = 0usize;
    let mut ext_pairs = 0usize;
    while i < slice.len() {
        let b0 = slice[i];
        if b0 < 0x80 {
            i += 1;
            continue;
        }
        if i + 1 >= slice.len() {
            return false;
        }
        let b1 = slice[i + 1];
        if (0xA1..=0xFE).contains(&b0) && (0xA1..=0xFE).contains(&b1) {
            gb2312_pairs += 1;
            i += 2;
        } else if (0x81..=0xFE).contains(&b0)
            && ((0x40..=0x7E).contains(&b1) || (0x80..=0xFE).contains(&b1))
        {
            ext_pairs += 1;
            i += 2;
        } else {
            return false;
        }
    }
    gb2312_pairs > 0 && gb2312_pairs >= ext_pairs
}

/// Decodes ID3v2 `enc == 0` text frames:
/// 1. Pure ASCII fast path.
/// 2. Strict UTF-8 (handles taggers that write UTF-8 while setting encoding byte `0`).
/// 3. Strict Win32 GBK/GB18030 (`936` / `54936`, `MB_ERR_INVALID_CHARS`) accepted ONLY when byte
///    pairs match genuine GB2312/GBK distribution and decode to CJK/Kana/CJK punctuation so
///    Western Latin-1 (`Café`, `Björk`, `Motörhead`) stays intact!
/// 4. ISO-8859-1 fallback.
fn decode_id3_latin1_or_gbk(bytes: &[u8]) -> String {
    let slice = bytes.split(|&b| b == 0).next().unwrap_or(bytes);
    if slice.is_empty() {
        return String::new();
    }
    if slice.iter().all(|&b| b < 0x80) {
        return String::from_utf8_lossy(slice).into_owned();
    }
    if let Ok(utf8) = std::str::from_utf8(slice) {
        return utf8.to_string();
    }
    #[cfg(target_os = "windows")]
    {
        use windows::Win32::Globalization::{MultiByteToWideChar, MB_ERR_INVALID_CHARS};
        if slice.len() <= (i32::MAX as usize) / 2 && looks_like_gbk_multibyte(slice) {
            for cp in [936u32, 54936u32] {
                let needed = unsafe { MultiByteToWideChar(cp, MB_ERR_INVALID_CHARS, slice, None) };
                if needed > 0 {
                    let mut wide = vec![0u16; needed as usize];
                    let written = unsafe {
                        MultiByteToWideChar(cp, MB_ERR_INVALID_CHARS, slice, Some(&mut wide))
                    };
                    if written > 0 {
                        wide.truncate(written as usize);
                        let decoded = String::from_utf16_lossy(&wide);
                        if has_cjk_or_kana_or_cjk_punct(&decoded) {
                            return decoded;
                        }
                    }
                }
            }
        }
    }
    slice.iter().map(|&b| b as char).collect()
}

// --- ID3v2.3 / v2.4 + MP3 Duration ---

fn decode_synchsafe_u32(b: [u8; 4]) -> u32 {
    (((b[0] & 0x7F) as u32) << 21)
        | (((b[1] & 0x7F) as u32) << 14)
        | (((b[2] & 0x7F) as u32) << 7)
        | ((b[3] & 0x7F) as u32)
}

fn deunsynchronize(raw: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(raw.len());
    let mut i = 0;
    while i < raw.len() {
        out.push(raw[i]);
        if raw[i] == 0xFF && i + 1 < raw.len() && raw[i + 1] == 0x00 {
            i += 2;
        } else {
            i += 1;
        }
    }
    out
}

fn decode_id3_text(enc: u8, bytes: &[u8]) -> String {
    match enc {
        // ISO-8859-1 (with smart UTF-8 & GBK/GB18030 detection for legacy Chinese MP3 tags)
        0 => decode_id3_latin1_or_gbk(bytes),
        // UTF-16 with BOM (LE or BE)
        1 => {
            if bytes.len() < 2 {
                return String::new();
            }
            let (is_be, body) = if bytes[0] == 0xFE && bytes[1] == 0xFF {
                (true, &bytes[2..])
            } else if bytes[0] == 0xFF && bytes[1] == 0xFE {
                (false, &bytes[2..])
            } else {
                (false, bytes)
            };
            let mut u16s = Vec::with_capacity(body.len() / 2);
            for pair in body.chunks_exact(2) {
                let code = if is_be {
                    u16::from_be_bytes([pair[0], pair[1]])
                } else {
                    u16::from_le_bytes([pair[0], pair[1]])
                };
                if code == 0 {
                    break;
                }
                u16s.push(code);
            }
            String::from_utf16_lossy(&u16s)
        }
        // UTF-16BE without BOM
        2 => {
            let mut u16s = Vec::with_capacity(bytes.len() / 2);
            for pair in bytes.chunks_exact(2) {
                let code = u16::from_be_bytes([pair[0], pair[1]]);
                if code == 0 {
                    break;
                }
                u16s.push(code);
            }
            String::from_utf16_lossy(&u16s)
        }
        // UTF-8
        _ => {
            let slice = bytes.split(|&b| b == 0).next().unwrap_or(bytes);
            String::from_utf8_lossy(slice).into_owned()
        }
    }
}

/// Parses an ID3v2.2, ID3v2.3, or ID3v2.4 tag starting at byte 0 of `data`.
/// Returns total ID3v2 tag byte length (including 10-byte header) if valid.
fn parse_id3v2_bytes(data: &[u8], meta: &mut ParsedAudioMeta) -> Option<usize> {
    if data.len() < 10 || &data[0..3] != b"ID3" {
        return None;
    }
    let ver_major = data[3];
    if ver_major != 2 && ver_major != 3 && ver_major != 4 {
        let tag_size = decode_synchsafe_u32([data[6], data[7], data[8], data[9]]) as usize;
        return Some(10 + tag_size);
    }
    let flags = data[5];
    let tag_unsync = (flags & 0x80) != 0;
    let has_ext_header = ver_major != 2 && (flags & 0x40) != 0;
    let has_footer = ver_major == 4 && (flags & 0x10) != 0;
    let tag_size = decode_synchsafe_u32([data[6], data[7], data[8], data[9]]) as usize;
    let body_total = 10usize.saturating_add(tag_size);
    let total_size = body_total.saturating_add(if has_footer { 10 } else { 0 });

    let body_end = body_total.min(data.len());
    if body_end <= 10 {
        return Some(total_size);
    }

    let raw_body = &data[10..body_end];
    let owned_body: Vec<u8>;
    let body: &[u8] = if tag_unsync && (ver_major == 2 || ver_major == 3) {
        owned_body = deunsynchronize(raw_body);
        &owned_body
    } else {
        raw_body
    };

    let mut has_front_cover = false;
    let mut fallback_artist: Option<String> = None;

    // ID3v2.2 uses 6-byte frame headers (3-byte ID + 3-byte big-endian size) and `PIC` frames
    if ver_major == 2 {
        let mut pos = 0usize;
        while pos + 6 <= body.len() {
            let fid = &body[pos..pos + 3];
            if fid[0] == 0 {
                break;
            }
            if !fid.iter().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit()) {
                break;
            }
            let frame_size = ((body[pos + 3] as usize) << 16)
                | ((body[pos + 4] as usize) << 8)
                | (body[pos + 5] as usize);
            pos += 6;
            if frame_size == 0 {
                break;
            }
            let actual_size = frame_size.min(body.len().saturating_sub(pos));
            let payload = &body[pos..pos + actual_size];
            pos += actual_size;

            match fid {
                b"TT2" | b"TP1" | b"TP2" | b"TAL" | b"TRK" | b"TYE" | b"TLE" => {
                    if payload.is_empty() {
                        continue;
                    }
                    let text = decode_id3_text(payload[0], &payload[1..]);
                    match fid {
                        b"TT2" => {
                            if let Some(s) = clean_tag_string(&text) {
                                meta.title = Some(s);
                            }
                        }
                        b"TP1" => {
                            if let Some(s) = clean_tag_string(&text) {
                                meta.artist = Some(s);
                            }
                        }
                        b"TP2" => {
                            if let Some(s) = clean_tag_string(&text) {
                                fallback_artist = Some(s);
                            }
                        }
                        b"TAL" => {
                            if let Some(s) = clean_tag_string(&text) {
                                meta.album = Some(s);
                            }
                        }
                        b"TRK" => {
                            if let Some(n) = parse_track_number_str(&text) {
                                meta.track_number = Some(n);
                            }
                        }
                        b"TYE" => {
                            if meta.year.is_none() {
                                meta.year = parse_year_str(&text);
                            }
                        }
                        b"TLE" => {
                            if meta.duration_sec <= 0.0 {
                                if let Ok(ms) = text.trim().parse::<f64>() {
                                    if ms > 0.0 && ms < 86_400_000.0 {
                                        meta.duration_sec = ms / 1000.0;
                                    }
                                }
                            }
                        }
                        _ => {}
                    }
                }
                b"PIC" => {
                    // enc (1) + image_format (3, e.g. "JPG"/"PNG") + pic_type (1) + desc + img
                    if payload.len() < 7 {
                        continue;
                    }
                    let enc = payload[0];
                    let pic_type = payload[4];
                    let desc_slice = &payload[5..];
                    let img_offset = match enc {
                        1 | 2 => {
                            let mut k = 0usize;
                            let mut found = None;
                            while k + 1 < desc_slice.len() {
                                if desc_slice[k] == 0 && desc_slice[k + 1] == 0 {
                                    found = Some(k + 2);
                                    break;
                                }
                                k += 2;
                            }
                            found.or_else(|| find_embedded_image_start(desc_slice, 512))
                        }
                        _ => desc_slice
                            .iter()
                            .position(|&b| b == 0)
                            .map(|off| off + 1)
                            .or_else(|| find_embedded_image_start(desc_slice, 512)),
                    };
                    let Some(mut off) = img_offset else {
                        continue;
                    };
                    if off >= desc_slice.len() {
                        continue;
                    }
                    if !looks_like_image_bytes(&desc_slice[off..]) {
                        if let Some(fallback_off) = find_embedded_image_start(desc_slice, 512) {
                            off = fallback_off;
                        }
                    }
                    let img = &desc_slice[off..];
                    if img.len() <= MAX_EMBEDDED_ART_BYTES && looks_like_image_bytes(img) {
                        if pic_type == 3 || (!has_front_cover && meta.embedded_artwork.is_none()) {
                            meta.embedded_artwork = Some(img.to_vec());
                            if pic_type == 3 {
                                has_front_cover = true;
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        if meta.artist.is_none() {
            meta.artist = fallback_artist;
        }
        return Some(total_size);
    }

    let mut pos = 0usize;
    if has_ext_header && body.len() >= 4 {
        let ext_len = if ver_major == 4 {
            decode_synchsafe_u32([body[0], body[1], body[2], body[3]]) as usize
        } else {
            let sz = u32::from_be_bytes([body[0], body[1], body[2], body[3]]) as usize;
            sz.saturating_add(4)
        };
        if ext_len > 0 && ext_len <= body.len() {
            pos = ext_len;
        }
    }

    while pos + 10 <= body.len() {
        let fid = &body[pos..pos + 4];
        if fid[0] == 0 {
            break;
        }
        if !fid.iter().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit()) {
            break;
        }
        let sz_bytes = [body[pos + 4], body[pos + 5], body[pos + 6], body[pos + 7]];
        let f1 = body[pos + 9];
        let mut frame_size = if ver_major == 4 {
            let ss = decode_synchsafe_u32(sz_bytes) as usize;
            let raw_u32 = u32::from_be_bytes(sz_bytes) as usize;
            // Some taggers mistakenly write non-synchsafe sizes in ID3v2.4
            if sz_bytes.iter().any(|&b| (b & 0x80) != 0) && pos + 10 + raw_u32 <= body.len() {
                raw_u32
            } else {
                ss
            }
        } else {
            u32::from_be_bytes(sz_bytes) as usize
        };

        pos += 10;
        if frame_size == 0 || pos + frame_size > body.len() {
            if frame_size == 0 {
                break;
            }
            frame_size = body.len().saturating_sub(pos);
        }

        let mut payload = &body[pos..pos + frame_size];
        pos += frame_size;

        // Skip compressed/encrypted frames we cannot safely decode raw
        if (ver_major == 3 && (f1 & 0xC0) != 0) || (ver_major == 4 && (f1 & 0x0C) != 0) {
            continue;
        }

        let deunsync_buf: Vec<u8>;
        if ver_major == 4 && ((f1 & 0x02) != 0 || tag_unsync) {
            deunsync_buf = deunsynchronize(payload);
            payload = &deunsync_buf;
        }
        // Data length indicator flag (ID3v2.4 bit 0)
        if ver_major == 4 && (f1 & 0x01) != 0 && payload.len() >= 4 {
            payload = &payload[4..];
        }

        match fid {
            b"TIT2" | b"TPE1" | b"TPE2" | b"TALB" | b"TRCK" | b"TYER" | b"TDRC" | b"TLEN" => {
                if payload.is_empty() {
                    continue;
                }
                let text = decode_id3_text(payload[0], &payload[1..]);
                match fid {
                    b"TIT2" => {
                        if let Some(s) = clean_tag_string(&text) {
                            meta.title = Some(s);
                        }
                    }
                    b"TPE1" => {
                        if let Some(s) = clean_tag_string(&text) {
                            meta.artist = Some(s);
                        }
                    }
                    b"TPE2" => {
                        if let Some(s) = clean_tag_string(&text) {
                            fallback_artist = Some(s);
                        }
                    }
                    b"TALB" => {
                        if let Some(s) = clean_tag_string(&text) {
                            meta.album = Some(s);
                        }
                    }
                    b"TRCK" => {
                        if let Some(n) = parse_track_number_str(&text) {
                            meta.track_number = Some(n);
                        }
                    }
                    b"TYER" | b"TDRC" => {
                        if meta.year.is_none() {
                            meta.year = parse_year_str(&text);
                        }
                    }
                    b"TLEN" => {
                        if meta.duration_sec <= 0.0 {
                            if let Ok(ms) = text.trim().parse::<f64>() {
                                if ms > 0.0 && ms < 86_400_000.0 {
                                    meta.duration_sec = ms / 1000.0;
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }
            b"APIC" => {
                if payload.len() < 8 {
                    continue;
                }
                let enc = payload[0];
                let rest = &payload[1..];
                let Some(mime_end) = rest.iter().position(|&b| b == 0) else {
                    continue;
                };
                if mime_end + 2 >= rest.len() {
                    continue;
                }
                let pic_type = rest[mime_end + 1];
                let desc_start = mime_end + 2;
                let desc_slice = &rest[desc_start..];
                let img_offset = match enc {
                    1 | 2 => {
                        // UTF-16 null terminator is 2 zero bytes on a 2-byte boundary
                        let mut k = 0usize;
                        let mut found = None;
                        while k + 1 < desc_slice.len() {
                            if desc_slice[k] == 0 && desc_slice[k + 1] == 0 {
                                found = Some(k + 2);
                                break;
                            }
                            k += 2;
                        }
                        found.or_else(|| find_embedded_image_start(desc_slice, 512))
                    }
                    _ => desc_slice
                        .iter()
                        .position(|&b| b == 0)
                        .map(|off| off + 1)
                        .or_else(|| find_embedded_image_start(desc_slice, 512)),
                };
                let Some(mut off) = img_offset else {
                    continue;
                };
                if off >= desc_slice.len() {
                    continue;
                }
                if !looks_like_image_bytes(&desc_slice[off..]) {
                    if let Some(fallback_off) = find_embedded_image_start(desc_slice, 512) {
                        off = fallback_off;
                    }
                }
                let img = &desc_slice[off..];
                if img.len() <= MAX_EMBEDDED_ART_BYTES && looks_like_image_bytes(img) {
                    if pic_type == 3 || (!has_front_cover && meta.embedded_artwork.is_none()) {
                        meta.embedded_artwork = Some(img.to_vec());
                        if pic_type == 3 {
                            has_front_cover = true;
                        }
                    }
                }
            }
            _ => {}
        }
    }

    if meta.artist.is_none() {
        meta.artist = fallback_artist;
    }

    Some(total_size)
}

#[derive(Clone, Copy, Debug)]
struct MpegFrameHeader {
    mpeg_version: u8, // 1, 2, or 25 (for 2.5)
    bitrate_kbps: u32,
    sample_rate: u32,
    channels: u32,
    samples_per_frame: u32,
    frame_len: usize,
}

fn parse_mpeg_frame_header(b: &[u8]) -> Option<MpegFrameHeader> {
    if b.len() < 4 || b[0] != 0xFF || (b[1] & 0xE0) != 0xE0 {
        return None;
    }
    let ver_bits = (b[1] >> 3) & 0x03;
    let layer_bits = (b[1] >> 1) & 0x03;
    let br_idx = ((b[2] >> 4) & 0x0F) as usize;
    let sr_idx = ((b[2] >> 2) & 0x03) as usize;
    let padding = ((b[2] >> 1) & 0x01) as usize;
    let ch_mode = (b[3] >> 6) & 0x03;

    if ver_bits == 1 || layer_bits == 0 || br_idx == 0 || br_idx == 15 || sr_idx == 3 {
        return None;
    }

    let mpeg_version = match ver_bits {
        3 => 1,
        2 => 2,
        0 => 25,
        _ => return None,
    };
    let layer = match layer_bits {
        3 => 1,
        2 => 2,
        1 => 3,
        _ => return None,
    };

    const SR_V1: [u32; 3] = [44100, 48000, 32000];
    const SR_V2: [u32; 3] = [22050, 24000, 16000];
    const SR_V25: [u32; 3] = [11025, 12000, 8000];
    let sample_rate = match mpeg_version {
        1 => SR_V1[sr_idx],
        2 => SR_V2[sr_idx],
        _ => SR_V25[sr_idx],
    };

    const BR_V1_L1: [u32; 16] = [
        0, 32, 64, 96, 128, 160, 192, 224, 256, 288, 320, 352, 384, 416, 448, 0,
    ];
    const BR_V1_L2: [u32; 16] = [
        0, 32, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320, 384, 0,
    ];
    const BR_V1_L3: [u32; 16] = [
        0, 32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320, 0,
    ];
    const BR_V2_L1: [u32; 16] = [
        0, 32, 48, 56, 64, 80, 96, 112, 128, 144, 160, 176, 192, 224, 256, 0,
    ];
    const BR_V2_L23: [u32; 16] = [
        0, 8, 16, 24, 32, 40, 48, 56, 64, 80, 96, 112, 128, 144, 160, 0,
    ];

    let bitrate_kbps = match (mpeg_version, layer) {
        (1, 1) => BR_V1_L1[br_idx],
        (1, 2) => BR_V1_L2[br_idx],
        (1, 3) => BR_V1_L3[br_idx],
        (_, 1) => BR_V2_L1[br_idx],
        (_, _) => BR_V2_L23[br_idx],
    };
    if bitrate_kbps == 0 {
        return None;
    }

    let samples_per_frame = match (mpeg_version, layer) {
        (_, 1) => 384,
        (_, 2) => 1152,
        (1, 3) => 1152,
        (_, 3) => 576,
        _ => 1152,
    };

    let frame_len = if layer == 1 {
        ((12 * (bitrate_kbps as usize * 1000) / sample_rate as usize) + padding) * 4
    } else if layer == 3 && mpeg_version != 1 {
        (72 * (bitrate_kbps as usize * 1000) / sample_rate as usize) + padding
    } else {
        (144 * (bitrate_kbps as usize * 1000) / sample_rate as usize) + padding
    };
    if frame_len < 24 {
        return None;
    }

    let channels = if ch_mode == 3 { 1 } else { 2 };
    Some(MpegFrameHeader {
        mpeg_version,
        bitrate_kbps,
        sample_rate,
        channels,
        samples_per_frame,
        frame_len,
    })
}

fn inspect_mp3_audio_stream(buf: &[u8], audio_bytes: u64, meta: &mut ParsedAudioMeta) {
    let limit = buf.len().saturating_sub(4);
    let mut i = 0usize;
    while i < limit {
        if buf[i] == 0xFF && (buf[i + 1] & 0xE0) == 0xE0 {
            if let Some(hdr) = parse_mpeg_frame_header(&buf[i..]) {
                // Verify Xing / Info / VBRI header inside first frame
                let xing_off = i + 4
                    + match (hdr.mpeg_version, hdr.channels) {
                        (1, 1) => 17,
                        (1, _) => 32,
                        (_, 1) => 9,
                        (_, _) => 17,
                    };
                if xing_off + 12 <= buf.len()
                    && (&buf[xing_off..xing_off + 4] == b"Xing"
                        || &buf[xing_off..xing_off + 4] == b"Info")
                {
                    let flags = u32::from_be_bytes([
                        buf[xing_off + 4],
                        buf[xing_off + 5],
                        buf[xing_off + 6],
                        buf[xing_off + 7],
                    ]);
                    meta.sample_rate = hdr.sample_rate;
                    meta.channels = hdr.channels;
                    meta.bitrate_kbps = hdr.bitrate_kbps;
                    if (flags & 0x01) != 0 && xing_off + 12 <= buf.len() {
                        let frames = u32::from_be_bytes([
                            buf[xing_off + 8],
                            buf[xing_off + 9],
                            buf[xing_off + 10],
                            buf[xing_off + 11],
                        ]);
                        if frames > 0 && hdr.sample_rate > 0 {
                            let dur =
                                (frames as f64 * hdr.samples_per_frame as f64) / hdr.sample_rate as f64;
                            meta.duration_sec = dur;
                            if audio_bytes > 0 && dur > 0.5 {
                                meta.bitrate_kbps =
                                    ((audio_bytes as f64 * 8.0) / (dur * 1000.0)).round() as u32;
                            }
                        }
                    }
                    return;
                }

                let vbri_off = i + 36;
                if vbri_off + 18 <= buf.len() && &buf[vbri_off..vbri_off + 4] == b"VBRI" {
                    let frames = u32::from_be_bytes([
                        buf[vbri_off + 14],
                        buf[vbri_off + 15],
                        buf[vbri_off + 16],
                        buf[vbri_off + 17],
                    ]);
                    meta.sample_rate = hdr.sample_rate;
                    meta.channels = hdr.channels;
                    meta.bitrate_kbps = hdr.bitrate_kbps;
                    if frames > 0 && hdr.sample_rate > 0 {
                        let dur =
                            (frames as f64 * hdr.samples_per_frame as f64) / hdr.sample_rate as f64;
                        meta.duration_sec = dur;
                        if audio_bytes > 0 && dur > 0.5 {
                            meta.bitrate_kbps =
                                ((audio_bytes as f64 * 8.0) / (dur * 1000.0)).round() as u32;
                        }
                    }
                    return;
                }

                // Confirm a second valid sync right after frame_len when buffer allows, or accept single frame
                let next_ok = if i + hdr.frame_len + 4 <= buf.len() {
                    parse_mpeg_frame_header(&buf[i + hdr.frame_len..]).is_some()
                } else {
                    true
                };
                if next_ok {
                    meta.sample_rate = hdr.sample_rate;
                    meta.channels = hdr.channels;
                    meta.bitrate_kbps = hdr.bitrate_kbps;
                    if meta.duration_sec <= 0.0 && audio_bytes > 0 && hdr.bitrate_kbps > 0 {
                        meta.duration_sec =
                            (audio_bytes as f64 * 8.0) / (hdr.bitrate_kbps as f64 * 1000.0);
                    }
                    return;
                }
            }
        }
        i += 1;
    }
}

fn parse_mp3_reader<R: Read + Seek>(reader: &mut R, file_size: u64) -> ParsedAudioMeta {
    let mut meta = ParsedAudioMeta {
        codec: "MP3".to_string(),
        ..Default::default()
    };

    let mut head10 = [0u8; 10];
    let mut audio_start = 0u64;
    if reader.read_exact(&mut head10).is_ok() && &head10[0..3] == b"ID3" {
        let tag_size = decode_synchsafe_u32([head10[6], head10[7], head10[8], head10[9]]) as usize;
        let to_read = (10usize.saturating_add(tag_size)).min(MAX_TAG_READ_BYTES);
        let mut tag_buf = vec![0u8; to_read];
        tag_buf[..10].copy_from_slice(&head10);
        let _ = reader.read_exact(&mut tag_buf[10..]);
        if let Some(total) = parse_id3v2_bytes(&tag_buf, &mut meta) {
            audio_start = total as u64;
        }
    }

    // Check optional 128-byte ID3v1 tail for fallback tags & accurate audio byte count
    let mut has_id3v1 = false;
    if file_size >= 128 && reader.seek(SeekFrom::End(-128)).is_ok() {
        let mut tail = [0u8; 128];
        if reader.read_exact(&mut tail).is_ok() && &tail[0..3] == b"TAG" {
            has_id3v1 = true;
            if meta.title.is_none() {
                meta.title = clean_tag_string(&decode_id3_text(0, &tail[3..33]));
            }
            if meta.artist.is_none() {
                meta.artist = clean_tag_string(&decode_id3_text(0, &tail[33..63]));
            }
            if meta.album.is_none() {
                meta.album = clean_tag_string(&decode_id3_text(0, &tail[63..93]));
            }
            if meta.year.is_none() {
                meta.year = parse_year_str(&decode_id3_text(0, &tail[93..97]));
            }
            if meta.track_number.is_none() && tail[125] == 0 && tail[126] > 0 {
                meta.track_number = Some(tail[126] as u32);
            }
        }
    }

    if reader.seek(SeekFrom::Start(audio_start)).is_ok() {
        let mut probe = vec![0u8; 65_536];
        let mut got = 0usize;
        while got < probe.len() {
            match reader.read(&mut probe[got..]) {
                Ok(0) | Err(_) => break,
                Ok(n) => got += n,
            }
        }
        probe.truncate(got);
        let audio_bytes = file_size
            .saturating_sub(audio_start)
            .saturating_sub(if has_id3v1 { 128 } else { 0 });
        inspect_mp3_audio_stream(&probe, audio_bytes, &mut meta);
    }

    meta
}

// --- FLAC Parser (STREAMINFO + VORBIS_COMMENT + PICTURE) ---

fn decode_base64_relaxed(raw: &str) -> Option<Vec<u8>> {
    let cleaned: String = raw
        .chars()
        .filter(|c| !c.is_ascii_whitespace() && *c != '\0')
        .collect();
    if cleaned.is_empty() {
        return None;
    }
    general_purpose::STANDARD
        .decode(cleaned.as_bytes())
        .or_else(|_| general_purpose::STANDARD_NO_PAD.decode(cleaned.trim_end_matches('=').as_bytes()))
        .ok()
}

fn parse_vorbis_comment_block(block: &[u8], meta: &mut ParsedAudioMeta) {
    if block.len() < 8 {
        return;
    }
    let vendor_len = u32::from_le_bytes([block[0], block[1], block[2], block[3]]) as usize;
    let mut pos = 4usize.saturating_add(vendor_len);
    if pos + 4 > block.len() {
        return;
    }
    let count = u32::from_le_bytes([block[pos], block[pos + 1], block[pos + 2], block[pos + 3]])
        as usize;
    pos += 4;

    let mut album_artist: Option<String> = None;
    let mut has_front_cover = false;
    for _ in 0..count.min(512) {
        if pos + 4 > block.len() {
            break;
        }
        let len =
            u32::from_le_bytes([block[pos], block[pos + 1], block[pos + 2], block[pos + 3]])
                as usize;
        pos += 4;
        if pos + len > block.len() {
            break;
        }
        let entry_bytes = &block[pos..pos + len];
        pos += len;
        let Some(eq_idx) = entry_bytes.iter().position(|&b| b == b'=') else {
            continue;
        };
        let key = String::from_utf8_lossy(&entry_bytes[..eq_idx])
            .trim()
            .to_ascii_uppercase();
        let val_bytes = &entry_bytes[eq_idx + 1..];
        match key.as_str() {
            "METADATA_BLOCK_PICTURE" => {
                if !has_front_cover && val_bytes.len() <= (MAX_EMBEDDED_ART_BYTES * 4 / 3) + 4096 {
                    if let Ok(b64_str) = std::str::from_utf8(val_bytes) {
                        if let Some(decoded) = decode_base64_relaxed(b64_str) {
                            if let Some((pic_type, img)) = parse_flac_picture_block(&decoded) {
                                if pic_type == 3 || meta.embedded_artwork.is_none() {
                                    meta.embedded_artwork = Some(img);
                                    if pic_type == 3 {
                                        has_front_cover = true;
                                    }
                                }
                            }
                        }
                    }
                }
            }
            "COVERART" => {
                if meta.embedded_artwork.is_none()
                    && val_bytes.len() <= (MAX_EMBEDDED_ART_BYTES * 4 / 3) + 4096
                {
                    if let Ok(b64_str) = std::str::from_utf8(val_bytes) {
                        if let Some(decoded) = decode_base64_relaxed(b64_str) {
                            if decoded.len() <= MAX_EMBEDDED_ART_BYTES
                                && looks_like_image_bytes(&decoded)
                            {
                                meta.embedded_artwork = Some(decoded);
                            }
                        }
                    }
                }
            }
            _ => {
                let v = String::from_utf8_lossy(val_bytes);
                match key.as_str() {
                    "TITLE" => {
                        if let Some(s) = clean_tag_string(&v) {
                            meta.title = Some(s);
                        }
                    }
                    "ARTIST" => {
                        if let Some(s) = clean_tag_string(&v) {
                            meta.artist = Some(s);
                        }
                    }
                    "ALBUMARTIST" | "ALBUM ARTIST" => {
                        if let Some(s) = clean_tag_string(&v) {
                            album_artist = Some(s);
                        }
                    }
                    "ALBUM" => {
                        if let Some(s) = clean_tag_string(&v) {
                            meta.album = Some(s);
                        }
                    }
                    "TRACKNUMBER" | "TRACK" => {
                        if let Some(n) = parse_track_number_str(&v) {
                            meta.track_number = Some(n);
                        }
                    }
                    "DATE" | "YEAR" => {
                        if meta.year.is_none() {
                            meta.year = parse_year_str(&v);
                        }
                    }
                    _ => {}
                }
            }
        }
    }
    if meta.artist.is_none() {
        meta.artist = album_artist;
    }
}

fn parse_flac_picture_block(block: &[u8]) -> Option<(u32, Vec<u8>)> {
    if block.len() < 32 {
        return None;
    }
    let pic_type = u32::from_be_bytes([block[0], block[1], block[2], block[3]]);
    let mime_len = u32::from_be_bytes([block[4], block[5], block[6], block[7]]) as usize;
    let mut pos = 8usize.saturating_add(mime_len);
    if pos + 4 > block.len() {
        return None;
    }
    let desc_len =
        u32::from_be_bytes([block[pos], block[pos + 1], block[pos + 2], block[pos + 3]]) as usize;
    pos = pos.saturating_add(4).saturating_add(desc_len);
    // width(4) + height(4) + color_depth(4) + indexed_colors(4) + data_len(4) = 20 bytes
    if pos + 20 > block.len() {
        return None;
    }
    pos += 16;
    let data_len =
        u32::from_be_bytes([block[pos], block[pos + 1], block[pos + 2], block[pos + 3]]) as usize;
    pos += 4;
    if data_len == 0 || data_len > MAX_EMBEDDED_ART_BYTES || pos + data_len > block.len() {
        return None;
    }
    let img = &block[pos..pos + data_len];
    if looks_like_image_bytes(img) {
        Some((pic_type, img.to_vec()))
    } else {
        None
    }
}

fn parse_flac_reader<R: Read + Seek>(reader: &mut R, file_size: u64) -> ParsedAudioMeta {
    let mut meta = ParsedAudioMeta {
        codec: "FLAC".to_string(),
        ..Default::default()
    };
    push_unique_trait(&mut meta.audio_traits, "lossless");

    let mut magic = [0u8; 4];
    if reader.read_exact(&mut magic).is_err() {
        return meta;
    }

    // Handle optional leading ID3v2 tag before `fLaC`
    if &magic[0..3] == b"ID3" {
        let mut rest6 = [0u8; 6];
        if reader.read_exact(&mut rest6).is_ok() {
            let tag_size = decode_synchsafe_u32([rest6[2], rest6[3], rest6[4], rest6[5]]) as usize;
            let to_read = (10usize.saturating_add(tag_size)).min(MAX_TAG_READ_BYTES);
            let mut buf = vec![0u8; to_read];
            buf[0..4].copy_from_slice(&magic);
            buf[4..10].copy_from_slice(&rest6);
            let _ = reader.read_exact(&mut buf[10..]);
            let _ = parse_id3v2_bytes(&buf, &mut meta);
            let _ = reader.seek(SeekFrom::Start(10u64.saturating_add(tag_size as u64)));
            if reader.read_exact(&mut magic).is_err() {
                return meta;
            }
        }
    }

    if &magic != b"fLaC" {
        return meta;
    }

    let mut has_front_cover = false;
    for _ in 0..128 {
        let mut hdr = [0u8; 4];
        if reader.read_exact(&mut hdr).is_err() {
            break;
        }
        let is_last = (hdr[0] & 0x80) != 0;
        let block_type = hdr[0] & 0x7F;
        let block_len = ((hdr[1] as usize) << 16) | ((hdr[2] as usize) << 8) | (hdr[3] as usize);

        match block_type {
            // STREAMINFO
            0 if block_len >= 18 && block_len <= 4096 => {
                let mut block = vec![0u8; block_len];
                if reader.read_exact(&mut block).is_err() {
                    break;
                }
                let packed = u64::from_be_bytes([
                    block[10], block[11], block[12], block[13], block[14], block[15], block[16],
                    block[17],
                ]);
                let sample_rate = ((packed >> 44) & 0xFFFFF) as u32;
                let channels = (((packed >> 41) & 0x07) as u32) + 1;
                let bit_depth = (((packed >> 36) & 0x1F) as u32) + 1;
                let total_samples = packed & 0x000F_FFFF_FFFF;

                meta.sample_rate = sample_rate;
                meta.channels = channels;
                meta.bit_depth = bit_depth;
                if sample_rate > 0 && total_samples > 0 {
                    meta.duration_sec = total_samples as f64 / sample_rate as f64;
                    if file_size > 0 && meta.duration_sec > 0.1 {
                        meta.bitrate_kbps = ((file_size as f64 * 8.0)
                            / (meta.duration_sec * 1000.0))
                            .round() as u32;
                    }
                }
                if sample_rate > 48_000 || bit_depth >= 24 {
                    push_unique_trait(&mut meta.audio_traits, "hi-res-lossless");
                }
            }
            // VORBIS_COMMENT (allow up to MAX_TAG_READ_BYTES for base64 METADATA_BLOCK_PICTURE)
            4 if block_len <= MAX_TAG_READ_BYTES => {
                let mut block = vec![0u8; block_len];
                if reader.read_exact(&mut block).is_err() {
                    break;
                }
                parse_vorbis_comment_block(&block, &mut meta);
            }
            // PICTURE
            6 if block_len <= MAX_TAG_READ_BYTES && !has_front_cover => {
                let mut block = vec![0u8; block_len];
                if reader.read_exact(&mut block).is_err() {
                    break;
                }
                if let Some((pic_type, img)) = parse_flac_picture_block(&block) {
                    if pic_type == 3 || meta.embedded_artwork.is_none() {
                        meta.embedded_artwork = Some(img);
                        if pic_type == 3 {
                            has_front_cover = true;
                        }
                    }
                }
            }
            _ => {
                if reader.seek(SeekFrom::Current(block_len as i64)).is_err() {
                    break;
                }
            }
        }

        if is_last {
            break;
        }
    }

    meta
}

// --- MP4 / M4A / ALAC Parser ---

fn parse_mp4_ilst(data: &[u8], meta: &mut ParsedAudioMeta) {
    let mut pos = 0usize;
    let mut album_artist: Option<String> = None;

    while pos + 8 <= data.len() {
        let size = u32::from_be_bytes([data[pos], data[pos + 1], data[pos + 2], data[pos + 3]])
            as usize;
        let atom = &data[pos + 4..pos + 8];
        if size < 8 || pos + size > data.len() {
            break;
        }
        let body = &data[pos + 8..pos + size];
        pos += size;

        // Walk child boxes looking for `data`
        let mut cpos = 0usize;
        while cpos + 8 <= body.len() {
            let csize32 = u32::from_be_bytes([
                body[cpos],
                body[cpos + 1],
                body[cpos + 2],
                body[cpos + 3],
            ]) as usize;
            let catom = &body[cpos + 4..cpos + 8];
            let (chdr_len, csize) = if csize32 == 1 && cpos + 16 <= body.len() {
                let s64 = u64::from_be_bytes([
                    body[cpos + 8],
                    body[cpos + 9],
                    body[cpos + 10],
                    body[cpos + 11],
                    body[cpos + 12],
                    body[cpos + 13],
                    body[cpos + 14],
                    body[cpos + 15],
                ]) as usize;
                (16usize, s64)
            } else {
                (8usize, csize32)
            };
            if csize < chdr_len || cpos + csize > body.len() {
                break;
            }
            if catom == b"data" && csize >= chdr_len + 8 {
                let data_hdr = cpos + chdr_len;
                let type_ind = u32::from_be_bytes([
                    body[data_hdr],
                    body[data_hdr + 1],
                    body[data_hdr + 2],
                    body[data_hdr + 3],
                ]);
                let payload = &body[data_hdr + 8..cpos + csize];
                match atom {
                    b"\xA9nam" => {
                        if let Some(s) = clean_tag_string(&String::from_utf8_lossy(payload)) {
                            meta.title = Some(s);
                        }
                    }
                    b"\xA9ART" => {
                        if let Some(s) = clean_tag_string(&String::from_utf8_lossy(payload)) {
                            meta.artist = Some(s);
                        }
                    }
                    b"aART" => {
                        if let Some(s) = clean_tag_string(&String::from_utf8_lossy(payload)) {
                            album_artist = Some(s);
                        }
                    }
                    b"\xA9alb" => {
                        if let Some(s) = clean_tag_string(&String::from_utf8_lossy(payload)) {
                            meta.album = Some(s);
                        }
                    }
                    b"\xA9day" => {
                        if let Some(s) = parse_year_str(&String::from_utf8_lossy(payload)) {
                            meta.year = Some(s);
                        }
                    }
                    b"trkn" => {
                        if payload.len() >= 4 {
                            let n = u16::from_be_bytes([payload[2], payload[3]]) as u32;
                            if n > 0 {
                                meta.track_number = Some(n);
                            }
                        }
                    }
                    b"covr" => {
                        if meta.embedded_artwork.is_none()
                            && payload.len() <= MAX_EMBEDDED_ART_BYTES
                            && looks_like_image_bytes(payload)
                            && matches!(type_ind, 0 | 13 | 14 | 27)
                        {
                            meta.embedded_artwork = Some(payload.to_vec());
                        }
                    }
                    _ => {}
                }
            }
            cpos += csize;
        }
    }

    if meta.artist.is_none() {
        meta.artist = album_artist;
    }
}

fn parse_mp4_moov_bytes(moov: &[u8], meta: &mut ParsedAudioMeta) {
    fn walk_boxes(buf: &[u8], depth: usize, meta: &mut ParsedAudioMeta) {
        if depth > 8 {
            return;
        }
        let mut pos = 0usize;
        while pos + 8 <= buf.len() {
            let size32 =
                u32::from_be_bytes([buf[pos], buf[pos + 1], buf[pos + 2], buf[pos + 3]]) as usize;
            let atom = &buf[pos + 4..pos + 8];
            let (hdr_len, box_size) = if size32 == 1 {
                if pos + 16 > buf.len() {
                    break;
                }
                let s64 = u64::from_be_bytes([
                    buf[pos + 8],
                    buf[pos + 9],
                    buf[pos + 10],
                    buf[pos + 11],
                    buf[pos + 12],
                    buf[pos + 13],
                    buf[pos + 14],
                    buf[pos + 15],
                ]) as usize;
                (16usize, s64)
            } else if size32 == 0 {
                (8usize, buf.len().saturating_sub(pos))
            } else {
                (8usize, size32)
            };
            if box_size < hdr_len || pos + box_size > buf.len() {
                break;
            }
            let body = &buf[pos + hdr_len..pos + box_size];
            pos += box_size;

            match atom {
                b"mvhd" => {
                    if !body.is_empty() {
                        let ver = body[0];
                        if ver == 0 && body.len() >= 20 {
                            let timescale =
                                u32::from_be_bytes([body[12], body[13], body[14], body[15]]);
                            let dur =
                                u32::from_be_bytes([body[16], body[17], body[18], body[19]]);
                            if timescale > 0 && dur > 0 {
                                meta.duration_sec = dur as f64 / timescale as f64;
                            }
                        } else if ver == 1 && body.len() >= 32 {
                            let timescale =
                                u32::from_be_bytes([body[20], body[21], body[22], body[23]]);
                            let dur = u64::from_be_bytes([
                                body[24], body[25], body[26], body[27], body[28], body[29],
                                body[30], body[31],
                            ]);
                            if timescale > 0 && dur > 0 {
                                meta.duration_sec = dur as f64 / timescale as f64;
                            }
                        }
                    }
                }
                b"trak" | b"mdia" | b"minf" | b"stbl" | b"udta" => {
                    walk_boxes(body, depth + 1, meta);
                }
                b"meta" => {
                    // Standard MP4 `meta` FullBox has 4 bytes version/flags before child boxes;
                    // tolerate non-standard encoders that omit the 4 bytes.
                    if body.len() > 8 {
                        let skip4_looks_valid = body.len() >= 12
                            && body[8..12]
                                .iter()
                                .all(|b| b.is_ascii_alphanumeric() || *b == b' ');
                        if skip4_looks_valid {
                            walk_boxes(&body[4..], depth + 1, meta);
                        } else {
                            walk_boxes(body, depth + 1, meta);
                        }
                    }
                }
                b"ilst" => {
                    parse_mp4_ilst(body, meta);
                }
                b"stsd" => {
                    // FullBox: 4 bytes ver/flags + 4 bytes entry_count
                    if body.len() >= 16 {
                        let entries = &body[8..];
                        let mut epos = 0usize;
                        while epos + 8 <= entries.len() {
                            let esize = u32::from_be_bytes([
                                entries[epos],
                                entries[epos + 1],
                                entries[epos + 2],
                                entries[epos + 3],
                            ]) as usize;
                            let eatom = &entries[epos + 4..epos + 8];
                            if esize < 8 || epos + esize > entries.len() {
                                break;
                            }
                            let ebody = &entries[epos + 8..epos + esize];
                            epos += esize;

                            // AudioSampleEntry standard header is 28 bytes inside ebody
                            if ebody.len() >= 28 {
                                let ch = u16::from_be_bytes([ebody[16], ebody[17]]) as u32;
                                let bits = u16::from_be_bytes([ebody[18], ebody[19]]) as u32;
                                let sr = u32::from_be_bytes([
                                    ebody[24], ebody[25], ebody[26], ebody[27],
                                ]) >> 16;
                                if ch > 0 && meta.channels == 0 {
                                    meta.channels = ch;
                                }
                                if sr > 0 && meta.sample_rate == 0 {
                                    meta.sample_rate = sr;
                                }
                                if bits > 0 && meta.bit_depth == 0 {
                                    meta.bit_depth = bits;
                                }
                            }

                            match eatom {
                                b"alac" => {
                                    meta.codec = "ALAC".to_string();
                                    push_unique_trait(&mut meta.audio_traits, "lossless");
                                    // Inspect nested ALACSpecificConfig (`alac` child box after 28-byte header)
                                    if ebody.len() >= 28 + 36 {
                                        let inner = &ebody[28..];
                                        if inner.len() >= 36 && &inner[4..8] == b"alac" {
                                            // FullBox header 12 bytes -> ALACSpecificConfig(24 bytes)
                                            let cfg = &inner[12..];
                                            if cfg.len() >= 24 {
                                                let bd = cfg[5] as u32;
                                                let ch = cfg[9] as u32;
                                                let sr = u32::from_be_bytes([
                                                    cfg[20], cfg[21], cfg[22], cfg[23],
                                                ]);
                                                if bd > 0 {
                                                    meta.bit_depth = bd;
                                                }
                                                if ch > 0 {
                                                    meta.channels = ch;
                                                }
                                                if sr > 0 {
                                                    meta.sample_rate = sr;
                                                }
                                            }
                                        }
                                    }
                                    if meta.sample_rate > 48_000 || meta.bit_depth >= 24 {
                                        push_unique_trait(
                                            &mut meta.audio_traits,
                                            "hi-res-lossless",
                                        );
                                    }
                                }
                                b"fLaC" => {
                                    meta.codec = "FLAC".to_string();
                                    push_unique_trait(&mut meta.audio_traits, "lossless");
                                    if meta.sample_rate > 48_000 || meta.bit_depth >= 24 {
                                        push_unique_trait(
                                            &mut meta.audio_traits,
                                            "hi-res-lossless",
                                        );
                                    }
                                }
                                b"mp4a" => {
                                    if meta.codec.is_empty() {
                                        meta.codec = "AAC".to_string();
                                    }
                                }
                                b"Opus" => {
                                    meta.codec = "Opus".to_string();
                                }
                                _ => {}
                            }
                        }
                    }
                }
                _ => {}
            }
        }
    }

    walk_boxes(moov, 0, meta);
}

fn parse_mp4_reader<R: Read + Seek>(reader: &mut R, file_size: u64) -> ParsedAudioMeta {
    let mut meta = ParsedAudioMeta {
        codec: "AAC".to_string(),
        ..Default::default()
    };

    let mut pos = 0u64;
    for _ in 0..256 {
        if pos + 8 > file_size {
            break;
        }
        if reader.seek(SeekFrom::Start(pos)).is_err() {
            break;
        }
        let mut hdr = [0u8; 8];
        if reader.read_exact(&mut hdr).is_err() {
            break;
        }
        let size32 = u32::from_be_bytes([hdr[0], hdr[1], hdr[2], hdr[3]]) as u64;
        let atom = [hdr[4], hdr[5], hdr[6], hdr[7]];
        let (hdr_len, box_size) = if size32 == 1 {
            let mut ext = [0u8; 8];
            if reader.read_exact(&mut ext).is_err() {
                break;
            }
            (16u64, u64::from_be_bytes(ext))
        } else if size32 == 0 {
            (8u64, file_size.saturating_sub(pos))
        } else {
            (8u64, size32)
        };
        if box_size < hdr_len {
            break;
        }

        if &atom == b"moov" {
            let body_len = (box_size - hdr_len) as usize;
            if body_len > 0 && body_len <= MAX_TAG_READ_BYTES {
                let mut moov = vec![0u8; body_len];
                if reader.read_exact(&mut moov).is_ok() {
                    parse_mp4_moov_bytes(&moov, &mut meta);
                }
            }
            break;
        }

        pos = pos.saturating_add(box_size);
    }

    if meta.duration_sec > 0.1 && file_size > 0 && meta.bitrate_kbps == 0 {
        meta.bitrate_kbps = ((file_size as f64 * 8.0) / (meta.duration_sec * 1000.0)).round() as u32;
    }

    meta
}

// --- WAV Parser (fmt + data + LIST/INFO + optional ID3 chunk) ---

fn parse_wav_reader<R: Read + Seek>(reader: &mut R, file_size: u64) -> ParsedAudioMeta {
    let mut meta = ParsedAudioMeta {
        codec: "WAV".to_string(),
        ..Default::default()
    };
    push_unique_trait(&mut meta.audio_traits, "lossless");

    let mut riff = [0u8; 12];
    if reader.read_exact(&mut riff).is_err() {
        return meta;
    }
    if &riff[0..4] != b"RIFF" || &riff[8..12] != b"WAVE" {
        return meta;
    }

    let mut byte_rate = 0u32;
    let mut data_size = 0u64;
    let mut pos = 12u64;

    for _ in 0..256 {
        if pos + 8 > file_size {
            break;
        }
        if reader.seek(SeekFrom::Start(pos)).is_err() {
            break;
        }
        let mut chdr = [0u8; 8];
        if reader.read_exact(&mut chdr).is_err() {
            break;
        }
        let cid = [chdr[0], chdr[1], chdr[2], chdr[3]];
        let csize = u32::from_le_bytes([chdr[4], chdr[5], chdr[6], chdr[7]]) as u64;
        let data_pos = pos + 8;
        let padded = csize.saturating_add(csize & 1);
        pos = data_pos.saturating_add(padded);

        match &cid {
            b"fmt " if csize >= 16 && csize <= 4096 => {
                let mut fmt = vec![0u8; csize as usize];
                if reader.read_exact(&mut fmt).is_ok() {
                    let audio_fmt = u16::from_le_bytes([fmt[0], fmt[1]]);
                    let channels = u16::from_le_bytes([fmt[2], fmt[3]]) as u32;
                    let sample_rate = u32::from_le_bytes([fmt[4], fmt[5], fmt[6], fmt[7]]);
                    byte_rate = u32::from_le_bytes([fmt[8], fmt[9], fmt[10], fmt[11]]);
                    let mut bits = u16::from_le_bytes([fmt[14], fmt[15]]) as u32;
                    if audio_fmt == 0xFFFE && fmt.len() >= 20 {
                        let valid_bits = u16::from_le_bytes([fmt[18], fmt[19]]) as u32;
                        if valid_bits > 0 {
                            bits = valid_bits;
                        }
                    }
                    meta.channels = channels;
                    meta.sample_rate = sample_rate;
                    meta.bit_depth = bits;
                    if byte_rate > 0 {
                        meta.bitrate_kbps = (byte_rate * 8) / 1000;
                    }
                    if sample_rate > 48_000 || bits >= 24 {
                        push_unique_trait(&mut meta.audio_traits, "hi-res-lossless");
                    }
                }
            }
            b"data" => {
                data_size = csize;
            }
            b"LIST" if csize >= 4 && csize <= 1024 * 1024 => {
                let mut list = vec![0u8; csize as usize];
                if reader.read_exact(&mut list).is_ok() && &list[0..4] == b"INFO" {
                    let mut ipos = 4usize;
                    while ipos + 8 <= list.len() {
                        let sub_id = &list[ipos..ipos + 4];
                        let sub_sz = u32::from_le_bytes([
                            list[ipos + 4],
                            list[ipos + 5],
                            list[ipos + 6],
                            list[ipos + 7],
                        ]) as usize;
                        ipos += 8;
                        if ipos + sub_sz > list.len() {
                            break;
                        }
                        let val = String::from_utf8_lossy(&list[ipos..ipos + sub_sz]);
                        match sub_id {
                            b"INAM" => {
                                if let Some(s) = clean_tag_string(&val) {
                                    meta.title = Some(s);
                                }
                            }
                            b"IART" => {
                                if let Some(s) = clean_tag_string(&val) {
                                    meta.artist = Some(s);
                                }
                            }
                            b"IPRD" => {
                                if let Some(s) = clean_tag_string(&val) {
                                    meta.album = Some(s);
                                }
                            }
                            b"ICRD" => {
                                if meta.year.is_none() {
                                    meta.year = parse_year_str(&val);
                                }
                            }
                            b"ITRK" | b"IPRT" => {
                                if meta.track_number.is_none() {
                                    meta.track_number = parse_track_number_str(&val);
                                }
                            }
                            _ => {}
                        }
                        ipos += sub_sz + (sub_sz & 1);
                    }
                }
            }
            b"id3 " | b"ID3 " | b"ID32" if csize >= 10 && csize <= MAX_TAG_READ_BYTES as u64 => {
                let mut id3_buf = vec![0u8; csize as usize];
                if reader.read_exact(&mut id3_buf).is_ok() {
                    let _ = parse_id3v2_bytes(&id3_buf, &mut meta);
                }
            }
            _ => {}
        }
    }

    if data_size > 0 {
        if byte_rate > 0 {
            meta.duration_sec = data_size as f64 / byte_rate as f64;
        } else if meta.sample_rate > 0 && meta.channels > 0 && meta.bit_depth >= 8 {
            let calc_br =
                meta.sample_rate as f64 * meta.channels as f64 * (meta.bit_depth as f64 / 8.0);
            if calc_br > 0.0 {
                meta.duration_sec = data_size as f64 / calc_br;
            }
        }
    }

    meta
}

// --- Ogg (Vorbis / Opus) Reader with Multi-Page Comment & Picture Reassembly ---

fn parse_ogg_reader<R: Read + Seek>(reader: &mut R, file_size: u64, ext: &str) -> ParsedAudioMeta {
    let mut meta = ParsedAudioMeta {
        codec: if ext == "opus" {
            "Opus".to_string()
        } else {
            "Vorbis".to_string()
        },
        ..Default::default()
    };

    // Reassemble logical Ogg packets across OggS pages up to MAX_TAG_READ_BYTES so multi-page
    // Vorbis/Opus comment packets carrying base64 `METADATA_BLOCK_PICTURE` parse completely.
    let mut cur_packet: Vec<u8> = Vec::new();
    let mut packets_seen = 0usize;
    let mut total_read = 0usize;
    let mut valid_ogg = false;
    let mut parsed_comment = false;

    for _ in 0..512 {
        if total_read >= MAX_TAG_READ_BYTES || packets_seen >= 3 {
            break;
        }
        let mut hdr = [0u8; 27];
        if reader.read_exact(&mut hdr).is_err() {
            break;
        }
        if &hdr[0..4] != b"OggS" {
            break;
        }
        valid_ogg = true;
        let seg_count = hdr[26] as usize;
        let mut lacing = vec![0u8; seg_count];
        if reader.read_exact(&mut lacing).is_err() {
            break;
        }
        let page_payload_len: usize = lacing.iter().map(|&b| b as usize).sum();
        if total_read.saturating_add(page_payload_len) > MAX_TAG_READ_BYTES {
            break;
        }
        let mut page_data = vec![0u8; page_payload_len];
        if reader.read_exact(&mut page_data).is_err() {
            break;
        }
        total_read += 27 + seg_count + page_payload_len;

        let mut offset = 0usize;
        for &seg_len_u8 in &lacing {
            let seg_len = seg_len_u8 as usize;
            if offset + seg_len > page_data.len() {
                break;
            }
            if cur_packet.len().saturating_add(seg_len) <= MAX_TAG_READ_BYTES {
                cur_packet.extend_from_slice(&page_data[offset..offset + seg_len]);
            }
            offset += seg_len;
            if seg_len < 255 {
                packets_seen += 1;
                if cur_packet.starts_with(b"\x01vorbis") && cur_packet.len() >= 16 {
                    meta.channels = cur_packet[11] as u32;
                    meta.sample_rate = u32::from_le_bytes([
                        cur_packet[12],
                        cur_packet[13],
                        cur_packet[14],
                        cur_packet[15],
                    ]);
                } else if cur_packet.starts_with(b"OpusHead") && cur_packet.len() >= 16 {
                    meta.codec = "Opus".to_string();
                    meta.channels = cur_packet[9] as u32;
                    meta.sample_rate = 48_000;
                } else if cur_packet.starts_with(b"\x03vorbis") {
                    parse_vorbis_comment_block(&cur_packet[7..], &mut meta);
                    parsed_comment = true;
                } else if cur_packet.starts_with(b"OpusTags") {
                    parse_vorbis_comment_block(&cur_packet[8..], &mut meta);
                    parsed_comment = true;
                }
                cur_packet.clear();
                if packets_seen >= 3 {
                    break;
                }
            }
        }
    }

    // Fallback raw header probe when page lacing is non-standard or truncated
    if (!valid_ogg || !parsed_comment) && reader.seek(SeekFrom::Start(0)).is_ok() {
        let mut head = vec![0u8; (file_size as usize).min(65_536)];
        let got = reader.read(&mut head).unwrap_or(0);
        head.truncate(got);
        if got >= 32 && &head[0..4] == b"OggS" {
            if meta.sample_rate == 0 {
                if let Some(pos) = head.windows(7).position(|w| w == b"\x01vorbis") {
                    if pos + 16 <= head.len() {
                        meta.channels = head[pos + 11] as u32;
                        meta.sample_rate = u32::from_le_bytes([
                            head[pos + 12],
                            head[pos + 13],
                            head[pos + 14],
                            head[pos + 15],
                        ]);
                    }
                } else if let Some(pos) = head.windows(8).position(|w| w == b"OpusHead") {
                    if pos + 16 <= head.len() {
                        meta.codec = "Opus".to_string();
                        meta.channels = head[pos + 9] as u32;
                        meta.sample_rate = 48_000;
                    }
                }
            }
            if !parsed_comment {
                if let Some(pos) = head.windows(7).position(|w| w == b"\x03vorbis") {
                    parse_vorbis_comment_block(&head[pos + 7..], &mut meta);
                } else if let Some(pos) = head.windows(8).position(|w| w == b"OpusTags") {
                    parse_vorbis_comment_block(&head[pos + 8..], &mut meta);
                }
            }
        } else if !valid_ogg {
            return meta;
        }
    }

    // Estimate exact duration from last OggS page granule position
    let tail_len = (file_size as usize).min(65_536);
    if tail_len >= 27 && reader.seek(SeekFrom::End(-(tail_len as i64))).is_ok() {
        let mut tail = vec![0u8; tail_len];
        if let Ok(n) = reader.read(&mut tail) {
            tail.truncate(n);
            let mut last_granule: u64 = 0;
            let mut idx = 0usize;
            while idx + 14 <= tail.len() {
                if &tail[idx..idx + 4] == b"OggS" {
                    let g = u64::from_le_bytes([
                        tail[idx + 6],
                        tail[idx + 7],
                        tail[idx + 8],
                        tail[idx + 9],
                        tail[idx + 10],
                        tail[idx + 11],
                        tail[idx + 12],
                        tail[idx + 13],
                    ]);
                    if g != u64::MAX && g > last_granule {
                        last_granule = g;
                    }
                    idx += 27;
                } else {
                    idx += 1;
                }
            }
            let sr = if meta.codec == "Opus" {
                48_000
            } else {
                meta.sample_rate
            };
            if sr > 0 && last_granule > 0 {
                meta.duration_sec = last_granule as f64 / sr as f64;
                if meta.duration_sec > 0.1 {
                    meta.bitrate_kbps =
                        ((file_size as f64 * 8.0) / (meta.duration_sec * 1000.0)).round() as u32;
                }
            }
        }
    }

    meta
}

// --- AIFF / AIFC Parser (COMM + NAME/AUTH + ID3 chunk) ---

fn decode_ieee_extended_80(b: &[u8]) -> f64 {
    if b.len() < 10 {
        return 0.0;
    }
    let sign = if (b[0] & 0x80) != 0 { -1.0 } else { 1.0 };
    let exp = (((b[0] & 0x7F) as i32) << 8) | (b[1] as i32);
    let mant = u64::from_be_bytes([b[2], b[3], b[4], b[5], b[6], b[7], b[8], b[9]]);
    if exp == 0 && mant == 0 {
        return 0.0;
    }
    if exp == 0x7FFF {
        return 0.0;
    }
    let f = (mant as f64) * 2.0f64.powi(exp - 16383 - 63);
    sign * f
}

fn parse_aiff_reader<R: Read + Seek>(reader: &mut R, file_size: u64) -> ParsedAudioMeta {
    let mut meta = ParsedAudioMeta {
        codec: "AIFF".to_string(),
        ..Default::default()
    };
    push_unique_trait(&mut meta.audio_traits, "lossless");

    let mut form = [0u8; 12];
    if reader.read_exact(&mut form).is_err() {
        return meta;
    }
    if &form[0..4] != b"FORM" || (&form[8..12] != b"AIFF" && &form[8..12] != b"AIFC") {
        return meta;
    }

    let mut pos = 12u64;
    for _ in 0..256 {
        if pos + 8 > file_size {
            break;
        }
        if reader.seek(SeekFrom::Start(pos)).is_err() {
            break;
        }
        let mut chdr = [0u8; 8];
        if reader.read_exact(&mut chdr).is_err() {
            break;
        }
        let cid = [chdr[0], chdr[1], chdr[2], chdr[3]];
        let csize = u32::from_be_bytes([chdr[4], chdr[5], chdr[6], chdr[7]]) as u64;
        let data_pos = pos + 8;
        let padded = csize.saturating_add(csize & 1);
        pos = data_pos.saturating_add(padded);

        match &cid {
            b"COMM" if csize >= 18 && csize <= 4096 => {
                let mut comm = vec![0u8; csize as usize];
                if reader.read_exact(&mut comm).is_ok() {
                    let channels = u16::from_be_bytes([comm[0], comm[1]]) as u32;
                    let num_frames = u32::from_be_bytes([comm[2], comm[3], comm[4], comm[5]]) as u64;
                    let bit_depth = u16::from_be_bytes([comm[6], comm[7]]) as u32;
                    let sr = decode_ieee_extended_80(&comm[8..18]).round() as u32;
                    meta.channels = channels;
                    meta.bit_depth = bit_depth;
                    meta.sample_rate = sr;
                    if sr > 0 && num_frames > 0 {
                        meta.duration_sec = num_frames as f64 / sr as f64;
                        if file_size > 0 && meta.duration_sec > 0.1 {
                            meta.bitrate_kbps =
                                ((file_size as f64 * 8.0) / (meta.duration_sec * 1000.0)).round()
                                    as u32;
                        }
                    }
                    if sr > 48_000 || bit_depth >= 24 {
                        push_unique_trait(&mut meta.audio_traits, "hi-res-lossless");
                    }
                }
            }
            b"NAME" if csize > 0 && csize <= 65_536 => {
                let mut buf = vec![0u8; csize as usize];
                if reader.read_exact(&mut buf).is_ok() && meta.title.is_none() {
                    meta.title = clean_tag_string(&String::from_utf8_lossy(&buf));
                }
            }
            b"AUTH" if csize > 0 && csize <= 65_536 => {
                let mut buf = vec![0u8; csize as usize];
                if reader.read_exact(&mut buf).is_ok() && meta.artist.is_none() {
                    meta.artist = clean_tag_string(&String::from_utf8_lossy(&buf));
                }
            }
            b"ID3 " | b"id3 " | b"ID32" if csize >= 10 && csize <= MAX_TAG_READ_BYTES as u64 => {
                let mut id3_buf = vec![0u8; csize as usize];
                if reader.read_exact(&mut id3_buf).is_ok() {
                    let _ = parse_id3v2_bytes(&id3_buf, &mut meta);
                }
            }
            _ => {}
        }
    }

    meta
}

fn parse_audio_file_metadata(path: &Path, ext: &str, file_size: u64) -> ParsedAudioMeta {
    let Ok(mut file) = fs::File::open(path) else {
        return ParsedAudioMeta {
            codec: codec_from_ext(ext),
            ..Default::default()
        };
    };
    match ext {
        "mp3" => parse_mp3_reader(&mut file, file_size),
        "flac" => parse_flac_reader(&mut file, file_size),
        "m4a" | "mp4" | "alac" | "m4b" => parse_mp4_reader(&mut file, file_size),
        "wav" => parse_wav_reader(&mut file, file_size),
        "aif" | "aiff" => parse_aiff_reader(&mut file, file_size),
        "ogg" | "opus" => parse_ogg_reader(&mut file, file_size, ext),
        "aac" => {
            let mut meta = parse_mp3_reader(&mut file, file_size);
            meta.codec = "AAC".to_string();
            meta
        }
        _ => {
            // Sniff container magic bytes when extension is missing or non-standard
            let mut magic = [0u8; 12];
            let n = file.read(&mut magic).unwrap_or(0);
            let _ = file.seek(SeekFrom::Start(0));
            if n >= 4 && &magic[..4] == b"fLaC" {
                parse_flac_reader(&mut file, file_size)
            } else if n >= 12 && &magic[..4] == b"RIFF" && &magic[8..12] == b"WAVE" {
                parse_wav_reader(&mut file, file_size)
            } else if n >= 12
                && &magic[..4] == b"FORM"
                && (&magic[8..12] == b"AIFF" || &magic[8..12] == b"AIFC")
            {
                parse_aiff_reader(&mut file, file_size)
            } else if n >= 8 && &magic[4..8] == b"ftyp" {
                parse_mp4_reader(&mut file, file_size)
            } else if n >= 3 && (&magic[..3] == b"ID3" || (magic[0] == 0xFF && (magic[1] & 0xE0) == 0xE0)) {
                parse_mp3_reader(&mut file, file_size)
            } else if n >= 4 && &magic[..4] == b"OggS" {
                parse_ogg_reader(&mut file, file_size, ext)
            } else {
                ParsedAudioMeta {
                    codec: codec_from_ext(ext),
                    ..Default::default()
                }
            }
        }
    }
}

/// Extracts real embedded tags (ID3v2/ID3v1, FLAC Vorbis/STREAMINFO, MP4/M4A `ilst`/`mvhd`,
/// WAV `fmt `/`data`/`LIST/INFO`/`ID3`, AIFF `COMM`/`ID3`, Ogg/Opus), duration, artwork URL,
/// and audio traits from a local audio file, falling back cleanly to filename parsing.
pub fn read_local_audio_metadata(path: &Path) -> LocalAudioMeta {
    let ext = path_ext_lower(path);
    let file_size = fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    let parsed = parse_audio_file_metadata(path, &ext, file_size);
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or_default();
    let (_fn_track_no, fn_artist, fn_title) = parse_filename_fallback(stem);

    let title = parsed.title.unwrap_or_else(|| {
        if stem.trim().is_empty() {
            String::new()
        } else {
            fn_title
        }
    });
    let artist = parsed.artist.or(fn_artist).unwrap_or_default();
    let album = parsed.album.unwrap_or_default();

    let mut dir_cache = HashMap::new();
    let artwork_url = find_local_artwork_for_path(
        path,
        parsed.embedded_artwork.as_deref(),
        &mut dir_cache,
    )
    .or_else(|| lookup_cached_online_cover(&title, &artist, &album));

    LocalAudioMeta {
        title,
        artist,
        album,
        duration_sec: parsed.duration_sec,
        artwork_url,
        audio_traits: parsed.audio_traits,
    }
}

// ============================================================================
// Pure-Rust Embedded Audio Lyrics Extraction (ID3v2 USLT/SYLT, Vorbis, MP4 ©lyr)
// ============================================================================

fn clean_embedded_lyrics(raw: &str) -> Option<String> {
    let normalized = raw
        .trim_matches('\0')
        .replace("\r\n", "\n")
        .replace('\r', "\n");
    let trimmed = normalized.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

fn looks_like_synced_lyrics_text(text: &str) -> bool {
    let trimmed = text.trim_start_matches('\u{feff}').trim();
    if trimmed.contains("<tt") && trimmed.contains("<p") {
        return true;
    }
    for line in trimmed.lines().take(64) {
        let l = line.trim();
        let b = l.as_bytes();
        if b.len() >= 6 && b[0] == b'[' && b[1].is_ascii_digit() {
            if let Some(close) = l.find(']') {
                let inner = &l[1..close];
                if inner.contains(':') || inner.contains(',') {
                    return true;
                }
            }
        }
    }
    false
}

fn decode_id3_utf16_with_endian(bytes: &[u8], default_be: bool) -> (String, bool) {
    if bytes.len() < 2 {
        return (String::new(), default_be);
    }
    let (is_be, body) = if bytes[0] == 0xFE && bytes[1] == 0xFF {
        (true, &bytes[2..])
    } else if bytes[0] == 0xFF && bytes[1] == 0xFE {
        (false, &bytes[2..])
    } else {
        (default_be, bytes)
    };
    let mut u16s = Vec::with_capacity(body.len() / 2);
    for pair in body.chunks_exact(2) {
        let code = if is_be {
            u16::from_be_bytes([pair[0], pair[1]])
        } else {
            u16::from_le_bytes([pair[0], pair[1]])
        };
        if code == 0 {
            break;
        }
        u16s.push(code);
    }
    (String::from_utf16_lossy(&u16s), is_be)
}

fn decode_id3_text_ex(enc: u8, bytes: &[u8], default_utf16_be: bool) -> (String, bool) {
    match enc {
        0 => (decode_id3_latin1_or_gbk(bytes), default_utf16_be),
        1 => decode_id3_utf16_with_endian(bytes, default_utf16_be),
        2 => decode_id3_utf16_with_endian(bytes, true),
        _ => {
            let slice = bytes.split(|&b| b == 0).next().unwrap_or(bytes);
            (
                String::from_utf8_lossy(slice).into_owned(),
                default_utf16_be,
            )
        }
    }
}

/// Finds `(content_end, next_start)` for a null-terminated ID3 string in encoding `enc`.
fn find_id3_null_terminator(enc: u8, bytes: &[u8]) -> Option<(usize, usize)> {
    match enc {
        1 | 2 => {
            let mut k = 0usize;
            while k + 1 < bytes.len() {
                if bytes[k] == 0 && bytes[k + 1] == 0 {
                    return Some((k, k + 2));
                }
                k += 2;
            }
            None
        }
        _ => bytes.iter().position(|&b| b == 0).map(|pos| (pos, pos + 1)),
    }
}

fn format_lrc_timestamp(ms: u32) -> String {
    let mins = ms / 60_000;
    let secs = (ms / 1000) % 60;
    let cs = (ms % 1000) / 10;
    format!("{mins:02}:{secs:02}.{cs:02}")
}

fn parse_id3_uslt_payload(payload: &[u8]) -> Option<String> {
    if payload.len() < 5 {
        return None;
    }
    let enc = payload[0];
    // Bytes 1..4 are 3-byte ISO-639-2 language code; descriptor starts at byte 4.
    let rest = &payload[4..];
    let (desc_end, body_start) = find_id3_null_terminator(enc, rest)?;
    if body_start >= rest.len() {
        return None;
    }
    let mut default_be = enc == 2;
    if enc == 1 && desc_end >= 2 {
        if rest[0] == 0xFE && rest[1] == 0xFF {
            default_be = true;
        } else if rest[0] == 0xFF && rest[1] == 0xFE {
            default_be = false;
        }
    }
    let (decoded, _) = decode_id3_text_ex(enc, &rest[body_start..], default_be);
    clean_embedded_lyrics(&decoded)
}

fn parse_id3_sylt_payload(payload: &[u8]) -> Option<String> {
    if payload.len() < 7 {
        return None;
    }
    let enc = payload[0];
    // Bytes 1..4 = language, byte 4 = timestamp format (2 = milliseconds), byte 5 = content type
    let ts_fmt = payload[4];
    let content_type = payload[5];
    if ts_fmt != 2 || !matches!(content_type, 0 | 1 | 2) {
        return None;
    }
    let rest = &payload[6..];
    let (desc_end, mut pos) = find_id3_null_terminator(enc, rest)?;
    let mut cur_be = enc == 2;
    if enc == 1 && desc_end >= 2 {
        if rest[0] == 0xFE && rest[1] == 0xFF {
            cur_be = true;
        } else if rest[0] == 0xFF && rest[1] == 0xFE {
            cur_be = false;
        }
    }

    let mut entries: Vec<(String, u32)> = Vec::new();
    while pos < rest.len() {
        let Some((txt_end, after_null)) = find_id3_null_terminator(enc, &rest[pos..]) else {
            break;
        };
        let ts_start = pos + after_null;
        if ts_start + 4 > rest.len() {
            break;
        }
        let (chunk, next_be) = decode_id3_text_ex(enc, &rest[pos..pos + txt_end], cur_be);
        cur_be = next_be;
        let ms = u32::from_be_bytes([
            rest[ts_start],
            rest[ts_start + 1],
            rest[ts_start + 2],
            rest[ts_start + 3],
        ]);
        entries.push((chunk, ms));
        pos = ts_start + 4;
    }

    if entries.is_empty() {
        return None;
    }

    let has_newlines = entries
        .iter()
        .any(|(s, _)| s.contains('\n') || s.contains('\r'));
    let mut out_lines: Vec<String> = Vec::new();

    if !has_newlines {
        for (chunk, ms) in entries {
            let clean = chunk.trim();
            if !clean.is_empty() {
                out_lines.push(format!("[{}]{clean}", format_lrc_timestamp(ms)));
            }
        }
    } else {
        let mut cur_line: Vec<(String, u32)> = Vec::new();
        let flush_line = |buf: &mut Vec<(String, u32)>, dst: &mut Vec<String>| {
            if buf.is_empty() {
                return;
            }
            let first_ms = buf[0].1;
            if buf.len() == 1 {
                let txt = buf[0].0.trim();
                if !txt.is_empty() {
                    dst.push(format!("[{}]{txt}", format_lrc_timestamp(first_ms)));
                }
            } else {
                let mut line = format!("[{}]", format_lrc_timestamp(first_ms));
                let mut any_text = false;
                for (part, ms) in buf.iter() {
                    if !part.is_empty() {
                        any_text = true;
                        line.push_str(&format!("<{}>{}", format_lrc_timestamp(*ms), part));
                    }
                }
                if any_text {
                    dst.push(line);
                }
            }
            buf.clear();
        };

        for (raw_chunk, ms) in entries {
            let norm = raw_chunk.replace("\r\n", "\n").replace('\r', "\n");
            let mut parts = norm.split('\n');
            if let Some(first_part) = parts.next() {
                if !first_part.is_empty() {
                    cur_line.push((first_part.to_string(), ms));
                }
            }
            for next_part in parts {
                flush_line(&mut cur_line, &mut out_lines);
                if !next_part.is_empty() {
                    cur_line.push((next_part.to_string(), ms));
                }
            }
        }
        flush_line(&mut cur_line, &mut out_lines);
    }

    if out_lines.is_empty() {
        None
    } else {
        Some(out_lines.join("\n"))
    }
}

fn extract_id3v2_lyrics_bytes(data: &[u8]) -> Option<String> {
    if data.len() < 10 || &data[0..3] != b"ID3" {
        return None;
    }
    let ver_major = data[3];
    if ver_major != 3 && ver_major != 4 {
        return None;
    }
    let flags = data[5];
    let tag_unsync = (flags & 0x80) != 0;
    let has_ext_header = (flags & 0x40) != 0;
    let tag_size = decode_synchsafe_u32([data[6], data[7], data[8], data[9]]) as usize;
    let body_end = 10usize
        .saturating_add(tag_size)
        .min(data.len())
        .min(MAX_EMBEDDED_LYRICS_TAG_BYTES);
    if body_end <= 10 {
        return None;
    }

    let raw_body = &data[10..body_end];
    let owned_body: Vec<u8>;
    let body: &[u8] = if tag_unsync && ver_major == 3 {
        owned_body = deunsynchronize(raw_body);
        &owned_body
    } else {
        raw_body
    };

    let mut pos = 0usize;
    if has_ext_header && body.len() >= 4 {
        let ext_len = if ver_major == 4 {
            decode_synchsafe_u32([body[0], body[1], body[2], body[3]]) as usize
        } else {
            let sz = u32::from_be_bytes([body[0], body[1], body[2], body[3]]) as usize;
            sz.saturating_add(4)
        };
        if ext_len > 0 && ext_len <= body.len() {
            pos = ext_len;
        }
    }

    let mut sylt_best: Option<String> = None;
    let mut uslt_synced: Option<String> = None;
    let mut uslt_plain: Option<String> = None;

    while pos + 10 <= body.len() {
        let fid = &body[pos..pos + 4];
        if fid[0] == 0 || !fid.iter().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit()) {
            break;
        }
        let sz_bytes = [body[pos + 4], body[pos + 5], body[pos + 6], body[pos + 7]];
        let f1 = body[pos + 9];
        let mut frame_size = if ver_major == 4 {
            let ss = decode_synchsafe_u32(sz_bytes) as usize;
            let raw_u32 = u32::from_be_bytes(sz_bytes) as usize;
            if sz_bytes.iter().any(|&b| (b & 0x80) != 0) && pos + 10 + raw_u32 <= body.len() {
                raw_u32
            } else {
                ss
            }
        } else {
            u32::from_be_bytes(sz_bytes) as usize
        };

        pos += 10;
        if frame_size == 0 {
            break;
        }
        if pos + frame_size > body.len() {
            frame_size = body.len().saturating_sub(pos);
        }
        let mut payload = &body[pos..pos + frame_size];
        pos += frame_size;

        if fid != b"USLT" && fid != b"SYLT" {
            continue;
        }

        let deunsync_buf: Vec<u8>;
        if ver_major == 4 && ((f1 & 0x02) != 0 || tag_unsync) {
            deunsync_buf = deunsynchronize(payload);
            payload = &deunsync_buf;
        }
        if ver_major == 4 && (f1 & 0x01) != 0 && payload.len() >= 4 {
            payload = &payload[4..];
        }

        match fid {
            b"SYLT" => {
                if sylt_best.is_none() {
                    if let Some(lrc) = parse_id3_sylt_payload(payload) {
                        sylt_best = Some(lrc);
                    }
                }
            }
            b"USLT" => {
                if let Some(txt) = parse_id3_uslt_payload(payload) {
                    if looks_like_synced_lyrics_text(&txt) {
                        if uslt_synced.is_none() {
                            uslt_synced = Some(txt);
                        }
                    } else if uslt_plain.is_none() {
                        uslt_plain = Some(txt);
                    }
                }
            }
            _ => {}
        }
    }

    sylt_best.or(uslt_synced).or(uslt_plain)
}

fn extract_vorbis_comment_lyrics_block(block: &[u8]) -> Option<String> {
    if block.len() < 8 {
        return None;
    }
    let vendor_len = u32::from_le_bytes([block[0], block[1], block[2], block[3]]) as usize;
    let mut pos = 4usize.saturating_add(vendor_len);
    if pos + 4 > block.len() {
        return None;
    }
    let count = u32::from_le_bytes([block[pos], block[pos + 1], block[pos + 2], block[pos + 3]])
        as usize;
    pos += 4;

    let mut synced_best: Option<String> = None;
    let mut lyrics_primary: Option<String> = None;
    let mut lyrics_unsynced: Option<String> = None;

    for _ in 0..count.min(2048) {
        if pos + 4 > block.len() {
            break;
        }
        let len =
            u32::from_le_bytes([block[pos], block[pos + 1], block[pos + 2], block[pos + 3]])
                as usize;
        pos += 4;
        if len > MAX_EMBEDDED_LYRICS_TAG_BYTES || pos + len > block.len() {
            break;
        }
        let kv = String::from_utf8_lossy(&block[pos..pos + len]);
        pos += len;
        if let Some((k, v)) = kv.split_once('=') {
            let key = k.trim().to_ascii_uppercase();
            if matches!(
                key.as_str(),
                "LYRICS" | "UNSYNCEDLYRICS" | "UNSYNCED LYRICS" | "SYNCEDLYRICS"
            ) {
                if let Some(cleaned) = clean_embedded_lyrics(v) {
                    if looks_like_synced_lyrics_text(&cleaned) {
                        if synced_best.is_none() {
                            synced_best = Some(cleaned);
                        }
                    } else if key == "LYRICS" || key == "SYNCEDLYRICS" {
                        if lyrics_primary.is_none() {
                            lyrics_primary = Some(cleaned);
                        }
                    } else if lyrics_unsynced.is_none() {
                        lyrics_unsynced = Some(cleaned);
                    }
                }
            }
        }
    }

    synced_best.or(lyrics_primary).or(lyrics_unsynced)
}

fn extract_mp3_embedded_lyrics<R: Read + Seek>(reader: &mut R) -> Option<String> {
    let mut head10 = [0u8; 10];
    if reader.read_exact(&mut head10).is_err() || &head10[0..3] != b"ID3" {
        return None;
    }
    let tag_size = decode_synchsafe_u32([head10[6], head10[7], head10[8], head10[9]]) as usize;
    let to_read = 10usize
        .saturating_add(tag_size)
        .min(MAX_EMBEDDED_LYRICS_TAG_BYTES);
    let mut tag_buf = vec![0u8; to_read];
    tag_buf[..10].copy_from_slice(&head10);
    let mut filled = 10usize;
    while filled < to_read {
        match reader.read(&mut tag_buf[filled..]) {
            Ok(0) | Err(_) => break,
            Ok(n) => filled += n,
        }
    }
    tag_buf.truncate(filled);
    extract_id3v2_lyrics_bytes(&tag_buf)
}

fn extract_flac_embedded_lyrics<R: Read + Seek>(reader: &mut R) -> Option<String> {
    let mut magic = [0u8; 4];
    if reader.read_exact(&mut magic).is_err() {
        return None;
    }

    let mut id3_fallback: Option<String> = None;
    if &magic[0..3] == b"ID3" {
        let mut rest6 = [0u8; 6];
        if reader.read_exact(&mut rest6).is_ok() {
            let tag_size = decode_synchsafe_u32([rest6[2], rest6[3], rest6[4], rest6[5]]) as usize;
            let to_read = 10usize
                .saturating_add(tag_size)
                .min(MAX_EMBEDDED_LYRICS_TAG_BYTES);
            let mut buf = vec![0u8; to_read];
            buf[0..4].copy_from_slice(&magic);
            buf[4..10].copy_from_slice(&rest6);
            let _ = reader.read_exact(&mut buf[10..]);
            id3_fallback = extract_id3v2_lyrics_bytes(&buf);
            let _ = reader.seek(SeekFrom::Start(10u64.saturating_add(tag_size as u64)));
            if reader.read_exact(&mut magic).is_err() {
                return id3_fallback;
            }
        }
    }

    if &magic != b"fLaC" {
        return id3_fallback;
    }

    for _ in 0..128 {
        let mut hdr = [0u8; 4];
        if reader.read_exact(&mut hdr).is_err() {
            break;
        }
        let is_last = (hdr[0] & 0x80) != 0;
        let block_type = hdr[0] & 0x7F;
        let block_len = ((hdr[1] as usize) << 16) | ((hdr[2] as usize) << 8) | (hdr[3] as usize);

        if block_type == 4 && block_len > 0 && block_len <= MAX_EMBEDDED_LYRICS_TAG_BYTES {
            let mut block = vec![0u8; block_len];
            if reader.read_exact(&mut block).is_ok() {
                if let Some(found) = extract_vorbis_comment_lyrics_block(&block) {
                    return Some(found);
                }
            }
        } else if reader.seek(SeekFrom::Current(block_len as i64)).is_err() {
            break;
        }

        if is_last {
            break;
        }
    }

    id3_fallback
}

fn extract_ogg_embedded_lyrics<R: Read + Seek>(reader: &mut R, file_size: u64) -> Option<String> {
    // Reassemble logical Ogg packets across pages up to MAX_EMBEDDED_LYRICS_TAG_BYTES
    let mut cur_packet: Vec<u8> = Vec::new();
    let mut packets_seen = 0usize;
    let mut total_read = 0usize;
    let mut valid_ogg = false;

    for _ in 0..128 {
        if total_read >= MAX_EMBEDDED_LYRICS_TAG_BYTES {
            break;
        }
        let mut hdr = [0u8; 27];
        if reader.read_exact(&mut hdr).is_err() {
            break;
        }
        if &hdr[0..4] != b"OggS" {
            break;
        }
        valid_ogg = true;
        let seg_count = hdr[26] as usize;
        let mut lacing = vec![0u8; seg_count];
        if reader.read_exact(&mut lacing).is_err() {
            break;
        }
        let page_payload_len: usize = lacing.iter().map(|&b| b as usize).sum();
        if total_read.saturating_add(page_payload_len) > MAX_EMBEDDED_LYRICS_TAG_BYTES {
            break;
        }
        let mut page_data = vec![0u8; page_payload_len];
        if reader.read_exact(&mut page_data).is_err() {
            break;
        }
        total_read += 27 + seg_count + page_payload_len;

        let mut offset = 0usize;
        for &seg_len_u8 in &lacing {
            let seg_len = seg_len_u8 as usize;
            if offset + seg_len > page_data.len() {
                break;
            }
            if cur_packet.len().saturating_add(seg_len) <= MAX_EMBEDDED_LYRICS_TAG_BYTES {
                cur_packet.extend_from_slice(&page_data[offset..offset + seg_len]);
            }
            offset += seg_len;
            if seg_len < 255 {
                packets_seen += 1;
                if cur_packet.starts_with(b"\x03vorbis") {
                    if let Some(found) = extract_vorbis_comment_lyrics_block(&cur_packet[7..]) {
                        return Some(found);
                    }
                } else if cur_packet.starts_with(b"OpusTags") {
                    if let Some(found) = extract_vorbis_comment_lyrics_block(&cur_packet[8..]) {
                        return Some(found);
                    }
                }
                cur_packet.clear();
                if packets_seen >= 3 {
                    return None;
                }
            }
        }
    }

    if !valid_ogg && reader.seek(SeekFrom::Start(0)).is_ok() {
        let cap = (file_size as usize).min(MAX_EMBEDDED_LYRICS_TAG_BYTES);
        let mut buf = vec![0u8; cap];
        if let Ok(n) = reader.read(&mut buf) {
            buf.truncate(n);
            if let Some(pos) = buf.windows(7).position(|w| w == b"\x03vorbis") {
                return extract_vorbis_comment_lyrics_block(&buf[pos + 7..]);
            }
            if let Some(pos) = buf.windows(8).position(|w| w == b"OpusTags") {
                return extract_vorbis_comment_lyrics_block(&buf[pos + 8..]);
            }
        }
    }

    None
}

fn parse_mp4_ilst_lyrics(data: &[u8]) -> Option<String> {
    let mut pos = 0usize;
    while pos + 8 <= data.len() {
        let size = u32::from_be_bytes([data[pos], data[pos + 1], data[pos + 2], data[pos + 3]])
            as usize;
        let atom = &data[pos + 4..pos + 8];
        if size < 8 || pos + size > data.len() {
            break;
        }
        let body = &data[pos + 8..pos + size];
        pos += size;

        if atom != b"\xA9lyr" {
            continue;
        }

        let mut cpos = 0usize;
        while cpos + 8 <= body.len() {
            let csize = u32::from_be_bytes([
                body[cpos],
                body[cpos + 1],
                body[cpos + 2],
                body[cpos + 3],
            ]) as usize;
            let catom = &body[cpos + 4..cpos + 8];
            if csize < 8 || cpos + csize > body.len() {
                break;
            }
            if catom == b"data" && csize >= 16 {
                let type_ind = u32::from_be_bytes([
                    body[cpos + 8],
                    body[cpos + 9],
                    body[cpos + 10],
                    body[cpos + 11],
                ]);
                let payload = &body[cpos + 16..cpos + csize];
                let decoded = if type_ind == 2 {
                    let units: Vec<u16> = payload
                        .chunks_exact(2)
                        .map(|c| u16::from_be_bytes([c[0], c[1]]))
                        .collect();
                    String::from_utf16_lossy(&units)
                } else {
                    String::from_utf8_lossy(payload).into_owned()
                };
                if let Some(cleaned) = clean_embedded_lyrics(&decoded) {
                    return Some(cleaned);
                }
            }
            cpos += csize;
        }
    }
    None
}

fn walk_mp4_boxes_for_lyrics<R: Read + Seek>(
    reader: &mut R,
    start: u64,
    end: u64,
    depth: usize,
) -> Option<String> {
    if depth > 8 || start + 8 > end {
        return None;
    }
    let mut pos = start;
    for _ in 0..512 {
        if pos + 8 > end {
            break;
        }
        if reader.seek(SeekFrom::Start(pos)).is_err() {
            break;
        }
        let mut hdr = [0u8; 8];
        if reader.read_exact(&mut hdr).is_err() {
            break;
        }
        let size32 = u32::from_be_bytes([hdr[0], hdr[1], hdr[2], hdr[3]]) as u64;
        let atom = [hdr[4], hdr[5], hdr[6], hdr[7]];
        let (hdr_len, box_size) = if size32 == 1 {
            if pos + 16 > end {
                break;
            }
            let mut ext = [0u8; 8];
            if reader.read_exact(&mut ext).is_err() {
                break;
            }
            (16u64, u64::from_be_bytes(ext))
        } else if size32 == 0 {
            (8u64, end.saturating_sub(pos))
        } else {
            (8u64, size32)
        };
        if box_size < hdr_len || pos.saturating_add(box_size) > end {
            break;
        }
        let body_start = pos + hdr_len;
        let box_end = pos + box_size;
        pos = box_end;

        match &atom {
            b"moov" | b"udta" => {
                if let Some(found) = walk_mp4_boxes_for_lyrics(reader, body_start, box_end, depth + 1)
                {
                    return Some(found);
                }
            }
            b"meta" => {
                // Standard MP4 `meta` FullBox has 4 bytes version/flags; tolerate non-standard encoders omitting them.
                let body_len = box_end.saturating_sub(body_start);
                if body_len >= 12 {
                    let mut peek = [0u8; 12];
                    let skip4_looks_valid = reader.seek(SeekFrom::Start(body_start)).is_ok()
                        && reader.read_exact(&mut peek).is_ok()
                        && peek[8..12]
                            .iter()
                            .all(|b| b.is_ascii_alphanumeric() || *b == b' ');
                    if skip4_looks_valid {
                        if let Some(found) =
                            walk_mp4_boxes_for_lyrics(reader, body_start + 4, box_end, depth + 1)
                        {
                            return Some(found);
                        }
                    }
                }
                if let Some(found) =
                    walk_mp4_boxes_for_lyrics(reader, body_start, box_end, depth + 1)
                {
                    return Some(found);
                }
            }
            b"ilst" => {
                let ilst_len = box_end.saturating_sub(body_start) as usize;
                if ilst_len > 0 && ilst_len <= MAX_EMBEDDED_LYRICS_TAG_BYTES {
                    let mut ilst = vec![0u8; ilst_len];
                    if reader.seek(SeekFrom::Start(body_start)).is_ok()
                        && reader.read_exact(&mut ilst).is_ok()
                    {
                        if let Some(found) = parse_mp4_ilst_lyrics(&ilst) {
                            return Some(found);
                        }
                    }
                }
            }
            _ => {}
        }
    }
    None
}

fn extract_wav_embedded_lyrics<R: Read + Seek>(reader: &mut R, file_size: u64) -> Option<String> {
    let mut riff = [0u8; 12];
    if reader.read_exact(&mut riff).is_err() || &riff[0..4] != b"RIFF" || &riff[8..12] != b"WAVE" {
        return None;
    }
    let mut pos = 12u64;
    for _ in 0..256 {
        if pos + 8 > file_size {
            break;
        }
        if reader.seek(SeekFrom::Start(pos)).is_err() {
            break;
        }
        let mut chdr = [0u8; 8];
        if reader.read_exact(&mut chdr).is_err() {
            break;
        }
        let cid = [chdr[0], chdr[1], chdr[2], chdr[3]];
        let csize = u32::from_le_bytes([chdr[4], chdr[5], chdr[6], chdr[7]]) as u64;
        let data_pos = pos + 8;
        let padded = csize.saturating_add(csize & 1);
        pos = data_pos.saturating_add(padded);

        if (&cid == b"id3 " || &cid == b"ID3 ")
            && csize >= 10
            && csize <= MAX_EMBEDDED_LYRICS_TAG_BYTES as u64
        {
            let mut id3_buf = vec![0u8; csize as usize];
            if reader.read_exact(&mut id3_buf).is_ok() {
                if let Some(found) = extract_id3v2_lyrics_bytes(&id3_buf) {
                    return Some(found);
                }
            }
        }
    }
    None
}

fn extract_aiff_embedded_lyrics<R: Read + Seek>(reader: &mut R, file_size: u64) -> Option<String> {
    let mut form = [0u8; 12];
    if reader.read_exact(&mut form).is_err()
        || &form[0..4] != b"FORM"
        || (&form[8..12] != b"AIFF" && &form[8..12] != b"AIFC")
    {
        return None;
    }
    let mut pos = 12u64;
    for _ in 0..256 {
        if pos + 8 > file_size {
            break;
        }
        if reader.seek(SeekFrom::Start(pos)).is_err() {
            break;
        }
        let mut chdr = [0u8; 8];
        if reader.read_exact(&mut chdr).is_err() {
            break;
        }
        let cid = [chdr[0], chdr[1], chdr[2], chdr[3]];
        let csize = u32::from_be_bytes([chdr[4], chdr[5], chdr[6], chdr[7]]) as u64;
        let data_pos = pos + 8;
        let padded = csize.saturating_add(csize & 1);
        pos = data_pos.saturating_add(padded);

        if (&cid == b"ID3 " || &cid == b"id3 ")
            && csize >= 10
            && csize <= MAX_EMBEDDED_LYRICS_TAG_BYTES as u64
        {
            let mut id3_buf = vec![0u8; csize as usize];
            if reader.read_exact(&mut id3_buf).is_ok() {
                if let Some(found) = extract_id3v2_lyrics_bytes(&id3_buf) {
                    return Some(found);
                }
            }
        }
    }
    None
}

fn extract_embedded_lyrics_from_reader<R: Read + Seek>(
    reader: &mut R,
    ext: &str,
    file_size: u64,
) -> Option<String> {
    if file_size == 0 {
        return None;
    }
    match ext {
        "mp3" | "aac" => extract_mp3_embedded_lyrics(reader),
        "flac" => extract_flac_embedded_lyrics(reader),
        "m4a" | "mp4" | "alac" | "m4b" => walk_mp4_boxes_for_lyrics(reader, 0, file_size, 0),
        "wav" => extract_wav_embedded_lyrics(reader, file_size),
        "aif" | "aiff" => extract_aiff_embedded_lyrics(reader, file_size),
        "ogg" | "opus" => extract_ogg_embedded_lyrics(reader, file_size),
        _ => {
            let mut magic = [0u8; 12];
            let n = reader.read(&mut magic).unwrap_or(0);
            let _ = reader.seek(SeekFrom::Start(0));
            if n >= 4 && &magic[..4] == b"fLaC" {
                extract_flac_embedded_lyrics(reader)
            } else if n >= 12 && &magic[..4] == b"RIFF" && &magic[8..12] == b"WAVE" {
                extract_wav_embedded_lyrics(reader, file_size)
            } else if n >= 12
                && &magic[..4] == b"FORM"
                && (&magic[8..12] == b"AIFF" || &magic[8..12] == b"AIFC")
            {
                extract_aiff_embedded_lyrics(reader, file_size)
            } else if n >= 8 && &magic[4..8] == b"ftyp" {
                walk_mp4_boxes_for_lyrics(reader, 0, file_size, 0)
            } else if n >= 3 && &magic[..3] == b"ID3" {
                extract_mp3_embedded_lyrics(reader)
            } else if n >= 4 && &magic[..4] == b"OggS" {
                extract_ogg_embedded_lyrics(reader, file_size)
            } else {
                None
            }
        }
    }
}

/// Pure-Rust embedded audio lyrics extractor supporting:
/// - ID3v2 `USLT` (UTF-8 / UTF-16 BOM / UTF-16BE / Latin-1) and `SYLT` (converted to `[mm:ss.xx]` LRC) in MP3/WAV/AIFF/FLAC,
/// - FLAC & Ogg Vorbis Comment `LYRICS` / `UNSYNCEDLYRICS`,
/// - MP4 / M4A / ALAC `©lyr` atom inside `moov/udta/meta/ilst`.
/// Strictly bounded to `2 MiB` tag reads so corrupted files can never OOM.
pub fn extract_embedded_lyrics(path: &Path) -> Option<String> {
    let file_size = fs::metadata(path).ok()?.len();
    if file_size == 0 {
        return None;
    }
    let mut file = fs::File::open(path).ok()?;
    let ext = path_ext_lower(path);
    extract_embedded_lyrics_from_reader(&mut file, &ext, file_size)
}

#[derive(Clone, Debug)]
struct DirImageCandidate {
    rank: usize,
    file_name: String,
    path: PathBuf,
    file_size: u64,
}

/// Per-directory image inventory built ONCE per directory from a single `read_dir` pass
/// (or directly from the scanner's own `read_dir` entries with ZERO extra `stat()` syscalls!).
#[derive(Clone, Debug, Default)]
struct DirImageInventory {
    /// Lowercased stem -> candidate images sorted by `SIDECAR_ARTWORK_EXTS` priority (`jpg < jpeg < png < webp`).
    by_stem: HashMap<String, Vec<DirImageCandidate>>,
    /// Folder-cover candidates matching `SIDECAR_ARTWORK_NAMES`, sorted by priority.
    folder_covers: Vec<DirImageCandidate>,
    /// All valid image files in this directory (for single-image album folder fallback, e.g. `专辑名.jpg`).
    all_images: Vec<DirImageCandidate>,
    /// Lowercased stems of audio files in this directory so per-track stem sidecars (e.g.
    /// `03 - Track Three.webp` next to `03 - Track Three.mp3`) are never mistaken for folder covers.
    audio_stems: HashSet<String>,
    /// Lazily resolved folder cover (`Some(Some(url))` / `Some(None)` once checked).
    resolved_folder_cover: Option<Option<String>>,
    /// Lazily resolved single-image fallback cover.
    resolved_single_image: Option<Option<String>>,
    /// Lazily resolved stem covers keyed by lowercased stem.
    resolved_stem_covers: HashMap<String, Option<String>>,
}

impl DirImageInventory {
    #[inline]
    fn image_ext_rank(ext_lower: &str) -> Option<usize> {
        SIDECAR_ARTWORK_EXTS.iter().position(|&e| e == ext_lower)
    }

    #[inline]
    fn folder_cover_rank(file_name_lower: &str) -> Option<usize> {
        SIDECAR_ARTWORK_NAMES
            .iter()
            .position(|&name| name == file_name_lower)
    }

    fn ingest_file(&mut self, path: &Path, file_size: u64) {
        let ext_lower = path_ext_lower(path);
        if is_audio_extension(&ext_lower) {
            if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
                let stem_lower = stem.to_ascii_lowercase();
                if !stem_lower.is_empty() {
                    self.audio_stems.insert(stem_lower);
                }
            }
            return;
        }
        if !(16..=MAX_EMBEDDED_ART_BYTES as u64).contains(&file_size) {
            return;
        }
        let Some(ext_rank) = Self::image_ext_rank(&ext_lower) else {
            return;
        };
        let Some(file_name) = path.file_name().and_then(|s| s.to_str()) else {
            return;
        };
        let file_name_lower = file_name.to_ascii_lowercase();
        if let Some(folder_rank) = Self::folder_cover_rank(&file_name_lower) {
            self.folder_covers.push(DirImageCandidate {
                rank: folder_rank,
                file_name: file_name_lower.clone(),
                path: path.to_path_buf(),
                file_size,
            });
        }
        if self.all_images.len() < 4 {
            self.all_images.push(DirImageCandidate {
                rank: ext_rank,
                file_name: file_name_lower.clone(),
                path: path.to_path_buf(),
                file_size,
            });
        }
        if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
            let stem_lower = stem.to_ascii_lowercase();
            if !stem_lower.is_empty() {
                self.by_stem
                    .entry(stem_lower)
                    .or_default()
                    .push(DirImageCandidate {
                        rank: ext_rank,
                        file_name: file_name_lower,
                        path: path.to_path_buf(),
                        file_size,
                    });
            }
        }
    }

    fn finalize(&mut self) {
        self.folder_covers.sort_by_key(|c| c.rank);
        for list in self.by_stem.values_mut() {
            if list.len() > 1 {
                list.sort_by_key(|c| c.rank);
            }
        }
    }

    fn from_dir_entries(entries: &[(PathBuf, fs::Metadata)]) -> Self {
        let mut inv = Self::default();
        for (path, meta) in entries {
            if meta.is_file() {
                inv.ingest_file(path, meta.len());
            }
        }
        inv.finalize();
        inv
    }

    fn from_folder_read_dir(folder: &Path) -> Self {
        let mut inv = Self::default();
        let Ok(rd) = fs::read_dir(folder) else {
            return inv;
        };
        for entry in rd.flatten() {
            let path = entry.path();
            // Quick extension filter before inspecting metadata so non-image/non-audio files do zero extra work
            let ext_lower = path_ext_lower(&path);
            if is_audio_extension(&ext_lower) {
                if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
                    let stem_lower = stem.to_ascii_lowercase();
                    if !stem_lower.is_empty() {
                        inv.audio_stems.insert(stem_lower);
                    }
                }
                continue;
            }
            if Self::image_ext_rank(&ext_lower).is_none() {
                continue;
            }
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            if meta.is_file() {
                inv.ingest_file(&path, meta.len());
            }
        }
        inv.finalize();
        inv
    }

    fn resolve_stem_cover(&mut self, parent_key: &str, stem_lower: &str) -> Option<String> {
        if !self.by_stem.contains_key(stem_lower) {
            return None;
        }
        if let Some(cached) = self.resolved_stem_covers.get(stem_lower) {
            return cached.clone();
        }
        let mut found = None;
        if let Some(candidates) = self.by_stem.get(stem_lower) {
            for cand in candidates {
                if let Ok(bytes) = fs::read(&cand.path) {
                    if looks_like_image_bytes(&bytes) {
                        let art_key = format!(
                            "stem-{}",
                            &md5_hex(
                                format!("{parent_key}|{}|{}", cand.file_name, cand.file_size)
                                    .as_bytes()
                            )[..20]
                        );
                        if let Some(url) = cache_local_artwork_bytes(&art_key, &bytes) {
                            found = Some(url);
                            break;
                        }
                    }
                }
            }
        }
        self.resolved_stem_covers
            .insert(stem_lower.to_string(), found.clone());
        found
    }

    fn resolve_folder_cover(&mut self, parent_key: &str) -> Option<String> {
        if let Some(ref cached) = self.resolved_folder_cover {
            return cached.clone();
        }
        let mut found = None;
        for cand in &self.folder_covers {
            if let Ok(bytes) = fs::read(&cand.path) {
                if looks_like_image_bytes(&bytes) {
                    let art_key = format!(
                        "dir-{}",
                        &md5_hex(
                            format!("{parent_key}|{}|{}", cand.file_name, cand.file_size)
                                .as_bytes()
                        )[..20]
                    );
                    if let Some(url) = cache_local_artwork_bytes(&art_key, &bytes) {
                        found = Some(url);
                        break;
                    }
                }
            }
        }
        self.resolved_folder_cover = Some(found.clone());
        found
    }

    fn resolve_single_image_fallback(&mut self, parent_key: &str) -> Option<String> {
        if let Some(ref cached) = self.resolved_single_image {
            return cached.clone();
        }
        let mut found = None;
        // Only apply when the folder contains literally ONE image file (e.g. `叶惠美.jpg` / `00.png`)
        // AND that image is NOT an individual track's stem sidecar (matching an audio file's stem),
        // so single-track sidecars never hijack sibling album cover inheritance!
        if self.all_images.len() == 1 {
            let cand = &self.all_images[0];
            let cand_stem = cand
                .path
                .file_stem()
                .and_then(|s| s.to_str())
                .map(|s| s.to_ascii_lowercase())
                .unwrap_or_default();
            if !cand_stem.is_empty() && self.audio_stems.contains(&cand_stem) {
                self.resolved_single_image = Some(None);
                return None;
            }
            if let Ok(bytes) = fs::read(&cand.path) {
                if looks_like_image_bytes(&bytes) {
                    let art_key = format!(
                        "dir-{}",
                        &md5_hex(
                            format!("{parent_key}|{}|{}", cand.file_name, cand.file_size)
                                .as_bytes()
                        )[..20]
                    );
                    if let Some(url) = cache_local_artwork_bytes(&art_key, &bytes) {
                        found = Some(url);
                    }
                }
            }
        }
        self.resolved_single_image = Some(found.clone());
        found
    }
}

fn get_or_load_dir_inventory<'a>(
    folder: &Path,
    dir_cache: &'a mut HashMap<String, DirImageInventory>,
) -> (String, &'a mut DirImageInventory) {
    let key = canonical_path_key(folder);
    let inv = dir_cache
        .entry(key.clone())
        .or_insert_with(|| DirImageInventory::from_folder_read_dir(folder));
    (key, inv)
}

fn is_disc_subfolder_name(name: &str) -> bool {
    let compact: String = name
        .trim()
        .to_ascii_lowercase()
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '_' && *c != '-')
        .collect();
    for prefix in ["cd", "disc", "disk"] {
        if let Some(rest) = compact.strip_prefix(prefix) {
            if !rest.is_empty() && rest.len() <= 2 && rest.bytes().all(|b| b.is_ascii_digit()) {
                return true;
            }
        }
    }
    false
}

/// Resolves local artwork in strict priority order using O(1) per-directory cached image
/// inventories (ZERO per-track `stat()` probes during cold library scan):
/// 1. Embedded audio tag artwork (`APIC`/`PIC`/`PICTURE`/`METADATA_BLOCK_PICTURE`/`covr`)
/// 2. Track-stem sidecar image (`<song_stem>.jpg/.jpeg/.png/.webp`)
/// 3. Folder sidecar cover (`cover/folder/front/album/artwork/albumart.*`), plus 1-level parent
///    folder sidecar for multi-disc subfolders (`CD1`, `Disc 2`, etc.)
fn find_local_artwork_for_path(
    audio_path: &Path,
    embedded: Option<&[u8]>,
    dir_cache: &mut HashMap<String, DirImageInventory>,
) -> Option<String> {
    if let Some(img_bytes) = embedded {
        let art_key = format!("emb-{}", &md5_hex(img_bytes)[..20]);
        if let Some(url) = cache_local_artwork_bytes(&art_key, img_bytes) {
            return Some(url);
        }
    }
    let parent_dir = audio_path.parent()?;
    let stem_lower = audio_path
        .file_stem()
        .and_then(|s| s.to_str())
        .map(|s| s.to_ascii_lowercase())
        .filter(|s| !s.trim().is_empty());

    let parent_name = parent_dir
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or_default();

    {
        let (parent_key, inv) = get_or_load_dir_inventory(parent_dir, dir_cache);
        if let Some(ref sl) = stem_lower {
            if let Some(stem_url) = inv.resolve_stem_cover(&parent_key, sl) {
                return Some(stem_url);
            }
        }
        if let Some(dir_url) = inv.resolve_folder_cover(&parent_key) {
            return Some(dir_url);
        }
        if !is_generic_album_name(parent_name) {
            if let Some(single_url) = inv.resolve_single_image_fallback(&parent_key) {
                return Some(single_url);
            }
        }
    }

    if is_disc_subfolder_name(parent_name) {
        if let Some(grand_parent) = parent_dir.parent() {
            let gp_name = grand_parent
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or_default();
            let (gp_key, gp_inv) = get_or_load_dir_inventory(grand_parent, dir_cache);
            if let Some(dir_url) = gp_inv.resolve_folder_cover(&gp_key) {
                return Some(dir_url);
            }
            if !is_generic_album_name(gp_name) {
                return gp_inv.resolve_single_image_fallback(&gp_key);
            }
        }
    }
    None
}

fn build_local_track_record(
    path: &Path,
    prefetched_meta: Option<&fs::Metadata>,
    source_id: &str,
    source_kind: LocalSourceKind,
    disk_index: Option<&mut DiskIndexFile>,
    dir_cache: &mut HashMap<String, DirImageInventory>,
    index_dirty: &mut bool,
) -> Option<TrackRecord> {
    let owned_meta;
    let meta_fs = match prefetched_meta {
        Some(m) => m,
        None => {
            owned_meta = fs::metadata(path).ok()?;
            &owned_meta
        }
    };
    if !meta_fs.is_file() {
        return None;
    }
    let ext = path_ext_lower(path);
    if !is_audio_extension(&ext) {
        return None;
    }

    let file_size = meta_fs.len();
    let mtime_secs = mtime_secs_from_meta(meta_fs);
    let canon_key = canonical_path_key(path);
    let track_id = make_local_track_id(path);
    let parent_dir = path.parent().unwrap_or_else(|| Path::new(""));
    let folder_name = parent_dir
        .file_name()
        .and_then(|s| s.to_str())
        .filter(|s| !s.trim().is_empty())
        .map(|s| s.to_string())
        .unwrap_or_else(|| parent_dir.to_string_lossy().to_string());
    let folder_id = format!("fld-{}", &md5_hex(canonical_path_key(parent_dir).as_bytes())[..16]);

    // Try incremental disk cache first (self-healing if cached `local-art://` file was pruned!)
    let cached_hit = disk_index
        .as_deref()
        .and_then(|idx| idx.entries.get(&canon_key))
        .filter(|e| {
            e.file_size == file_size
                && e.mtime_secs == mtime_secs
                && e.artwork_url
                    .as_deref()
                    .is_none_or(local_artwork_cache_exists)
        })
        .cloned();

    let entry = if let Some(mut hit) = cached_hit {
        if hit.artwork_url.is_none() {
            hit.artwork_url = find_local_artwork_for_path(path, None, dir_cache);
        }
        hit
    } else {
        let parsed = parse_audio_file_metadata(path, &ext, file_size);
        let stem = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("未知曲目");
        let (fn_track_no, fn_artist, fn_title) = parse_filename_fallback(stem);

        let title = parsed.title.unwrap_or(fn_title);
        let artist = parsed
            .artist
            .or(fn_artist)
            .unwrap_or_else(|| "未知艺人".to_string());
        let album_from_tag = parsed.album.is_some();
        let album = parsed.album.unwrap_or_else(|| {
            if folder_name.is_empty() || folder_name.ends_with(':') {
                "未知专辑".to_string()
            } else {
                folder_name.clone()
            }
        });
        let track_number = parsed.track_number.or(fn_track_no);
        let codec = if parsed.codec.is_empty() {
            codec_from_ext(&ext)
        } else {
            parsed.codec
        };

        let artwork_url = find_local_artwork_for_path(
            path,
            parsed.embedded_artwork.as_deref(),
            dir_cache,
        );

        let new_entry = DiskIndexEntry {
            file_size,
            mtime_secs,
            title,
            artist,
            album,
            track_number,
            year: parsed.year,
            duration_sec: parsed.duration_sec,
            sample_rate: parsed.sample_rate,
            bit_depth: parsed.bit_depth,
            bitrate_kbps: parsed.bitrate_kbps,
            codec,
            audio_traits: parsed.audio_traits,
            artwork_url,
            album_from_tag,
        };
        if let Some(idx) = disk_index {
            idx.entries.insert(canon_key, new_entry.clone());
            *index_dirty = true;
        }
        new_entry
    };

    register_local_path_and_lyrics(&track_id, path);

    let effective_artwork = entry.artwork_url.or_else(|| {
        lookup_cached_online_cover_ex(
            &entry.title,
            &entry.artist,
            &entry.album,
            entry.album_from_tag,
        )
    });

    let track = AgentTrackInput {
        id: track_id,
        catalog_id: None,
        kind: Some("local-song".to_string()),
        name: entry.title,
        artist_name: entry.artist,
        album_name: entry.album,
        duration_sec: entry.duration_sec,
        artwork_url: effective_artwork,
        audio_traits: entry.audio_traits,
    };

    let rec = TrackRecord {
        track,
        source_id: source_id.to_string(),
        source_kind,
        file_ext: ext,
        codec: entry.codec,
        bitrate_kbps: entry.bitrate_kbps,
        sample_rate: entry.sample_rate,
        bit_depth: entry.bit_depth,
        track_number: entry.track_number,
        mtime_secs,
        folder_id,
        folder_name: if folder_name.is_empty() {
            "根目录".to_string()
        } else {
            folder_name
        },
        folder_kind: "local-folder".to_string(),
        album_from_tag: entry.album_from_tag,
        local_path: Some(path.to_path_buf()),
        webdav_url: None,
    };
    store_track_record(&rec);
    Some(rec)
}

pub fn tracks_from_local_file_paths(paths: &[PathBuf]) -> Vec<AgentTrackInput> {
    let mut dir_cache: HashMap<String, DirImageInventory> = HashMap::new();
    let mut dummy_dirty = false;
    let mut records = Vec::with_capacity(paths.len());
    for p in paths {
        if let Some(rec) = build_local_track_record(
            p,
            None,
            "direct-files",
            LocalSourceKind::LocalFolder,
            None,
            &mut dir_cache,
            &mut dummy_dirty,
        ) {
            records.push(rec);
        }
    }
    inherit_album_sibling_artwork(&mut records);
    records.into_iter().map(|r| r.track).collect()
}

fn should_skip_dir_name(name: &str) -> bool {
    let low = name.to_ascii_lowercase();
    low.starts_with('.')
        || low == "$recycle.bin"
        || low == "system volume information"
        || low == "@eadir"
        || low == "#recycle"
        || low == "#snapshot"
        || low == "node_modules"
}

fn parse_m3u_playlist(
    m3u_path: &Path,
    source_id: &str,
    source_kind: LocalSourceKind,
    track_lookup: &HashMap<String, AgentTrackInput>,
    extra_records: &mut Vec<TrackRecord>,
) -> Option<PlaylistRecord> {
    let text = fs::read_to_string(m3u_path).ok()?;
    let base_dir = m3u_path.parent().unwrap_or_else(|| Path::new(""));
    let mut tracks = Vec::new();
    let mut dir_cache: HashMap<String, DirImageInventory> = HashMap::new();
    let mut dummy_dirty = false;

    for raw_line in text.lines() {
        let line = raw_line.trim().trim_start_matches('\u{FEFF}');
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let candidate = {
            let p = PathBuf::from(line);
            if p.is_absolute() {
                p
            } else {
                base_dir.join(line)
            }
        };
        let key = canonical_path_key(&candidate);
        if let Some(tr) = track_lookup.get(&key) {
            tracks.push(tr.clone());
        } else if let Ok(meta) = fs::metadata(&candidate) {
            if meta.is_file() {
                if let Some(rec) = build_local_track_record(
                    &candidate,
                    Some(&meta),
                    source_id,
                    source_kind,
                    None,
                    &mut dir_cache,
                    &mut dummy_dirty,
                ) {
                    tracks.push(rec.track.clone());
                    extra_records.push(rec);
                }
            }
        }
    }

    if tracks.is_empty() {
        return None;
    }

    let title = m3u_path
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or("本地歌单")
        .to_string();
    let id = format!("pl-{}", &md5_hex(canonical_path_key(m3u_path).as_bytes())[..16]);
    let artwork_url = tracks.iter().find_map(|t| t.artwork_url.clone());
    let card = LocalCard {
        id,
        kind: "local-playlist".to_string(),
        title,
        subtitle: format!("{} 首曲目 · M3U 歌单", tracks.len()),
        description: m3u_path.to_string_lossy().to_string(),
        artwork_url,
        badge: Some("歌单".to_string()),
        track_input: tracks.first().cloned(),
    };
    Some(PlaylistRecord {
        card,
        source_id: source_id.to_string(),
        tracks,
    })
}

fn canonical_key_is_under_root(canon_key: &str, root_key: &str) -> bool {
    if canon_key == root_key {
        return true;
    }
    if root_key.ends_with('\\') {
        canon_key.starts_with(root_key)
    } else {
        canon_key.len() > root_key.len()
            && canon_key.starts_with(root_key)
            && canon_key.as_bytes()[root_key.len()] == b'\\'
    }
}

fn scan_local_and_smb_sources_with_index(
    sources: Vec<LocalNasSource>,
    index_path: Option<PathBuf>,
) -> (Vec<TrackRecord>, Vec<PlaylistRecord>, Vec<String>, Vec<TrackRecord>) {
    let mut disk_index = index_path
        .as_deref()
        .map(load_disk_index_from_path)
        .unwrap_or(DiskIndexFile {
            version: DISK_INDEX_VERSION,
            entries: HashMap::new(),
        });
    let mut index_dirty = false;
    let mut dir_cache: HashMap<String, DirImageInventory> = HashMap::new();
    let mut records: Vec<TrackRecord> = Vec::new();
    let mut m3u_files: Vec<(PathBuf, String, LocalSourceKind)> = Vec::new();
    let mut warnings: Vec<String> = Vec::new();
    let mut seen_files: HashSet<String> = HashSet::new();
    let mut unreachable_root_keys: Vec<String> = Vec::new();

    for src in sources {
        let root = normalize_local_or_smb_path(&src.path_or_url);
        let Ok(root_meta) = fs::metadata(&root) else {
            warnings.push(format!("{} 无法访问", source_display_name(&src)));
            unreachable_root_keys.push(canonical_path_key(&root));
            continue;
        };
        if root_meta.is_file() {
            let key = canonical_path_key(&root);
            if seen_files.insert(key) {
                if let Some(rec) = build_local_track_record(
                    &root,
                    Some(&root_meta),
                    &src.id,
                    src.kind,
                    Some(&mut disk_index),
                    &mut dir_cache,
                    &mut index_dirty,
                ) {
                    records.push(rec);
                }
            }
            continue;
        }

        let max_depth = if src.recursive { MAX_LOCAL_SCAN_DEPTH } else { 0 };
        let mut stack: Vec<(PathBuf, usize)> = vec![(root, 0)];
        let mut count_for_src = 0usize;

        while let Some((dir, depth)) = stack.pop() {
            let Ok(rd) = fs::read_dir(&dir) else {
                continue;
            };
            // Collect entries & reuse Windows FindNextFileW metadata with ZERO extra per-file stat() calls
            let mut entries: Vec<(PathBuf, fs::Metadata)> = Vec::new();
            for dirent in rd.flatten() {
                let path = dirent.path();
                let meta_res = match dirent.file_type() {
                    Ok(ft) if ft.is_symlink() => fs::metadata(&path),
                    _ => dirent.metadata().or_else(|_| fs::metadata(&path)),
                };
                if let Ok(meta) = meta_res {
                    entries.push((path, meta));
                }
            }
            entries.sort_by(|a, b| a.0.cmp(&b.0));

            // Pre-populate per-directory image inventory ONCE from this read_dir pass -> ZERO sidecar stat() probes!
            let dir_key = canonical_path_key(&dir);
            dir_cache
                .entry(dir_key)
                .or_insert_with(|| DirImageInventory::from_dir_entries(&entries));

            for (entry_path, meta) in entries {
                if count_for_src >= MAX_LOCAL_FILES_PER_SOURCE {
                    break;
                }
                if meta.is_dir() {
                    if depth < max_depth {
                        let skip = entry_path
                            .file_name()
                            .and_then(|s| s.to_str())
                            .is_some_and(should_skip_dir_name);
                        if !skip {
                            stack.push((entry_path, depth + 1));
                        }
                    }
                    continue;
                }
                if !meta.is_file() {
                    continue;
                }

                let ext = path_ext_lower(&entry_path);
                if ext == "m3u" || ext == "m3u8" {
                    m3u_files.push((entry_path, src.id.clone(), src.kind));
                    continue;
                }
                if !is_audio_extension(&ext) {
                    continue;
                }
                let key = canonical_path_key(&entry_path);
                if !seen_files.insert(key) {
                    continue;
                }
                if let Some(rec) = build_local_track_record(
                    &entry_path,
                    Some(&meta),
                    &src.id,
                    src.kind,
                    Some(&mut disk_index),
                    &mut dir_cache,
                    &mut index_dirty,
                ) {
                    records.push(rec);
                    count_for_src += 1;
                }
            }
        }
    }

    let mut path_to_track: HashMap<String, AgentTrackInput> = HashMap::with_capacity(records.len());
    for rec in &records {
        if let Some(ref p) = rec.local_path {
            path_to_track.insert(canonical_path_key(p), rec.track.clone());
        }
    }

    let mut playlists = Vec::new();
    let mut m3u_extra_records = Vec::new();
    for (m3u_path, sid, skind) in m3u_files {
        if let Some(pl) = parse_m3u_playlist(
            &m3u_path,
            &sid,
            skind,
            &path_to_track,
            &mut m3u_extra_records,
        ) {
            playlists.push(pl);
        }
    }
    for extra in &m3u_extra_records {
        if let Some(ref p) = extra.local_path {
            seen_files.insert(canonical_path_key(p));
        }
    }

    // Prune deleted / renamed / removed-source entries from persisted DiskIndexFile (`local_library.json`)
    let before_entries = disk_index.entries.len();
    disk_index.entries.retain(|canon_key, _| {
        seen_files.contains(canon_key)
            || unreachable_root_keys
                .iter()
                .any(|rk| canonical_key_is_under_root(canon_key, rk))
    });
    if disk_index.entries.len() != before_entries {
        index_dirty = true;
    }

    if index_dirty {
        if let Some(ref idx_path) = index_path {
            let _ = save_disk_index_to_path(idx_path, &disk_index);
        }
    }

    (records, playlists, warnings, m3u_extra_records)
}

fn scan_local_and_smb_sources_blocking(
    sources: Vec<LocalNasSource>,
) -> (Vec<TrackRecord>, Vec<PlaylistRecord>, Vec<String>, Vec<TrackRecord>) {
    scan_local_and_smb_sources_with_index(sources, local_disk_index_path())
}

fn prune_stale_runtime_caches(
    active_records: &[TrackRecord],
    m3u_extra_records: &[TrackRecord],
    active_source_ids: &HashSet<String>,
) {
    let mut active_ids: HashSet<String> =
        HashSet::with_capacity(active_records.len() + m3u_extra_records.len());
    let mut valid_local_paths: HashMap<String, PathBuf> = HashMap::new();

    for rec in active_records.iter().chain(m3u_extra_records.iter()) {
        active_ids.insert(rec.track.id.clone());
        if let Some(ref p) = rec.local_path {
            valid_local_paths.insert(rec.track.id.clone(), p.clone());
        }
    }

    if let Ok(mut guard) = TRACK_RECORDS_BY_ID.write() {
        for rec in active_records.iter().chain(m3u_extra_records.iter()) {
            guard.insert(rec.track.id.clone(), rec.clone());
        }
        guard.retain(|id, rec| {
            if active_ids.contains(id) {
                return true;
            }
            if rec.source_kind == LocalSourceKind::Subsonic
                && active_source_ids.contains(&rec.source_id)
            {
                return true;
            }
            if rec.source_id == "direct-files"
                && rec.local_path.as_ref().is_some_and(|p| p.exists())
            {
                if let Some(ref p) = rec.local_path {
                    valid_local_paths.insert(id.clone(), p.clone());
                }
                return true;
            }
            false
        });
    }

    if let Ok(mut guard) = LOCAL_TRACK_PATHS.write() {
        *guard = valid_local_paths.clone();
    }
    sync_local_track_paths(&valid_local_paths);
}

// ============================================================================
// WebDAV Client & Pure-Rust Namespace-Agnostic XML PROPFIND Parser
// ============================================================================

#[derive(Clone, Debug, PartialEq, Eq)]
struct WebDavEntry {
    href: String,
    is_collection: bool,
    content_length: u64,
    display_name: Option<String>,
}

fn webdav_basic_auth_header(source: &LocalNasSource) -> Option<String> {
    if source.username.is_empty() && source.password.is_empty() {
        return None;
    }
    let creds = format!("{}:{}", source.username, source.password);
    Some(format!(
        "Basic {}",
        general_purpose::STANDARD.encode(creds.as_bytes())
    ))
}

fn unescape_xml_entities(raw: &str) -> String {
    if !raw.contains('&') {
        return raw.to_string();
    }
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        let after = &rest[amp + 1..];
        if let Some(semi) = after.find(';') {
            let ent = &after[..semi];
            let decoded: Option<char> = match ent {
                "amp" => Some('&'),
                "lt" => Some('<'),
                "gt" => Some('>'),
                "quot" => Some('"'),
                "apos" => Some('\''),
                _ if ent.starts_with("#x") || ent.starts_with("#X") => {
                    u32::from_str_radix(&ent[2..], 16).ok().and_then(char::from_u32)
                }
                _ if ent.starts_with('#') => {
                    ent[1..].parse::<u32>().ok().and_then(char::from_u32)
                }
                _ => None,
            };
            if let Some(ch) = decoded {
                out.push(ch);
                rest = &after[semi + 1..];
                continue;
            }
        }
        out.push('&');
        rest = after;
    }
    out.push_str(rest);
    out
}

fn xml_local_name(raw_tag_name: &str) -> &str {
    let trimmed = raw_tag_name.trim().trim_start_matches('/').trim_end_matches('/');
    match trimmed.rsplit_once(':') {
        Some((_, local)) => local,
        None => trimmed,
    }
}

/// Finds the end index (`>`) of an XML tag starting at `<` while respecting quotes.
fn find_xml_tag_end(bytes: &[u8], start: usize) -> Option<usize> {
    let mut i = start + 1;
    let mut quote: u8 = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if quote != 0 {
            if b == quote {
                quote = 0;
            }
        } else if b == b'"' || b == b'\'' {
            quote = b;
        } else if b == b'>' {
            return Some(i);
        }
        i += 1;
    }
    None
}

/// Extracts inner XML slices for every top-level element whose namespace-stripped local name
/// equals `target_local` (case-insensitive).
fn extract_xml_blocks_by_local_name<'a>(xml: &'a str, target_local: &str) -> Vec<&'a str> {
    let bytes = xml.as_bytes();
    let mut out = Vec::new();
    let mut i = 0usize;
    let mut depth = 0usize;
    let mut block_start = 0usize;

    while i < bytes.len() {
        if bytes[i] != b'<' {
            i += 1;
            continue;
        }
        // Skip comments
        if xml[i..].starts_with("<!--") {
            if let Some(end) = xml[i + 4..].find("-->") {
                i += 4 + end + 3;
                continue;
            }
            break;
        }
        // Skip CDATA
        if xml[i..].starts_with("<![CDATA[") {
            if let Some(end) = xml[i + 9..].find("]]>") {
                i += 9 + end + 3;
                continue;
            }
            break;
        }
        // Skip processing instructions & doctype
        if xml[i..].starts_with("<?") || xml[i..].starts_with("<!") {
            if let Some(end) = find_xml_tag_end(bytes, i) {
                i = end + 1;
                continue;
            }
            break;
        }

        let Some(end) = find_xml_tag_end(bytes, i) else {
            break;
        };
        let inside = xml[i + 1..end].trim();
        let is_closing = inside.starts_with('/');
        let is_self_closing = !is_closing && inside.ends_with('/');
        let tag_token = inside
            .trim_start_matches('/')
            .split(|c: char| c.is_whitespace() || c == '/')
            .next()
            .unwrap_or("");
        let local = xml_local_name(tag_token);

        if local.eq_ignore_ascii_case(target_local) {
            if is_closing {
                if depth > 0 {
                    depth -= 1;
                    if depth == 0 {
                        out.push(&xml[block_start..i]);
                    }
                }
            } else if !is_self_closing {
                if depth == 0 {
                    block_start = end + 1;
                }
                depth += 1;
            }
        }
        i = end + 1;
    }

    out
}

fn xml_has_tag_local_name(xml_fragment: &str, target_local: &str) -> bool {
    let bytes = xml_fragment.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] != b'<' {
            i += 1;
            continue;
        }
        if xml_fragment[i..].starts_with("<!--") {
            if let Some(end) = xml_fragment[i + 4..].find("-->") {
                i += 4 + end + 3;
                continue;
            }
            break;
        }
        let Some(end) = find_xml_tag_end(bytes, i) else {
            break;
        };
        let inside = xml_fragment[i + 1..end].trim();
        if !inside.starts_with('/') && !inside.starts_with('?') && !inside.starts_with('!') {
            let token = inside
                .split(|c: char| c.is_whitespace() || c == '/')
                .next()
                .unwrap_or("");
            if xml_local_name(token).eq_ignore_ascii_case(target_local) {
                return true;
            }
        }
        i = end + 1;
    }
    false
}

fn strip_cdata_and_unescape(raw: &str) -> String {
    let trimmed = raw.trim();
    if let Some(inner) = trimmed
        .strip_prefix("<![CDATA[")
        .and_then(|s| s.strip_suffix("]]>"))
    {
        return inner.to_string();
    }
    unescape_xml_entities(trimmed)
}

fn parse_webdav_propfind_xml(xml: &str) -> Vec<WebDavEntry> {
    let mut entries = Vec::new();
    for resp_block in extract_xml_blocks_by_local_name(xml, "response") {
        let Some(href_raw) = extract_xml_blocks_by_local_name(resp_block, "href")
            .into_iter()
            .next()
        else {
            continue;
        };
        let href = strip_cdata_and_unescape(href_raw).trim().to_string();
        if href.is_empty() {
            continue;
        }

        let is_collection = extract_xml_blocks_by_local_name(resp_block, "resourcetype")
            .into_iter()
            .any(|rt| xml_has_tag_local_name(rt, "collection"));

        let content_length = extract_xml_blocks_by_local_name(resp_block, "getcontentlength")
            .into_iter()
            .next()
            .and_then(|s| strip_cdata_and_unescape(s).trim().parse::<u64>().ok())
            .unwrap_or(0);

        let display_name = extract_xml_blocks_by_local_name(resp_block, "displayname")
            .into_iter()
            .next()
            .map(strip_cdata_and_unescape)
            .and_then(|s| clean_tag_string(&s));

        entries.push(WebDavEntry {
            href,
            is_collection,
            content_length,
            display_name,
        });
    }
    entries
}

fn normalize_url_path_key(url: &Url) -> String {
    let decoded = percent_decode_str(url.path()).decode_utf8_lossy();
    let trimmed = decoded.trim_end_matches('/');
    if trimmed.is_empty() {
        "/".to_string()
    } else {
        trimmed.to_string()
    }
}

fn ensure_trailing_slash(url_str: &str) -> String {
    if url_str.ends_with('/') {
        url_str.to_string()
    } else {
        format!("{url_str}/")
    }
}

async fn webdav_propfind(
    dir_url: &str,
    auth_header: Option<&str>,
    depth: &str,
) -> Result<Vec<WebDavEntry>, String> {
    let method = reqwest::Method::from_bytes(b"PROPFIND")
        .map_err(|e| format!("构造 PROPFIND 方法失败: {e}"))?;
    const BODY: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<d:propfind xmlns:d="DAV:">
  <d:prop>
    <d:resourcetype/>
    <d:getcontentlength/>
    <d:displayname/>
  </d:prop>
</d:propfind>"#;

    let mut req = LOCAL_HTTP
        .request(method, dir_url)
        .header("Depth", depth)
        .header("Content-Type", "application/xml; charset=utf-8")
        .body(BODY);
    if let Some(auth) = auth_header {
        req = req.header("Authorization", auth);
    }

    let resp = req
        .send()
        .await
        .map_err(|e| format!("WebDAV 请求失败: {e}"))?;
    let status = resp.status();
    if status.as_u16() == 401 || status.as_u16() == 403 {
        return Err(format!(
            "WebDAV 认证失败 (HTTP {})，请检查用户名与密码",
            status.as_u16()
        ));
    }
    if !(status.is_success() || status.as_u16() == 207) {
        return Err(format!("WebDAV 返回异常状态 HTTP {}", status.as_u16()));
    }
    let text = resp
        .text()
        .await
        .map_err(|e| format!("读取 WebDAV XML 失败: {e}"))?;
    Ok(parse_webdav_propfind_xml(&text))
}

fn build_webdav_track_id(source_id: &str, rel_path: &str) -> String {
    let clean_rel = rel_path.trim_start_matches('/');
    let encoded = utf8_percent_encode(clean_rel, NON_ALPHANUMERIC).to_string();
    format!("webdav:{source_id}:{encoded}")
}

fn webdav_join_rel_path(base_url: &str, rel_path: &str) -> Result<String, String> {
    let mut url =
        Url::parse(&ensure_trailing_slash(base_url)).map_err(|e| format!("无效 WebDAV URL: {e}"))?;
    let clean_rel = rel_path.trim_start_matches('/');
    {
        let mut segs = url
            .path_segments_mut()
            .map_err(|_| "WebDAV URL 不支持路径拼接".to_string())?;
        segs.pop_if_empty();
        for seg in clean_rel.split('/') {
            if !seg.is_empty() {
                segs.push(seg);
            }
        }
    }
    Ok(url.to_string())
}

async fn scan_webdav_source(source: &LocalNasSource) -> Result<Vec<TrackRecord>, String> {
    let base_clean = normalize_http_base_url(&source.path_or_url);
    let root_url_str = ensure_trailing_slash(&base_clean);
    let root_url =
        Url::parse(&root_url_str).map_err(|e| format!("WebDAV 地址无效: {e}"))?;
    let root_path_key = normalize_url_path_key(&root_url);

    let auth_header = webdav_basic_auth_header(source);
    if let Some(ref auth) = auth_header {
        register_artwork_auth_header(&base_clean, "Authorization", auth);
    }

    let max_depth = if source.recursive { MAX_WEBDAV_DEPTH } else { 0 };
    let mut visited_dirs: HashSet<String> = HashSet::new();
    visited_dirs.insert(root_path_key.clone());

    let mut queue: Vec<(Url, usize)> = vec![(root_url.clone(), 0)];
    let mut all_records: Vec<TrackRecord> = Vec::new();
    let src_name = source_display_name(source);

    while let Some((dir_url, depth)) = queue.pop() {
        if all_records.len() >= MAX_WEBDAV_FILES {
            break;
        }
        let entries = match webdav_propfind(dir_url.as_str(), auth_header.as_deref(), "1").await {
            Ok(v) => v,
            Err(e) => {
                if depth == 0 {
                    return Err(e);
                }
                continue;
            }
        };

        let cur_dir_key = normalize_url_path_key(&dir_url);
        let folder_name = cur_dir_key
            .rsplit('/')
            .find(|s| !s.is_empty())
            .map(|s| s.to_string())
            .unwrap_or_else(|| src_name.clone());
        let folder_id = format!(
            "wdv-{}-{}",
            source.id,
            &md5_hex(cur_dir_key.as_bytes())[..12]
        );

        let mut folder_cover_url: Option<String> = None;
        let mut dir_audio_items: Vec<(Url, String, u64)> = Vec::new();

        for entry in entries {
            let Ok(mut resolved) = dir_url.join(&entry.href) else {
                continue;
            };
            // Preserve HTTPS behind reverse-proxied WebDAV servers that emit `http://` hrefs
            if root_url.scheme() == "https"
                && resolved.scheme() == "http"
                && resolved.host_str() == root_url.host_str()
            {
                let _ = resolved.set_scheme("https");
                if resolved.port().is_none() {
                    let _ = resolved.set_port(root_url.port());
                }
            }
            let entry_key = normalize_url_path_key(&resolved);
            // Skip self-directory returned by PROPFIND Depth: 1
            if entry_key == cur_dir_key {
                continue;
            }

            if entry.is_collection {
                if depth < max_depth && visited_dirs.insert(entry_key) {
                    if let Ok(sub_url) = Url::parse(&ensure_trailing_slash(resolved.as_str())) {
                        queue.push((sub_url, depth + 1));
                    }
                }
                continue;
            }

            let file_name = entry_key
                .rsplit('/')
                .next()
                .map(|s| s.to_string())
                .or(entry.display_name)
                .unwrap_or_default();
            if file_name.is_empty() {
                continue;
            }

            let lower_name = file_name.to_ascii_lowercase();
            if folder_cover_url.is_none()
                && SIDECAR_ARTWORK_NAMES.iter().any(|&c| c == lower_name)
            {
                folder_cover_url = Some(resolved.to_string());
                continue;
            }

            let ext = Path::new(&file_name)
                .extension()
                .and_then(|s| s.to_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            if is_audio_extension(&ext) {
                dir_audio_items.push((resolved, file_name, entry.content_length));
            }
        }

        for (item_url, file_name, content_len) in dir_audio_items {
            if all_records.len() >= MAX_WEBDAV_FILES {
                break;
            }
            let item_key = normalize_url_path_key(&item_url);
            let rel_path = item_key
                .strip_prefix(&root_path_key)
                .unwrap_or(&item_key)
                .trim_start_matches('/');
            let ext = Path::new(&file_name)
                .extension()
                .and_then(|s| s.to_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            let stem = Path::new(&file_name)
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or(&file_name);
            let (track_no, fn_artist, fn_title) = parse_filename_fallback(stem);
            let track_id = build_webdav_track_id(&source.id, rel_path);
            let codec = codec_from_ext(&ext);
            let mut audio_traits = Vec::new();
            if matches!(ext.as_str(), "flac" | "alac" | "wav") {
                audio_traits.push("lossless".to_string());
            }

            // Rough duration hint from size only if completely unknown? Keep 0.0 so player updates exact MF duration.
            let _ = content_len;

            let track = AgentTrackInput {
                id: track_id,
                catalog_id: None,
                kind: Some("local-song".to_string()),
                name: fn_title,
                artist_name: fn_artist.unwrap_or_else(|| src_name.clone()),
                album_name: folder_name.clone(),
                duration_sec: 0.0,
                artwork_url: folder_cover_url.clone(),
                audio_traits,
            };

            let rec = TrackRecord {
                track,
                source_id: source.id.clone(),
                source_kind: LocalSourceKind::WebDav,
                file_ext: ext,
                codec,
                bitrate_kbps: 0,
                sample_rate: 0,
                bit_depth: 0,
                track_number: track_no,
                mtime_secs: 0,
                folder_id: folder_id.clone(),
                folder_name: folder_name.clone(),
                folder_kind: "webdav-folder".to_string(),
                album_from_tag: false,
                local_path: None,
                webdav_url: Some(item_url.to_string()),
            };
            store_track_record(&rec);
            all_records.push(rec);
        }
    }

    Ok(all_records)
}

// ============================================================================
// Subsonic / OpenSubsonic / Navidrome Client
// ============================================================================

fn normalize_subsonic_base_url(raw: &str) -> String {
    let mut base = normalize_http_base_url(raw);
    if let Some(stripped) = base.strip_suffix("/rest") {
        base = stripped.trim_end_matches('/').to_string();
    }
    base
}

fn generate_subsonic_salt() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0x5A5A_1234_5678);
    let seq = SALT_COUNTER.fetch_add(1, Ordering::Relaxed);
    let h = md5_hex(format!("{nanos}-{seq}-amlight").as_bytes());
    h[..8].to_string()
}

fn deterministic_cover_salt(source_id: &str) -> String {
    let h = md5_hex(format!("cover-art-salt:{source_id}").as_bytes());
    h[..8].to_string()
}

fn build_subsonic_url_with_salt(
    base_raw: &str,
    username: &str,
    password: &str,
    salt: &str,
    endpoint: &str,
    extra_params: &[(&str, &str)],
) -> Result<String, String> {
    let base = normalize_subsonic_base_url(base_raw);
    let ep = endpoint.trim_start_matches('/');
    let full = format!("{base}/rest/{ep}");
    let mut url = Url::parse(&full).map_err(|e| format!("Subsonic 地址无效: {e}"))?;
    let token = md5_hex(format!("{password}{salt}").as_bytes());

    {
        let mut qp = url.query_pairs_mut();
        qp.append_pair("u", username);
        qp.append_pair("t", &token);
        qp.append_pair("s", salt);
        qp.append_pair("v", SUBSONIC_API_VERSION);
        qp.append_pair("c", SUBSONIC_CLIENT_NAME);
        qp.append_pair("f", "json");
        for &(k, v) in extra_params {
            qp.append_pair(k, v);
        }
    }

    Ok(url.to_string())
}

fn build_subsonic_url(
    source: &LocalNasSource,
    endpoint: &str,
    extra_params: &[(&str, &str)],
) -> Result<String, String> {
    let salt = generate_subsonic_salt();
    build_subsonic_url_with_salt(
        &source.path_or_url,
        &source.username,
        &source.password,
        &salt,
        endpoint,
        extra_params,
    )
}

fn build_subsonic_cover_url(source: &LocalNasSource, cover_id: &str) -> Option<String> {
    let cid = cover_id.trim();
    if cid.is_empty() {
        return None;
    }
    let salt = deterministic_cover_salt(&source.id);
    build_subsonic_url_with_salt(
        &source.path_or_url,
        &source.username,
        &source.password,
        &salt,
        "getCoverArt.view",
        &[("id", cid), ("size", "600")],
    )
    .ok()
}

fn parse_subsonic_envelope(json: &Value) -> Result<&Value, String> {
    let inner = json
        .get("subsonic-response")
        .ok_or_else(|| "Subsonic 响应缺少 subsonic-response 字段".to_string())?;
    let status = inner
        .get("status")
        .and_then(Value::as_str)
        .unwrap_or("failed");
    if status.eq_ignore_ascii_case("ok") {
        return Ok(inner);
    }
    let code = inner
        .pointer("/error/code")
        .and_then(Value::as_i64)
        .unwrap_or(-1);
    let msg = inner
        .pointer("/error/message")
        .and_then(Value::as_str)
        .unwrap_or("Subsonic 请求失败");
    Err(format!("Subsonic 错误 ({code}): {msg}"))
}

async fn subsonic_get_json(
    source: &LocalNasSource,
    endpoint: &str,
    extra_params: &[(&str, &str)],
) -> Result<Value, String> {
    let url = build_subsonic_url(source, endpoint, extra_params)?;
    let resp = LOCAL_HTTP
        .get(&url)
        .send()
        .await
        .map_err(|e| format!("Subsonic 连接失败: {e}"))?;
    let status = resp.status();
    if !status.is_success() {
        return Err(format!("Subsonic 返回 HTTP {}", status.as_u16()));
    }
    let val: Value = resp
        .json()
        .await
        .map_err(|e| format!("解析 Subsonic JSON 失败: {e}"))?;
    let _ = parse_subsonic_envelope(&val)?;
    Ok(val)
}

fn json_str_or_num(v: &Value, key: &str) -> Option<String> {
    let f = v.get(key)?;
    if let Some(s) = f.as_str() {
        let t = s.trim();
        if !t.is_empty() {
            return Some(t.to_string());
        }
    } else if let Some(n) = f.as_i64() {
        return Some(n.to_string());
    } else if let Some(n) = f.as_u64() {
        return Some(n.to_string());
    }
    None
}

fn json_u32(v: &Value, key: &str) -> u32 {
    v.get(key)
        .and_then(|x| {
            x.as_u64()
                .or_else(|| x.as_str().and_then(|s| s.parse::<u64>().ok()))
        })
        .unwrap_or(0) as u32
}

fn json_f64(v: &Value, key: &str) -> f64 {
    v.get(key)
        .and_then(|x| {
            x.as_f64()
                .or_else(|| x.as_str().and_then(|s| s.parse::<f64>().ok()))
        })
        .unwrap_or(0.0)
}

fn parse_subsonic_song(source: &LocalNasSource, v: &Value) -> Option<AgentTrackInput> {
    let song_id = json_str_or_num(v, "id")?;
    let title = json_str_or_num(v, "title").unwrap_or_else(|| "未知曲目".to_string());
    let artist = json_str_or_num(v, "artist").unwrap_or_else(|| "未知艺人".to_string());
    let album = json_str_or_num(v, "album").unwrap_or_else(|| "未知专辑".to_string());
    let duration_sec = json_f64(v, "duration");
    let cover_url = json_str_or_num(v, "coverArt")
        .or_else(|| json_str_or_num(v, "albumId"))
        .and_then(|cid| build_subsonic_cover_url(source, &cid));
    let suffix = json_str_or_num(v, "suffix")
        .unwrap_or_else(|| "mp3".to_string())
        .to_ascii_lowercase();
    let bitrate_kbps = json_u32(v, "bitRate");
    let sample_rate = json_u32(v, "samplingRate");
    let bit_depth = json_u32(v, "bitDepth");
    let track_no = json_u32(v, "track");

    let mut audio_traits = Vec::new();
    if matches!(suffix.as_str(), "flac" | "alac" | "wav" | "aiff") {
        audio_traits.push("lossless".to_string());
        if sample_rate > 48_000 || bit_depth >= 24 {
            audio_traits.push("hi-res-lossless".to_string());
        }
    }

    let full_id = format!("subsonic:{}:{song_id}", source.id);
    let track = AgentTrackInput {
        id: full_id.clone(),
        catalog_id: Some(song_id),
        kind: Some("local-song".to_string()),
        name: title,
        artist_name: artist,
        album_name: album,
        duration_sec,
        artwork_url: cover_url,
        audio_traits,
    };

    let rec = TrackRecord {
        track: track.clone(),
        source_id: source.id.clone(),
        source_kind: LocalSourceKind::Subsonic,
        file_ext: suffix.clone(),
        codec: codec_from_ext(&suffix),
        bitrate_kbps,
        sample_rate,
        bit_depth,
        track_number: if track_no > 0 { Some(track_no) } else { None },
        mtime_secs: 0,
        folder_id: String::new(),
        folder_name: source_display_name(source),
        folder_kind: "subsonic-album".to_string(),
        album_from_tag: true,
        local_path: None,
        webdav_url: None,
    };
    store_track_record(&rec);
    Some(track)
}

fn parse_subsonic_album_card(source: &LocalNasSource, v: &Value) -> Option<LocalCard> {
    let album_id = json_str_or_num(v, "id")?;
    let title = json_str_or_num(v, "name")
        .or_else(|| json_str_or_num(v, "title"))
        .unwrap_or_else(|| "未知专辑".to_string());
    let artist = json_str_or_num(v, "artist").unwrap_or_else(|| source_display_name(source));
    let song_count = json_u32(v, "songCount");
    let year = json_u32(v, "year");
    let cover = json_str_or_num(v, "coverArt")
        .and_then(|cid| build_subsonic_cover_url(source, &cid));

    let subtitle = if year > 0 {
        format!("{artist} · {year}")
    } else if song_count > 0 {
        format!("{artist} · {song_count} 首")
    } else {
        artist
    };

    Some(LocalCard {
        id: format!("{}:{album_id}", source.id),
        kind: "subsonic-album".to_string(),
        title,
        subtitle,
        description: source_display_name(source),
        artwork_url: cover,
        badge: Some("Subsonic".to_string()),
        track_input: None,
    })
}

fn parse_subsonic_artist_card(source: &LocalNasSource, v: &Value) -> Option<LocalCard> {
    let artist_id = json_str_or_num(v, "id")?;
    let name = json_str_or_num(v, "name").unwrap_or_else(|| "未知艺人".to_string());
    let album_count = json_u32(v, "albumCount");
    let cover = json_str_or_num(v, "coverArt")
        .and_then(|cid| build_subsonic_cover_url(source, &cid));
    let subtitle = if album_count > 0 {
        format!("{album_count} 张专辑")
    } else {
        source_display_name(source)
    };
    Some(LocalCard {
        id: format!("{}:{artist_id}", source.id),
        kind: "subsonic-artist".to_string(),
        title: name,
        subtitle,
        description: source_display_name(source),
        artwork_url: cover,
        badge: Some("艺人".to_string()),
        track_input: None,
    })
}

fn parse_subsonic_playlist_card(source: &LocalNasSource, v: &Value) -> Option<LocalCard> {
    let pl_id = json_str_or_num(v, "id")?;
    let name = json_str_or_num(v, "name").unwrap_or_else(|| "Subsonic 歌单".to_string());
    let song_count = json_u32(v, "songCount");
    let comment = json_str_or_num(v, "comment").unwrap_or_default();
    let cover = json_str_or_num(v, "coverArt")
        .and_then(|cid| build_subsonic_cover_url(source, &cid));
    let subtitle = if song_count > 0 {
        format!("{song_count} 首曲目 · {}", source_display_name(source))
    } else {
        source_display_name(source)
    };
    Some(LocalCard {
        id: format!("{}:{pl_id}", source.id),
        kind: "subsonic-playlist".to_string(),
        title: name,
        subtitle,
        description: comment,
        artwork_url: cover,
        badge: Some("歌单".to_string()),
        track_input: None,
    })
}

#[derive(Default)]
struct SubsonicSourceData {
    albums: Vec<LocalCard>,
    artists: Vec<LocalCard>,
    playlists: Vec<LocalCard>,
    songs: Vec<AgentTrackInput>,
}

async fn fetch_subsonic_source_home(source: &LocalNasSource) -> Result<SubsonicSourceData, String> {
    let (newest_res, recent_res, artists_res, playlists_res, random_res) = tokio::join!(
        subsonic_get_json(source, "getAlbumList2.view", &[("type", "newest"), ("size", "40")]),
        subsonic_get_json(source, "getAlbumList2.view", &[("type", "recent"), ("size", "20")]),
        subsonic_get_json(source, "getArtists.view", &[]),
        subsonic_get_json(source, "getPlaylists.view", &[]),
        subsonic_get_json(source, "getRandomSongs.view", &[("size", "24")]),
    );

    // If every single call failed, surface the primary error
    if newest_res.is_err() && artists_res.is_err() && playlists_res.is_err() {
        return Err(newest_res
            .err()
            .or_else(|| artists_res.err())
            .unwrap_or_else(|| "Subsonic 连接失败".to_string()));
    }

    let mut data = SubsonicSourceData::default();
    let mut seen_albums: HashSet<String> = HashSet::new();

    for res in [newest_res, recent_res] {
        if let Ok(val) = res {
            if let Some(arr) = val
                .pointer("/subsonic-response/albumList2/album")
                .and_then(Value::as_array)
            {
                for item in arr {
                    if let Some(card) = parse_subsonic_album_card(source, item) {
                        if seen_albums.insert(card.id.clone()) {
                            data.albums.push(card);
                        }
                    }
                }
            }
        }
    }

    if let Ok(val) = artists_res {
        if let Some(indices) = val
            .pointer("/subsonic-response/artists/index")
            .and_then(Value::as_array)
        {
            for idx in indices {
                if let Some(arr) = idx.get("artist").and_then(Value::as_array) {
                    for a in arr {
                        if let Some(card) = parse_subsonic_artist_card(source, a) {
                            data.artists.push(card);
                        }
                    }
                }
            }
        }
    }

    if let Ok(val) = playlists_res {
        if let Some(arr) = val
            .pointer("/subsonic-response/playlists/playlist")
            .and_then(Value::as_array)
        {
            for pl in arr {
                if let Some(card) = parse_subsonic_playlist_card(source, pl) {
                    data.playlists.push(card);
                }
            }
        }
    }

    if let Ok(val) = random_res {
        if let Some(arr) = val
            .pointer("/subsonic-response/randomSongs/song")
            .and_then(Value::as_array)
        {
            for s in arr {
                if let Some(tr) = parse_subsonic_song(source, s) {
                    data.songs.push(tr);
                }
            }
        }
    }

    Ok(data)
}

fn split_prefixed_source_and_item<'a>(
    sources: &'a [LocalNasSource],
    prefix: &str,
    full: &'a str,
) -> Option<(&'a LocalNasSource, &'a str)> {
    let stripped = if prefix.is_empty() {
        full
    } else {
        full.strip_prefix(prefix)?
    };
    // First match longest exact `source.id:` prefix so even custom source IDs containing `:` resolve cleanly
    let mut best: Option<(&LocalNasSource, &str)> = None;
    for src in sources {
        if let Some(rest) = stripped.strip_prefix(&src.id) {
            if let Some(item_id) = rest.strip_prefix(':') {
                if best.is_none_or(|(prev, _)| src.id.len() > prev.id.len()) {
                    best = Some((src, item_id));
                }
            }
        }
    }
    if best.is_some() {
        return best;
    }
    // Fallback split on first `:`
    let (sid, item_id) = stripped.split_once(':')?;
    sources
        .iter()
        .find(|s| s.id == sid)
        .map(|s| (s, item_id))
}

// ============================================================================
// Shelf & Bundle Builders
// ============================================================================

fn card_to_editorial_item(card: &LocalCard) -> EditorialItem {
    EditorialItem {
        id: card.id.clone(),
        kind: card.kind.clone(),
        play_kind: card.kind.clone(),
        title: card.title.clone(),
        subtitle: card.subtitle.clone(),
        badge: card.badge.clone().unwrap_or_default(),
        artwork_url: card.artwork_url.clone().unwrap_or_default(),
        motion_video_url: None,
        motion_tall_video_url: None,
        storefront: "local".to_string(),
    }
}

fn track_to_editorial_item(track: &AgentTrackInput) -> EditorialItem {
    let badge = if track.audio_traits.iter().any(|t| t == "hi-res-lossless") {
        "Hi-Res".to_string()
    } else if track.audio_traits.iter().any(|t| t == "lossless") {
        "无损".to_string()
    } else {
        "本地".to_string()
    };
    EditorialItem {
        id: track.id.clone(),
        kind: "local-song".to_string(),
        play_kind: "local-song".to_string(),
        title: track.name.clone(),
        subtitle: if track.album_name.is_empty() {
            track.artist_name.clone()
        } else {
            format!("{} · {}", track.artist_name, track.album_name)
        },
        badge,
        artwork_url: track.artwork_url.clone().unwrap_or_default(),
        motion_video_url: None,
        motion_tall_video_url: None,
        storefront: "local".to_string(),
    }
}

fn build_snapshot(
    sources: &[LocalNasSource],
    fingerprint: String,
    mut records: Vec<TrackRecord>,
    mut local_playlists: Vec<PlaylistRecord>,
    subsonic_per_source: Vec<(String, SubsonicSourceData)>,
    warnings: Vec<String>,
) -> CachedSnapshot {
    let enabled_sources: Vec<&LocalNasSource> = sources.iter().filter(|s| s.enabled).collect();

    // Propagate covers to coverless album siblings before building albums/artists/folders/songs
    inherit_album_sibling_artwork(&mut records);

    // Sync any newly inherited covers into M3U playlist tracks & card covers as well
    if !local_playlists.is_empty() {
        let art_by_id: HashMap<&str, &str> = records
            .iter()
            .filter_map(|r| {
                r.track
                    .artwork_url
                    .as_deref()
                    .map(|u| (r.track.id.as_str(), u))
            })
            .collect();
        for pl in &mut local_playlists {
            for tr in &mut pl.tracks {
                if tr.artwork_url.is_none() {
                    if let Some(&u) = art_by_id.get(tr.id.as_str()) {
                        tr.artwork_url = Some(u.to_string());
                    }
                }
            }
            if pl.card.artwork_url.is_none() {
                pl.card.artwork_url = pl.tracks.iter().find_map(|t| t.artwork_url.clone());
            }
            if let Some(ref mut ti) = pl.card.track_input {
                if ti.artwork_url.is_none() {
                    if let Some(&u) = art_by_id.get(ti.id.as_str()) {
                        ti.artwork_url = Some(u.to_string());
                    }
                }
            }
        }
    }

    // Sort records: newest modified first, then album & track number
    records.sort_by(|a, b| {
        b.mtime_secs
            .cmp(&a.mtime_secs)
            .then_with(|| a.track.album_name.cmp(&b.track.album_name))
            .then_with(|| {
                a.track_number
                    .unwrap_or(u32::MAX)
                    .cmp(&b.track_number.unwrap_or(u32::MAX))
            })
            .then_with(|| a.track.name.cmp(&b.track.name))
    });

    // 1. Group local/SMB/WebDAV records into albums, artists, folders
    let mut album_groups: HashMap<String, Vec<TrackRecord>> = HashMap::new();
    let mut artist_groups: HashMap<String, Vec<TrackRecord>> = HashMap::new();
    let mut folder_groups: HashMap<String, Vec<TrackRecord>> = HashMap::new();

    for rec in &records {
        let alb_key = rec.track.album_name.trim().to_ascii_lowercase();
        album_groups.entry(alb_key).or_default().push(rec.clone());

        let art_key = rec.track.artist_name.trim().to_ascii_lowercase();
        artist_groups.entry(art_key).or_default().push(rec.clone());

        folder_groups
            .entry(rec.folder_id.clone())
            .or_default()
            .push(rec.clone());
    }

    // Build album cards & lookup map
    let mut albums: Vec<LocalCard> = Vec::new();
    let mut album_tracks: HashMap<String, (LocalCard, Vec<AgentTrackInput>)> = HashMap::new();
    let mut album_order: Vec<(u64, LocalCard, Vec<AgentTrackInput>, String)> = Vec::new();

    for (alb_key, mut grp) in album_groups {
        let max_mtime = grp.iter().map(|r| r.mtime_secs).max().unwrap_or(0);
        grp.sort_by(|a, b| {
            a.track_number
                .unwrap_or(u32::MAX)
                .cmp(&b.track_number.unwrap_or(u32::MAX))
                .then_with(|| a.track.name.cmp(&b.track.name))
        });

        let album_title = grp
            .first()
            .map(|r| r.track.album_name.clone())
            .unwrap_or_else(|| "未知专辑".to_string());
        let distinct_artists: HashSet<&str> =
            grp.iter().map(|r| r.track.artist_name.as_str()).collect();
        let display_artist = if distinct_artists.len() > 2 {
            "群星".to_string()
        } else {
            grp.first()
                .map(|r| r.track.artist_name.clone())
                .unwrap_or_else(|| "未知艺人".to_string())
        };
        let art = grp.iter().find_map(|r| r.track.artwork_url.clone());
        let has_hires = grp
            .iter()
            .any(|r| r.track.audio_traits.iter().any(|t| t == "hi-res-lossless"));
        let has_lossless = grp
            .iter()
            .any(|r| r.track.audio_traits.iter().any(|t| t == "lossless"));
        let badge = if has_hires {
            Some("Hi-Res".to_string())
        } else if has_lossless {
            Some("无损".to_string())
        } else {
            Some("专辑".to_string())
        };
        let source_id = grp
            .first()
            .map(|r| r.source_id.clone())
            .unwrap_or_default();
        let alb_id = format!("alb-{}", &md5_hex(alb_key.as_bytes())[..16]);
        let tracks: Vec<AgentTrackInput> = grp.into_iter().map(|r| r.track).collect();
        let card = LocalCard {
            id: alb_id,
            kind: "local-album".to_string(),
            title: album_title,
            subtitle: format!("{display_artist} · {} 首", tracks.len()),
            description: format!("{display_artist} 的本地专辑，共 {} 首曲目", tracks.len()),
            artwork_url: art,
            badge,
            track_input: tracks.first().cloned(),
        };
        album_order.push((max_mtime, card, tracks, source_id));
    }

    album_order.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.title.cmp(&b.1.title)));
    let mut source_cards_map: HashMap<String, Vec<LocalCard>> = HashMap::new();
    for (_, card, tracks, sid) in album_order {
        album_tracks.insert(card.id.clone(), (card.clone(), tracks));
        source_cards_map
            .entry(sid)
            .or_default()
            .push(card.clone());
        albums.push(card);
    }

    // Build artist cards & lookup map
    let mut artists: Vec<LocalCard> = Vec::new();
    let mut artist_tracks: HashMap<String, (LocalCard, Vec<AgentTrackInput>, Vec<LocalCard>)> =
        HashMap::new();
    let mut artist_list: Vec<(usize, LocalCard, Vec<AgentTrackInput>, Vec<LocalCard>)> = Vec::new();

    for (art_key, mut grp) in artist_groups {
        grp.sort_by(|a, b| {
            a.track
                .album_name
                .cmp(&b.track.album_name)
                .then_with(|| {
                    a.track_number
                        .unwrap_or(u32::MAX)
                        .cmp(&b.track_number.unwrap_or(u32::MAX))
                })
                .then_with(|| a.track.name.cmp(&b.track.name))
        });
        let artist_name = grp
            .first()
            .map(|r| r.track.artist_name.clone())
            .unwrap_or_else(|| "未知艺人".to_string());
        let art = grp.iter().find_map(|r| r.track.artwork_url.clone());
        let mut rel_album_ids: HashSet<String> = HashSet::new();
        let mut rel_albums: Vec<LocalCard> = Vec::new();
        for rec in &grp {
            let ak = rec.track.album_name.trim().to_ascii_lowercase();
            let aid = format!("alb-{}", &md5_hex(ak.as_bytes())[..16]);
            if rel_album_ids.insert(aid.clone()) {
                if let Some((acard, _)) = album_tracks.get(&aid) {
                    rel_albums.push(acard.clone());
                }
            }
        }
        let tracks: Vec<AgentTrackInput> = grp.into_iter().map(|r| r.track).collect();
        let art_id = format!("art-{}", &md5_hex(art_key.as_bytes())[..16]);
        let card = LocalCard {
            id: art_id,
            kind: "local-artist".to_string(),
            title: artist_name,
            subtitle: format!("{} 首曲目 · {} 张专辑", tracks.len(), rel_albums.len()),
            description: format!("{} 首本地与 NAS 曲目", tracks.len()),
            artwork_url: art,
            badge: Some("艺人".to_string()),
            track_input: tracks.first().cloned(),
        };
        artist_list.push((tracks.len(), card, tracks, rel_albums));
    }
    artist_list.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.title.cmp(&b.1.title)));
    for (_, card, tracks, rel_albums) in artist_list {
        artist_tracks.insert(card.id.clone(), (card.clone(), tracks, rel_albums));
        artists.push(card);
    }

    // Build folder cards & lookup map
    let mut folders: Vec<LocalCard> = Vec::new();
    let mut folder_tracks: HashMap<String, (LocalCard, Vec<AgentTrackInput>)> = HashMap::new();
    let mut folder_list: Vec<(LocalCard, Vec<AgentTrackInput>, String)> = Vec::new();

    for (fid, mut grp) in folder_groups {
        grp.sort_by(|a, b| {
            a.track_number
                .unwrap_or(u32::MAX)
                .cmp(&b.track_number.unwrap_or(u32::MAX))
                .then_with(|| a.track.name.cmp(&b.track.name))
        });
        let first = grp.first().cloned();
        let folder_name = first
            .as_ref()
            .map(|r| r.folder_name.clone())
            .unwrap_or_else(|| "音乐目录".to_string());
        let folder_kind = first
            .as_ref()
            .map(|r| r.folder_kind.clone())
            .unwrap_or_else(|| "local-folder".to_string());
        let sid = first
            .as_ref()
            .map(|r| r.source_id.clone())
            .unwrap_or_default();
        let badge = if folder_kind == "webdav-folder" {
            Some("WebDAV".to_string())
        } else if first
            .as_ref()
            .is_some_and(|r| r.source_kind == LocalSourceKind::SmbShare)
        {
            Some("SMB".to_string())
        } else {
            Some("目录".to_string())
        };
        let art = grp.iter().find_map(|r| r.track.artwork_url.clone());
        let desc = first
            .as_ref()
            .and_then(|r| r.local_path.as_ref().and_then(|p| p.parent()))
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_else(|| folder_name.clone());
        let tracks: Vec<AgentTrackInput> = grp.into_iter().map(|r| r.track).collect();
        let card = LocalCard {
            id: fid,
            kind: folder_kind,
            title: folder_name,
            subtitle: format!("{} 首曲目", tracks.len()),
            description: desc,
            artwork_url: art,
            badge,
            track_input: tracks.first().cloned(),
        };
        folder_list.push((card, tracks, sid));
    }
    folder_list.sort_by(|a, b| a.0.title.cmp(&b.0.title));
    let mut source_folders_map: HashMap<String, Vec<LocalCard>> = HashMap::new();
    for (card, tracks, sid) in folder_list {
        folder_tracks.insert(card.id.clone(), (card.clone(), tracks));
        source_folders_map
            .entry(sid)
            .or_default()
            .push(card.clone());
        folders.push(card);
    }

    // Build playlists map
    let mut playlists: Vec<LocalCard> = Vec::new();
    let mut local_playlists_map: HashMap<String, PlaylistRecord> = HashMap::new();
    for pl in local_playlists {
        playlists.push(pl.card.clone());
        source_folders_map
            .entry(pl.source_id.clone())
            .or_default()
            .push(pl.card.clone());
        local_playlists_map.insert(pl.card.id.clone(), pl);
    }

    // Merge Subsonic items
    let mut subsonic_albums_by_id: HashMap<String, LocalCard> = HashMap::new();
    let mut subsonic_artists_by_id: HashMap<String, LocalCard> = HashMap::new();
    let mut subsonic_playlists_by_id: HashMap<String, LocalCard> = HashMap::new();
    let mut subsonic_songs: Vec<AgentTrackInput> = Vec::new();

    for (sid, sdata) in subsonic_per_source {
        for c in sdata.albums {
            subsonic_albums_by_id.insert(c.id.clone(), c.clone());
            source_cards_map
                .entry(sid.clone())
                .or_default()
                .push(c.clone());
            albums.push(c);
        }
        for c in sdata.artists {
            subsonic_artists_by_id.insert(c.id.clone(), c.clone());
            artists.push(c);
        }
        for c in sdata.playlists {
            subsonic_playlists_by_id.insert(c.id.clone(), c.clone());
            source_cards_map
                .entry(sid.clone())
                .or_default()
                .push(c.clone());
            playlists.push(c);
        }
        subsonic_songs.extend(sdata.songs);
    }

    // Combine songs (local/SMB/WebDAV + Subsonic sample)
    let mut songs: Vec<AgentTrackInput> = records.iter().map(|r| r.track.clone()).collect();
    songs.extend(subsonic_songs.clone());

    // Build Home shelves
    let mut shelves: Vec<EditorialShelf> = Vec::new();
    if !albums.is_empty() {
        shelves.push(EditorialShelf {
            title: "最近添加 / 专辑".to_string(),
            subtitle: format!("共 {} 张本地与 NAS 专辑", albums.len()),
            kind: EditorialShelfKind::SquareShelf,
            items: albums.iter().take(24).map(card_to_editorial_item).collect(),
        });
    }

    let mut dir_and_pl: Vec<EditorialItem> = playlists
        .iter()
        .take(12)
        .map(card_to_editorial_item)
        .collect();
    dir_and_pl.extend(folders.iter().take(18).map(card_to_editorial_item));
    if !dir_and_pl.is_empty() {
        shelves.push(EditorialShelf {
            title: "网络与本地目录 / 歌单".to_string(),
            subtitle: format!("{} 个歌单 · {} 个音乐目录", playlists.len(), folders.len()),
            kind: EditorialShelfKind::SquareShelf,
            items: dir_and_pl,
        });
    }

    if !songs.is_empty() {
        shelves.push(EditorialShelf {
            title: "快速开听".to_string(),
            subtitle: "点击立即通过原生音频引擎直出播放".to_string(),
            kind: EditorialShelfKind::TrackGrid,
            items: songs.iter().take(24).map(track_to_editorial_item).collect(),
        });
    }

    // Build Browse shelves grouped by each enabled source
    let mut browse_shelves: Vec<EditorialShelf> = Vec::new();
    for src in &enabled_sources {
        let mut items: Vec<EditorialItem> = Vec::new();
        let mut seen_ids: HashSet<String> = HashSet::new();
        if let Some(fcards) = source_folders_map.get(&src.id) {
            for c in fcards.iter().take(24) {
                if seen_ids.insert(c.id.clone()) {
                    items.push(card_to_editorial_item(c));
                }
            }
        }
        if let Some(acards) = source_cards_map.get(&src.id) {
            for c in acards.iter().take(24) {
                if seen_ids.insert(c.id.clone()) {
                    items.push(card_to_editorial_item(c));
                }
            }
        }
        if !items.is_empty() {
            let kind_tag = match src.kind {
                LocalSourceKind::LocalFolder => "本地文件夹",
                LocalSourceKind::SmbShare => "SMB 共享",
                LocalSourceKind::WebDav => "WebDAV",
                LocalSourceKind::Subsonic => "Subsonic / Navidrome",
            };
            browse_shelves.push(EditorialShelf {
                title: format!("{kind_tag} · {}", source_display_name(src)),
                subtitle: src.path_or_url.clone(),
                kind: EditorialShelfKind::SquareShelf,
                items,
            });
        }
    }

    let summary_note = if enabled_sources.is_empty() {
        "尚未配置本地文件夹或 NAS 音乐源。请在设置中点击「添加本地文件夹」「打开音频文件」或配置 SMB / WebDAV / Subsonic 音乐库。".to_string()
    } else {
        let base_note = format!(
            "已连接 {} 个源 · {} 首曲目 · {} 张专辑 · {} 个目录",
            enabled_sources.len(),
            songs.len(),
            albums.len(),
            folders.len()
        );
        if warnings.is_empty() {
            base_note
        } else {
            format!("{base_note}（部分源提示：{}）", warnings.join("；"))
        }
    };

    let bundle = LocalHomeBundle {
        shelves,
        browse_shelves,
        albums,
        artists,
        playlists,
        folders,
        songs,
        summary_note,
    };

    CachedSnapshot {
        sources_fingerprint: fingerprint,
        bundle,
        records,
        local_playlists: local_playlists_map,
        album_tracks,
        artist_tracks,
        folder_tracks,
        subsonic_albums_by_id,
        subsonic_artists_by_id,
        subsonic_playlists_by_id,
        subsonic_songs,
    }
}

// ============================================================================
// Public Async API
// ============================================================================

async fn ensure_snapshot(
    sources: &[LocalNasSource],
    force_rescan: bool,
) -> Result<CachedSnapshot, String> {
    let fp = sources_fingerprint(sources);
    if !force_rescan {
        if let Ok(guard) = LAST_SNAPSHOT.read() {
            if let Some(ref snap) = *guard {
                if snap.sources_fingerprint == fp {
                    return Ok(snap.clone());
                }
            }
        }
    }

    let enabled: Vec<LocalNasSource> = sources.iter().filter(|s| s.enabled).cloned().collect();
    if enabled.is_empty() {
        let _ = tokio::task::spawn_blocking(|| {
            let _ = scan_local_and_smb_sources_blocking(Vec::new());
        })
        .await;
        prune_stale_runtime_caches(&[], &[], &HashSet::new());
        let snap = build_snapshot(sources, fp, Vec::new(), Vec::new(), Vec::new(), Vec::new());
        if let Ok(mut guard) = LAST_SNAPSHOT.write() {
            *guard = Some(snap.clone());
        }
        return Ok(snap);
    }

    let local_sources: Vec<LocalNasSource> = enabled
        .iter()
        .filter(|s| matches!(s.kind, LocalSourceKind::LocalFolder | LocalSourceKind::SmbShare))
        .cloned()
        .collect();
    let webdav_sources: Vec<LocalNasSource> = enabled
        .iter()
        .filter(|s| s.kind == LocalSourceKind::WebDav)
        .cloned()
        .collect();
    let subsonic_sources: Vec<LocalNasSource> = enabled
        .iter()
        .filter(|s| s.kind == LocalSourceKind::Subsonic)
        .cloned()
        .collect();

    let local_task = tokio::task::spawn_blocking(move || {
        scan_local_and_smb_sources_blocking(local_sources)
    });

    let webdav_fut = async {
        let mut recs = Vec::new();
        let mut warns = Vec::new();
        for src in &webdav_sources {
            match scan_webdav_source(src).await {
                Ok(mut r) => recs.append(&mut r),
                Err(e) => warns.push(format!("{}: {e}", source_display_name(src))),
            }
        }
        (recs, warns)
    };

    let subsonic_fut = async {
        let mut out = Vec::new();
        let mut warns = Vec::new();
        for src in &subsonic_sources {
            match fetch_subsonic_source_home(src).await {
                Ok(d) => out.push((src.id.clone(), d)),
                Err(e) => warns.push(format!("{}: {e}", source_display_name(src))),
            }
        }
        (out, warns)
    };

    let (local_join, (mut webdav_recs, mut webdav_warns), (subsonic_data, mut sub_warns)) =
        tokio::join!(local_task, webdav_fut, subsonic_fut);

    let (mut all_recs, local_playlists, mut warnings, m3u_extra_recs) =
        local_join.map_err(|e| format!("本地扫描任务异常: {e}"))?;
    all_recs.append(&mut webdav_recs);
    warnings.append(&mut webdav_warns);
    warnings.append(&mut sub_warns);

    let active_source_ids: HashSet<String> = enabled.iter().map(|s| s.id.clone()).collect();
    prune_stale_runtime_caches(&all_recs, &m3u_extra_recs, &active_source_ids);

    let snap = build_snapshot(
        sources,
        fp,
        all_recs,
        local_playlists,
        subsonic_data,
        warnings,
    );
    if let Ok(mut guard) = LAST_SNAPSHOT.write() {
        *guard = Some(snap.clone());
    }
    Ok(snap)
}

pub async fn scan_and_fetch_home(
    sources: &[LocalNasSource],
    force_rescan: bool,
) -> Result<LocalHomeBundle, String> {
    let snap = ensure_snapshot(sources, force_rescan).await?;
    Ok(snap.bundle)
}

fn shuffle_tracks_in_place(tracks: &mut [AgentTrackInput]) {
    if tracks.len() <= 1 {
        return;
    }
    let mut state = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0x9E37_79B9_7F4A_7C15)
        ^ SALT_COUNTER.fetch_add(1, Ordering::Relaxed).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    if state == 0 {
        state = 0xDEAD_BEEF_CAFE_BABE;
    }
    for i in (1..tracks.len()).rev() {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        let j = (state as usize) % (i + 1);
        tracks.swap(i, j);
    }
}

pub async fn fetch_radio_tracks(
    sources: &[LocalNasSource],
) -> Result<Vec<AgentTrackInput>, String> {
    let snap = ensure_snapshot(sources, false).await?;
    let mut tracks: Vec<AgentTrackInput> = snap.records.iter().map(|r| r.track.clone()).collect();
    let mut seen: HashSet<String> = tracks.iter().map(|t| t.id.clone()).collect();

    for src in sources
        .iter()
        .filter(|s| s.enabled && s.kind == LocalSourceKind::Subsonic)
    {
        if let Ok(val) = subsonic_get_json(src, "getRandomSongs.view", &[("size", "40")]).await {
            if let Some(arr) = val
                .pointer("/subsonic-response/randomSongs/song")
                .and_then(Value::as_array)
            {
                for item in arr {
                    if let Some(tr) = parse_subsonic_song(src, item) {
                        if seen.insert(tr.id.clone()) {
                            tracks.push(tr);
                        }
                    }
                }
            }
        }
    }

    if tracks.is_empty() {
        for tr in snap.subsonic_songs {
            if seen.insert(tr.id.clone()) {
                tracks.push(tr);
            }
        }
    }

    if tracks.is_empty() {
        return Err("本地与 NAS 曲库暂无可播放曲目，请先在设置添加本地文件夹或 NAS 源".to_string());
    }

    shuffle_tracks_in_place(&mut tracks);
    tracks.truncate(60);
    Ok(tracks)
}

pub async fn search_library(
    sources: &[LocalNasSource],
    query: &str,
) -> Result<LocalSearchResult, String> {
    let q = query.trim();
    if q.is_empty() {
        return Ok(LocalSearchResult::default());
    }
    let ql = q.to_lowercase();
    let snap = ensure_snapshot(sources, false).await?;

    let mut out = LocalSearchResult::default();
    let mut seen_songs: HashSet<String> = HashSet::new();
    let mut seen_albums: HashSet<String> = HashSet::new();
    let mut seen_artists: HashSet<String> = HashSet::new();
    let mut seen_playlists: HashSet<String> = HashSet::new();

    for rec in &snap.records {
        let t = &rec.track;
        if t.name.to_lowercase().contains(&ql)
            || t.artist_name.to_lowercase().contains(&ql)
            || t.album_name.to_lowercase().contains(&ql)
            || rec.folder_name.to_lowercase().contains(&ql)
        {
            if seen_songs.insert(t.id.clone()) {
                out.songs.push(t.clone());
            }
        }
    }

    for card in &snap.bundle.albums {
        if card.title.to_lowercase().contains(&ql) || card.subtitle.to_lowercase().contains(&ql) {
            if seen_albums.insert(card.id.clone()) {
                out.albums.push(card.clone());
            }
        }
    }

    for card in &snap.bundle.artists {
        if card.title.to_lowercase().contains(&ql) {
            if seen_artists.insert(card.id.clone()) {
                out.artists.push(card.clone());
            }
        }
    }

    for card in snap
        .bundle
        .playlists
        .iter()
        .chain(snap.bundle.folders.iter())
    {
        if card.title.to_lowercase().contains(&ql) || card.description.to_lowercase().contains(&ql) {
            if seen_playlists.insert(card.id.clone()) {
                out.playlists.push(card.clone());
            }
        }
    }

    // Query live Subsonic search3.view on enabled Subsonic sources
    for src in sources
        .iter()
        .filter(|s| s.enabled && s.kind == LocalSourceKind::Subsonic)
    {
        if let Ok(val) = subsonic_get_json(
            src,
            "search3.view",
            &[
                ("query", q),
                ("songCount", "30"),
                ("albumCount", "15"),
                ("artistCount", "10"),
            ],
        )
        .await
        {
            if let Some(arr) = val
                .pointer("/subsonic-response/searchResult3/song")
                .and_then(Value::as_array)
            {
                for item in arr {
                    if let Some(tr) = parse_subsonic_song(src, item) {
                        if seen_songs.insert(tr.id.clone()) {
                            out.songs.push(tr);
                        }
                    }
                }
            }
            if let Some(arr) = val
                .pointer("/subsonic-response/searchResult3/album")
                .and_then(Value::as_array)
            {
                for item in arr {
                    if let Some(c) = parse_subsonic_album_card(src, item) {
                        if seen_albums.insert(c.id.clone()) {
                            out.albums.push(c);
                        }
                    }
                }
            }
            if let Some(arr) = val
                .pointer("/subsonic-response/searchResult3/artist")
                .and_then(Value::as_array)
            {
                for item in arr {
                    if let Some(c) = parse_subsonic_artist_card(src, item) {
                        if seen_artists.insert(c.id.clone()) {
                            out.artists.push(c);
                        }
                    }
                }
            }
        }
    }

    out.songs.truncate(120);
    out.albums.truncate(40);
    out.artists.truncate(30);
    out.playlists.truncate(30);
    Ok(out)
}

pub async fn fetch_detail(
    sources: &[LocalNasSource],
    kind: &str,
    id: &str,
) -> Result<LocalDetail, String> {
    let k = kind.trim();
    match k {
        "local-song" => {
            if let Ok(guard) = TRACK_RECORDS_BY_ID.read() {
                if let Some(rec) = guard.get(id) {
                    return Ok(LocalDetail {
                        id: id.to_string(),
                        kind: "local-song".to_string(),
                        title: rec.track.name.clone(),
                        subtitle: rec.track.artist_name.clone(),
                        description: rec.track.album_name.clone(),
                        artwork_url: rec.track.artwork_url.clone(),
                        tracks: vec![rec.track.clone()],
                        related_albums: Vec::new(),
                    });
                }
            }
            let snap = ensure_snapshot(sources, false).await?;
            if let Some(rec) = snap.records.iter().find(|r| r.track.id == id) {
                return Ok(LocalDetail {
                    id: id.to_string(),
                    kind: "local-song".to_string(),
                    title: rec.track.name.clone(),
                    subtitle: rec.track.artist_name.clone(),
                    description: rec.track.album_name.clone(),
                    artwork_url: rec.track.artwork_url.clone(),
                    tracks: vec![rec.track.clone()],
                    related_albums: Vec::new(),
                });
            }
            Err("未找到该本地曲目".to_string())
        }
        "local-album" => {
            let snap = ensure_snapshot(sources, false).await?;
            let (card, tracks) = snap
                .album_tracks
                .get(id)
                .cloned()
                .ok_or_else(|| "未找到该本地专辑".to_string())?;
            let artist_hint = tracks
                .first()
                .map(|t| t.artist_name.to_lowercase())
                .unwrap_or_default();
            let related: Vec<LocalCard> = snap
                .bundle
                .albums
                .iter()
                .filter(|c| {
                    c.id != id
                        && !artist_hint.is_empty()
                        && c.subtitle.to_lowercase().contains(&artist_hint)
                })
                .take(8)
                .cloned()
                .collect();
            Ok(LocalDetail {
                id: card.id,
                kind: card.kind,
                title: card.title,
                subtitle: card.subtitle,
                description: card.description,
                artwork_url: card.artwork_url,
                tracks,
                related_albums: related,
            })
        }
        "local-artist" => {
            let snap = ensure_snapshot(sources, false).await?;
            let (card, tracks, related_albums) = snap
                .artist_tracks
                .get(id)
                .cloned()
                .ok_or_else(|| "未找到该本地艺人".to_string())?;
            Ok(LocalDetail {
                id: card.id,
                kind: card.kind,
                title: card.title,
                subtitle: card.subtitle,
                description: card.description,
                artwork_url: card.artwork_url,
                tracks,
                related_albums,
            })
        }
        "local-folder" | "webdav-folder" => {
            let snap = ensure_snapshot(sources, false).await?;
            let (card, tracks) = snap
                .folder_tracks
                .get(id)
                .cloned()
                .ok_or_else(|| "未找到该音乐目录".to_string())?;
            let related: Vec<LocalCard> = snap
                .bundle
                .folders
                .iter()
                .filter(|c| c.id != id && c.kind == card.kind)
                .take(8)
                .cloned()
                .collect();
            Ok(LocalDetail {
                id: card.id,
                kind: card.kind,
                title: card.title,
                subtitle: card.subtitle,
                description: card.description,
                artwork_url: card.artwork_url,
                tracks,
                related_albums: related,
            })
        }
        "local-playlist" => {
            let snap = ensure_snapshot(sources, false).await?;
            let pl = snap
                .local_playlists
                .get(id)
                .cloned()
                .ok_or_else(|| "未找到该本地歌单".to_string())?;
            Ok(LocalDetail {
                id: pl.card.id,
                kind: pl.card.kind,
                title: pl.card.title,
                subtitle: pl.card.subtitle,
                description: pl.card.description,
                artwork_url: pl.card.artwork_url,
                tracks: pl.tracks,
                related_albums: Vec::new(),
            })
        }
        "subsonic-album" => {
            let (src, album_id) = split_prefixed_source_and_item(sources, "", id)
                .ok_or_else(|| "找不到对应的 Subsonic 源".to_string())?;
            let val = subsonic_get_json(src, "getAlbum.view", &[("id", album_id)]).await?;
            let alb = val
                .pointer("/subsonic-response/album")
                .ok_or_else(|| "Subsonic 专辑响应为空".to_string())?;
            let title = json_str_or_num(alb, "name").unwrap_or_else(|| "Subsonic 专辑".to_string());
            let artist = json_str_or_num(alb, "artist").unwrap_or_else(|| source_display_name(src));
            let year = json_u32(alb, "year");
            let cover = json_str_or_num(alb, "coverArt")
                .and_then(|cid| build_subsonic_cover_url(src, &cid));
            let mut tracks = Vec::new();
            if let Some(arr) = alb.get("song").and_then(Value::as_array) {
                for item in arr {
                    if let Some(tr) = parse_subsonic_song(src, item) {
                        tracks.push(tr);
                    }
                }
            }
            let subtitle = if year > 0 {
                format!("{artist} · {year} · {} 首", tracks.len())
            } else {
                format!("{artist} · {} 首", tracks.len())
            };
            Ok(LocalDetail {
                id: id.to_string(),
                kind: "subsonic-album".to_string(),
                title,
                subtitle,
                description: source_display_name(src),
                artwork_url: cover.or_else(|| tracks.first().and_then(|t| t.artwork_url.clone())),
                tracks,
                related_albums: Vec::new(),
            })
        }
        "subsonic-artist" => {
            let (src, artist_id) = split_prefixed_source_and_item(sources, "", id)
                .ok_or_else(|| "找不到对应的 Subsonic 源".to_string())?;
            let val = subsonic_get_json(src, "getArtist.view", &[("id", artist_id)]).await?;
            let art_v = val
                .pointer("/subsonic-response/artist")
                .ok_or_else(|| "Subsonic 艺人响应为空".to_string())?;
            let name = json_str_or_num(art_v, "name").unwrap_or_else(|| "Subsonic 艺人".to_string());
            let cover = json_str_or_num(art_v, "coverArt")
                .and_then(|cid| build_subsonic_cover_url(src, &cid));

            let mut related_albums = Vec::new();
            let mut first_album_raw_id: Option<String> = None;
            if let Some(arr) = art_v.get("album").and_then(Value::as_array) {
                for a in arr {
                    if first_album_raw_id.is_none() {
                        first_album_raw_id = json_str_or_num(a, "id");
                    }
                    if let Some(c) = parse_subsonic_album_card(src, a) {
                        related_albums.push(c);
                    }
                }
            }

            // Populate playable artist tracks via getTopSongs or fallback to first album
            let mut tracks = Vec::new();
            if let Ok(top_v) =
                subsonic_get_json(src, "getTopSongs.view", &[("artist", &name), ("count", "30")])
                    .await
            {
                if let Some(arr) = top_v
                    .pointer("/subsonic-response/topSongs/song")
                    .and_then(Value::as_array)
                {
                    for s in arr {
                        if let Some(tr) = parse_subsonic_song(src, s) {
                            tracks.push(tr);
                        }
                    }
                }
            }
            if tracks.is_empty() {
                if let Some(raw_aid) = first_album_raw_id {
                    if let Ok(av) =
                        subsonic_get_json(src, "getAlbum.view", &[("id", &raw_aid)]).await
                    {
                        if let Some(arr) = av
                            .pointer("/subsonic-response/album/song")
                            .and_then(Value::as_array)
                        {
                            for s in arr {
                                if let Some(tr) = parse_subsonic_song(src, s) {
                                    tracks.push(tr);
                                }
                            }
                        }
                    }
                }
            }

            Ok(LocalDetail {
                id: id.to_string(),
                kind: "subsonic-artist".to_string(),
                title: name,
                subtitle: format!("{} 张专辑 · {}", related_albums.len(), source_display_name(src)),
                description: source_display_name(src),
                artwork_url: cover
                    .or_else(|| related_albums.first().and_then(|a| a.artwork_url.clone())),
                tracks,
                related_albums,
            })
        }
        "subsonic-playlist" => {
            let (src, pl_id) = split_prefixed_source_and_item(sources, "", id)
                .ok_or_else(|| "找不到对应的 Subsonic 源".to_string())?;
            let val = subsonic_get_json(src, "getPlaylist.view", &[("id", pl_id)]).await?;
            let pl = val
                .pointer("/subsonic-response/playlist")
                .ok_or_else(|| "Subsonic 歌单响应为空".to_string())?;
            let title =
                json_str_or_num(pl, "name").unwrap_or_else(|| "Subsonic 歌单".to_string());
            let comment = json_str_or_num(pl, "comment").unwrap_or_default();
            let cover = json_str_or_num(pl, "coverArt")
                .and_then(|cid| build_subsonic_cover_url(src, &cid));
            let mut tracks = Vec::new();
            if let Some(arr) = pl.get("entry").and_then(Value::as_array) {
                for item in arr {
                    if let Some(tr) = parse_subsonic_song(src, item) {
                        tracks.push(tr);
                    }
                }
            }
            Ok(LocalDetail {
                id: id.to_string(),
                kind: "subsonic-playlist".to_string(),
                title,
                subtitle: format!("{} 首曲目 · {}", tracks.len(), source_display_name(src)),
                description: comment,
                artwork_url: cover.or_else(|| tracks.first().and_then(|t| t.artwork_url.clone())),
                tracks,
                related_albums: Vec::new(),
            })
        }
        other => {
            // Check cached Subsonic cards if a caller passed an unknown wrapper kind
            let inferred_kind: Option<&'static str> = LAST_SNAPSHOT
                .read()
                .ok()
                .and_then(|guard| {
                    guard.as_ref().and_then(|snap| {
                        if snap.subsonic_albums_by_id.contains_key(id) {
                            Some("subsonic-album")
                        } else if snap.subsonic_artists_by_id.contains_key(id) {
                            Some("subsonic-artist")
                        } else if snap.subsonic_playlists_by_id.contains_key(id) {
                            Some("subsonic-playlist")
                        } else {
                            None
                        }
                    })
                });
            if let Some(sub_kind) = inferred_kind {
                return Box::pin(fetch_detail(sources, sub_kind, id)).await;
            }
            Err(format!("不支持的本地/NAS 详情类型: {other}"))
        }
    }
}

const LOCAL_PATH_EXISTS_TIMEOUT: Duration = Duration::from_secs(4);
const LOCAL_PATH_EXISTS_TIMEOUT_ERR: &str = "访问本地/NAS 音频文件超时（请检查网络共享连接）";

async fn check_path_exists_with_timeout(path: PathBuf, timeout: Duration) -> Result<bool, String> {
    let handle = tokio::task::spawn_blocking(move || path.exists());
    match tokio::time::timeout(timeout, handle).await {
        Ok(Ok(exists)) => Ok(exists),
        Ok(Err(e)) => Err(format!("检查本地/NAS 音频文件失败: {e}")),
        Err(_) => Err(LOCAL_PATH_EXISTS_TIMEOUT_ERR.to_string()),
    }
}

pub async fn resolve_track_stream(
    sources: &[LocalNasSource],
    track_id: &str,
) -> Result<ResolvedAudioStream, String> {
    if track_id.starts_with("local:") {
        let mut path_opt = find_local_track_path(track_id);
        if path_opt.is_none() && !sources.is_empty() {
            let _ = ensure_snapshot(sources, false).await;
            path_opt = find_local_track_path(track_id);
        }
        let path = path_opt.ok_or_else(|| "找不到该本地音频文件路径，请尝试重新扫描曲库".to_string())?;
        if !check_path_exists_with_timeout(path.clone(), LOCAL_PATH_EXISTS_TIMEOUT).await? {
            return Err(format!("音频文件不存在或共享已断开: {}", path.display()));
        }

        let cached_rec = TRACK_RECORDS_BY_ID
            .read()
            .ok()
            .and_then(|g| g.get(track_id).cloned());
        let ext = cached_rec
            .as_ref()
            .map(|r| r.file_ext.clone())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| path_ext_lower(&path));
        let codec = cached_rec
            .as_ref()
            .map(|r| r.codec.clone())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| codec_from_ext(&ext));
        let sr = cached_rec.as_ref().map(|r| r.sample_rate).unwrap_or(0);
        let bd = cached_rec.as_ref().map(|r| r.bit_depth).unwrap_or(0);
        let br = cached_rec.as_ref().map(|r| r.bitrate_kbps).unwrap_or(0);
        let prefix = if cached_rec
            .as_ref()
            .is_some_and(|r| r.source_kind == LocalSourceKind::SmbShare)
        {
            "SMB"
        } else {
            "本地"
        };
        let quality_label = format_quality_label(prefix, &codec, sr, bd, br);

        return Ok(ResolvedAudioStream {
            url: String::new(),
            referer: String::new(),
            cookie: None,
            file_ext: ext,
            quality_label,
            nominal_bitrate_kbps: br,
            is_trial: false,
            codec,
            extra_headers: Vec::new(),
            fallback_urls: Vec::new(),
            local_path: Some(path.to_string_lossy().to_string()),
            use_range_stream: false,
            ..Default::default()
        });
    }

    if track_id.starts_with("webdav:") {
        let (src, encoded_rel) = split_prefixed_source_and_item(sources, "webdav:", track_id)
            .ok_or_else(|| "找不到该 WebDAV 曲目所属的音乐源".to_string())?;
        let cached_rec = TRACK_RECORDS_BY_ID
            .read()
            .ok()
            .and_then(|g| g.get(track_id).cloned());

        let decoded_rel = percent_decode_str(encoded_rel)
            .decode_utf8_lossy()
            .into_owned();
        let full_url = if let Some(u) = cached_rec.as_ref().and_then(|r| r.webdav_url.clone()) {
            u
        } else {
            let base = normalize_http_base_url(&src.path_or_url);
            webdav_join_rel_path(&base, &decoded_rel)?
        };

        let mut extra_headers = Vec::new();
        if let Some(auth) = webdav_basic_auth_header(src) {
            extra_headers.push(("Authorization".to_string(), auth));
        }

        let ext = cached_rec
            .as_ref()
            .map(|r| r.file_ext.clone())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| path_ext_lower(Path::new(&decoded_rel)));
        let codec = cached_rec
            .as_ref()
            .map(|r| r.codec.clone())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| codec_from_ext(&ext));
        let quality_label = if codec.is_empty() {
            "WebDAV".to_string()
        } else {
            format!("WebDAV · {codec}")
        };

        return Ok(ResolvedAudioStream {
            url: full_url,
            referer: String::new(),
            cookie: None,
            file_ext: if ext.is_empty() { "mp3".to_string() } else { ext },
            quality_label,
            nominal_bitrate_kbps: cached_rec.as_ref().map(|r| r.bitrate_kbps).unwrap_or(0),
            is_trial: false,
            codec,
            extra_headers,
            fallback_urls: Vec::new(),
            local_path: None,
            use_range_stream: true,
            ..Default::default()
        });
    }

    if track_id.starts_with("subsonic:") {
        let (src, song_id) = split_prefixed_source_and_item(sources, "subsonic:", track_id)
            .ok_or_else(|| "找不到该 Subsonic 曲目所属的服务器".to_string())?;
        let mut cached_rec = TRACK_RECORDS_BY_ID
            .read()
            .ok()
            .and_then(|g| g.get(track_id).cloned());

        if cached_rec.is_none() {
            if let Ok(val) = subsonic_get_json(src, "getSong.view", &[("id", song_id)]).await {
                if let Some(song_v) = val.pointer("/subsonic-response/song") {
                    let _ = parse_subsonic_song(src, song_v);
                    cached_rec = TRACK_RECORDS_BY_ID
                        .read()
                        .ok()
                        .and_then(|g| g.get(track_id).cloned());
                }
            }
        }

        let stream_url = build_subsonic_url(src, "stream.view", &[("id", song_id)])?;
        let ext = cached_rec
            .as_ref()
            .map(|r| r.file_ext.clone())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "mp3".to_string());
        let codec = cached_rec
            .as_ref()
            .map(|r| r.codec.clone())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| codec_from_ext(&ext));
        let sr = cached_rec.as_ref().map(|r| r.sample_rate).unwrap_or(0);
        let bd = cached_rec.as_ref().map(|r| r.bit_depth).unwrap_or(0);
        let br = cached_rec.as_ref().map(|r| r.bitrate_kbps).unwrap_or(0);
        let quality_label = format_quality_label("Subsonic", &codec, sr, bd, br);

        return Ok(ResolvedAudioStream {
            url: stream_url,
            referer: String::new(),
            cookie: None,
            file_ext: ext,
            quality_label,
            nominal_bitrate_kbps: br,
            is_trial: false,
            codec,
            extra_headers: Vec::new(),
            fallback_urls: Vec::new(),
            local_path: None,
            use_range_stream: true,
            ..Default::default()
        });
    }

    Err(format!("无法识别的本地/NAS 曲目 ID: {track_id}"))
}

pub async fn test_source_connection(source: &LocalNasSource) -> Result<String, String> {
    let raw = source.path_or_url.trim();
    if raw.is_empty() {
        return Err("路径或服务器地址不能为空".to_string());
    }

    match source.kind {
        LocalSourceKind::LocalFolder | LocalSourceKind::SmbShare => {
            let path = normalize_local_or_smb_path(raw);
            let is_smb = source.kind == LocalSourceKind::SmbShare;
            tokio::task::spawn_blocking(move || {
                if !path.exists() {
                    if is_smb {
                        return Err(format!(
                            "无法访问 SMB 共享路径：{}（请确认局域网连通且已在 Windows 资源管理器保存访问凭据）",
                            path.display()
                        ));
                    }
                    return Err(format!("本地路径不存在：{}", path.display()));
                }
                if !path.is_dir() {
                    return Err(format!("目标路径不是文件夹：{}", path.display()));
                }
                let rd = fs::read_dir(&path)
                    .map_err(|e| format!("无法读取目录 {}: {e}", path.display()))?;
                let mut total = 0usize;
                let mut audio = 0usize;
                let mut dirs = 0usize;
                for entry in rd.flatten().take(200) {
                    total += 1;
                    let p = entry.path();
                    if p.is_dir() {
                        dirs += 1;
                    } else if is_audio_extension(&path_ext_lower(&p)) {
                        audio += 1;
                    }
                }
                let kind_label = if is_smb { "SMB 共享" } else { "本地文件夹" };
                if audio > 0 {
                    Ok(format!(
                        "{kind_label}连接成功，顶层发现 {audio} 个音频文件、{dirs} 个子目录"
                    ))
                } else {
                    Ok(format!(
                        "{kind_label}连接成功，顶层发现 {total} 项（{dirs} 个子目录）"
                    ))
                }
            })
            .await
            .map_err(|e| format!("检测任务异常: {e}"))?
        }
        LocalSourceKind::WebDav => {
            let base = normalize_http_base_url(raw);
            let url = ensure_trailing_slash(&base);
            let auth = webdav_basic_auth_header(source);
            if let Some(ref hdr) = auth {
                register_artwork_auth_header(&base, "Authorization", hdr);
            }
            let entries = match webdav_propfind(&url, auth.as_deref(), "1").await {
                Ok(v) => v,
                Err(_) => webdav_propfind(&url, auth.as_deref(), "0").await?,
            };
            let root_key = Url::parse(&url)
                .map(|u| normalize_url_path_key(&u))
                .unwrap_or_default();
            let count = entries
                .iter()
                .filter(|e| {
                    Url::parse(&url)
                        .ok()
                        .and_then(|u| u.join(&e.href).ok())
                        .map(|r| normalize_url_path_key(&r) != root_key)
                        .unwrap_or(true)
                })
                .count();
            Ok(format!("WebDAV 连接成功，发现 {count} 项"))
        }
        LocalSourceKind::Subsonic => {
            let val = subsonic_get_json(source, "ping.view", &[]).await?;
            let inner = parse_subsonic_envelope(&val)?;
            let srv_type = inner
                .get("type")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .unwrap_or("Subsonic");
            let srv_ver = inner
                .get("serverVersion")
                .or_else(|| inner.get("version"))
                .and_then(Value::as_str)
                .unwrap_or(SUBSONIC_API_VERSION);
            Ok(format!("{srv_type} 连接成功 (v{srv_ver})"))
        }
    }
}

// ============================================================================
// Real-Time Native Win32 Directory Watcher (Zero External Crates)
// ============================================================================

/// Coalesced filesystem change notification emitted by [`start_or_update_watcher`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WatchEvent {
    pub audio_changed: bool,
    pub lyrics_changed: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct WatchSpec {
    canonical_key: String,
    path: PathBuf,
    recursive: bool,
    watch_audio: bool,
    watch_lyrics: bool,
}

fn is_lyrics_extension(ext: &str) -> bool {
    let lower = ext.trim().trim_start_matches('.').to_ascii_lowercase();
    LOCAL_LYRICS_EXTENSIONS.iter().any(|&e| e == lower)
}

fn build_watch_specs(sources: &[LocalNasSource], lyrics_dirs: &[String]) -> Vec<WatchSpec> {
    let mut by_key: HashMap<String, WatchSpec> = HashMap::new();

    let mut upsert = |path: PathBuf, recursive: bool, watch_audio: bool, watch_lyrics: bool| {
        if !path.is_dir() {
            return;
        }
        let key = canonical_path_key(&path);
        if key.is_empty() {
            return;
        }
        by_key
            .entry(key.clone())
            .and_modify(|s| {
                s.recursive |= recursive;
                s.watch_audio |= watch_audio;
                s.watch_lyrics |= watch_lyrics;
            })
            .or_insert(WatchSpec {
                canonical_key: key,
                path,
                recursive,
                watch_audio,
                watch_lyrics,
            });
    };

    for src in sources {
        if !src.enabled || src.kind != LocalSourceKind::LocalFolder {
            continue;
        }
        let root = normalize_local_or_smb_path(&src.path_or_url);
        upsert(root, src.recursive, true, true);
    }

    for sub in discover_lyrics_subfolders(sources) {
        upsert(sub, true, false, true);
    }

    if let Some(default_dir) = default_lyrics_library_dir() {
        upsert(default_dir, true, false, true);
    }

    for raw in lyrics_dirs {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        let dir = normalize_local_or_smb_path(trimmed);
        upsert(dir, true, false, true);
    }

    let mut specs: Vec<WatchSpec> = by_key.into_values().collect();
    specs.sort();

    // Drop child specs strictly covered by an ancestor recursive spec with equal-or-broader masks
    let all_copy = specs.clone();
    specs.retain(|child| {
        !all_copy.iter().any(|parent| {
            parent.canonical_key != child.canonical_key
                && parent.recursive
                && (!child.watch_audio || parent.watch_audio)
                && (!child.watch_lyrics || parent.watch_lyrics)
                && canonical_key_is_under_root(&child.canonical_key, &parent.canonical_key)
        })
    });
    specs
}

fn classify_watch_relative_path(
    spec: &WatchSpec,
    is_dir_remove_or_rename_action: bool,
    rel_name: &str,
    audio_hit: &mut bool,
    lyrics_hit: &mut bool,
) {
    let clean = rel_name.trim();
    if clean.is_empty() {
        return;
    }
    let rel_path = Path::new(clean);
    let ext = path_ext_lower(rel_path);
    if is_audio_extension(&ext) || ext == "m3u" || ext == "m3u8" {
        if spec.watch_audio {
            *audio_hit = true;
        }
    } else if is_lyrics_extension(&ext) {
        if spec.watch_lyrics {
            *lyrics_hit = true;
        }
    } else if ext.is_empty()
        && (is_dir_remove_or_rename_action || spec.path.join(rel_path).is_dir())
    {
        // Directory deleted / renamed (may contain audio or lyric files)
        if spec.watch_audio {
            *audio_hit = true;
        }
        if spec.watch_lyrics {
            *lyrics_hit = true;
        }
    }
}

const WATCH_DEBOUNCE_WINDOW: Duration = Duration::from_millis(400);
const WATCH_DEBOUNCE_MAX_BURST: Duration = Duration::from_millis(2000);

#[derive(Default)]
struct DebounceInner {
    pending: WatchEvent,
    deadline: Option<Instant>,
    first_event_at: Option<Instant>,
    stop: bool,
}

struct DebounceHub {
    state: Mutex<DebounceInner>,
    cv: Condvar,
}

impl DebounceHub {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(DebounceInner::default()),
            cv: Condvar::new(),
        })
    }

    fn record(&self, audio: bool, lyrics: bool) {
        if !audio && !lyrics {
            return;
        }
        let mut g = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if g.stop {
            return;
        }
        g.pending.audio_changed |= audio;
        g.pending.lyrics_changed |= lyrics;
        let now = Instant::now();
        let first = *g.first_event_at.get_or_insert(now);
        let max_dl = first + WATCH_DEBOUNCE_MAX_BURST;
        g.deadline = Some((now + WATCH_DEBOUNCE_WINDOW).min(max_dl));
        self.cv.notify_one();
    }

    fn stop(&self) {
        let mut g = self.state.lock().unwrap_or_else(|e| e.into_inner());
        g.stop = true;
        self.cv.notify_all();
    }
}

#[cfg(target_os = "windows")]
mod win_watcher {
    use super::*;
    use std::ffi::c_void;
    use std::os::windows::ffi::OsStrExt;
    use std::thread::JoinHandle;
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{
        CloseHandle, ERROR_IO_PENDING, ERROR_OPERATION_ABORTED, HANDLE, WAIT_EVENT, WAIT_OBJECT_0,
    };
    use windows::Win32::Storage::FileSystem::{
        CreateFileW, ReadDirectoryChangesW, FILE_ACTION_REMOVED, FILE_ACTION_RENAMED_NEW_NAME,
        FILE_ACTION_RENAMED_OLD_NAME, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OVERLAPPED,
        FILE_LIST_DIRECTORY, FILE_NOTIFY_CHANGE_DIR_NAME, FILE_NOTIFY_CHANGE_FILE_NAME,
        FILE_NOTIFY_CHANGE_LAST_WRITE, FILE_NOTIFY_CHANGE_SIZE, FILE_NOTIFY_INFORMATION,
        FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
    };
    use windows::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
    use windows::Win32::System::Threading::{
        CreateEventW, ResetEvent, SetEvent, WaitForMultipleObjects, INFINITE,
    };

    // Compile-time guarantee matching Win32 `FILE_NOTIFY_INFORMATION` header layout (NextEntryOffset + Action + FileNameLength)
    const _: () = assert!(std::mem::offset_of!(FILE_NOTIFY_INFORMATION, FileName) == 12);

    #[derive(Clone, Copy)]
    struct SendHandle(HANDLE);
    unsafe impl Send for SendHandle {}
    unsafe impl Sync for SendHandle {}

    pub struct LocalLibraryWatcher {
        cancel_event: SendHandle,
        debounce: Arc<DebounceHub>,
        workers: Vec<JoinHandle<()>>,
        dispatcher: Option<JoinHandle<()>>,
    }

    fn open_watch_dir_handle(path: &Path) -> Option<SendHandle> {
        let wide: Vec<u16> = path
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let handle = unsafe {
            CreateFileW(
                PCWSTR(wide.as_ptr()),
                FILE_LIST_DIRECTORY.0,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                None,
                OPEN_EXISTING,
                FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OVERLAPPED,
                None,
            )
        }
        .ok()?;
        if handle.is_invalid() {
            return None;
        }
        Some(SendHandle(handle))
    }

    fn run_dir_watch_loop(
        spec: WatchSpec,
        dir_handle: SendHandle,
        cancel_event: SendHandle,
        debounce: Arc<DebounceHub>,
        ready: Arc<(Mutex<usize>, Condvar)>,
    ) {
        let signal_ready = || {
            let (lock, cv) = &*ready;
            if let Ok(mut cnt) = lock.lock() {
                *cnt += 1;
                cv.notify_all();
            }
        };

        let dir_event = match unsafe { CreateEventW(None, true, false, None) } {
            Ok(h) if !h.is_invalid() => h,
            _ => {
                signal_ready();
                unsafe {
                    let _ = CloseHandle(dir_handle.0);
                }
                return;
            }
        };

        let notify_filter = FILE_NOTIFY_CHANGE_FILE_NAME
            | FILE_NOTIFY_CHANGE_DIR_NAME
            | FILE_NOTIFY_CHANGE_LAST_WRITE
            | FILE_NOTIFY_CHANGE_SIZE;

        // 64 KiB DWORD-aligned notification buffer + heap-pinned OVERLAPPED
        let mut buf: Vec<u32> = vec![0u32; 16 * 1024];
        let mut overlapped = Box::new(OVERLAPPED::default());
        let mut armed_once = false;

        loop {
            unsafe {
                let _ = ResetEvent(dir_event);
            }
            *overlapped = OVERLAPPED {
                hEvent: dir_event,
                ..Default::default()
            };

            let read_res = unsafe {
                ReadDirectoryChangesW(
                    dir_handle.0,
                    buf.as_mut_ptr() as *mut c_void,
                    (buf.len() * 4) as u32,
                    spec.recursive,
                    notify_filter,
                    None,
                    Some(overlapped.as_mut()),
                    None,
                )
            };

            if !armed_once {
                armed_once = true;
                signal_ready();
            }

            if let Err(err) = read_res {
                if err.code() != ERROR_IO_PENDING.to_hresult() {
                    break;
                }
            }

            let wait_handles = [cancel_event.0, dir_event];
            let wait_res = unsafe { WaitForMultipleObjects(&wait_handles, false, INFINITE) };

            if wait_res == WAIT_OBJECT_0 {
                // Cancel pending overlapped I/O and wait for kernel completion BEFORE dropping `buf`/`overlapped`!
                let mut dummy_bytes = 0u32;
                unsafe {
                    let _ = CancelIoEx(dir_handle.0, Some(overlapped.as_ref() as *const OVERLAPPED));
                    let _ = GetOverlappedResult(
                        dir_handle.0,
                        overlapped.as_ref(),
                        &mut dummy_bytes,
                        true,
                    );
                }
                break;
            }

            if wait_res != WAIT_EVENT(WAIT_OBJECT_0.0 + 1) {
                let mut dummy_bytes = 0u32;
                unsafe {
                    let _ = CancelIoEx(dir_handle.0, Some(overlapped.as_ref() as *const OVERLAPPED));
                    let _ = GetOverlappedResult(
                        dir_handle.0,
                        overlapped.as_ref(),
                        &mut dummy_bytes,
                        true,
                    );
                }
                break;
            }

            let mut transferred = 0u32;
            let ov_res = unsafe {
                GetOverlappedResult(dir_handle.0, overlapped.as_ref(), &mut transferred, false)
            };
            match ov_res {
                Ok(()) => {
                    if transferred == 0 {
                        // Kernel notification buffer overflowed: conservatively report change for watched kinds
                        debounce.record(spec.watch_audio, spec.watch_lyrics);
                    } else {
                        let byte_len = (transferred as usize).min(buf.len() * 4);
                        let byte_buf: &[u8] = unsafe {
                            std::slice::from_raw_parts(buf.as_ptr() as *const u8, byte_len)
                        };
                        let mut audio_hit = false;
                        let mut lyrics_hit = false;
                        let mut offset = 0usize;

                        while offset + 12 <= byte_buf.len() {
                            let next_offset = u32::from_le_bytes([
                                byte_buf[offset],
                                byte_buf[offset + 1],
                                byte_buf[offset + 2],
                                byte_buf[offset + 3],
                            ]) as usize;
                            let action = u32::from_le_bytes([
                                byte_buf[offset + 4],
                                byte_buf[offset + 5],
                                byte_buf[offset + 6],
                                byte_buf[offset + 7],
                            ]);
                            let name_bytes = u32::from_le_bytes([
                                byte_buf[offset + 8],
                                byte_buf[offset + 9],
                                byte_buf[offset + 10],
                                byte_buf[offset + 11],
                            ]) as usize;
                            let name_start = offset + 12;
                            let name_end = name_start.saturating_add(name_bytes).min(byte_buf.len());
                            let wide_units: Vec<u16> = byte_buf[name_start..name_end]
                                .chunks_exact(2)
                                .map(|c| u16::from_le_bytes([c[0], c[1]]))
                                .collect();
                            let rel_name = String::from_utf16_lossy(&wide_units);
                            let is_dir_rm_or_ren = action == FILE_ACTION_REMOVED.0
                                || action == FILE_ACTION_RENAMED_OLD_NAME.0
                                || action == FILE_ACTION_RENAMED_NEW_NAME.0;
                            classify_watch_relative_path(
                                &spec,
                                is_dir_rm_or_ren,
                                &rel_name,
                                &mut audio_hit,
                                &mut lyrics_hit,
                            );

                            if next_offset == 0 {
                                break;
                            }
                            let Some(next_pos) = offset.checked_add(next_offset) else {
                                break;
                            };
                            if next_pos <= offset || next_pos >= byte_buf.len() {
                                break;
                            }
                            offset = next_pos;
                        }

                        if audio_hit || lyrics_hit {
                            debounce.record(audio_hit, lyrics_hit);
                        }
                    }
                }
                Err(err) => {
                    if err.code() == ERROR_OPERATION_ABORTED.to_hresult() {
                        break;
                    }
                    // Directory removed or handle invalidated — exit loop cleanly
                    break;
                }
            }
        }

        unsafe {
            let _ = CloseHandle(dir_event);
            let _ = CloseHandle(dir_handle.0);
        }
    }

    impl LocalLibraryWatcher {
        pub fn start(
            specs: Vec<WatchSpec>,
            on_change: Arc<dyn Fn(WatchEvent) + Send + Sync>,
        ) -> Option<Self> {
            let mut opened: Vec<(WatchSpec, SendHandle)> = Vec::with_capacity(specs.len());
            for spec in specs {
                if let Some(handle) = open_watch_dir_handle(&spec.path) {
                    opened.push((spec, handle));
                }
            }
            if opened.is_empty() {
                return None;
            }

            let cancel_raw = match unsafe { CreateEventW(None, true, false, None) } {
                Ok(h) if !h.is_invalid() => h,
                _ => {
                    for (_, h) in opened {
                        unsafe {
                            let _ = CloseHandle(h.0);
                        }
                    }
                    return None;
                }
            };
            let cancel_event = SendHandle(cancel_raw);
            let debounce = DebounceHub::new();

            let disp_hub = Arc::clone(&debounce);
            let disp_cb = Arc::clone(&on_change);
            let dispatcher = std::thread::Builder::new()
                .name("amlight-watch-debounce".to_string())
                .spawn(move || {
                    let mut g = disp_hub.state.lock().unwrap_or_else(|e| e.into_inner());
                    loop {
                        if g.stop {
                            break;
                        }
                        if let Some(dl) = g.deadline {
                            let now = Instant::now();
                            if now >= dl {
                                let ev = std::mem::take(&mut g.pending);
                                g.deadline = None;
                                g.first_event_at = None;
                                drop(g);
                                if ev.audio_changed || ev.lyrics_changed {
                                    (disp_cb)(ev);
                                }
                                g = disp_hub.state.lock().unwrap_or_else(|e| e.into_inner());
                            } else {
                                let (ng, _) = disp_hub
                                    .cv
                                    .wait_timeout(g, dl.saturating_duration_since(now))
                                    .unwrap_or_else(|e| e.into_inner());
                                g = ng;
                            }
                        } else {
                            g = disp_hub.cv.wait(g).unwrap_or_else(|e| e.into_inner());
                        }
                    }
                })
                .ok();

            let expected_workers = opened.len();
            let ready = Arc::new((Mutex::new(0usize), Condvar::new()));
            let mut workers = Vec::with_capacity(expected_workers);

            for (idx, (spec, handle)) in opened.into_iter().enumerate() {
                let hub = Arc::clone(&debounce);
                let rdy = Arc::clone(&ready);
                let spawn_res = std::thread::Builder::new()
                    .name(format!("amlight-dir-watch-{idx}"))
                    .spawn(move || {
                        run_dir_watch_loop(spec, handle, cancel_event, hub, rdy);
                    });
                match spawn_res {
                    Ok(jh) => workers.push(jh),
                    Err(_) => {
                        unsafe {
                            let _ = CloseHandle(handle.0);
                        }
                        let (lock, cv) = &*ready;
                        if let Ok(mut cnt) = lock.lock() {
                            *cnt += 1;
                            cv.notify_all();
                        }
                    }
                }
            }

            // Wait briefly (up to 150ms) for all worker threads to issue their initial ReadDirectoryChangesW
            {
                let (lock, cv) = &*ready;
                let deadline = Instant::now() + Duration::from_millis(150);
                let mut cnt = lock.lock().unwrap_or_else(|e| e.into_inner());
                while *cnt < expected_workers {
                    let now = Instant::now();
                    if now >= deadline {
                        break;
                    }
                    let (nc, _) = cv
                        .wait_timeout(cnt, deadline.saturating_duration_since(now))
                        .unwrap_or_else(|e| e.into_inner());
                    cnt = nc;
                }
            }

            if workers.is_empty() {
                debounce.stop();
                if let Some(d) = dispatcher {
                    let _ = d.join();
                }
                unsafe {
                    let _ = CloseHandle(cancel_event.0);
                }
                return None;
            }

            Some(Self {
                cancel_event,
                debounce,
                workers,
                dispatcher,
            })
        }

        pub fn stop(mut self) {
            unsafe {
                let _ = SetEvent(self.cancel_event.0);
            }
            self.debounce.stop();
            for jh in self.workers.drain(..) {
                let _ = jh.join();
            }
            if let Some(disp) = self.dispatcher.take() {
                let _ = disp.join();
            }
            unsafe {
                let _ = CloseHandle(self.cancel_event.0);
            }
        }
    }
}

#[cfg(not(target_os = "windows"))]
mod win_watcher {
    use super::*;

    pub struct LocalLibraryWatcher;

    impl LocalLibraryWatcher {
        pub fn start(
            _specs: Vec<WatchSpec>,
            _on_change: Arc<dyn Fn(WatchEvent) + Send + Sync>,
        ) -> Option<Self> {
            None
        }

        pub fn stop(self) {}
    }
}

use win_watcher::LocalLibraryWatcher;

#[derive(Default)]
struct WatcherManagerState {
    specs: Vec<WatchSpec>,
    active: Option<LocalLibraryWatcher>,
}

static WATCHER_MANAGER: Lazy<Mutex<WatcherManagerState>> =
    Lazy::new(|| Mutex::new(WatcherManagerState::default()));
static WATCHER_ACTIVE: AtomicBool = AtomicBool::new(false);

/// Starts or updates the native real-time directory watcher covering all enabled `LocalFolder`
/// music sources, configured lyrics directories, default `%LOCALAPPDATA%\AMLight\lyrics`, and
/// discovered sibling `Lyrics/` / `LRC/` / `歌词/` folders.
///
/// - No-op if the normalized watch specs are unchanged and the watcher is already running.
/// - Cleanly cancels and joins old watcher threads before spawning updated watchers.
pub fn start_or_update_watcher(
    sources: &[LocalNasSource],
    lyrics_dirs: &[String],
    on_change: Arc<dyn Fn(WatchEvent) + Send + Sync>,
) {
    let new_specs = build_watch_specs(sources, lyrics_dirs);
    let mut mgr = WATCHER_MANAGER.lock().unwrap_or_else(|e| e.into_inner());

    if mgr.specs == new_specs && (mgr.active.is_some() || new_specs.is_empty()) {
        return;
    }

    if let Some(old) = mgr.active.take() {
        WATCHER_ACTIVE.store(false, Ordering::Release);
        old.stop();
    }

    if new_specs.is_empty() {
        mgr.specs.clear();
        WATCHER_ACTIVE.store(false, Ordering::Release);
        return;
    }

    let started = LocalLibraryWatcher::start(new_specs.clone(), on_change);
    let is_active = started.is_some();
    mgr.specs = new_specs;
    mgr.active = started;
    WATCHER_ACTIVE.store(is_active, Ordering::Release);
}

/// Stops all active native directory watcher threads and releases OS handles cleanly.
pub fn stop_watcher() {
    let mut mgr = WATCHER_MANAGER.lock().unwrap_or_else(|e| e.into_inner());
    mgr.specs.clear();
    WATCHER_ACTIVE.store(false, Ordering::Release);
    if let Some(old) = mgr.active.take() {
        old.stop();
    }
}

/// Returns `true` while at least one native real-time directory watcher thread is active.
pub fn is_watcher_active() -> bool {
    WATCHER_ACTIVE.load(Ordering::Acquire)
}

// Pure byte-slice wrappers for unit tests
#[cfg(test)]
fn parse_flac_bytes(bytes: &[u8]) -> ParsedAudioMeta {
    let mut cur = std::io::Cursor::new(bytes);
    parse_flac_reader(&mut cur, bytes.len() as u64)
}

#[cfg(test)]
fn parse_wav_bytes(bytes: &[u8]) -> ParsedAudioMeta {
    let mut cur = std::io::Cursor::new(bytes);
    parse_wav_reader(&mut cur, bytes.len() as u64)
}

// ============================================================================
// Album-Sibling Inheritance & Automatic Online Cover Matching + Disk Cache
// ============================================================================

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
struct LocalCoverCacheEntry {
    /// `Some(https_url)` on confident match; `None` on negative hit (suppressed until TTL).
    url: Option<String>,
    /// Matched provider tag (`"itunes"`, `"netease"`, `"qq"`), empty for negative hit.
    #[serde(default)]
    source: String,
    /// Unix seconds when this entry was recorded.
    updated_at: u64,
    /// Unix seconds when this entry was last read/written (for bounded eviction).
    #[serde(default)]
    last_used_at: u64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct LocalCoverCacheFile {
    version: u32,
    entries: HashMap<String, LocalCoverCacheEntry>,
}

#[derive(Default)]
struct LocalCoverCacheState {
    loaded: bool,
    loaded_path: Option<PathBuf>,
    file: LocalCoverCacheFile,
}

static LOCAL_COVER_CACHE: Lazy<Mutex<LocalCoverCacheState>> =
    Lazy::new(|| Mutex::new(LocalCoverCacheState::default()));

static LOCAL_COVER_INFLIGHT: Lazy<Mutex<HashSet<String>>> =
    Lazy::new(|| Mutex::new(HashSet::new()));

/// In-memory cooldown (`lookup_key -> unix_secs`) for transient network timeouts/rate-limits so
/// flaky networks NEVER lock tracks into the persisted negative disk cache!
static LOCAL_COVER_TRANSIENT_COOLDOWN: Lazy<Mutex<HashMap<String, u64>>> =
    Lazy::new(|| Mutex::new(HashMap::new()));

static LOCAL_COVER_CACHE_LOADED_FAST: AtomicBool = AtomicBool::new(false);
static LOCAL_COVER_CACHE_HAS_POSITIVE: AtomicBool = AtomicBool::new(false);

pub(crate) fn lookup_track_album_from_tag(track_id: &str) -> Option<bool> {
    let tid = track_id.trim();
    if tid.is_empty() {
        return None;
    }
    TRACK_RECORDS_BY_ID
        .read()
        .ok()
        .and_then(|g| g.get(tid).map(|r| r.album_from_tag))
}

#[cfg(test)]
static TEST_COVER_CACHE_PATH_OVERRIDE: Lazy<Mutex<Option<PathBuf>>> =
    Lazy::new(|| Mutex::new(None));

#[cfg(test)]
pub(crate) fn set_test_cover_cache_path_override(path: Option<PathBuf>) {
    if let Ok(mut g) = TEST_COVER_CACHE_PATH_OVERRIDE.lock() {
        *g = path;
    }
    LOCAL_COVER_CACHE_LOADED_FAST.store(false, Ordering::Release);
    LOCAL_COVER_CACHE_HAS_POSITIVE.store(false, Ordering::Release);
    if let Ok(mut st) = LOCAL_COVER_CACHE.lock() {
        st.loaded = false;
        st.loaded_path = None;
        st.file = LocalCoverCacheFile {
            version: LOCAL_COVER_CACHE_VERSION,
            entries: HashMap::new(),
        };
    }
    if let Ok(mut cd) = LOCAL_COVER_TRANSIENT_COOLDOWN.lock() {
        cd.clear();
    }
}

fn unix_now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn local_cover_cache_path() -> Option<PathBuf> {
    #[cfg(test)]
    if let Ok(g) = TEST_COVER_CACHE_PATH_OVERRIDE.lock() {
        if let Some(ref custom) = *g {
            return Some(custom.clone());
        }
    }
    if is_test_sandbox() {
        return None;
    }
    let base = std::env::var_os("APPDATA")
        .or_else(|| std::env::var_os("LOCALAPPDATA"))
        .map(PathBuf::from)?;
    let dir = base.join("AM-Light");
    let _ = fs::create_dir_all(&dir);
    Some(dir.join("local_cover_cache.json"))
}

fn load_cover_cache_file_from_path(path: &Path) -> LocalCoverCacheFile {
    let Ok(text) = fs::read_to_string(path) else {
        return LocalCoverCacheFile {
            version: LOCAL_COVER_CACHE_VERSION,
            entries: HashMap::new(),
        };
    };
    match serde_json::from_str::<LocalCoverCacheFile>(&text) {
        Ok(cf) if cf.version == LOCAL_COVER_CACHE_VERSION => cf,
        _ => LocalCoverCacheFile {
            version: LOCAL_COVER_CACHE_VERSION,
            entries: HashMap::new(),
        },
    }
}

fn save_cover_cache_file_to_path(path: &Path, cache: &LocalCoverCacheFile) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let json = serde_json::to_string(cache)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    let seq = SALT_COUNTER.fetch_add(1, Ordering::Relaxed);
    let tmp = path.with_file_name(format!(
        "local_cover_cache.{}.{seq}.tmp",
        std::process::id()
    ));
    fs::write(&tmp, json.as_bytes())?;
    match fs::rename(&tmp, path) {
        Ok(()) => Ok(()),
        Err(_) => {
            let _ = fs::remove_file(path);
            let res = fs::rename(&tmp, path);
            if res.is_err() {
                let _ = fs::remove_file(&tmp);
            }
            res
        }
    }
}

fn prune_cover_cache_entries(cache: &mut LocalCoverCacheFile, now_secs: u64, max_entries: usize) {
    // 1. Evict expired negative hits and expired positive hits first
    cache.entries.retain(|_, e| {
        let ttl = if e.url.is_some() {
            LOCAL_COVER_POSITIVE_TTL_SECS
        } else {
            LOCAL_COVER_NEGATIVE_TTL_SECS
        };
        now_secs.saturating_sub(e.updated_at) <= ttl
    });

    // 2. Enforce bounded capacity by dropping negative hits first, then oldest `last_used_at`
    if cache.entries.len() <= max_entries {
        return;
    }
    let mut order: Vec<(String, bool, u64)> = cache
        .entries
        .iter()
        .map(|(k, v)| (k.clone(), v.url.is_some(), v.last_used_at.max(v.updated_at)))
        .collect();
    // Sort evictable entries first: negative hits before positive hits, oldest before newest
    order.sort_by(|a, b| a.1.cmp(&b.1).then_with(|| a.2.cmp(&b.2)));
    let to_drop = cache.entries.len().saturating_sub(max_entries);
    for (k, _, _) in order.into_iter().take(to_drop) {
        cache.entries.remove(&k);
    }
}

fn ensure_cover_cache_loaded(state: &mut LocalCoverCacheState) {
    let target = local_cover_cache_path();
    if state.loaded && state.loaded_path == target {
        return;
    }
    state.file = target
        .as_deref()
        .map(load_cover_cache_file_from_path)
        .unwrap_or_else(|| LocalCoverCacheFile {
            version: LOCAL_COVER_CACHE_VERSION,
            entries: HashMap::new(),
        });
    let has_pos = state.file.entries.values().any(|e| e.url.is_some());
    LOCAL_COVER_CACHE_HAS_POSITIVE.store(has_pos, Ordering::Release);
    LOCAL_COVER_CACHE_LOADED_FAST.store(true, Ordering::Release);
    state.loaded = true;
    state.loaded_path = target;
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum CoverCacheLookup {
    Hit(String),
    NegativeFresh,
    Miss,
}

fn cover_cache_get_at(key: &str, now_secs: u64) -> CoverCacheLookup {
    let Ok(mut state) = LOCAL_COVER_CACHE.lock() else {
        return CoverCacheLookup::Miss;
    };
    ensure_cover_cache_loaded(&mut state);
    let Some(entry) = state.file.entries.get_mut(key) else {
        return CoverCacheLookup::Miss;
    };
    let age = now_secs.saturating_sub(entry.updated_at);
    match &entry.url {
        Some(url) if age <= LOCAL_COVER_POSITIVE_TTL_SECS && is_valid_online_cover_url(url) => {
            entry.last_used_at = now_secs;
            CoverCacheLookup::Hit(url.clone())
        }
        None if age <= LOCAL_COVER_NEGATIVE_TTL_SECS => {
            entry.last_used_at = now_secs;
            CoverCacheLookup::NegativeFresh
        }
        _ => {
            state.file.entries.remove(key);
            CoverCacheLookup::Miss
        }
    }
}

fn cover_cache_put_at(key: String, url: Option<String>, source: &str, now_secs: u64) {
    let snapshot_to_save = {
        let Ok(mut state) = LOCAL_COVER_CACHE.lock() else {
            return;
        };
        ensure_cover_cache_loaded(&mut state);
        state.file.version = LOCAL_COVER_CACHE_VERSION;
        if url.is_some() {
            LOCAL_COVER_CACHE_HAS_POSITIVE.store(true, Ordering::Release);
        }
        state.file.entries.insert(
            key,
            LocalCoverCacheEntry {
                url,
                source: source.to_string(),
                updated_at: now_secs,
                last_used_at: now_secs,
            },
        );
        prune_cover_cache_entries(&mut state.file, now_secs, LOCAL_COVER_CACHE_MAX_ENTRIES);
        state
            .loaded_path
            .clone()
            .map(|p| (p, state.file.clone()))
    };
    if let Some((path, file)) = snapshot_to_save {
        let _ = save_cover_cache_file_to_path(&path, &file);
    }
}

/// Removes any persisted negative (or positive) cache entry and transient cooldown for a track so
/// the user can manually force a fresh online cover match.
pub fn clear_cover_cache_for_track(
    title: &str,
    artist: &str,
    album: &str,
    track_id: Option<&str>,
) {
    let album_from_tag = track_id
        .and_then(lookup_track_album_from_tag)
        .unwrap_or(true);
    let mut keys = Vec::new();
    if let Some(k) = make_online_cover_lookup_key_ex(title, artist, album, album_from_tag) {
        keys.push(k);
    }
    if let Some(k) = make_online_cover_lookup_key_ex(title, artist, "", false) {
        if !keys.contains(&k) {
            keys.push(k);
        }
    }
    if keys.is_empty() {
        return;
    }
    if let Ok(mut cd) = LOCAL_COVER_TRANSIENT_COOLDOWN.lock() {
        for k in &keys {
            cd.remove(k);
        }
    }
    let snapshot_to_save = {
        let Ok(mut state) = LOCAL_COVER_CACHE.lock() else {
            return;
        };
        ensure_cover_cache_loaded(&mut state);
        let mut changed = false;
        for k in &keys {
            if state.file.entries.remove(k).is_some() {
                changed = true;
            }
        }
        if changed {
            let has_pos = state.file.entries.values().any(|e| e.url.is_some());
            LOCAL_COVER_CACHE_HAS_POSITIVE.store(has_pos, Ordering::Release);
            state
                .loaded_path
                .clone()
                .map(|p| (p, state.file.clone()))
        } else {
            None
        }
    };
    if let Some((path, file)) = snapshot_to_save {
        let _ = save_cover_cache_file_to_path(&path, &file);
    }
}

/// Clears all negative cover cache entries and transient cooldowns so coverless tracks can be
/// re-queried immediately (e.g. when the user clicks "重新匹配封面" in Local Music).
pub fn clear_negative_cover_cache() -> usize {
    if let Ok(mut cd) = LOCAL_COVER_TRANSIENT_COOLDOWN.lock() {
        cd.clear();
    }
    let (removed, snapshot_to_save) = {
        let Ok(mut state) = LOCAL_COVER_CACHE.lock() else {
            return 0;
        };
        ensure_cover_cache_loaded(&mut state);
        let before = state.file.entries.len();
        state.file.entries.retain(|_, e| e.url.is_some());
        let removed = before.saturating_sub(state.file.entries.len());
        let save = if removed > 0 {
            state
                .loaded_path
                .clone()
                .map(|p| (p, state.file.clone()))
        } else {
            None
        };
        (removed, save)
    };
    if let Some((path, file)) = snapshot_to_save {
        let _ = save_cover_cache_file_to_path(&path, &file);
    }
    removed
}

pub(crate) fn is_generic_album_name(album: &str) -> bool {
    let norm = album.trim().to_ascii_lowercase();
    if norm.is_empty() {
        return true;
    }
    matches!(
        norm.as_str(),
        "未知专辑"
            | "未知專輯"
            | "unknown album"
            | "unknown"
            | "music"
            | "my music"
            | "songs"
            | "song"
            | "downloads"
            | "download"
            | "desktop"
            | "audio"
            | "tracks"
            | "singles"
            | "single"
            | "misc"
            | "other"
            | "default"
            | "playlists"
            | "playlist"
            | "favorites"
            | "favorite"
            | "favourites"
            | "liked"
            | "flac"
            | "mp3"
            | "wav"
            | "lossless"
            | "hires"
            | "hi-res"
            | "cloudmusic"
            | "qqmusic"
            | "qqmusicdownload"
            | "kwdownload"
            | "kgmusic"
            | "new folder"
            | "新建文件夹"
            | "本地音乐"
            | "本地音樂"
            | "我的音乐"
            | "我的音樂"
            | "我喜欢的音乐"
            | "我喜歡的音樂"
            | "本地下载"
            | "桌面"
            | "音乐"
            | "音樂"
            | "歌曲"
            | "下载"
            | "下載"
            | "无损"
            | "無損"
            | "无损音乐"
            | "精选"
            | "合集"
            | "歌单"
            | "默认"
            | "根目录"
    )
}

pub(crate) fn is_unknown_artist_name(artist: &str) -> bool {
    let norm = artist.trim().to_ascii_lowercase();
    if norm.is_empty() {
        return true;
    }
    matches!(
        norm.as_str(),
        "未知艺人"
            | "未知藝人"
            | "未知歌手"
            | "unknown artist"
            | "unknown"
            | "various artists"
            | "various"
            | "va"
            | "v.a."
            | "群星"
            | "合辑"
            | "合輯"
    )
}

fn normalize_cover_match_token(raw: &str) -> String {
    let simp = crate::lyrics::trad_to_simp(raw);
    let mut out = String::with_capacity(simp.len());
    for ch in simp.chars() {
        let mapped = match ch {
            '\u{3000}' => ' ',
            '\u{FF01}'..='\u{FF5E}' => char::from_u32((ch as u32) - 0xFEE0).unwrap_or(ch),
            '【' => '[',
            '】' => ']',
            '’' | '‘' => '\'',
            '“' | '”' => '"',
            '–' | '—' => '-',
            other => other,
        };
        if mapped.is_alphanumeric() {
            for lc in mapped.to_lowercase() {
                out.push(lc);
            }
        }
    }
    out
}

/// Propagates covers from tracks that have artwork to coverless sibling tracks in the same album.
/// Safely avoids cross-contaminating unrelated loose singles in generic folders (`Music`/`Downloads`).
fn inherit_album_sibling_artwork(records: &mut [TrackRecord]) -> usize {
    let mut by_album_artist: HashMap<(String, String), String> = HashMap::new();
    let mut by_tagged_album: HashMap<String, String> = HashMap::new();
    let mut by_folder_album: HashMap<(String, String), String> = HashMap::new();

    for rec in records.iter() {
        let Some(ref art) = rec.track.artwork_url else {
            continue;
        };
        let alb_raw = rec.track.album_name.trim();
        if is_generic_album_name(alb_raw) {
            continue;
        }
        let alb_norm = normalize_cover_match_token(alb_raw);
        if alb_norm.is_empty() {
            continue;
        }
        let art_raw = rec.track.artist_name.trim();
        if !is_unknown_artist_name(art_raw) {
            let art_norm = normalize_cover_match_token(art_raw);
            if !art_norm.is_empty() {
                by_album_artist
                    .entry((alb_norm.clone(), art_norm))
                    .or_insert_with(|| art.clone());
            }
        }
        if rec.album_from_tag {
            by_tagged_album
                .entry(alb_norm.clone())
                .or_insert_with(|| art.clone());
        }
        if !rec.folder_id.is_empty() && (rec.album_from_tag || !is_unknown_artist_name(art_raw)) {
            by_folder_album
                .entry((rec.folder_id.clone(), alb_norm))
                .or_insert_with(|| art.clone());
        }
    }

    let mut inherited = 0usize;
    for rec in records.iter_mut() {
        if rec.track.artwork_url.is_some() {
            continue;
        }
        let alb_raw = rec.track.album_name.trim();
        if is_generic_album_name(alb_raw) {
            continue;
        }
        let alb_norm = normalize_cover_match_token(alb_raw);
        if alb_norm.is_empty() {
            continue;
        }
        let art_raw = rec.track.artist_name.trim();
        let art_norm = if is_unknown_artist_name(art_raw) {
            String::new()
        } else {
            normalize_cover_match_token(art_raw)
        };

        let found = (!art_norm.is_empty())
            .then(|| by_album_artist.get(&(alb_norm.clone(), art_norm)).cloned())
            .flatten()
            .or_else(|| {
                rec.album_from_tag
                    .then(|| by_tagged_album.get(&alb_norm).cloned())
                    .flatten()
            })
            .or_else(|| {
                (rec.album_from_tag && !rec.folder_id.is_empty())
                    .then(|| by_folder_album.get(&(rec.folder_id.clone(), alb_norm)).cloned())
                    .flatten()
            });

        if let Some(url) = found {
            rec.track.artwork_url = Some(url);
            store_track_record(rec);
            inherited += 1;
        }
    }
    inherited
}

/// Cleans audio format/quality noise (`[FLAC]`, `(Hi-Res)`, `320kbps`, trailing `.flac`, leading track
/// numbers) from local track metadata while preserving musical edition tags (`Live`, `Remix`, `Acoustic`, etc.).
fn clean_cover_query_text(raw: &str) -> String {
    let mut s = raw.trim().to_string();
    if s.is_empty() {
        return s;
    }
    // Strip trailing audio extension if leaked into title
    let lower = s.to_ascii_lowercase();
    for ext in LOCAL_AUDIO_EXTENSIONS {
        let dot_ext = format!(".{ext}");
        if lower.ends_with(&dot_ext) && s.len() > dot_ext.len() + 1 {
            s.truncate(s.len() - dot_ext.len());
            break;
        }
    }
    // Strip leading numeric track index like `01. ` or `02 - `
    let (_, _, stripped_title) = parse_filename_fallback(&s);
    if !stripped_title.is_empty()
        && stripped_title != "未知曲目"
        && s.bytes().take_while(|b| b.is_ascii_digit()).count() <= 3
        && s.bytes().next().is_some_and(|b| b.is_ascii_digit())
    {
        s = stripped_title;
    }

    // Strip quality-only bracketed tags without stripping Live/Remix/Acoustic/OST markers
    const QUALITY_NOISE: &[&str] = &[
        "flac",
        "alac",
        "wav",
        "mp3",
        "aac",
        "mqa",
        "dsd",
        "hi-res",
        "hires",
        "lossless",
        "320k",
        "320kbps",
        "128k",
        "24bit",
        "16bit",
        "96khz",
        "48khz",
        "44.1khz",
        "sq",
        "hq",
        "hr",
        "无损",
        "高解析度",
        "母带",
    ];
    let mut out = String::with_capacity(s.len());
    let chars: Vec<char> = s.chars().collect();
    let mut i = 0usize;
    while i < chars.len() {
        let open = chars[i];
        let close = match open {
            '[' => Some(']'),
            '(' => Some(')'),
            '【' => Some('】'),
            '（' => Some('）'),
            _ => None,
        };
        if let Some(cl) = close {
            if let Some(rel_end) = chars[i + 1..].iter().position(|&c| c == cl) {
                let inner: String = chars[i + 1..i + 1 + rel_end].iter().collect();
                let inner_low = inner.trim().to_ascii_lowercase();
                let is_noise = !inner_low.is_empty()
                    && inner_low
                        .split(|c: char| !c.is_alphanumeric() && c != '-' && c != '.')
                        .filter(|t| !t.is_empty())
                        .all(|tok| QUALITY_NOISE.iter().any(|&q| tok == q || tok.ends_with("kbps") || tok.ends_with("khz")));
                if is_noise {
                    i += rel_end + 2;
                    continue;
                }
            }
        }
        out.push(open);
        i += 1;
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub(crate) fn clean_local_query_text(raw: &str) -> String {
    clean_cover_query_text(raw)
}

fn primary_artist_token(artist: &str) -> String {
    let cleaned = artist.trim();
    if is_unknown_artist_name(cleaned) {
        return String::new();
    }
    cleaned
        .split(&['/', ',', '&', '、', '，', ';'][..])
        .next()
        .unwrap_or(cleaned)
        .trim()
        .to_string()
}

/// Computes the deduplication cache key for online cover lookups:
/// - Tracks with a real (non-generic, tag-derived) album and known artist share key `alb:{album}|{artist}`
///   so an entire coverless album only makes 1 online lookup instead of N.
/// - Loose singles / folder-derived album fallbacks (`album_from_tag == false`) use `trk:{title}|{artist}`
///   so unrelated songs in a custom folder like `华语金曲` NEVER collide onto one album cover!
/// - Returns `None` for unsearchable/placeholder or non-music (ASMR/white-noise) items.
fn make_online_cover_lookup_key_ex(
    title: &str,
    artist: &str,
    album: &str,
    album_from_tag: bool,
) -> Option<String> {
    let clean_title = clean_cover_query_text(title);
    let clean_album = if album_from_tag {
        clean_cover_query_text(album)
    } else {
        String::new()
    };
    let clean_artist = primary_artist_token(artist);

    if crate::lyrics::is_non_music_bili_audio(&clean_title, &clean_album) {
        return None;
    }

    let norm_title = normalize_cover_match_token(&clean_title);
    let norm_album = if is_generic_album_name(&clean_album) {
        String::new()
    } else {
        normalize_cover_match_token(&clean_album)
    };
    let norm_artist = normalize_cover_match_token(&clean_artist);

    // Reject placeholder-only titles like "track01", "audio1", "未知曲目"
    if norm_title.is_empty() && norm_album.is_empty() {
        return None;
    }
    if norm_title == "未知曲目" && norm_album.is_empty() {
        return None;
    }
    if norm_album.is_empty() && norm_artist.is_empty() && norm_title.chars().count() < 2 {
        return None;
    }

    if !norm_album.is_empty() && !norm_artist.is_empty() {
        Some(format!("alb:{norm_album}|{norm_artist}"))
    } else if !norm_title.is_empty() {
        Some(format!("trk:{norm_title}|{norm_artist}"))
    } else {
        Some(format!("alb:{norm_album}|"))
    }
}

#[cfg(test)]
fn make_online_cover_lookup_key(title: &str, artist: &str, album: &str) -> Option<String> {
    make_online_cover_lookup_key_ex(title, artist, album, true)
}

/// Upscales iTunes / Apple Music artwork thumbnail URLs (`100x100bb.jpg`, `60x60bb-85.jpg`, etc.)
/// to crisp `600x600bb.jpg` HTTPS URLs.
pub fn upscale_itunes_artwork_url(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let https = if let Some(rest) = trimmed.strip_prefix("http://") {
        format!("https://{rest}")
    } else {
        trimmed.to_string()
    };
    let Some(last_slash) = https.rfind('/') else {
        return https;
    };
    let filename = &https[last_slash + 1..];
    let fname_low = filename.to_ascii_lowercase();
    if let Some(bb_pos) = fname_low.find("bb") {
        let dims = &fname_low[..bb_pos];
        if let Some((w, h)) = dims.split_once('x') {
            if !w.is_empty()
                && !h.is_empty()
                && w.bytes().all(|b| b.is_ascii_digit())
                && h.bytes().all(|b| b.is_ascii_digit())
            {
                let ext_ok = fname_low.ends_with(".jpg")
                    || fname_low.ends_with(".jpeg")
                    || fname_low.ends_with(".png")
                    || fname_low.ends_with(".webp");
                if ext_ok {
                    return format!("{}/600x600bb.jpg", &https[..last_slash]);
                }
            }
        }
    }
    https
}

fn normalize_online_cover_url(raw: &str, provider: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let mut url = if provider == "itunes" {
        upscale_itunes_artwork_url(trimmed)
    } else if let Some(rest) = trimmed.strip_prefix("http://") {
        format!("https://{rest}")
    } else {
        trimmed.to_string()
    };
    if provider == "netease" && url.contains("music.126.net") && !url.contains('?') {
        url.push_str("?param=600y600");
    }
    if is_valid_online_cover_url(&url) {
        Some(url)
    } else {
        None
    }
}

fn is_valid_online_cover_url(raw: &str) -> bool {
    let t = raw.trim();
    if !(t.starts_with("https://") || t.starts_with("http://")) {
        return false;
    }
    let low = t.to_ascii_lowercase();
    // Reject known QQ Music / NetEase placeholder artwork URLs
    if low.contains("000mkmni19clkg")
        || low.contains("109951165439977613")
        || low.contains("default_album")
        || low.contains("no_cover")
    {
        return false;
    }
    true
}

fn split_artist_parts(artist: &str) -> Vec<String> {
    artist
        .split(&['/', ',', '&', '、', '，', ';'][..])
        .flat_map(|seg| seg.split(" feat. "))
        .flat_map(|seg| seg.split(" ft. "))
        .flat_map(|seg| seg.split(" Feat. "))
        .flat_map(|seg| seg.split(" FT. "))
        .map(normalize_cover_match_token)
        .filter(|s| !s.is_empty())
        .collect()
}

fn artists_strictly_match(query_artist: &str, cand_artist: &str) -> bool {
    let qa = normalize_cover_match_token(query_artist);
    let ca = normalize_cover_match_token(cand_artist);
    if qa.is_empty() || ca.is_empty() {
        return false;
    }
    if qa == ca || (qa.chars().count() >= 2 && (ca.contains(&qa) || qa.contains(&ca))) {
        return true;
    }
    let q_parts = split_artist_parts(query_artist);
    let c_parts = split_artist_parts(cand_artist);
    q_parts.iter().any(|qp| {
        c_parts.iter().any(|cp| {
            cp == qp || (qp.chars().count() >= 2 && cp.chars().count() >= 2 && (cp.contains(qp) || qp.contains(cp)))
        })
    })
}

fn albums_closely_match(query_album: &str, cand_album: &str) -> bool {
    if is_generic_album_name(query_album) || is_generic_album_name(cand_album) {
        return false;
    }
    let qa = normalize_cover_match_token(query_album);
    let ca = normalize_cover_match_token(cand_album);
    if qa.is_empty() || ca.is_empty() {
        return false;
    }
    if qa == ca {
        return true;
    }
    let min_l = qa.chars().count().min(ca.chars().count());
    let max_l = qa.chars().count().max(ca.chars().count()).max(1);
    min_l >= 2 && (ca.contains(&qa) || qa.contains(&ca)) && (min_l as f32 / max_l as f32) >= 0.55
}

/// Strictly scores an online song candidate for local artwork matching.
/// Returns `0.0` when artist/title/URL validation fails so wrong covers are never attached.
fn score_online_cover_candidate(
    query_title: &str,
    query_artist: &str,
    query_album: &str,
    query_dur: f64,
    cand_title: &str,
    cand_artist: &str,
    cand_album: &str,
    cand_dur: f64,
    cand_artwork_url: &str,
) -> f32 {
    if !is_valid_online_cover_url(cand_artwork_url) {
        return 0.0;
    }
    let clean_qt = clean_cover_query_text(query_title);
    let clean_qa = if is_unknown_artist_name(query_artist) {
        String::new()
    } else {
        query_artist.trim().to_string()
    };
    let clean_qalb = if is_generic_album_name(query_album) {
        String::new()
    } else {
        clean_cover_query_text(query_album)
    };

    let qt_norm = normalize_cover_match_token(&clean_qt);
    let ct_norm = normalize_cover_match_token(cand_title);
    if qt_norm.is_empty() || ct_norm.is_empty() {
        return 0.0;
    }

    let has_query_artist = !clean_qa.is_empty();
    if has_query_artist && !artists_strictly_match(&clean_qa, cand_artist) {
        // Hard reject wrong artist even if the song title is identical
        return 0.0;
    }

    let base = crate::backends::match_track_score(
        &clean_qt,
        &clean_qa,
        query_dur,
        cand_title,
        cand_artist,
        cand_dur,
    );

    let album_match = albums_closely_match(&clean_qalb, cand_album);
    let title_exact = qt_norm == ct_norm;
    let title_close = title_exact || ct_norm.contains(&qt_norm) || qt_norm.contains(&ct_norm);

    // Reject weak/unrelated title hits unless same artist + same exact album
    if !title_close && !(has_query_artist && album_match) {
        return 0.0;
    }

    let mut final_score = base + if album_match { 0.14 } else { 0.0 };

    // Without a known artist, require exact title PLUS either album match or close duration (<= 5s)
    if !has_query_artist {
        let dur_close = query_dur > 10.0 && cand_dur > 10.0 && (query_dur - cand_dur).abs() <= 5.0;
        if !(title_exact && (album_match || dur_close)) {
            return 0.0;
        }
        if final_score < ONLINE_COVER_MATCH_NO_ARTIST_THRESHOLD {
            return 0.0;
        }
        return final_score.clamp(0.0, 1.25);
    }

    if final_score < ONLINE_COVER_MATCH_THRESHOLD {
        final_score = 0.0;
    }
    final_score.clamp(0.0, 1.25)
}

/// Strictly scores an online album-level candidate (used for iTunes `entity=album` fallback).
fn score_online_album_cover_candidate(
    query_album: &str,
    query_artist: &str,
    cand_album: &str,
    cand_artist: &str,
    cand_artwork_url: &str,
) -> f32 {
    if !is_valid_online_cover_url(cand_artwork_url)
        || is_generic_album_name(query_album)
        || is_unknown_artist_name(query_artist)
    {
        return 0.0;
    }
    if !artists_strictly_match(query_artist, cand_artist) {
        return 0.0;
    }
    let qa = normalize_cover_match_token(&clean_cover_query_text(query_album));
    let ca = normalize_cover_match_token(cand_album);
    if qa.is_empty() || ca.is_empty() {
        return 0.0;
    }
    let score = if qa == ca {
        0.95
    } else if albums_closely_match(query_album, cand_album) {
        0.84
    } else {
        0.0
    };
    if score >= ONLINE_COVER_ALBUM_MATCH_THRESHOLD {
        score
    } else {
        0.0
    }
}

fn contains_cjk(s: &str) -> bool {
    s.chars()
        .any(|c| ('\u{4E00}'..='\u{9FFF}').contains(&c) || ('\u{3040}'..='\u{30FF}').contains(&c))
}

#[derive(Clone, Debug)]
enum CoverProviderOutcome {
    Found {
        url: String,
        score: f32,
        source: &'static str,
    },
    ConfirmedMiss,
    TransientError,
}

fn pick_best_cover_outcome(
    a: CoverProviderOutcome,
    b: CoverProviderOutcome,
) -> (Option<(String, &'static str)>, usize) {
    let mut confirmed_misses = 0usize;
    let mut best: Option<(f32, String, &'static str)> = None;
    for out in [a, b] {
        match out {
            CoverProviderOutcome::Found { url, score, source } => {
                if best.as_ref().is_none_or(|(bs, _, _)| score > *bs) {
                    best = Some((score, url, source));
                }
            }
            CoverProviderOutcome::ConfirmedMiss => {
                confirmed_misses += 1;
            }
            CoverProviderOutcome::TransientError => {}
        }
    }
    (best.map(|(_, u, s)| (u, s)), confirmed_misses)
}

async fn search_itunes_online_cover(
    title: &str,
    artist: &str,
    album: &str,
    duration_sec: f64,
) -> CoverProviderOutcome {
    let clean_t = clean_cover_query_text(title);
    let clean_alb = if is_generic_album_name(album) {
        String::new()
    } else {
        clean_cover_query_text(album)
    };
    let primary_art = primary_artist_token(artist);
    let country = if contains_cjk(&clean_t) || contains_cjk(&primary_art) || contains_cjk(&clean_alb)
    {
        "CN"
    } else {
        "US"
    };
    let mut had_ok_response = false;

    // 1. Song search (`entity=song&limit=8`, crisp 3.5s timeout so slow CN routes never stall!)
    if !clean_t.is_empty() {
        let term = if primary_art.is_empty() {
            clean_t.clone()
        } else {
            format!("{clean_t} {primary_art}")
        };
        let enc: String = utf8_percent_encode(&term, NON_ALPHANUMERIC).to_string();
        let url = format!(
            "https://itunes.apple.com/search?term={enc}&entity=song&limit=8&country={country}"
        );
        if let Ok(resp) = LOCAL_HTTP
            .get(&url)
            .timeout(Duration::from_millis(3500))
            .send()
            .await
        {
            if resp.status().is_success() {
                if let Ok(json) = resp.json::<Value>().await {
                    had_ok_response = true;
                    if let Some(arr) = json.get("results").and_then(Value::as_array) {
                        let mut best: Option<(f32, String)> = None;
                        for item in arr {
                            let c_title = item
                                .get("trackName")
                                .and_then(Value::as_str)
                                .unwrap_or_default();
                            let c_artist = item
                                .get("artistName")
                                .and_then(Value::as_str)
                                .unwrap_or_default();
                            let c_album = item
                                .get("collectionName")
                                .and_then(Value::as_str)
                                .unwrap_or_default();
                            let c_dur = item
                                .get("trackTimeMillis")
                                .and_then(Value::as_f64)
                                .map(|ms| ms / 1000.0)
                                .unwrap_or(0.0);
                            let raw_art = item
                                .get("artworkUrl100")
                                .or_else(|| item.get("artworkUrl60"))
                                .and_then(Value::as_str)
                                .unwrap_or_default();
                            let Some(up_art) = normalize_online_cover_url(raw_art, "itunes") else {
                                continue;
                            };
                            let sc = score_online_cover_candidate(
                                &clean_t,
                                artist,
                                &clean_alb,
                                duration_sec,
                                c_title,
                                c_artist,
                                c_album,
                                c_dur,
                                &up_art,
                            );
                            if sc > 0.0 && best.as_ref().is_none_or(|(bs, _)| sc > *bs) {
                                best = Some((sc, up_art));
                            }
                        }
                        if let Some((score, best_url)) = best {
                            return CoverProviderOutcome::Found {
                                url: best_url,
                                score,
                                source: "itunes",
                            };
                        }
                    }
                }
            }
        }
    }

    // 2. Album search fallback (`entity=album&limit=5`) when real album + artist are known
    if !clean_alb.is_empty() && !primary_art.is_empty() {
        let term = format!("{clean_alb} {primary_art}");
        let enc: String = utf8_percent_encode(&term, NON_ALPHANUMERIC).to_string();
        let url = format!(
            "https://itunes.apple.com/search?term={enc}&entity=album&limit=5&country={country}"
        );
        if let Ok(resp) = LOCAL_HTTP
            .get(&url)
            .timeout(Duration::from_millis(3500))
            .send()
            .await
        {
            if resp.status().is_success() {
                if let Ok(json) = resp.json::<Value>().await {
                    had_ok_response = true;
                    if let Some(arr) = json.get("results").and_then(Value::as_array) {
                        let mut best: Option<(f32, String)> = None;
                        for item in arr {
                            let c_album = item
                                .get("collectionName")
                                .and_then(Value::as_str)
                                .unwrap_or_default();
                            let c_artist = item
                                .get("artistName")
                                .and_then(Value::as_str)
                                .unwrap_or_default();
                            let raw_art = item
                                .get("artworkUrl100")
                                .or_else(|| item.get("artworkUrl60"))
                                .and_then(Value::as_str)
                                .unwrap_or_default();
                            let Some(up_art) = normalize_online_cover_url(raw_art, "itunes") else {
                                continue;
                            };
                            let sc = score_online_album_cover_candidate(
                                &clean_alb,
                                artist,
                                c_album,
                                c_artist,
                                &up_art,
                            );
                            if sc > 0.0 && best.as_ref().is_none_or(|(bs, _)| sc > *bs) {
                                best = Some((sc, up_art));
                            }
                        }
                        if let Some((score, best_url)) = best {
                            return CoverProviderOutcome::Found {
                                url: best_url,
                                score,
                                source: "itunes",
                            };
                        }
                    }
                }
            }
        }
    }

    if had_ok_response {
        CoverProviderOutcome::ConfirmedMiss
    } else {
        CoverProviderOutcome::TransientError
    }
}

async fn search_netease_online_cover(
    title: &str,
    artist: &str,
    album: &str,
    duration_sec: f64,
) -> CoverProviderOutcome {
    let clean_t = clean_cover_query_text(title);
    if clean_t.is_empty() {
        return CoverProviderOutcome::ConfirmedMiss;
    }
    let primary_art = primary_artist_token(artist);
    let q = if primary_art.is_empty() {
        clean_t.clone()
    } else {
        format!("{clean_t} {primary_art}")
    };
    let ne_ck = crate::app_ui::active_netease_cookie();
    let Ok(songs) = crate::netease_api::search_songs_only(&q, 10, ne_ck.as_deref()).await else {
        return CoverProviderOutcome::TransientError;
    };
    let mut best: Option<(f32, String)> = None;
    for tr in songs {
        let Some(raw_art) = tr.artwork_url.as_deref() else {
            continue;
        };
        let Some(norm_art) = normalize_online_cover_url(raw_art, "netease") else {
            continue;
        };
        let sc = score_online_cover_candidate(
            &clean_t,
            artist,
            album,
            duration_sec,
            &tr.name,
            &tr.artist_name,
            &tr.album_name,
            tr.duration_sec,
            &norm_art,
        );
        if sc > 0.0 && best.as_ref().is_none_or(|(bs, _)| sc > *bs) {
            best = Some((sc, norm_art));
        }
    }
    match best {
        Some((score, url)) => CoverProviderOutcome::Found {
            url,
            score,
            source: "netease",
        },
        None => CoverProviderOutcome::ConfirmedMiss,
    }
}

async fn search_qq_online_cover(
    title: &str,
    artist: &str,
    album: &str,
    duration_sec: f64,
) -> CoverProviderOutcome {
    let clean_t = clean_cover_query_text(title);
    if clean_t.is_empty() {
        return CoverProviderOutcome::ConfirmedMiss;
    }
    let primary_art = primary_artist_token(artist);
    let q = if primary_art.is_empty() {
        clean_t.clone()
    } else {
        format!("{clean_t} {primary_art}")
    };
    let qq_ck = crate::app_ui::active_qq_cookie();
    let Ok(candidates) =
        crate::qq_api::search_song_candidates_for_match(&q, 8, qq_ck.as_deref()).await
    else {
        return CoverProviderOutcome::TransientError;
    };
    let mut best: Option<(f32, String)> = None;
    for tr in candidates {
        let Some(raw_art) = tr.artwork_url.as_deref() else {
            continue;
        };
        let Some(norm_art) = normalize_online_cover_url(raw_art, "qq") else {
            continue;
        };
        let sc = score_online_cover_candidate(
            &clean_t,
            artist,
            album,
            duration_sec,
            &tr.name,
            &tr.artist_name,
            &tr.album_name,
            tr.duration_sec,
            &norm_art,
        );
        if sc > 0.0 && best.as_ref().is_none_or(|(bs, _)| sc > *bs) {
            best = Some((sc, norm_art));
        }
    }
    match best {
        Some((score, url)) => CoverProviderOutcome::Found {
            url,
            score,
            source: "qq",
        },
        None => CoverProviderOutcome::ConfirmedMiss,
    }
}

/// Synchronously looks up an already-matched online cover URL in the persistent local cover cache
/// (`%APPDATA%/AM-Light/local_cover_cache.json`). Performs zero network I/O and O(1) fast-path
/// short-circuits when the cache holds no positive entries.
pub fn lookup_cached_online_cover_ex(
    title: &str,
    artist: &str,
    album: &str,
    album_from_tag: bool,
) -> Option<String> {
    if !LOCAL_COVER_CACHE_LOADED_FAST.load(Ordering::Acquire) {
        if let Ok(mut state) = LOCAL_COVER_CACHE.lock() {
            ensure_cover_cache_loaded(&mut state);
        }
    }
    if !LOCAL_COVER_CACHE_HAS_POSITIVE.load(Ordering::Acquire) {
        return None;
    }
    let key = make_online_cover_lookup_key_ex(title, artist, album, album_from_tag)?;
    match cover_cache_get_at(&key, unix_now_secs()) {
        CoverCacheLookup::Hit(url) => Some(url),
        CoverCacheLookup::NegativeFresh | CoverCacheLookup::Miss => None,
    }
}

pub fn lookup_cached_online_cover(title: &str, artist: &str, album: &str) -> Option<String> {
    lookup_cached_online_cover_ex(title, artist, album, true)
}

/// Applies matched `(track_id -> artwork_url)` entries onto a [`LocalHomeBundle`] in place
/// (patching `songs`, `albums`, `artists`, `folders`, `playlists`, `shelves`, and `browse_shelves`)
/// and returns the number of items updated.
pub fn apply_matched_covers_to_bundle(
    bundle: &mut LocalHomeBundle,
    matched: &HashMap<String, String>,
) -> usize {
    if matched.is_empty() {
        return 0;
    }
    let mut updated = 0usize;
    let mut by_album_key: HashMap<String, String> = HashMap::new();
    let mut by_artist_key: HashMap<String, String> = HashMap::new();

    for song in &mut bundle.songs {
        if let Some(url) = matched.get(&song.id) {
            if song.artwork_url.is_none() {
                song.artwork_url = Some(url.clone());
                updated += 1;
            }
            if !is_generic_album_name(&song.album_name) {
                let ak = song.album_name.trim().to_ascii_lowercase();
                by_album_key.entry(ak).or_insert_with(|| url.clone());
            }
            if !is_unknown_artist_name(&song.artist_name) {
                let ark = song.artist_name.trim().to_ascii_lowercase();
                by_artist_key.entry(ark).or_insert_with(|| url.clone());
            }
        }
    }

    let mut card_art_by_id: HashMap<String, String> = HashMap::new();
    for card in &mut bundle.albums {
        if let Some(ref mut ti) = card.track_input {
            if ti.artwork_url.is_none() {
                if let Some(url) = matched.get(&ti.id) {
                    ti.artwork_url = Some(url.clone());
                }
            }
        }
        if card.artwork_url.is_none() {
            let found = card
                .track_input
                .as_ref()
                .and_then(|ti| matched.get(&ti.id).cloned())
                .or_else(|| by_album_key.get(&card.title.trim().to_ascii_lowercase()).cloned());
            if let Some(url) = found {
                card.artwork_url = Some(url.clone());
                card_art_by_id.insert(card.id.clone(), url);
                updated += 1;
            }
        }
    }

    for card in &mut bundle.artists {
        if let Some(ref mut ti) = card.track_input {
            if ti.artwork_url.is_none() {
                if let Some(url) = matched.get(&ti.id) {
                    ti.artwork_url = Some(url.clone());
                }
            }
        }
        if card.artwork_url.is_none() {
            let found = card
                .track_input
                .as_ref()
                .and_then(|ti| matched.get(&ti.id).cloned())
                .or_else(|| by_artist_key.get(&card.title.trim().to_ascii_lowercase()).cloned());
            if let Some(url) = found {
                card.artwork_url = Some(url.clone());
                card_art_by_id.insert(card.id.clone(), url);
                updated += 1;
            }
        }
    }

    for list in [&mut bundle.folders, &mut bundle.playlists] {
        for card in list.iter_mut() {
            if let Some(ref mut ti) = card.track_input {
                if ti.artwork_url.is_none() {
                    if let Some(url) = matched.get(&ti.id) {
                        ti.artwork_url = Some(url.clone());
                    }
                }
            }
            if card.artwork_url.is_none() {
                if let Some(url) = card
                    .track_input
                    .as_ref()
                    .and_then(|ti| matched.get(&ti.id).cloned())
                {
                    card.artwork_url = Some(url.clone());
                    card_art_by_id.insert(card.id.clone(), url);
                    updated += 1;
                }
            }
        }
    }

    for shelves in [&mut bundle.shelves, &mut bundle.browse_shelves] {
        for shelf in shelves.iter_mut() {
            for item in &mut shelf.items {
                if item.artwork_url.is_empty() {
                    if let Some(url) = matched
                        .get(&item.id)
                        .or_else(|| card_art_by_id.get(&item.id))
                    {
                        item.artwork_url = url.clone();
                        updated += 1;
                    }
                }
            }
        }
    }

    updated
}

fn update_runtime_caches_with_matched_covers(
    matched_by_track_id: &HashMap<String, String>,
    matched_by_lookup_key: &HashMap<String, String>,
) {
    if matched_by_track_id.is_empty() && matched_by_lookup_key.is_empty() {
        return;
    }

    let mut expanded: HashMap<String, String> = matched_by_track_id.clone();

    if let Ok(mut records_guard) = TRACK_RECORDS_BY_ID.write() {
        for (id, rec) in records_guard.iter_mut() {
            if rec.track.artwork_url.is_some() {
                continue;
            }
            let found = matched_by_track_id.get(id).cloned().or_else(|| {
                make_online_cover_lookup_key_ex(
                    &rec.track.name,
                    &rec.track.artist_name,
                    &rec.track.album_name,
                    rec.album_from_tag,
                )
                .and_then(|k| matched_by_lookup_key.get(&k).cloned())
            });
            if let Some(url) = found {
                rec.track.artwork_url = Some(url.clone());
                expanded.insert(id.clone(), url);
            }
        }
    }

    if let Ok(mut snap_guard) = LAST_SNAPSHOT.write() {
        if let Some(ref mut snap) = *snap_guard {
            for rec in &mut snap.records {
                if rec.track.artwork_url.is_none() {
                    if let Some(url) = expanded.get(&rec.track.id) {
                        rec.track.artwork_url = Some(url.clone());
                    }
                }
            }
            for (_, (card, tracks)) in snap.album_tracks.iter_mut() {
                for tr in tracks.iter_mut() {
                    if tr.artwork_url.is_none() {
                        if let Some(url) = expanded.get(&tr.id) {
                            tr.artwork_url = Some(url.clone());
                        }
                    }
                }
                if card.artwork_url.is_none() {
                    card.artwork_url = tracks.iter().find_map(|t| t.artwork_url.clone());
                }
            }
            for (_, (card, tracks, rel_albums)) in snap.artist_tracks.iter_mut() {
                for tr in tracks.iter_mut() {
                    if tr.artwork_url.is_none() {
                        if let Some(url) = expanded.get(&tr.id) {
                            tr.artwork_url = Some(url.clone());
                        }
                    }
                }
                if card.artwork_url.is_none() {
                    card.artwork_url = tracks.iter().find_map(|t| t.artwork_url.clone());
                }
                for alb in rel_albums.iter_mut() {
                    if alb.artwork_url.is_none() {
                        if let Some((ac, _)) = snap.album_tracks.get(&alb.id) {
                            alb.artwork_url = ac.artwork_url.clone();
                        }
                    }
                }
            }
            for (_, (card, tracks)) in snap.folder_tracks.iter_mut() {
                for tr in tracks.iter_mut() {
                    if tr.artwork_url.is_none() {
                        if let Some(url) = expanded.get(&tr.id) {
                            tr.artwork_url = Some(url.clone());
                        }
                    }
                }
                if card.artwork_url.is_none() {
                    card.artwork_url = tracks.iter().find_map(|t| t.artwork_url.clone());
                }
            }
            for pl in snap.local_playlists.values_mut() {
                for tr in &mut pl.tracks {
                    if tr.artwork_url.is_none() {
                        if let Some(url) = expanded.get(&tr.id) {
                            tr.artwork_url = Some(url.clone());
                        }
                    }
                }
                if pl.card.artwork_url.is_none() {
                    pl.card.artwork_url = pl.tracks.iter().find_map(|t| t.artwork_url.clone());
                }
            }
            apply_matched_covers_to_bundle(&mut snap.bundle, &expanded);
        }
    }
}

async fn resolve_online_cover_for_key(
    lookup_key: &str,
    title: &str,
    artist: &str,
    album: &str,
    duration_sec: f64,
    force_refresh: bool,
) -> Option<String> {
    let now = unix_now_secs();
    if !force_refresh {
        match cover_cache_get_at(lookup_key, now) {
            CoverCacheLookup::Hit(url) => return Some(url),
            CoverCacheLookup::NegativeFresh => return None,
            CoverCacheLookup::Miss => {}
        }
        if let Ok(mut cd) = LOCAL_COVER_TRANSIENT_COOLDOWN.lock() {
            if let Some(&ts) = cd.get(lookup_key) {
                if now.saturating_sub(ts) < LOCAL_COVER_TRANSIENT_COOLDOWN_SECS {
                    return None;
                }
                cd.remove(lookup_key);
            }
        }
    }

    // In-flight dedup guard so concurrent callers don't double-query the same album/track
    {
        let Ok(mut inflight) = LOCAL_COVER_INFLIGHT.lock() else {
            return None;
        };
        if !inflight.insert(lookup_key.to_string()) {
            return None;
        }
    }

    struct InflightGuard(String);
    impl Drop for InflightGuard {
        fn drop(&mut self) {
            if let Ok(mut inflight) = LOCAL_COVER_INFLIGHT.lock() {
                inflight.remove(&self.0);
            }
        }
    }
    let _guard = InflightGuard(lookup_key.to_string());

    // Language-aware concurrent multi-source search:
    // - CJK tracks: concurrent NetEase(10) + QQ(8) first -> iTunes(3.5s) fallback (avoids 12s CN iTunes stalls!)
    // - Non-CJK tracks: concurrent iTunes(3.5s) + NetEase(10) first -> QQ(8) fallback
    let is_cjk = contains_cjk(title) || contains_cjk(artist) || contains_cjk(album);
    let mut confirmed_misses = 0usize;
    let matched: Option<(String, &'static str)> = if is_cjk {
        let (ne_out, qq_out) = tokio::join!(
            search_netease_online_cover(title, artist, album, duration_sec),
            search_qq_online_cover(title, artist, album, duration_sec),
        );
        let (best, misses) = pick_best_cover_outcome(ne_out, qq_out);
        confirmed_misses += misses;
        if best.is_some() {
            best
        } else {
            match search_itunes_online_cover(title, artist, album, duration_sec).await {
                CoverProviderOutcome::Found { url, source, .. } => Some((url, source)),
                CoverProviderOutcome::ConfirmedMiss => {
                    confirmed_misses += 1;
                    None
                }
                CoverProviderOutcome::TransientError => None,
            }
        }
    } else {
        let (it_out, ne_out) = tokio::join!(
            search_itunes_online_cover(title, artist, album, duration_sec),
            search_netease_online_cover(title, artist, album, duration_sec),
        );
        let (best, misses) = pick_best_cover_outcome(it_out, ne_out);
        confirmed_misses += misses;
        if best.is_some() {
            best
        } else {
            match search_qq_online_cover(title, artist, album, duration_sec).await {
                CoverProviderOutcome::Found { url, source, .. } => Some((url, source)),
                CoverProviderOutcome::ConfirmedMiss => {
                    confirmed_misses += 1;
                    None
                }
                CoverProviderOutcome::TransientError => None,
            }
        }
    };

    let finish_ts = unix_now_secs();
    match matched {
        Some((url, source)) => {
            if let Ok(mut cd) = LOCAL_COVER_TRANSIENT_COOLDOWN.lock() {
                cd.remove(lookup_key);
            }
            cover_cache_put_at(lookup_key.to_string(), Some(url.clone()), source, finish_ts);
            Some(url)
        }
        None => {
            if confirmed_misses >= 2 {
                // At least 2 providers returned clean 200 OK responses with zero qualifying matches
                cover_cache_put_at(lookup_key.to_string(), None, "", finish_ts);
            } else if let Ok(mut cd) = LOCAL_COVER_TRANSIENT_COOLDOWN.lock() {
                // Transient network/timeout/rate-limit: short in-memory cooldown ONLY (never 24h disk lock!)
                if cd.len() >= 2048 {
                    cd.clear();
                }
                cd.insert(lookup_key.to_string(), finish_ts);
            }
            None
        }
    }
}

/// Automatically matches an online cover URL for a single coverless local track using strict
/// title/artist/album scoring (language-aware concurrent NetEase / QQ / iTunes), persists positive
/// and confirmed-miss entries to `%APPDATA%/AM-Light/local_cover_cache.json`, and updates the
/// in-memory snapshot & sibling tracks so UI views see the cover immediately.
pub async fn match_online_cover_for_local_track(
    track_id: &str,
    title: &str,
    artist: &str,
    album: &str,
    duration_sec: f64,
) -> Option<String> {
    match_online_cover_for_local_track_ex(track_id, title, artist, album, duration_sec, false).await
}

pub async fn force_rematch_online_cover_for_local_track(
    track_id: &str,
    title: &str,
    artist: &str,
    album: &str,
    duration_sec: f64,
) -> Option<String> {
    clear_cover_cache_for_track(title, artist, album, Some(track_id));
    match_online_cover_for_local_track_ex(track_id, title, artist, album, duration_sec, true).await
}

async fn match_online_cover_for_local_track_ex(
    track_id: &str,
    title: &str,
    artist: &str,
    album: &str,
    duration_sec: f64,
    force_refresh: bool,
) -> Option<String> {
    let album_from_tag = lookup_track_album_from_tag(track_id).unwrap_or(true);
    let eff_album = if album_from_tag { album } else { "" };
    let lookup_key = make_online_cover_lookup_key_ex(title, artist, eff_album, album_from_tag)?;
    let url = resolve_online_cover_for_key(
        &lookup_key,
        title,
        artist,
        eff_album,
        duration_sec,
        force_refresh,
    )
    .await?;

    let mut by_id = HashMap::new();
    if !track_id.trim().is_empty() {
        by_id.insert(track_id.trim().to_string(), url.clone());
    }
    let mut by_key = HashMap::new();
    by_key.insert(lookup_key, url.clone());
    update_runtime_caches_with_matched_covers(&by_id, &by_key);
    Some(url)
}

/// Progressive batch online cover matcher for coverless local tracks.
/// Deduplicates by `(album, artist)` ONLY when `album_from_tag` is true (never collapses loose folder
/// tracks onto one key), invokes `on_batch` immediately for cached hits and after every chunk of 6
/// concurrent lookups so UI cards populate smoothly in real time.
pub async fn match_online_covers_for_tracks_streaming<F>(
    tracks: &[AgentTrackInput],
    max_lookups: usize,
    mut on_batch: F,
) -> HashMap<String, String>
where
    F: FnMut(HashMap<String, String>) + Send,
{
    let mut matched_by_track_id: HashMap<String, String> = HashMap::new();
    let mut matched_by_lookup_key: HashMap<String, String> = HashMap::new();

    // Group coverless tracks by deduplicated lookup key preserving encounter order
    let mut grouped_ids: HashMap<String, Vec<String>> = HashMap::new();
    let mut pending_jobs: Vec<(String, String, String, String, f64)> = Vec::new();
    let now = unix_now_secs();

    for tr in tracks {
        if tr.artwork_url.is_some() {
            continue;
        }
        let album_from_tag = lookup_track_album_from_tag(&tr.id).unwrap_or(true);
        let eff_album = if album_from_tag {
            tr.album_name.as_str()
        } else {
            ""
        };
        let Some(key) =
            make_online_cover_lookup_key_ex(&tr.name, &tr.artist_name, eff_album, album_from_tag)
        else {
            continue;
        };
        let is_first = !grouped_ids.contains_key(&key);
        grouped_ids.entry(key.clone()).or_default().push(tr.id.clone());
        if !is_first {
            continue;
        }
        match cover_cache_get_at(&key, now) {
            CoverCacheLookup::Hit(url) => {
                matched_by_lookup_key.insert(key, url);
            }
            CoverCacheLookup::NegativeFresh => {
                // Skip confirmed-miss keys without burning network budget
            }
            CoverCacheLookup::Miss => {
                let in_cooldown = LOCAL_COVER_TRANSIENT_COOLDOWN
                    .lock()
                    .ok()
                    .and_then(|cd| cd.get(&key).copied())
                    .is_some_and(|ts| now.saturating_sub(ts) < LOCAL_COVER_TRANSIENT_COOLDOWN_SECS);
                if !in_cooldown && pending_jobs.len() < max_lookups {
                    pending_jobs.push((
                        key,
                        tr.name.clone(),
                        tr.artist_name.clone(),
                        eff_album.to_string(),
                        tr.duration_sec,
                    ));
                }
            }
        }
    }

    // Apply already-cached positive hits to all matching track IDs immediately
    if !matched_by_lookup_key.is_empty() {
        let mut cached_batch = HashMap::new();
        for (key, url) in &matched_by_lookup_key {
            if let Some(ids) = grouped_ids.get(key) {
                for id in ids {
                    matched_by_track_id.insert(id.clone(), url.clone());
                    cached_batch.insert(id.clone(), url.clone());
                }
            }
        }
        if !cached_batch.is_empty() {
            update_runtime_caches_with_matched_covers(&cached_batch, &matched_by_lookup_key);
            on_batch(cached_batch);
        }
    }

    // Execute live lookups in bounded batches of 4, streaming each completed batch straight to UI!
    for chunk in pending_jobs.chunks(4) {
        let mut handles = Vec::with_capacity(chunk.len());
        for (key, title, artist, album, dur) in chunk {
            let k = key.clone();
            let t = title.clone();
            let a = artist.clone();
            let alb = album.clone();
            let d = *dur;
            handles.push(async move {
                let res = resolve_online_cover_for_key(&k, &t, &a, &alb, d, false).await;
                (k, res)
            });
        }
        let results: Vec<(String, Option<String>)> = match handles.len() {
            1 => {
                let mut it = handles.into_iter();
                vec![it.next().unwrap().await]
            }
            2 => {
                let mut it = handles.into_iter();
                let (r0, r1) = tokio::join!(it.next().unwrap(), it.next().unwrap());
                vec![r0, r1]
            }
            3 => {
                let mut it = handles.into_iter();
                let (r0, r1, r2) =
                    tokio::join!(it.next().unwrap(), it.next().unwrap(), it.next().unwrap());
                vec![r0, r1, r2]
            }
            4 => {
                let mut it = handles.into_iter();
                let (r0, r1, r2, r3) = tokio::join!(
                    it.next().unwrap(),
                    it.next().unwrap(),
                    it.next().unwrap(),
                    it.next().unwrap()
                );
                vec![r0, r1, r2, r3]
            }
            _ => Vec::new(),
        };
        let mut batch_by_id = HashMap::new();
        let mut batch_by_key = HashMap::new();
        for (key, url_opt) in results {
            if let Some(url) = url_opt {
                if let Some(ids) = grouped_ids.get(&key) {
                    for id in ids {
                        matched_by_track_id.insert(id.clone(), url.clone());
                        batch_by_id.insert(id.clone(), url.clone());
                    }
                }
                matched_by_lookup_key.insert(key.clone(), url.clone());
                batch_by_key.insert(key, url);
            }
        }
        if !batch_by_id.is_empty() {
            update_runtime_caches_with_matched_covers(&batch_by_id, &batch_by_key);
            on_batch(batch_by_id);
        }
    }

    matched_by_track_id
}

pub async fn match_online_covers_for_tracks(
    tracks: &[AgentTrackInput],
    max_lookups: usize,
) -> HashMap<String, String> {
    match_online_covers_for_tracks_streaming(tracks, max_lookups, |_| {}).await
}

#[cfg(test)]
fn parse_mp3_bytes(bytes: &[u8]) -> ParsedAudioMeta {
    let mut cur = std::io::Cursor::new(bytes);
    parse_mp3_reader(&mut cur, bytes.len() as u64)
}

#[cfg(test)]
fn parse_mp4_bytes(bytes: &[u8]) -> ParsedAudioMeta {
    let mut cur = std::io::Cursor::new(bytes);
    parse_mp4_reader(&mut cur, bytes.len() as u64)
}

// ============================================================================
// Unit Tests (Pure-Rust, Sandbox-Safe, Zero Network / Real APPDATA Writes)
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;

    fn encode_synchsafe(n: u32) -> [u8; 4] {
        [
            ((n >> 21) & 0x7F) as u8,
            ((n >> 14) & 0x7F) as u8,
            ((n >> 7) & 0x7F) as u8,
            (n & 0x7F) as u8,
        ]
    }

    fn make_id3_frame_v23(id: &[u8; 4], payload: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(id);
        out.extend_from_slice(&(payload.len() as u32).to_be_bytes());
        out.extend_from_slice(&[0, 0]);
        out.extend_from_slice(payload);
        out
    }

    fn make_id3_frame_v24(id: &[u8; 4], payload: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(id);
        out.extend_from_slice(&encode_synchsafe(payload.len() as u32));
        out.extend_from_slice(&[0, 0]);
        out.extend_from_slice(payload);
        out
    }

    fn fake_png_bytes() -> Vec<u8> {
        let mut v = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
        v.extend_from_slice(&[0u8; 24]);
        v
    }

    fn fake_jpeg_bytes() -> Vec<u8> {
        let mut v = vec![0xFF, 0xD8, 0xFF, 0xE0];
        v.extend_from_slice(&[0x00; 24]);
        v
    }

    #[test]
    fn test_id3v23_utf16_and_apic_and_mp3_xing_duration() {
        let mut frames = Vec::new();

        // TIT2 in UTF-16LE with BOM: "夜曲"
        let mut tit2 = vec![1u8, 0xFF, 0xFE];
        for cu in "夜曲".encode_utf16() {
            tit2.extend_from_slice(&cu.to_le_bytes());
        }
        frames.extend_from_slice(&make_id3_frame_v23(b"TIT2", &tit2));

        // TPE1 in UTF-16BE with BOM: "周杰伦"
        let mut tpe1 = vec![1u8, 0xFE, 0xFF];
        for cu in "周杰伦".encode_utf16() {
            tpe1.extend_from_slice(&cu.to_be_bytes());
        }
        frames.extend_from_slice(&make_id3_frame_v23(b"TPE1", &tpe1));

        // TALB in Latin-1: "November's Chopin"
        let mut talb = vec![0u8];
        talb.extend_from_slice(b"November's Chopin");
        frames.extend_from_slice(&make_id3_frame_v23(b"TALB", &talb));

        // TRCK: "01/12"
        let mut trck = vec![0u8];
        trck.extend_from_slice(b"01/12");
        frames.extend_from_slice(&make_id3_frame_v23(b"TRCK", &trck));

        // TYER: "2005"
        let mut tyer = vec![0u8];
        tyer.extend_from_slice(b"2005");
        frames.extend_from_slice(&make_id3_frame_v23(b"TYER", &tyer));

        // APIC with UTF-16 description + JPEG cover (picture type 3)
        let jpeg = fake_jpeg_bytes();
        let mut apic = vec![1u8]; // UTF-16
        apic.extend_from_slice(b"image/jpeg\0");
        apic.push(3u8); // Front Cover
        apic.extend_from_slice(&[0xFF, 0xFE, b'c', 0x00, 0x00, 0x00]); // UTF-16 desc "c\0"
        apic.extend_from_slice(&jpeg);
        frames.extend_from_slice(&make_id3_frame_v23(b"APIC", &apic));

        // Assemble ID3v2.3 header
        let mut mp3 = Vec::new();
        mp3.extend_from_slice(b"ID3");
        mp3.extend_from_slice(&[3, 0, 0]);
        mp3.extend_from_slice(&encode_synchsafe(frames.len() as u32));
        mp3.extend_from_slice(&frames);

        // Append a valid MPEG1 Layer III 44.1kHz 128kbps Stereo frame with Xing header (1000 frames)
        // Frame header: 0xFF 0xFB 0x90 0x00 -> MPEG1, Layer III, 128kbps, 44100Hz, Stereo
        let mut frame = vec![0u8; 417];
        frame[0] = 0xFF;
        frame[1] = 0xFB;
        frame[2] = 0x90;
        frame[3] = 0x00;
        // Xing at offset 4 + 32 = 36
        frame[36..40].copy_from_slice(b"Xing");
        frame[40..44].copy_from_slice(&1u32.to_be_bytes()); // frames flag
        frame[44..48].copy_from_slice(&1000u32.to_be_bytes());
        mp3.extend_from_slice(&frame);

        let meta = parse_mp3_bytes(&mp3);
        assert_eq!(meta.title.as_deref(), Some("夜曲"));
        assert_eq!(meta.artist.as_deref(), Some("周杰伦"));
        assert_eq!(meta.album.as_deref(), Some("November's Chopin"));
        assert_eq!(meta.track_number, Some(1));
        assert_eq!(meta.year.as_deref(), Some("2005"));
        assert_eq!(meta.embedded_artwork.as_deref(), Some(jpeg.as_slice()));
        assert_eq!(meta.sample_rate, 44100);
        // 1000 * 1152 / 44100 ≈ 26.1224s
        assert!((meta.duration_sec - 26.1224).abs() < 0.05);
    }

    #[test]
    fn test_id3v24_utf8_and_utf16be_synchsafe() {
        let mut frames = Vec::new();
        let mut tit2 = vec![3u8]; // UTF-8
        tit2.extend_from_slice("晴天".as_bytes());
        frames.extend_from_slice(&make_id3_frame_v24(b"TIT2", &tit2));

        let mut tpe1 = vec![2u8]; // UTF-16BE without BOM
        for cu in "Jay".encode_utf16() {
            tpe1.extend_from_slice(&cu.to_be_bytes());
        }
        frames.extend_from_slice(&make_id3_frame_v24(b"TPE1", &tpe1));

        let mut tdrc = vec![3u8];
        tdrc.extend_from_slice(b"2003-07-31");
        frames.extend_from_slice(&make_id3_frame_v24(b"TDRC", &tdrc));

        let mut tag = Vec::new();
        tag.extend_from_slice(b"ID3");
        tag.extend_from_slice(&[4, 0, 0]);
        tag.extend_from_slice(&encode_synchsafe(frames.len() as u32));
        tag.extend_from_slice(&frames);

        let mut meta = ParsedAudioMeta::default();
        let len = parse_id3v2_bytes(&tag, &mut meta).expect("valid id3v2.4");
        assert_eq!(len, tag.len());
        assert_eq!(meta.title.as_deref(), Some("晴天"));
        assert_eq!(meta.artist.as_deref(), Some("Jay"));
        assert_eq!(meta.year.as_deref(), Some("2003"));
    }

    #[test]
    fn test_flac_streaminfo_vorbis_comment_and_picture() {
        let mut flac = Vec::new();
        flac.extend_from_slice(b"fLaC");

        // Block 0: STREAMINFO (not last, type 0, len 34)
        // sample_rate = 96000 (20 bits), channels = 2 -> 1 (3 bits), bit_depth = 24 -> 23 (5 bits), total_samples = 96000 * 180 = 17_280_000 (36 bits)
        let sr: u64 = 96_000;
        let ch_minus1: u64 = 1;
        let bd_minus1: u64 = 23;
        let total_samples: u64 = 96_000 * 180;
        let packed: u64 = (sr << 44) | (ch_minus1 << 41) | (bd_minus1 << 36) | total_samples;
        let mut si = vec![0u8; 34];
        si[10..18].copy_from_slice(&packed.to_be_bytes());
        flac.extend_from_slice(&[0x00, 0x00, 0x00, 34]);
        flac.extend_from_slice(&si);

        // Block 4: VORBIS_COMMENT (not last, type 4)
        let mut vc = Vec::new();
        let vendor = b"AM-Light-Test";
        vc.extend_from_slice(&(vendor.len() as u32).to_le_bytes());
        vc.extend_from_slice(vendor);
        let comments = [
            "TITLE=青花瓷",
            "ARTIST=周杰伦",
            "ALBUM=我很忙",
            "TRACKNUMBER=3/10",
            "DATE=2007",
        ];
        vc.extend_from_slice(&(comments.len() as u32).to_le_bytes());
        for c in comments {
            vc.extend_from_slice(&(c.len() as u32).to_le_bytes());
            vc.extend_from_slice(c.as_bytes());
        }
        flac.push(0x04);
        flac.extend_from_slice(&[
            ((vc.len() >> 16) & 0xFF) as u8,
            ((vc.len() >> 8) & 0xFF) as u8,
            (vc.len() & 0xFF) as u8,
        ]);
        flac.extend_from_slice(&vc);

        // Block 6: PICTURE (last=0x80 | 6 = 0x86)
        let png = fake_png_bytes();
        let mut pic = Vec::new();
        pic.extend_from_slice(&3u32.to_be_bytes()); // front cover
        let mime = b"image/png";
        pic.extend_from_slice(&(mime.len() as u32).to_be_bytes());
        pic.extend_from_slice(mime);
        pic.extend_from_slice(&0u32.to_be_bytes()); // desc len
        pic.extend_from_slice(&[0u8; 16]); // w/h/depth/colors
        pic.extend_from_slice(&(png.len() as u32).to_be_bytes());
        pic.extend_from_slice(&png);
        flac.push(0x86);
        flac.extend_from_slice(&[
            ((pic.len() >> 16) & 0xFF) as u8,
            ((pic.len() >> 8) & 0xFF) as u8,
            (pic.len() & 0xFF) as u8,
        ]);
        flac.extend_from_slice(&pic);

        let meta = parse_flac_bytes(&flac);
        assert_eq!(meta.sample_rate, 96_000);
        assert_eq!(meta.channels, 2);
        assert_eq!(meta.bit_depth, 24);
        assert!((meta.duration_sec - 180.0).abs() < 0.001);
        assert!(meta.audio_traits.contains(&"lossless".to_string()));
        assert!(meta.audio_traits.contains(&"hi-res-lossless".to_string()));
        assert_eq!(meta.title.as_deref(), Some("青花瓷"));
        assert_eq!(meta.artist.as_deref(), Some("周杰伦"));
        assert_eq!(meta.album.as_deref(), Some("我很忙"));
        assert_eq!(meta.track_number, Some(3));
        assert_eq!(meta.year.as_deref(), Some("2007"));
        assert_eq!(meta.embedded_artwork.as_deref(), Some(png.as_slice()));
    }

    fn build_test_wav(sample_rate: u32, channels: u16, bits: u16, duration_sec: u32) -> Vec<u8> {
        let byte_rate = sample_rate * channels as u32 * (bits as u32 / 8);
        let block_align = channels * (bits / 8);
        let data_size = byte_rate * duration_sec;

        // LIST/INFO chunk
        let mut info = Vec::new();
        info.extend_from_slice(b"INFO");
        let add_sub = |dst: &mut Vec<u8>, id: &[u8; 4], val: &str| {
            let mut bytes = val.as_bytes().to_vec();
            bytes.push(0);
            dst.extend_from_slice(id);
            dst.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
            dst.extend_from_slice(&bytes);
            if bytes.len() % 2 == 1 {
                dst.push(0);
            }
        };
        add_sub(&mut info, b"INAM", "Rainy Night");
        add_sub(&mut info, b"IART", "Studio WAV");
        add_sub(&mut info, b"IPRD", "HiRes Tape");

        let mut wav = Vec::new();
        wav.extend_from_slice(b"RIFF");
        wav.extend_from_slice(&0u32.to_le_bytes()); // placeholder
        wav.extend_from_slice(b"WAVE");

        // fmt chunk
        wav.extend_from_slice(b"fmt ");
        wav.extend_from_slice(&16u32.to_le_bytes());
        wav.extend_from_slice(&1u16.to_le_bytes()); // PCM
        wav.extend_from_slice(&channels.to_le_bytes());
        wav.extend_from_slice(&sample_rate.to_le_bytes());
        wav.extend_from_slice(&byte_rate.to_le_bytes());
        wav.extend_from_slice(&block_align.to_le_bytes());
        wav.extend_from_slice(&bits.to_le_bytes());

        // LIST chunk
        wav.extend_from_slice(b"LIST");
        wav.extend_from_slice(&(info.len() as u32).to_le_bytes());
        wav.extend_from_slice(&info);

        // data chunk
        wav.extend_from_slice(b"data");
        wav.extend_from_slice(&data_size.to_le_bytes());
        wav.extend_from_slice(&vec![0u8; data_size as usize]);

        let riff_size = (wav.len() - 8) as u32;
        wav[4..8].copy_from_slice(&riff_size.to_le_bytes());
        wav
    }

    #[test]
    fn test_wav_duration_bit_depth_and_list_info() {
        let wav = build_test_wav(48_000, 2, 24, 2);
        let meta = parse_wav_bytes(&wav);
        assert_eq!(meta.codec, "WAV");
        assert_eq!(meta.sample_rate, 48_000);
        assert_eq!(meta.channels, 2);
        assert_eq!(meta.bit_depth, 24);
        assert!((meta.duration_sec - 2.0).abs() < 0.001);
        assert!(meta.audio_traits.contains(&"hi-res-lossless".to_string()));
        assert_eq!(meta.title.as_deref(), Some("Rainy Night"));
        assert_eq!(meta.artist.as_deref(), Some("Studio WAV"));
        assert_eq!(meta.album.as_deref(), Some("HiRes Tape"));
    }

    #[test]
    fn test_mp4_mvhd_ilst_and_alac_detection() {
        fn make_box(fourcc: &[u8; 4], body: &[u8]) -> Vec<u8> {
            let mut v = Vec::with_capacity(8 + body.len());
            v.extend_from_slice(&((8 + body.len()) as u32).to_be_bytes());
            v.extend_from_slice(fourcc);
            v.extend_from_slice(body);
            v
        }
        fn make_ilst_text(atom: &[u8; 4], text: &str) -> Vec<u8> {
            let mut data_body = Vec::new();
            data_body.extend_from_slice(&1u32.to_be_bytes()); // UTF-8 type
            data_body.extend_from_slice(&0u32.to_be_bytes()); // locale
            data_body.extend_from_slice(text.as_bytes());
            let data_box = make_box(b"data", &data_body);
            make_box(atom, &data_box)
        }

        // mvhd v0: timescale=1000, duration=215000 (215s)
        let mut mvhd_body = vec![0u8; 24];
        mvhd_body[12..16].copy_from_slice(&1000u32.to_be_bytes());
        mvhd_body[16..20].copy_from_slice(&215_000u32.to_be_bytes());
        let mvhd = make_box(b"mvhd", &mvhd_body);

        // stsd with `alac`
        let mut alac_entry_body = vec![0u8; 28];
        alac_entry_body[16..18].copy_from_slice(&2u16.to_be_bytes()); // channels
        alac_entry_body[18..20].copy_from_slice(&16u16.to_be_bytes()); // sample_size
        alac_entry_body[24..28].copy_from_slice(&(44100u32 << 16).to_be_bytes());
        let alac_entry = make_box(b"alac", &alac_entry_body);
        let mut stsd_body = vec![0u8; 8];
        stsd_body[4..8].copy_from_slice(&1u32.to_be_bytes());
        stsd_body.extend_from_slice(&alac_entry);
        let stsd = make_box(b"stsd", &stsd_body);
        let trak = make_box(b"trak", &make_box(b"mdia", &make_box(b"minf", &make_box(b"stbl", &stsd))));

        // udta -> meta -> ilst
        let mut ilst_body = Vec::new();
        ilst_body.extend_from_slice(&make_ilst_text(b"\xA9nam", "Lossless Song"));
        ilst_body.extend_from_slice(&make_ilst_text(b"\xA9ART", "Apple Artist"));
        ilst_body.extend_from_slice(&make_ilst_text(b"\xA9alb", "ALAC Album"));
        let ilst = make_box(b"ilst", &ilst_body);
        let mut meta_body = vec![0u8; 4]; // FullBox ver/flags
        meta_body.extend_from_slice(&ilst);
        let udta = make_box(b"udta", &make_box(b"meta", &meta_body));

        let mut moov_body = Vec::new();
        moov_body.extend_from_slice(&mvhd);
        moov_body.extend_from_slice(&trak);
        moov_body.extend_from_slice(&udta);
        let mp4 = make_box(b"moov", &moov_body);

        let meta = parse_mp4_bytes(&mp4);
        assert_eq!(meta.codec, "ALAC");
        assert!(meta.audio_traits.contains(&"lossless".to_string()));
        assert!((meta.duration_sec - 215.0).abs() < 0.01);
        assert_eq!(meta.title.as_deref(), Some("Lossless Song"));
        assert_eq!(meta.artist.as_deref(), Some("Apple Artist"));
        assert_eq!(meta.album.as_deref(), Some("ALAC Album"));
    }

    #[test]
    fn test_filename_fallback_variants() {
        assert_eq!(
            parse_filename_fallback("周杰伦 - 稻香"),
            (None, Some("周杰伦".to_string()), "稻香".to_string())
        );
        assert_eq!(
            parse_filename_fallback("01. Night Walk"),
            (Some(1), None, "Night Walk".to_string())
        );
        assert_eq!(
            parse_filename_fallback("02 - Artist Name - Track Title"),
            (Some(2), Some("Artist Name".to_string()), "Track Title".to_string())
        );
        assert_eq!(
            parse_filename_fallback("[07] Nocturne"),
            (Some(7), None, "Nocturne".to_string())
        );
    }

    #[test]
    fn test_webdav_propfind_xml_namespaces_and_entities() {
        // Test D:, d:, and default namespace mixed + self-closing collection + XML entities
        let xml = r#"<?xml version="1.0" encoding="utf-8"?>
<D:multistatus xmlns:D="DAV:">
  <D:response>
    <D:href>/dav/Music/</D:href>
    <D:propstat>
      <D:prop>
        <D:resourcetype><D:collection/></D:resourcetype>
        <D:displayname>Music</D:displayname>
      </D:prop>
    </D:propstat>
  </D:response>
  <d:response xmlns:d="DAV:">
    <d:href>/dav/Music/Rock%20%26%20Roll/</d:href>
    <d:propstat>
      <d:prop>
        <d:resourcetype><d:collection /></d:resourcetype>
        <d:displayname>Rock &amp; Roll</d:displayname>
      </d:prop>
    </d:propstat>
  </d:response>
  <response xmlns="DAV:">
    <href>/dav/Music/01%20%E6%99%B4%E5%A4%A9.flac</href>
    <propstat>
      <prop>
        <resourcetype></resourcetype>
        <getcontentlength>34567890</getcontentlength>
        <displayname>01 晴天.flac</displayname>
      </prop>
    </propstat>
  </response>
</D:multistatus>"#;

        let entries = parse_webdav_propfind_xml(xml);
        assert_eq!(entries.len(), 3);
        assert!(entries[0].is_collection);
        assert_eq!(entries[0].href, "/dav/Music/");
        assert!(entries[1].is_collection);
        assert_eq!(entries[1].display_name.as_deref(), Some("Rock & Roll"));
        assert!(!entries[2].is_collection);
        assert_eq!(entries[2].content_length, 34_567_890);
        assert_eq!(entries[2].display_name.as_deref(), Some("01 晴天.flac"));
    }

    #[test]
    fn test_subsonic_auth_url_and_json_parsing() {
        let url = build_subsonic_url_with_salt(
            "https://navidrome.local:4533/rest/",
            "alice",
            "secret123",
            "abcd1234",
            "ping.view",
            &[("id", "42")],
        )
        .expect("url");
        let expected_token = md5_hex(b"secret123abcd1234");
        assert!(url.starts_with("https://navidrome.local:4533/rest/ping.view?"));
        assert!(url.contains("u=alice"));
        assert!(url.contains(&format!("t={expected_token}")));
        assert!(url.contains("s=abcd1234"));
        assert!(url.contains("v=1.16.1"));
        assert!(url.contains("c=AM-Light"));
        assert!(url.contains("f=json"));
        assert!(url.contains("id=42"));

        let src = LocalNasSource {
            id: make_source_id(LocalSourceKind::Subsonic, "https://navidrome.local:4533"),
            name: "Home Navidrome".to_string(),
            kind: LocalSourceKind::Subsonic,
            path_or_url: "https://navidrome.local:4533".to_string(),
            username: "alice".to_string(),
            password: "secret123".to_string(),
            enabled: true,
            recursive: true,
        };
        let song_json: Value = serde_json::json!({
            "id": "s-999",
            "title": "Blue in Green",
            "artist": "Miles Davis",
            "album": "Kind of Blue",
            "duration": 337,
            "suffix": "flac",
            "bitRate": 920,
            "samplingRate": 96000,
            "bitDepth": 24,
            "coverArt": "al-77"
        });
        let track = parse_subsonic_song(&src, &song_json).expect("parsed song");
        assert_eq!(track.id, format!("subsonic:{}:s-999", src.id));
        assert_eq!(track.name, "Blue in Green");
        assert_eq!(track.artist_name, "Miles Davis");
        assert_eq!(track.album_name, "Kind of Blue");
        assert!((track.duration_sec - 337.0).abs() < 0.01);
        assert!(track.audio_traits.contains(&"lossless".to_string()));
        assert!(track.audio_traits.contains(&"hi-res-lossless".to_string()));
        assert!(track
            .artwork_url
            .as_deref()
            .is_some_and(|u| u.contains("getCoverArt.view") && u.contains("id=al-77")));

        let err_json: Value = serde_json::json!({
            "subsonic-response": {
                "status": "failed",
                "error": { "code": 40, "message": "Wrong username or password" }
            }
        });
        assert!(parse_subsonic_envelope(&err_json).is_err());
    }

    #[test]
    fn test_tracks_from_local_file_paths_and_sandbox_isolation() {
        assert!(is_test_sandbox());
        assert!(local_disk_index_path().is_none());

        let tmp_dir = std::env::temp_dir().join(format!(
            "amlight_local_media_test_{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(1)
        ));
        fs::create_dir_all(&tmp_dir).expect("create tmp dir");
        let wav_path = tmp_dir.join("01 - Test Artist - Unit Song.wav");
        let wav_bytes = build_test_wav(44_100, 2, 16, 1);
        fs::write(&wav_path, &wav_bytes).expect("write wav");

        let tracks = tracks_from_local_file_paths(&[wav_path.clone()]);
        assert_eq!(tracks.len(), 1);
        let tr = &tracks[0];
        assert!(tr.id.starts_with("local:"));
        assert_eq!(tr.name, "Rainy Night"); // LIST/INFO overrides filename
        assert_eq!(tr.artist_name, "Studio WAV");
        assert_eq!(tr.album_name, "HiRes Tape");
        assert!((tr.duration_sec - 1.0).abs() < 0.01);
        assert!(tr.audio_traits.contains(&"lossless".to_string()));
        assert_eq!(find_local_track_path(&tr.id), Some(wav_path.clone()));

        // Verify disk index save/load helper in temp dir
        let idx_file = tmp_dir.join("test_index.json");
        let mut idx = DiskIndexFile {
            version: DISK_INDEX_VERSION,
            entries: HashMap::new(),
        };
        idx.entries.insert(
            "k1".to_string(),
            DiskIndexEntry {
                file_size: wav_bytes.len() as u64,
                mtime_secs: 12345,
                title: "Cached".to_string(),
                ..Default::default()
            },
        );
        save_disk_index_to_path(&idx_file, &idx).expect("save index");
        let loaded = load_disk_index_from_path(&idx_file);
        assert_eq!(loaded.entries.get("k1").map(|e| e.title.as_str()), Some("Cached"));

        let _ = fs::remove_dir_all(&tmp_dir);
    }

    #[tokio::test]
    async fn test_empty_sources_home_bundle() {
        let bundle = scan_and_fetch_home(&[], true)
            .await
            .expect("empty sources should succeed");
        assert!(bundle.songs.is_empty());
        assert!(bundle.albums.is_empty());
        assert!(bundle.shelves.is_empty());
        assert!(!bundle.summary_note.is_empty());
    }

    #[tokio::test]
    async fn test_local_folder_scan_search_detail_radio_and_stream() {
        let tmp_dir = std::env::temp_dir().join(format!(
            "amlight_local_scan_e2e_{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(2)
        ));
        let sub_dir = tmp_dir.join("AlbumDir");
        fs::create_dir_all(&sub_dir).expect("create sub dir");

        let wav_path = sub_dir.join("01 - Artist - Sample.wav");
        fs::write(&wav_path, build_test_wav(48_000, 2, 24, 1)).expect("write wav");
        fs::write(sub_dir.join("cover.jpg"), fake_jpeg_bytes()).expect("write cover");
        fs::write(
            sub_dir.join("MyMix.m3u8"),
            "#EXTM3U\n01 - Artist - Sample.wav\n",
        )
        .expect("write m3u8");

        let src = LocalNasSource {
            id: make_source_id(LocalSourceKind::LocalFolder, &tmp_dir.to_string_lossy()),
            name: "TestDisk".to_string(),
            kind: LocalSourceKind::LocalFolder,
            path_or_url: tmp_dir.to_string_lossy().to_string(),
            username: String::new(),
            password: String::new(),
            enabled: true,
            recursive: true,
        };

        let conn_msg = test_source_connection(&src).await.expect("test conn");
        assert!(conn_msg.contains("连接成功"));

        let bundle = scan_and_fetch_home(&[src.clone()], true)
            .await
            .expect("scan home");
        assert_eq!(bundle.songs.len(), 1);
        assert_eq!(bundle.albums.len(), 1);
        assert_eq!(bundle.artists.len(), 1);
        assert_eq!(bundle.folders.len(), 1);
        assert_eq!(bundle.playlists.len(), 1);
        assert!(!bundle.shelves.is_empty());
        assert!(!bundle.browse_shelves.is_empty());
        assert!(bundle.songs[0]
            .artwork_url
            .as_deref()
            .is_some_and(|u| u.starts_with("local-art://")));

        let sr = search_library(&[src.clone()], "Rainy")
            .await
            .expect("search");
        assert_eq!(sr.songs.len(), 1);

        let alb_det = fetch_detail(&[src.clone()], "local-album", &bundle.albums[0].id)
            .await
            .expect("album detail");
        assert_eq!(alb_det.tracks.len(), 1);

        let art_det = fetch_detail(&[src.clone()], "local-artist", &bundle.artists[0].id)
            .await
            .expect("artist detail");
        assert_eq!(art_det.tracks.len(), 1);
        assert_eq!(art_det.related_albums.len(), 1);

        let fld_det = fetch_detail(&[src.clone()], "local-folder", &bundle.folders[0].id)
            .await
            .expect("folder detail");
        assert_eq!(fld_det.tracks.len(), 1);

        let pl_det = fetch_detail(&[src.clone()], "local-playlist", &bundle.playlists[0].id)
            .await
            .expect("playlist detail");
        assert_eq!(pl_det.tracks.len(), 1);

        let radio = fetch_radio_tracks(&[src.clone()]).await.expect("radio");
        assert_eq!(radio.len(), 1);

        let stream = resolve_track_stream(&[src], &bundle.songs[0].id)
            .await
            .expect("resolve local stream");
        assert_eq!(stream.local_path.as_deref(), Some(wav_path.to_string_lossy().as_ref()));
        assert!(!stream.use_range_stream);
        assert_eq!(stream.file_ext, "wav");
        assert_eq!(stream.codec, "WAV");

        let _ = fs::remove_dir_all(&tmp_dir);
    }

    #[tokio::test]
    async fn test_resolve_webdav_and_subsonic_streams() {
        let wd_src = LocalNasSource {
            id: make_source_id(LocalSourceKind::WebDav, "https://nas.local/dav/music"),
            name: "MyWebDAV".to_string(),
            kind: LocalSourceKind::WebDav,
            path_or_url: "https://nas.local/dav/music".to_string(),
            username: "admin".to_string(),
            password: "pw".to_string(),
            enabled: true,
            recursive: true,
        };
        let wd_tid = build_webdav_track_id(&wd_src.id, "周杰伦/01 晴天.flac");
        let wd_stream = resolve_track_stream(&[wd_src.clone()], &wd_tid)
            .await
            .expect("webdav stream");
        assert!(wd_stream.use_range_stream);
        assert!(wd_stream.local_path.is_none());
        assert_eq!(wd_stream.file_ext, "flac");
        assert!(wd_stream.url.starts_with("https://nas.local/dav/music/"));
        assert!(wd_stream.url.ends_with(".flac"));
        assert_eq!(wd_stream.extra_headers.len(), 1);
        assert_eq!(wd_stream.extra_headers[0].0, "Authorization");
        assert!(wd_stream.extra_headers[0].1.starts_with("Basic "));

        let sub_src = LocalNasSource {
            id: make_source_id(LocalSourceKind::Subsonic, "https://nav.local:4533"),
            name: "MyNav".to_string(),
            kind: LocalSourceKind::Subsonic,
            path_or_url: "https://nav.local:4533".to_string(),
            username: "u1".to_string(),
            password: "p1".to_string(),
            enabled: true,
            recursive: true,
        };
        // Seed track record via parse_subsonic_song so resolve_track_stream doesn't need network
        let song_json: Value = serde_json::json!({
            "id": "track-7",
            "title": "Test Song",
            "artist": "Test Artist",
            "album": "Test Album",
            "duration": 200,
            "suffix": "flac",
            "bitRate": 1000,
            "samplingRate": 48000,
            "bitDepth": 24
        });
        let tr = parse_subsonic_song(&sub_src, &song_json).expect("song");
        let sub_stream = resolve_track_stream(&[sub_src], &tr.id)
            .await
            .expect("subsonic stream");
        assert!(sub_stream.use_range_stream);
        assert!(sub_stream.local_path.is_none());
        assert_eq!(sub_stream.file_ext, "flac");
        assert_eq!(sub_stream.codec, "FLAC");
        assert!(sub_stream.url.contains("/rest/stream.view?"));
        assert!(sub_stream.url.contains("id=track-7"));
        assert!(sub_stream.url.contains("u=u1"));
    }

    #[tokio::test]
    async fn test_check_path_exists_with_timeout_offloads_off_async_worker() {
        let missing = std::env::temp_dir().join("amlight_definitely_missing_smb_check_file_xyz.flac");
        let exists = check_path_exists_with_timeout(missing, LOCAL_PATH_EXISTS_TIMEOUT)
            .await
            .expect("missing local path should resolve quickly");
        assert!(!exists);

        let cur = std::env::current_dir().expect("cwd");
        let cur_exists = check_path_exists_with_timeout(cur, LOCAL_PATH_EXISTS_TIMEOUT)
            .await
            .expect("existing dir should resolve quickly");
        assert!(cur_exists);
        assert_eq!(LOCAL_PATH_EXISTS_TIMEOUT, Duration::from_secs(4));
        assert_eq!(
            LOCAL_PATH_EXISTS_TIMEOUT_ERR,
            "访问本地/NAS 音频文件超时（请检查网络共享连接）"
        );
    }

    #[tokio::test]
    async fn test_rescan_prunes_deleted_and_renamed_tracks_from_disk_index_and_caches() {
        let tmp_dir = std::env::temp_dir().join(format!(
            "amlight_prune_test_{}_{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(3)
        ));
        fs::create_dir_all(&tmp_dir).expect("create tmp dir");
        let idx_path = tmp_dir.join("local_library.json");
        let wav_a = tmp_dir.join("track_a.wav");
        let wav_b = tmp_dir.join("track_b.wav");
        fs::write(&wav_a, build_test_wav(44_100, 2, 16, 1)).expect("write wav a");
        fs::write(&wav_b, build_test_wav(44_100, 2, 16, 1)).expect("write wav b");

        let src = LocalNasSource {
            id: make_source_id(LocalSourceKind::LocalFolder, &tmp_dir.to_string_lossy()),
            name: "PruneDisk".to_string(),
            kind: LocalSourceKind::LocalFolder,
            path_or_url: tmp_dir.to_string_lossy().to_string(),
            username: String::new(),
            password: String::new(),
            enabled: true,
            recursive: true,
        };

        // 1. Scan with explicit DiskIndex path -> both tracks persisted to local_library.json
        let (recs1, _, _, _) =
            scan_local_and_smb_sources_with_index(vec![src.clone()], Some(idx_path.clone()));
        assert_eq!(recs1.len(), 2);
        let disk1 = load_disk_index_from_path(&idx_path);
        assert!(disk1.entries.contains_key(&canonical_path_key(&wav_a)));
        assert!(disk1.entries.contains_key(&canonical_path_key(&wav_b)));

        // Also populate runtime snapshot / caches via ensure_snapshot
        let bundle1 = scan_and_fetch_home(&[src.clone()], true)
            .await
            .expect("initial scan");
        assert_eq!(bundle1.songs.len(), 2);
        let id_a = make_local_track_id(&wav_a);
        let id_b = make_local_track_id(&wav_b);
        assert_eq!(find_local_track_path(&id_a), Some(wav_a.clone()));
        assert_eq!(find_local_track_path(&id_b), Some(wav_b.clone()));

        // 2. Delete track_a and rename track_b -> track_b_renamed.wav
        fs::remove_file(&wav_a).expect("remove wav a");
        let wav_b_renamed = tmp_dir.join("track_b_renamed.wav");
        fs::rename(&wav_b, &wav_b_renamed).expect("rename wav b");

        // 3. Rescan DiskIndex -> stale paths pruned from local_library.json
        let (recs2, _, _, _) =
            scan_local_and_smb_sources_with_index(vec![src.clone()], Some(idx_path.clone()));
        assert_eq!(recs2.len(), 1);
        let disk2 = load_disk_index_from_path(&idx_path);
        assert_eq!(disk2.entries.len(), 1);
        assert!(!disk2.entries.contains_key(&canonical_path_key(&wav_a)));
        assert!(!disk2.entries.contains_key(&canonical_path_key(&wav_b)));
        assert!(disk2.entries.contains_key(&canonical_path_key(&wav_b_renamed)));

        // 4. Rescan runtime snapshot -> stale IDs pruned from LOCAL_TRACK_PATHS, TRACK_RECORDS_BY_ID & lyrics
        let bundle2 = scan_and_fetch_home(&[src.clone()], true)
            .await
            .expect("rescan after delete/rename");
        assert_eq!(bundle2.songs.len(), 1);
        let id_b_new = make_local_track_id(&wav_b_renamed);
        assert!(find_local_track_path(&id_a).is_none());
        assert!(find_local_track_path(&id_b).is_none());
        assert_eq!(find_local_track_path(&id_b_new), Some(wav_b_renamed.clone()));
        {
            let guard = TRACK_RECORDS_BY_ID.read().expect("records lock");
            assert!(!guard.contains_key(&id_a));
            assert!(!guard.contains_key(&id_b));
            assert!(guard.contains_key(&id_b_new));
        }
        assert!(resolve_track_stream(&[src], &id_a).await.is_err());

        let _ = fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn test_embedded_lyrics_id3v2_uslt_sylt_and_wav() {
        let tmp_dir = std::env::temp_dir().join(format!(
            "amlight_emb_id3_{}_{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(4)
        ));
        fs::create_dir_all(&tmp_dir).expect("create tmp dir");

        // 1. MP3 with ID3v2.3 USLT UTF-8
        let mut uslt_utf8 = vec![3u8]; // UTF-8
        uslt_utf8.extend_from_slice(b"zho");
        uslt_utf8.extend_from_slice(b"desc\0");
        uslt_utf8.extend_from_slice("[00:01.00]晴天故事\r\n[00:05.00]小黄花".as_bytes());
        let f_uslt = make_id3_frame_v23(b"USLT", &uslt_utf8);
        let mut mp3_utf8 = Vec::new();
        mp3_utf8.extend_from_slice(b"ID3");
        mp3_utf8.extend_from_slice(&[3, 0, 0]);
        mp3_utf8.extend_from_slice(&encode_synchsafe(f_uslt.len() as u32));
        mp3_utf8.extend_from_slice(&f_uslt);
        let p_utf8 = tmp_dir.join("uslt_utf8.mp3");
        fs::write(&p_utf8, &mp3_utf8).expect("write mp3 utf8");
        assert_eq!(
            extract_embedded_lyrics(&p_utf8).as_deref(),
            Some("[00:01.00]晴天故事\n[00:05.00]小黄花")
        );

        // 2. MP3 with ID3v2.3 USLT UTF-16LE with BOM
        let mut uslt_u16 = vec![1u8]; // UTF-16 with BOM
        uslt_u16.extend_from_slice(b"chi");
        uslt_u16.extend_from_slice(&[0xFF, 0xFE, b'd', 0x00, 0x00, 0x00]); // desc "d\0"
        uslt_u16.extend_from_slice(&[0xFF, 0xFE]); // text BOM
        for cu in "[00:02.50]夜曲回响".encode_utf16() {
            uslt_u16.extend_from_slice(&cu.to_le_bytes());
        }
        let f_u16 = make_id3_frame_v23(b"USLT", &uslt_u16);
        let mut mp3_u16 = Vec::new();
        mp3_u16.extend_from_slice(b"ID3");
        mp3_u16.extend_from_slice(&[3, 0, 0]);
        mp3_u16.extend_from_slice(&encode_synchsafe(f_u16.len() as u32));
        mp3_u16.extend_from_slice(&f_u16);
        let p_u16 = tmp_dir.join("uslt_u16.mp3");
        fs::write(&p_u16, &mp3_u16).expect("write mp3 u16");
        assert_eq!(
            extract_embedded_lyrics(&p_u16).as_deref(),
            Some("[00:02.50]夜曲回响")
        );

        // 3. MP3 with ID3v2.4 USLT Latin-1
        let mut uslt_l1 = vec![0u8]; // ISO-8859-1
        uslt_l1.extend_from_slice(b"eng");
        uslt_l1.push(0); // empty descriptor
        uslt_l1.extend_from_slice(b"[00:03.00]Caf\xE9 Lights");
        let f_l1 = make_id3_frame_v24(b"USLT", &uslt_l1);
        let mut mp3_l1 = Vec::new();
        mp3_l1.extend_from_slice(b"ID3");
        mp3_l1.extend_from_slice(&[4, 0, 0]);
        mp3_l1.extend_from_slice(&encode_synchsafe(f_l1.len() as u32));
        mp3_l1.extend_from_slice(&f_l1);
        let p_l1 = tmp_dir.join("uslt_l1.mp3");
        fs::write(&p_l1, &mp3_l1).expect("write mp3 l1");
        assert_eq!(
            extract_embedded_lyrics(&p_l1).as_deref(),
            Some("[00:03.00]Café Lights")
        );

        // 4. MP3 with ID3v2.3 SYLT (synced ms timestamps -> LRC)
        let mut sylt = vec![3u8]; // UTF-8
        sylt.extend_from_slice(b"eng");
        sylt.push(2); // timestamp format = milliseconds
        sylt.push(1); // content type = lyrics
        sylt.push(0); // empty descriptor
        sylt.extend_from_slice(b"First synced line\0");
        sylt.extend_from_slice(&12_340u32.to_be_bytes());
        sylt.extend_from_slice(b"Second synced line\0");
        sylt.extend_from_slice(&65_000u32.to_be_bytes());
        let f_sylt = make_id3_frame_v23(b"SYLT", &sylt);
        let mut mp3_sylt = Vec::new();
        mp3_sylt.extend_from_slice(b"ID3");
        mp3_sylt.extend_from_slice(&[3, 0, 0]);
        mp3_sylt.extend_from_slice(&encode_synchsafe(f_sylt.len() as u32));
        mp3_sylt.extend_from_slice(&f_sylt);
        let p_sylt = tmp_dir.join("sylt.mp3");
        fs::write(&p_sylt, &mp3_sylt).expect("write mp3 sylt");
        assert_eq!(
            extract_embedded_lyrics(&p_sylt).as_deref(),
            Some("[00:12.34]First synced line\n[01:05.00]Second synced line")
        );

        // 5. WAV containing an `id3 ` chunk with USLT
        let mut wav = build_test_wav(44_100, 2, 16, 1);
        wav.extend_from_slice(b"id3 ");
        wav.extend_from_slice(&(mp3_utf8.len() as u32).to_le_bytes());
        wav.extend_from_slice(&mp3_utf8);
        if mp3_utf8.len() % 2 == 1 {
            wav.push(0);
        }
        let riff_sz = (wav.len() - 8) as u32;
        wav[4..8].copy_from_slice(&riff_sz.to_le_bytes());
        let p_wav = tmp_dir.join("with_id3.wav");
        fs::write(&p_wav, &wav).expect("write wav");
        assert_eq!(
            extract_embedded_lyrics(&p_wav).as_deref(),
            Some("[00:01.00]晴天故事\n[00:05.00]小黄花")
        );

        let _ = fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn test_embedded_lyrics_flac_ogg_vorbis_and_mp4_lyr_and_size_cap() {
        let tmp_dir = std::env::temp_dir().join(format!(
            "amlight_emb_containers_{}_{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(5)
        ));
        fs::create_dir_all(&tmp_dir).expect("create tmp dir");

        // 1. FLAC with Vorbis Comment LYRICS & UNSYNCEDLYRICS (synced LYRICS takes precedence)
        let mut vc = Vec::new();
        let vendor = b"AM-Light-Test";
        vc.extend_from_slice(&(vendor.len() as u32).to_le_bytes());
        vc.extend_from_slice(vendor);
        let comments = [
            "TITLE=青花瓷",
            "UNSYNCEDLYRICS=天青色等烟雨",
            "LYRICS=[00:04.00]天青色等烟雨\n[00:08.00]而我在等你",
        ];
        vc.extend_from_slice(&(comments.len() as u32).to_le_bytes());
        for c in comments {
            vc.extend_from_slice(&(c.len() as u32).to_le_bytes());
            vc.extend_from_slice(c.as_bytes());
        }
        let mut flac = Vec::new();
        flac.extend_from_slice(b"fLaC");
        flac.push(0x84); // last block + VORBIS_COMMENT (type 4)
        flac.extend_from_slice(&[
            ((vc.len() >> 16) & 0xFF) as u8,
            ((vc.len() >> 8) & 0xFF) as u8,
            (vc.len() & 0xFF) as u8,
        ]);
        flac.extend_from_slice(&vc);
        let p_flac = tmp_dir.join("song.flac");
        fs::write(&p_flac, &flac).expect("write flac");
        assert_eq!(
            extract_embedded_lyrics(&p_flac).as_deref(),
            Some("[00:04.00]天青色等烟雨\n[00:08.00]而我在等你")
        );

        // 2. Ogg Vorbis with valid OggS pages carrying `\x03vorbis` comment header
        let make_ogg_page = |payload: &[u8]| -> Vec<u8> {
            let mut lacing = Vec::new();
            let mut rem = payload.len();
            while rem >= 255 {
                lacing.push(255u8);
                rem -= 255;
            }
            lacing.push(rem as u8);
            let mut page = vec![0u8; 27];
            page[0..4].copy_from_slice(b"OggS");
            page[26] = lacing.len() as u8;
            page.extend_from_slice(&lacing);
            page.extend_from_slice(payload);
            page
        };
        let mut ogg_ident = b"\x01vorbis".to_vec();
        ogg_ident.extend_from_slice(&[0u8; 23]);
        let mut ogg_comment = b"\x03vorbis".to_vec();
        ogg_comment.extend_from_slice(&vc);
        let mut ogg = Vec::new();
        ogg.extend_from_slice(&make_ogg_page(&ogg_ident));
        ogg.extend_from_slice(&make_ogg_page(&ogg_comment));
        let p_ogg = tmp_dir.join("song.ogg");
        fs::write(&p_ogg, &ogg).expect("write ogg");
        assert_eq!(
            extract_embedded_lyrics(&p_ogg).as_deref(),
            Some("[00:04.00]天青色等烟雨\n[00:08.00]而我在等你")
        );

        // 3. MP4 / M4A with `moov/udta/meta/ilst/©lyr`
        fn make_box(fourcc: &[u8; 4], body: &[u8]) -> Vec<u8> {
            let mut v = Vec::with_capacity(8 + body.len());
            v.extend_from_slice(&((8 + body.len()) as u32).to_be_bytes());
            v.extend_from_slice(fourcc);
            v.extend_from_slice(body);
            v
        }
        let mut data_body = Vec::new();
        data_body.extend_from_slice(&1u32.to_be_bytes()); // UTF-8
        data_body.extend_from_slice(&0u32.to_be_bytes());
        data_body.extend_from_slice("[00:10.00]MP4 Embedded Line".as_bytes());
        let lyr_atom = make_box(b"\xA9lyr", &make_box(b"data", &data_body));
        let ilst = make_box(b"ilst", &lyr_atom);
        let mut meta_body = vec![0u8; 4]; // FullBox ver/flags
        meta_body.extend_from_slice(&ilst);
        let moov = make_box(b"moov", &make_box(b"udta", &make_box(b"meta", &meta_body)));
        let mut m4a = make_box(b"ftyp", b"M4A \0\0\0\0M4A ");
        m4a.extend_from_slice(&moov);
        let p_m4a = tmp_dir.join("song.m4a");
        fs::write(&p_m4a, &m4a).expect("write m4a");
        assert_eq!(
            extract_embedded_lyrics(&p_m4a).as_deref(),
            Some("[00:10.00]MP4 Embedded Line")
        );

        // 4. Corrupted FLAC claiming 12 MiB VORBIS_COMMENT must never OOM and returns None
        let mut bad_flac = b"fLaC".to_vec();
        bad_flac.extend_from_slice(&[0x84, 0xC0, 0x00, 0x00]); // type 4, len = 12 MiB > 2 MiB cap
        bad_flac.extend_from_slice(&[0u8; 32]);
        let p_bad = tmp_dir.join("corrupt.flac");
        fs::write(&p_bad, &bad_flac).expect("write corrupt flac");
        assert!(extract_embedded_lyrics(&p_bad).is_none());

        let _ = fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn test_native_directory_watcher_detects_audio_and_lyrics_and_stops_cleanly() {
        let tmp_dir = std::env::temp_dir().join(format!(
            "amlight_watcher_test_{}_{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(6)
        ));
        let music_dir = tmp_dir.join("Music");
        let extra_lyrics_dir = tmp_dir.join("ExternalLyrics");
        fs::create_dir_all(&music_dir).expect("create music dir");
        fs::create_dir_all(&extra_lyrics_dir).expect("create lyrics dir");

        let src = LocalNasSource {
            id: make_source_id(LocalSourceKind::LocalFolder, &music_dir.to_string_lossy()),
            name: "WatchMusic".to_string(),
            kind: LocalSourceKind::LocalFolder,
            path_or_url: music_dir.to_string_lossy().to_string(),
            username: String::new(),
            password: String::new(),
            enabled: true,
            recursive: true,
        };

        let events = Arc::new((Mutex::new(Vec::<WatchEvent>::new()), Condvar::new()));
        let events_cb = Arc::clone(&events);
        let cb: Arc<dyn Fn(WatchEvent) + Send + Sync> = Arc::new(move |ev| {
            let (lock, cv) = &*events_cb;
            if let Ok(mut list) = lock.lock() {
                list.push(ev);
                cv.notify_all();
            }
        });

        stop_watcher();
        assert!(!is_watcher_active());

        let lyrics_dirs = vec![extra_lyrics_dir.to_string_lossy().to_string()];
        start_or_update_watcher(&[src.clone()], &lyrics_dirs, Arc::clone(&cb));
        assert!(is_watcher_active());

        // Calling again with identical watch specs is a clean no-op
        start_or_update_watcher(&[src.clone()], &lyrics_dirs, Arc::clone(&cb));
        assert!(is_watcher_active());

        // Create an audio file in music_dir + lyric file in extra_lyrics_dir
        fs::write(music_dir.join("new_track.flac"), b"fLaC").expect("write flac");
        fs::write(extra_lyrics_dir.join("new_track.lrc"), b"[00:01.00]Hi\n").expect("write lrc");

        // Wait up to 3s for debounced WatchEvent(s) covering both audio_changed and lyrics_changed
        let deadline = Instant::now() + Duration::from_secs(3);
        let mut saw_audio = false;
        let mut saw_lyrics = false;
        {
            let (lock, cv) = &*events;
            let mut list = lock.lock().unwrap();
            while Instant::now() < deadline {
                saw_audio = list.iter().any(|e| e.audio_changed);
                saw_lyrics = list.iter().any(|e| e.lyrics_changed);
                if saw_audio && saw_lyrics {
                    break;
                }
                let rem = deadline.saturating_duration_since(Instant::now());
                let (nl, _) = cv.wait_timeout(list, rem).unwrap();
                list = nl;
            }
        }
        assert!(saw_audio, "watcher must detect new .flac audio file");
        assert!(saw_lyrics, "watcher must detect new .lrc lyrics file");

        stop_watcher();
        assert!(!is_watcher_active());
        let _ = fs::remove_dir_all(&tmp_dir);
    }

    fn build_test_ogg_opus_with_picture(
        title: &str,
        artist: &str,
        album: &str,
        png_bytes: &[u8],
    ) -> Vec<u8> {
        // Build FLAC METADATA_BLOCK_PICTURE payload
        let mime = b"image/png";
        let mut pic = Vec::new();
        pic.extend_from_slice(&3u32.to_be_bytes()); // front cover
        pic.extend_from_slice(&(mime.len() as u32).to_be_bytes());
        pic.extend_from_slice(mime);
        pic.extend_from_slice(&0u32.to_be_bytes()); // desc len
        pic.extend_from_slice(&[0u8; 16]); // width, height, depth, colors
        pic.extend_from_slice(&(png_bytes.len() as u32).to_be_bytes());
        pic.extend_from_slice(png_bytes);
        let pic_b64 = general_purpose::STANDARD.encode(&pic);

        let comments = vec![
            format!("TITLE={title}"),
            format!("ARTIST={artist}"),
            format!("ALBUM={album}"),
            format!("METADATA_BLOCK_PICTURE={pic_b64}"),
        ];
        let vendor = b"am-light-test";
        let mut comment_pkt = Vec::new();
        comment_pkt.extend_from_slice(b"OpusTags");
        comment_pkt.extend_from_slice(&(vendor.len() as u32).to_le_bytes());
        comment_pkt.extend_from_slice(vendor);
        comment_pkt.extend_from_slice(&(comments.len() as u32).to_le_bytes());
        for c in &comments {
            let b = c.as_bytes();
            comment_pkt.extend_from_slice(&(b.len() as u32).to_le_bytes());
            comment_pkt.extend_from_slice(b);
        }

        let mut head_pkt = Vec::new();
        head_pkt.extend_from_slice(b"OpusHead");
        head_pkt.push(1); // version
        head_pkt.push(2); // channels
        head_pkt.extend_from_slice(&0u16.to_le_bytes()); // pre-skip
        head_pkt.extend_from_slice(&48_000u32.to_le_bytes()); // rate
        head_pkt.extend_from_slice(&[0u8; 3]);

        fn make_ogg_pages(packet: &[u8], granule: u64, seq_start: &mut u32) -> Vec<u8> {
            let mut out = Vec::new();
            let mut pos = 0usize;
            let mut first = true;
            loop {
                let mut lacing = Vec::new();
                let mut page_payload = Vec::new();
                while lacing.len() < 255 {
                    let rem = packet.len().saturating_sub(pos);
                    if rem >= 255 {
                        lacing.push(255u8);
                        page_payload.extend_from_slice(&packet[pos..pos + 255]);
                        pos += 255;
                    } else {
                        lacing.push(rem as u8);
                        page_payload.extend_from_slice(&packet[pos..pos + rem]);
                        pos += rem;
                        break;
                    }
                }
                let done = lacing.last().copied().unwrap_or(0) < 255;
                out.extend_from_slice(b"OggS");
                out.push(0); // version
                out.push(if first { 0 } else { 1 }); // continuation flag
                out.extend_from_slice(&granule.to_le_bytes());
                out.extend_from_slice(&1u32.to_le_bytes()); // serial
                out.extend_from_slice(&(*seq_start).to_le_bytes());
                *seq_start += 1;
                out.extend_from_slice(&0u32.to_le_bytes()); // crc placeholder
                out.push(lacing.len() as u8);
                out.extend_from_slice(&lacing);
                out.extend_from_slice(&page_payload);
                first = false;
                if done {
                    break;
                }
            }
            out
        }

        let mut seq = 0u32;
        let mut ogg = Vec::new();
        ogg.extend_from_slice(&make_ogg_pages(&head_pkt, 0, &mut seq));
        ogg.extend_from_slice(&make_ogg_pages(&comment_pkt, 0, &mut seq));
        ogg.extend_from_slice(&make_ogg_pages(b"audio-frame", 48_000 * 120, &mut seq));
        ogg
    }

    #[test]
    fn test_id3v22_pic_and_ogg_opus_multipage_embedded_picture() {
        // 1. ID3v2.2 `PIC` + `TT2` + `TP1` + `TAL`
        let fake_png = [
            0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 13, b'I', b'H', b'D', b'R',
            1, 2, 3, 4,
        ];
        let mut body = Vec::new();
        let push_v22 = |buf: &mut Vec<u8>, id: &[u8; 3], payload: &[u8]| {
            buf.extend_from_slice(id);
            let len = payload.len();
            buf.push(((len >> 16) & 0xFF) as u8);
            buf.push(((len >> 8) & 0xFF) as u8);
            buf.push((len & 0xFF) as u8);
            buf.extend_from_slice(payload);
        };
        let mut tt2 = vec![0u8];
        tt2.extend_from_slice(b"Retro Song");
        push_v22(&mut body, b"TT2", &tt2);
        let mut tp1 = vec![0u8];
        tp1.extend_from_slice(b"Classic Artist");
        push_v22(&mut body, b"TP1", &tp1);
        let mut pic = vec![0u8, b'P', b'N', b'G', 3u8, 0u8];
        pic.extend_from_slice(&fake_png);
        push_v22(&mut body, b"PIC", &pic);

        let mut mp3_v22 = Vec::new();
        mp3_v22.extend_from_slice(b"ID3");
        mp3_v22.extend_from_slice(&[2, 0, 0]);
        mp3_v22.extend_from_slice(&encode_synchsafe(body.len() as u32));
        mp3_v22.extend_from_slice(&body);
        let parsed_v22 = parse_mp3_bytes(&mp3_v22);
        assert_eq!(parsed_v22.title.as_deref(), Some("Retro Song"));
        assert_eq!(parsed_v22.artist.as_deref(), Some("Classic Artist"));
        assert_eq!(parsed_v22.embedded_artwork.as_deref(), Some(fake_png.as_slice()));

        // 2. Multi-page Ogg Opus with large base64 `METADATA_BLOCK_PICTURE` (> 70 KB spanning pages)
        let mut big_png = fake_png.to_vec();
        big_png.resize(70_000, 0xAB);
        let ogg_bytes = build_test_ogg_opus_with_picture(
            "Opus Night",
            "Synthwave Lab",
            "Neon Waves",
            &big_png,
        );
        let mut cur = std::io::Cursor::new(&ogg_bytes);
        let parsed_ogg = parse_ogg_reader(&mut cur, ogg_bytes.len() as u64, "opus");
        assert_eq!(parsed_ogg.codec, "Opus");
        assert_eq!(parsed_ogg.title.as_deref(), Some("Opus Night"));
        assert_eq!(parsed_ogg.artist.as_deref(), Some("Synthwave Lab"));
        assert_eq!(parsed_ogg.album.as_deref(), Some("Neon Waves"));
        assert_eq!(
            parsed_ogg.embedded_artwork.as_deref(),
            Some(big_png.as_slice())
        );
        assert!((parsed_ogg.duration_sec - 120.0).abs() < 0.5);
    }

    #[tokio::test]
    async fn test_stem_sidecar_cover_priority_and_album_sibling_inheritance() {
        let tmp_dir = std::env::temp_dir().join(format!(
            "amlight_art_inherit_test_{}_{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(7)
        ));
        let album_dir = tmp_dir.join("RealAlbum");
        let loose_dir = tmp_dir.join("Downloads");
        fs::create_dir_all(&album_dir).expect("create album dir");
        fs::create_dir_all(&loose_dir).expect("create loose dir");

        let mut png_a = vec![
            0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 13, b'I', b'H', b'D', b'R',
        ];
        png_a.extend_from_slice(b"STEM_IMAGE_AAAA");
        let mut webp_folder = b"RIFF\x24\x00\x00\x00WEBP".to_vec();
        webp_folder.extend_from_slice(b"FOLDER_WEBP_BBBB");
        let mut jpeg_emb = vec![0xFF, 0xD8, 0xFF, 0xE0, 0, 16];
        jpeg_emb.extend_from_slice(b"JFIF_EMBEDDED_CCCC");

        // Helper to build a minimal ID3v2.3 MP3 with title/artist/album and optional APIC
        let make_mp3 = |title: &str, artist: &str, album: Option<&str>, apic_img: Option<&[u8]>| {
            let mut frames = Vec::new();
            let mut t = vec![3u8];
            t.extend_from_slice(title.as_bytes());
            frames.extend_from_slice(&make_id3_frame_v23(b"TIT2", &t));
            let mut a = vec![3u8];
            a.extend_from_slice(artist.as_bytes());
            frames.extend_from_slice(&make_id3_frame_v23(b"TPE1", &a));
            if let Some(alb) = album {
                let mut al = vec![3u8];
                al.extend_from_slice(alb.as_bytes());
                frames.extend_from_slice(&make_id3_frame_v23(b"TALB", &al));
            }
            if let Some(img) = apic_img {
                let mut ap = vec![0u8];
                ap.extend_from_slice(b"image/jpeg\0");
                ap.push(3u8);
                ap.push(0u8);
                ap.extend_from_slice(img);
                frames.extend_from_slice(&make_id3_frame_v23(b"APIC", &ap));
            }
            let mut mp3 = Vec::new();
            mp3.extend_from_slice(b"ID3");
            mp3.extend_from_slice(&[3, 0, 0]);
            mp3.extend_from_slice(&encode_synchsafe(frames.len() as u32));
            mp3.extend_from_slice(&frames);
            mp3
        };

        // Album folder: track1 has embedded cover, track2 has NO embedded cover (must inherit!),
        // track3 has a track-stem `.webp` sidecar (must win over sibling & folder).
        let t1_path = album_dir.join("01 - Track One.mp3");
        let t2_path = album_dir.join("02 - Track Two.mp3");
        let t3_path = album_dir.join("03 - Track Three.mp3");
        fs::write(
            &t1_path,
            make_mp3("Track One", "Aimer", Some("Sun Dance"), Some(&jpeg_emb)),
        )
        .expect("write t1");
        fs::write(&t2_path, make_mp3("Track Two", "Aimer", Some("Sun Dance"), None))
            .expect("write t2");
        fs::write(
            &t3_path,
            make_mp3("Track Three", "Aimer", Some("Sun Dance"), None),
        )
        .expect("write t3");
        fs::write(album_dir.join("03 - Track Three.webp"), &webp_folder)
            .expect("write stem webp");

        // Loose Downloads folder: loose1 has stem `.png` cover, loose2 has NO album tag and NO cover.
        // loose2 MUST NOT inherit loose1's cover because folder "Downloads" is generic!
        let l1_path = loose_dir.join("Single A.mp3");
        let l2_path = loose_dir.join("Single B.mp3");
        fs::write(&l1_path, make_mp3("Single A", "Artist X", None, None)).expect("write l1");
        fs::write(loose_dir.join("Single A.png"), &png_a).expect("write l1 stem png");
        fs::write(&l2_path, make_mp3("Single B", "Artist Y", None, None)).expect("write l2");

        let src = LocalNasSource {
            id: make_source_id(LocalSourceKind::LocalFolder, &tmp_dir.to_string_lossy()),
            name: "CoverTest".to_string(),
            kind: LocalSourceKind::LocalFolder,
            path_or_url: tmp_dir.to_string_lossy().to_string(),
            username: String::new(),
            password: String::new(),
            enabled: true,
            recursive: true,
        };

        let bundle = scan_and_fetch_home(&[src], true).await.expect("scan");
        let find_art = |name: &str| {
            bundle
                .songs
                .iter()
                .find(|s| s.name == name)
                .and_then(|s| s.artwork_url.clone())
        };

        let a1 = find_art("Track One").expect("t1 embedded art");
        let a2 = find_art("Track Two").expect("t2 must inherit sibling art");
        let a3 = find_art("Track Three").expect("t3 stem sidecar art");
        let al1 = find_art("Single A").expect("loose1 stem png art");
        let al2 = find_art("Single B");

        assert!(a1.starts_with("local-art://emb-"));
        assert_eq!(a2, a1, "coverless track in same album must inherit sibling cover");
        assert!(a3.starts_with("local-art://stem-"), "stem .webp sidecar must work");
        assert_ne!(a3, a1, "stem sidecar must remain distinct from sibling cover");
        assert!(al1.starts_with("local-art://stem-"));
        assert!(
            al2.is_none(),
            "loose single in generic Downloads folder must NOT inherit unrelated cover"
        );

        let _ = fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn test_online_cover_scoring_url_upscaling_dedup_and_disk_cache() {
        // 1. iTunes URL upscaling
        assert_eq!(
            upscale_itunes_artwork_url(
                "http://is1-ssl.mzstatic.com/image/thumb/Music125/v4/aa/bb/100x100bb.jpg"
            ),
            "https://is1-ssl.mzstatic.com/image/thumb/Music125/v4/aa/bb/600x600bb.jpg"
        );
        assert_eq!(
            upscale_itunes_artwork_url(
                "https://is2-ssl.mzstatic.com/image/thumb/Music/60x60bb-85.png"
            ),
            "https://is2-ssl.mzstatic.com/image/thumb/Music/600x600bb.jpg"
        );

        // 2. Deduplication key collapses entire album into 1 key; generic folder uses track key
        let k_alb_1 = make_online_cover_lookup_key("晴天", "周杰伦", "叶惠美");
        let k_alb_2 = make_online_cover_lookup_key("以父之名", "周杰伦", "叶惠美");
        assert_eq!(k_alb_1, k_alb_2, "same album + artist must deduplicate to 1 key");
        assert!(k_alb_1.as_deref().unwrap().starts_with("alb:"));

        let k_loose_1 = make_online_cover_lookup_key("晴天 [FLAC]", "周杰伦", "Downloads");
        let k_loose_2 = make_online_cover_lookup_key("夜曲 [320kbps]", "周杰伦", "Downloads");
        assert_ne!(k_loose_1, k_loose_2);
        assert!(k_loose_1.as_deref().unwrap().starts_with("trk:"));

        // Non-music ASMR must be skipped
        assert!(make_online_cover_lookup_key("雨声助眠白噪音", "ASMR", "助眠").is_none());

        // 3. Strict candidate scoring: accept exact studio match, reject wrong artist/title/edition/placeholder
        let good_url = "https://is1-ssl.mzstatic.com/image/thumb/Music/600x600bb.jpg";
        let sc_exact = score_online_cover_candidate(
            "晴天 [FLAC]",
            "周杰伦",
            "叶惠美",
            269.0,
            "晴天",
            "周杰伦",
            "叶惠美",
            269.5,
            good_url,
        );
        assert!(sc_exact >= ONLINE_COVER_MATCH_THRESHOLD, "exact match score={sc_exact}");

        // Wrong artist MUST be strictly rejected (0.0) even with identical title!
        let sc_wrong_artist = score_online_cover_candidate(
            "晴天",
            "周杰伦",
            "叶惠美",
            269.0,
            "晴天",
            "翻唱达人",
            "翻唱合集",
            269.0,
            good_url,
        );
        assert_eq!(sc_wrong_artist, 0.0, "wrong artist must always be rejected");

        // Wrong title (different song, different album) MUST be rejected
        let sc_wrong_title = score_online_cover_candidate(
            "晴天",
            "周杰伦",
            "Downloads",
            269.0,
            "稻香",
            "周杰伦",
            "魔杰座",
            223.0,
            good_url,
        );
        assert_eq!(sc_wrong_title, 0.0, "unrelated song title must be rejected");

        // DJ Remix / Cover mismatch MUST be rejected
        let sc_remix = score_online_cover_candidate(
            "Blinding Lights",
            "The Weeknd",
            "Downloads",
            200.0,
            "Blinding Lights (DJ Remix Cover)",
            "The Weeknd",
            "Club Mixes",
            260.0,
            good_url,
        );
        assert_eq!(sc_remix, 0.0, "DJ remix/cover mismatch must be rejected");

        // Placeholder URL MUST be rejected
        let sc_placeholder = score_online_cover_candidate(
            "晴天",
            "周杰伦",
            "叶惠美",
            269.0,
            "晴天",
            "周杰伦",
            "叶惠美",
            269.0,
            "https://y.gtimg.cn/music/photo_new/T002R500x500M000000MkMni19ClKG.jpg",
        );
        assert_eq!(sc_placeholder, 0.0);

        // Album-level candidate scoring
        assert!(
            score_online_album_cover_candidate("After Hours", "The Weeknd", "After Hours", "The Weeknd", good_url)
                >= ONLINE_COVER_ALBUM_MATCH_THRESHOLD
        );
        assert_eq!(
            score_online_album_cover_candidate("After Hours", "The Weeknd", "After Hours", "Other Band", good_url),
            0.0
        );

        // 4. Persistent disk cache roundtrip + negative-hit TTL + bounded eviction
        let tmp_dir = std::env::temp_dir().join(format!(
            "amlight_cover_cache_test_{}_{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(8)
        ));
        let cache_path = tmp_dir.join("local_cover_cache.json");
        set_test_cover_cache_path_override(Some(cache_path.clone()));

        let now = 1_750_000_000u64;
        cover_cache_put_at("alb:afterhours|theweeknd".to_string(), Some(good_url.to_string()), "itunes", now);
        cover_cache_put_at("trk:rareunreleased|nobody".to_string(), None, "", now);
        assert!(cache_path.is_file(), "atomic disk save must create cache file");

        // Simulate restart by reloading from disk
        set_test_cover_cache_path_override(Some(cache_path.clone()));
        assert_eq!(
            cover_cache_get_at("alb:afterhours|theweeknd", now + 3600),
            CoverCacheLookup::Hit(good_url.to_string())
        );
        assert_eq!(
            cover_cache_get_at("trk:rareunreleased|nobody", now + 3600),
            CoverCacheLookup::NegativeFresh
        );
        // Past negative TTL (7 days + 1s) -> Miss so it can retry later
        assert_eq!(
            cover_cache_get_at(
                "trk:rareunreleased|nobody",
                now + LOCAL_COVER_NEGATIVE_TTL_SECS + 1
            ),
            CoverCacheLookup::Miss
        );

        // Bounded eviction drops negative hits & oldest entries cleanly
        let mut bounded = LocalCoverCacheFile {
            version: LOCAL_COVER_CACHE_VERSION,
            entries: HashMap::new(),
        };
        bounded.entries.insert(
            "neg_old".to_string(),
            LocalCoverCacheEntry {
                url: None,
                source: String::new(),
                updated_at: now,
                last_used_at: now,
            },
        );
        bounded.entries.insert(
            "pos_old".to_string(),
            LocalCoverCacheEntry {
                url: Some(good_url.to_string()),
                source: "itunes".to_string(),
                updated_at: now,
                last_used_at: now,
            },
        );
        bounded.entries.insert(
            "pos_new".to_string(),
            LocalCoverCacheEntry {
                url: Some(good_url.to_string()),
                source: "itunes".to_string(),
                updated_at: now + 100,
                last_used_at: now + 100,
            },
        );
        prune_cover_cache_entries(&mut bounded, now + 120, 2);
        assert_eq!(bounded.entries.len(), 2);
        assert!(!bounded.entries.contains_key("neg_old"));
        assert!(bounded.entries.contains_key("pos_old"));
        assert!(bounded.entries.contains_key("pos_new"));

        // 5. Batch matcher applies cached album cover to ALL album tracks with 0 network lookups
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("rt");
        let now_real = unix_now_secs();
        cover_cache_put_at(
            "alb:afterhours|theweeknd".to_string(),
            Some(good_url.to_string()),
            "itunes",
            now_real,
        );
        cover_cache_put_at(
            "trk:rareunreleased|nobody".to_string(),
            None,
            "",
            now_real,
        );
        let batch_tracks = vec![
            AgentTrackInput {
                id: "local:ah1".to_string(),
                name: "Blinding Lights".to_string(),
                artist_name: "The Weeknd".to_string(),
                album_name: "After Hours".to_string(),
                ..Default::default()
            },
            AgentTrackInput {
                id: "local:ah2".to_string(),
                name: "Save Your Tears".to_string(),
                artist_name: "The Weeknd".to_string(),
                album_name: "After Hours".to_string(),
                ..Default::default()
            },
            AgentTrackInput {
                id: "local:neg1".to_string(),
                name: "Rare Unreleased".to_string(),
                artist_name: "Nobody".to_string(),
                album_name: "Downloads".to_string(),
                ..Default::default()
            },
        ];
        // `max_lookups = 0` proves ZERO network calls happen while cached hits fan out to every sibling!
        let batch_matched = rt.block_on(match_online_covers_for_tracks(&batch_tracks, 0));
        assert_eq!(batch_matched.len(), 2);
        assert_eq!(batch_matched.get("local:ah1").map(String::as_str), Some(good_url));
        assert_eq!(batch_matched.get("local:ah2").map(String::as_str), Some(good_url));
        assert!(!batch_matched.contains_key("local:neg1"));

        // 6. `apply_matched_covers_to_bundle` patches songs, albums, artists, and shelves
        let mut bundle = LocalHomeBundle {
            songs: vec![AgentTrackInput {
                id: "local:abc".to_string(),
                name: "晴天".to_string(),
                artist_name: "周杰伦".to_string(),
                album_name: "叶惠美".to_string(),
                ..Default::default()
            }],
            albums: vec![LocalCard {
                id: "alb-1".to_string(),
                kind: "local-album".to_string(),
                title: "叶惠美".to_string(),
                ..Default::default()
            }],
            artists: vec![LocalCard {
                id: "art-1".to_string(),
                kind: "local-artist".to_string(),
                title: "周杰伦".to_string(),
                ..Default::default()
            }],
            shelves: vec![EditorialShelf {
                title: "最近添加".to_string(),
                subtitle: String::new(),
                kind: EditorialShelfKind::SquareShelf,
                items: vec![EditorialItem {
                    id: "alb-1".to_string(),
                    kind: "local-album".to_string(),
                    play_kind: "local-album".to_string(),
                    title: "叶惠美".to_string(),
                    ..Default::default()
                }],
            }],
            ..Default::default()
        };
        let mut matched = HashMap::new();
        matched.insert("local:abc".to_string(), good_url.to_string());
        let patched = apply_matched_covers_to_bundle(&mut bundle, &matched);
        assert_eq!(patched, 4);
        assert_eq!(bundle.songs[0].artwork_url.as_deref(), Some(good_url));
        assert_eq!(bundle.albums[0].artwork_url.as_deref(), Some(good_url));
        assert_eq!(bundle.artists[0].artwork_url.as_deref(), Some(good_url));
        assert_eq!(bundle.shelves[0].items[0].artwork_url, good_url);

        set_test_cover_cache_path_override(None);
        let _ = fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn test_dir_image_inventory_corrupt_fallback_and_multidisc_parent_cover() {
        let tmp_dir = std::env::temp_dir().join(format!(
            "amlight_dir_inv_test_{}_{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(9)
        ));
        let album_root = tmp_dir.join("MultiDiscAlbum");
        let cd1_dir = album_root.join("CD1");
        fs::create_dir_all(&cd1_dir).expect("create cd1 dir");

        let mut valid_png = vec![
            0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 13, b'I', b'H', b'D', b'R',
        ];
        valid_png.extend_from_slice(b"PARENT_VALID_PNG");
        let mut stem_png = vec![
            0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 13, b'I', b'H', b'D', b'R',
        ];
        stem_png.extend_from_slice(b"STEM_VALID_PNG!!");

        // Parent album dir has a corrupt `cover.jpg` AND a valid `folder.png` -> must fall through to `folder.png`
        fs::write(album_root.join("cover.jpg"), b"not actually a valid jpeg file header").expect("write bad cover");
        fs::write(album_root.join("folder.png"), &valid_png).expect("write valid folder.png");

        // CD1 has track A (no stem cover -> inherits parent `folder.png` via cached DirImageInventory)
        // and track B (corrupt `.jpg` + valid `.png` stem -> must fall through to valid `.png` stem)
        let track_a = cd1_dir.join("01 - Overture.wav");
        let track_b = cd1_dir.join("02 - Finale.wav");
        fs::write(&track_a, build_test_wav(44_100, 2, 16, 1)).expect("write track a");
        fs::write(&track_b, build_test_wav(44_100, 2, 16, 1)).expect("write track b");
        fs::write(cd1_dir.join("02 - Finale.jpg"), b"corrupt stem jpeg payload bytes").expect("write bad stem jpg");
        fs::write(cd1_dir.join("02 - Finale.png"), &stem_png).expect("write good stem png");

        let mut dir_cache: HashMap<String, DirImageInventory> = HashMap::new();
        let art_a = find_local_artwork_for_path(&track_a, None, &mut dir_cache)
            .expect("CD1 track A must resolve parent folder cover");
        let art_b = find_local_artwork_for_path(&track_b, None, &mut dir_cache)
            .expect("CD1 track B must fall through corrupt .jpg to valid .png stem");

        assert!(art_a.starts_with("local-art://dir-"));
        assert!(art_b.starts_with("local-art://stem-"));
        assert_ne!(art_a, art_b);
        // Both `CD1` and `MultiDiscAlbum` are now cached in `dir_cache` (exact 2 entries, zero extra read_dir!)
        assert_eq!(dir_cache.len(), 2);

        let _ = fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn test_id3_gbk_vs_latin1_and_compact_filename_parsing() {
        // 1. GBK-encoded Chinese in ID3v2 enc=0 decodes cleanly to UTF-8 ("周杰伦 - 晴天")
        let gbk_bytes: &[u8] = &[
            0xD6, 0xDC, 0xBD, 0xDC, 0xC2, 0xD7, b' ', b'-', b' ', 0xC7, 0xE7, 0xCC, 0xEC,
        ];
        assert_eq!(decode_id3_latin1_or_gbk(gbk_bytes), "周杰伦 - 晴天");
        // Western European ISO-8859-1 stays preserved without garbling
        let cafe_latin1 = [b'C', b'a', b'f', 0xE9];
        assert_eq!(decode_id3_latin1_or_gbk(&cafe_latin1), "Café");
        let bjork_latin1 = [b'B', b'j', 0xF6, b'r', b'k'];
        assert_eq!(decode_id3_latin1_or_gbk(&bjork_latin1), "Björk");

        // 2. Compact `Artist-Title` / `Artist_Title` splits cleanly without breaking hyphenated words
        let (tr1, ar1, ti1) = split_artist_title_from_stem("周杰伦-晴天");
        assert_eq!(tr1, None);
        assert_eq!(ar1.as_deref(), Some("周杰伦"));
        assert_eq!(ti1, "晴天");

        let (tr2, ar2, ti2) = split_artist_title_from_stem("03. 周杰伦_七里香");
        assert_eq!(tr2, Some(3));
        assert_eq!(ar2.as_deref(), Some("周杰伦"));
        assert_eq!(ti2, "七里香");

        // Hyphenated song titles / numeric dates / Hi-Res must NOT be split as artist-title
        let (_, ar3, ti3) = split_artist_title_from_stem("Anti-Hero");
        assert_eq!(ar3, None);
        assert_eq!(ti3, "Anti-Hero");

        let (_, ar4, ti4) = split_artist_title_from_stem("2024-01-01 Live");
        assert_eq!(ar4, None);
        assert!(ti4.contains("2024-01-01"));
    }

    #[test]
    fn test_single_image_folder_cover_fallback_and_generic_dir_rejection() {
        let tmp_dir = std::env::temp_dir().join(format!(
            "amlight_single_img_test_{}_{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(11)
        ));
        let album_dir = tmp_dir.join("叶惠美");
        let generic_dir = tmp_dir.join("Downloads");
        fs::create_dir_all(&album_dir).expect("create album dir");
        fs::create_dir_all(&generic_dir).expect("create generic dir");

        let mut valid_png = vec![
            0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 13, b'I', b'H', b'D', b'R',
        ];
        valid_png.extend_from_slice(b"SINGLE_IMG_PNG!!");

        // Non-generic album folder with a single custom-named image (`叶惠美.png`) -> accepted!
        let track_album = album_dir.join("01 - 晴天.wav");
        fs::write(&track_album, build_test_wav(44_100, 2, 16, 1)).expect("write album wav");
        fs::write(album_dir.join("叶惠美.png"), &valid_png).expect("write single cover");

        // Generic folder (`Downloads`) with an unrelated single image -> MUST be rejected!
        let track_dl = generic_dir.join("random_song.wav");
        fs::write(&track_dl, build_test_wav(44_100, 2, 16, 1)).expect("write dl wav");
        fs::write(generic_dir.join("screenshot.png"), &valid_png).expect("write screenshot");

        let mut dir_cache = HashMap::new();
        let art_album = find_local_artwork_for_path(&track_album, None, &mut dir_cache)
            .expect("single image in dedicated album dir must be adopted");
        assert!(art_album.starts_with("local-art://dir-"));

        let art_dl = find_local_artwork_for_path(&track_dl, None, &mut dir_cache);
        assert!(
            art_dl.is_none(),
            "single arbitrary image inside generic Downloads folder must not be adopted"
        );

        let _ = fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn test_online_cover_key_isolation_trad_simp_scoring_and_cache_clearing() {
        // 1. `album_from_tag == false` uses `trk:` key so unrelated songs in the same folder never collide
        let k1 = make_online_cover_lookup_key_ex("晴天", "周杰伦", "我的音乐", false).unwrap();
        let k2 = make_online_cover_lookup_key_ex("七里香", "周杰伦", "我的音乐", false).unwrap();
        assert!(k1.starts_with("trk:"));
        assert!(k2.starts_with("trk:"));
        assert_ne!(k1, k2);

        let k_tag = make_online_cover_lookup_key_ex("晴天", "周杰伦", "叶惠美", true).unwrap();
        assert!(k_tag.starts_with("alb:"));

        // 2. Trad/Simp scoring + unknown artist relaxed threshold (>= 0.74)
        let good_url = "https://p2.music.126.net/test_cover_600.jpg";
        let score_ts = score_online_cover_candidate(
            "晴天",
            "周杰倫",
            "葉惠美",
            269.0,
            "晴天",
            "周杰伦",
            "叶惠美",
            269.0,
            good_url,
        );
        assert!(
            score_ts >= ONLINE_COVER_MATCH_THRESHOLD,
            "Trad/Simp match must exceed threshold, got {score_ts}"
        );

        let score_no_artist = score_online_cover_candidate(
            "晴天",
            "未知艺人",
            "未知专辑",
            269.0,
            "晴天",
            "周杰伦",
            "叶惠美",
            269.0,
            good_url,
        );
        assert!(
            score_no_artist >= ONLINE_COVER_MATCH_NO_ARTIST_THRESHOLD,
            "exact title + exact duration with 未知艺人 must exceed 0.74 threshold, got {score_no_artist}"
        );

        // 3. Clearing negative cache vs clearing single track cache in isolated temp file
        let tmp_dir = std::env::temp_dir().join(format!(
            "amlight_cov_clear_test_{}_{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(13)
        ));
        fs::create_dir_all(&tmp_dir).expect("create tmp dir");
        let cache_path = tmp_dir.join("local_cover_cache.json");
        set_test_cover_cache_path_override(Some(cache_path.clone()));

        let mut file = LocalCoverCacheFile {
            version: LOCAL_COVER_CACHE_VERSION,
            entries: HashMap::new(),
        };
        let now = unix_now_secs();
        let key_pos = make_online_cover_lookup_key_ex("稻香", "周杰伦", "魔杰座", true).unwrap();
        let key_neg = make_online_cover_lookup_key_ex("测试未命中", "歌手甲", "专辑乙", true).unwrap();
        file.entries.insert(
            key_pos.clone(),
            LocalCoverCacheEntry {
                url: Some(good_url.to_string()),
                source: "netease".to_string(),
                updated_at: now,
                last_used_at: now,
            },
        );
        file.entries.insert(
            key_neg.clone(),
            LocalCoverCacheEntry {
                url: None,
                source: String::new(),
                updated_at: now,
                last_used_at: now,
            },
        );
        save_cover_cache_file_to_path(&cache_path, &file).expect("save cache");
        if let Ok(mut st) = LOCAL_COVER_CACHE.lock() {
            st.loaded_path = None;
            st.file = LocalCoverCacheFile::default();
        }

        let removed_neg = clear_negative_cover_cache();
        assert_eq!(removed_neg, 1);
        let reloaded = load_cover_cache_file_from_path(&cache_path);
        assert!(reloaded.entries.contains_key(&key_pos));
        assert!(!reloaded.entries.contains_key(&key_neg));

        clear_cover_cache_for_track("稻香", "周杰伦", "魔杰座", None);
        let reloaded2 = load_cover_cache_file_from_path(&cache_path);
        assert!(!reloaded2.entries.contains_key(&key_pos));

        set_test_cover_cache_path_override(None);
        let _ = fs::remove_dir_all(&tmp_dir);
    }
}
