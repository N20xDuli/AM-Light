//! Unified runtime context for cross-thread playback backend credentials, audio preferences,
//! active backend selectors, and disk persistence locks.
//!
//! Converges the previously scattered per-platform global `RwLock`/`Mutex` statics under
//! [`crate::sync_guard::TrackedMutex`] so the UI freeze watchdog can inspect lock ownership
//! lock-free and prevent unbounded deadlocks.

use crate::am_agent;
use crate::am_import;
use crate::audio_viz;
use crate::backends::{
    BackendFetchContext, BackendId, BilibiliCdnPref, BilibiliQuality, KuGouQuality, LocalNasSource,
    NetEaseQuality, PlaybackBackend, QQQuality, SpotifyQuality,
};
use crate::native_player;
use crate::spotify_player;
use crate::sync_guard::{TrackedGuard, TrackedMutex};
use once_cell::sync::Lazy;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU16, AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use super::AppSettings;

const DISK_LOCK_TIMEOUT: Duration = Duration::from_secs(15);

static ACTIVE_PLAYBACK_BACKEND: AtomicU16 = AtomicU16::new(0);
static ACTIVE_PLAYING_BACKEND: AtomicU16 = AtomicU16::new(0);

static AM_LOSSLESS_ENABLED: AtomicBool = AtomicBool::new(true);
static AM_STREAMING_QUALITY: AtomicI64 = AtomicI64::new(20);
static AM_ATMOS_SETTING: AtomicI64 = AtomicI64::new(10);
static AM_DOLBY_BINAURAL: AtomicBool = AtomicBool::new(false);
static AM_AAC_FALLBACK_PENDING: Mutex<Option<(String, Instant, bool)>> = Mutex::new(None);
static AM_AAC_FALLBACK_RECENT: Mutex<Option<(String, Instant)>> = Mutex::new(None);
static AM_AAC_FALLBACK_RETRY_GEN: AtomicU64 = AtomicU64::new(0);
/// Media-User-Token for the active native Apple ID, kept in memory only (the
/// authoritative copy lives in the native session store).
static NATIVE_AM_MEDIA_TOKEN: Mutex<Option<String>> = Mutex::new(None);
/// Incremented whenever the active Apple Music account/session is cleared or
/// switched; async account-scoped UI results capture it to drop stale replies.
static AM_ACCOUNT_EPOCH: AtomicU64 = AtomicU64::new(1);

pub(in crate::app_ui) fn am_account_epoch() -> u64 {
    AM_ACCOUNT_EPOCH.load(Ordering::Acquire)
}

pub(in crate::app_ui) fn bump_am_account_epoch() -> u64 {
    AM_ACCOUNT_EPOCH.fetch_add(1, Ordering::AcqRel) + 1
}

pub(in crate::app_ui) fn set_native_media_token(token: Option<String>) {
    let value = token.filter(|value| !value.trim().is_empty());
    *NATIVE_AM_MEDIA_TOKEN
        .lock()
        .unwrap_or_else(|poison| poison.into_inner()) = value;
}

pub(in crate::app_ui) fn native_media_token() -> Option<String> {
    NATIVE_AM_MEDIA_TOKEN
        .lock()
        .unwrap_or_else(|poison| poison.into_inner())
        .clone()
        .filter(|value| !value.trim().is_empty())
}

fn audio_prefs_snapshot_path() -> Option<PathBuf> {
    crate::paths::roaming_root().map(|root| root.join("native_audio_prefs.json"))
}

/// Loads the standalone audio-preference snapshot synchronously so playback
/// started immediately after launch uses the user's last quality selection
/// even before the AMP agent finishes its asynchronous prefs load.
pub(in crate::app_ui) fn load_saved_audio_prefs() -> Option<crate::viz_support::AudioPrefs> {
    let path = audio_prefs_snapshot_path()?;
    let raw = std::fs::read(path).ok()?;
    serde_json::from_slice::<crate::viz_support::AudioPrefs>(&raw)
        .ok()
        .map(|prefs| prefs.sanitized())
}

pub(in crate::app_ui) fn persist_audio_prefs(prefs: &crate::viz_support::AudioPrefs) {
    let Some(path) = audio_prefs_snapshot_path() else {
        return;
    };
    let Some(parent) = path.parent() else {
        return;
    };
    let _ = std::fs::create_dir_all(parent);
    let Ok(raw) = serde_json::to_vec(prefs) else {
        return;
    };
    let tmp = path.with_extension("json.tmp");
    if std::fs::write(&tmp, raw).is_ok() {
        let _ = std::fs::rename(&tmp, &path);
    }
}

