//! Custom Audio Source (`自定义音源`) registry, online/local `.js` import, and playback integration.
//!
//! Supports community LX Music (`洛雪音源`), MusicFree plugins, and simple AM-Light JS scripts
//! executed inside an isolated QuickJS sandbox (`js_runtime`), plus a concurrent streaming Track
//! Download Manager (`downloader`).

pub mod downloader;
pub mod js_runtime;

use crate::am_agent::AgentTrackInput;
use crate::backends::ResolvedAudioStream;
use crate::plugins::secret_store::atomic_write_bytes;
use once_cell::sync::Lazy;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

/// Maximum permitted `.js` custom source script size (`2 MiB`).
pub const MAX_CUSTOM_SOURCE_SCRIPT_BYTES: usize = 2 * 1024 * 1024;
/// Track ID prefix used for tracks discovered or tagged by a custom audio source.
pub const CUSTOM_TRACK_ID_PREFIX: &str = "cs:";

/// Detected script API family for an imported `.js` custom audio source.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum CustomSourceFormat {
    #[default]
    LxMusic,
    MusicFree,
    SimpleJs,
}

impl CustomSourceFormat {
    #[inline]
    pub const fn badge_label(self) -> &'static str {
        match self {
            Self::LxMusic => "LX",
            Self::MusicFree => "MusicFree",
            Self::SimpleJs => "JS",
        }
    }

    #[inline]
    pub const fn full_label(self) -> &'static str {
        match self {
            Self::LxMusic => "洛雪音源 (LX)",
            Self::MusicFree => "MusicFree 插件",
            Self::SimpleJs => "AM-Light JS 音源",
        }
    }
}

/// Validated metadata extracted by executing a custom source script's initialization inside QuickJS.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CustomSourceMeta {
    pub name: String,
    pub description: String,
    pub version: String,
    pub author: String,
    pub homepage: String,
    pub format: CustomSourceFormat,
    pub supported_platforms: Vec<String>,
    pub supported_qualities: Vec<String>,
    pub has_search: bool,
    pub has_media_source: bool,
    pub has_lyric: bool,
}

/// Persisted registry entry for one imported `.js` custom audio source.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CustomSourceRecord {
    pub id: String,
    pub meta: CustomSourceMeta,
    pub enabled: bool,
    pub source_url: Option<String>,
    pub local_origin_name: Option<String>,
    pub script_file: String,
    pub imported_at_unix: u64,
    pub updated_at_unix: u64,
}

/// Persisted registry stored at `<custom_sources_dir>/registry.json`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CustomSourceRegistry {
    pub active_source_id: Option<String>,
    pub sources: Vec<CustomSourceRecord>,
}

impl CustomSourceRegistry {
    pub fn active_source(&self) -> Option<&CustomSourceRecord> {
        if let Some(ref active_id) = self.active_source_id {
            if let Some(found) = self
                .sources
                .iter()
                .find(|s| s.id == *active_id && s.enabled)
            {
                return Some(found);
            }
        }
        self.sources.iter().find(|s| s.enabled)
    }

    pub fn enabled_count(&self) -> usize {
        self.sources.iter().filter(|s| s.enabled).count()
    }
}

/// Track returned by a custom audio source (retaining `raw_json` for faithful plugin round-trips).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CustomSourceTrack {
    pub id: String,
    pub platform: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub duration_sec: f64,
    pub artwork_url: Option<String>,
    pub qualities: Vec<String>,
    pub raw_json: String,
}

/// Playable / downloadable audio stream resolved by a custom audio source script.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ResolvedCustomAudio {
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub quality: String,
    pub format_hint: String,
}

/// Selectable preferred audio quality for Custom Audio Sources.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum CustomSourceQuality {
    K128,
    #[default]
    K320,
    Flac,
    Flac24Bit,
}

impl CustomSourceQuality {
    pub const ALL: [Self; 4] = [Self::K128, Self::K320, Self::Flac, Self::Flac24Bit];

    #[inline]
    pub const fn api_str(self) -> &'static str {
        match self {
            Self::K128 => "128k",
            Self::K320 => "320k",
            Self::Flac => "flac",
            Self::Flac24Bit => "flac24bit",
        }
    }

    #[inline]
    pub const fn label(self) -> &'static str {
        match self {
            Self::K128 => "标准 128k",
            Self::K320 => "极高 320k",
            Self::Flac => "无损 FLAC",
            Self::Flac24Bit => "Hi-Res 24bit",
        }
    }

    #[inline]
    pub const fn nominal_kbps(self) -> u32 {
        match self {
            Self::K128 => 128,
            Self::K320 => 320,
            Self::Flac => 960,
            Self::Flac24Bit => 1920,
        }
    }
}

/// Script-native data of the tracks shown so far; many scripts cannot resolve a song from its id
/// alone. Ordered by last use, so that queued songs outlast later searches.
#[derive(Default)]
struct TrackCache {
    tracks: HashMap<String, (u64, CustomSourceTrack)>,
    clock: u64,
}

impl TrackCache {
    const CAPACITY: usize = 2048;

    fn insert(&mut self, id: &str, track: CustomSourceTrack) {
        self.clock += 1;
        self.tracks.insert(id.to_string(), (self.clock, track));
        if self.tracks.len() > Self::CAPACITY {
            let mut used: Vec<u64> = self.tracks.values().map(|(at, _)| *at).collect();
            let oldest = *used.select_nth_unstable(Self::CAPACITY / 4).1;
            self.tracks.retain(|_, (at, _)| *at > oldest);
        }
    }

    fn get(&mut self, id: &str) -> Option<CustomSourceTrack> {
        self.clock += 1;
        let (at, track) = self.tracks.get_mut(id)?;
        *at = self.clock;
        Some(track.clone())
    }
}

static CUSTOM_TRACK_CACHE: Lazy<Mutex<TrackCache>> = Lazy::new(Default::default);

fn now_unix_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn registry_path() -> PathBuf {
    crate::paths::custom_sources_dir().join("registry.json")
}

fn script_path_for(script_file: &str) -> PathBuf {
    crate::paths::custom_sources_dir().join(script_file)
}

fn generate_source_id(name: &str, origin: &str) -> String {
    let seed = format!("{}|{}|{}", name, origin, now_unix_secs());
    let h = crate::listen_together::md5_hex(seed.as_bytes());
    format!("src_{}", &h[..12])
}

/// Loads the persisted custom sources registry (returns empty registry if not yet created).
pub fn load_registry() -> CustomSourceRegistry {
    let path = registry_path();
    let Ok(text) = fs::read_to_string(&path) else {
        return CustomSourceRegistry::default();
    };
    serde_json::from_str(&text).unwrap_or_default()
}

