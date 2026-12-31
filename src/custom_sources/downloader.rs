//! Concurrent streaming Track Download Manager (`支持下载`) for AM-Light.
//!
//! Features:
//! - Downloads tracks from Custom Audio Sources (resolving real URL + headers via QuickJS) AND
//!   built-in direct-stream backends (NetEase, QQ Music, Bilibili, or direct HTTP(S) URLs).
//! - Max 2 concurrent downloads guarded by a `tokio::sync::Semaphore`.
//! - Streaming chunked download via `reqwest` with live progress updates (`received_bytes` / `total_bytes`).
//! - Atomic `.part` staging + `std::fs::rename` on completion so interrupted/cancelled downloads
//!   never leave corrupted audio files behind.
//! - Windows-safe filename sanitization (`<Artist> - <Title>.<ext>`) stripping illegal characters,
//!   handling reserved device names (`CON`, `PRN`, `AUX`, `NUL`, `COM1..9`, `LPT1..9`), and
//!   automatically deduplicating colliding filenames (`(1)`, `(2)`, ...).

use crate::am_agent::AgentTrackInput;
use crate::backends::ResolvedAudioStream;
use once_cell::sync::Lazy;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use tokio::sync::Semaphore;

/// Maximum concurrent track downloads allowed at once.
pub const MAX_CONCURRENT_DOWNLOADS: usize = 2;

static NEXT_DOWNLOAD_TASK_ID: AtomicU64 = AtomicU64::new(1);
static DOWNLOAD_SEMAPHORE: Lazy<Arc<Semaphore>> =
    Lazy::new(|| Arc::new(Semaphore::new(MAX_CONCURRENT_DOWNLOADS)));

/// Live lifecycle status of a track download task.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum DownloadTaskStatus {
    Queued,
    Downloading {
        received_bytes: u64,
        total_bytes: Option<u64>,
    },
    Tagging,
    Completed {
        path: String,
    },
    Failed {
        error: String,
    },
    Cancelled,
}

impl DownloadTaskStatus {
    pub fn is_active(&self) -> bool {
        matches!(self, Self::Queued | Self::Downloading { .. } | Self::Tagging)
    }

    pub fn progress_fraction(&self) -> f32 {
        match self {
            Self::Queued => 0.0,
            Self::Downloading {
                received_bytes,
                total_bytes: Some(total),
            } if *total > 0 => (*received_bytes as f32 / *total as f32).clamp(0.0, 1.0),
            Self::Downloading { .. } => 0.15,
            Self::Tagging => 0.96,
            Self::Completed { .. } => 1.0,
            Self::Failed { .. } | Self::Cancelled => 0.0,
        }
    }
}

/// Snapshot of one track download task rendered in the Download Queue UI.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DownloadTaskSnapshot {
    pub task_id: u64,
    pub track: AgentTrackInput,
    pub quality: String,
    pub target_dir: String,
    pub file_name: String,
    pub status: DownloadTaskStatus,
    #[serde(default)]
    pub tag_note: Option<String>,
    pub created_at_unix: u64,
}

/// Source stream resolution mode for a download request.
#[derive(Clone, Debug)]
pub enum DownloadStreamSpec {
    /// Already resolved stream (used by direct URL downloads and deterministic tests).
    Resolved(ResolvedAudioStream),
    /// Resolve dynamically using track ID prefix (CustomSource / NetEase / QQ / Bilibili).
    ResolveByTrack {
        quality: String,
        netease_cookie: Option<String>,
        netease_quality: crate::backends::NetEaseQuality,
        qq_cookie: Option<String>,
        qq_quality: crate::backends::QQQuality,
        kugou_cookie: Option<String>,
        kugou_quality: crate::backends::KuGouQuality,
        bili_cookie: Option<String>,
        bili_quality: crate::backends::BilibiliQuality,
        bili_cdn_pref: crate::backends::BilibiliCdnPref,
        bili_prefer_dolby: bool,
    },
}

struct ManagedTaskEntry {
    snapshot: DownloadTaskSnapshot,
    cancel: Arc<AtomicBool>,
    spec: DownloadStreamSpec,
    tag_config: Option<crate::audio_tags::DownloadTagConfig>,
}

static DOWNLOAD_TASKS: Lazy<Mutex<Vec<ManagedTaskEntry>>> = Lazy::new(|| Mutex::new(Vec::new()));
static DOWNLOAD_STATE_REV: AtomicU64 = AtomicU64::new(0);

/// Returns a monotonically increasing revision counter bumped on every download state change.
pub fn download_state_rev() -> u64 {
    DOWNLOAD_STATE_REV.load(Ordering::Acquire)
}

fn bump_rev() {
    DOWNLOAD_STATE_REV.fetch_add(1, Ordering::AcqRel);
}

fn now_unix_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Resolves the effective download directory from user setting (falling back to sandbox-safe default).
pub fn resolve_download_dir(configured: &str) -> PathBuf {
    let trimmed = configured.trim();
    if !trimmed.is_empty() {
        return PathBuf::from(trimmed);
    }
    crate::paths::default_track_downloads_dir()
}

fn is_windows_reserved_name(stem: &str) -> bool {
    let upper = stem.trim().trim_end_matches('.').to_ascii_uppercase();
    matches!(
        upper.as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    )
}