/// Mirrors the audio preference snapshot into lock-free atomics so the native
/// Store stream resolver can build a `QualityAsk` from worker threads without
/// borrowing the UI state.
pub(in crate::app_ui) fn set_audio_prefs(prefs: &crate::viz_support::AudioPrefs) {
    AM_LOSSLESS_ENABLED.store(prefs.lossless_enabled, Ordering::Release);
    AM_STREAMING_QUALITY.store(prefs.streaming_audio_quality, Ordering::Release);
    AM_ATMOS_SETTING.store(prefs.dolby_atmos_setting, Ordering::Release);
}

pub(in crate::app_ui) fn native_am_quality_level_is_lossless() -> bool {
    AM_LOSSLESS_ENABLED.load(Ordering::Acquire)
        && AM_STREAMING_QUALITY.load(Ordering::Acquire) >= 15
}

fn arm_web_am_fallback(track_id: &str, stereo: bool) -> bool {
    let mut recent = AM_AAC_FALLBACK_RECENT
        .lock()
        .unwrap_or_else(|poison| poison.into_inner());
    if recent
        .as_ref()
        .is_some_and(|(id, at)| id == track_id && at.elapsed() < Duration::from_secs(15))
    {
        return false;
    }
    *recent = Some((track_id.to_string(), Instant::now()));
    *AM_AAC_FALLBACK_PENDING
        .lock()
        .unwrap_or_else(|poison| poison.into_inner()) =
        Some((track_id.to_string(), Instant::now(), stereo));
    true
}

/// Retry the failed Web track once at AAC quality (used when lossless decoding itself failed).
pub(in crate::app_ui) fn arm_web_am_aac_fallback(track_id: &str) -> bool {
    arm_web_am_fallback(track_id, false)
}

/// Retry the failed Web track once with stereo lossless/AAC at the user's chosen
/// quality (used when a Dolby Atmos/E-AC-3 variant failed).
pub(in crate::app_ui) fn arm_web_am_stereo_fallback(track_id: &str) -> bool {
    arm_web_am_fallback(track_id, true)
}

/// Removes a pending retry if the queue jump that would have used it failed.
pub(in crate::app_ui) fn disarm_web_am_aac_fallback(track_id: &str) {
    let mut pending = AM_AAC_FALLBACK_PENDING
        .lock()
        .unwrap_or_else(|poison| poison.into_inner());
    if pending.as_ref().is_some_and(|(id, _, _)| id == track_id) {
        *pending = None;
    }
}

pub(in crate::app_ui) fn set_dolby_binaural_enabled(enabled: bool) {
    AM_DOLBY_BINAURAL.store(enabled, Ordering::Release);
}

pub(in crate::app_ui) fn dolby_binaural_enabled() -> bool {
    AM_DOLBY_BINAURAL.load(Ordering::Acquire)
}

pub(in crate::app_ui) fn sync_dolby_output_mode(s: &AppSettings) {
    let mode = if !s.web_am_dolby_binaural {
        crate::dolby_binaural::DolbyOutputMode::Binaural
    } else if s.web_am_dolby_headphone_spatial {
        crate::dolby_binaural::DolbyOutputMode::HeadphoneSpatial
    } else if s.web_am_dolby_passthrough {
        crate::dolby_binaural::DolbyOutputMode::Passthrough
    } else if s.web_am_dolby_speaker_mode {
        crate::dolby_binaural::DolbyOutputMode::Speaker
    } else {
        crate::dolby_binaural::DolbyOutputMode::Binaural
    };
    crate::dolby_binaural::set_dolby_output_mode(mode);
}

pub(in crate::app_ui) fn mark_web_am_aac_fallback_retry_gen(gen: u64) {
    AM_AAC_FALLBACK_RETRY_GEN.store(gen, Ordering::Release);
}

pub(in crate::app_ui) fn is_web_am_aac_fallback_retry_gen(gen: u64) -> bool {
    gen != 0 && AM_AAC_FALLBACK_RETRY_GEN.load(Ordering::Acquire) == gen
}

