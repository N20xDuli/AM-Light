use crate::am_agent::AgentTrackInput;
use crate::am_api::{
    cache_local_artwork_bytes, register_artwork_auth_header, EditorialItem, EditorialShelf,
    EditorialShelfKind,
};
use crate::backends::{LocalNasSource, LocalSourceKind, ResolvedAudioStream};
use crate::listen_together::md5_hex;
use crate::lyrics::register_local_track_path;
use base64::{engine::general_purpose, Engine as _};
use once_cell::sync::Lazy;
use percent_encoding::{percent_decode_str, utf8_percent_encode, NON_ALPHANUMERIC};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::RwLock;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use url::Url;

pub const LOCAL_AUDIO_EXTENSIONS: &[&str] = &[
    "mp3", "flac", "wav", "m4a", "aac", "alac", "mp4", "ogg", "opus", "wma", "m4b",
];

const SIDECAR_ARTWORK_NAMES: &[&str] = &[
    "cover.jpg",
    "cover.jpeg",
    "cover.png",
    "folder.jpg",
    "folder.jpeg",
    "folder.png",
    "front.jpg",
    "front.jpeg",
    "front.png",
    "album.jpg",
    "album.jpeg",
    "album.png",
];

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
}

static LOCAL_TRACK_PATHS: Lazy<RwLock<HashMap<String, PathBuf>>> =
    Lazy::new(|| RwLock::new(HashMap::new()));
static TRACK_RECORDS_BY_ID: Lazy<RwLock<HashMap<String, TrackRecord>>> =
    Lazy::new(|| RwLock::new(HashMap::new()));
static LAST_SNAPSHOT: Lazy<RwLock<Option<CachedSnapshot>>> = Lazy::new(|| RwLock::new(None));