/// Sanitizes a single filename component (artist or title) for Windows NTFS/FAT filesystems.
pub fn sanitize_filename_component(raw: &str, fallback: &str) -> String {
    let mut cleaned = String::with_capacity(raw.len());
    let mut prev_space = false;
    for ch in raw.chars() {
        let mapped = if ch.is_control()
            || matches!(ch, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*')
        {
            '_'
        } else {
            ch
        };
        if mapped.is_whitespace() {
            if !prev_space {
                cleaned.push(' ');
                prev_space = true;
            }
        } else {
            cleaned.push(mapped);
            prev_space = false;
        }
    }
    let trimmed = cleaned
        .trim()
        .trim_matches('.')
        .trim_end_matches(|c: char| c == ' ' || c == '.');
    let mut out: String = trimmed.chars().take(68).collect();
    out = out.trim().trim_end_matches('.').to_string();
    if out.is_empty() || out.chars().all(|c| c == '_') {
        fallback.to_string()
    } else if is_windows_reserved_name(&out) {
        format!("{out}_track")
    } else {
        out
    }
}

/// Sanitizes an audio file extension (`flac`, `mp3`, `m4a`, `ogg`, `wav`, `aac`, `opus`).
pub fn sanitize_audio_ext(raw_ext: &str) -> String {
    let cleaned: String = raw_ext
        .trim()
        .trim_start_matches('.')
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_lowercase())
        .collect();
    match cleaned.as_str() {
        "mp3" | "flac" | "m4a" | "aac" | "ogg" | "opus" | "wav" | "alac" => cleaned,
        "mp4" => "m4a".to_string(),
        _ => "mp3".to_string(),
    }
}

/// Builds a sanitized `<Artist> - <Title>.<ext>` filename (without directory).
pub fn build_sanitized_track_filename(artist: &str, title: &str, ext: &str) -> String {
    let safe_artist = sanitize_filename_component(artist, "未知艺人");
    let safe_title = sanitize_filename_component(title, "未命名曲目");
    let safe_ext = sanitize_audio_ext(ext);
    let mut stem = format!("{safe_artist} - {safe_title}");
    if is_windows_reserved_name(&stem) {
        stem.push_str("_track");
    }
    format!("{stem}.{safe_ext}")
}

/// Resolves a collision-free final path inside `dir`, appending ` (1)`, ` (2)`, ... if the file
/// or its `.part` temp staging file already exists.
pub fn allocate_unique_download_path(dir: &Path, artist: &str, title: &str, ext: &str) -> PathBuf {
    let safe_ext = sanitize_audio_ext(ext);
    let base_name = build_sanitized_track_filename(artist, title, &safe_ext);
    let stem = base_name
        .strip_suffix(&format!(".{safe_ext}"))
        .unwrap_or(&base_name);

    let first = dir.join(&base_name);
    if !first.exists() && !part_path_for(&first).exists() {
        return first;
    }
    for n in 1..=999u32 {
        let candidate = dir.join(format!("{stem} ({n}).{safe_ext}"));
        if !candidate.exists() && !part_path_for(&candidate).exists() {
            return candidate;
        }
    }
    dir.join(format!("{stem}_{}.{safe_ext}", now_unix_secs()))
}

/// Returns the `.part` atomic staging path corresponding to `final_path`.
pub fn part_path_for(final_path: &Path) -> PathBuf {
    let mut os = final_path.as_os_str().to_os_string();
    os.push(".part");
    PathBuf::from(os)
}

/// Lists all tracked download tasks (newest first).
pub fn list_download_tasks() -> Vec<DownloadTaskSnapshot> {
    let guard = DOWNLOAD_TASKS
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let mut out: Vec<DownloadTaskSnapshot> = guard.iter().map(|e| e.snapshot.clone()).collect();
    out.reverse();
    out
}

/// Replaces task list (test/proof-shot helper only).
pub fn set_tasks_for_preview(tasks: Vec<DownloadTaskSnapshot>) {
    let mut guard = DOWNLOAD_TASKS
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    guard.clear();
    for snap in tasks {
        guard.push(ManagedTaskEntry {
            snapshot: snap,
            cancel: Arc::new(AtomicBool::new(false)),
            spec: DownloadStreamSpec::Resolved(ResolvedAudioStream::default()),
            tag_config: None,
        });
    }
    bump_rev();
}

/// Cancels an active or queued download task by `task_id`.
pub fn cancel_download_task(task_id: u64) -> bool {
    let mut guard = DOWNLOAD_TASKS
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if let Some(entry) = guard.iter_mut().find(|e| e.snapshot.task_id == task_id) {
        entry.cancel.store(true, Ordering::Release);
        if matches!(entry.snapshot.status, DownloadTaskStatus::Queued) {
            entry.snapshot.status = DownloadTaskStatus::Cancelled;
        }
        bump_rev();
        return true;
    }
    false
}

/// Clears finished (`Completed`, `Failed`, `Cancelled`) entries from the queue view.
pub fn clear_finished_downloads() -> usize {
    let mut guard = DOWNLOAD_TASKS
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let before = guard.len();
    guard.retain(|e| e.snapshot.status.is_active());
    let removed = before.saturating_sub(guard.len());
    if removed > 0 {
        bump_rev();
    }
    removed
}