fn native_am_quality_ask_internal(
    track_id: &str,
    consume_pending: bool,
) -> crate::am_native::engine::QualityAsk {
    let (use_fallback, stereo_fallback) = {
        let mut pending = AM_AAC_FALLBACK_PENDING
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        let expired = pending
            .as_ref()
            .is_some_and(|(_, at, _)| at.elapsed() > Duration::from_secs(15));
        if expired {
            *pending = None;
        }
        let matches = pending
            .as_ref()
            .is_some_and(|(id, _, _)| id == track_id);
        let stereo = pending.as_ref().is_some_and(|(_, _, stereo)| *stereo);
        if matches && consume_pending {
            *pending = None;
        }
        (matches, stereo)
    };
    if use_fallback && !stereo_fallback {
        return crate::am_native::engine::QualityAsk {
            level: crate::am_native::engine::QualityLevel::High,
            atmos: crate::am_native::engine::AtmosMode::Off,
            binaural: false,
        };
    }
    let prefs = crate::viz_support::AudioPrefs {
        lossless_enabled: AM_LOSSLESS_ENABLED.load(Ordering::Acquire),
        streaming_audio_quality: AM_STREAMING_QUALITY.load(Ordering::Acquire),
        dolby_atmos_setting: AM_ATMOS_SETTING.load(Ordering::Acquire),
        ..Default::default()
    };
    let mut ask = crate::am_native::engine::QualityAsk::from_audio_prefs(&prefs);
    if use_fallback {
        // Dolby variant failed: keep the user's lossless/hi-res preference but
        // request the ordinary stereo variants.
        ask.atmos = crate::am_native::engine::AtmosMode::Off;
        ask.binaural = false;
        return ask;
    }
    if AM_DOLBY_BINAURAL.load(Ordering::Acquire) {
        ask.binaural = true;
        // A user-requested binaural render needs the Dolby variant even when
        // the generic Atmos preset was left at off.
        ask.atmos = crate::am_native::engine::AtmosMode::Automatic;
    }
    ask
}

pub(in crate::app_ui) fn native_am_quality_ask_for_track(
    track_id: &str,
) -> crate::am_native::engine::QualityAsk {
    native_am_quality_ask_internal(track_id, true)
}

/// Prefetch must not consume a pending playback fallback for the track.
pub(crate) fn native_am_quality_ask_for_prefetch(
    track_id: &str,
) -> crate::am_native::engine::QualityAsk {
    native_am_quality_ask_internal(track_id, false)
}

/// Consolidated runtime credentials & quality preferences synchronized from [`AppSettings`].
///
/// Accessed exclusively through short-lived snapshots (never held across `.await` or I/O).
#[derive(Clone, Debug)]
pub(in crate::app_ui) struct BackendRuntimeContext {
    pub am_pending_paths: HashMap<String, PathBuf>,
    pub ne_cookie: String,
    pub ne_quality: NetEaseQuality,
    pub qq_cookie: String,
    pub qq_quality: QQQuality,
    pub kugou_cookie: String,
    pub kugou_quality: KuGouQuality,
    pub kugou_uid: u64,
    pub local_sources: Vec<LocalNasSource>,
    pub bili_cookie: String,
    pub bili_quality: BilibiliQuality,
    pub bili_cdn_pref: BilibiliCdnPref,
    pub bili_prefer_dolby: bool,
    pub spotify_token: String,
    pub spotify_quality: SpotifyQuality,
    pub custom_source_quality: String,
    pub custom_source_platform_qualities: std::collections::BTreeMap<String, String>,
}

impl Default for BackendRuntimeContext {
    fn default() -> Self {
        Self {
            am_pending_paths: HashMap::new(),
            ne_cookie: String::new(),
            ne_quality: NetEaseQuality::ExHigh,
            qq_cookie: String::new(),
            qq_quality: QQQuality::Mp3_320,
            kugou_cookie: String::new(),
            kugou_quality: KuGouQuality::Mp3_320,
            kugou_uid: 0,
            local_sources: Vec::new(),
            bili_cookie: String::new(),
            bili_quality: BilibiliQuality::High192k,
            bili_cdn_pref: BilibiliCdnPref::Auto,
            bili_prefer_dolby: false,
            spotify_token: String::new(),
            spotify_quality: SpotifyQuality::High256,
            custom_source_quality: "320k".to_string(),
            custom_source_platform_qualities: std::collections::BTreeMap::new(),
        }
    }
}

static BACKEND_RUNTIME_CTX: Lazy<TrackedMutex<BackendRuntimeContext>> = Lazy::new(|| {
    TrackedMutex::new(
        "app_ui::BACKEND_RUNTIME_CTX",
        BackendRuntimeContext::default(),
    )
});

static PENDING_SYNC_DISK_LOCK: Lazy<TrackedMutex<()>> =
    Lazy::new(|| TrackedMutex::new("app_ui::PENDING_SYNC_DISK", ()));

static VIRTUAL_PL_DISK_LOCK: Lazy<TrackedMutex<()>> =
    Lazy::new(|| TrackedMutex::new("app_ui::VIRTUAL_PL_DISK", ()));