/// Saves the custom sources registry atomically inside `<custom_sources_dir>`.
pub fn save_registry(reg: &CustomSourceRegistry) -> Result<(), String> {
    let json = serde_json::to_string_pretty(reg)
        .map_err(|e| format!("序列化自定义音源注册表失败: {e}"))?;
    atomic_write_bytes(&registry_path(), json.as_bytes())
        .map_err(|e| format!("保存自定义音源注册表失败: {e}"))
}

/// Applies `edit` to the registry as it is on disk and saves it. Imports finish on background
/// threads while the settings page edits the same file, so the passes take turns.
///
/// A registry that cannot be read is not replaced; one that cannot be parsed is set aside first.
fn edit_registry<T>(
    edit: impl FnOnce(&mut CustomSourceRegistry) -> Result<T, String>,
) -> Result<(CustomSourceRegistry, T), String> {
    static LOCK: Mutex<()> = Mutex::new(());
    let _guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let path = registry_path();
    let mut reg = match fs::read(&path) {
        Ok(bytes) => match serde_json::from_slice(&bytes) {
            Ok(reg) => reg,
            Err(e) => {
                crate::logger::warn("custom-source", &format!("registry.json is damaged: {e}"));
                let _ = fs::rename(&path, path.with_extension("damaged.json"));
                CustomSourceRegistry::default()
            }
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => CustomSourceRegistry::default(),
        Err(e) => return Err(format!("读取自定义音源注册表失败: {e}")),
    };
    let out = edit(&mut reg)?;
    save_registry(&reg)?;
    Ok((reg, out))
}

/// Reads the `.js` script source code for a registered custom source.
pub fn read_source_script(record: &CustomSourceRecord) -> Result<String, String> {
    let path = script_path_for(&record.script_file);
    fs::read_to_string(&path).map_err(|e| format!("读取音源脚本失败 ({}): {e}", record.meta.name))
}

fn persist_validated_source(
    script_code: &str,
    meta: CustomSourceMeta,
    source_url: Option<String>,
    local_origin_name: Option<String>,
    existing_id: Option<&str>,
) -> Result<CustomSourceRecord, String> {
    let write_script = |script_file: &str| {
        atomic_write_bytes(&script_path_for(script_file), script_code.as_bytes())
            .map_err(|e| format!("保存音源脚本失败: {e}"))
    };
    let now = now_unix_secs();
    edit_registry(|reg| {
        // Reuse existing record if refreshing by ID or re-importing the exact same URL
        let target_idx = match existing_id {
            // Deleted while its update was downloading: stays deleted.
            Some(eid) => Some(
                reg.sources
                    .iter()
                    .position(|s| s.id == eid)
                    .ok_or_else(|| "未找到对应的自定义音源".to_string())?,
            ),
            None => source_url.as_ref().and_then(|u| {
                reg.sources
                    .iter()
                    .position(|s| s.source_url.as_deref() == Some(u.as_str()))
            }),
        };

        let record = if let Some(idx) = target_idx {
            let rec = &mut reg.sources[idx];
            write_script(&rec.script_file)?;
            rec.meta = meta;
            rec.updated_at_unix = now;
            if source_url.is_some() {
                rec.source_url = source_url;
            }
            if local_origin_name.is_some() {
                rec.local_origin_name = local_origin_name;
            }
            rec.clone()
        } else {
            let origin_tag = source_url
                .as_deref()
                .or(local_origin_name.as_deref())
                .unwrap_or("local");
            let id = generate_source_id(&meta.name, origin_tag);
            let script_file = format!("{id}.js");
            write_script(&script_file)?;
            let rec = CustomSourceRecord {
                id: id.clone(),
                meta,
                enabled: true,
                source_url,
                local_origin_name,
                script_file,
                imported_at_unix: now,
                updated_at_unix: now,
            };
            if reg.active_source_id.is_none() {
                reg.active_source_id = Some(id);
            }
            reg.sources.push(rec.clone());
            rec
        };
        Ok(record)
    })
    .map(|(_, record)| record)
}

/// Downloads a `.js` custom source script from an `http://` or `https://` URL (capped at 2 MiB),
/// validates it inside QuickJS, persists it locally, and stores `source_url` for one-click refresh.
pub async fn import_from_url(url: &str) -> Result<CustomSourceRecord, String> {
    let parsed = js_runtime::validate_http_url(url)?;
    let normalized_url = parsed.to_string();
    let is_loopback = parsed
        .host_str()
        .is_some_and(|h| h.eq_ignore_ascii_case("localhost") || h == "127.0.0.1" || h == "[::1]");
    let client = if is_loopback {
        crate::http_client::local_cdp()
    } else {
        crate::http_client::browser_api()
    };

    let mut resp = client
        .get(parsed)
        .timeout(Duration::from_secs(15))
        .send()
        .await
        .map_err(|e| format!("拉取在线音源脚本失败: {}", e.without_url()))?;
    if !resp.status().is_success() {
        return Err(format!("在线音源下载失败：HTTP {}", resp.status().as_u16()));
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = resp
        .chunk()
        .await
        .map_err(|e| format!("读取在线音源脚本失败: {e}"))?
    {
        if bytes.len().saturating_add(chunk.len()) > MAX_CUSTOM_SOURCE_SCRIPT_BYTES {
            return Err("音源脚本体积超过 2 MiB 上限，已拒绝导入".to_string());
        }
        bytes.extend_from_slice(&chunk);
    }
    let script_code =
        String::from_utf8(bytes).map_err(|_| "在线音源脚本不是有效的 UTF-8 文本".to_string())?;
    let script_clone = script_code.clone();
    let meta = tokio::task::spawn_blocking(move || js_runtime::inspect_and_validate_script(&script_clone))
        .await
        .map_err(|e| format!("验证脚本线程失败: {e}"))??;

    persist_validated_source(&script_code, meta, Some(normalized_url), None, None)
}

/// Refreshes an online-imported custom audio source from its saved `source_url`.
pub async fn refresh_online_source(source_id: &str) -> Result<CustomSourceRecord, String> {
    let reg = load_registry();
    let existing = reg
        .sources
        .iter()
        .find(|s| s.id == source_id)
        .ok_or_else(|| "未找到对应的自定义音源".to_string())?;
    let url = existing
        .source_url
        .clone()
        .ok_or_else(|| "该音源为本地导入，不支持在线更新".to_string())?;

    let parsed = js_runtime::validate_http_url(&url)?;
    let is_loopback = parsed
        .host_str()
        .is_some_and(|h| h.eq_ignore_ascii_case("localhost") || h == "127.0.0.1" || h == "[::1]");
    let client = if is_loopback {
        crate::http_client::local_cdp()
    } else {
        crate::http_client::browser_api()
    };
    let mut resp = client
        .get(parsed)
        .timeout(Duration::from_secs(15))
        .send()
        .await
        .map_err(|e| format!("更新在线音源失败: {}", e.without_url()))?;
    if !resp.status().is_success() {
        return Err(format!("更新在线音源失败：HTTP {}", resp.status().as_u16()));
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = resp
        .chunk()
        .await
        .map_err(|e| format!("读取在线音源失败: {e}"))?
    {
        if bytes.len().saturating_add(chunk.len()) > MAX_CUSTOM_SOURCE_SCRIPT_BYTES {
            return Err("音源脚本体积超过 2 MiB 上限".to_string());
        }
        bytes.extend_from_slice(&chunk);
    }
    let script_code =
        String::from_utf8(bytes).map_err(|_| "在线音源脚本不是有效的 UTF-8 文本".to_string())?;
    let script_clone = script_code.clone();
    let meta = tokio::task::spawn_blocking(move || js_runtime::inspect_and_validate_script(&script_clone))
        .await
        .map_err(|e| format!("验证脚本线程失败: {e}"))??;

    persist_validated_source(&script_code, meta, Some(url), None, Some(source_id))
}

/// Imports a local `.js` custom audio source file (capped at 2 MiB), validates it in QuickJS,
/// and copies it into AM-Light's managed custom sources directory.
pub fn import_from_local_file(path: &Path) -> Result<CustomSourceRecord, String> {
    let meta_fs = fs::metadata(path).map_err(|e| format!("无法访问本地音源文件: {e}"))?;
    if !meta_fs.is_file() {
        return Err("所选路径不是有效文件".to_string());
    }
    if meta_fs.len() as usize > MAX_CUSTOM_SOURCE_SCRIPT_BYTES {
        return Err("本地音源脚本体积超过 2 MiB 上限，已拒绝导入".to_string());
    }
    let script_code =
        fs::read_to_string(path).map_err(|e| format!("读取本地 .js 脚本失败: {e}"))?;
    let mut meta = js_runtime::inspect_and_validate_script(&script_code)?;
    let origin_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .map(|s| s.to_string());
    if meta.name.starts_with("未命名") {
        if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
            let trimmed = stem.trim();
            if !trimmed.is_empty() {
                meta.name = trimmed.to_string();
            }
        }
    }
    persist_validated_source(&script_code, meta, None, origin_name, None)
}

/// Toggles whether a custom audio source is enabled.
pub fn set_source_enabled(source_id: &str, enabled: bool) -> Result<CustomSourceRegistry, String> {
    edit_registry(|reg| {
        let Some(item) = reg.sources.iter_mut().find(|s| s.id == source_id) else {
            return Err("未找到对应的自定义音源".to_string());
        };
        item.enabled = enabled;
        if !enabled && reg.active_source_id.as_deref() == Some(source_id) {
            reg.active_source_id = reg
                .sources
                .iter()
                .find(|s| s.enabled)
                .map(|s| s.id.clone());
        } else if enabled && reg.active_source_id.is_none() {
            reg.active_source_id = Some(source_id.to_string());
        }
        Ok(())
    })
    .map(|(reg, ())| reg)
}

/// Sets the currently active custom audio source (automatically enabling it if disabled).
pub fn set_active_source(source_id: &str) -> Result<CustomSourceRegistry, String> {
    edit_registry(|reg| {
        let Some(item) = reg.sources.iter_mut().find(|s| s.id == source_id) else {
            return Err("未找到对应的自定义音源".to_string());
        };
        item.enabled = true;
        reg.active_source_id = Some(source_id.to_string());
        Ok(())
    })
    .map(|(reg, ())| reg)
}

/// Removes a custom audio source from the registry and deletes its managed `.js` script file.
pub fn delete_source(source_id: &str) -> Result<CustomSourceRegistry, String> {
    let (reg, script_file) = edit_registry(|reg| {
        let Some(pos) = reg.sources.iter().position(|s| s.id == source_id) else {
            return Err("未找到对应的自定义音源".to_string());
        };
        let removed = reg.sources.remove(pos);
        if reg.active_source_id.as_deref() == Some(source_id) {
            reg.active_source_id = reg
                .sources
                .iter()
                .find(|s| s.enabled)
                .map(|s| s.id.clone());
        }
        Ok(removed.script_file)
    })?;
    let _ = fs::remove_file(script_path_for(&script_file));
    Ok(reg)
}

// ============================================================================
// Track ID Encoding, Search & Stream / Lyric Resolution
// ============================================================================

/// Builds a deterministic AM-Light track ID for a custom source track: `cs:<source_id>:<platform>:<raw_id>`.
pub fn encode_custom_track_id(source_id: &str, platform: &str, raw_id: &str) -> String {
    let plat = if platform.trim().is_empty() {
        "custom"
    } else {
        platform.trim()
    };
    format!("{CUSTOM_TRACK_ID_PREFIX}{source_id}:{plat}:{raw_id}")
}

/// Parses `cs:<source_id>:<platform>:<raw_id>` into `(source_id, platform, raw_id)`.
pub fn parse_custom_track_id(track_id: &str) -> Option<(&str, &str, &str)> {
    let rest = track_id.strip_prefix(CUSTOM_TRACK_ID_PREFIX)?;
    let mut parts = rest.splitn(3, ':');
    let src_id = parts.next()?;
    let plat = parts.next()?;
    let raw_id = parts.next()?;
    if src_id.is_empty() || raw_id.is_empty() {
        return None;
    }
    Some((src_id, plat, raw_id))
}

fn cache_custom_track(full_id: &str, track: CustomSourceTrack) {
    CUSTOM_TRACK_CACHE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(full_id, track);
}

fn custom_track_to_agent_input(source: &CustomSourceRecord, tr: CustomSourceTrack) -> AgentTrackInput {
    let full_id = encode_custom_track_id(&source.id, &tr.platform, &tr.id);
    let mut traits = vec![format!("cs-fmt:{}", source.meta.format.badge_label())];
    if tr
        .qualities
        .iter()
        .any(|q| q.to_ascii_lowercase().contains("flac") || q.to_ascii_lowercase().contains("hires"))
        || source
            .meta
            .supported_qualities
            .iter()
            .any(|q| q.to_ascii_lowercase().contains("flac"))
    {
        traits.push("lossless".to_string());
    }
    let input = AgentTrackInput {
        id: full_id.clone(),
        catalog_id: Some(full_id.clone()),
        kind: Some("cs-song".to_string()),
        name: tr.title.clone(),
        artist_name: tr.artist.clone(),
        album_name: tr.album.clone(),
        duration_sec: tr.duration_sec,
        artwork_url: tr.artwork_url.clone(),
        audio_traits: traits,
    };
    cache_custom_track(&full_id, tr);
    input
}

/// Searches tracks via the active custom audio source.
/// - For MusicFree / Simple JS sources with `search()`: calls the script's `search(query, page)` directly.
/// - For URL-only LX Music sources (`has_search == false`): searches NetEase (`wy`) and/or QQ (`tx`)
///   public metadata and tags results with `cs:<source_id>:<platform>:<song_id>` so clicking Play
///   resolves the audio stream directly through the active LX `.js` script!
pub async fn search_active_source(query: &str, page: u32) -> Result<Vec<AgentTrackInput>, String> {
    let q = query.trim();
    if q.is_empty() {
        return Ok(Vec::new());
    }
    let reg = load_registry();
    let Some(active) = reg.active_source().cloned() else {
        return Err("尚未导入或启用任何自定义音源，请先导入在线或本地 .js 音源脚本".to_string());
    };

    if active.meta.has_search {
        let script = read_source_script(&active)?;
        let default_plat = active
            .meta
            .supported_platforms
            .first()
            .cloned()
            .unwrap_or_else(|| active.meta.name.clone());
        let q_owned = q.to_string();
        let tracks = js_runtime::run_cancellable(move || {
            js_runtime::search_tracks(&script, &default_plat, &q_owned, page)
        })
        .await?;
        return Ok(tracks
            .into_iter()
            .map(|t| custom_track_to_agent_input(&active, t))
            .collect());
    }

    // URL-only LX Music source: search public metadata on platforms supported by this LX script
    let supports_wy = active.meta.supported_platforms.is_empty()
        || active
            .meta
            .supported_platforms
            .iter()
            .any(|p| p.eq_ignore_ascii_case("wy"));
    let supports_tx = active
        .meta
        .supported_platforms
        .iter()
        .any(|p| p.eq_ignore_ascii_case("tx"));

    let wy = async {
        if !supports_wy {
            return Ok(Vec::new());
        }
        crate::netease_api::search_songs_only(q, 24, None).await
    };
    let tx = async {
        if !supports_tx {
            return Ok(Vec::new());
        }
        crate::qq_api::search_catalog(q, None)
            .await
            .map(|(_, _, _, songs)| songs)
    };
    let (wy, tx) = tokio::join!(wy, tx);
    merge_public_metadata(wy, tx).map(|found| {
        found
            .into_iter()
            .map(|(platform, song)| {
                let raw_id = ["ne:", "qq:"]
                    .iter()
                    .find_map(|p| song.id.strip_prefix(p))
                    .unwrap_or(&song.id)
                    .to_string();
                let ct = CustomSourceTrack {
                    id: raw_id,
                    platform: platform.to_string(),
                    title: song.name,
                    artist: song.artist_name,
                    album: song.album_name,
                    duration_sec: song.duration_sec,
                    artwork_url: song.artwork_url,
                    qualities: active.meta.supported_qualities.clone(),
                    raw_json: String::new(),
                };
                custom_track_to_agent_input(&active, ct)
            })
            .collect()
    })
}

/// NetEase results first, then QQ. A platform that failed is left out, unless that leaves nothing:
/// "no results" would then be wrong.
fn merge_public_metadata(
    wy: Result<Vec<AgentTrackInput>, String>,
    tx: Result<Vec<AgentTrackInput>, String>,
) -> Result<Vec<(&'static str, AgentTrackInput)>, String> {
    let mut found = Vec::new();
    let mut failure = None;
    for (platform, limit, songs) in [("wy", 24, wy), ("tx", 20, tx)] {
        match songs {
            Ok(songs) => found.extend(songs.into_iter().take(limit).map(|s| (platform, s))),
            Err(e) => failure = failure.or(Some(e)),
        }
    }
    match failure {
        Some(e) if found.is_empty() => Err(e),
        _ => Ok(found),
    }
}

fn resolved_custom_to_audio_stream(
    source_name: &str,
    resolved: ResolvedCustomAudio,
) -> ResolvedAudioStream {
    let mut referer = String::new();
    let mut cookie = None;
    let mut extra_headers = Vec::new();
    for (k, v) in resolved.headers {
        if k.eq_ignore_ascii_case("referer") {
            referer = v;
        } else if k.eq_ignore_ascii_case("cookie") {
            cookie = Some(v);
        } else {
            extra_headers.push((k, v));
        }
    }
    let nominal_bitrate_kbps = match resolved.quality.to_ascii_lowercase().as_str() {
        "128k" | "low" => 128,
        "320k" | "standard" => 320,
        "flac" | "high" | "sq" => 960,
        "flac24bit" | "super" | "hires" => 1920,
        _ => 320,
    };
    ResolvedAudioStream {
        url: resolved.url,
        referer,
        cookie,
        file_ext: resolved.format_hint,
        quality_label: format!("{source_name} · {}", resolved.quality),
        nominal_bitrate_kbps,
        is_trial: false,
        codec: String::new(),
        extra_headers,
        fallback_urls: Vec::new(),
        local_path: None,
        ..Default::default()
    }
}

fn build_custom_track_from_agent_input(track: &AgentTrackInput) -> (Option<String>, CustomSourceTrack) {
    if let Some(cached) = CUSTOM_TRACK_CACHE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&track.id)
    {
        let src_id = parse_custom_track_id(&track.id).map(|(s, _, _)| s.to_string());
        return (src_id, cached);
    }
    if let Some((src_id, plat, raw_id)) = parse_custom_track_id(&track.id) {
        return (
            Some(src_id.to_string()),
            CustomSourceTrack {
                id: raw_id.to_string(),
                platform: plat.to_string(),
                title: track.name.clone(),
                artist: track.artist_name.clone(),
                album: track.album_name.clone(),
                duration_sec: track.duration_sec,
                artwork_url: track.artwork_url.clone(),
                qualities: Vec::new(),
                raw_json: String::new(),
            },
        );
    }
    let (platform, raw_id) = if let Some(id) = track.id.strip_prefix("ne:") {
        ("wy", id)
    } else if let Some(id) = track.id.strip_prefix("qq:") {
        ("tx", id)
    } else if let Some(id) = track.id.strip_prefix("kg:") {
        ("kg", id)
    } else {
        ("wy", track.id.as_str())
    };
    (
        None,
        CustomSourceTrack {
            id: raw_id.to_string(),
            platform: platform.to_string(),
            title: track.name.clone(),
            artist: track.artist_name.clone(),
            album: track.album_name.clone(),
            duration_sec: track.duration_sec,
            artwork_url: track.artwork_url.clone(),
            qualities: Vec::new(),
            raw_json: String::new(),
        },
    )
}

/// Resolves a playable [`ResolvedAudioStream`] for a `CustomSource` track via its registered JS script.
///
/// A song the source does not have in the chosen quality is played in the next lower one.
pub async fn resolve_track_stream_for_playback(
    track: &AgentTrackInput,
    quality: &str,
) -> Result<ResolvedAudioStream, String> {
    resolve_track_stream(track, quality, true).await
}

/// Like [`resolve_track_stream_for_playback`], but a song missing in the chosen quality is an error:
/// a file is kept, and nothing would show that it is not what was asked for.
pub async fn resolve_track_stream_for_download(
    track: &AgentTrackInput,
    quality: &str,
) -> Result<ResolvedAudioStream, String> {
    resolve_track_stream(track, quality, false).await
}

async fn resolve_track_stream(
    track: &AgentTrackInput,
    quality: &str,
    allow_lower: bool,
) -> Result<ResolvedAudioStream, String> {
    let reg = load_registry();
    let (pinned_src_id, cs_track) = build_custom_track_from_agent_input(track);
    let source = pinned_src_id
        .as_deref()
        .and_then(|sid| reg.sources.iter().find(|s| s.id == sid && s.enabled))
        .or_else(|| reg.active_source())
        .cloned()
        .ok_or_else(|| "未找到已启用的自定义音源，请先在自定义音源页面导入并启用脚本".to_string())?;

    let script = read_source_script(&source)?;
    let fmt = source.meta.format;
    let src_name = source.meta.name.clone();
    // Only LX sources say what they have; for the others the list is a guess.
    let mut qualities = quality_ladder(quality, &source.meta.supported_qualities);
    if fmt != CustomSourceFormat::LxMusic && qualities.first().is_none_or(|q| q != quality) {
        qualities.insert(0, quality.to_string());
    }
    if !allow_lower {
        qualities.truncate(1);
    }
    // Songs from before a restart come without the data their script attached to them.
    let can_find_again = cs_track.raw_json.is_empty() && source.meta.has_search;
    let track_id = track.id.clone();
    let resolved = js_runtime::run_cancellable(move || {
        resolve_in_best_quality(&script, fmt, &cs_track, &qualities).or_else(|e| {
            if !can_find_again || is_unreachable(&e) {
                return Err(e);
            }
            let query = format!("{} {}", cs_track.title, cs_track.artist);
            let again = js_runtime::search_tracks(&script, &cs_track.platform, query.trim(), 1)
                .ok()
                .and_then(|found| found.into_iter().find(|t| t.id == cs_track.id));
            let Some(again) = again else {
                return Err(e);
            };
            let resolved = resolve_in_best_quality(&script, fmt, &again, &qualities)?;
            cache_custom_track(&track_id, again);
            Ok(resolved)
        })
    })
    .await?;
    Ok(resolved_custom_to_audio_stream(&src_name, resolved))
}

/// The server did not answer; asking for something else would only wait again.
fn is_unreachable(err: &str) -> bool {
    err.contains(js_runtime::NETWORK_REQUEST_FAILED) || err.contains("超时")
}

/// Asks for `qualities` in turn. The error is that of the first one.
fn resolve_in_best_quality(
    script: &str,
    format: CustomSourceFormat,
    track: &CustomSourceTrack,
    qualities: &[String],
) -> Result<ResolvedCustomAudio, String> {
    let started = std::time::Instant::now();
    let mut first_error = None;
    for quality in qualities {
        match js_runtime::resolve_audio_url(script, format, track, quality) {
            Ok(found) => return Ok(found),
            Err(e) => {
                let give_up = is_unreachable(&e) || started.elapsed() > Duration::from_secs(6);
                first_error.get_or_insert(e);
                if give_up {
                    break;
                }
            }
        }
    }
    Err(first_error.unwrap_or_default())
}

/// Qualities to ask a source for, best first: the wanted one and those below it, as far as the
/// source knows them. A source that only has better ones is asked for the nearest of these.
fn quality_ladder(wanted: &str, supported: &[String]) -> Vec<String> {
    const LADDER: [&str; 4] = ["flac24bit", "flac", "320k", "128k"];
    let Some(at) = LADDER.iter().position(|q| wanted.trim().eq_ignore_ascii_case(q)) else {
        return vec![wanted.to_string()];
    };
    let knows = |q: &&str| supported.iter().any(|s| s.trim().eq_ignore_ascii_case(q));
    if !LADDER.iter().any(|q| knows(&q)) {
        return vec![wanted.to_string()];
    }
    let lower: Vec<String> = LADDER[at..]
        .iter()
        .copied()
        .filter(knows)
        .map(str::to_string)
        .collect();
    if !lower.is_empty() {
        return lower;
    }
    LADDER[..at]
        .iter()
        .copied()
        .rfind(knows)
        .map(|q| vec![q.to_string()])
        .unwrap_or_default()
}

/// Optional fallback helper allowing ANY playback backend (e.g. NetEase/QQ VIP-locked tracks)
/// to attempt resolving a stream through the user's active enabled custom audio source.
pub async fn try_resolve_with_active_custom_source(
    track: &AgentTrackInput,
    quality: &str,
) -> Result<ResolvedAudioStream, String> {
    let reg = load_registry();
    if reg.active_source().is_none() {
        return Err("未启用自定义音源".to_string());
    }
    resolve_track_stream_for_playback(track, quality).await
}

/// Resolves LRC lyrics from the custom audio source if the script exports `getLyric(musicItem)`.
pub async fn resolve_track_lyric(track: &AgentTrackInput) -> Result<Option<String>, String> {
    let reg = load_registry();
    let (pinned_src_id, cs_track) = build_custom_track_from_agent_input(track);
    let Some(source) = pinned_src_id
        .as_deref()
        .and_then(|sid| reg.sources.iter().find(|s| s.id == sid && s.enabled))
        .or_else(|| reg.active_source())
        .cloned()
    else {
        return Ok(None);
    };
    if !source.meta.has_lyric {
        return Ok(None);
    }
    let script = read_source_script(&source)?;
    js_runtime::run_cancellable(move || js_runtime::resolve_lyric(&script, &cs_track)).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    async fn spawn_mock_http_server(
        routes: HashMap<String, (u16, String, Vec<u8>)>,
    ) -> (String, tokio::task::JoinHandle<()>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind local mock server");
        let addr = listener.local_addr().expect("mock server addr");
        let routes = std::sync::Arc::new(routes);
        let handle = tokio::spawn(async move {
            for _ in 0..32 {
                let Ok((mut sock, _)) = listener.accept().await else {
                    break;
                };
                let routes = std::sync::Arc::clone(&routes);
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let n = sock.read(&mut buf).await.unwrap_or(0);
                    let req_str = String::from_utf8_lossy(&buf[..n]);
                    let path = req_str
                        .lines()
                        .next()
                        .and_then(|l| l.split_whitespace().nth(1))
                        .unwrap_or("/");
                    let matched = routes.get(path).or_else(|| {
                        let base = path.split('?').next().unwrap_or(path);
                        routes.get(base)
                    });
                    if let Some((status, content_type, body)) = matched {
                        let header = format!(
                            "HTTP/1.1 {} OK\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            status,
                            content_type,
                            body.len()
                        );
                        let _ = sock.write_all(header.as_bytes()).await;
                        let _ = sock.write_all(body).await;
                    } else {
                        let resp = "HTTP/1.1 404 Not Found\r\nContent-Length: 9\r\nConnection: close\r\n\r\nNot Found";
                        let _ = sock.write_all(resp.as_bytes()).await;
                    }
                    let _ = sock.shutdown().await;
                });
            }
        });
        (format!("http://{}", addr), handle)
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn lx_music_script_validates_inited_and_resolves_url_via_local_mock_http() {
        let _sandbox = crate::paths::ScopedTestDataDir::temp_unique("lx_e2e");
        let mut routes = HashMap::new();
        routes.insert(
            "/lx-api/url".to_string(),
            (
                200,
                "application/json".to_string(),
                br#"{"code":0,"url":"http://127.0.0.1:9999/audio/demo_320.flac"}"#.to_vec(),
            ),
        );
        let (base_url, server_handle) = spawn_mock_http_server(routes).await;

        let lx_script = format!(
            r#"
/**
 * @name 测试洛雪音源
 * @description 本地回环测试 LX 音源
 * @version 1.2.3
 * @author AM-Light QA
 * @homepage https://example.com/lx
 */
const {{ EVENT_NAMES, on, send, request, utils }} = globalThis.lx;
on(EVENT_NAMES.request, ({{ source, action, info }}) => {{
  if (action !== 'musicUrl') return Promise.reject(new Error('unsupported'));
  const sig = utils.crypto.md5(source + ':' + info.musicInfo.id);
  const b64 = utils.buffer.bufToString(utils.buffer.from(sig, 'utf8'), 'base64');
  return new Promise((resolve, reject) => {{
    request('{base_url}/lx-api/url?sig=' + encodeURIComponent(b64), {{
      method: 'GET',
      headers: {{ 'X-Test-Sig': sig }}
    }}, (err, resp, body) => {{
      if (err) return reject(err);
      if (resp.statusCode !== 200 || !body || !body.url) return reject(new Error('bad resp'));
      resolve(body.url);
    }});
  }});
}});
send(EVENT_NAMES.inited, {{
  status: true,
  sources: {{
    wy: {{ name: '网易云', type: 'music', actions: ['musicUrl'], qualitys: ['128k', '320k', 'flac'] }},
    tx: {{ name: 'QQ', type: 'music', actions: ['musicUrl'], qualitys: ['128k', '320k'] }}
  }}
}});
"#
        );

        let meta = js_runtime::inspect_and_validate_script(&lx_script).expect("LX script valid");
        assert_eq!(meta.format, CustomSourceFormat::LxMusic);
        assert_eq!(meta.name, "测试洛雪音源");
        assert_eq!(meta.version, "1.2.3");
        assert_eq!(meta.author, "AM-Light QA");
        assert_eq!(meta.homepage, "https://example.com/lx");
        assert!(meta.supported_platforms.contains(&"wy".to_string()));
        assert!(meta.supported_platforms.contains(&"tx".to_string()));
        assert!(meta.supported_qualities.contains(&"flac".to_string()));
        assert!(meta.has_media_source);

        let track = CustomSourceTrack {
            id: "186016".to_string(),
            platform: "wy".to_string(),
            title: "晴天".to_string(),
            artist: "周杰伦".to_string(),
            ..Default::default()
        };
        let resolved = js_runtime::resolve_audio_url(&lx_script, meta.format, &track, "flac")
            .expect("LX resolve_audio_url succeeds");
        assert_eq!(resolved.url, "http://127.0.0.1:9999/audio/demo_320.flac");
        assert_eq!(resolved.format_hint, "flac");

        server_handle.abort();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn musicfree_script_validates_searches_resolves_media_and_lyrics_via_axios() {
        let _sandbox = crate::paths::ScopedTestDataDir::temp_unique("mf_e2e");
        let mut routes = HashMap::new();
        routes.insert(
            "/mf/search".to_string(),
            (
                200,
                "application/json".to_string(),
                r#"{"items":[{"id":"mf_101","title":"夜曲","artist":"周杰伦","album":"十一月的萧邦","duration":226}]}"#
                    .as_bytes()
                    .to_vec(),
            ),
        );
        routes.insert(
            "/mf/play".to_string(),
            (
                200,
                "application/json".to_string(),
                br#"{"playUrl":"http://127.0.0.1:9999/stream/mf_101.mp3"}"#.to_vec(),
            ),
        );
        routes.insert(
            "/mf/lyric".to_string(),
            (
                200,
                "text/plain".to_string(),
                b"[00:01.00]\xe4\xb8\xba\xe4\xbd\xa0\xe5\xbc\xb9\xe5\xa5\x8f\xe8\x90\xa7\xe9\x82\xa6\xe7\x9a\x84\xe5\xa4\x9c\xe6\x9b\xb2".to_vec(),
            ),
        );
        let (base_url, server_handle) = spawn_mock_http_server(routes).await;

        let mf_script = format!(
            r#"
const axios = require('axios');
const CryptoJS = require('crypto-js');
module.exports = {{
  platform: 'DemoFree',
  version: '2.0.1',
  author: 'PluginDev',
  async search(query, page, type) {{
    const hash = CryptoJS.SHA256(query).toString();
    const res = await axios.get('{base_url}/mf/search', {{
      params: {{ q: query, page: page, hash: hash }}
    }});
    return {{ isEnd: true, data: res.data.items }};
  }},
  async getMediaSource(musicItem, quality) {{
    const res = await axios.get('{base_url}/mf/play', {{
      params: {{ id: musicItem.id, q: quality }}
    }});
    return {{
      url: res.data.playUrl,
      headers: {{ 'Referer': 'https://demofree.example' }}
    }};
  }},
  async getLyric(musicItem) {{
    const res = await axios.get('{base_url}/mf/lyric', {{ responseType: 'text' }});
    return {{ rawLrc: res.data }};
  }}
}};
"#
        );

        let meta = js_runtime::inspect_and_validate_script(&mf_script).expect("MusicFree valid");
        assert_eq!(meta.format, CustomSourceFormat::MusicFree);
        assert_eq!(meta.name, "DemoFree");
        assert_eq!(meta.version, "2.0.1");
        assert!(meta.has_search);
        assert!(meta.has_media_source);
        assert!(meta.has_lyric);

        let tracks = js_runtime::search_tracks(&mf_script, "DemoFree", "夜曲", 1)
            .expect("MusicFree search succeeds");
        assert_eq!(tracks.len(), 1);
        assert_eq!(tracks[0].id, "mf_101");
        assert_eq!(tracks[0].title, "夜曲");
        assert_eq!(tracks[0].artist, "周杰伦");

        let resolved = js_runtime::resolve_audio_url(&mf_script, meta.format, &tracks[0], "320k")
            .expect("MusicFree getMediaSource succeeds");
        assert_eq!(resolved.url, "http://127.0.0.1:9999/stream/mf_101.mp3");
        assert!(resolved
            .headers
            .iter()
            .any(|(k, v)| k == "Referer" && v == "https://demofree.example"));

        let lrc = js_runtime::resolve_lyric(&mf_script, &tracks[0])
            .expect("MusicFree getLyric succeeds")
            .expect("lyric non-empty");
        assert!(lrc.contains("为你弹奏萧邦的夜曲"));

        server_handle.abort();
    }

    #[test]
    fn quickjs_sandbox_rejects_infinite_loop_malformed_js_and_non_http_urls() {
        let loop_err = js_runtime::inspect_and_validate_script_with_timeout(
            "while (true) {}",
            Duration::from_millis(250),
        )
        .expect_err("infinite loop must time out");
        assert!(
            loop_err.contains("超时") || loop_err.contains("中断"),
            "unexpected timeout error: {loop_err}"
        );

        let syntax_err =
            js_runtime::inspect_and_validate_script("function broken( { return ;;;")
                .expect_err("malformed JS must fail cleanly");
        assert!(!syntax_err.is_empty());

        let missing_api_err =
            js_runtime::inspect_and_validate_script("const x = 1 + 2;")
                .expect_err("script without LX/MusicFree exports must fail");
        assert!(missing_api_err.contains("未检测到有效"));

        assert!(js_runtime::validate_http_url("file:///C:/Windows/win.ini").is_err());
        assert!(js_runtime::validate_http_url("javascript:alert(1)").is_err());
        assert!(js_runtime::validate_http_url("https://example.com/a.js").is_ok());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn registry_url_import_local_import_and_sandbox_isolation() {
        let sandbox = crate::paths::ScopedTestDataDir::temp_unique("cs_registry");
        let real_appdata_cs = std::env::var_os("APPDATA")
            .map(|a| PathBuf::from(a).join("AMLight").join("custom_sources"));
        let existed_before = real_appdata_cs.as_ref().is_some_and(|p| p.exists());

        let script = r#"
/**
 * @name LocalTestJS
 * @version 0.9.0
 * @author Tester
 */
module.exports = {
  name: 'LocalTestJS',
  version: '0.9.0',
  search(q) { return [{ id: '1', title: q, artist: 'A' }]; },
  getAudioUrl() { return 'https://example.com/a.mp3'; }
};
"#;
        // 1. Local file import
        let local_js = sandbox.root().join("sample_source.js");
        fs::write(&local_js, script).expect("write local sample js");
        let rec_local = import_from_local_file(&local_js).expect("local import succeeds");
        assert_eq!(rec_local.meta.name, "LocalTestJS");
        assert_eq!(rec_local.meta.format, CustomSourceFormat::SimpleJs);

        // 2. Online URL import from local mock HTTP server
        let mut routes = HashMap::new();
        routes.insert(
            "/remote.js".to_string(),
            (
                200,
                "application/javascript".to_string(),
                script.replace("LocalTestJS", "OnlineTestJS").into_bytes(),
            ),
        );
        let (base_url, server_handle) = spawn_mock_http_server(routes).await;
        let rec_online = import_from_url(&format!("{base_url}/remote.js"))
            .await
            .expect("online import succeeds");
        assert_eq!(rec_online.meta.name, "OnlineTestJS");
        assert_eq!(
            rec_online.source_url.as_deref(),
            Some(format!("{base_url}/remote.js").as_str())
        );

        let reg = load_registry();
        assert_eq!(reg.sources.len(), 2);
        assert!(crate::paths::custom_sources_dir().starts_with(sandbox.root()));

        // Toggle active & delete
        let reg = set_active_source(&rec_online.id).expect("set active");
        assert_eq!(reg.active_source_id.as_deref(), Some(rec_online.id.as_str()));
        let reg = set_source_enabled(&rec_online.id, false).expect("disable");
        assert_eq!(reg.active_source_id.as_deref(), Some(rec_local.id.as_str()));
        let reg = delete_source(&rec_online.id).expect("delete");
        assert_eq!(reg.sources.len(), 1);

        // Sandbox isolation check: never created real %APPDATA%\AMLight\custom_sources
        if !existed_before {
            if let Some(real_dir) = real_appdata_cs {
                assert!(
                    !real_dir.exists(),
                    "sandbox test must NEVER write to real %APPDATA%\\AMLight\\custom_sources"
                );
            }
        }
        server_handle.abort();
    }

    #[test]
    fn registry_edits_do_not_undo_each_other_or_replace_a_damaged_file() {
        let _sandbox = crate::paths::ScopedTestDataDir::temp_unique("cs_reg");
        let script = "module.exports = { platform: 'P', search() { return []; } };";
        let meta = |name: &str| CustomSourceMeta {
            name: name.to_string(),
            ..Default::default()
        };
        let add = |name: &str| {
            persist_validated_source(script, meta(name), None, Some(format!("{name}.js")), None)
        };
        std::thread::scope(|s| {
            for n in 0..8 {
                let add = &add;
                s.spawn(move || add(&format!("src{n}")).unwrap());
            }
        });
        let reg = load_registry();
        assert_eq!(reg.sources.len(), 8);

        // Deleted while its update was being downloaded.
        let gone = &reg.sources[3].id;
        delete_source(gone).unwrap();
        assert!(persist_validated_source(script, meta("new"), None, None, Some(gone)).is_err());
        assert_eq!(load_registry().sources.len(), 7);

        fs::write(registry_path(), "{ \"sources\": [").unwrap();
        add("after").unwrap();
        assert_eq!(load_registry().sources.len(), 1);
        let kept = fs::read_to_string(registry_path().with_extension("damaged.json")).unwrap();
        assert_eq!(kept, "{ \"sources\": [");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn song_saved_before_a_restart_gets_its_script_data_back() {
        let _sandbox = crate::paths::ScopedTestDataDir::temp_unique("cs_restart");
        let script = "module.exports = { platform: 'R',
            async search(q) { return [{ id: '1', title: 'Other', artist: 'A', mid: 'x' },
                                      { id: '2', title: q, artist: 'A', mid: 'y' }]; },
            async getMediaSource(item) {
              if (!item.mid) throw new Error('no mid');
              return { url: 'https://example.com/' + item.mid + '.mp3' }; } };";
        let meta = js_runtime::inspect_and_validate_script(script).unwrap();
        let src = persist_validated_source(script, meta, None, None, None).unwrap();
        let track = AgentTrackInput {
            id: encode_custom_track_id(&src.id, "R", "2"),
            name: "Song".to_string(),
            artist_name: "A".to_string(),
            ..Default::default()
        };
        let played = resolve_track_stream_for_playback(&track, "320k").await.unwrap();
        assert_eq!(played.url, "https://example.com/y.mp3");
        // Known from here on.
        assert!(!build_custom_track_from_agent_input(&track).1.raw_json.is_empty());
    }

    #[test]
    fn track_data_of_a_song_in_use_outlasts_later_searches() {
        let mut cache = TrackCache::default();
        cache.insert("queued", CustomSourceTrack::default());
        for n in 0..3 * TrackCache::CAPACITY {
            cache.insert(&n.to_string(), CustomSourceTrack::default());
            if n % 500 == 0 {
                assert!(cache.get("queued").is_some());
            }
        }
        assert!(cache.tracks.len() <= TrackCache::CAPACITY);
        assert!(cache.get("0").is_none());
    }

    #[test]
    fn quality_follows_what_the_source_offers() {
        let ladder = |wanted: &str, supported: &[&str]| {
            let supported: Vec<String> = supported.iter().map(|s| s.to_string()).collect();
            quality_ladder(wanted, &supported).join(" ")
        };
        assert_eq!(ladder("flac", &["128k", "320k", "flac"]), "flac 320k 128k");
        assert_eq!(ladder("flac24bit", &["128k", "320k"]), "320k 128k");
        assert_eq!(ladder("128k", &["flac", "320k"]), "320k");
        assert_eq!(ladder("320k", &["master"]), "320k");
        assert_eq!(ladder("best", &["320k"]), "best");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn song_missing_in_the_wanted_quality_plays_in_the_next_one() {
        let _sandbox = crate::paths::ScopedTestDataDir::temp_unique("cs_quality");
        let script = "module.exports = { platform: 'Q', search() { return []; },
            async getMediaSource(item, q) {
              if (q !== 'standard') throw new Error('no ' + q);
              return { url: 'https://example.com/' + item.id + '.mp3' }; } };";
        let meta = js_runtime::inspect_and_validate_script(script).unwrap();
        let src = persist_validated_source(script, meta, None, None, None).unwrap();
        let track = AgentTrackInput {
            id: encode_custom_track_id(&src.id, "Q", "7"),
            ..Default::default()
        };
        let played = resolve_track_stream_for_playback(&track, "flac").await.unwrap();
        assert_eq!(played.url, "https://example.com/7.mp3");
        let err = resolve_track_stream_for_download(&track, "flac").await.unwrap_err();
        assert!(err.contains("no high"), "{err}");
        // Nothing in a MusicFree script says whether it has high-resolution songs.
        let err = resolve_track_stream_for_download(&track, "flac24bit").await.unwrap_err();
        assert!(err.contains("no super"), "{err}");
    }

    #[test]
    fn metadata_search_reports_a_failure_only_when_nothing_was_found() {
        let song = |id: &str| AgentTrackInput {
            id: id.to_string(),
            ..Default::default()
        };
        let down = || Err("offline".to_string());
        let found = merge_public_metadata(down(), Ok(vec![song("qq:1")])).unwrap();
        assert_eq!((found[0].0, found[0].1.id.as_str()), ("tx", "qq:1"));
        assert!(merge_public_metadata(down(), Ok(Vec::new())).is_err());
        assert!(merge_public_metadata(Ok(Vec::new()), Ok(Vec::new())).unwrap().is_empty());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn downloader_streams_with_progress_sanitizes_filename_and_atomically_renames_part() {
        let sandbox = crate::paths::ScopedTestDataDir::temp_unique("cs_dl");
        let payload: Vec<u8> = (0..(192 * 1024)).map(|i| (i % 251) as u8).collect();
        let mut routes = HashMap::new();
        routes.insert(
            "/track.flac".to_string(),
            (200, "audio/flac".to_string(), payload.clone()),
        );
        let (base_url, server_handle) = spawn_mock_http_server(routes).await;

        // Filename sanitization checks (illegal chars & Windows reserved names)
        assert_eq!(
            downloader::build_sanitized_track_filename("Jay:Chou/Test*", "晴天?<1>", "FLAC"),
            "Jay_Chou_Test_ - 晴天__1_.flac"
        );
        assert_eq!(
            downloader::build_sanitized_track_filename("CON", "AUX", "mp3"),
            "CON_track - AUX_track.mp3"
        );

        let dl_dir = sandbox.root().join("downloads");
        let stream = ResolvedAudioStream {
            url: format!("{base_url}/track.flac"),
            file_ext: "flac".to_string(),
            ..Default::default()
        };
        let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let mut progress_events: Vec<(u64, Option<u64>)> = Vec::new();
        let final_path = downloader::download_stream_to_dir(
            &stream,
            "周杰伦/Live",
            "七里香:2024?",
            &dl_dir,
            cancel,
            |rec, tot| progress_events.push((rec, tot)),
        )
        .await
        .expect("download completes cleanly");

        assert!(final_path.is_file());
        assert!(!downloader::part_path_for(&final_path).exists());
        assert_eq!(
            final_path.file_name().and_then(|s| s.to_str()),
            Some("周杰伦_Live - 七里香_2024_.flac")
        );
        let saved = fs::read(&final_path).expect("read downloaded file");
        assert_eq!(saved.len(), payload.len());
        assert_eq!(saved, payload);
        assert!(
            progress_events.iter().any(|(r, t)| *r == payload.len() as u64 && *t == Some(payload.len() as u64)),
            "expected final progress event matching total byte count"
        );

        // Deduplication on second download of identical track
        let final_path2 = downloader::download_stream_to_dir(
            &stream,
            "周杰伦/Live",
            "七里香:2024?",
            &dl_dir,
            std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
            |_, _| {},
        )
        .await
        .expect("second download deduplicates cleanly");
        assert_eq!(
            final_path2.file_name().and_then(|s| s.to_str()),
            Some("周杰伦_Live - 七里香_2024_ (1).flac")
        );

        server_handle.abort();
    }
}