fn update_task_status_ex(
    task_id: u64,
    status: DownloadTaskStatus,
    file_name: Option<String>,
    tag_note: Option<Option<String>>,
) {
    let mut guard = DOWNLOAD_TASKS
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if let Some(entry) = guard.iter_mut().find(|e| e.snapshot.task_id == task_id) {
        entry.snapshot.status = status;
        if let Some(fname) = file_name {
            entry.snapshot.file_name = fname;
        }
        if let Some(note) = tag_note {
            entry.snapshot.tag_note = note;
        }
        bump_rev();
    }
}

fn update_task_status(
    task_id: u64,
    status: DownloadTaskStatus,
    file_name: Option<String>,
) {
    update_task_status_ex(task_id, status, file_name, None);
}

fn is_apple_music_candidate_track(track: &AgentTrackInput) -> bool {
    let id = track.id.trim();
    if id.starts_with("http://")
        || id.starts_with("https://")
        || id.starts_with("cs:")
        || id.starts_with("ne:")
        || id.starts_with("qq:")
        || id.starts_with("kg:")
        || id.starts_with("bili:")
        || id.starts_with("local:")
        || id.starts_with("webdav:")
        || id.starts_with("subsonic:")
        || id.starts_with("sp:")
        || id.starts_with(crate::am_import::AM_PENDING_ID_PREFIX)
        || matches!(
            track.kind.as_deref(),
            Some("ne-song" | "qq-song" | "kg-song" | "bili-audio")
        )
    {
        return false;
    }
    let adam_id = track.effective_adam_id_str().trim();
    !adam_id.is_empty() && adam_id.bytes().all(|b| b.is_ascii_digit())
}

enum AppleMusicDownloadAttempt {
    Downloaded((PathBuf, PathBuf)),
    Cancelled,
    Fallback(String),
}

async fn try_download_apple_music_native_to_part(
    track: &AgentTrackInput,
    target_dir: &Path,
    cancel: Arc<AtomicBool>,
    task_id: u64,
    notify: Arc<dyn Fn() + Send + Sync>,
) -> AppleMusicDownloadAttempt {
    if cancel.load(Ordering::Acquire) {
        return AppleMusicDownloadAttempt::Cancelled;
    }
    let adam_id = track.effective_adam_id_str().trim();
    let runtime = match crate::app_ui::native_am_login::shared_store_runtime() {
        Ok(rt) => rt,
        Err(e) => return AppleMusicDownloadAttempt::Fallback(e),
    };
    if let Err(e) = runtime.session_state_for(None).await {
        return AppleMusicDownloadAttempt::Fallback(e.user_message());
    }
    let ask = crate::app_ui::runtime_ctx::native_am_quality_ask_for_prefetch(&track.id);
    let stereo_fallback_ask = crate::am_native::engine::QualityAsk {
        level: ask.level,
        atmos: crate::am_native::engine::AtmosMode::Off,
        binaural: false,
    };
    let high_fallback_ask = crate::am_native::engine::QualityAsk {
        level: crate::am_native::engine::QualityLevel::High,
        atmos: crate::am_native::engine::AtmosMode::Off,
        binaural: false,
    };
    let resolved = match crate::am_native::store_playback::resolve_stream(
        &runtime, None, adam_id, ask,
    )
    .await
    {
        Ok(s) => s,
        Err(first_err)
            if ask.binaural
                || matches!(
                    ask.level,
                    crate::am_native::engine::QualityLevel::Lossless
                        | crate::am_native::engine::QualityLevel::HiRes
                ) =>
        {
            match crate::am_native::store_playback::resolve_stream(
                &runtime,
                None,
                adam_id,
                stereo_fallback_ask,
            )
            .await
            {
                Ok(s) => s,
                Err(_) => return AppleMusicDownloadAttempt::Fallback(first_err.user_message()),
            }
        }
        Err(e) => return AppleMusicDownloadAttempt::Fallback(e.user_message()),
    };
    if cancel.load(Ordering::Acquire) {
        return AppleMusicDownloadAttempt::Cancelled;
    }
    let cache_dir = crate::paths::stream_cache_dir().join("native_am");
    let song_cache = crate::am_native::cache::SongCache::new(cache_dir, 1024 * 1024 * 1024);
    let cancel_flag = Arc::clone(&cancel);
    let cancel_cb: Arc<dyn Fn() -> bool + Send + Sync> =
        Arc::new(move || cancel_flag.load(Ordering::Acquire));

    let cached_path = match crate::am_native::store_playback::download_to_cache(
        &runtime,
        None,
        &resolved,
        &song_cache,
        Some(Arc::clone(&cancel_cb)),
    )
    .await
    {
        Ok((path, _meta)) => path,
        Err(first_err) => {
            if cancel.load(Ordering::Acquire) {
                return AppleMusicDownloadAttempt::Cancelled;
            }
            let can_fallback = matches!(
                resolved.audio_codec,
                crate::am_native::hls::AudioCodec::Alac
                    | crate::am_native::hls::AudioCodec::Ec3
                    | crate::am_native::hls::AudioCodec::Ac3
            );
            if !can_fallback {
                return AppleMusicDownloadAttempt::Fallback(first_err.user_message());
            }
            let fb_ask = if matches!(
                resolved.audio_codec,
                crate::am_native::hls::AudioCodec::Ec3 | crate::am_native::hls::AudioCodec::Ac3
            ) {
                stereo_fallback_ask
            } else {
                high_fallback_ask
            };
            let fb_stream = match crate::am_native::store_playback::resolve_stream(
                &runtime, None, adam_id, fb_ask,
            )
            .await
            {
                Ok(s) => s,
                Err(_) => return AppleMusicDownloadAttempt::Fallback(first_err.user_message()),
            };
            match crate::am_native::store_playback::download_to_cache(
                &runtime,
                None,
                &fb_stream,
                &song_cache,
                Some(cancel_cb),
            )
            .await
            {
                Ok((path, _meta)) => path,
                Err(e) => {
                    if cancel.load(Ordering::Acquire) {
                        return AppleMusicDownloadAttempt::Cancelled;
                    }
                    return AppleMusicDownloadAttempt::Fallback(e.user_message());
                }
            }
        }
    };
    if cancel.load(Ordering::Acquire) {
        return AppleMusicDownloadAttempt::Cancelled;
    }
    if let Err(e) = fs::create_dir_all(target_dir) {
        return AppleMusicDownloadAttempt::Fallback(format!("无法创建下载目录: {e}"));
    }
    let final_path = allocate_unique_download_path(target_dir, &track.artist_name, &track.name, "m4a");
    let part_path = part_path_for(&final_path);
    let src_copy = cached_path;
    let dst_copy = part_path.clone();
    let copy_res = tokio::task::spawn_blocking(move || fs::copy(&src_copy, &dst_copy)).await;
    match copy_res {
        Ok(Ok(bytes)) if bytes > 0 => {
            update_task_status(
                task_id,
                DownloadTaskStatus::Downloading {
                    received_bytes: bytes,
                    total_bytes: Some(bytes),
                },
                None,
            );
            notify();
            AppleMusicDownloadAttempt::Downloaded((part_path, final_path))
        }
        Ok(Ok(_)) => {
            let _ = fs::remove_file(&part_path);
            AppleMusicDownloadAttempt::Fallback("解密后的音频为空".to_string())
        }
        Ok(Err(e)) => {
            let _ = fs::remove_file(&part_path);
            AppleMusicDownloadAttempt::Fallback(format!("写入本地文件失败: {e}"))
        }
        Err(e) => {
            let _ = fs::remove_file(&part_path);
            AppleMusicDownloadAttempt::Fallback(format!("复制音频缓存失败: {e}"))
        }
    }
}