#[inline]
fn with_ctx<R>(site: &'static str, f: impl FnOnce(&BackendRuntimeContext) -> R) -> Option<R> {
    BACKEND_RUNTIME_CTX
        .recover_poisoned_and_log(site)
        .ok()
        .map(|guard| f(&guard))
}

#[inline]
fn with_ctx_mut<R>(
    site: &'static str,
    f: impl FnOnce(&mut BackendRuntimeContext) -> R,
) -> Option<R> {
    BACKEND_RUNTIME_CTX
        .recover_poisoned_and_log(site)
        .ok()
        .map(|mut guard| f(&mut guard))
}

pub fn set_active_playback_backend_id(id: BackendId) {
    ACTIVE_PLAYBACK_BACKEND.store(id.raw(), Ordering::Release);
}

pub fn get_active_playback_backend_id() -> BackendId {
    BackendId(ACTIVE_PLAYBACK_BACKEND.load(Ordering::Acquire))
}

pub fn set_active_playing_backend_id(id: BackendId) {
    ACTIVE_PLAYING_BACKEND.store(id.raw(), Ordering::Release);
}

pub fn get_active_playing_backend_id() -> BackendId {
    BackendId(ACTIVE_PLAYING_BACKEND.load(Ordering::Acquire))
}

pub fn set_active_playback_backend(b: PlaybackBackend) {
    set_active_playback_backend_id(BackendId::from_builtin(b));
}

pub fn get_active_playback_backend() -> PlaybackBackend {
    get_active_playback_backend_id()
        .as_builtin()
        .unwrap_or(PlaybackBackend::CustomSource)
}

pub fn set_active_playing_backend(b: PlaybackBackend) {
    set_active_playing_backend_id(BackendId::from_builtin(b));
}

pub fn get_active_playing_backend() -> PlaybackBackend {
    get_active_playing_backend_id()
        .as_builtin()
        .unwrap_or(PlaybackBackend::CustomSource)
}

pub fn active_netease_cookie() -> Option<String> {
    with_ctx("runtime_ctx::active_netease_cookie", |c| {
        c.ne_cookie.clone()
    })
    .filter(|s| !s.trim().is_empty())
}

pub fn active_qq_cookie() -> Option<String> {
    with_ctx("runtime_ctx::active_qq_cookie", |c| c.qq_cookie.clone())
        .filter(|s| !s.trim().is_empty())
}

pub fn active_bili_cookie() -> Option<String> {
    with_ctx("runtime_ctx::active_bili_cookie", |c| c.bili_cookie.clone())
        .filter(|s| !s.trim().is_empty())
}

pub fn active_bili_cdn_pref() -> BilibiliCdnPref {
    with_ctx("runtime_ctx::active_bili_cdn_pref", |c| c.bili_cdn_pref)
        .unwrap_or(BilibiliCdnPref::Auto)
}

pub fn active_bili_prefer_dolby() -> bool {
    with_ctx("runtime_ctx::active_bili_prefer_dolby", |c| {
        c.bili_prefer_dolby
    })
    .unwrap_or(false)
}

pub fn active_spotify_quality() -> SpotifyQuality {
    with_ctx("runtime_ctx::active_spotify_quality", |c| c.spotify_quality)
        .unwrap_or(SpotifyQuality::High256)
}

pub fn sync_am_pending_runtime_paths(entries: &[am_import::AmPendingSyncEntry]) {
    let _ = with_ctx_mut("runtime_ctx::sync_am_pending_runtime_paths", |c| {
        c.am_pending_paths.clear();
        for e in entries {
            let trimmed = e.staged_path.trim();
            if !e.id.is_empty() && !trimmed.is_empty() {
                c.am_pending_paths
                    .insert(e.id.clone(), PathBuf::from(trimmed));
            }
        }
    });
}

pub(in crate::app_ui) fn am_pending_path(entry_id: &str) -> Option<PathBuf> {
    with_ctx("runtime_ctx::am_pending_path", |c| {
        c.am_pending_paths.get(entry_id).cloned()
    })
    .flatten()
}

pub(in crate::app_ui) fn local_sources_snapshot() -> Vec<LocalNasSource> {
    with_ctx("runtime_ctx::local_sources_snapshot", |c| {
        c.local_sources.clone()
    })
    .unwrap_or_default()
}

pub(in crate::app_ui) fn bili_stream_creds() -> (Option<String>, BilibiliQuality, BilibiliCdnPref, bool) {
    with_ctx("runtime_ctx::bili_stream_creds", |c| {
        let ck = if c.bili_cookie.is_empty() {
            None
        } else {
            Some(c.bili_cookie.clone())
        };
        (ck, c.bili_quality, c.bili_cdn_pref, c.bili_prefer_dolby)
    })
    .unwrap_or((
        None,
        BilibiliQuality::High192k,
        BilibiliCdnPref::Auto,
        false,
    ))
}

