use crate::backends::RepeatMode;
use crate::bplist::{decode_bplist_hex, empty_dict_hex, encode_bplist_hex, PlistValue};
use crate::smtc::SmtcState;
use once_cell::sync::Lazy;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Mutex, RwLock, TryLockError};
use std::time::{Duration, Instant};

static PLAY_CMD_EPOCH: AtomicU64 = AtomicU64::new(1);
static AGENT_STATE_SEQ: AtomicU64 = AtomicU64::new(0);
static PLAY_CMD_IN_FLIGHT_COUNT: AtomicU64 = AtomicU64::new(0);
static PROCESS_BOOT_INSTANT: Lazy<Instant> = Lazy::new(Instant::now);
static LAST_PLAY_INTENT_MS: AtomicU64 = AtomicU64::new(0);
static SHARED_POISON_REPORTED: AtomicBool = AtomicBool::new(false);
static LAST_KNOWN_ACTIVE: AtomicBool = AtomicBool::new(false);
static LAST_KNOWN_CONNECTED: AtomicBool = AtomicBool::new(false);
static OPTIMISTIC_PAUSE_UNTIL_MS: AtomicU64 = AtomicU64::new(0);
static DESIRED_SHUFFLE: AtomicBool = AtomicBool::new(false);
static DESIRED_REPEAT_MODE: AtomicU8 = AtomicU8::new(0);

#[inline]
pub fn set_desired_shuffle(enabled: bool) {
    DESIRED_SHUFFLE.store(enabled, Ordering::Release);
}

#[inline]
pub fn get_desired_shuffle() -> bool {
    DESIRED_SHUFFLE.load(Ordering::Acquire)
}

#[inline]
pub fn set_desired_repeat_mode(mode: RepeatMode) {
    DESIRED_REPEAT_MODE.store(mode.to_u8(), Ordering::Release);
}

#[inline]
pub fn get_desired_repeat_mode() -> RepeatMode {
    RepeatMode::from_u8(DESIRED_REPEAT_MODE.load(Ordering::Acquire))
}

const OPTIMISTIC_PAUSE_WINDOW_MS: u64 = 550;
const POST_RESUME_RESYNC_WINDOW: Duration = Duration::from_millis(2500);
/// Minimum reported `currentTime` (20ms) that confirms real FairPlay/HLS audio onset
/// when starting from `0.0` while `awaiting_audio_onset` is armed.
const AUDIO_ONSET_MIN_ADVANCE_SEC: f64 = 0.02;
/// Safe fallback timeout after the backend first confirms `Playing` + `canBePositioned`
/// with `!scrubber_indeterminate` while `currentTime` stays `<= 0.02` (e.g. muted or
/// silent-intro cached tracks that emit neither WASAPI audio energy nor early time ticks).
const AUDIO_ONSET_FALLBACK_TIMEOUT: Duration = Duration::from_millis(2200);

#[inline]
fn arm_optimistic_pause_ms(duration_ms: u64) {
    let until = mono_ms_now().saturating_add(duration_ms).max(1);
    OPTIMISTIC_PAUSE_UNTIL_MS.store(until, Ordering::Release);
}

#[inline]
fn clear_optimistic_pause_atomic() {
    OPTIMISTIC_PAUSE_UNTIL_MS.store(0, Ordering::Release);
}

#[inline]
fn is_optimistic_pause_active_atomic() -> bool {
    let until = OPTIMISTIC_PAUSE_UNTIL_MS.load(Ordering::Acquire);
    if until == 0 {
        return false;
    }
    if mono_ms_now() < until {
        true
    } else {
        let _ = OPTIMISTIC_PAUSE_UNTIL_MS.compare_exchange(
            until,
            0,
            Ordering::AcqRel,
            Ordering::Acquire,
        );
        false
    }
}

fn report_shared_poison_once(site: &'static str) {
    if !SHARED_POISON_REPORTED.swap(true, Ordering::AcqRel) {
        let msg = crate::sync_guard::format_poison_recovered_banner("am_agent::SHARED", site);
        crate::logger::error("AMAgent", &msg);
        crate::sync_guard::push_lock_fault_banner(msg);
    }
}