/// Resolves a direct stream for any supported track backend (`cs:`, `ne:`, `qq:`, `bili:`, or `http(s)://`).
async fn resolve_download_stream(
    track: &AgentTrackInput,
    spec: &DownloadStreamSpec,
) -> Result<ResolvedAudioStream, String> {
    match spec {
        DownloadStreamSpec::Resolved(stream) => Ok(stream.clone()),
        DownloadStreamSpec::ResolveByTrack {
            quality,
            netease_cookie,
            netease_quality,
            qq_cookie,
            qq_quality,
            kugou_cookie,
            kugou_quality,
            bili_cookie,
            bili_quality,
            bili_cdn_pref,
            bili_prefer_dolby,
        } => {
            let id = track.id.trim();
            if id.starts_with("http://") || id.starts_with("https://") {
                let _ = super::js_runtime::validate_http_url(id)?;
                return Ok(ResolvedAudioStream {
                    url: id.to_string(),
                    file_ext: "mp3".to_string(),
                    quality_label: quality.clone(),
                    ..Default::default()
                });
            }
            if id.starts_with("cs:") {
                return super::resolve_track_stream_for_download(track, quality).await;
            }
            if id.starts_with("ne:") || track.kind.as_deref() == Some("ne-song") {
                match crate::netease_api::resolve_song_stream(
                    id,
                    *netease_quality,
                    netease_cookie.as_deref(),
                )
                .await
                {
                    Ok(s) if !s.is_trial => return Ok(s),
                    Ok(_) => {
                        if let Ok(cs) =
                            super::resolve_track_stream_for_download(track, quality).await
                        {
                            return Ok(cs);
                        }
                        let ne_acc = crate::netease_api::inspect_ne_track_access(track);
                        if ne_acc.is_paid_album {
                            return Err(
                                "该歌曲为网易云付费数字专辑，当前账号未购买，无法下载完整音频"
                                    .to_string(),
                            );
                        }
                        return Err(
                            "该歌曲需要网易云黑胶 VIP 会员，当前账号未开通会员，无法下载完整音频（请在设置中登录黑胶 VIP 账号）"
                                .to_string(),
                        );
                    }
                    Err(e) => {
                        if let Ok(cs) =
                            super::resolve_track_stream_for_download(track, quality).await
                        {
                            return Ok(cs);
                        }
                        let dl_err = e.replace("无法播放", "无法下载");
                        if dl_err.contains("暂无法从网易云获取音频链接") {
                            let ne_acc = crate::netease_api::inspect_ne_track_access(track);
                            if let Some(reason) = ne_acc.download_blocked_reason(&track.name) {
                                return Err(reason);
                            }
                        }
                        return Err(dl_err);
                    }
                }
            }
            if id.starts_with("qq:") || track.kind.as_deref() == Some("qq-song") {
                match crate::qq_api::resolve_song_stream(
                    id,
                    track.catalog_id.as_deref(),
                    *qq_quality,
                    qq_cookie.as_deref(),
                )
                .await
                {
                    Ok(s) if !s.is_trial => return Ok(s),
                    Ok(trial_stream) => {
                        if let Ok(cs) =
                            super::resolve_track_stream_for_download(track, quality).await
                        {
                            return Ok(cs);
                        }
                        return Ok(trial_stream);
                    }
                    Err(e) => {
                        if let Ok(cs) =
                            super::resolve_track_stream_for_download(track, quality).await
                        {
                            return Ok(cs);
                        }
                        return Err(e);
                    }
                }
            }
            if id.starts_with("kg:") || track.kind.as_deref() == Some("kg-song") {
                return crate::kugou_api::resolve_song_stream(
                    id,
                    track.catalog_id.as_deref(),
                    *kugou_quality,
                    kugou_cookie.as_deref(),
                )
                .await;
            }
            if id.starts_with("bili:") || track.kind.as_deref() == Some("bili-audio") {
                let opts = crate::bilibili_api::BiliStreamResolveOpts {
                    quality: *bili_quality,
                    cdn_pref: *bili_cdn_pref,
                    prefer_dolby: *bili_prefer_dolby,
                };
                return crate::bilibili_api::resolve_audio_stream_with_opts(
                    id,
                    bili_cookie.as_deref(),
                    opts,
                )
                .await;
            }
            // Fallback: try active custom JS source if enabled
            super::resolve_track_stream_for_download(track, quality)
                .await
                .map_err(|_| "当前曲目暂不支持直接下载（请切换至自定义音源 / 网易云 / QQ / B 站）".to_string())
        }
    }
}