pub(in crate::app_ui) fn netease_stream_creds() -> (Option<String>, NetEaseQuality) {
    with_ctx("runtime_ctx::netease_stream_creds", |c| {
        let ck = if c.ne_cookie.is_empty() {
            None
        } else {
            Some(c.ne_cookie.clone())
        };
        (ck, c.ne_quality)
    })
    .unwrap_or((None, NetEaseQuality::ExHigh))
}

pub(in crate::app_ui) fn qq_stream_creds() -> (Option<String>, QQQuality) {
    with_ctx("runtime_ctx::qq_stream_creds", |c| {
        let ck = if c.qq_cookie.is_empty() {
            None
        } else {
            Some(c.qq_cookie.clone())
        };
        (ck, c.qq_quality)
    })
    .unwrap_or((None, QQQuality::Mp3_320))
}

pub(in crate::app_ui) fn kugou_stream_creds() -> (Option<String>, KuGouQuality) {
    with_ctx("runtime_ctx::kugou_stream_creds", |c| {
        let ck = if c.kugou_cookie.trim().is_empty() {
            None
        } else {
            Some(c.kugou_cookie.clone())
        };
        (ck, c.kugou_quality)
    })
    .unwrap_or((None, KuGouQuality::Mp3_320))
}

pub(in crate::app_ui) fn custom_source_quality_for_platform(platform: &str) -> String {
    with_ctx("runtime_ctx::custom_source_quality_for_platform", |c| {
        let canon = crate::custom_sources::canonical_platform_key(platform);
        if let Some((_, v)) = c
            .custom_source_platform_qualities
            .iter()
            .find(|(k, v)| {
                !v.trim().is_empty()
                    && (k.eq_ignore_ascii_case(platform.trim())
                        || crate::custom_sources::canonical_platform_key(k)
                            .eq_ignore_ascii_case(&canon))
            })
        {
            return v.trim().to_string();
        }
        let u = c.custom_source_quality.trim();
        if u.is_empty() {
            "320k".to_string()
        } else {
            u.to_string()
        }
    })
    .unwrap_or_else(|| "320k".to_string())
}

pub(in crate::app_ui) fn fetch_context_for(backend: PlaybackBackend) -> BackendFetchContext {
    with_ctx("runtime_ctx::fetch_context_for", |c| match backend {
        PlaybackBackend::NetEase => BackendFetchContext {
            cookie_or_token: (!c.ne_cookie.trim().is_empty()).then(|| c.ne_cookie.clone()),
            ..BackendFetchContext::default()
        },
        PlaybackBackend::QQMusic => BackendFetchContext {
            cookie_or_token: (!c.qq_cookie.trim().is_empty()).then(|| c.qq_cookie.clone()),
            ..BackendFetchContext::default()
        },
        PlaybackBackend::KuGou => BackendFetchContext {
            cookie_or_token: (!c.kugou_cookie.trim().is_empty()).then(|| c.kugou_cookie.clone()),
            uid: c.kugou_uid,
            ..BackendFetchContext::default()
        },
        PlaybackBackend::Bilibili => BackendFetchContext {
            cookie_or_token: (!c.bili_cookie.trim().is_empty()).then(|| c.bili_cookie.clone()),
            ..BackendFetchContext::default()
        },
        PlaybackBackend::Spotify => {
            let trimmed = c.spotify_token.trim();
            BackendFetchContext {
                cookie_or_token: (!trimmed.is_empty()).then(|| trimmed.to_string()),
                ..BackendFetchContext::default()
            }
        }
        PlaybackBackend::Local => BackendFetchContext {
            local_sources: c.local_sources.clone(),
            ..BackendFetchContext::default()
        },
        PlaybackBackend::AppleMusicNative
        | PlaybackBackend::AppleMusicWeb
        | PlaybackBackend::ApplePodcasts
        | PlaybackBackend::CustomSource
        | PlaybackBackend::ExternalSmtc => BackendFetchContext::default(),
    })
    .unwrap_or_default()
}