thread_local! {
    static TL_PLAYBACK_STATE_CACHE: RefCell<SmtcState> = RefCell::new(SmtcState::default());
    static TL_PLAYHEAD_EXT_CACHE: RefCell<Option<(Option<String>, String, f64, f64, u64)>> =
        const { RefCell::new(None) };
    static TL_QUEUE_TRACKS_CACHE: RefCell<Vec<AgentTrackInput>> = const { RefCell::new(Vec::new()) };
    static TL_AGENT_STATUS_SNAP: RefCell<(bool, Option<u32>, u32, i32, f64)> =
        const { RefCell::new((false, None, 0, 0, 0.75)) };
}

/// Validates numeric playback control inputs (`volume` / `seek`), rejecting `NaN` and `±Inf`.
pub(crate) fn validate_control_value(action: &str, value: Option<f64>) -> Result<(), String> {
    if matches!(action, "volume" | "seek") {
        if let Some(v) = value {
            if !v.is_finite() {
                return Err(format!("无效的播放控制参数: {action}={v}"));
            }
        }
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum IdleControlDecision {
    Proceed,
    NoOpReturnState,
    UpdateLocalVolumeOnly,
}

/// Pure decision helper governing idle & disconnected playback controls so idle clicks never
/// spawn `AMPLibraryAgent` / kill `AppleMusic.exe`, arm a 10s onset watch, or fabricate a ghost
/// `active = true, status = "Playing"` state.
pub(crate) fn decide_idle_control(
    action: &str,
    session_connected: bool,
    snap_active: bool,
    has_queue: bool,
) -> IdleControlDecision {
    if !session_connected {
        if action == "volume" {
            return IdleControlDecision::UpdateLocalVolumeOnly;
        }
        if !snap_active
            && matches!(
                action,
                "pause" | "stop" | "seek" | "next" | "prev" | "shuffle" | "repeat"
            )
        {
            return IdleControlDecision::NoOpReturnState;
        }
        if !snap_active && !has_queue && matches!(action, "play" | "toggle") {
            return IdleControlDecision::NoOpReturnState;
        }
        return IdleControlDecision::Proceed;
    }
    if !snap_active
        && !has_queue
        && matches!(action, "next" | "prev" | "play" | "toggle" | "shuffle" | "repeat")
    {
        return IdleControlDecision::NoOpReturnState;
    }
    IdleControlDecision::Proceed
}

#[inline]
fn mono_ms_now() -> u64 {
    PROCESS_BOOT_INSTANT.elapsed().as_millis() as u64
}

#[inline]
pub fn current_play_cmd_epoch() -> u64 {
    PLAY_CMD_EPOCH.load(Ordering::Acquire)
}

#[inline]
pub fn resolved_play_cmd_epoch() -> u64 {
    match SHARED.try_read() {
        Ok(s) => s.resolved_epoch,
        Err(TryLockError::WouldBlock) => 0,
        Err(TryLockError::Poisoned(p)) => {
            report_shared_poison_once("resolved_play_cmd_epoch");
            p.into_inner().resolved_epoch
        }
    }
}

/// Arms optimistic play-start state on the UI thread before `spawn_blocking(play_tracks)` runs,
/// immediately invalidating `resolved_epoch` for the previous song and signaling cold-start lyrics fetch
/// to wait briefly for `AMPLibraryAgent` connection/descriptor. Returns the upcoming `cmd_epoch`
/// (`current_play_cmd_epoch() + 1`).
pub fn prepare_optimistic_play_epoch() -> u64 {
    LAST_PLAY_INTENT_MS.store(mono_ms_now(), Ordering::Release);
    clear_optimistic_pause_atomic();
    match SHARED.try_write() {
        Ok(mut snap) => {
            snap.resolved_epoch = 0;
            snap.optimistic_pause_until = None;
            snap.post_resume_resync_until = None;
        }
        Err(TryLockError::WouldBlock) => {}
        Err(TryLockError::Poisoned(p)) => {
            report_shared_poison_once("prepare_optimistic_play_epoch");
            let mut snap = p.into_inner();
            snap.resolved_epoch = 0;
            snap.optimistic_pause_until = None;
            snap.post_resume_resync_until = None;
        }
    }
    PLAY_CMD_EPOCH.load(Ordering::Acquire) + 1
}

#[inline]
pub fn state_seq() -> u64 {
    AGENT_STATE_SEQ.load(Ordering::Acquire)
}

#[inline]
fn bump_state_seq() {
    AGENT_STATE_SEQ.fetch_add(1, Ordering::Release);
}

struct InFlightPlayGuard;
impl Drop for InFlightPlayGuard {
    fn drop(&mut self) {
        PLAY_CMD_IN_FLIGHT_COUNT.fetch_sub(1, Ordering::AcqRel);
    }
}
fn enter_play_cmd_in_flight() -> InFlightPlayGuard {
    LAST_PLAY_INTENT_MS.store(mono_ms_now(), Ordering::Release);
    PLAY_CMD_IN_FLIGHT_COUNT.fetch_add(1, Ordering::AcqRel);
    InFlightPlayGuard
}

static ACTIVE_STOREFRONT: Lazy<RwLock<String>> = Lazy::new(|| RwLock::new("cn".to_string()));

pub fn set_active_storefront(sf: &str) {
    let clean = sf.trim().to_ascii_lowercase();
    if !clean.is_empty() && clean.chars().all(|c| c.is_ascii_alphanumeric()) {
        if let Ok(mut g) = ACTIVE_STOREFRONT.write() {
            *g = clean;
        }
    }
}

pub fn get_active_storefront() -> String {
    ACTIVE_STOREFRONT
        .read()
        .map(|s| s.clone())
        .unwrap_or_else(|_| "cn".to_string())
}

/// Seeds the persistent user volume into `am_agent` so connecting to `AMPLibraryAgent`
/// restores the user's saved volume instead of resetting to 75%.
pub fn set_saved_volume(vol: f64) {
    let v = if vol.is_finite() {
        vol.clamp(0.0, 1.0)
    } else {
        0.75
    };
    if let Ok(mut snap) = SHARED.write() {
        snap.volume = v;
    }
}

pub fn get_saved_volume() -> f64 {
    SHARED.read().map(|s| s.volume).unwrap_or(0.75)
}


mod snapshot;
mod types;

pub use snapshot::*;
pub use types::*;

static SHARED: Lazy<RwLock<SharedSnapshot>> = Lazy::new(|| RwLock::new(SharedSnapshot::default()));

pub fn get_compat_report() -> crate::amp_compat::AmpCompatReport {
    if let Ok(snap) = SHARED.read() {
        if let Some(ref rep) = snap.compat_report {
            return rep.clone();
        }
    }
    let offline = crate::amp_compat::detect_and_resolve_offline();
    if let Ok(mut snap) = SHARED.write() {
        if snap.compat_report.is_none() {
            snap.compat_report = Some(offline.clone());
        }
        return snap.compat_report.clone().unwrap_or(offline);
    }
    offline
}

pub fn take_pending_playback_mismatches() -> Vec<PlaybackMismatchEvent> {
    match SHARED.try_write() {
        Ok(mut s) => s.pending_mismatches.drain(..).collect(),
        Err(TryLockError::WouldBlock) => Vec::new(),
        Err(TryLockError::Poisoned(p)) => {
            report_shared_poison_once("take_pending_playback_mismatches");
            p.into_inner().pending_mismatches.drain(..).collect()
        }
    }
}

pub fn recent_playback_mismatches() -> Vec<PlaybackMismatchEvent> {
    match SHARED.try_read() {
        Ok(s) => s.recent_mismatches.iter().cloned().collect(),
        Err(TryLockError::WouldBlock) => Vec::new(),
        Err(TryLockError::Poisoned(p)) => {
            report_shared_poison_once("recent_playback_mismatches");
            p.into_inner().recent_mismatches.iter().cloned().collect()
        }
    }
}

pub fn clear_playback_mismatches() {
    if let Ok(mut snap) = SHARED.write() {
        snap.pending_mismatches.clear();
        snap.recent_mismatches.clear();
    }
    AGENT_STATE_SEQ.fetch_add(1, Ordering::Release);
}

#[cfg(target_os = "windows")]
mod win;
#[cfg(not(target_os = "windows"))]
#[path = "win_stub.rs"]
mod win;

pub use win::{
    clear_optimistic_pause, com_security_init_hr, control, control_downloads_queue,
    disconnect_agent, dispatch_playback_event_plist, ensure_agent_connected,
    ensure_single_ui_instance_or_focus, get_agent_status, get_audio_prefs, get_playback_state,
    get_store_lyrics_via_agent, init_process_com_security, inspect_and_log_command_table,
    is_agent_active, is_agent_connected, jump_to_queue_index, notify_optimistic_pause,
    play_tracks, playback_event_count, playback_reg_diagnostics, query_playback_delegate_iid,
    queue_next_track, save_agent_log, set_audio_prefs, set_repeat_mode, set_shuffle_mode,
    show_fatal_error_dialog,
};

pub fn set_track_hls_manifest(adam_id: &str, m3u8_text: String) {
    if adam_id.is_empty() || m3u8_text.is_empty() {
        return;
    }
    if let Ok(mut snap) = SHARED.write() {
        snap.hls_cache.insert(adam_id.to_string(), m3u8_text);
        if snap.adam_id.as_deref() == Some(adam_id) {
            snap.recompute_current_stream_specs();
        }
    }
}

pub fn set_track_audio_traits(adam_id: &str, traits: Vec<String>) {
    if adam_id.is_empty() || traits.is_empty() {
        return;
    }
    if let Ok(mut snap) = SHARED.write() {
        snap.track_traits_cache.insert(adam_id.to_string(), traits);
        if snap.adam_id.as_deref() == Some(adam_id) {
            snap.recompute_current_stream_specs();
        }
    }
}

pub fn has_cached_hls_manifest(adam_id: &str) -> bool {
    SHARED
        .read()
        .ok()
        .map(|s| s.hls_cache.contains_key(adam_id))
        .unwrap_or(false)
}

pub fn get_cached_library_url() -> Option<String> {
    SHARED
        .read()
        .ok()
        .and_then(|s| s.prefs.library_location_url.clone())
}

pub fn enrich_cached_track(adam_id: &str, mut meta: CachedTrackMeta) {
    meta.artwork_url = meta
        .artwork_url
        .map(|u| u.trim().to_string())
        .filter(|u| !u.is_empty());
    if let Ok(mut snap) = SHARED.write() {
        if snap.adam_id.as_deref() == Some(adam_id) {
            if !meta.title.is_empty() {
                snap.title = meta.title.clone();
            }
            if !meta.artist.is_empty() {
                snap.artist = meta.artist.clone();
            }
            if !meta.album.is_empty() {
                snap.album = meta.album.clone();
            }
            if meta.artwork_url.is_some() {
                snap.artwork_url = meta.artwork_url.clone();
            }
            if meta.audio_quality.is_some() {
                snap.audio_quality = meta.audio_quality.clone();
            }
            if snap.duration_sec <= 0.0 && meta.duration_sec > 0.0 {
                snap.duration_sec = meta.duration_sec;
            }
        }
        snap.track_cache.insert(adam_id.to_string(), meta);
    }
}

pub fn has_cached_artwork(adam_id: &str) -> bool {
    SHARED
        .read()
        .ok()
        .and_then(|s| s.track_cache.get(adam_id).and_then(|m| m.artwork_url.clone()))
        .is_some()
}

/// Extended non-blocking read of the authoritative built-in playback clock
/// returning `(adam_id, status, position_sec, duration_sec, resolved_cmd_epoch)`.
/// Uses `SHARED.try_read()` with a thread-local fallback so 60-240Hz UI frames never hang.
pub fn get_live_agent_playhead_ext() -> Option<(Option<String>, String, f64, f64, u64)> {
    let build = |s: &SharedSnapshot| {
        if !s.active {
            None
        } else {
            Some((
                s.adam_id.clone(),
                s.status.clone(),
                s.current_position_sec(),
                s.duration_sec,
                s.resolved_epoch,
            ))
        }
    };
    match SHARED.try_read() {
        Ok(s) => {
            LAST_KNOWN_ACTIVE.store(s.active, Ordering::Release);
            let res = build(&s);
            TL_PLAYHEAD_EXT_CACHE.with(|c| *c.borrow_mut() = res.clone());
            res
        }
        Err(TryLockError::WouldBlock) => TL_PLAYHEAD_EXT_CACHE.with(|c| c.borrow().clone()),
        Err(TryLockError::Poisoned(p)) => {
            report_shared_poison_once("get_live_agent_playhead_ext");
            let s = p.into_inner();
            let res = build(&s);
            TL_PLAYHEAD_EXT_CACHE.with(|c| *c.borrow_mut() = res.clone());
            res
        }
    }
}

/// Lock-free / sub-microsecond read of the authoritative built-in playback clock for zero-drift 240Hz lyrics sync.
pub fn get_live_agent_playhead() -> Option<(Option<String>, String, f64, f64)> {
    let (aid, st, pos, dur, _ep) = get_live_agent_playhead_ext()?;
    Some((aid, st, pos, dur))
}

pub fn get_queue_tracks() -> Vec<AgentTrackInput> {
    match SHARED.try_read() {
        Ok(s) => {
            let tracks = s.queue_tracks.clone();
            TL_QUEUE_TRACKS_CACHE.with(|c| *c.borrow_mut() = tracks.clone());
            tracks
        }
        Err(TryLockError::WouldBlock) => TL_QUEUE_TRACKS_CACHE.with(|c| c.borrow().clone()),
        Err(TryLockError::Poisoned(p)) => {
            report_shared_poison_once("get_queue_tracks");
            let tracks = p.into_inner().queue_tracks.clone();
            TL_QUEUE_TRACKS_CACHE.with(|c| *c.borrow_mut() = tracks.clone());
            tracks
        }
    }
}

pub async fn play_container_by_api(
    kind: String,
    id: String,
    user_token: Option<String>,
    storefront: Option<String>,
) -> Result<SmtcState, String> {
    let sf = storefront
        .as_deref()
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(get_active_storefront);
    set_active_storefront(&sf);

    let tracks: Vec<AgentTrackInput> = match kind.as_str() {
        "songs" | "song" => {
            let path = format!("v1/catalog/{sf}/songs/{id}?extend=audioTraits&l=zh-Hans-CN");
            let json = crate::am_api::fetch_am_api(path, user_token, None, Some(sf)).await?;
            let item = json
                .pointer("/data/0")
                .ok_or_else(|| "未找到该歌曲信息".to_string())?;
            vec![parse_track_from_am_json(item, None, None)
                .ok_or_else(|| "解析歌曲信息失败".to_string())?]
        }
        "albums" | "playlists" => {
            let path = format!("v1/catalog/{sf}/{kind}/{id}?include=tracks&extend=audioTraits&l=zh-Hans-CN");
            let json =
                crate::am_api::fetch_am_api(path, user_token.clone(), None, Some(sf.clone()))
                    .await?;
            let root = json
                .pointer("/data/0")
                .ok_or_else(|| "未找到专辑/歌单详情".to_string())?;
            let is_album = kind == "albums";
            let fallback_album = is_album
                .then(|| root.pointer("/attributes/name").and_then(Value::as_str))
                .flatten();
            let fallback_art = is_album
                .then(|| {
                    root.pointer("/attributes/artwork/url")
                        .and_then(Value::as_str)
                        .map(|u| format_artwork_template(u, 600))
                })
                .flatten();
            let max_pages = if kind == "playlists" {
                crate::am_api::DEFAULT_PLAYLIST_MAX_PAGES
            } else {
                20
            };
            let all_items = crate::am_api::fetch_catalog_container_remaining_tracks(
                &sf,
                &kind,
                &id,
                root,
                user_token,
                max_pages,
            )
            .await;
            if all_items.is_empty() {
                return Err("该列表暂无可播放曲目".to_string());
            }
            all_items
                .iter()
                .filter_map(|t| {
                    parse_track_from_am_json(t, fallback_album, fallback_art.as_deref())
                })
                .collect()
        }
        "library-albums" | "library-playlists" => {
            let is_album = kind == "library-albums";
            let sub = if is_album { "albums" } else { "playlists" };
            let max_pages = if is_album {
                20
            } else {
                crate::am_api::DEFAULT_PLAYLIST_MAX_PAGES
            };
            let meta_path = format!("v1/me/library/{sub}/{id}?include=catalog&l=zh-Hans-CN");
            let meta_json = crate::am_api::fetch_am_api(
                meta_path,
                user_token.clone(),
                None,
                Some(sf.clone()),
            )
            .await
            .ok();
            let root = meta_json.as_ref().and_then(|j| j.pointer("/data/0"));
            let cat_id = root.and_then(|r| {
                r.pointer("/relationships/catalog/data/0/id")
                    .or_else(|| r.pointer("/attributes/playParams/globalId"))
                    .or_else(|| r.pointer("/attributes/playParams/catalogId"))
                    .and_then(Value::as_str)
                    .map(|s| s.to_string())
                    .filter(|s| !s.is_empty())
            });
            let fallback_album = is_album
                .then(|| {
                    root.and_then(|r| {
                        r.pointer("/attributes/name")
                            .or_else(|| r.pointer("/relationships/catalog/data/0/attributes/name"))
                            .and_then(Value::as_str)
                    })
                })
                .flatten();
            let fallback_art = is_album
                .then(|| {
                    root.and_then(|r| {
                        r.pointer("/attributes/artwork/url")
                            .or_else(|| {
                                r.pointer("/relationships/catalog/data/0/attributes/artwork/url")
                            })
                            .and_then(Value::as_str)
                            .map(|u| format_artwork_template(u, 600))
                    })
                })
                .flatten();
            let all_items = crate::am_api::fetch_library_container_tracks(
                sub,
                &id,
                cat_id.as_deref(),
                user_token,
                &sf,
                max_pages,
            )
            .await?;
            if all_items.is_empty() {
                return Err("资料库列表暂无可播放曲目".to_string());
            }
            all_items
                .iter()
                .filter_map(|t| {
                    parse_track_from_am_json(t, fallback_album, fallback_art.as_deref())
                })
                .collect()
        }
        "stations" | "station" | "radioStation" | "radio-stations" => {
            let clean_id = id.trim().to_string();
            if clean_id.is_empty() {
                return Err("电台 ID 不能为空".to_string());
            }
            // Play Apple Music stations natively through AMPLibraryAgent without ever launching
            // the official Apple Music desktop GUI (`musics://`).
            // Note: Apple Music `POST /v1/me/stations/next-tracks/{id}` enforces `limit <= 10`;
            // fetching 2 deduplicated batches of 10 yields a smooth ~18-20 song radio queue!
            let mut station_tracks: Vec<AgentTrackInput> = Vec::new();
            let mut seen_ids = std::collections::HashSet::new();
            for batch in 0..2 {
                let Ok(next_json) = crate::am_api::fetch_station_next_tracks(
                    &clean_id,
                    user_token.clone(),
                    Some(sf.clone()),
                    crate::am_api::STATION_NEXT_TRACKS_MAX_LIMIT,
                )
                .await
                else {
                    break;
                };
                let mut batch_added = 0usize;
                if let Some(arr) = next_json.get("data").and_then(Value::as_array) {
                    for t in arr {
                        if let Some(parsed) = parse_track_from_am_json(t, None, None) {
                            let dedup_key = parsed.effective_adam_id();
                            if seen_ids.insert(dedup_key) {
                                station_tracks.push(parsed);
                                batch_added += 1;
                            }
                        }
                    }
                }
                if batch_added == 0 || (batch == 0 && station_tracks.len() < 4) {
                    break;
                }
            }

            if station_tracks.is_empty() {
                // Fallback for live broadcast stations (`format == "stream"`, e.g. Apple Music 1 / Hits / Chill)
                // or catalog stations: resolve metadata (with storefront fallback if `cn` lacks live catalog)
                // and pull its official curated playlist / show tracks natively inside AM Light!
                let mut st_json_opt: Option<Value> = None;
                let mut resolved_sf = sf.clone();
                for cand_sf in [sf.as_str(), "jp", "us"] {
                    let st_path = format!(
                        "v1/catalog/{cand_sf}/stations/{clean_id}?include=next-tracks&extend=audioTraits&l=zh-Hans-CN"
                    );
                    if let Ok(j) = crate::am_api::fetch_am_api(
                        st_path,
                        user_token.clone(),
                        None,
                        Some(cand_sf.to_string()),
                    )
                    .await
                    {
                        if j.pointer("/data/0").is_some() {
                            st_json_opt = Some(j);
                            resolved_sf = cand_sf.to_string();
                            break;
                        }
                    }
                }

                if let Some(st_json) = st_json_opt {
                    let root = st_json.pointer("/data/0");
                    let st_name = root
                        .and_then(|r| r.pointer("/attributes/name"))
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .trim()
                        .to_string();
                    let is_live = root
                        .and_then(|r| r.pointer("/attributes/isLive"))
                        .and_then(Value::as_bool)
                        .unwrap_or(false);

                    if let Some(arr) = root
                        .and_then(|r| r.pointer("/relationships/next-tracks/data"))
                        .and_then(Value::as_array)
                    {
                        station_tracks = arr
                            .iter()
                            .filter_map(|t| parse_track_from_am_json(t, None, None))
                            .collect();
                    }

                    if station_tracks.is_empty() && !st_name.is_empty() {
                        // Build search terms from exact station name + concise fallback keyword for live channels
                        let mut terms = vec![st_name.clone()];
                        let lower = st_name.to_ascii_lowercase();
                        if lower.contains("chill") {
                            terms.push("Apple Music Chill".to_string());
                            terms.push("Chill".to_string());
                        } else if lower.contains("club") {
                            terms.push("Dance".to_string());
                        } else if lower.contains("country") {
                            terms.push("Country".to_string());
                        } else if lower.contains("holiday") || st_name.contains("节日") {
                            terms.push("Holiday Hits".to_string());
                        } else if lower.contains("música") || lower.contains("musica") {
                            terms.push("Latin".to_string());
                        } else if lower.contains("hits") {
                            terms.push("Today's Hits".to_string());
                        }

                        'search_terms: for term in terms {
                            let enc: String =
                                url::form_urlencoded::byte_serialize(term.as_bytes()).collect();
                            let search_p = format!(
                                "v1/catalog/{resolved_sf}/search?term={enc}&types=playlists,songs&limit=8&l=zh-Hans-CN"
                            );
                            let Ok(sj) = crate::am_api::fetch_am_api(
                                search_p,
                                user_token.clone(),
                                None,
                                Some(resolved_sf.clone()),
                            )
                            .await
                            else {
                                continue;
                            };

                            if let Some(pls) = sj
                                .pointer("/results/playlists/data")
                                .and_then(Value::as_array)
                            {
                                for pl in pls.iter().take(5) {
                                    let Some(pl_id) = pl.get("id").and_then(Value::as_str) else {
                                        continue;
                                    };
                                    let pl_p = format!(
                                        "v1/catalog/{resolved_sf}/playlists/{pl_id}?include=tracks&extend=audioTraits&l=zh-Hans-CN"
                                    );
                                    if let Ok(pj) = crate::am_api::fetch_am_api(
                                        pl_p,
                                        user_token.clone(),
                                        None,
                                        Some(resolved_sf.clone()),
                                    )
                                    .await
                                    {
                                        if let Some(arr) = pj
                                            .pointer("/data/0/relationships/tracks/data")
                                            .and_then(Value::as_array)
                                        {
                                            let parsed: Vec<AgentTrackInput> = arr
                                                .iter()
                                                .filter_map(|t| {
                                                    parse_track_from_am_json(t, None, None)
                                                })
                                                .collect();
                                            if !parsed.is_empty() {
                                                station_tracks = parsed;
                                                break 'search_terms;
                                            }
                                        }
                                    }
                                }
                            }
                            if station_tracks.is_empty() {
                                if let Some(arr) = sj
                                    .pointer("/results/songs/data")
                                    .and_then(Value::as_array)
                                {
                                    station_tracks = arr
                                        .iter()
                                        .filter_map(|t| parse_track_from_am_json(t, None, None))
                                        .collect();
                                    if !station_tracks.is_empty() {
                                        break 'search_terms;
                                    }
                                }
                            }
                        }
                    }

                    if station_tracks.is_empty() && is_live {
                        return Err(format!(
                            "「{st_name}」为实时直播电台流，当前未获取到可点播节目曲目（已保持内置播放，不唤起原版客户端）"
                        ));
                    }
                }
            }

            if station_tracks.is_empty() {
                if user_token.as_deref().is_none_or(|t| t.trim().is_empty()) {
                    return Err("播放个人或推荐电台需在设置中配置 Media-User-Token（已保持内置模式，不唤起原版客户端）".to_string());
                }
                return Err("该电台暂未返回可播放曲目，请稍后重试".to_string());
            }
            station_tracks
        }
        other => return Err(format!("不支持的播放容器类型: {other}")),
    };

    if tracks.is_empty() {
        return Err("未解析到可播放曲目".to_string());
    }

    let start_idx = if get_desired_shuffle() && tracks.len() > 1 {
        crate::backends::random_start_index(tracks.len())
    } else {
        0
    };
    tokio::task::spawn_blocking(move || play_tracks(tracks, start_idx))
        .await
        .map_err(|e| format!("播放线程异常: {e}"))?
}

/// Immediately updates the lock-free playhead anchor on the UI thread when the user seeks,
/// preventing 120Hz `get_live_agent_playhead` frames from rubber-banding back to the pre-seek
/// position while the out-of-proc COM seek RPC (`5011` / `5010`) is in flight.
pub fn notify_optimistic_seek(pos_sec: f64) {
    if !pos_sec.is_finite() {
        return;
    }
    clear_optimistic_pause_atomic();
    let clamped = pos_sec.max(0.0);
    let now = Instant::now();
    match SHARED.try_write() {
        Ok(mut snap) => {
            if snap.active {
                snap.anchor_pos_sec = clamped;
                snap.anchor_instant = None;
                snap.optimistic_pause_until = None;
                snap.post_resume_resync_until = None;
                snap.optimistic_seek_target = Some((clamped, now + Duration::from_millis(1600)));
                AGENT_STATE_SEQ.fetch_add(1, Ordering::Release);
            }
        }
        Err(TryLockError::WouldBlock) => {}
        Err(TryLockError::Poisoned(p)) => {
            report_shared_poison_once("notify_optimistic_seek");
            let mut snap = p.into_inner();
            if snap.active {
                snap.anchor_pos_sec = clamped;
                snap.anchor_instant = None;
                snap.optimistic_pause_until = None;
                snap.post_resume_resync_until = None;
                snap.optimistic_seek_target = Some((clamped, now + Duration::from_millis(1600)));
                AGENT_STATE_SEQ.fetch_add(1, Ordering::Release);
            }
        }
    }
}


#[cfg(test)]
mod tests;