/// Streams `stream` into a `.part` staging file inside `target_dir`, returning `(part_path, final_path)`
/// so callers can perform post-download tagging before the atomic rename.
async fn download_stream_to_part<F>(
    stream: &ResolvedAudioStream,
    artist: &str,
    title: &str,
    target_dir: &Path,
    cancel: Arc<AtomicBool>,
    mut on_progress: F,
) -> Result<(PathBuf, PathBuf), String>
where
    F: FnMut(u64, Option<u64>),
{
    if cancel.load(Ordering::Acquire) {
        return Err("CANCELLED".to_string());
    }
    let parsed_url = super::js_runtime::validate_http_url(&stream.url)?;
    fs::create_dir_all(target_dir).map_err(|e| format!("无法创建下载目录: {e}"))?;

    let ext = if !stream.file_ext.trim().is_empty() {
        sanitize_audio_ext(&stream.file_ext)
    } else {
        let low_path = parsed_url.path().to_ascii_lowercase();
        let inferred = low_path
            .rsplit('.')
            .next()
            .unwrap_or("mp3");
        sanitize_audio_ext(inferred)
    };
    let final_path = allocate_unique_download_path(target_dir, artist, title, &ext);
    let part_path = part_path_for(&final_path);

    let mut candidate_urls: Vec<reqwest::Url> = Vec::with_capacity(1 + stream.fallback_urls.len());
    candidate_urls.push(parsed_url);
    for raw_fb in &stream.fallback_urls {
        if let Ok(u) = super::js_runtime::validate_http_url(raw_fb) {
            if !candidate_urls.iter().any(|existing| existing == &u) {
                candidate_urls.push(u);
            }
        }
    }

    let apply_headers = |mut req: reqwest::RequestBuilder| {
        if !stream.referer.trim().is_empty() {
            req = req.header(reqwest::header::REFERER, stream.referer.trim());
        }
        if let Some(ref cookie) = stream.cookie {
            if !cookie.trim().is_empty() {
                req = req.header(reqwest::header::COOKIE, cookie.trim());
            }
        }
        let mut seen_headers: HashMap<String, ()> = HashMap::new();
        for (k, v) in &stream.extra_headers {
            let key = k.trim();
            if key.is_empty() || seen_headers.contains_key(&key.to_ascii_lowercase()) {
                continue;
            }
            seen_headers.insert(key.to_ascii_lowercase(), ());
            if let (Ok(hn), Ok(hv)) = (
                reqwest::header::HeaderName::from_bytes(key.as_bytes()),
                reqwest::header::HeaderValue::from_str(v),
            ) {
                req = req.header(hn, hv);
            }
        }
        req
    };

    let mut resp_opt: Option<reqwest::Response> = None;
    let mut last_err = String::new();
    for (idx, cand_url) in candidate_urls.iter().enumerate() {
        if cancel.load(Ordering::Acquire) {
            return Err("CANCELLED".to_string());
        }
        let is_loopback = cand_url
            .host_str()
            .is_some_and(|h| h.eq_ignore_ascii_case("localhost") || h == "127.0.0.1" || h == "[::1]");
        let primary_client = if is_loopback {
            crate::http_client::local_cdp()
        } else {
            crate::http_client::long_transfer()
        };
        let host = cand_url.host_str().unwrap_or("").to_string();
        let send_res = match apply_headers(primary_client.get(cand_url.clone())).send().await {
            Ok(resp) => Ok(resp),
            Err(first_err) if !is_loopback => {
                crate::logger::warn(
                    "download",
                    &format!("primary download connect failed host={host}: {first_err}; retrying compat"),
                );
                if cancel.load(Ordering::Acquire) {
                    return Err("CANCELLED".to_string());
                }
                apply_headers(crate::http_client::cdn_media_compat().get(cand_url.clone()))
                    .send()
                    .await
            }
            Err(e) => Err(e),
        };
        match send_res {
            Ok(resp) if resp.status().is_success() => {
                resp_opt = Some(resp);
                break;
            }
            Ok(resp) => {
                let code = resp.status().as_u16();
                last_err = format!("下载失败：HTTP {code}");
                let retryable = code == 403 || code == 404 || code == 410 || code >= 500;
                if !retryable || idx + 1 >= candidate_urls.len() {
                    return Err(last_err);
                }
            }
            Err(e) => {
                crate::logger::warn(
                    "download",
                    &format!("download connect failed host={host}: {e}"),
                );
                last_err = if host.is_empty() {
                    format!("连接音频流失败: {e}")
                } else {
                    format!("连接音频流失败: {host}")
                };
                if idx + 1 >= candidate_urls.len() {
                    return Err(last_err);
                }
            }
        }
    }
    let mut resp = resp_opt.ok_or(last_err)?;
    let total_bytes = resp.content_length();
    on_progress(0, total_bytes);

    let raw_file = fs::File::create(&part_path)
        .map_err(|e| format!("创建临时下载文件失败: {e}"))?;
    let mut file = BufWriter::with_capacity(64 * 1024, raw_file);

    let mut received: u64 = 0;
    let write_res: Result<(), String> = async {
        while let Some(chunk) = resp
            .chunk()
            .await
            .map_err(|e| format!("下载数据中断: {e}"))?
        {
            if cancel.load(Ordering::Acquire) {
                return Err("CANCELLED".to_string());
            }
            crate::perf_monitor::record_net_rx(chunk.len() as u64);
            file.write_all(&chunk)
                .map_err(|e| format!("写入本地文件失败: {e}"))?;
            received = received.saturating_add(chunk.len() as u64);
            on_progress(received, total_bytes);
        }
        file.flush()
            .map_err(|e| format!("刷新文件缓冲失败: {e}"))?;
        Ok(())
    }
    .await;

    // Close file handle before tagging, rename, or cleanup (required on Windows!)
    drop(file);

    if let Err(err) = write_res {
        let _ = fs::remove_file(&part_path);
        return Err(err);
    }
    if received == 0 {
        let _ = fs::remove_file(&part_path);
        return Err("下载内容为空（0 字节）".to_string());
    }
    if cancel.load(Ordering::Acquire) {
        let _ = fs::remove_file(&part_path);
        return Err("CANCELLED".to_string());
    }

    Ok((part_path, final_path))
}