pub(in crate::app_ui) fn sync_backend_runtime_globals(s: &AppSettings) {
    set_active_playback_backend(s.playback_backend);
    AM_DOLBY_BINAURAL.store(s.web_am_dolby_binaural, Ordering::Release);
    sync_dolby_output_mode(s);
    crate::kugou_api::seed_device_identity(&s.kugou_dfid, &s.kugou_mid, &s.kugou_cookie);
    let _ = with_ctx_mut("runtime_ctx::sync_backend_runtime_globals", |c| {
        c.ne_cookie = s.netease_cookie.clone();
        c.ne_quality = s.netease_quality;
        c.qq_cookie = s.qq_cookie.clone();
        c.qq_quality = s.qq_quality;
        c.kugou_cookie = s.kugou_cookie.clone();
        c.kugou_quality = s.kugou_quality;
        c.kugou_uid = s.kugou_uid;
        c.local_sources = s.local_sources.clone();
        c.bili_cookie = s.bili_cookie.clone();
        c.bili_quality = s.bili_quality;
        c.bili_cdn_pref = s.bili_cdn_pref;
        c.bili_prefer_dolby = s.bili_prefer_dolby;
        c.spotify_token = s.spotify_token.clone();
        c.spotify_quality = s.spotify_quality;
        c.custom_source_quality = s.custom_source_quality.clone();
        c.custom_source_platform_qualities = s.custom_source_platform_qualities.clone();
    });
    let vol = if s.playback_volume.is_finite() {
        s.playback_volume.clamp(0.0, 1.0)
    } else {
        0.75
    };
    am_agent::set_saved_volume(vol);
    crate::native_player::set_bitperfect_enabled(s.local_bitperfect_enabled);
    native_player::set_saved_volume(vol);
    spotify_player::set_saved_volume(vol);
    crate::web_am_player::set_saved_volume(vol);
    spotify_player::set_quality(s.spotify_quality);
    if s.follow_system_default_output || s.preferred_output_device_id.trim().is_empty() {
        audio_viz::set_preferred_output_device_id(None);
    } else {
        audio_viz::set_preferred_output_device_id(Some(s.preferred_output_device_id.clone()));
    }
}

pub(in crate::app_ui) fn lock_pending_sync_disk(
    site: &'static str,
) -> Option<TrackedGuard<'static, ()>> {
    PENDING_SYNC_DISK_LOCK
        .recover_poisoned_timeout(DISK_LOCK_TIMEOUT, site)
        .ok()
}