fn is_test_sandbox() -> bool {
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

fn load_disk_index_from_path(path: &Path) -> DiskIndexFile {
    let Ok(text) = fs::read_to_string(path) else {
        return DiskIndexFile {
            version: 1,
            entries: HashMap::new(),
        };
    };
    match serde_json::from_str::<DiskIndexFile>(&text) {
        Ok(idx) if idx.version == 1 => idx,
        _ => DiskIndexFile {
            version: 1,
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

    // Split `Artist - Title` (or `Artist – Title`)
    for sep in [" - ", " – ", " — "] {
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

    let title = if work.is_empty() {
        trimmed.to_string()
    } else {
        work.to_string()
    };
    (track_no, None, title)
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
        // ISO-8859-1 (Latin-1)
        0 => {
            let slice = bytes.split(|&b| b == 0).next().unwrap_or(bytes);
            slice.iter().map(|&b| b as char).collect()
        }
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

/// Parses an ID3v2.3 or ID3v2.4 tag starting at byte 0 of `data`.
/// Returns total ID3v2 tag byte length (including 10-byte header) if valid.
fn parse_id3v2_bytes(data: &[u8], meta: &mut ParsedAudioMeta) -> Option<usize> {
    if data.len() < 10 || &data[0..3] != b"ID3" {
        return None;
    }
    let ver_major = data[3];
    if ver_major != 3 && ver_major != 4 {
        let tag_size = decode_synchsafe_u32([data[6], data[7], data[8], data[9]]) as usize;
        return Some(10 + tag_size);
    }
    let flags = data[5];
    let tag_unsync = (flags & 0x80) != 0;
    let has_ext_header = (flags & 0x40) != 0;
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

    let mut has_front_cover = false;
    let mut fallback_artist: Option<String> = None;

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
                        match found {
                            Some(off) => off,
                            None => continue,
                        }
                    }
                    _ => match desc_slice.iter().position(|&b| b == 0) {
                        Some(off) => off + 1,
                        None => continue,
                    },
                };
                if img_offset >= desc_slice.len() {
                    continue;
                }
                let img = &desc_slice[img_offset..];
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
        let kv = String::from_utf8_lossy(&block[pos..pos + len]);
        pos += len;
        if let Some((k, v)) = kv.split_once('=') {
            let key = k.trim().to_ascii_uppercase();
            match key.as_str() {
                "TITLE" => {
                    if let Some(s) = clean_tag_string(v) {
                        meta.title = Some(s);
                    }
                }
                "ARTIST" => {
                    if let Some(s) = clean_tag_string(v) {
                        meta.artist = Some(s);
                    }
                }
                "ALBUMARTIST" | "ALBUM ARTIST" => {
                    if let Some(s) = clean_tag_string(v) {
                        album_artist = Some(s);
                    }
                }
                "ALBUM" => {
                    if let Some(s) = clean_tag_string(v) {
                        meta.album = Some(s);
                    }
                }
                "TRACKNUMBER" | "TRACK" => {
                    if let Some(n) = parse_track_number_str(v) {
                        meta.track_number = Some(n);
                    }
                }
                "DATE" | "YEAR" => {
                    if meta.year.is_none() {
                        meta.year = parse_year_str(v);
                    }
                }
                _ => {}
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
            // VORBIS_COMMENT
            4 if block_len <= 2 * 1024 * 1024 => {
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
                            && (type_ind == 13 || type_ind == 14 || looks_like_image_bytes(payload))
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
            b"id3 " | b"ID3 " if csize >= 10 && csize <= MAX_TAG_READ_BYTES as u64 => {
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

// --- Lightweight Ogg (Vorbis / Opus) Reader ---

fn parse_ogg_reader<R: Read + Seek>(reader: &mut R, file_size: u64, ext: &str) -> ParsedAudioMeta {
    let mut meta = ParsedAudioMeta {
        codec: if ext == "opus" {
            "Opus".to_string()
        } else {
            "Vorbis".to_string()
        },
        ..Default::default()
    };

    let mut head = vec![0u8; (file_size as usize).min(65_536)];
    if reader.read(&mut head).unwrap_or(0) < 32 || &head[0..4] != b"OggS" {
        return meta;
    }

    // Parse Vorbis/Opus identification & comment headers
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

    if let Some(pos) = head.windows(7).position(|w| w == b"\x03vorbis") {
        parse_vorbis_comment_block(&head[pos + 7..], &mut meta);
    } else if let Some(pos) = head.windows(8).position(|w| w == b"OpusTags") {
        parse_vorbis_comment_block(&head[pos + 8..], &mut meta);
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
            b"ID3 " | b"id3 " if csize >= 10 && csize <= MAX_TAG_READ_BYTES as u64 => {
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

    let artwork_url = if let Some(ref img_bytes) = parsed.embedded_artwork {
        let art_key = format!("emb-{}", &md5_hex(img_bytes)[..20]);
        cache_local_artwork_bytes(&art_key, img_bytes)
    } else if let Some(parent_dir) = path.parent() {
        let mut sidecar_cache = HashMap::new();
        find_and_cache_sidecar_artwork(parent_dir, &mut sidecar_cache)
    } else {
        None
    };

    LocalAudioMeta {
        title,
        artist,
        album,
        duration_sec: parsed.duration_sec,
        artwork_url,
        audio_traits: parsed.audio_traits,
    }
}

fn find_and_cache_sidecar_artwork(
    folder: &Path,
    cache: &mut HashMap<String, Option<String>>,
) -> Option<String> {
    let key = canonical_path_key(folder);
    if let Some(cached) = cache.get(&key) {
        return cached.clone();
    }
    let mut found: Option<String> = None;
    for &name in SIDECAR_ARTWORK_NAMES {
        let candidate = folder.join(name);
        if let Ok(meta) = fs::metadata(&candidate) {
            if meta.is_file() && meta.len() >= 16 && meta.len() <= MAX_EMBEDDED_ART_BYTES as u64 {
                if let Ok(bytes) = fs::read(&candidate) {
                    if looks_like_image_bytes(&bytes) {
                        let art_key = format!(
                            "dir-{}",
                            &md5_hex(format!("{key}|{name}|{}", meta.len()).as_bytes())[..20]
                        );
                        if let Some(url) = cache_local_artwork_bytes(&art_key, &bytes) {
                            found = Some(url);
                            break;
                        }
                    }
                }
            }
        }
    }
    cache.insert(key, found.clone());
    found
}

fn build_local_track_record(
    path: &Path,
    source_id: &str,
    source_kind: LocalSourceKind,
    disk_index: Option<&mut DiskIndexFile>,
    sidecar_cache: &mut HashMap<String, Option<String>>,
    index_dirty: &mut bool,
) -> Option<TrackRecord> {
    let meta_fs = fs::metadata(path).ok()?;
    if !meta_fs.is_file() {
        return None;
    }
    let ext = path_ext_lower(path);
    if !is_audio_extension(&ext) {
        return None;
    }

    let file_size = meta_fs.len();
    let mtime_secs = mtime_secs_from_meta(&meta_fs);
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

    // Try incremental disk cache first
    let cached_hit = disk_index
        .as_deref()
        .and_then(|idx| idx.entries.get(&canon_key))
        .filter(|e| e.file_size == file_size && e.mtime_secs == mtime_secs)
        .cloned();

    let entry = if let Some(mut hit) = cached_hit {
        if hit.artwork_url.is_none() {
            hit.artwork_url = find_and_cache_sidecar_artwork(parent_dir, sidecar_cache);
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

        let artwork_url = if let Some(ref img_bytes) = parsed.embedded_artwork {
            let art_key = format!("emb-{}", &md5_hex(img_bytes)[..20]);
            cache_local_artwork_bytes(&art_key, img_bytes)
        } else {
            find_and_cache_sidecar_artwork(parent_dir, sidecar_cache)
        };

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
        };
        if let Some(idx) = disk_index {
            idx.entries.insert(canon_key, new_entry.clone());
            *index_dirty = true;
        }
        new_entry
    };

    register_local_path_and_lyrics(&track_id, path);

    let track = AgentTrackInput {
        id: track_id,
        catalog_id: None,
        kind: Some("local-song".to_string()),
        name: entry.title,
        artist_name: entry.artist,
        album_name: entry.album,
        duration_sec: entry.duration_sec,
        artwork_url: entry.artwork_url,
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
        local_path: Some(path.to_path_buf()),
        webdav_url: None,
    };
    store_track_record(&rec);
    Some(rec)
}

pub fn tracks_from_local_file_paths(paths: &[PathBuf]) -> Vec<AgentTrackInput> {
    let mut sidecar_cache: HashMap<String, Option<String>> = HashMap::new();
    let mut dummy_dirty = false;
    let mut out = Vec::with_capacity(paths.len());
    for p in paths {
        if let Some(rec) = build_local_track_record(
            p,
            "direct-files",
            LocalSourceKind::LocalFolder,
            None,
            &mut sidecar_cache,
            &mut dummy_dirty,
        ) {
            out.push(rec.track);
        }
    }
    out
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
) -> Option<PlaylistRecord> {
    let text = fs::read_to_string(m3u_path).ok()?;
    let base_dir = m3u_path.parent().unwrap_or_else(|| Path::new(""));
    let mut tracks = Vec::new();
    let mut sidecar_cache = HashMap::new();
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
        } else if candidate.is_file() {
            if let Some(rec) = build_local_track_record(
                &candidate,
                source_id,
                source_kind,
                None,
                &mut sidecar_cache,
                &mut dummy_dirty,
            ) {
                tracks.push(rec.track);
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

fn scan_local_and_smb_sources_blocking(
    sources: Vec<LocalNasSource>,
) -> (Vec<TrackRecord>, Vec<PlaylistRecord>, Vec<String>) {
    let index_path = local_disk_index_path();
    let mut disk_index = index_path
        .as_deref()
        .map(load_disk_index_from_path)
        .unwrap_or(DiskIndexFile {
            version: 1,
            entries: HashMap::new(),
        });
    let mut index_dirty = false;
    let mut sidecar_cache: HashMap<String, Option<String>> = HashMap::new();
    let mut records: Vec<TrackRecord> = Vec::new();
    let mut m3u_files: Vec<(PathBuf, String, LocalSourceKind)> = Vec::new();
    let mut warnings: Vec<String> = Vec::new();
    let mut seen_files: HashSet<String> = HashSet::new();

    for src in sources {
        let root = normalize_local_or_smb_path(&src.path_or_url);
        if !root.exists() {
            warnings.push(format!("{} 无法访问", source_display_name(&src)));
            continue;
        }
        if root.is_file() {
            if let Some(rec) = build_local_track_record(
                &root,
                &src.id,
                src.kind,
                Some(&mut disk_index),
                &mut sidecar_cache,
                &mut index_dirty,
            ) {
                records.push(rec);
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
            let mut entries: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
            entries.sort();

            for entry_path in entries {
                if count_for_src >= MAX_LOCAL_FILES_PER_SOURCE {
                    break;
                }
                let Ok(meta) = fs::metadata(&entry_path) else {
                    continue;
                };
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
                    &src.id,
                    src.kind,
                    Some(&mut disk_index),
                    &mut sidecar_cache,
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
    for (m3u_path, sid, skind) in m3u_files {
        if let Some(pl) = parse_m3u_playlist(&m3u_path, &sid, skind, &path_to_track) {
            playlists.push(pl);
        }
    }

    if index_dirty {
        if let Some(ref idx_path) = index_path {
            let _ = save_disk_index_to_path(idx_path, &disk_index);
        }
    }

    (records, playlists, warnings)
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
    local_playlists: Vec<PlaylistRecord>,
    subsonic_per_source: Vec<(String, SubsonicSourceData)>,
    warnings: Vec<String>,
) -> CachedSnapshot {
    let enabled_sources: Vec<&LocalNasSource> = sources.iter().filter(|s| s.enabled).collect();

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
        if local_sources.is_empty() {
            (Vec::new(), Vec::new(), Vec::new())
        } else {
            scan_local_and_smb_sources_blocking(local_sources)
        }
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

    let (mut all_recs, local_playlists, mut warnings) =
        local_join.map_err(|e| format!("本地扫描任务异常: {e}"))?;
    all_recs.append(&mut webdav_recs);
    warnings.append(&mut webdav_warns);
    warnings.append(&mut sub_warns);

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
            version: 1,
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
}