/// Streams `stream` to `target_dir/<Artist> - <Title>.<ext>` via a `.part` temp file + atomic rename,
/// invoking `on_progress(received_bytes, total_bytes)` on every chunk and honoring `cancel`.
pub async fn download_stream_to_dir<F>(
    stream: &ResolvedAudioStream,
    artist: &str,
    title: &str,
    target_dir: &Path,
    cancel: Arc<AtomicBool>,
    on_progress: F,
) -> Result<PathBuf, String>
where
    F: FnMut(u64, Option<u64>),
{
    let (part_path, final_path) =
        download_stream_to_part(stream, artist, title, target_dir, cancel, on_progress).await?;
    fs::rename(&part_path, &final_path).map_err(|e| {
        let _ = fs::remove_file(&part_path);
        format!("完成下载后重命名文件失败: {e}")
    })?;
    Ok(final_path)
}

/// Enqueues a track download task onto `rt_handle`, enforcing max 2 concurrent downloads and
/// invoking `on_notify()` whenever task status or chunk progress updates.
pub fn enqueue_download_task<N>(
    rt_handle: &tokio::runtime::Handle,
    track: AgentTrackInput,
    target_dir: PathBuf,
    quality: String,
    spec: DownloadStreamSpec,
    on_notify: N,
) -> DownloadTaskSnapshot
where
    N: Fn() + Send + Sync + 'static,
{
    enqueue_download_task_with_tags(rt_handle, track, target_dir, quality, spec, None, on_notify)
}