pub(in crate::app_ui) fn lock_virtual_pl_disk(
    site: &'static str,
) -> Option<TrackedGuard<'static, ()>> {
    VIRTUAL_PL_DISK_LOCK
        .recover_poisoned_timeout(DISK_LOCK_TIMEOUT, site)
        .ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sync_guard;

    static QUALITY_TEST_LOCK: Mutex<()> = Mutex::new(());

    #[test]
    fn dolby_output_mode_sync_respects_master_and_modes() {
        let _guard = QUALITY_TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let previous = crate::dolby_binaural::dolby_output_mode();
        let mut s = AppSettings::default();
        s.web_am_dolby_binaural = true;
        s.web_am_dolby_speaker_mode = true;
        sync_dolby_output_mode(&s);
        assert_eq!(crate::dolby_binaural::dolby_output_mode(), crate::dolby_binaural::DolbyOutputMode::Speaker);
        s.web_am_dolby_speaker_mode = false;
        s.web_am_dolby_passthrough = true;
        sync_dolby_output_mode(&s);
        assert_eq!(crate::dolby_binaural::dolby_output_mode(), crate::dolby_binaural::DolbyOutputMode::Passthrough);
        s.web_am_dolby_passthrough = false;
        s.web_am_dolby_headphone_spatial = true;
        sync_dolby_output_mode(&s);
        assert_eq!(crate::dolby_binaural::dolby_output_mode(), crate::dolby_binaural::DolbyOutputMode::HeadphoneSpatial);
        s.web_am_dolby_binaural = false;
        sync_dolby_output_mode(&s);
        assert_eq!(crate::dolby_binaural::dolby_output_mode(), crate::dolby_binaural::DolbyOutputMode::Binaural);
        crate::dolby_binaural::set_dolby_output_mode(previous);
    }

    #[test]
    fn runtime_ctx_sync_roundtrip_and_tracked_mutex_telemetry() {
        let _guard = QUALITY_TEST_LOCK
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        let prev_be = get_active_playback_backend();
        let prev_ctx = with_ctx("test::snapshot_prev", |c| c.clone()).unwrap_or_default();

        let mut s = AppSettings::default();
        s.playback_backend = PlaybackBackend::Bilibili;
        s.netease_cookie = "MUSIC_U=ne_test".to_string();
        s.netease_quality = NetEaseQuality::Lossless;
        s.qq_cookie = "uin=12345; qm_keyst=qq_test".to_string();
        s.qq_quality = QQQuality::Flac;
        s.bili_cookie = "SESSDATA=bili_test".to_string();
        s.bili_quality = BilibiliQuality::HiResFlac;
        s.bili_cdn_pref = BilibiliCdnPref::Ali;
        s.bili_prefer_dolby = true;
        s.web_am_dolby_binaural = true;
        s.spotify_token = "  sp_token_123  ".to_string();
        s.spotify_quality = SpotifyQuality::Standard128;

        sync_backend_runtime_globals(&s);

        assert_eq!(get_active_playback_backend(), PlaybackBackend::Bilibili);
        assert_eq!(active_netease_cookie().as_deref(), Some("MUSIC_U=ne_test"));
        assert_eq!(
            active_qq_cookie().as_deref(),
            Some("uin=12345; qm_keyst=qq_test")
        );
        assert_eq!(active_bili_cookie().as_deref(), Some("SESSDATA=bili_test"));
        assert_eq!(active_bili_cdn_pref(), BilibiliCdnPref::Ali);
        assert!(active_bili_prefer_dolby());
        assert!(dolby_binaural_enabled());
        assert_eq!(active_spotify_quality(), SpotifyQuality::Standard128);

        assert_eq!(
            netease_stream_creds(),
            (Some("MUSIC_U=ne_test".to_string()), NetEaseQuality::Lossless)
        );
        assert_eq!(
            qq_stream_creds(),
            (
                Some("uin=12345; qm_keyst=qq_test".to_string()),
                QQQuality::Flac
            )
        );
        assert_eq!(
            bili_stream_creds(),
            (
                Some("SESSDATA=bili_test".to_string()),
                BilibiliQuality::HiResFlac,
                BilibiliCdnPref::Ali,
                true
            )
        );

        let sp_ctx = fetch_context_for(PlaybackBackend::Spotify);
        assert_eq!(sp_ctx.cookie_or_token.as_deref(), Some("sp_token_123"));
        let ne_ctx = fetch_context_for(PlaybackBackend::NetEase);
        assert_eq!(ne_ctx.cookie_or_token.as_deref(), Some("MUSIC_U=ne_test"));

        {
            let _g = BACKEND_RUNTIME_CTX
                .recover_poisoned_and_log("test::inspect_held_ctx")
                .expect("acquire BACKEND_RUNTIME_CTX");
            let held = sync_guard::snapshot_held_locks();
            assert!(
                held.iter().any(|h| h.name == "app_ui::BACKEND_RUNTIME_CTX"
                    && h.held_at == "test::inspect_held_ctx"),
                "BACKEND_RUNTIME_CTX must appear in lock-free watchdog telemetry while held"
            );
        }

        // Restore previous state so single-threaded sibling tests see clean defaults.
        set_active_playback_backend(prev_be);
        set_dolby_binaural_enabled(false);
        let _ = with_ctx_mut("test::restore_prev", |c| *c = prev_ctx);
    }

    #[test]
    fn disk_locks_report_watchdog_telemetry_and_release_cleanly() {
        {
            let _g1 = lock_pending_sync_disk("test::pending_sync_disk")
                .expect("acquire PENDING_SYNC_DISK");
            let _g2 = lock_virtual_pl_disk("test::virtual_pl_disk")
                .expect("acquire VIRTUAL_PL_DISK");
            let held = sync_guard::snapshot_held_locks();
            assert!(
                held.iter().any(|h| h.name == "app_ui::PENDING_SYNC_DISK"
                    && h.held_at == "test::pending_sync_disk"),
                "PENDING_SYNC_DISK must be visible in TrackedMutex registry"
            );
            assert!(
                held.iter().any(|h| h.name == "app_ui::VIRTUAL_PL_DISK"
                    && h.held_at == "test::virtual_pl_disk"),
                "VIRTUAL_PL_DISK must be visible in TrackedMutex registry"
            );
        }

        let after = sync_guard::snapshot_held_locks();
        assert!(!after.iter().any(|h| h.name == "app_ui::PENDING_SYNC_DISK"));
        assert!(!after.iter().any(|h| h.name == "app_ui::VIRTUAL_PL_DISK"));
    }

    #[test]
    fn runtime_ctx_backend_id_roundtrip_and_dynamic_fallback() {
        struct RestoreGuard {
            playback: BackendId,
            playing: BackendId,
        }
        impl Drop for RestoreGuard {
            fn drop(&mut self) {
                set_active_playback_backend_id(self.playback);
                set_active_playing_backend_id(self.playing);
            }
        }
        let _guard = RestoreGuard {
            playback: get_active_playback_backend_id(),
            playing: get_active_playing_backend_id(),
        };

        for b in PlaybackBackend::ALL {
            let id = BackendId::from_builtin(b);
            set_active_playback_backend_id(id);
            assert_eq!(get_active_playback_backend_id(), id);
            assert_eq!(get_active_playback_backend(), b);

            set_active_playing_backend(b);
            assert_eq!(get_active_playing_backend_id(), id);
            assert_eq!(get_active_playing_backend(), b);
        }

        for dyn_id in [BackendId(42), BackendId(1024), BackendId(u16::MAX)] {
            set_active_playback_backend_id(dyn_id);
            assert_eq!(get_active_playback_backend_id(), dyn_id);
            assert_eq!(get_active_playback_backend(), PlaybackBackend::CustomSource);

            set_active_playing_backend_id(dyn_id);
            assert_eq!(get_active_playing_backend_id(), dyn_id);
            assert_eq!(get_active_playing_backend(), PlaybackBackend::CustomSource);
        }
    }
    #[test]
    fn aac_fallback_pending_is_per_track_and_prefetch_peeks_only() {
        let _guard = QUALITY_TEST_LOCK
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        set_dolby_binaural_enabled(false);
        set_audio_prefs(&crate::viz_support::AudioPrefs::default());
        *AM_AAC_FALLBACK_PENDING.lock().unwrap() = None;
        *AM_AAC_FALLBACK_RECENT.lock().unwrap() = None;
        let track_a = "test_aac_fallback_track_a";
        let track_b = "test_aac_fallback_track_b";

        assert!(arm_web_am_aac_fallback(track_a));
        // Prefetch for the same track sees the pending fallback without consuming it.
        let prefetch = native_am_quality_ask_for_prefetch(track_a);
        assert_eq!(prefetch.level, crate::am_native::engine::QualityLevel::High);
        assert_eq!(prefetch.atmos, crate::am_native::engine::AtmosMode::Off);
        assert!(!prefetch.binaural);
        // A different track must not consume another track's pending fallback.
        let other = native_am_quality_ask_for_track(track_b);
        assert_eq!(other.level, crate::am_native::engine::QualityLevel::HiRes);
        // The real retry for track A consumes it once.
        let retry = native_am_quality_ask_for_track(track_a);
        assert_eq!(retry.level, crate::am_native::engine::QualityLevel::High);
        assert!(!retry.binaural);
        let normal = native_am_quality_ask_for_track(track_a);
        assert_eq!(normal.level, crate::am_native::engine::QualityLevel::HiRes);

        // Retry generation guard applies only to the exact failed playback generation.
        // Stereo fallback keeps the user's lossless/hi-res preference while
        // disabling Atmos/binaural, and disarm clears a failed jump's pending arm.
        set_dolby_binaural_enabled(true);
        let track_c = "test_aac_fallback_track_c";
        assert!(arm_web_am_stereo_fallback(track_c));
        let stereo = native_am_quality_ask_for_track(track_c);
        assert_eq!(stereo.level, crate::am_native::engine::QualityLevel::HiRes);
        assert_eq!(stereo.atmos, crate::am_native::engine::AtmosMode::Off);
        assert!(!stereo.binaural);
        let track_d = "test_aac_fallback_track_d";
        assert!(arm_web_am_aac_fallback(track_d));
        disarm_web_am_aac_fallback(track_d);
        let normal_d = native_am_quality_ask_for_track(track_d);
        assert_eq!(normal_d.level, crate::am_native::engine::QualityLevel::HiRes);
        assert!(normal_d.binaural);

        mark_web_am_aac_fallback_retry_gen(77);
        assert!(is_web_am_aac_fallback_retry_gen(77));
        assert!(!is_web_am_aac_fallback_retry_gen(78));
        assert!(!is_web_am_aac_fallback_retry_gen(0));
        mark_web_am_aac_fallback_retry_gen(0);
        *AM_AAC_FALLBACK_RECENT.lock().unwrap() = None;
        set_dolby_binaural_enabled(false);
    }

    #[test]
    fn dolby_binaural_quality_ask_requests_ec3_variant() {
        let _guard = QUALITY_TEST_LOCK
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        set_dolby_binaural_enabled(true);
        set_audio_prefs(&crate::viz_support::AudioPrefs::default());
        *AM_AAC_FALLBACK_PENDING.lock().unwrap() = None;
        let ask = native_am_quality_ask_for_track("track_dolby");
        assert!(ask.binaural);
        assert_ne!(ask.atmos, crate::am_native::engine::AtmosMode::Off);
        set_dolby_binaural_enabled(false);
    }

}