/// Enqueues a track download task with optional post-download embedded tagging and `.lrc` export.
/// Tagging runs on the `.part` file before atomic rename and is best-effort so a metadata/network
/// issue never discards a successfully downloaded audio file.
pub fn enqueue_download_task_with_tags<N>(
    rt_handle: &tokio::runtime::Handle,
    track: AgentTrackInput,
    target_dir: PathBuf,
    quality: String,
    spec: DownloadStreamSpec,
    tag_config: Option<crate::audio_tags::DownloadTagConfig>,
    on_notify: N,
) -> DownloadTaskSnapshot
where
    N: Fn() + Send + Sync + 'static,
{
    let task_id = NEXT_DOWNLOAD_TASK_ID.fetch_add(1, Ordering::AcqRel);
    let initial_name = build_sanitized_track_filename(&track.artist_name, &track.name, "mp3");
    let snapshot = DownloadTaskSnapshot {
        task_id,
        track: track.clone(),
        quality: quality.clone(),
        target_dir: target_dir.to_string_lossy().to_string(),
        file_name: initial_name,
        status: DownloadTaskStatus::Queued,
        tag_note: None,
        created_at_unix: now_unix_secs(),
    };
    let cancel = Arc::new(AtomicBool::new(false));
    {
        let mut guard = DOWNLOAD_TASKS
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        guard.push(ManagedTaskEntry {
            snapshot: snapshot.clone(),
            cancel: Arc::clone(&cancel),
            spec: spec.clone(),
            tag_config: tag_config.clone(),
        });
        // Keep queue list bounded at 64 entries (evicting oldest non-active entries first)
        while guard.len() > 64 {
            if let Some(pos) = guard.iter().position(|e| !e.snapshot.status.is_active()) {
                guard.remove(pos);
            } else {
                break;
            }
        }
        bump_rev();
    }

    let notify = Arc::new(on_notify);
    notify();

    rt_handle.spawn(async move {
        let permit = match Arc::clone(&DOWNLOAD_SEMAPHORE).acquire_owned().await {
            Ok(p) => p,
            Err(_) => {
                update_task_status(
                    task_id,
                    DownloadTaskStatus::Failed {
                        error: "下载调度队列不可用".to_string(),
                    },
                    None,
                );
                notify();
                return;
            }
        };
        let _permit = permit;
        if cancel.load(Ordering::Acquire) {
            update_task_status(task_id, DownloadTaskStatus::Cancelled, None);
            notify();
            return;
        }

        update_task_status(
            task_id,
            DownloadTaskStatus::Downloading {
                received_bytes: 0,
                total_bytes: None,
            },
            None,
        );
        notify();

        let is_am_track = matches!(&spec, DownloadStreamSpec::ResolveByTrack { .. })
            && is_apple_music_candidate_track(&track);
        let part_res: Result<(PathBuf, PathBuf), String> = if is_am_track {
            match try_download_apple_music_native_to_part(
                &track,
                &target_dir,
                Arc::clone(&cancel),
                task_id,
                Arc::clone(&notify) as Arc<dyn Fn() + Send + Sync>,
            )
            .await
            {
                AppleMusicDownloadAttempt::Downloaded(pair) => Ok(pair),
                AppleMusicDownloadAttempt::Cancelled => Err("CANCELLED".to_string()),
                AppleMusicDownloadAttempt::Fallback(_reason) => {
                    match super::try_resolve_with_active_custom_source(&track, &quality).await {
                        Ok(stream) => {
                            let mut last_notify =
                                std::time::Instant::now() - std::time::Duration::from_secs(1);
                            let notify_prog = Arc::clone(&notify);
                            download_stream_to_part(
                                &stream,
                                &track.artist_name,
                                &track.name,
                                &target_dir,
                                Arc::clone(&cancel),
                                move |received, total| {
                                    let now = std::time::Instant::now();
                                    let is_done = total.is_some_and(|t| received >= t);
                                    if received == 0
                                        || is_done
                                        || now.duration_since(last_notify)
                                            >= std::time::Duration::from_millis(60)
                                    {
                                        last_notify = now;
                                        update_task_status(
                                            task_id,
                                            DownloadTaskStatus::Downloading {
                                                received_bytes: received,
                                                total_bytes: total,
                                            },
                                            None,
                                        );
                                        notify_prog();
                                    }
                                },
                            )
                            .await
                        }
                        Err(_) => Err(
                            "下载 Apple Music 歌曲需先在设置中登录 Apple Music 网页版账号，或启用自定义音源"
                                .to_string(),
                        ),
                    }
                }
            }
        } else {
            let stream = match resolve_download_stream(&track, &spec).await {
                Ok(s) => s,
                Err(err) => {
                    update_task_status(
                        task_id,
                        DownloadTaskStatus::Failed { error: err },
                        None,
                    );
                    notify();
                    return;
                }
            };

            let mut last_notify = std::time::Instant::now() - std::time::Duration::from_secs(1);
            let notify_prog = Arc::clone(&notify);
            download_stream_to_part(
                &stream,
                &track.artist_name,
                &track.name,
                &target_dir,
                Arc::clone(&cancel),
                move |received, total| {
                    let now = std::time::Instant::now();
                    let is_done = total.is_some_and(|t| received >= t);
                    if received == 0
                        || is_done
                        || now.duration_since(last_notify) >= std::time::Duration::from_millis(60)
                    {
                        last_notify = now;
                        update_task_status(
                            task_id,
                            DownloadTaskStatus::Downloading {
                                received_bytes: received,
                                total_bytes: total,
                            },
                            None,
                        );
                        notify_prog();
                    }
                },
            )
            .await
        };

        let (part_path, final_path) = match part_res {
            Ok(pair) => pair,
            Err(e) if e == "CANCELLED" => {
                update_task_status(task_id, DownloadTaskStatus::Cancelled, None);
                notify();
                return;
            }
            Err(error) => {
                update_task_status(task_id, DownloadTaskStatus::Failed { error }, None);
                notify();
                return;
            }
        };

        let mut tag_outcome = crate::audio_tags::TagWriteOutcome::default();
        let mut pending_sidecar_lrc: Option<String> = None;
        if let Some(ref cfg) = tag_config {
            if cfg.needs_any_work() {
                if cancel.load(Ordering::Acquire) {
                    let _ = fs::remove_file(&part_path);
                    update_task_status(task_id, DownloadTaskStatus::Cancelled, None);
                    notify();
                    return;
                }
                update_task_status(task_id, DownloadTaskStatus::Tagging, None);
                notify();
                match crate::audio_tags::enrich_staged_audio_file(&part_path, &track, cfg, false)
                    .await
                {
                    Ok((outcome, sidecar_lrc)) => {
                        tag_outcome = outcome;
                        pending_sidecar_lrc = sidecar_lrc;
                    }
                    Err(err) => {
                        crate::logger::warn(
                            "DOWNLOAD",
                            &format!("post-download tag embed skipped for '{}': {err}", track.name),
                        );
                    }
                }
            }
        }

        if cancel.load(Ordering::Acquire) {
            let _ = fs::remove_file(&part_path);
            update_task_status(task_id, DownloadTaskStatus::Cancelled, None);
            notify();
            return;
        }

        match fs::rename(&part_path, &final_path) {
            Ok(()) => {
                if let Some(ref lrc_text) = pending_sidecar_lrc {
                    match crate::audio_tags::write_sidecar_lrc(&final_path, lrc_text) {
                        Ok(lrc_path) => tag_outcome.wrote_lrc_path = Some(lrc_path),
                        Err(err) => {
                            crate::logger::warn(
                                "DOWNLOAD",
                                &format!("sidecar .lrc export skipped for '{}': {err}", track.name),
                            );
                        }
                    }
                }
                let fname = final_path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .map(|s| s.to_string());
                let badge = crate::audio_tags::format_tag_outcome_badge(&tag_outcome);
                update_task_status_ex(
                    task_id,
                    DownloadTaskStatus::Completed {
                        path: final_path.to_string_lossy().to_string(),
                    },
                    fname,
                    Some(badge),
                );
            }
            Err(e) => {
                let _ = fs::remove_file(&part_path);
                update_task_status(
                    task_id,
                    DownloadTaskStatus::Failed {
                        error: format!("完成下载后重命名文件失败: {e}"),
                    },
                    None,
                );
            }
        }
        notify();
    });

    snapshot
}

/// Retries an existing failed/cancelled download task by `task_id`.
pub fn retry_download_task<N>(
    rt_handle: &tokio::runtime::Handle,
    task_id: u64,
    on_notify: N,
) -> Option<DownloadTaskSnapshot>
where
    N: Fn() + Send + Sync + 'static,
{
    let cloned = {
        let guard = DOWNLOAD_TASKS
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        guard
            .iter()
            .find(|e| e.snapshot.task_id == task_id && !e.snapshot.status.is_active())
            .map(|e| {
                (
                    e.snapshot.track.clone(),
                    PathBuf::from(&e.snapshot.target_dir),
                    e.snapshot.quality.clone(),
                    e.spec.clone(),
                    e.tag_config.clone(),
                )
            })
    }?;
    Some(enqueue_download_task_with_tags(
        rt_handle, cloned.0, cloned.1, cloned.2, cloned.3, cloned.4, on_notify,
    ))
}

/// Opens the configured track download directory in Windows Explorer (creates it if absent).
pub fn open_download_directory(configured: &str) -> Result<String, String> {
    let dir = resolve_download_dir(configured);
    let _ = std::fs::create_dir_all(&dir);
    #[cfg(target_os = "windows")]
    {
        if !crate::paths::is_test_sandbox() {
            std::process::Command::new("explorer.exe")
                .arg(&dir)
                .spawn()
                .map_err(|e| format!("打开下载目录失败: {e}"))?;
        }
        Ok(dir.to_string_lossy().to_string())
    }
    #[cfg(not(target_os = "windows"))]
    {
        Err("仅支持 Windows 平台".to_string())
    }
}

#[cfg(test)]
mod am_download_tests {
    use super::*;

    fn mk_track(id: &str, catalog_id: Option<&str>, kind: Option<&str>) -> AgentTrackInput {
        AgentTrackInput {
            id: id.to_string(),
            catalog_id: catalog_id.map(str::to_string),
            kind: kind.map(str::to_string),
            name: "Track".to_string(),
            artist_name: "Artist".to_string(),
            ..Default::default()
        }
    }

    #[test]
    fn apple_music_candidate_filter_accepts_only_numeric_am_ids() {
        assert!(is_apple_music_candidate_track(&mk_track("1440857781", None, Some("songs"))));
        assert!(is_apple_music_candidate_track(&mk_track("i.abc123", Some("1440857781"), Some("library-songs"))));
        assert!(!is_apple_music_candidate_track(&mk_track("i.abc123", None, Some("library-songs"))));
        assert!(!is_apple_music_candidate_track(&mk_track("ne:12345", None, Some("ne-song"))));
        assert!(!is_apple_music_candidate_track(&mk_track("12345", None, Some("ne-song"))));
        assert!(!is_apple_music_candidate_track(&mk_track("qq:001", None, Some("qq-song"))));
        assert!(!is_apple_music_candidate_track(&mk_track("kg:abc", None, Some("kg-song"))));
        assert!(!is_apple_music_candidate_track(&mk_track("bili:BV1", None, Some("bili-audio"))));
        assert!(!is_apple_music_candidate_track(&mk_track("local:C:\\a.flac", None, None)));
        assert!(!is_apple_music_candidate_track(&mk_track("webdav:a.flac", None, None)));
        assert!(!is_apple_music_candidate_track(&mk_track("subsonic:1", None, None)));
        assert!(!is_apple_music_candidate_track(&mk_track("cs:123", None, None)));
        assert!(!is_apple_music_candidate_track(&mk_track("https://example.com/a.mp3", None, None)));
        assert!(!is_apple_music_candidate_track(&mk_track("am-pending:123", None, None)));
    }
}
