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

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AgentTrackInput {
    pub id: String,
    #[serde(default)]
    pub catalog_id: Option<String>,
    #[serde(default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub artist_name: String,
    #[serde(default)]
    pub album_name: String,
    #[serde(default)]
    pub duration_sec: f64,
    #[serde(default)]
    pub artwork_url: Option<String>,
    #[serde(default)]
    pub audio_traits: Vec<String>,
}

impl AgentTrackInput {
    #[inline]
    pub fn effective_adam_id_str(&self) -> &str {
        if let Some(cid) = &self.catalog_id {
            let trimmed = cid.trim();
            if !trimmed.is_empty() && trimmed.bytes().all(|b| b.is_ascii_digit()) {
                return trimmed;
            }
        }
        self.id.trim()
    }

    pub fn effective_adam_id(&self) -> String {
        self.effective_adam_id_str().to_string()
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentStatus {
    pub connected: bool,
    pub agent_pid: Option<u32>,
    pub apple_music_ui_running: bool,
    pub client_id: u32,
    pub state_code: i32,
    pub volume: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioPrefs {
    pub lossless_enabled: bool,
    pub streaming_audio_quality: i64,
    pub download_audio_quality: i64,
    pub dolby_atmos_setting: i64,
    pub download_multichannel_audio: bool,
    pub sound_check_enabled: bool,
    pub crossfade_songs_enabled: bool,
    pub crossfade_songs_seconds: i64,
    pub library_location_url: Option<String>,
}

impl Default for AudioPrefs {
    fn default() -> Self {
        Self {
            lossless_enabled: true,
            streaming_audio_quality: 20,
            download_audio_quality: 20,
            dolby_atmos_setting: 10,
            download_multichannel_audio: false,
            sound_check_enabled: false,
            crossfade_songs_enabled: false,
            crossfade_songs_seconds: 6,
            library_location_url: None,
        }
    }
}

impl AudioPrefs {
    pub fn sanitized(&self) -> Self {
        let norm_tier = |v: i64| -> i64 {
            if v >= 20 {
                20
            } else if v >= 15 {
                15
            } else {
                10
            }
        };
        let norm_atmos = match self.dolby_atmos_setting {
            20 => 20,
            30 => 30,
            _ => 10,
        };
        Self {
            lossless_enabled: self.lossless_enabled,
            streaming_audio_quality: norm_tier(self.streaming_audio_quality),
            download_audio_quality: norm_tier(self.download_audio_quality),
            dolby_atmos_setting: norm_atmos,
            download_multichannel_audio: self.download_multichannel_audio,
            sound_check_enabled: self.sound_check_enabled,
            crossfade_songs_enabled: self.crossfade_songs_enabled,
            crossfade_songs_seconds: self.crossfade_songs_seconds.clamp(1, 12),
            library_location_url: self.library_location_url.clone(),
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct CachedTrackMeta {
    pub title: String,
    pub artist: String,
    pub album: String,
    pub duration_sec: f64,
    pub artwork_url: Option<String>,
    pub audio_quality: Option<String>,
}

pub fn format_audio_traits_badge(traits: &[String]) -> Option<String> {
    let has_hires = traits.iter().any(|t| t == "hi-res-lossless");
    let has_lossless = traits.iter().any(|t| t == "lossless" || t == "hi-res-lossless");
    let has_atmos = traits.iter().any(|t| t == "atmos" || t == "spatial");

    match (has_hires, has_lossless, has_atmos) {
        (true, _, true) => Some("Hi-Res 无损 · 杜比全景声".to_string()),
        (true, _, false) => Some("Hi-Res 无损 ALAC".to_string()),
        (false, true, true) => Some("无损 ALAC · 杜比全景声".to_string()),
        (false, false, true) => Some("杜比全景声".to_string()),
        (false, true, false) => Some("无损 ALAC".to_string()),
        _ => None,
    }
}

pub fn format_artwork_template(template: &str, size: u32) -> String {
    let s = size.to_string();
    template
        .replace("{w}", &s)
        .replace("{h}", &s)
        .replace("{c}", "bb")
        .replace("{f}", "jpg")
}

pub fn parse_track_from_am_json(
    item: &Value,
    fallback_album: Option<&str>,
    fallback_artwork: Option<&str>,
) -> Option<AgentTrackInput> {
    let attrs = item.get("attributes")?;
    let raw_id = item.get("id").and_then(Value::as_str).unwrap_or_default();
    let play_params = attrs.get("playParams");
    let catalog_id = play_params
        .and_then(|p| p.get("catalogId"))
        .and_then(Value::as_str)
        .map(|s| s.to_string())
        .or_else(|| {
            item.pointer("/relationships/catalog/data/0/id")
                .and_then(Value::as_str)
                .map(|s| s.to_string())
        })
        .or_else(|| {
            let pid = play_params.and_then(|p| p.get("id")).and_then(Value::as_str)?;
            if pid.chars().all(|c| c.is_ascii_digit()) {
                Some(pid.to_string())
            } else {
                None
            }
        });

    let effective_id = catalog_id
        .clone()
        .or_else(|| {
            play_params
                .and_then(|p| p.get("id"))
                .and_then(Value::as_str)
                .map(|s| s.to_string())
        })
        .unwrap_or_else(|| raw_id.to_string());

    if effective_id.is_empty() {
        return None;
    }

    let name = attrs
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or("未知曲目")
        .to_string();
    let artist_name = attrs
        .get("artistName")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let album_name = attrs
        .get("albumName")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| {
            item.pointer("/relationships/catalog/data/0/attributes/albumName")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
        })
        .or_else(|| fallback_album.map(str::trim).filter(|s| !s.is_empty()))
        .unwrap_or_default()
        .to_string();
    let duration_sec = attrs
        .get("durationInMillis")
        .and_then(Value::as_f64)
        .map(|ms| ms / 1000.0)
        .unwrap_or(0.0);

    let artwork_url = attrs
        .pointer("/artwork/url")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|u| format_artwork_template(u, 600))
        .or_else(|| {
            item.pointer("/relationships/catalog/data/0/attributes/artwork/url")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|u| format_artwork_template(u, 600))
        })
        .or_else(|| {
            item.pointer("/relationships/albums/data/0/attributes/artwork/url")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|u| format_artwork_template(u, 600))
        })
        .or_else(|| {
            fallback_artwork
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|s| s.to_string())
        });

    let mut audio_traits: Vec<String> = attrs
        .get("audioTraits")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(|s| s.to_string())
                .collect()
        })
        .unwrap_or_default();

    if audio_traits.is_empty() {
        if let Some(cat_traits) =
            item.pointer("/relationships/catalog/data/0/attributes/audioTraits")
                .and_then(Value::as_array)
        {
            audio_traits = cat_traits
                .iter()
                .filter_map(Value::as_str)
                .map(|s| s.to_string())
                .collect();
        }
    }

    Some(AgentTrackInput {
        id: effective_id,
        catalog_id,
        kind: Some("song".to_string()),
        name,
        artist_name,
        album_name,
        duration_sec,
        artwork_url,
        audio_traits,
    })
}

/// Validates whether `cur_aid`'s cached metadata/cover may be safely aliased under `resolved_aid`.
/// Allows library IDs (`i.*`) resolving to their catalog `storeAdamID` (unless the incoming title
/// explicitly identifies a different song) or exact title+artist storefront remaps, while strictly
/// preventing Track A's cover art from ever poisoning Track B's cache entry on track transitions.
pub fn should_alias_cached_track_meta(
    cur_aid: &str,
    resolved_aid: &str,
    cur_meta: &CachedTrackMeta,
    incoming_title: Option<&str>,
    incoming_artist: Option<&str>,
) -> bool {
    let ca = cur_aid.trim();
    let ra = resolved_aid.trim();
    if ca.is_empty() || ra.is_empty() || ca == ra {
        return false;
    }
    let inc_title_raw = incoming_title.map(str::trim).filter(|s| !s.is_empty());
    let cur_title_raw = cur_meta.title.trim();
    let inc_title_norm = inc_title_raw
        .map(crate::backends::normalize_match_text)
        .filter(|s| !s.is_empty());
    let cur_title_norm = crate::backends::normalize_match_text(cur_title_raw);

    if let (Some(it_raw), Some(ref it)) = (inc_title_raw, inc_title_norm) {
        if !cur_title_raw.is_empty() {
            // Bidirectional edition-tag parity: studio vs live/Vevo/acoustic/remix/etc. MUST NEVER
            // alias onto each other's cached cover artwork (even during `i.*` -> catalog ID handoff).
            if crate::backends::edition_tag_mask(cur_title_raw)
                != crate::backends::edition_tag_mask(it_raw)
            {
                return false;
            }
            let both_numeric = crate::am_api::is_apple_catalog_numeric_id(ca)
                && crate::am_api::is_apple_catalog_numeric_id(ra);
            if both_numeric {
                // Between two distinct numeric catalog IDs, forbid loose substring aliasing and
                // edition qualifier drift (e.g. `"Love"` vs `"Love Story"`, `"All Too Well"` vs
                // `"All Too Well (10 Minute Version)"`).
                let cur_ed = crate::backends::normalize_edition_preserving_text(cur_title_raw);
                let inc_ed = crate::backends::normalize_edition_preserving_text(it_raw);
                if cur_ed.is_empty() || cur_ed != inc_ed {
                    return false;
                }
            } else if !cur_title_norm.is_empty()
                && it != &cur_title_norm
                && !it.contains(&cur_title_norm)
                && !cur_title_norm.contains(it)
            {
                return false;
            }
        }
        let inc_artist_norm = incoming_artist
            .map(crate::backends::normalize_match_text)
            .filter(|s| !s.is_empty());
        let cur_artist_norm = crate::backends::normalize_match_text(&cur_meta.artist);
        if let Some(ref ia) = inc_artist_norm {
            if !cur_artist_norm.is_empty()
                && ia != &cur_artist_norm
                && !ia.contains(&cur_artist_norm)
                && !cur_artist_norm.contains(ia)
            {
                return false;
            }
        }
        return !cur_title_norm.is_empty() || ca.starts_with("i.");
    }

    // Without an incoming title to confirm track identity, only allow library ID -> catalog ID resolution.
    ca.starts_with("i.")
}

/// Authoritative identity-aware wrapper around `should_alias_cached_track_meta`.
/// When `AMPLibraryAgent` explicitly reports a matching `cloudUniversalLibraryID` or
/// `libraryItemID` for the requested track, allow aliasing regardless of localized title
/// differences (e.g. `人是猫` vs `Humans Are Cats`, or pure uploaded tracks resolving to `DBID:...`).
#[allow(clippy::too_many_arguments)]
pub fn should_alias_cached_track_meta_with_identities(
    cur_aid: &str,
    resolved_aid: &str,
    cur_meta: &CachedTrackMeta,
    incoming_title: Option<&str>,
    incoming_artist: Option<&str>,
    incoming_cloud_id: Option<&str>,
    incoming_library_item_id: Option<&str>,
    expected_requested_id: Option<&str>,
    expected_library_item_id: Option<&str>,
) -> bool {
    let ca = cur_aid.trim();
    let ra = resolved_aid.trim();
    if ca.is_empty() || ra.is_empty() || ca == ra {
        return false;
    }
    let exp_req = expected_requested_id.map(str::trim).filter(|s| !s.is_empty());
    let exp_lid = expected_library_item_id.map(str::trim).filter(|s| !s.is_empty());
    let cloud_match = incoming_cloud_id
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .is_some_and(|cid| cid == ca || exp_req == Some(cid));
    let lib_match = incoming_library_item_id
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .is_some_and(|lid| lid == ca || exp_lid == Some(lid));
    if cloud_match || lib_match {
        return true;
    }
    should_alias_cached_track_meta(cur_aid, resolved_aid, cur_meta, incoming_title, incoming_artist)
}

const CLOUD_TRACK_UNSYNCED_ERROR: &str =
    "该上传曲目尚未同步到本机 Apple Music 资料库缓存，请打开原版 Apple Music 等待资料库更新后再试";

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct TrackDescriptorIdentities {
    primary_id: Option<String>,
    cloud_universal_id: Option<String>,
    library_item_id: Option<String>,
}

impl TrackDescriptorIdentities {
    fn merge_fallback(self, other: Self) -> Self {
        Self {
            primary_id: self.primary_id.or(other.primary_id),
            cloud_universal_id: self.cloud_universal_id.or(other.cloud_universal_id),
            library_item_id: self.library_item_id.or(other.library_item_id),
        }
    }
}

fn parse_descriptor_id_value(v: &PlistValue) -> Option<String> {
    v.as_str()
        .map(|s| s.trim().to_string())
        .or_else(|| v.as_u64().filter(|n| *n > 0).map(|n| n.to_string()))
        .or_else(|| v.as_i64().filter(|n| *n > 0).map(|n| n.to_string()))
        .filter(|s| !s.is_empty() && s != "0")
}

fn extract_track_identities_from_desc(desc: Option<&PlistValue>) -> TrackDescriptorIdentities {
    let Some(d) = desc else {
        return TrackDescriptorIdentities::default();
    };
    let ids = d.get("identifiers");
    let get_field = |key: &str| -> Option<String> {
        ids.and_then(|m| m.get(key))
            .and_then(parse_descriptor_id_value)
            .or_else(|| d.get(key).and_then(parse_descriptor_id_value))
    };

    let store_adam = get_field("storeAdamID")
        .or_else(|| get_field("subscriptionAdamID"))
        .or_else(|| get_field("adamID"));
    let cloud_universal_id = get_field("cloudUniversalLibraryID");
    let store_cloud_id = get_field("storeCloudID");
    let library_item_id = get_field("libraryItemID");

    let primary_id = store_adam
        .or_else(|| cloud_universal_id.clone())
        .or(store_cloud_id)
        .or_else(|| library_item_id.clone());

    TrackDescriptorIdentities {
        primary_id,
        cloud_universal_id,
        library_item_id,
    }
}

fn plist_u64_bits(v: &PlistValue) -> Option<u64> {
    match v {
        PlistValue::UInt(u) => Some(*u),
        // CoreFoundation serializes 64-bit persistent IDs (`persistent-id`, `dbID`, `pid`,
        // `ppid`, `pipid`) as 8-byte bplist int (`0x13`), decoded as signed `i64` even when
        // bit 63 is set; preserve the exact 64-bit pattern via two's-complement cast.
        PlistValue::Int(i) => Some(*i as u64),
        _ => None,
    }
}

fn extract_library_dbid_from_plist(plist: &PlistValue) -> Option<u64> {
    let val = plist
        .get("responseDict")
        .and_then(|d| d.get("persistent-id"))
        .or_else(|| plist.get("persistent-id"))?;
    plist_u64_bits(val).filter(|&u| u != 0)
}

const DB_ITEM_IDENTIFIER_SIZE: usize = 40;

#[derive(Clone, Debug, PartialEq, Eq)]
struct DbItemIdentifier {
    dbid: u64,
    pid: u64,
    item_kind: u8,
    #[allow(dead_code)]
    sub_kind: u32,
    ppid: u64,
    pipid: u64,
}

fn db_item_kind_to_ikind(kind: u8) -> Option<&'static str> {
    match kind {
        1 => Some("eGenre"),
        2 => Some("eArtist"),
        3 => Some("eComposer"),
        4 => Some("eAlbum"),
        5 => Some("eSong"),
        6 => Some("eMusicVideo"),
        7 => Some("eMovie"),
        8 => Some("eHomeVideo"),
        14 => Some("eAudiobook"),
        _ => None,
    }
}

fn format_library_item_id(
    dbid: u64,
    pid: u64,
    ppid: u64,
    pipid: u64,
    item_kind: u8,
) -> Option<String> {
    if dbid == 0 || pid == 0 {
        return None;
    }
    let ikind = db_item_kind_to_ikind(item_kind)?;
    Some(format!(
        "DBID:0x{dbid:016x}-PID:0x{pid:016x}-PPID:0x{ppid:x}-PIPID:0x{pipid:x}-IKIND:{ikind}"
    ))
}

impl DbItemIdentifier {
    fn from_le_bytes(chunk: &[u8]) -> Option<Self> {
        if chunk.len() < DB_ITEM_IDENTIFIER_SIZE {
            return None;
        }
        let dbid = u64::from_le_bytes(chunk[0x00..0x08].try_into().ok()?);
        let pid = u64::from_le_bytes(chunk[0x08..0x10].try_into().ok()?);
        let item_kind = chunk[0x10];
        let sub_kind = u32::from_le_bytes(chunk[0x14..0x18].try_into().ok()?);
        let ppid = u64::from_le_bytes(chunk[0x18..0x20].try_into().ok()?);
        let pipid = u64::from_le_bytes(chunk[0x20..0x28].try_into().ok()?);
        Some(Self {
            dbid,
            pid,
            item_kind,
            sub_kind,
            ppid,
            pipid,
        })
    }

    fn to_library_item_id(&self) -> Option<String> {
        format_library_item_id(self.dbid, self.pid, self.ppid, self.pipid, self.item_kind)
    }
}

fn validate_db_item_identifiers_shm_bounds(
    item_count: usize,
    buf_size: usize,
) -> Result<usize, String> {
    let required_bytes = item_count
        .checked_mul(DB_ITEM_IDENTIFIER_SIZE)
        .ok_or_else(|| format!("itemCount={item_count} 字节长度溢出"))?;
    if required_bytes == 0 || buf_size < required_bytes || buf_size > isize::MAX as usize {
        return Err(format!(
            "共享内存长度非法 (buf_size={buf_size}, required={required_bytes}, item_count={item_count})"
        ));
    }
    Ok(required_bytes)
}

fn parse_db_item_identifiers_buffer(bytes: &[u8], expected_count: usize) -> Vec<DbItemIdentifier> {
    let max_records = bytes.len() / DB_ITEM_IDENTIFIER_SIZE;
    let count = expected_count.min(max_records);
    let mut out = Vec::with_capacity(count);
    for idx in 0..count {
        let start = idx * DB_ITEM_IDENTIFIER_SIZE;
        if let Some(rec) =
            DbItemIdentifier::from_le_bytes(&bytes[start..start + DB_ITEM_IDENTIFIER_SIZE])
        {
            out.push(rec);
        }
    }
    out
}

/// Parses inline `sectionArray[i].resultsArray` returned by `AMPLibraryAgent` when `useSMB == false`
/// (small fetch responses such as single-item `eFindLibraryItems` lookups).
fn parse_fetch_results_array_identifiers(
    results_array: &[PlistValue],
    fallback_dbid: u64,
) -> Vec<DbItemIdentifier> {
    let mut out = Vec::with_capacity(results_array.len());
    for entry in results_array {
        let dbid = entry
            .get("dbID")
            .or_else(|| entry.get("dbid"))
            .and_then(plist_u64_bits)
            .filter(|&d| d != 0)
            .unwrap_or(fallback_dbid);
        let Some(pid) = entry
            .get("pid")
            .and_then(plist_u64_bits)
            .filter(|&p| p != 0)
        else {
            continue;
        };
        let Some(item_kind_u64) = entry.get("itemKind").and_then(PlistValue::as_u64) else {
            continue;
        };
        let Ok(item_kind) = u8::try_from(item_kind_u64) else {
            continue;
        };
        let sub_kind = entry
            .get("subKind")
            .and_then(PlistValue::as_u64)
            .and_then(|v| u32::try_from(v).ok())
            .unwrap_or(0);
        let ppid = entry
            .get("ppid")
            .or_else(|| entry.get("playlistPID"))
            .and_then(plist_u64_bits)
            .unwrap_or(0);
        let pipid = entry
            .get("pipid")
            .or_else(|| entry.get("playlistItemPID"))
            .and_then(plist_u64_bits)
            .unwrap_or(0);
        out.push(DbItemIdentifier {
            dbid,
            pid,
            item_kind,
            sub_kind,
            ppid,
            pipid,
        });
    }
    out
}

fn normalize_library_descriptor_kind(kind: Option<&str>) -> &'static str {
    // Verified against `AMPLibraryAgent.exe!0x14070c38c..0x14070c826`: descriptor `kind` strings
    // are camelCase (`"song"` = 0x19, `"musicVideo"` = 0x12; `"music-video"` fails lookup!).
    match kind.map(str::trim) {
        Some("music-video")
        | Some("musicVideo")
        | Some("music-videos")
        | Some("library-music-videos") => "musicVideo",
        _ => "song",
    }
}

fn build_find_library_items_request_plist(
    dbid: u64,
    fid: u64,
    seqid: u32,
    cloud_id: &str,
    kind: Option<&str>,
) -> PlistValue {
    let desc_kind = normalize_library_descriptor_kind(kind);
    let desc = PlistValue::dict([
        ("kind", PlistValue::String(desc_kind.to_string())),
        (
            "identifiers",
            PlistValue::dict([(
                "cloudUniversalLibraryID",
                PlistValue::String(cloud_id.trim().to_string()),
            )]),
        ),
    ]);
    PlistValue::dict([
        ("dbid", PlistValue::UInt(dbid)),
        ("fid", PlistValue::UInt(fid)),
        ("seqid", PlistValue::UInt(seqid as u64)),
        ("media-domains", PlistValue::UInt(1)),
        ("fetch-kind", PlistValue::UInt(0x6d)),
        ("fetch-options", PlistValue::UInt(0)),
        ("fetch-props-setting", PlistValue::UInt(1)),
        ("range-start", PlistValue::UInt(0)),
        ("range-count", PlistValue::UInt(0)),
        ("scoped-playlist-pid", PlistValue::UInt(0)),
        ("filter-string", PlistValue::String(String::new())),
        ("[scoped-descriptors]", PlistValue::Array(vec![desc])),
    ])
}

fn build_library_item_descriptor(library_item_id: &str, kind: Option<&str>) -> PlistValue {
    let desc_kind = if library_item_id.ends_with("-IKIND:eMusicVideo") {
        "musicVideo"
    } else {
        normalize_library_descriptor_kind(kind)
    };
    PlistValue::dict([
        ("kind", PlistValue::String(desc_kind.to_string())),
        (
            "identifiers",
            PlistValue::dict([(
                "libraryItemID",
                PlistValue::String(library_item_id.to_string()),
            )]),
        ),
    ])
}

/// Builds the exact `StartOrQueuePlayback(5000)` plist payload for library playback, matching
/// `AMP.Services.dll::StartOrQueueLibraryPlaybackAsync` (`0x1802e57b0`) and
/// `AMPLibraryAgent.exe::StartLibraryPlayback` (`0x140a519bc`).
///
/// Unlike `storeParams` (where `StartStorePlayback` receives the top-level dict to read
/// `"action"` / `"queueAfterID"`), `StartLibraryPlayback` ONLY receives the nested
/// `"libraryParams"` dict (`rdx`) and reads `"action"`, `"items"`, `"shuffle"`,
/// `"queueAfterID"`, `"startItem"`, `"metrics"`, and `"sortParams"` from INSIDE `"libraryParams"`.
fn build_library_playback_params(items: Vec<PlistValue>, action: &str) -> PlistValue {
    let shuf_str = if DESIRED_SHUFFLE.load(Ordering::Acquire) {
        "tracks"
    } else {
        "off"
    };
    PlistValue::dict([(
        "libraryParams",
        PlistValue::dict([
            ("action", PlistValue::String(action.to_string())),
            ("items", PlistValue::Array(items)),
            ("shuffle", PlistValue::String(shuf_str.to_string())),
            ("queueAfterID", PlistValue::UInt(0)),
        ]),
    )])
}

fn build_store_item_plist(t: &AgentTrackInput) -> PlistValue {
    let aid = t.effective_adam_id();
    let sf = get_active_storefront();
    let kind = t.kind.as_deref().unwrap_or("song");
    let play_params = PlistValue::dict([
        ("id", PlistValue::String(aid.clone())),
        ("kind", PlistValue::String(kind.to_string())),
    ]);

    // AMPLibraryAgent's CreateOptimisticTrackFromResourceDict reads items[i]["attributes"]["audioTraits"]
    // to populate trackInfo->aucp (0x04=lossless, 0x10=hi-res-lossless, 0x01=atmos/spatial).
    // Without attributes.audioTraits, aucp is 0 and AMPLibraryAgent stays on legacy SNPlayer (AAC) instead of CMPlayer!
    let traits_list: Vec<PlistValue> = if t.audio_traits.is_empty() {
        [
            "hi-res-lossless",
            "lossless",
            "atmos",
            "spatial",
            "lossy-stereo",
        ]
        .into_iter()
        .map(|s| PlistValue::String(s.to_string()))
        .collect()
    } else {
        let mut v: Vec<PlistValue> = t
            .audio_traits
            .iter()
            .map(|s| PlistValue::String(s.clone()))
            .collect();
        if !t.audio_traits.iter().any(|s| s == "lossy-stereo") {
            v.push(PlistValue::String("lossy-stereo".to_string()));
        }
        v
    };

    let mut attrs = BTreeMap::new();
    if !t.name.is_empty() {
        attrs.insert("name".to_string(), PlistValue::String(t.name.clone()));
    }
    if !t.artist_name.is_empty() {
        attrs.insert(
            "artistName".to_string(),
            PlistValue::String(t.artist_name.clone()),
        );
    }
    if !t.album_name.is_empty() {
        attrs.insert(
            "albumName".to_string(),
            PlistValue::String(t.album_name.clone()),
        );
    }
    if t.duration_sec > 0.0 {
        attrs.insert(
            "durationInMillis".to_string(),
            PlistValue::Int((t.duration_sec * 1000.0).round() as i64),
        );
    }
    attrs.insert(
        "url".to_string(),
        PlistValue::String(format!("https://music.apple.com/{sf}/song/{aid}")),
    );
    attrs.insert("audioTraits".to_string(), PlistValue::Array(traits_list));
    attrs.insert("playParams".to_string(), play_params.clone());

    let mut item_map = BTreeMap::new();
    item_map.insert("id".to_string(), PlistValue::String(aid));
    item_map.insert("type".to_string(), PlistValue::String("songs".to_string()));
    item_map.insert("kind".to_string(), PlistValue::String(kind.to_string()));
    if !t.name.is_empty() {
        item_map.insert("name".to_string(), PlistValue::String(t.name.clone()));
    }
    if !t.artist_name.is_empty() {
        item_map.insert(
            "artistName".to_string(),
            PlistValue::String(t.artist_name.clone()),
        );
    }
    if !t.album_name.is_empty() {
        item_map.insert(
            "albumName".to_string(),
            PlistValue::String(t.album_name.clone()),
        );
    }
    item_map.insert("attributes".to_string(), PlistValue::Dict(attrs));
    item_map.insert("playParams".to_string(), play_params);
    PlistValue::Dict(item_map)
}

fn build_store_queue_params(tracks: &[AgentTrackInput], queue_action: &str) -> PlistValue {
    let items_plist: Vec<PlistValue> = tracks.iter().map(build_store_item_plist).collect();
    PlistValue::dict([
        (
            "storeParams",
            PlistValue::dict([("items", PlistValue::Array(items_plist))]),
        ),
        ("action", PlistValue::String(queue_action.to_string())),
    ])
}

#[inline]
fn track_uses_store_catalog_id(t: &AgentTrackInput) -> bool {
    crate::am_api::is_apple_catalog_numeric_id(t.effective_adam_id_str())
}

#[derive(Clone, Debug, PartialEq)]
enum PlannedPlaybackSegment {
    Store {
        tracks: Vec<AgentTrackInput>,
        selected_index: usize,
    },
    Library {
        tracks: Vec<AgentTrackInput>,
    },
}

fn build_queue_next_segment(track: &AgentTrackInput) -> PlannedPlaybackSegment {
    if track_uses_store_catalog_id(track) {
        PlannedPlaybackSegment::Store {
            tracks: vec![track.clone()],
            selected_index: 0,
        }
    } else {
        PlannedPlaybackSegment::Library {
            tracks: vec![track.clone()],
        }
    }
}

/// Builds the exact `StartOrQueuePlayback(5000)` plist payload for user-initiated `"queueNext"`:
/// - Store/catalog tracks use top-level `"action": "queueNext"` + `"storeParams": { "items": [...] }`.
/// - Uploaded iCloud library tracks (`i.*` without numeric catalog ID) use `"libraryParams"`
///   with `"action": "queueNext"`, `"items"`, `"shuffle": "off"`, and `"queueAfterID": 0` nested inside.
fn build_queue_next_plist(
    track: &AgentTrackInput,
    resolved_library_item_id: Option<&str>,
) -> Result<PlistValue, String> {
    match build_queue_next_segment(track) {
        PlannedPlaybackSegment::Store { tracks, .. } => {
            Ok(build_store_queue_params(&tracks, "queueNext"))
        }
        PlannedPlaybackSegment::Library { .. } => {
            let Some(lib_id) = resolved_library_item_id
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                return Err(CLOUD_TRACK_UNSYNCED_ERROR.to_string());
            };
            let desc = build_library_item_descriptor(lib_id, track.kind.as_deref());
            Ok(build_library_playback_params(vec![desc], "queueNext"))
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
struct PlaybackStartPlan {
    initial: PlannedPlaybackSegment,
    queue_later: Vec<PlannedPlaybackSegment>,
    started_via_library_params: bool,
    loaded_prefix_offset: usize,
    loaded_initial_end_offset: usize,
}

fn split_contiguous_playback_runs(slice: &[AgentTrackInput]) -> Vec<PlannedPlaybackSegment> {
    let mut runs = Vec::new();
    let mut i = 0usize;
    while i < slice.len() {
        let is_store = track_uses_store_catalog_id(&slice[i]);
        let start = i;
        while i < slice.len() && track_uses_store_catalog_id(&slice[i]) == is_store {
            i += 1;
        }
        let seg_tracks = slice[start..i].to_vec();
        if is_store {
            runs.push(PlannedPlaybackSegment::Store {
                tracks: seg_tracks,
                selected_index: 0,
            });
        } else {
            runs.push(PlannedPlaybackSegment::Library { tracks: seg_tracks });
        }
    }
    runs
}

/// Plans how a track window around `rel_selected` should be dispatched to `AMPLibraryAgent`:
/// - Pure catalog numeric windows use a single `storeParams` call (fast path, unchanged behavior).
/// - Uploaded / library-only (`i.*`) selected tracks start with a strict single-item `libraryParams`
///   `action="play"` call, followed by contiguous `storeParams` / `libraryParams` `action="queueLater"` runs.
/// - Numeric catalog tracks inside mixed windows start with their contiguous numeric `storeParams` run,
///   followed by contiguous `queueLater` runs for everything after that run.
fn plan_window_playback(
    windowed: &[AgentTrackInput],
    rel_selected: usize,
) -> Option<PlaybackStartPlan> {
    if windowed.is_empty() {
        return None;
    }
    let rel = rel_selected.min(windowed.len() - 1);
    if windowed.iter().all(track_uses_store_catalog_id) {
        return Some(PlaybackStartPlan {
            initial: PlannedPlaybackSegment::Store {
                tracks: windowed.to_vec(),
                selected_index: rel,
            },
            queue_later: Vec::new(),
            started_via_library_params: false,
            loaded_prefix_offset: 0,
            loaded_initial_end_offset: windowed.len() - 1,
        });
    }

    if !track_uses_store_catalog_id(&windowed[rel]) {
        return Some(PlaybackStartPlan {
            initial: PlannedPlaybackSegment::Library {
                tracks: vec![windowed[rel].clone()],
            },
            queue_later: split_contiguous_playback_runs(&windowed[rel + 1..]),
            started_via_library_params: true,
            loaded_prefix_offset: rel,
            loaded_initial_end_offset: rel,
        });
    }

    let mut run_start = rel;
    while run_start > 0 && track_uses_store_catalog_id(&windowed[run_start - 1]) {
        run_start -= 1;
    }
    let mut run_end = rel;
    while run_end + 1 < windowed.len() && track_uses_store_catalog_id(&windowed[run_end + 1]) {
        run_end += 1;
    }

    Some(PlaybackStartPlan {
        initial: PlannedPlaybackSegment::Store {
            tracks: windowed[run_start..=run_end].to_vec(),
            selected_index: rel - run_start,
        },
        queue_later: split_contiguous_playback_runs(&windowed[run_end + 1..]),
        started_via_library_params: false,
        loaded_prefix_offset: run_start,
        loaded_initial_end_offset: run_end,
    })
}

const PENDING_QUEUE_LATER_MAX_AGE: Duration = Duration::from_secs(10);
const PENDING_QUEUE_LATER_STORE_STEP_WAIT: Duration = Duration::from_millis(1200);
const OUTGOING_PQI_GUARD_MAX_AGE: Duration = Duration::from_millis(2200);

#[derive(Clone, Debug, PartialEq)]
struct PendingQueueLater {
    cmd_epoch: u64,
    /// `"queueLater"` for `storeParams`-started sessions (appends after the loaded catalog run)
    /// or `"queueNext"` for `libraryParams`-started sessions (inserts directly after the single
    /// uploaded track, ahead of AMPLibraryAgent's auto-populated library tail, using reversed run order).
    queue_action: &'static str,
    runs: VecDeque<PlannedPlaybackSegment>,
    armed_at: Instant,
    /// When an async `storeParams` `queueLater`/`queueNext` run was just sent and MORE runs remain
    /// behind it, record `(sent_at, prev_up_next_len)` so we don't cancel its in-flight
    /// `mPreflightHandler` inside `AMPLibraryAgent` (`PlaybackManager::StartPlayback`) before it commits.
    awaiting_store_run_since: Option<(Instant, usize)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PendingQueueLaterAction {
    Discard,
    Wait,
    DispatchNext,
}

impl PendingQueueLater {
    fn new(
        cmd_epoch: u64,
        mut runs: Vec<PlannedPlaybackSegment>,
        started_via_library_params: bool,
        now: Instant,
    ) -> Option<Self> {
        if cmd_epoch == 0 || runs.is_empty() {
            return None;
        }
        let queue_action = if started_via_library_params {
            // `queueNext` prepends each batch immediately after `current`, so dispatch runs
            // in reverse order to preserve exact playlist order at the very front of `up_next`.
            runs.reverse();
            "queueNext"
        } else {
            "queueLater"
        };
        Some(Self {
            cmd_epoch,
            queue_action,
            runs: VecDeque::from(runs),
            armed_at: now,
            awaiting_store_run_since: None,
        })
    }

    fn evaluate(
        &self,
        snap: &SharedSnapshot,
        live_up_next_len: Option<usize>,
        now: Instant,
    ) -> PendingQueueLaterAction {
        if self.runs.is_empty() {
            return PendingQueueLaterAction::Discard;
        }
        if !snap.active
            || snap.status == "Stopped"
            || snap.cmd_epoch != self.cmd_epoch
            || now.saturating_duration_since(self.armed_at) >= PENDING_QUEUE_LATER_MAX_AGE
        {
            return PendingQueueLaterAction::Discard;
        }
        if !snap.is_primary_play_settled_for_epoch(self.cmd_epoch) {
            return PendingQueueLaterAction::Wait;
        }
        if let Some((sent_at, prev_up_next_len)) = self.awaiting_store_run_since {
            let grew = live_up_next_len.is_some_and(|n| n > prev_up_next_len);
            let timed_out =
                now.saturating_duration_since(sent_at) >= PENDING_QUEUE_LATER_STORE_STEP_WAIT;
            if !grew && !timed_out {
                return PendingQueueLaterAction::Wait;
            }
        }
        PendingQueueLaterAction::DispatchNext
    }

    /// Extracts all remaining deferred upcoming tracks in chronological playback order.
    fn chronological_tracks(&self) -> Vec<AgentTrackInput> {
        let mut out = Vec::new();
        let push_seg = |seg: &PlannedPlaybackSegment, acc: &mut Vec<AgentTrackInput>| match seg {
            PlannedPlaybackSegment::Store { tracks, .. }
            | PlannedPlaybackSegment::Library { tracks } => acc.extend(tracks.iter().cloned()),
        };
        if self.queue_action == "queueNext" {
            for seg in self.runs.iter().rev() {
                push_seg(seg, &mut out);
            }
        } else {
            for seg in &self.runs {
                push_seg(seg, &mut out);
            }
        }
        out
    }
}

/// When the user clicks Next while `pending_queue_later` still holds deferred upcoming tracks that
/// have NOT yet been flushed into `AMPLibraryAgent`, returns `Some((queue, next_idx))` so we play
/// the next track directly instead of cancelling `pending_queue_later` and sending `SkipNext` into
/// an empty up-next queue!
#[allow(clippy::too_many_arguments)]
fn resolve_direct_next_from_pending_queue(
    pending_queue_later: Option<&PendingQueueLater>,
    last_queue: &[AgentTrackInput],
    last_queue_pos: usize,
    shared_queue: &[AgentTrackInput],
    cur_aid: Option<&str>,
    cur_req_id: Option<&str>,
    cur_lib_id: Option<&str>,
    cloud_lib_id_cache: &HashMap<String, String>,
) -> Option<(Vec<AgentTrackInput>, usize)> {
    let pending = pending_queue_later.filter(|p| !p.runs.is_empty())?;
    if !last_queue.is_empty() {
        let cur_idx = find_track_pos_in_queue(
            last_queue,
            cur_aid,
            cur_req_id,
            cur_req_id,
            cur_lib_id,
            cloud_lib_id_cache,
        )
        .or_else(|| (last_queue_pos < last_queue.len()).then_some(last_queue_pos));
        if let Some(idx) = cur_idx {
            if idx + 1 < last_queue.len() {
                return Some((last_queue.to_vec(), idx + 1));
            }
        }
    }
    if !shared_queue.is_empty() {
        if let Some(idx) = find_track_pos_in_queue(
            shared_queue,
            cur_aid,
            cur_req_id,
            cur_req_id,
            cur_lib_id,
            cloud_lib_id_cache,
        ) {
            if idx + 1 < shared_queue.len() {
                return Some((shared_queue.to_vec(), idx + 1));
            }
        }
    }
    let upcoming = pending.chronological_tracks();
    (!upcoming.is_empty()).then_some((upcoming, 0))
}

/// Decides whether `Play (5001)` must be explicitly issued after `SkipNext` / `SkipPrevious`.
/// `AMPLibraryAgent` preserves paused transport across `SkipNext`/`SkipPrevious`, so skipping while
/// paused (or settling at `Paused` on the new item) would otherwise leave silence.
#[allow(clippy::too_many_arguments)]
fn should_send_play_after_skip(
    was_paused_before_skip: bool,
    used_start_or_queue_play: bool,
    reconnected_fresh: bool,
    optimistic_pause_active: bool,
    settled_active: bool,
    settled_status: &str,
    settled_play_btn_shows_pause: bool,
    settled_awaiting_onset: bool,
) -> bool {
    if used_start_or_queue_play || reconnected_fresh || optimistic_pause_active {
        return false;
    }
    if was_paused_before_skip {
        return true;
    }
    settled_active
        && settled_status == "Paused"
        && !settled_play_btn_shows_pause
        && !settled_awaiting_onset
}

/// Resolves `(target_adam_id, target_req_id, target_pos_sec)` when a COM reconnect occurs during
/// `"play"`, `"next"`, or `"prev"`, ensuring `"next"` / `"prev"` land on the intended track rather
/// than replaying the old `prev_aid`.
fn resolve_reconnect_target_for_action(
    queue: &[AgentTrackInput],
    action: &str,
    prev_aid: Option<&str>,
    prev_req_id: Option<&str>,
    prev_lib_id: Option<&str>,
    prev_pos: f64,
    cloud_lib_id_cache: &HashMap<String, String>,
) -> (Option<String>, Option<String>, f64) {
    match action {
        "next" => {
            if let Some(cur_idx) = find_track_pos_in_queue(
                queue,
                prev_aid,
                prev_req_id,
                prev_req_id,
                prev_lib_id,
                cloud_lib_id_cache,
            ) {
                if let Some(next_tr) = queue.get(cur_idx + 1) {
                    return (
                        Some(next_tr.effective_adam_id()),
                        Some(next_tr.id.clone()),
                        0.0,
                    );
                }
            }
            (
                prev_aid.map(str::to_string),
                prev_req_id.map(str::to_string),
                0.0,
            )
        }
        "prev" => {
            if prev_pos > 3.0 {
                return (
                    prev_aid.map(str::to_string),
                    prev_req_id.map(str::to_string),
                    0.0,
                );
            }
            if let Some(cur_idx) = find_track_pos_in_queue(
                queue,
                prev_aid,
                prev_req_id,
                prev_req_id,
                prev_lib_id,
                cloud_lib_id_cache,
            ) {
                if let Some(prev_tr) = cur_idx.checked_sub(1).and_then(|pi| queue.get(pi)) {
                    return (
                        Some(prev_tr.effective_adam_id()),
                        Some(prev_tr.id.clone()),
                        0.0,
                    );
                }
            }
            (
                prev_aid.map(str::to_string),
                prev_req_id.map(str::to_string),
                0.0,
            )
        }
        _ => (
            prev_aid.map(str::to_string),
            prev_req_id.map(str::to_string),
            prev_pos,
        ),
    }
}

/// Asymmetric bidirectional soft-PLL for `Playing` `currentTime` callbacks:
/// - During `post_resume_resync_active`, snaps immediately with zero deadband.
/// - Otherwise leaves steady-state `-95ms < err <= +45ms` untouched (absorbing delayed HLS
///   `LoadedTimeRangesChanged` jitter up to ~90ms without pulling backward), nudges
///   `err <= -95ms` or `err > +45ms` (with `|err| < 140ms`) bidirectionally by 25%, and
///   snaps directly once `|err| >= 140ms`.
#[inline]
fn compute_playing_pll_position(
    cur_pos_before: f64,
    effective_t: f64,
    post_resume_resync_active: bool,
) -> Option<f64> {
    if post_resume_resync_active {
        return Some(effective_t.max(0.0));
    }
    let err = effective_t - cur_pos_before;
    if err > -0.095 && err <= 0.045 {
        None
    } else if err.abs() < 0.14 {
        Some((cur_pos_before + 0.25 * err).max(0.0))
    } else {
        Some(effective_t.max(0.0))
    }
}

const PENDING_USER_QUEUE_NEXT_MAX_AGE: Duration = Duration::from_secs(15);

#[derive(Clone, Debug, PartialEq)]
struct PendingQueueNextEntry {
    track: AgentTrackInput,
    cmd_epoch: u64,
}

#[derive(Clone, Debug, PartialEq)]
struct PendingUserQueueNext {
    cmd_epoch: u64,
    /// FIFO queue of user `"Play Next"` requests deferred while primary playback is settling,
    /// `pending_queue_later` is draining, or a previous async `storeParams` `"queueNext"` is
    /// in flight. Dispatched oldest-first (`pop_front`) via `"queueNext"`: because
    /// `AMPLibraryAgent` prepends each `"queueNext"` at `upNext[0]`, clicking Play Next on `A`
    /// then `B` dispatches `A` then `B`, producing `[B, A, ...]` at `upNext[0..]` matching
    /// `SHARED.queue_tracks`.
    entries: VecDeque<PendingQueueNextEntry>,
    armed_at: Instant,
    /// When an async `storeParams` queue operation was just dispatched and more user `"queueNext"`
    /// items remain behind it, record `(sent_at, prev_up_next_len)` so we don't cancel its
    /// in-flight `mPreflightHandler` slot inside `AMPLibraryAgent`.
    awaiting_store_run_since: Option<(Instant, usize)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PendingUserQueueNextAction {
    Discard,
    Wait,
    DispatchNext,
}

impl PendingUserQueueNext {
    fn new(cmd_epoch: u64, track: AgentTrackInput, now: Instant) -> Self {
        let mut entries = VecDeque::new();
        entries.push_back(PendingQueueNextEntry { track, cmd_epoch });
        Self {
            cmd_epoch,
            entries,
            armed_at: now,
            awaiting_store_run_since: None,
        }
    }

    fn enqueue(&mut self, track: AgentTrackInput, now: Instant) {
        self.entries.push_back(PendingQueueNextEntry {
            track,
            cmd_epoch: self.cmd_epoch,
        });
        self.armed_at = now;
    }

    fn into_undispatched_tracks(self) -> Vec<AgentTrackInput> {
        self.entries.into_iter().map(|e| e.track).collect()
    }

    fn evaluate(
        &self,
        snap: &SharedSnapshot,
        has_pending_queue_later: bool,
        live_up_next_len: Option<usize>,
        now: Instant,
    ) -> PendingUserQueueNextAction {
        if self.entries.is_empty() {
            return PendingUserQueueNextAction::Discard;
        }
        if !snap.active
            || snap.status == "Stopped"
            || snap.cmd_epoch != self.cmd_epoch
            || now.saturating_duration_since(self.armed_at) >= PENDING_USER_QUEUE_NEXT_MAX_AGE
        {
            return PendingUserQueueNextAction::Discard;
        }
        if has_pending_queue_later || !snap.is_playback_settled_for_queue_next() {
            return PendingUserQueueNextAction::Wait;
        }
        if let Some((sent_at, prev_up_next_len)) = self.awaiting_store_run_since {
            let grew = live_up_next_len.is_some_and(|n| n > prev_up_next_len);
            let timed_out =
                now.saturating_duration_since(sent_at) >= PENDING_QUEUE_LATER_STORE_STEP_WAIT;
            if !grew && !timed_out {
                return PendingUserQueueNextAction::Wait;
            }
        }
        PendingUserQueueNextAction::DispatchNext
    }
}

/// Inserts `track` immediately AFTER the currently playing track inside `queue` and returns
/// the insertion index.
/// - Non-empty `queue` with `cur_pos = Some(idx)` (`idx < queue.len()`): inserts at `idx + 1`.
/// - Non-empty `queue` with `cur_pos = None` (or out of bounds): inserts at `1.min(queue.len())`.
/// - Empty `queue`: if `current_fallback` has a non-empty title, pushes `[cur, track]` (returns `1`);
///   otherwise pushes `[track]` (returns `0`).
pub(crate) fn insert_track_after_current_in_queue(
    queue: &mut Vec<AgentTrackInput>,
    track: AgentTrackInput,
    cur_pos: Option<usize>,
    current_fallback: Option<AgentTrackInput>,
) -> usize {
    if queue.is_empty() {
        if let Some(cur) = current_fallback.filter(|c| !c.name.trim().is_empty()) {
            queue.push(cur);
            queue.push(track);
            return 1;
        }
        queue.push(track);
        return 0;
    }
    let insert_idx = match cur_pos {
        Some(idx) if idx < queue.len() => idx + 1,
        _ => 1.min(queue.len()),
    };
    queue.insert(insert_idx, track);
    insert_idx
}

fn queue_track_matches_entry(candidate: &AgentTrackInput, target: &AgentTrackInput) -> bool {
    if candidate == target {
        return true;
    }
    let tid = target.id.trim();
    if !tid.is_empty() && candidate.id.trim() == tid {
        return true;
    }
    let taid = target.effective_adam_id_str();
    if !taid.is_empty() && candidate.effective_adam_id_str() == taid {
        return true;
    }
    if tid.is_empty() && taid.is_empty() {
        let tname = target.name.trim();
        if !tname.is_empty()
            && candidate.name.trim() == tname
            && candidate.artist_name.trim() == target.artist_name.trim()
        {
            return true;
        }
    }
    false
}

fn find_rollback_index(
    queue: &[AgentTrackInput],
    tracked_cur: Option<usize>,
    target: &AgentTrackInput,
) -> Option<usize> {
    let start = tracked_cur.map(|p| p + 1).unwrap_or(0);
    if start < queue.len() {
        if let Some(rel) = queue[start..].iter().position(|cand| cand == target) {
            return Some(start + rel);
        }
        if let Some(rel) = queue[start..]
            .iter()
            .position(|cand| queue_track_matches_entry(cand, target))
        {
            return Some(start + rel);
        }
    }
    let limit = tracked_cur?;
    if let Some(idx) = queue[..limit].iter().rposition(|cand| cand == target) {
        return Some(idx);
    }
    queue[..limit]
        .iter()
        .rposition(|cand| queue_track_matches_entry(cand, target))
}

fn rollback_undispatched_queue_next_entries_with_indices(
    queue: &mut Vec<AgentTrackInput>,
    cur_pos: Option<usize>,
    undispatched: &[AgentTrackInput],
    mut on_removed_idx: impl FnMut(usize),
) -> usize {
    if queue.is_empty() || undispatched.is_empty() {
        return 0;
    }
    let mut tracked_cur = cur_pos.filter(|&p| p < queue.len());
    let mut removed = 0usize;
    for target in undispatched {
        if let Some(idx) = find_rollback_index(queue, tracked_cur, target) {
            queue.remove(idx);
            removed += 1;
            on_removed_idx(idx);
            if let Some(c) = tracked_cur {
                if idx < c {
                    tracked_cur = Some(c - 1);
                }
            }
        }
    }
    removed
}

/// Removes one matching occurrence per undispatched deferred `"queueNext"` track from `queue`,
/// searching from `cur_pos.map(|p| p + 1).unwrap_or(0)` onward first and falling back to indices
/// strictly before `cur_pos` only if playback moved past the optimistically inserted entry.
/// Never removes the currently playing track at `cur_pos`. Returns the number of entries removed.
pub(crate) fn rollback_undispatched_queue_next_entries(
    queue: &mut Vec<AgentTrackInput>,
    cur_pos: Option<usize>,
    undispatched: &[AgentTrackInput],
) -> usize {
    rollback_undispatched_queue_next_entries_with_indices(queue, cur_pos, undispatched, |_| {})
}

fn find_track_pos_in_queue(
    queue: &[AgentTrackInput],
    adam_id: Option<&str>,
    cloud_id: Option<&str>,
    req_id: Option<&str>,
    lib_item_id: Option<&str>,
    cloud_lib_cache: &HashMap<String, String>,
) -> Option<usize> {
    let cid = cloud_id.map(str::trim).filter(|s| !s.is_empty());
    let aid = adam_id.map(str::trim).filter(|s| !s.is_empty());
    let rid = req_id.map(str::trim).filter(|s| !s.is_empty());
    let lid = lib_item_id.map(str::trim).filter(|s| !s.is_empty());

    if let Some(c) = cid {
        if let Some(pos) = queue
            .iter()
            .position(|t| t.id.trim() == c || t.effective_adam_id_str() == c)
        {
            return Some(pos);
        }
    }
    if let Some(a) = aid {
        if let Some(pos) = queue
            .iter()
            .position(|t| t.effective_adam_id_str() == a || t.id.trim() == a)
        {
            return Some(pos);
        }
    }
    // Check live descriptor `libraryItemID` (via `cloud_lib_cache`) BEFORE `req_id`
    // so gapless auto-advance to a pure uploaded track never matches a stale `requested_track_id`.
    if let Some(l) = lid {
        if let Some(pos) = queue
            .iter()
            .position(|t| cloud_lib_cache.get(t.id.trim()).map(String::as_str) == Some(l))
        {
            return Some(pos);
        }
    }
    if let Some(r) = rid {
        if let Some(pos) = queue
            .iter()
            .position(|t| t.id.trim() == r || t.effective_adam_id_str() == r)
        {
            return Some(pos);
        }
    }
    None
}

fn find_track_pos_in_queue_with_meta_fallback(
    queue: &[AgentTrackInput],
    adam_id: Option<&str>,
    cloud_id: Option<&str>,
    req_id: Option<&str>,
    lib_item_id: Option<&str>,
    title: &str,
    artist: &str,
    cloud_lib_cache: &HashMap<String, String>,
) -> Option<usize> {
    if let Some(pos) = find_track_pos_in_queue(
        queue,
        adam_id,
        cloud_id,
        req_id,
        lib_item_id,
        cloud_lib_cache,
    ) {
        return Some(pos);
    }
    let raw_title = title.trim();
    if raw_title.is_empty() || is_transient_playback_placeholder_title(raw_title) {
        return None;
    }
    let title_norm = crate::backends::normalize_match_text(raw_title);
    if title_norm.is_empty() {
        return None;
    }
    let artist_norm = crate::backends::normalize_match_text(artist);
    if !artist_norm.is_empty() {
        if let Some(pos) = queue.iter().position(|t| {
            crate::backends::normalize_match_text(&t.name) == title_norm && {
                let ta = crate::backends::normalize_match_text(&t.artist_name);
                !ta.is_empty()
                    && (ta == artist_norm || ta.contains(&artist_norm) || artist_norm.contains(&ta))
            }
        }) {
            return Some(pos);
        }
        if let Some(pos) = queue.iter().position(|t| {
            crate::backends::normalize_match_text(&t.name) == title_norm
                && crate::backends::normalize_match_text(&t.artist_name).is_empty()
        }) {
            return Some(pos);
        }
        let mut unique_match = None;
        for (idx, t) in queue.iter().enumerate() {
            if crate::backends::normalize_match_text(&t.name) == title_norm {
                if unique_match.is_some() {
                    return None;
                }
                unique_match = Some(idx);
            }
        }
        return unique_match;
    }
    queue
        .iter()
        .position(|t| crate::backends::normalize_match_text(&t.name) == title_norm)
}

fn cache_track_meta_in_snapshot(snap: &mut SharedSnapshot, t: &AgentTrackInput) {
    let meta = CachedTrackMeta {
        title: t.name.clone(),
        artist: t.artist_name.clone(),
        album: t.album_name.clone(),
        duration_sec: t.duration_sec,
        artwork_url: t.artwork_url.clone(),
        audio_quality: format_audio_traits_badge(&t.audio_traits),
    };
    let aid = t.effective_adam_id();
    if !aid.is_empty() {
        if !t.audio_traits.is_empty() {
            snap.track_traits_cache
                .insert(aid.clone(), t.audio_traits.clone());
        }
        snap.track_cache.insert(aid.clone(), meta.clone());
    }
    let raw_id = t.id.trim();
    if !raw_id.is_empty() && raw_id != aid {
        if !t.audio_traits.is_empty() {
            snap.track_traits_cache
                .insert(raw_id.to_string(), t.audio_traits.clone());
        }
        snap.track_cache.insert(raw_id.to_string(), meta);
    }
}

fn snapshot_current_track_fallback(snap: &SharedSnapshot) -> Option<AgentTrackInput> {
    let title = snap.title.trim();
    if title.is_empty() || is_transient_playback_placeholder_title(title) {
        return None;
    }
    let desc_ids = extract_track_identities_from_desc(snap.current_descriptor.as_ref());
    let raw_aid = snap
        .adam_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or(desc_ids.primary_id.as_deref());
    let catalog_id = raw_aid
        .filter(|id| crate::am_api::is_apple_catalog_numeric_id(id))
        .map(str::to_string);
    let id = snap
        .requested_track_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or(desc_ids.cloud_universal_id.as_deref())
        .or(raw_aid)
        .or(desc_ids.library_item_id.as_deref())
        .unwrap_or_default()
        .to_string();
    let audio_traits = raw_aid
        .and_then(|aid| snap.track_traits_cache.get(aid).cloned())
        .unwrap_or_default();
    let kind = snap
        .current_descriptor
        .as_ref()
        .and_then(|d| d.get("kind"))
        .and_then(PlistValue::as_str)
        .map(str::to_string)
        .or_else(|| Some("song".to_string()));
    Some(AgentTrackInput {
        id,
        catalog_id,
        kind,
        name: title.to_string(),
        artist_name: snap.artist.clone(),
        album_name: snap.album.clone(),
        duration_sec: snap.duration_sec,
        artwork_url: snap.artwork_url.clone(),
        audio_traits,
    })
}

fn parse_queue_item_plist_to_track(
    item: &PlistValue,
    track_cache: &BoundedLruMap<CachedTrackMeta>,
    traits_cache: &BoundedLruMap<Vec<String>>,
) -> Option<AgentTrackInput> {
    let item_desc = item.get("descriptor");
    let ids = extract_track_identities_from_desc(item_desc);
    let line1 = item
        .get("line1")
        .and_then(PlistValue::as_str)
        .unwrap_or_default()
        .trim();
    let line2 = item
        .get("line2")
        .and_then(PlistValue::as_str)
        .unwrap_or_default()
        .trim();
    let dur = item
        .get("duration")
        .and_then(PlistValue::as_f64)
        .unwrap_or(0.0);

    let cached = ids
        .primary_id
        .as_deref()
        .and_then(|id| track_cache.get(id))
        .or_else(|| {
            ids.cloud_universal_id
                .as_deref()
                .and_then(|id| track_cache.get(id))
        })
        .or_else(|| {
            ids.library_item_id
                .as_deref()
                .and_then(|id| track_cache.get(id))
        });

    let title = if let Some(m) = cached.filter(|m| !m.title.trim().is_empty()) {
        m.title.clone()
    } else if !line1.is_empty() && !is_transient_playback_placeholder_title(line1) {
        line1.to_string()
    } else {
        return None;
    };

    let (line2_artist, line2_album) = if let Some((ar, al)) = line2.split_once(" — ") {
        (ar.trim().to_string(), al.trim().to_string())
    } else {
        (line2.to_string(), String::new())
    };

    let artist_name = cached
        .map(|m| m.artist.clone())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(line2_artist);
    let album_name = cached
        .map(|m| m.album.clone())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(line2_album);
    let duration_sec = if dur > 0.0 {
        dur
    } else {
        cached.map(|m| m.duration_sec).unwrap_or(0.0)
    };
    let artwork_url = cached.and_then(|m| m.artwork_url.clone());

    let catalog_id = ids
        .primary_id
        .as_deref()
        .filter(|id| crate::am_api::is_apple_catalog_numeric_id(id))
        .map(str::to_string);
    let id = ids
        .cloud_universal_id
        .clone()
        .or(catalog_id.clone())
        .or(ids.primary_id.clone())
        .or(ids.library_item_id.clone())
        .unwrap_or_default();
    let audio_traits = ids
        .primary_id
        .as_deref()
        .and_then(|k| traits_cache.get(k).cloned())
        .or_else(|| {
            ids.cloud_universal_id
                .as_deref()
                .and_then(|k| traits_cache.get(k).cloned())
        })
        .or_else(|| {
            ids.library_item_id
                .as_deref()
                .and_then(|k| traits_cache.get(k).cloned())
        })
        .unwrap_or_default();
    let kind = item_desc
        .and_then(|d| d.get("kind"))
        .and_then(PlistValue::as_str)
        .map(str::to_string)
        .or_else(|| Some("song".to_string()));

    Some(AgentTrackInput {
        id,
        catalog_id,
        kind,
        name: title,
        artist_name,
        album_name,
        duration_sec,
        artwork_url,
        audio_traits,
    })
}

fn apply_queue_next_to_shared_snapshot(
    snap: &mut SharedSnapshot,
    track: AgentTrackInput,
    cloud_lib_cache: &HashMap<String, String>,
    live_seed: Option<Vec<AgentTrackInput>>,
) -> (usize, SmtcState) {
    cache_track_meta_in_snapshot(snap, &track);
    if snap.queue_tracks.is_empty() {
        if let Some(seed) = live_seed {
            for t in &seed {
                cache_track_meta_in_snapshot(snap, t);
            }
            snap.queue_tracks = seed;
        }
    }
    let desc_ids = extract_track_identities_from_desc(snap.current_descriptor.as_ref());
    let adam_id = snap
        .adam_id
        .as_deref()
        .or(desc_ids.primary_id.as_deref());
    let cloud_id = desc_ids.cloud_universal_id.as_deref();
    let req_id = snap.requested_track_id.as_deref();
    let lib_id = desc_ids
        .library_item_id
        .as_deref()
        .or(snap.requested_library_item_id.as_deref());
    let cur_pos = find_track_pos_in_queue_with_meta_fallback(
        &snap.queue_tracks,
        adam_id,
        cloud_id,
        req_id,
        lib_id,
        &snap.title,
        &snap.artist,
        cloud_lib_cache,
    );
    let current_fallback = snapshot_current_track_fallback(snap);
    let insert_idx = insert_track_after_current_in_queue(
        &mut snap.queue_tracks,
        track,
        cur_pos,
        current_fallback,
    );
    let state = snap.to_smtc_state();
    (insert_idx, state)
}

fn rollback_queue_next_from_shared_snapshot(
    snap: &mut SharedSnapshot,
    expected_cmd_epoch: u64,
    undispatched: &[AgentTrackInput],
    cloud_lib_cache: &HashMap<String, String>,
) -> usize {
    if undispatched.is_empty() || snap.cmd_epoch != expected_cmd_epoch {
        return 0;
    }
    let desc_ids = extract_track_identities_from_desc(snap.current_descriptor.as_ref());
    let adam_id = snap
        .adam_id
        .as_deref()
        .or(desc_ids.primary_id.as_deref());
    let cloud_id = desc_ids.cloud_universal_id.as_deref();
    let req_id = snap.requested_track_id.as_deref();
    let lib_id = desc_ids
        .library_item_id
        .as_deref()
        .or(snap.requested_library_item_id.as_deref());
    let cur_pos = find_track_pos_in_queue_with_meta_fallback(
        &snap.queue_tracks,
        adam_id,
        cloud_id,
        req_id,
        lib_id,
        &snap.title,
        &snap.artist,
        cloud_lib_cache,
    );
    rollback_undispatched_queue_next_entries(&mut snap.queue_tracks, cur_pos, undispatched)
}

pub const TRACK_META_CACHE_MAX_ENTRIES: usize = 4096;
pub const TRACK_TRAITS_CACHE_MAX_ENTRIES: usize = 4096;
pub const HLS_MANIFEST_CACHE_MAX_ENTRIES: usize = 2048;
pub const AGENT_LYRICS_CACHE_MAX_ENTRIES: usize = 32;

/// Amortized-O(1) bounded true-LRU map backed by a `HashMap` + monotonic stamp `VecDeque`.
/// Eliminates both unbounded long-session memory growth and full-`.clear()` cache avalanches.
#[derive(Clone, Debug)]
pub struct BoundedLruMap<V> {
    map: HashMap<String, (V, u64)>,
    order: VecDeque<(String, u64)>,
    tick: u64,
    max_entries: usize,
}

impl<V> BoundedLruMap<V> {
    pub fn new(max_entries: usize) -> Self {
        let cap = max_entries.max(1);
        Self {
            map: HashMap::new(),
            order: VecDeque::new(),
            tick: 0,
            max_entries: cap,
        }
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.map.len()
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }

    #[inline]
    pub fn max_entries(&self) -> usize {
        self.max_entries
    }

    #[inline]
    pub fn contains_key(&self, key: &str) -> bool {
        self.map.contains_key(key)
    }

    #[inline]
    pub fn get(&self, key: &str) -> Option<&V> {
        self.map.get(key).map(|(v, _)| v)
    }

    fn next_tick(&mut self) -> u64 {
        self.tick = self.tick.wrapping_add(1);
        self.tick
    }

    fn compact_if_bloated(&mut self) {
        if self.order.len() <= self.max_entries.saturating_mul(4).max(32) {
            return;
        }
        let map = &self.map;
        self.order
            .retain(|(k, stamp)| map.get(k).is_some_and(|(_, cur)| *cur == *stamp));
    }

    pub fn insert(&mut self, key: String, value: V) {
        let stamp = self.next_tick();
        self.map.insert(key.clone(), (value, stamp));
        self.order.push_back((key, stamp));
        while self.map.len() > self.max_entries {
            let Some((old_k, old_stamp)) = self.order.pop_front() else {
                break;
            };
            let is_live = self
                .map
                .get(&old_k)
                .is_some_and(|(_, cur)| *cur == old_stamp);
            if is_live {
                self.map.remove(&old_k);
            }
        }
        self.compact_if_bloated();
    }

    pub fn touch(&mut self, key: &str) {
        if !self.map.contains_key(key) {
            return;
        }
        let stamp = self.next_tick();
        if let Some(entry) = self.map.get_mut(key) {
            entry.1 = stamp;
        }
        self.order.push_back((key.to_string(), stamp));
        self.compact_if_bloated();
    }

    pub fn get_cloned_touch(&mut self, key: &str) -> Option<V>
    where
        V: Clone,
    {
        let val = self.map.get(key).map(|(v, _)| v.clone())?;
        self.touch(key);
        Some(val)
    }
}

static NEXT_MISMATCH_EVENT_ID: AtomicU64 = AtomicU64::new(1);
const RECENT_MISMATCH_RING_CAP: usize = 10;
const PENDING_MISMATCH_QUEUE_CAP: usize = 32;
const SKIP_NOOP_DETECT_DELAY: Duration = Duration::from_millis(1600);
const PLAY_TRACK_EXPECTATION_MAX_AGE: Duration = Duration::from_secs(12);

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlaybackMismatchEvent {
    pub id: u64,
    pub kind: String,              // "play_track_mismatch" | "skip_noop" | "command_error"
    pub timestamp_display: String, // local HH:MM:SS
    pub command_name: String,
    pub command_id: u32,
    pub expected_title: String,
    pub expected_adam_id: String,
    pub actual_title: String,
    pub actual_adam_id: String,
    pub err_code: i64,
    pub summary: String,
    pub detail: String,
    pub is_agent_outdated: bool,
}

#[derive(Clone, Debug)]
enum PendingPlaybackExpectation {
    PlayTrack {
        cmd_epoch: u64,
        command_id: u32,
        expected_adam_id: String,
        expected_requested_id: String,
        expected_library_item_id: Option<String>,
        expected_title: String,
        expected_artist: String,
        sent_params_summary: String,
        sent_at: Instant,
    },
    SkipTrack {
        cmd_epoch: u64,
        action: String, // "next" | "prev"
        command_id: u32,
        from_pqi: Option<u64>,
        from_adam_id: Option<String>,
        from_title: String,
        from_pos_sec: f64,
        has_adjacent_track: bool,
        expected_next_title: String,
        expected_next_adam_id: String,
        saw_backend_restart_pos: bool,
        sent_at: Instant,
    },
}

#[cfg(target_os = "windows")]
fn format_local_hms() -> String {
    unsafe {
        use windows::Win32::System::SystemInformation::GetLocalTime;
        let st = GetLocalTime();
        format!("{:02}:{:02}:{:02}", st.wHour, st.wMinute, st.wSecond)
    }
}

#[cfg(not(target_os = "windows"))]
fn format_local_hms() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() % 86_400)
        .unwrap_or(0);
    format!(
        "{:02}:{:02}:{:02}",
        secs / 3600,
        (secs % 3600) / 60,
        secs % 60
    )
}

fn find_adjacent_queue_track(
    queue: &[AgentTrackInput],
    cur_adam_id: Option<&str>,
    cur_req_id: Option<&str>,
    action: &str,
) -> Option<(String, String)> {
    if queue.len() < 2 {
        return None;
    }
    let idx = queue.iter().position(|t| {
        let eff = t.effective_adam_id_str();
        cur_adam_id.is_some_and(|a| !a.is_empty() && (eff == a || t.id.trim() == a))
            || cur_req_id.is_some_and(|r| !r.is_empty() && (t.id.trim() == r || eff == r))
    })?;
    let target = match action {
        "next" => queue.get(idx + 1)?,
        "prev" => idx.checked_sub(1).and_then(|i| queue.get(i))?,
        _ => return None,
    };
    Some((target.name.clone(), target.effective_adam_id()))
}

fn is_transient_playback_placeholder_title(title: &str) -> bool {
    let trimmed = title
        .trim()
        .trim_end_matches(|c: char| matches!(c, '…' | '.' | '。' | '·') || c.is_whitespace())
        .trim();
    if trimmed.is_empty() {
        return false;
    }
    let lower = trimmed.to_lowercase();
    matches!(
        lower.as_str(),
        "正在连接"
            | "正在連線"
            | "正在加载"
            | "正在载入"
            | "加载中"
            | "載入中"
            | "连接中"
            | "連線中"
            | "缓冲中"
            | "緩衝中"
            | "准备中"
            | "準備中"
            | "connecting"
            | "loading"
            | "buffering"
            | "preparing"
            | "接続中"
            | "読み込み中"
            | "読込中"
            | "연결 중"
            | "로딩 중"
            | "불러오는 중"
            | "verbinden"
            | "laden"
            | "connexion"
            | "chargement"
            | "conectando"
            | "cargando"
    )
}

/// Returns `true` when `id` is Apple's synthetic ephemeral in-memory streaming DBID (`0x1`),
/// which `AMPLibraryAgent` attaches to intermediate connecting/buffering descriptors before
/// catalog `storeAdamID` and track metadata settle.
#[inline]
fn is_transient_placeholder_dbid(id: &str) -> bool {
    let trimmed = id.trim();
    trimmed.starts_with("DBID:0x0000000000000001-") || trimmed.starts_with("DBID:0x1-")
}

struct MismatchLogRecord {
    event: PlaybackMismatchEvent,
    report: crate::amp_compat::AmpCompatReport,
    sent_params_summary: String,
    actual_pqi: Option<u64>,
}

fn log_playback_mismatch(rec: &MismatchLogRecord) {
    let pkg = rec
        .report
        .package_version
        .map(|v| v.to_string())
        .unwrap_or_else(|| "none".to_string());
    let agent_ver = rec
        .report
        .agent_file_version
        .map(|v| v.to_string())
        .unwrap_or_else(|| "none".to_string());
    let ev = &rec.event;
    crate::logger::warn(
        "playback_mismatch",
        &format!(
            "id={} kind={} am_light=v{} | am_pkg={} agent_file={} outdated={} | profile={} source={} live_verified={} cmds=[{}] | cmd={}({}) err={} params=[{}] | expected=(title='{}' id='{}') actual=(title='{}' id='{}' pqi={:?}) | summary='{}' | detail='{}'",
            ev.id,
            ev.kind,
            env!("CARGO_PKG_VERSION"),
            pkg,
            agent_ver,
            ev.is_agent_outdated,
            rec.report.profile_id.as_str(),
            rec.report.resolution_source.as_str(),
            rec.report.live_verified,
            rec.report.core_cmd_summary(),
            ev.command_name,
            ev.command_id,
            ev.err_code,
            rec.sent_params_summary,
            ev.expected_title,
            ev.expected_adam_id,
            ev.actual_title,
            ev.actual_adam_id,
            rec.actual_pqi,
            ev.summary,
            ev.detail,
        ),
    );
}

#[derive(Clone, Debug)]
struct SharedSnapshot {
    connected: bool,
    agent_pid: Option<u32>,
    client_id: u32,
    state_code: i32,
    active: bool,
    status: String,
    adam_id: Option<String>,
    requested_track_id: Option<String>,
    requested_library_item_id: Option<String>,
    pqi_id: Option<u64>,
    transition_from_pqi: Option<u64>,
    cmd_in_flight: bool,
    pending_play_tracks: bool,
    cmd_epoch: u64,
    resolved_epoch: u64,
    /// Monotonic `cmd_epoch` whose primary playback item has actually settled in `AMPLibraryAgent`
    /// with a real non-outgoing `pqi_id` and non-placeholder metadata (past `"正在连接…"` / DBID=1).
    settled_play_epoch: u64,
    desired_playing: bool,
    audio_onset_watch_epoch: u64,
    play_btn_shows_pause: bool,
    seeking_in_flight: u32,
    current_descriptor: Option<PlistValue>,
    title: String,
    artist: String,
    album: String,
    duration_sec: f64,
    anchor_pos_sec: f64,
    anchor_instant: Option<Instant>,
    track_started_at: Option<Instant>,
    awaiting_audio_onset: bool,
    onset_playing_confirmed_at: Option<Instant>,
    scrubber_indeterminate: bool,
    can_be_positioned: bool,
    pending_reload_seek: Option<f64>,
    optimistic_seek_target: Option<(f64, Instant)>,
    optimistic_pause_until: Option<Instant>,
    post_resume_resync_until: Option<Instant>,
    artwork_url: Option<String>,
    audio_quality: Option<String>,
    live_agent_sample_rate: Option<u32>,
    live_agent_bit_depth: Option<u16>,
    live_agent_format: Option<String>,
    volume: f64,
    prefs: AudioPrefs,
    stream_specs: Option<crate::audio_viz::StreamAudioSpecs>,
    track_cache: BoundedLruMap<CachedTrackMeta>,
    track_traits_cache: BoundedLruMap<Vec<String>>,
    hls_cache: BoundedLruMap<String>,
    agent_lyrics_cache: BoundedLruMap<(String, bool)>,
    queue_tracks: Vec<AgentTrackInput>,
    compat_report: Option<crate::amp_compat::AmpCompatReport>,
    pending_expectation: Option<PendingPlaybackExpectation>,
    pending_mismatches: VecDeque<PlaybackMismatchEvent>,
    recent_mismatches: VecDeque<PlaybackMismatchEvent>,
}

impl Default for SharedSnapshot {
    fn default() -> Self {
        Self {
            connected: false,
            agent_pid: None,
            client_id: 0,
            state_code: 0,
            active: false,
            status: "Stopped".to_string(),
            adam_id: None,
            requested_track_id: None,
            requested_library_item_id: None,
            pqi_id: None,
            transition_from_pqi: None,
            cmd_in_flight: false,
            pending_play_tracks: false,
            cmd_epoch: 0,
            resolved_epoch: 0,
            settled_play_epoch: 0,
            desired_playing: false,
            audio_onset_watch_epoch: 0,
            play_btn_shows_pause: false,
            seeking_in_flight: 0,
            current_descriptor: None,
            title: String::new(),
            artist: String::new(),
            album: String::new(),
            duration_sec: 0.0,
            anchor_pos_sec: 0.0,
            anchor_instant: None,
            track_started_at: None,
            awaiting_audio_onset: false,
            onset_playing_confirmed_at: None,
            scrubber_indeterminate: false,
            can_be_positioned: false,
            pending_reload_seek: None,
            optimistic_seek_target: None,
            optimistic_pause_until: None,
            post_resume_resync_until: None,
            artwork_url: None,
            audio_quality: None,
            live_agent_sample_rate: None,
            live_agent_bit_depth: None,
            live_agent_format: None,
            volume: 0.75,
            prefs: AudioPrefs::default(),
            stream_specs: None,
            track_cache: BoundedLruMap::new(TRACK_META_CACHE_MAX_ENTRIES),
            track_traits_cache: BoundedLruMap::new(TRACK_TRAITS_CACHE_MAX_ENTRIES),
            hls_cache: BoundedLruMap::new(HLS_MANIFEST_CACHE_MAX_ENTRIES),
            agent_lyrics_cache: BoundedLruMap::new(AGENT_LYRICS_CACHE_MAX_ENTRIES),
            queue_tracks: Vec::new(),
            compat_report: None,
            pending_expectation: None,
            pending_mismatches: VecDeque::new(),
            recent_mismatches: VecDeque::new(),
        }
    }
}

fn format_specs_badge(sp: &crate::audio_viz::StreamAudioSpecs) -> String {
    let khz = (sp.sample_rate_hz as f64) / 1000.0;
    let sr_str = if (khz.fract()).abs() < 0.01 {
        format!("{:.0}kHz", khz)
    } else {
        format!("{:.1}kHz", khz)
    };
    if sp.codec.eq_ignore_ascii_case("ALAC") {
        let bd = sp.bit_depth.unwrap_or(24);
        if sp.hires_catalog_trait && sp.sample_rate_hz <= 48_000 {
            format!("Hi-Res ALAC {bd}-bit/最高192kHz")
        } else if sp.available_variants.is_empty() {
            format!("ALAC {bd}-bit / {sr_str}")
        } else {
            format!("ALAC {bd}-bit/{sr_str} • {} kbps", sp.bitrate_kbps)
        }
    } else if sp.tier_label.contains("全景声") {
        format!("Dolby Atmos • {} kbps", sp.bitrate_kbps)
    } else {
        format!("{} {sr_str} • {} kbps", sp.codec_label, sp.bitrate_kbps)
    }
}

impl SharedSnapshot {
    fn current_position_sec(&self) -> f64 {
        let mut pos = self.anchor_pos_sec;
        // Never advance playhead while FairPlay / HLS ALAC stream is still buffering (`awaiting_audio_onset`
        // or `scrubber_indeterminate`). When onset locks, `anchor_instant` is reset cleanly to `Instant::now()`
        // so there is ZERO teleport jump regardless of whether buffering took 0.3s or 4.5s!
        if self.status == "Playing" && !self.awaiting_audio_onset && !self.scrubber_indeterminate {
            if let Some(t0) = self.anchor_instant {
                pos += t0.elapsed().as_secs_f64();
            }
        }
        if self.duration_sec > 0.0 && pos > self.duration_sec {
            pos = self.duration_sec;
        }
        pos.max(0.0)
    }

    fn cache_lyrics_bounded(&mut self, aid: String, lyrics_body: String, is_ttml: bool) {
        if aid.is_empty() || lyrics_body.trim().is_empty() {
            return;
        }
        self.agent_lyrics_cache.insert(aid, (lyrics_body, is_ttml));
    }

    fn recompute_current_stream_specs(&mut self) {
        let aid_opt = self.adam_id.as_deref();
        let base_specs = aid_opt
            .and_then(|aid| self.hls_cache.get(aid))
            .and_then(|m3u8| {
                let spatial_ready = crate::audio_viz::is_default_endpoint_spatial_ready();
                crate::audio_viz::parse_enhanced_hls_variants_with_endpoint(
                    m3u8,
                    self.prefs.lossless_enabled,
                    self.prefs.streaming_audio_quality,
                    self.prefs.dolby_atmos_setting,
                    spatial_ready,
                )
            });
        let has_hires_trait = aid_opt
            .and_then(|aid| self.track_traits_cache.get(aid))
            .is_some_and(|tr| tr.iter().any(|t| t == "hi-res-lossless"))
            || self
                .audio_quality
                .as_deref()
                .is_some_and(|q| q.contains("Hi-Res"));
        self.stream_specs = crate::audio_viz::enrich_stream_specs_with_live_and_traits(
            base_specs,
            self.live_agent_sample_rate,
            self.live_agent_bit_depth,
            self.live_agent_format.as_deref(),
            has_hires_trait,
            self.prefs.lossless_enabled,
            self.prefs.streaming_audio_quality,
            self.prefs.dolby_atmos_setting,
        );
    }

    fn to_smtc_state(&self) -> SmtcState {
        let dynamic_badge = self
            .stream_specs
            .as_ref()
            .map(format_specs_badge)
            .or_else(|| self.audio_quality.clone())
            .or_else(|| self.active.then(|| "Apple Music 音频流".to_string()));

        let position_is_calibrated = !self.awaiting_audio_onset
            && !self.scrubber_indeterminate
            && (self.status != "Playing" || self.anchor_instant.is_some());
        SmtcState {
            active: self.active,
            app_id: "AMPLibraryAgent".to_string(),
            title: self.title.clone(),
            artist: self.artist.clone(),
            album: self.album.clone(),
            status: self.status.clone(),
            position_sec: self.current_position_sec(),
            duration_sec: self.duration_sec,
            thumbnail_base64: None,
            artwork_url: self.artwork_url.clone(),
            backend_mode: if self.active || self.connected {
                "agent".to_string()
            } else {
                String::new()
            },
            audio_quality: dynamic_badge,
            volume: Some(self.volume),
            agent_pid: self.agent_pid,
            adam_id: self.adam_id.clone(),
            stream_specs: self.stream_specs.clone(),
            sampled_at: if self.status == "Playing" && !position_is_calibrated {
                None
            } else {
                Some(Instant::now())
            },
            timeline_updated_univ: 0,
            position_is_calibrated,
        }
    }

    fn compat_report_snapshot(&self) -> crate::amp_compat::AmpCompatReport {
        self.compat_report.clone().unwrap_or_default()
    }

    fn push_mismatch_event(&mut self, event: PlaybackMismatchEvent) {
        while self.pending_mismatches.len() >= PENDING_MISMATCH_QUEUE_CAP {
            self.pending_mismatches.pop_front();
        }
        self.pending_mismatches.push_back(event.clone());
        while self.recent_mismatches.len() >= RECENT_MISMATCH_RING_CAP {
            self.recent_mismatches.pop_front();
        }
        self.recent_mismatches.push_back(event);
    }

    fn record_command_error_mismatch(
        &mut self,
        command_name: &str,
        command_id: u32,
        err_code: i64,
        expected_title: String,
        expected_adam_id: String,
        sent_params_summary: String,
    ) -> MismatchLogRecord {
        let report = self.compat_report_snapshot();
        let actual_title = self.title.clone();
        let actual_adam_id = self.adam_id.clone().unwrap_or_default();
        let summary = format!("播放指令 {command_name} ({command_id}) 返回错误码 err={err_code}");
        let detail = format!(
            "指令={}({}) · 错误码={} · 参数={} · 版本={} · 方案={}/{}",
            command_name,
            command_id,
            err_code,
            sent_params_summary,
            report.version_display(),
            report.profile_id.as_str(),
            report.resolution_source.as_str(),
        );
        let event = PlaybackMismatchEvent {
            id: NEXT_MISMATCH_EVENT_ID.fetch_add(1, Ordering::AcqRel),
            kind: "command_error".to_string(),
            timestamp_display: format_local_hms(),
            command_name: command_name.to_string(),
            command_id,
            expected_title,
            expected_adam_id,
            actual_title,
            actual_adam_id,
            err_code,
            summary,
            detail,
            is_agent_outdated: report.is_outdated,
        };
        self.push_mismatch_event(event.clone());
        MismatchLogRecord {
            event,
            report,
            sent_params_summary,
            actual_pqi: self.pqi_id,
        }
    }

    fn is_primary_play_settled_for_epoch(&self, epoch: u64) -> bool {
        epoch > 0
            && self.active
            && self.status != "Stopped"
            && self.cmd_epoch == epoch
            && self.resolved_epoch >= epoch
            && self.settled_play_epoch >= epoch
            && !self.pending_play_tracks
            && self.transition_from_pqi.is_none()
            && self.pqi_id.is_some()
            && !is_transient_playback_placeholder_title(&self.title)
    }

    fn is_playback_settled_for_queue_next(&self) -> bool {
        if !self.active
            || self.status == "Stopped"
            || self.pending_play_tracks
            || self.transition_from_pqi.is_some()
            || self.pqi_id.is_none()
            || is_transient_playback_placeholder_title(&self.title)
        {
            return false;
        }
        if self.cmd_epoch > 0 {
            self.is_primary_play_settled_for_epoch(self.cmd_epoch)
        } else {
            // Externally-started AMPLibraryAgent session (no PlayTracks epoch issued by AM-Light yet):
            // already settled once `GetPlayQueueState` populated a real `pqi_id` and non-placeholder title.
            !self.title.trim().is_empty() && self.settled_play_epoch >= 1
        }
    }

    fn expects_transient_dbid1(&self) -> bool {
        self.requested_library_item_id
            .as_deref()
            .is_some_and(is_transient_placeholder_dbid)
            || matches!(
                self.pending_expectation.as_ref(),
                Some(PendingPlaybackExpectation::PlayTrack {
                    expected_library_item_id: Some(ref el),
                    ..
                }) if is_transient_placeholder_dbid(el)
            )
    }

    /// Returns `true` when incoming playback metadata lacks a settled track identity and looks
    /// like a transient connecting/loading/buffering placeholder (e.g. `AMPLibraryAgent`'s
    /// intermediate `line1 = "正在连接…"` callback, with or without a synthetic
    /// `DBID:0x0000000000000001-...` `libraryItemID`).
    fn is_unsettled_placeholder_metadata(
        &self,
        actual_adam_id: Option<&str>,
        actual_title: Option<&str>,
        actual_artist: Option<&str>,
    ) -> bool {
        let act_title = actual_title.map(str::trim).filter(|s| !s.is_empty());
        // Known connecting/loading/buffering placeholder titles ALWAYS defer regardless of
        // whether `actual_adam_id` carries a synthetic `DBID:0x0000000000000001-...` or any ID.
        if act_title.is_some_and(is_transient_playback_placeholder_title) {
            return true;
        }
        let act_aid = actual_adam_id.map(str::trim).filter(|s| !s.is_empty());
        let expected_is_dbid1 = self.expects_transient_dbid1();
        if act_aid.is_some_and(is_transient_placeholder_dbid) && !expected_is_dbid1 {
            return true;
        }
        if act_aid.is_some() {
            return false;
        }
        let act_artist = actual_artist.map(str::trim).filter(|s| !s.is_empty());
        act_title.is_none()
            || (act_artist.is_none()
                && (self.scrubber_indeterminate
                    || self.awaiting_audio_onset
                    || !self.can_be_positioned
                    || self.duration_sec <= 0.0))
    }

    /// Evaluates whether a newly settled playback item matches the pending `PlayTracks` command.
    /// Returns `Some(MismatchLogRecord)` ONLY when track identity truly disagrees (excluding
    /// exact ID match, authoritative `cloudUniversalLibraryID`/`libraryItemID` match, library
    /// `i.*` -> catalog alias, storefront remap, and normalized title match).
    #[allow(dead_code)]
    fn evaluate_settled_play_track(
        &mut self,
        actual_adam_id: Option<&str>,
        actual_title: Option<&str>,
        actual_artist: Option<&str>,
        actual_pqi: Option<u64>,
        source_tag: &str,
    ) -> Option<MismatchLogRecord> {
        self.evaluate_settled_play_track_with_identities(
            actual_adam_id,
            None,
            None,
            actual_title,
            actual_artist,
            actual_pqi,
            source_tag,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn evaluate_settled_play_track_with_identities(
        &mut self,
        actual_adam_id: Option<&str>,
        actual_cloud_id: Option<&str>,
        actual_library_item_id: Option<&str>,
        actual_title: Option<&str>,
        actual_artist: Option<&str>,
        actual_pqi: Option<u64>,
        source_tag: &str,
    ) -> Option<MismatchLogRecord> {
        let (is_matching_play_exp, expected_is_dbid1) = match self.pending_expectation.as_ref() {
            Some(PendingPlaybackExpectation::PlayTrack {
                cmd_epoch,
                expected_library_item_id,
                ..
            }) => {
                if *cmd_epoch != self.cmd_epoch {
                    self.pending_expectation = None;
                    return None;
                }
                (
                    true,
                    expected_library_item_id
                        .as_deref()
                        .is_some_and(is_transient_placeholder_dbid),
                )
            }
            _ => (false, false),
        };
        if !is_matching_play_exp {
            return None;
        }

        let act_aid = actual_adam_id.map(str::trim).filter(|s| !s.is_empty());
        let act_cid = actual_cloud_id.map(str::trim).filter(|s| !s.is_empty());
        let act_lid = actual_library_item_id.map(str::trim).filter(|s| !s.is_empty());
        let effective_act_id = act_aid.or(act_cid).or(act_lid);

        let cached_actual = act_aid
            .and_then(|aid| self.track_cache.get(aid))
            .or_else(|| act_cid.and_then(|cid| self.track_cache.get(cid)))
            .or_else(|| act_lid.and_then(|lid| self.track_cache.get(lid)));
        let resolved_actual_title: Option<String> = actual_title
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or_else(|| {
                cached_actual
                    .map(|m| m.title.trim())
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
            });
        let resolved_actual_artist: Option<String> = actual_artist
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or_else(|| {
                cached_actual
                    .map(|m| m.artist.trim())
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
            });

        // Wait until a packet carrying real settled track identity arrives.
        // Keep `pending_expectation` armed past intermediate connecting/loading placeholders
        // (including localized titles like `"正在连接…"` carrying Apple's synthetic DBID=1
        // `DBID:0x0000000000000001-...`, or locale-agnostic unsettled callbacks).
        if resolved_actual_title
            .as_deref()
            .is_some_and(is_transient_playback_placeholder_title)
            || (effective_act_id.is_some_and(is_transient_placeholder_dbid) && !expected_is_dbid1)
            || self.is_unsettled_placeholder_metadata(
                effective_act_id,
                resolved_actual_title.as_deref(),
                resolved_actual_artist.as_deref(),
            )
        {
            return None;
        }

        let Some(PendingPlaybackExpectation::PlayTrack {
            command_id,
            expected_adam_id,
            expected_requested_id,
            expected_library_item_id,
            expected_title,
            expected_artist,
            sent_params_summary,
            ..
        }) = self.pending_expectation.take()
        else {
            return None;
        };

        let exp_aid = expected_adam_id.trim();
        let exp_req = expected_requested_id.trim();
        let exp_lid = expected_library_item_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());

        let exact_id_match = act_aid.is_some_and(|a| {
            (!exp_aid.is_empty() && a == exp_aid)
                || (!exp_req.is_empty() && a == exp_req)
                || exp_lid.is_some_and(|l| a == l)
        }) || act_cid.is_some_and(|c| {
            (!exp_req.is_empty() && c == exp_req) || (!exp_aid.is_empty() && c == exp_aid)
        }) || act_lid.is_some_and(|l| {
            exp_lid.is_some_and(|el| l == el)
                || (!exp_aid.is_empty() && l == exp_aid)
                || (!exp_req.is_empty() && l == exp_req)
        });
        if exact_id_match {
            return None;
        }

        let expected_meta = CachedTrackMeta {
            title: expected_title.clone(),
            artist: expected_artist.clone(),
            ..CachedTrackMeta::default()
        };
        let alias_match = effective_act_id.is_some_and(|a| {
            (!exp_req.is_empty()
                && should_alias_cached_track_meta_with_identities(
                    exp_req,
                    a,
                    &expected_meta,
                    resolved_actual_title.as_deref(),
                    resolved_actual_artist.as_deref(),
                    act_cid,
                    act_lid,
                    (!exp_req.is_empty()).then_some(exp_req),
                    exp_lid,
                ))
                || (!exp_aid.is_empty()
                    && should_alias_cached_track_meta_with_identities(
                        exp_aid,
                        a,
                        &expected_meta,
                        resolved_actual_title.as_deref(),
                        resolved_actual_artist.as_deref(),
                        act_cid,
                        act_lid,
                        (!exp_req.is_empty()).then_some(exp_req),
                        exp_lid,
                    ))
        });
        if alias_match {
            return None;
        }

        let exp_title_norm = crate::backends::normalize_match_text(&expected_title);
        let act_title_norm = resolved_actual_title
            .as_deref()
            .map(crate::backends::normalize_match_text)
            .unwrap_or_default();
        if !exp_title_norm.is_empty() && !act_title_norm.is_empty() && act_title_norm == exp_title_norm
        {
            return None;
        }

        let report = self.compat_report_snapshot();
        let actual_title_str = resolved_actual_title.unwrap_or_default();
        let actual_aid_str = effective_act_id.unwrap_or_default().to_string();
        let exp_disp = if expected_title.is_empty() {
            expected_adam_id.as_str()
        } else {
            expected_title.as_str()
        };
        let act_disp = if actual_title_str.is_empty() {
            actual_aid_str.as_str()
        } else {
            actual_title_str.as_str()
        };
        let summary = format!("请求播放《{exp_disp}》，实际播放了《{act_disp}》");
        let detail = format!(
            "来源={} · 期望={}({}) · 实际={}({}) · pqi={:?} · 版本={} · 方案={}/{}",
            source_tag,
            exp_disp,
            expected_adam_id,
            act_disp,
            actual_aid_str,
            actual_pqi,
            report.version_display(),
            report.profile_id.as_str(),
            report.resolution_source.as_str(),
        );
        let event = PlaybackMismatchEvent {
            id: NEXT_MISMATCH_EVENT_ID.fetch_add(1, Ordering::AcqRel),
            kind: "play_track_mismatch".to_string(),
            timestamp_display: format_local_hms(),
            command_name: "StartOrQueuePlayback".to_string(),
            command_id,
            expected_title,
            expected_adam_id,
            actual_title: actual_title_str,
            actual_adam_id: actual_aid_str,
            err_code: 0,
            summary,
            detail,
            is_agent_outdated: report.is_outdated,
        };
        self.push_mismatch_event(event.clone());
        Some(MismatchLogRecord {
            event,
            report,
            sent_params_summary,
            actual_pqi,
        })
    }

    /// Clears a pending `SkipTrack` watch immediately once track identity (`pqi_id` or `adam_id`) changes.
    fn clear_skip_expectation_if_track_changed(
        &mut self,
        new_pqi: Option<u64>,
        new_adam_id: Option<&str>,
    ) {
        let should_clear = match self.pending_expectation.as_ref() {
            Some(PendingPlaybackExpectation::SkipTrack {
                from_pqi,
                from_adam_id,
                ..
            }) => {
                let pqi_changed =
                    from_pqi.is_some() && new_pqi.is_some() && new_pqi != *from_pqi;
                let aid_changed = from_adam_id.as_deref().is_some_and(|old| {
                    new_adam_id.is_some_and(|cur| !cur.is_empty() && cur != old)
                });
                pqi_changed || aid_changed
            }
            _ => false,
        };
        if should_clear {
            self.pending_expectation = None;
        }
    }

    /// Evaluates whether a pending `SkipNext` / `SkipPrevious` failed to take effect after ~1.6s.
    fn evaluate_skip_noop(&mut self, now: Instant) -> Option<MismatchLogRecord> {
        enum Action {
            None,
            ClearStale,
            CheckSkip,
        }
        let action = match self.pending_expectation.as_ref() {
            Some(PendingPlaybackExpectation::PlayTrack {
                cmd_epoch, sent_at, ..
            }) => {
                if *cmd_epoch != self.cmd_epoch
                    || now.saturating_duration_since(*sent_at) >= PLAY_TRACK_EXPECTATION_MAX_AGE
                {
                    Action::ClearStale
                } else {
                    Action::None
                }
            }
            Some(PendingPlaybackExpectation::SkipTrack {
                cmd_epoch, sent_at, ..
            }) => {
                if *cmd_epoch != self.cmd_epoch {
                    Action::ClearStale
                } else if now.saturating_duration_since(*sent_at) >= SKIP_NOOP_DETECT_DELAY {
                    Action::CheckSkip
                } else {
                    Action::None
                }
            }
            None => Action::None,
        };

        match action {
            Action::None => return None,
            Action::ClearStale => {
                self.pending_expectation = None;
                return None;
            }
            Action::CheckSkip => {}
        }

        let Some(PendingPlaybackExpectation::SkipTrack {
            action: skip_action,
            command_id,
            from_pqi,
            from_adam_id,
            from_title,
            from_pos_sec,
            has_adjacent_track,
            expected_next_title,
            expected_next_adam_id,
            saw_backend_restart_pos,
            ..
        }) = self.pending_expectation.take()
        else {
            return None;
        };

        let was_transition_still_pending =
            from_pqi.is_some() && self.transition_from_pqi == from_pqi;
        if was_transition_still_pending {
            self.transition_from_pqi = None;
        }

        if !has_adjacent_track {
            return None;
        }
        if !self.active || self.status == "Stopped" {
            return None;
        }
        if from_pqi.is_none() && from_adam_id.is_none() {
            return None;
        }

        let pqi_changed = from_pqi.is_some() && self.pqi_id.is_some() && self.pqi_id != from_pqi;
        let adam_changed = from_adam_id
            .as_deref()
            .is_some_and(|old| self.adam_id.as_deref().is_some_and(|cur| !cur.is_empty() && cur != old));
        if pqi_changed || adam_changed {
            return None;
        }

        let cur_pos = self.current_position_sec();
        // Standard Apple Music behavior: pressing Previous after > 3.0s restarts the current song from 0:00.
        let is_prev_restart = skip_action == "prev"
            && from_pos_sec > 3.0
            && cur_pos < 2.5
            && (saw_backend_restart_pos || !was_transition_still_pending);
        if is_prev_restart {
            return None;
        }

        let report = self.compat_report_snapshot();
        let command_name = if skip_action == "next" {
            "SkipNext"
        } else {
            "SkipPrevious"
        };
        let actual_title = if !self.title.is_empty() {
            self.title.clone()
        } else {
            from_title
        };
        let actual_adam_id = self
            .adam_id
            .clone()
            .or(from_adam_id)
            .unwrap_or_default();
        let actual_disp = if actual_title.is_empty() {
            actual_adam_id.as_str()
        } else {
            actual_title.as_str()
        };
        let summary = format!("切歌指令 {command_name} ({command_id}) 未生效，仍停留在《{actual_disp}》");
        let detail = format!(
            "动作={} · 起始进度={:.1}s -> 当前={:.1}s · 期望切换至={}({}) · 实际仍为={}({}) · pqi={:?} · 版本={} · 方案={}/{}",
            skip_action,
            from_pos_sec,
            cur_pos,
            expected_next_title,
            expected_next_adam_id,
            actual_disp,
            actual_adam_id,
            self.pqi_id,
            report.version_display(),
            report.profile_id.as_str(),
            report.resolution_source.as_str(),
        );
        let sent_params_summary = format!(
            "action={skip_action}, from_pos={from_pos_sec:.1}s, has_adjacent={has_adjacent_track}"
        );
        let event = PlaybackMismatchEvent {
            id: NEXT_MISMATCH_EVENT_ID.fetch_add(1, Ordering::AcqRel),
            kind: "skip_noop".to_string(),
            timestamp_display: format_local_hms(),
            command_name: command_name.to_string(),
            command_id,
            expected_title: expected_next_title,
            expected_adam_id: expected_next_adam_id,
            actual_title,
            actual_adam_id,
            err_code: 0,
            summary,
            detail,
            is_agent_outdated: report.is_outdated,
        };
        self.push_mismatch_event(event.clone());
        Some(MismatchLogRecord {
            event,
            report,
            sent_params_summary,
            actual_pqi: self.pqi_id,
        })
    }
}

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
mod win {
    use super::*;
    use std::ffi::c_void;
    use std::fs;
    use std::mem::{size_of, zeroed};
    use std::ptr::{null, null_mut};
    use std::sync::atomic::AtomicI32;
    use std::sync::Once;

    const AMP_PROXY_DLL_BYTES: &[u8] = include_bytes!("../c_proxy/amp_proxy.dll");

    type HRESULT = i32;
    type ULONG = u32;
    type HSTRING = *mut c_void;
    type HANDLE = *mut c_void;

    #[repr(C)]
    #[derive(Clone, Copy, PartialEq, Eq)]
    struct GUID {
        data1: u32,
        data2: u16,
        data3: u16,
        data4: [u8; 8],
    }

    const IID_IUNKNOWN: GUID = GUID {
        data1: 0x0000_0000,
        data2: 0x0000,
        data3: 0x0000,
        data4: [0xC0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46],
    };
    const IID_IASYNC_INFO: GUID = GUID {
        data1: 0x0000_0036,
        data2: 0x0000,
        data3: 0x0000,
        data4: [0xC0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46],
    };
    const CLSID_AMP_MUSIC_LIBRARY: GUID = GUID {
        data1: 0x68E7_097C,
        data2: 0xF969,
        data3: 0x4006,
        data4: [0xAA, 0xC3, 0x95, 0x11, 0x5F, 0x0E, 0xD1, 0xC4],
    };
    const IID_IAMP_LIBRARY: GUID = GUID {
        data1: 0xF707_A913,
        data2: 0xE0CE,
        data3: 0x4FD4,
        data4: [0xBC, 0xE3, 0x42, 0x5D, 0xD1, 0x53, 0x28, 0x5B],
    };
    const IID_IPLAYBACK_EVENT_DELEGATE: GUID = GUID {
        data1: 0xF0E2_09BE,
        data2: 0x7FB1,
        data3: 0x5E1E,
        data4: [0x98, 0x79, 0xB6, 0x22, 0xAE, 0x7C, 0xCA, 0x41],
    };
    const IID_IPLAYBACK_EVENT_CB_DELEGATE: GUID = GUID {
        data1: 0xC153_DB3C,
        data2: 0xA412,
        data3: 0x5A70,
        data4: [0xA8, 0xF9, 0x55, 0xEF, 0x31, 0x87, 0x8E, 0xE3],
    };

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct EventRegistrationToken {
        value: i64,
    }

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct RegisterClientResult {
        client_id: u32,
        persistent_machine_id: u64,
        status: i32,
    }

    #[repr(C)]
    struct IAMPLibrary {
        lp_vtbl: *const IAMPLibraryVtbl,
    }

    #[repr(C)]
    struct IAMPLibraryVtbl {
        // IUnknown
        query_interface: unsafe extern "system" fn(*mut IAMPLibrary, *const GUID, *mut *mut c_void) -> HRESULT,
        add_ref: unsafe extern "system" fn(*mut IAMPLibrary) -> ULONG,
        release: unsafe extern "system" fn(*mut IAMPLibrary) -> ULONG,
        // IInspectable
        get_iids: unsafe extern "system" fn(*mut IAMPLibrary, *mut ULONG, *mut *mut GUID) -> HRESULT,
        get_runtime_class_name: unsafe extern "system" fn(*mut IAMPLibrary, *mut HSTRING) -> HRESULT,
        get_trust_level: unsafe extern "system" fn(*mut IAMPLibrary, *mut i32) -> HRESULT,
        // IAMPLibrary
        get_version: unsafe extern "system" fn(*mut IAMPLibrary, *mut HSTRING) -> HRESULT,
        get_server_info: unsafe extern "system" fn(*mut IAMPLibrary, *mut HSTRING) -> HRESULT,
        get_state: unsafe extern "system" fn(*mut IAMPLibrary, *mut i32) -> HRESULT,
        setup: unsafe extern "system" fn(*mut IAMPLibrary, u32, *mut u32, *mut i32) -> HRESULT,
        cleanup: unsafe extern "system" fn(*mut IAMPLibrary, u32, *mut i32) -> HRESULT,
        media_app_starting: unsafe extern "system" fn(*mut IAMPLibrary, i32, *mut HSTRING) -> HRESULT,
        media_app_quitting: unsafe extern "system" fn(*mut IAMPLibrary, *mut i32) -> HRESULT,
        media_app_get_library_info_async: unsafe extern "system" fn(*mut IAMPLibrary, *mut *mut c_void) -> HRESULT,
        media_app_open_library_async: unsafe extern "system" fn(*mut IAMPLibrary, *mut *mut c_void) -> HRESULT,
        media_app_set_library_location_async: unsafe extern "system" fn(*mut IAMPLibrary, HSTRING, *mut *mut c_void) -> HRESULT,
        media_app_exec_fetch_request_async: unsafe extern "system" fn(*mut IAMPLibrary, HSTRING, *mut *mut c_void) -> HRESULT,
        media_app_release_fetch_request_write_stream: unsafe extern "system" fn(*mut IAMPLibrary, u64, u64, *mut i32) -> HRESULT,
        media_app_close_fetch_request: unsafe extern "system" fn(*mut IAMPLibrary, u64, u64, *mut i32) -> HRESULT,
        media_app_exec_agent_command_async: unsafe extern "system" fn(*mut IAMPLibrary, HSTRING, *mut *mut c_void) -> HRESULT,
        get_client_id: unsafe extern "system" fn(*mut IAMPLibrary, *mut u32) -> HRESULT,
        get_media_domains_opened: unsafe extern "system" fn(*mut IAMPLibrary, *mut u8) -> HRESULT,
        get_server_protocol_version: unsafe extern "system" fn(*mut IAMPLibrary, *mut HSTRING) -> HRESULT,
        register_library_client: unsafe extern "system" fn(*mut IAMPLibrary, HSTRING, u32, *mut RegisterClientResult) -> HRESULT,
        get_domain_info_async: unsafe extern "system" fn(*mut IAMPLibrary, u32, u32, HSTRING, *mut *mut c_void) -> HRESULT,
        open_domains_async: unsafe extern "system" fn(*mut IAMPLibrary, u32, u32, HSTRING, *mut *mut c_void) -> HRESULT,
        close_domains_for_client_id: unsafe extern "system" fn(*mut IAMPLibrary, u32, *mut i32) -> HRESULT,
        send_db_changes_to_library_async: unsafe extern "system" fn(*mut IAMPLibrary, u32, HSTRING, *mut *mut c_void) -> HRESULT,
        fetch_library_from_revision_async: unsafe extern "system" fn(*mut IAMPLibrary, u32, u32, u8, *mut *mut c_void) -> HRESULT,
        save_agent_log_to_file_async: unsafe extern "system" fn(*mut IAMPLibrary, HSTRING, HSTRING, *mut *mut c_void) -> HRESULT,
        add_playback_event_handler: unsafe extern "system" fn(*mut IAMPLibrary, *mut c_void, *mut EventRegistrationToken) -> HRESULT,
        remove_playback_event_handler: unsafe extern "system" fn(*mut IAMPLibrary, EventRegistrationToken) -> HRESULT,
        add_playback_event_with_callback_handler: unsafe extern "system" fn(*mut IAMPLibrary, *mut c_void, *mut EventRegistrationToken) -> HRESULT,
        remove_playback_event_with_callback_handler: unsafe extern "system" fn(*mut IAMPLibrary, EventRegistrationToken) -> HRESULT,
        playback_event_response: unsafe extern "system" fn(*mut IAMPLibrary, u32, HSTRING) -> HRESULT,
        add_fetch_invalidation_handler: unsafe extern "system" fn(*mut IAMPLibrary, *mut c_void, *mut EventRegistrationToken) -> HRESULT,
        remove_fetch_invalidation_handler: unsafe extern "system" fn(*mut IAMPLibrary, EventRegistrationToken) -> HRESULT,
        add_activity_state_handler: unsafe extern "system" fn(*mut IAMPLibrary, *mut c_void, *mut EventRegistrationToken) -> HRESULT,
        remove_activity_state_handler: unsafe extern "system" fn(*mut IAMPLibrary, EventRegistrationToken) -> HRESULT,
        add_cloud_library_event_handler: unsafe extern "system" fn(*mut IAMPLibrary, *mut c_void, *mut EventRegistrationToken) -> HRESULT,
        remove_cloud_library_event_handler: unsafe extern "system" fn(*mut IAMPLibrary, EventRegistrationToken) -> HRESULT,
        add_library_event_handler: unsafe extern "system" fn(*mut IAMPLibrary, *mut c_void, *mut EventRegistrationToken) -> HRESULT,
        remove_library_event_handler: unsafe extern "system" fn(*mut IAMPLibrary, EventRegistrationToken) -> HRESULT,
        add_store_services_ui_event_handler: unsafe extern "system" fn(*mut IAMPLibrary, *mut c_void, *mut EventRegistrationToken) -> HRESULT,
        remove_store_services_ui_event_handler: unsafe extern "system" fn(*mut IAMPLibrary, EventRegistrationToken) -> HRESULT,
        store_services_ui_event_response: unsafe extern "system" fn(*mut IAMPLibrary, u32, HSTRING) -> HRESULT,
        add_busy_changed_handler: unsafe extern "system" fn(*mut IAMPLibrary, *mut c_void, *mut EventRegistrationToken) -> HRESULT,
        remove_busy_changed_handler: unsafe extern "system" fn(*mut IAMPLibrary, EventRegistrationToken) -> HRESULT,
        add_library_revision_changed_handler: unsafe extern "system" fn(*mut IAMPLibrary, *mut c_void, *mut EventRegistrationToken) -> HRESULT,
        remove_library_revision_changed_handler: unsafe extern "system" fn(*mut IAMPLibrary, EventRegistrationToken) -> HRESULT,
        add_device_event_handler: unsafe extern "system" fn(*mut IAMPLibrary, *mut c_void, *mut EventRegistrationToken) -> HRESULT,
        remove_device_event_handler: unsafe extern "system" fn(*mut IAMPLibrary, EventRegistrationToken) -> HRESULT,
        kill: unsafe extern "system" fn(*mut IAMPLibrary) -> HRESULT,
    }

    #[repr(C)]
    struct PROCESSENTRY32W {
        dw_size: u32,
        cnt_usage: u32,
        th32_process_id: u32,
        th32_default_heap_id: usize,
        th32_module_id: u32,
        cnt_threads: u32,
        th32_parent_process_id: u32,
        pc_pri_class_base: i32,
        dw_flags: u32,
        sz_exe_file: [u16; 260],
    }

    #[link(name = "ole32")]
    extern "system" {
        fn CoInitializeEx(pv_reserved: *mut c_void, dw_coinit: u32) -> HRESULT;
        fn CoUninitialize();
        fn CoInitializeSecurity(
            p_sec_desc: *mut c_void,
            c_auth_svc: i32,
            as_auth_svc: *mut c_void,
            p_reserved1: *mut c_void,
            dw_authn_level: u32,
            dw_imp_level: u32,
            p_auth_list: *mut c_void,
            dw_capabilities: u32,
            p_reserved3: *mut c_void,
        ) -> HRESULT;
        fn CoCreateInstance(
            rclsid: *const GUID,
            p_unk_outer: *mut c_void,
            dw_cls_context: u32,
            riid: *const GUID,
            ppv: *mut *mut c_void,
        ) -> HRESULT;
    }

    #[link(name = "runtimeobject")]
    extern "system" {
        fn WindowsCreateString(source_string: *const u16, length: u32, string: *mut HSTRING) -> HRESULT;
        fn WindowsDeleteString(string: HSTRING) -> HRESULT;
        fn WindowsGetStringRawBuffer(string: HSTRING, length: *mut u32) -> *const u16;
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn GetCurrentProcessId() -> u32;
        fn GetLastError() -> u32;
        fn CloseHandle(h_object: HANDLE) -> i32;
        fn OpenFileMappingA(
            dw_desired_access: u32,
            b_inherit_handle: i32,
            lp_name: *const u8,
        ) -> HANDLE;
        fn MapViewOfFile(
            h_file_mapping_object: HANDLE,
            dw_desired_access: u32,
            dw_file_offset_high: u32,
            dw_file_offset_low: u32,
            dw_number_of_bytes_to_map: usize,
        ) -> *const c_void;
        fn UnmapViewOfFile(lp_base_address: *const c_void) -> i32;
        fn CreateToolhelp32Snapshot(dw_flags: u32, th32_process_id: u32) -> HANDLE;
        fn Process32FirstW(h_snapshot: HANDLE, lppe: *mut PROCESSENTRY32W) -> i32;
        fn Process32NextW(h_snapshot: HANDLE, lppe: *mut PROCESSENTRY32W) -> i32;
        fn OpenProcess(dw_desired_access: u32, b_inherit_handle: i32, dw_process_id: u32) -> HANDLE;
        fn TerminateProcess(h_process: HANDLE, u_exit_code: u32) -> i32;
    }

    const FILE_MAP_READ: u32 = 0x0004;

    struct MappedSharedMemoryGuard {
        handle: HANDLE,
        view: *const c_void,
        len: usize,
    }

    impl MappedSharedMemoryGuard {
        unsafe fn open_read(name: &str, size: usize) -> Result<Self, String> {
            if name.is_empty() || name.as_bytes().contains(&0) {
                return Err("共享内存名称无效".to_string());
            }
            if size == 0 || size > isize::MAX as usize {
                return Err(format!("共享内存大小非法: {size}"));
            }
            let mut c_name = Vec::with_capacity(name.len() + 1);
            c_name.extend_from_slice(name.as_bytes());
            c_name.push(0);
            let handle = OpenFileMappingA(FILE_MAP_READ, 0, c_name.as_ptr());
            if handle.is_null() {
                let gle = GetLastError();
                return Err(format!(
                    "OpenFileMappingA('{name}') 失败 (GetLastError={gle})"
                ));
            }
            let view = MapViewOfFile(handle, FILE_MAP_READ, 0, 0, size);
            if view.is_null() {
                let gle = GetLastError();
                let _ = CloseHandle(handle);
                return Err(format!(
                    "MapViewOfFile('{name}', {size}) 失败 (GetLastError={gle})"
                ));
            }
            Ok(Self {
                handle,
                view,
                len: size,
            })
        }

        fn as_bytes(&self) -> &[u8] {
            unsafe { std::slice::from_raw_parts(self.view as *const u8, self.len) }
        }
    }

    impl Drop for MappedSharedMemoryGuard {
        fn drop(&mut self) {
            unsafe {
                if !self.view.is_null() {
                    let _ = UnmapViewOfFile(self.view);
                    self.view = null();
                }
                if !self.handle.is_null() {
                    let _ = CloseHandle(self.handle);
                    self.handle = null_mut();
                }
            }
        }
    }

    struct FetchRequestCleanupGuard {
        lib: *mut IAMPLibrary,
        dbid: u64,
        fid: u64,
    }

    impl Drop for FetchRequestCleanupGuard {
        fn drop(&mut self) {
            unsafe {
                if !self.lib.is_null() && self.dbid != 0 && self.fid != 0 {
                    let mut st_rel: i32 = 0;
                    let _ = ((*(*self.lib).lp_vtbl)
                        .media_app_release_fetch_request_write_stream)(
                        self.lib,
                        self.dbid,
                        self.fid,
                        &mut st_rel,
                    );
                    let mut st_cls: i32 = 0;
                    let _ = ((*(*self.lib).lp_vtbl).media_app_close_fetch_request)(
                        self.lib,
                        self.dbid,
                        self.fid,
                        &mut st_cls,
                    );
                }
            }
        }
    }

    enum LibraryResolveError {
        NotSynced(String),
        Transport(String),
    }

    impl LibraryResolveError {
        fn is_transport(&self) -> bool {
            matches!(self, Self::Transport(_))
        }

        fn as_str(&self) -> &str {
            match self {
                Self::NotSynced(s) | Self::Transport(s) => s.as_str(),
            }
        }

        fn into_message(self) -> String {
            match self {
                Self::NotSynced(s) | Self::Transport(s) => s,
            }
        }
    }

    struct WindowStartResult {
        response: PlistValue,
        chosen_library_item_id: Option<String>,
        used_library_params: bool,
    }

    fn cache_library_item_meta(track: &AgentTrackInput, library_item_id: &str) {
        if library_item_id.is_empty() {
            return;
        }
        if let Ok(mut snap) = SHARED.write() {
            let meta = snap
                .track_cache
                .get(track.id.trim())
                .cloned()
                .or_else(|| snap.track_cache.get(track.effective_adam_id_str()).cloned())
                .unwrap_or_else(|| CachedTrackMeta {
                    title: track.name.clone(),
                    artist: track.artist_name.clone(),
                    album: track.album_name.clone(),
                    duration_sec: track.duration_sec,
                    artwork_url: track.artwork_url.clone(),
                    audio_quality: format_audio_traits_badge(&track.audio_traits),
                });
            snap.track_cache.insert(library_item_id.to_string(), meta);
            if !track.audio_traits.is_empty() {
                snap.track_traits_cache
                    .insert(library_item_id.to_string(), track.audio_traits.clone());
            }
        }
    }

    #[link(name = "user32")]
    extern "system" {
        fn EnumWindows(lp_enum_func: unsafe extern "system" fn(*mut c_void, isize) -> i32, l_param: isize) -> i32;
        fn GetWindowThreadProcessId(h_wnd: *mut c_void, lpdw_process_id: *mut u32) -> u32;
        fn GetClassNameW(h_wnd: *mut c_void, lp_class_name: *mut u16, n_max_count: i32) -> i32;
        fn PostMessageW(h_wnd: *mut c_void, msg: u32, w_param: usize, l_param: isize) -> i32;
        fn IsWindowVisible(h_wnd: *mut c_void) -> i32;
        fn IsIconic(h_wnd: *mut c_void) -> i32;
        fn ShowWindow(h_wnd: *mut c_void, n_cmd_show: i32) -> i32;
        fn SetForegroundWindow(h_wnd: *mut c_void) -> i32;
        fn MessageBoxW(
            h_wnd: *mut c_void,
            lp_text: *const u16,
            lp_caption: *const u16,
            u_type: u32,
        ) -> i32;
    }

    // COM delegate singletons for PlaybackEventDelegate & PlaybackEventWithCallbackDelegate (1:1 from proven am-light)
    #[repr(C)]
    struct PlaybackDelegateVtbl {
        query_interface: unsafe extern "system" fn(*mut PlaybackDelegateObj, *const GUID, *mut *mut c_void) -> HRESULT,
        add_ref: unsafe extern "system" fn(*mut PlaybackDelegateObj) -> ULONG,
        release: unsafe extern "system" fn(*mut PlaybackDelegateObj) -> ULONG,
        invoke: unsafe extern "system" fn(*mut PlaybackDelegateObj, u32, HSTRING) -> HRESULT,
    }

    #[repr(C)]
    struct PlaybackDelegateObj {
        lp_vtbl: *const PlaybackDelegateVtbl,
        ref_count: AtomicI32,
    }

    unsafe impl Sync for PlaybackDelegateObj {}

    unsafe extern "system" fn pb_qi(
        this: *mut PlaybackDelegateObj,
        riid: *const GUID,
        ppv: *mut *mut c_void,
    ) -> HRESULT {
        if ppv.is_null() || riid.is_null() {
            return -2147467261i32; // E_POINTER
        }
        let iid = *riid;
        // Reject IID_IAgileObject so AMPLibraryAgent's `make_agile_delegate` wraps our out-of-proc proxy
        // via `RoGetAgileReference`, enabling cross-apartment STA -> MTA invocation instead of `RPC_E_WRONG_THREAD`!
        if iid == IID_IUNKNOWN || iid == IID_IPLAYBACK_EVENT_DELEGATE {
            *ppv = this as *mut c_void;
            (*this).ref_count.fetch_add(1, Ordering::Relaxed);
            0
        } else {
            *ppv = null_mut();
            -2147467262i32 // E_NOINTERFACE
        }
    }

    unsafe extern "system" fn pb_add_ref(this: *mut PlaybackDelegateObj) -> ULONG {
        ((*this).ref_count.fetch_add(1, Ordering::Relaxed) + 1) as ULONG
    }

    unsafe extern "system" fn pb_release(this: *mut PlaybackDelegateObj) -> ULONG {
        ((*this).ref_count.fetch_sub(1, Ordering::Relaxed) - 1).max(1) as ULONG
    }

    static PB_EVENT_COUNT: AtomicU64 = AtomicU64::new(0);
    static LAST_PB_REG_HRS: AtomicU64 = AtomicU64::new(0);
    static LAST_PB_REG_TOKS: AtomicU64 = AtomicU64::new(0);

    unsafe extern "system" fn pb_invoke(
        _this: *mut PlaybackDelegateObj,
        _message: u32,
        params_dict: HSTRING,
    ) -> HRESULT {
        PB_EVENT_COUNT.fetch_add(1, Ordering::Relaxed);
        let hex = hstring_to_rust(params_dict);
        if let Ok(plist) = decode_bplist_hex(&hex) {
            handle_incoming_playback_event(&plist);
        }
        0
    }

    static PB_VTBL: PlaybackDelegateVtbl = PlaybackDelegateVtbl {
        query_interface: pb_qi,
        add_ref: pb_add_ref,
        release: pb_release,
        invoke: pb_invoke,
    };

    static mut PB_DELEGATE: PlaybackDelegateObj = PlaybackDelegateObj {
        lp_vtbl: &PB_VTBL,
        ref_count: AtomicI32::new(1),
    };

    #[repr(C)]
    struct PlaybackCbDelegateVtbl {
        query_interface: unsafe extern "system" fn(*mut PlaybackCbDelegateObj, *const GUID, *mut *mut c_void) -> HRESULT,
        add_ref: unsafe extern "system" fn(*mut PlaybackCbDelegateObj) -> ULONG,
        release: unsafe extern "system" fn(*mut PlaybackCbDelegateObj) -> ULONG,
        invoke: unsafe extern "system" fn(*mut PlaybackCbDelegateObj, u32, u32, HSTRING) -> HRESULT,
    }

    #[repr(C)]
    struct PlaybackCbDelegateObj {
        lp_vtbl: *const PlaybackCbDelegateVtbl,
        ref_count: AtomicI32,
    }

    unsafe impl Sync for PlaybackCbDelegateObj {}

    /// Synchronized holder for the active `IAMPLibrary` COM proxy raw address.
    /// `pbcb_invoke` calls `AddRef` while holding this short mutex and releases strictly outside,
    /// while `AgentSession::shutdown` / `Drop` clears this mutex BEFORE calling `release(self.lib)`,
    /// eliminating any use-after-free race between out-of-proc COM callbacks and teardown.
    static ACTIVE_LIB_LOCK: Lazy<Mutex<usize>> = Lazy::new(|| Mutex::new(0));

    fn set_active_lib_ptr(lib: *mut IAMPLibrary) {
        let mut g = ACTIVE_LIB_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *g = lib as usize;
    }

    fn clear_active_lib_ptr_if_matches(lib: *mut IAMPLibrary) {
        let mut g = ACTIVE_LIB_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if lib.is_null() || *g == (lib as usize) {
            *g = 0;
        }
    }

    unsafe fn acquire_active_lib_ref() -> *mut IAMPLibrary {
        let g = ACTIVE_LIB_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let raw = *g as *mut IAMPLibrary;
        if !raw.is_null() {
            let _ = ((*(*raw).lp_vtbl).add_ref)(raw);
        }
        raw
    }

    unsafe extern "system" fn pbcb_qi(
        this: *mut PlaybackCbDelegateObj,
        riid: *const GUID,
        ppv: *mut *mut c_void,
    ) -> HRESULT {
        if ppv.is_null() || riid.is_null() {
            return -2147467261i32;
        }
        let iid = *riid;
        if iid == IID_IUNKNOWN || iid == IID_IPLAYBACK_EVENT_CB_DELEGATE {
            *ppv = this as *mut c_void;
            (*this).ref_count.fetch_add(1, Ordering::Relaxed);
            0
        } else {
            *ppv = null_mut();
            -2147467262i32
        }
    }

    unsafe extern "system" fn pbcb_add_ref(this: *mut PlaybackCbDelegateObj) -> ULONG {
        ((*this).ref_count.fetch_add(1, Ordering::Relaxed) + 1) as ULONG
    }

    unsafe extern "system" fn pbcb_release(this: *mut PlaybackCbDelegateObj) -> ULONG {
        ((*this).ref_count.fetch_sub(1, Ordering::Relaxed) - 1).max(1) as ULONG
    }

    unsafe extern "system" fn pbcb_invoke(
        _this: *mut PlaybackCbDelegateObj,
        event_id: u32,
        _message: u32,
        params_dict: HSTRING,
    ) -> HRESULT {
        PB_EVENT_COUNT.fetch_add(1, Ordering::Relaxed);
        let hex = hstring_to_rust(params_dict);
        if let Ok(plist) = decode_bplist_hex(&hex) {
            handle_incoming_playback_event(&plist);
        }
        let lib = acquire_active_lib_ref();
        if !lib.is_null() {
            if let Ok(h_empty) = rust_to_hstring(&empty_dict_hex()) {
                let _ = ((*(*lib).lp_vtbl).playback_event_response)(lib, event_id, h_empty);
                let _ = WindowsDeleteString(h_empty);
            }
            let _ = ((*(*lib).lp_vtbl).release)(lib);
        }
        0
    }

    static PBCB_VTBL: PlaybackCbDelegateVtbl = PlaybackCbDelegateVtbl {
        query_interface: pbcb_qi,
        add_ref: pbcb_add_ref,
        release: pbcb_release,
        invoke: pbcb_invoke,
    };

    static mut PBCB_DELEGATE: PlaybackCbDelegateObj = PlaybackCbDelegateObj {
        lp_vtbl: &PBCB_VTBL,
        ref_count: AtomicI32::new(1),
    };

    fn handle_incoming_playback_event(plist: &PlistValue) {
        let root = plist.get("responseDict").unwrap_or(plist);
        let time_d = root.get("time");
        let ctrl_d = root.get("controls");
        let now_d = root.get("nowplaying");
        let media_d = root
            .get("media")
            .or_else(|| now_d.and_then(|n| n.get("media")));

        let cbp_opt = root
            .get("canBePositioned")
            .or_else(|| time_d.and_then(|d| d.get("canBePositioned")))
            .and_then(PlistValue::as_bool);
        let scrubber_opt = root
            .get("scrubberState")
            .or_else(|| time_d.and_then(|d| d.get("scrubberState")))
            .and_then(PlistValue::as_str);
        let cur_time_opt = root
            .get("currentTime")
            .or_else(|| time_d.and_then(|d| d.get("currentTime")))
            .or_else(|| now_d.and_then(|d| d.get("currentTime")))
            .and_then(PlistValue::as_f64);
        let dur_opt = root
            .get("duration")
            .or_else(|| now_d.and_then(|d| d.get("duration")))
            .or_else(|| time_d.and_then(|d| d.get("duration")))
            .and_then(PlistValue::as_f64);

        // Authoritative AMPLibraryAgent controls decoding (`AMP.Services.dll` `HandleUpdatePlayerStateEvent`):
        // - `playButtonState == "pause"` => CanPause=true (player IS actively playing audio!)
        // - `playButtonState == "play"`  => CanPlay=true  (player is paused or still preparing!)
        // - `playButtonState == "stop"`  => player is stopped!
        // Note: `controls.targetRate` is already 1.0 DURING network buffering, so never treat `targetRate`
        // alone as active audio onset while `scrubberState == "indeterminate"` or `!canBePositioned`!
        let explicit_is_playing = root.get("isPlaying").and_then(PlistValue::as_bool);
        let play_btn_state = root
            .get("playButtonState")
            .or_else(|| ctrl_d.and_then(|d| d.get("playButtonState")))
            .and_then(PlistValue::as_str);
        let target_rate_opt = root
            .get("targetRate")
            .or_else(|| ctrl_d.and_then(|d| d.get("targetRate")))
            .and_then(PlistValue::as_f64);

        let np_pqi = now_d.and_then(|d| d.get("pqiID")).and_then(PlistValue::as_u64);
        let np_desc = now_d.and_then(|d| d.get("descriptor")).cloned();
        let np_ids = extract_track_identities_from_desc(np_desc.as_ref())
            .merge_fallback(extract_track_identities_from_desc(now_d));
        let np_aid = np_ids.primary_id.clone();
        let np_cloud_id = np_ids.cloud_universal_id.as_deref();
        let np_lib_id = np_ids.library_item_id.as_deref();
        let np_title = now_d
            .and_then(|d| d.get("line1").or_else(|| d.get("name")))
            .and_then(PlistValue::as_str);
        let np_artist = now_d.and_then(|d| d.get("artist")).and_then(PlistValue::as_str);
        let np_album = now_d.and_then(|d| d.get("album")).and_then(PlistValue::as_str);
        let np_line2 = now_d.and_then(|d| d.get("line2")).and_then(PlistValue::as_str);

        let lyr_state = root
            .get("lyricsState")
            .or_else(|| now_d.and_then(|d| d.get("lyricsState")))
            .and_then(PlistValue::as_str);
        let lyr_body = root
            .get("lyrics")
            .or_else(|| now_d.and_then(|d| d.get("lyrics")))
            .and_then(PlistValue::as_str);

        let sr_opt = root
            .get("audioFormatSampleRate")
            .or_else(|| media_d.and_then(|d| d.get("audioFormatSampleRate")))
            .or_else(|| media_d.and_then(|d| d.get("sampleRate")))
            .and_then(PlistValue::as_u64);
        let bd_opt = root
            .get("audioFormatBitDepth")
            .or_else(|| media_d.and_then(|d| d.get("audioFormatBitDepth")))
            .or_else(|| media_d.and_then(|d| d.get("bitDepth")))
            .and_then(PlistValue::as_u64);
        let fmt_opt = root
            .get("audioFormat")
            .or_else(|| media_d.and_then(|d| d.get("audioFormat")))
            .and_then(PlistValue::as_str);

        let now_inst = Instant::now();
        let mut changed = false;
        let mut mismatch_to_log: Option<MismatchLogRecord> = None;
        if let Ok(mut snap) = SHARED.write() {
            let was_advancing = snap.status == "Playing"
                && !snap.awaiting_audio_onset
                && !snap.scrubber_indeterminate
                && snap.seeking_in_flight == 0
                && snap.anchor_instant.is_some();
            let mut just_switched_pqi = false;

            let incoming_artist = np_artist
                .filter(|s| !s.is_empty())
                .or_else(|| {
                    np_line2
                        .filter(|s| !s.is_empty())
                        .map(|l2| l2.split_once(" — ").map(|(ar, _)| ar).unwrap_or(l2))
                });
            let scrubber_is_indet_pkt = scrubber_opt.is_some_and(|sc| {
                sc.eq_ignore_ascii_case("indeterminate") || sc.eq_ignore_ascii_case("unknown")
            });

            // 1. Update `nowplaying` item identity (`pqiID` / `descriptor` / `storeAdamID`) while
            // strictly rejecting in-flight callbacks belonging to the outgoing `transition_from_pqi`!
            if let Some(pqi) = np_pqi {
                let is_stale_outgoing = snap.transition_from_pqi == Some(pqi)
                    && snap
                        .track_started_at
                        .is_none_or(|t0| t0.elapsed() < OUTGOING_PQI_GUARD_MAX_AGE)
                    && (snap.cmd_in_flight
                        || snap.pending_play_tracks
                        || cur_time_opt.is_none_or(|t| t >= 0.5));
                if is_stale_outgoing {
                    return;
                }

                if scrubber_is_indet_pkt {
                    snap.scrubber_indeterminate = true;
                }

                let incoming_is_placeholder = snap.is_unsettled_placeholder_metadata(
                    np_aid.as_deref(),
                    np_title,
                    incoming_artist,
                );
                let settled_np_aid = (!incoming_is_placeholder)
                    .then_some(np_aid.as_ref())
                    .flatten();

                if !incoming_is_placeholder {
                    if let Some(desc) = np_desc.clone() {
                        snap.current_descriptor = Some(desc);
                    }
                }

                if let Some(rec) = snap.evaluate_settled_play_track_with_identities(
                    np_aid.as_deref(),
                    np_cloud_id,
                    np_lib_id,
                    np_title,
                    incoming_artist,
                    Some(pqi),
                    "playback_event",
                ) {
                    mismatch_to_log = Some(rec);
                    changed = true;
                }
                snap.clear_skip_expectation_if_track_changed(
                    Some(pqi),
                    settled_np_aid.map(String::as_str),
                );

                let expected_req_id = snap.requested_track_id.clone();
                let expected_lib_id = snap.requested_library_item_id.clone();

                if snap.pending_play_tracks {
                    snap.pqi_id = Some(pqi);
                    snap.transition_from_pqi = None;
                    snap.pending_play_tracks = false;
                    snap.resolved_epoch = snap.cmd_epoch.max(1);
                    if let Some(resolved_aid) = settled_np_aid {
                        if let Some(ref cur_aid) = snap.adam_id.clone() {
                            if cur_aid != resolved_aid {
                                let aliased = if !snap.track_cache.contains_key(resolved_aid) {
                                    if let Some(meta) = snap.track_cache.get(cur_aid).cloned() {
                                        if should_alias_cached_track_meta_with_identities(
                                            cur_aid,
                                            resolved_aid,
                                            &meta,
                                            np_title,
                                            incoming_artist,
                                            np_cloud_id,
                                            np_lib_id,
                                            expected_req_id.as_deref(),
                                            expected_lib_id.as_deref(),
                                        ) {
                                            snap.track_cache.insert(resolved_aid.clone(), meta);
                                            true
                                        } else {
                                            false
                                        }
                                    } else {
                                        false
                                    }
                                } else {
                                    false
                                };
                                snap.adam_id = Some(resolved_aid.clone());
                                if !aliased {
                                    if let Some(meta) = snap
                                        .track_cache
                                        .get_cloned_touch(resolved_aid)
                                        .or_else(|| {
                                            np_cloud_id
                                                .and_then(|cid| snap.track_cache.get_cloned_touch(cid))
                                        })
                                        .or_else(|| {
                                            np_lib_id
                                                .and_then(|lid| snap.track_cache.get_cloned_touch(lid))
                                        })
                                    {
                                        if !meta.title.is_empty() {
                                            snap.title = meta.title;
                                        }
                                        snap.artist = meta.artist;
                                        snap.album = meta.album;
                                        snap.artwork_url = meta.artwork_url;
                                        snap.audio_quality = meta.audio_quality;
                                        if meta.duration_sec > 0.0 {
                                            snap.duration_sec = meta.duration_sec;
                                        }
                                    } else if np_title
                                        .is_some_and(|t| !t.is_empty() && t != snap.title)
                                    {
                                        snap.artwork_url = None;
                                        snap.audio_quality = None;
                                        if let Some(t) = np_title.filter(|s| !s.is_empty()) {
                                            snap.title = t.to_string();
                                        }
                                        if let Some(ar) = incoming_artist.filter(|s| !s.is_empty())
                                        {
                                            snap.artist = ar.to_string();
                                        }
                                        if let Some(al) = np_album.filter(|s| !s.is_empty()) {
                                            snap.album = al.to_string();
                                        }
                                    }
                                }
                            }
                        } else {
                            snap.adam_id = Some(resolved_aid.clone());
                        }
                    }
                    snap.recompute_current_stream_specs();
                    changed = true;
                } else {
                    let pqi_switched = snap.pqi_id.is_some_and(|old| old != pqi);
                    snap.pqi_id = Some(pqi);
                    if snap.transition_from_pqi == Some(pqi) {
                        snap.transition_from_pqi = None;
                        snap.resolved_epoch = snap.cmd_epoch.max(1);
                    }
                    if pqi_switched {
                        just_switched_pqi = true;
                        snap.transition_from_pqi = None;
                        clear_optimistic_pause_atomic();
                        snap.optimistic_pause_until = None;
                        snap.post_resume_resync_until = None;
                        snap.resolved_epoch = snap
                            .cmd_epoch
                            .max(PLAY_CMD_EPOCH.load(Ordering::Acquire))
                            .max(1);
                        snap.active = true;
                        snap.track_started_at = Some(now_inst);
                        snap.play_btn_shows_pause = false;
                        snap.live_agent_sample_rate = None;
                        snap.live_agent_bit_depth = None;
                        snap.live_agent_format = None;
                        if !incoming_is_placeholder {
                            snap.requested_track_id = np_cloud_id.map(str::to_string);
                            snap.requested_library_item_id = np_lib_id.map(str::to_string);
                            snap.duration_sec = dur_opt.filter(|&d| d > 0.0).unwrap_or(0.0);
                            snap.artwork_url = None;
                            snap.audio_quality = None;
                        }
                        if cur_time_opt.is_none_or(|t| t <= 0.02) {
                            snap.anchor_pos_sec = cur_time_opt.unwrap_or(0.0).max(0.0);
                            snap.anchor_instant = None;
                            snap.awaiting_audio_onset = true;
                            snap.onset_playing_confirmed_at = None;
                            if play_btn_state.is_none() && explicit_is_playing.is_none() {
                                snap.status = "Paused".to_string();
                            }
                        }
                        if let Some(aid) = settled_np_aid {
                            snap.adam_id = Some(aid.clone());
                            let cached_hit = snap
                                .track_cache
                                .get_cloned_touch(aid)
                                .or_else(|| {
                                    np_cloud_id
                                        .and_then(|cid| snap.track_cache.get_cloned_touch(cid))
                                })
                                .or_else(|| {
                                    np_lib_id.and_then(|lid| snap.track_cache.get_cloned_touch(lid))
                                });
                            if let Some(meta) = cached_hit {
                                if !snap.track_cache.contains_key(aid) {
                                    snap.track_cache.insert(aid.clone(), meta.clone());
                                }
                                if !meta.title.is_empty() {
                                    snap.title = meta.title;
                                }
                                snap.artist = meta.artist;
                                snap.album = meta.album;
                                snap.artwork_url = meta.artwork_url;
                                snap.audio_quality = meta.audio_quality;
                                if snap.duration_sec <= 0.0 && meta.duration_sec > 0.0 {
                                    snap.duration_sec = meta.duration_sec;
                                }
                            }
                        } else if !incoming_is_placeholder
                            && np_title.is_some_and(|t| !t.is_empty() && t != snap.title)
                        {
                            snap.adam_id = None;
                        }
                        if !incoming_is_placeholder {
                            if let Some(t) = np_title.filter(|s| !s.is_empty()) {
                                if snap
                                    .adam_id
                                    .as_ref()
                                    .is_none_or(|id| !snap.track_cache.contains_key(id))
                                {
                                    snap.title = t.to_string();
                                }
                            }
                            if let Some(ar) = np_artist.filter(|s| !s.is_empty()) {
                                snap.artist = ar.to_string();
                            } else if let Some(l2) = np_line2.filter(|s| !s.is_empty()) {
                                if let Some((ar, al)) = l2.split_once(" — ") {
                                    snap.artist = ar.to_string();
                                    snap.album = al.to_string();
                                } else {
                                    snap.artist = l2.to_string();
                                }
                            }
                            if let Some(al) = np_album.filter(|s| !s.is_empty()) {
                                snap.album = al.to_string();
                            }
                        }
                        snap.recompute_current_stream_specs();
                        changed = true;
                    } else if snap.adam_id.is_none() && settled_np_aid.is_some() {
                        if let Some(aid) = settled_np_aid {
                            snap.adam_id = Some(aid.clone());
                            if let Some(meta) = snap
                                .track_cache
                                .get_cloned_touch(aid)
                                .or_else(|| {
                                    np_cloud_id
                                        .and_then(|cid| snap.track_cache.get_cloned_touch(cid))
                                })
                                .or_else(|| {
                                    np_lib_id.and_then(|lid| snap.track_cache.get_cloned_touch(lid))
                                })
                            {
                                if snap.artwork_url.is_none() {
                                    snap.artwork_url = meta.artwork_url;
                                }
                                if snap.audio_quality.is_none() {
                                    snap.audio_quality = meta.audio_quality;
                                }
                            }
                        }
                        snap.recompute_current_stream_specs();
                        changed = true;
                    } else if snap.transition_from_pqi.is_none() {
                        if let (Some(ref cur_aid), Some(resolved_aid)) =
                            (&snap.adam_id.clone(), settled_np_aid)
                        {
                            if cur_aid != resolved_aid {
                                let aliased = if !snap.track_cache.contains_key(resolved_aid) {
                                    if let Some(meta) = snap.track_cache.get(cur_aid).cloned() {
                                        if should_alias_cached_track_meta_with_identities(
                                            cur_aid,
                                            resolved_aid,
                                            &meta,
                                            np_title,
                                            incoming_artist,
                                            np_cloud_id,
                                            np_lib_id,
                                            expected_req_id.as_deref(),
                                            expected_lib_id.as_deref(),
                                        ) {
                                            snap.track_cache.insert(resolved_aid.clone(), meta);
                                            true
                                        } else {
                                            false
                                        }
                                    } else {
                                        false
                                    }
                                } else {
                                    false
                                };
                                snap.adam_id = Some(resolved_aid.clone());
                                if !aliased {
                                    if let Some(meta) = snap
                                        .track_cache
                                        .get_cloned_touch(resolved_aid)
                                        .or_else(|| {
                                            np_cloud_id
                                                .and_then(|cid| snap.track_cache.get_cloned_touch(cid))
                                        })
                                        .or_else(|| {
                                            np_lib_id
                                                .and_then(|lid| snap.track_cache.get_cloned_touch(lid))
                                        })
                                    {
                                        if !meta.title.is_empty() {
                                            snap.title = meta.title;
                                        }
                                        snap.artist = meta.artist;
                                        snap.album = meta.album;
                                        snap.artwork_url = meta.artwork_url;
                                        snap.audio_quality = meta.audio_quality;
                                        if meta.duration_sec > 0.0 {
                                            snap.duration_sec = meta.duration_sec;
                                        }
                                    } else {
                                        snap.artwork_url = None;
                                        snap.audio_quality = None;
                                        if let Some(t) = np_title.filter(|s| !s.is_empty()) {
                                            snap.title = t.to_string();
                                        }
                                        if let Some(ar) = incoming_artist.filter(|s| !s.is_empty())
                                        {
                                            snap.artist = ar.to_string();
                                        }
                                        if let Some(al) = np_album.filter(|s| !s.is_empty()) {
                                            snap.album = al.to_string();
                                        }
                                    }
                                }
                                snap.recompute_current_stream_specs();
                                changed = true;
                            }
                        }
                    }
                }
                if !incoming_is_placeholder
                    && snap.transition_from_pqi.is_none()
                    && !snap.pending_play_tracks
                {
                    let ep = snap.cmd_epoch.max(1);
                    if snap.settled_play_epoch < ep {
                        snap.settled_play_epoch = ep;
                        changed = true;
                    }
                }
            } else {
                if snap.transition_from_pqi.is_some()
                    && (snap.cmd_in_flight || snap.pending_play_tracks)
                {
                    // Reject `time`-only / `controls`-only packets from outgoing track while command/switch is in flight!
                    return;
                }
                if scrubber_is_indet_pkt {
                    snap.scrubber_indeterminate = true;
                }
                let incoming_is_placeholder = snap.is_unsettled_placeholder_metadata(
                    np_aid.as_deref(),
                    np_title,
                    incoming_artist,
                );
                let settled_np_aid = (!incoming_is_placeholder)
                    .then_some(np_aid.as_ref())
                    .flatten();
                if !incoming_is_placeholder {
                    if let Some(desc) = np_desc {
                        snap.current_descriptor = Some(desc);
                    }
                }
                if mismatch_to_log.is_none() {
                    if let Some(rec) = snap.evaluate_settled_play_track_with_identities(
                        np_aid.as_deref(),
                        np_cloud_id,
                        np_lib_id,
                        np_title,
                        incoming_artist,
                        None,
                        "playback_event_no_pqi",
                    ) {
                        mismatch_to_log = Some(rec);
                        changed = true;
                    }
                }
                snap.clear_skip_expectation_if_track_changed(
                    None,
                    settled_np_aid.map(String::as_str),
                );
                if let Some(aid) = settled_np_aid.filter(|_| snap.adam_id.is_none()) {
                    snap.adam_id = Some(aid.clone());
                    snap.recompute_current_stream_specs();
                    changed = true;
                }
            }

            if let Some(lyrics_txt) = lyr_body.filter(|s| !s.trim().is_empty()) {
                let is_ttml = lyr_state.is_some_and(|st| st.eq_ignore_ascii_case("ttml"))
                    || lyrics_txt.contains("<tt");
                let lyrics_np_aid = np_aid
                    .as_ref()
                    .filter(|id| {
                        !snap.is_unsettled_placeholder_metadata(
                            Some(id.as_str()),
                            np_title,
                            incoming_artist,
                        )
                    })
                    .cloned();
                if let Some(aid) = lyrics_np_aid.or_else(|| snap.adam_id.clone()) {
                    snap.cache_lyrics_bounded(aid.clone(), lyrics_txt.to_string(), is_ttml);
                    if let Some(req_id) = snap.requested_track_id.clone() {
                        if req_id != aid {
                            snap.cache_lyrics_bounded(req_id, lyrics_txt.to_string(), is_ttml);
                        }
                    }
                }
            }

            // 2. Update `scrubberState` & `canBePositioned`
            // Disassembly `0xA0D889` & `0x2B683E`: `canBePositioned` is omitted from `time` when `false`!
            if let Some(sc) = scrubber_opt {
                snap.scrubber_indeterminate =
                    sc.eq_ignore_ascii_case("indeterminate") || sc.eq_ignore_ascii_case("unknown");
                changed = true;
            }
            if let Some(cbp) = cbp_opt {
                snap.can_be_positioned = cbp;
                if cbp && scrubber_opt.is_none() {
                    snap.scrubber_indeterminate = false;
                }
                changed = true;
            } else if time_d.is_some() {
                snap.can_be_positioned = false;
            }

            // 3. Determine playback status (`Playing` / `Paused` / `Stopped`) & onset readiness
            let mut next_status: Option<&'static str> = None;
            let cmd_starting = snap.cmd_in_flight || snap.pending_play_tracks;
            let optimistic_pause_active = is_optimistic_pause_active_atomic();
            if !optimistic_pause_active {
                snap.optimistic_pause_until = None;
            }
            let incoming_claims_playing = explicit_is_playing == Some(true)
                || play_btn_state.is_some_and(|pbs| pbs.eq_ignore_ascii_case("pause"));
            let suppressed_stale_playing = optimistic_pause_active && incoming_claims_playing;
            let is_authoritative_paused_pkt = explicit_is_playing == Some(false)
                || play_btn_state.is_some_and(|pbs| {
                    pbs.eq_ignore_ascii_case("stop")
                        || (pbs.eq_ignore_ascii_case("play")
                            && !target_rate_opt.is_some_and(|tr| tr > 0.5))
                })
                || target_rate_opt.is_some_and(|tr| tr <= 0.01);

            if let Some(exp_play) = explicit_is_playing {
                if exp_play {
                    if !optimistic_pause_active {
                        next_status = Some("Playing");
                        snap.play_btn_shows_pause = true;
                        snap.desired_playing = true;
                        snap.scrubber_indeterminate = false;
                    }
                } else {
                    next_status = Some("Paused");
                    snap.play_btn_shows_pause = false;
                    snap.desired_playing = false;
                    snap.awaiting_audio_onset = false;
                    snap.onset_playing_confirmed_at = None;
                    clear_optimistic_pause_atomic();
                    snap.optimistic_pause_until = None;
                    snap.post_resume_resync_until = None;
                }
            } else if let Some(pbs) = play_btn_state {
                if pbs.eq_ignore_ascii_case("pause") {
                    if !optimistic_pause_active {
                        next_status = Some("Playing");
                        snap.play_btn_shows_pause = true;
                        snap.desired_playing = true;
                        if scrubber_opt.is_none() {
                            snap.scrubber_indeterminate = false;
                        }
                    }
                } else if pbs.eq_ignore_ascii_case("stop") {
                    snap.play_btn_shows_pause = false;
                    if !cmd_starting {
                        snap.desired_playing = false;
                        snap.awaiting_audio_onset = false;
                        snap.onset_playing_confirmed_at = None;
                        snap.scrubber_indeterminate = false;
                        clear_optimistic_pause_atomic();
                        snap.optimistic_pause_until = None;
                        snap.post_resume_resync_until = None;
                        next_status = Some("Stopped");
                    }
                } else if pbs.eq_ignore_ascii_case("play") {
                    let was_confirmed_playing = snap.status == "Playing"
                        && !snap.awaiting_audio_onset
                        && !snap.scrubber_indeterminate;
                    let rate_wants_play = target_rate_opt.is_some_and(|tr| tr > 0.5);
                    if rate_wants_play {
                        if !optimistic_pause_active {
                            snap.desired_playing = true;
                            if !was_confirmed_playing {
                                snap.play_btn_shows_pause = false;
                                next_status = Some("Paused");
                            }
                        }
                    } else if !cmd_starting {
                        snap.play_btn_shows_pause = false;
                        snap.desired_playing = false;
                        snap.awaiting_audio_onset = false;
                        snap.onset_playing_confirmed_at = None;
                        clear_optimistic_pause_atomic();
                        snap.optimistic_pause_until = None;
                        snap.post_resume_resync_until = None;
                        next_status = Some("Paused");
                    }
                }
            } else if let Some(tr) = target_rate_opt {
                if tr <= 0.01 && !cmd_starting && !snap.awaiting_audio_onset {
                    next_status = Some("Paused");
                    snap.desired_playing = false;
                    snap.play_btn_shows_pause = false;
                    clear_optimistic_pause_atomic();
                    snap.optimistic_pause_until = None;
                    snap.post_resume_resync_until = None;
                } else if tr > 0.01 && !optimistic_pause_active {
                    snap.desired_playing = true;
                }
            }

            // 4. Update `duration`
            if let Some(dur) = dur_opt {
                if dur > 0.0 {
                    snap.duration_sec = dur;
                    changed = true;
                }
            }

            // 5. Apply authoritative backend playback status + `currentTime` with bidirectional soft-PLL
            let cur_pos_before = snap.current_position_sec();
            if let Some(st_str) = next_status {
                snap.status = st_str.to_string();
                snap.active = st_str != "Stopped";
                if matches!(st_str, "Paused" | "Stopped") {
                    clear_optimistic_pause_atomic();
                    snap.optimistic_pause_until = None;
                    snap.post_resume_resync_until = None;
                }
                changed = true;
            }
            let post_resume_resync_active = snap
                .post_resume_resync_until
                .is_some_and(|u| now_inst < u);
            if !post_resume_resync_active {
                snap.post_resume_resync_until = None;
            }

            let backend_playing_confirmed = !optimistic_pause_active
                && (explicit_is_playing == Some(true) || snap.play_btn_shows_pause)
                && !snap.scrubber_indeterminate;

            if let Some(t) = cur_time_opt {
                let suppress_zero = snap
                    .pending_reload_seek
                    .map(|target| target > 1.0 && t < 1.0)
                    .unwrap_or(false);
                let stale_pre_seek = snap.status == "Playing"
                    && snap.optimistic_seek_target.is_some_and(|(target, until)| {
                        (now_inst < until || snap.seeking_in_flight > 0)
                            && (t - target).abs() > 0.35
                    });
                if snap.status != "Playing"
                    || snap.optimistic_seek_target.is_some_and(|(target, until)| {
                        (now_inst >= until && snap.seeking_in_flight == 0)
                            || (t - target).abs() <= 0.35
                    })
                {
                    snap.optimistic_seek_target = None;
                }
                if !suppress_zero && !stale_pre_seek {
                    if t < 2.5 {
                        if let Some(PendingPlaybackExpectation::SkipTrack {
                            action,
                            from_pos_sec,
                            saw_backend_restart_pos,
                            ..
                        }) = snap.pending_expectation.as_mut()
                        {
                            if action == "prev" && *from_pos_sec > 3.0 {
                                *saw_backend_restart_pos = true;
                            }
                        }
                    }
                    let scrubber_is_indet = scrubber_opt.is_some_and(|sc| {
                        sc.eq_ignore_ascii_case("indeterminate")
                            || sc.eq_ignore_ascii_case("unknown")
                    });
                    if scrubber_is_indet {
                        snap.onset_playing_confirmed_at = None;
                    }
                    let cbp_ready =
                        cbp_opt == Some(true) || (snap.can_be_positioned && scrubber_opt.is_none());
                    let ready_signal = cbp_ready
                        || backend_playing_confirmed
                        || (!optimistic_pause_active && explicit_is_playing == Some(true));
                    let onset_meter_ready = snap.audio_onset_watch_epoch != 0
                        && crate::audio_viz::has_amp_agent_audio_onset_since(
                            snap.audio_onset_watch_epoch,
                        );
                    // While `awaiting_audio_onset == true` and `t <= 0.02`, do NOT falsely arm
                    // wall-clock extrapolation (`anchor_instant`) solely because `cbp_ready` or
                    // `playButtonState == "pause"` arrived before FairPlay/HLS actually started
                    // rendering audio — hold cleanly at `0.0` until `t > 0.02`, real WASAPI audio
                    // onset, or the safe fallback timeout after playing+positionable confirmation.
                    let onset_fallback_ready = if snap.awaiting_audio_onset
                        && !scrubber_is_indet
                        && ready_signal
                        && (cbp_ready || backend_playing_confirmed)
                    {
                        let first_confirmed =
                            *snap.onset_playing_confirmed_at.get_or_insert(now_inst);
                        now_inst.saturating_duration_since(first_confirmed)
                            >= AUDIO_ONSET_FALLBACK_TIMEOUT
                    } else {
                        false
                    };
                    let time_confirms_onset = !scrubber_is_indet
                        && (t > AUDIO_ONSET_MIN_ADVANCE_SEC
                            || (!snap.awaiting_audio_onset && ready_signal)
                            || (ready_signal && (onset_meter_ready || onset_fallback_ready)));
                    if time_confirms_onset {
                        snap.awaiting_audio_onset = false;
                        snap.onset_playing_confirmed_at = None;
                        snap.scrubber_indeterminate = false;
                        if !optimistic_pause_active
                            && (snap.desired_playing
                                || snap.play_btn_shows_pause
                                || explicit_is_playing == Some(true))
                            && !matches!(next_status, Some("Paused") | Some("Stopped"))
                        {
                            snap.status = "Playing".to_string();
                            snap.active = true;
                            snap.play_btn_shows_pause = true;
                        }
                    }
                    let can_advance_on_time_event = snap.status == "Playing"
                        && !snap.awaiting_audio_onset
                        && !snap.scrubber_indeterminate;
                    let effective_t = if can_advance_on_time_event && t > 0.02 {
                        t.max(0.0) + 0.018
                    } else {
                        t.max(0.0)
                    };
                    if was_advancing
                        && can_advance_on_time_event
                        && !just_switched_pqi
                        && snap.seeking_in_flight == 0
                    {
                        if let Some(next_pos) = compute_playing_pll_position(
                            cur_pos_before,
                            effective_t,
                            post_resume_resync_active,
                        ) {
                            snap.anchor_pos_sec = next_pos;
                            snap.anchor_instant = Some(now_inst);
                            changed = true;
                        }
                    } else if snap.status != "Playing"
                        && !just_switched_pqi
                        && snap.seeking_in_flight == 0
                    {
                        // Suppress ONLY stale in-flight `Playing` (or unconfirmed time-only)
                        // callbacks during the optimistic pause window; allow authoritative
                        // `Paused`/`Stopped` callbacks to settle `anchor_pos_sec` cleanly so
                        // pause/resume never accumulates clock drift!
                        let hold_frozen = snap.status != "Stopped"
                            && (suppressed_stale_playing
                                || (optimistic_pause_active && !is_authoritative_paused_pkt));
                        if hold_frozen {
                            let anchor_changed = snap.anchor_instant.is_some()
                                || (snap.anchor_pos_sec - cur_pos_before).abs() > 1e-6;
                            snap.anchor_pos_sec = cur_pos_before;
                            snap.anchor_instant = None;
                            if anchor_changed {
                                changed = true;
                            }
                        } else {
                            let anchor_changed = snap.anchor_instant.is_some()
                                || (snap.anchor_pos_sec - effective_t).abs() > 1e-6;
                            snap.anchor_pos_sec = effective_t;
                            snap.anchor_instant = None;
                            if anchor_changed {
                                changed = true;
                            }
                        }
                    } else {
                        snap.anchor_pos_sec = effective_t;
                        snap.anchor_instant = can_advance_on_time_event.then_some(now_inst);
                        changed = true;
                    }
                }
            } else if snap.status == "Playing" {
                if snap.awaiting_audio_onset && backend_playing_confirmed {
                    let onset_meter_ready = snap.audio_onset_watch_epoch != 0
                        && crate::audio_viz::has_amp_agent_audio_onset_since(
                            snap.audio_onset_watch_epoch,
                        );
                    let onset_fallback_ready = if snap.can_be_positioned {
                        let first_confirmed =
                            *snap.onset_playing_confirmed_at.get_or_insert(now_inst);
                        now_inst.saturating_duration_since(first_confirmed)
                            >= AUDIO_ONSET_FALLBACK_TIMEOUT
                    } else {
                        false
                    };
                    if snap.anchor_pos_sec > AUDIO_ONSET_MIN_ADVANCE_SEC
                        || onset_meter_ready
                        || onset_fallback_ready
                    {
                        snap.awaiting_audio_onset = false;
                        snap.onset_playing_confirmed_at = None;
                        snap.anchor_instant = (snap.seeking_in_flight == 0).then_some(now_inst);
                        changed = true;
                    }
                } else if !snap.awaiting_audio_onset
                    && !snap.scrubber_indeterminate
                    && !was_advancing
                    && snap.seeking_in_flight == 0
                {
                    snap.anchor_pos_sec = cur_pos_before;
                    snap.anchor_instant = Some(now_inst);
                    changed = true;
                }
            } else {
                // Paused or Stopped without explicit `currentTime`: freeze monotonic position cleanly
                snap.anchor_pos_sec = if snap.status == "Stopped" {
                    0.0
                } else {
                    cur_pos_before
                };
                snap.anchor_instant = None;
            }

            if let Some(sr) = sr_opt {
                if sr > 0 {
                    snap.live_agent_sample_rate = Some(sr as u32);
                    if let Some(bd) = bd_opt.filter(|&b| b >= 16 && b <= 32) {
                        snap.live_agent_bit_depth = Some(bd as u16);
                    }
                    if let Some(fmt) = fmt_opt {
                        snap.live_agent_format = Some(fmt.to_string());
                    }
                    let khz = (sr as f64) / 1000.0;
                    let sr_text = if (khz.fract()).abs() < 0.01 {
                        format!("{:.0}kHz", khz)
                    } else {
                        format!("{:.1}kHz", khz)
                    };
                    let is_aac = fmt_opt.is_some_and(|f| f.eq_ignore_ascii_case("aac"));
                    snap.audio_quality = Some(if is_aac {
                        format!("AAC {sr_text}")
                    } else {
                        let bd = bd_opt.unwrap_or(24);
                        format!("ALAC {bd}-bit / {sr_text}")
                    });
                    snap.recompute_current_stream_specs();
                    changed = true;
                }
            }
        }
        if let Some(rec) = mismatch_to_log {
            log_playback_mismatch(&rec);
            changed = true;
        }
        if changed {
            AGENT_STATE_SEQ.fetch_add(1, Ordering::Release);
            crate::audio_viz::wake_registered_ui_window();
        }
    }

    unsafe fn rust_to_hstring(s: &str) -> Result<HSTRING, String> {
        let wide: Vec<u16> = s.encode_utf16().collect();
        let mut h: HSTRING = null_mut();
        let hr = WindowsCreateString(wide.as_ptr(), wide.len() as u32, &mut h);
        if hr < 0 {
            Err(format!("WindowsCreateString 失败: 0x{:08X}", hr as u32))
        } else {
            Ok(h)
        }
    }

    unsafe fn hstring_to_rust(h: HSTRING) -> String {
        if h.is_null() {
            return String::new();
        }
        let mut len: u32 = 0;
        let ptr = WindowsGetStringRawBuffer(h, &mut len);
        if ptr.is_null() || len == 0 {
            return String::new();
        }
        let slice = std::slice::from_raw_parts(ptr, len as usize);
        String::from_utf16_lossy(slice)
    }

    unsafe fn await_async_hstring(op: *mut c_void, timeout_ms: u64) -> Result<String, String> {
        if op.is_null() {
            return Err("IAsyncOperation_HSTRING 为空".to_string());
        }
        let unk_vtbl = *(op as *const *const unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT);
        let qi_fn = *unk_vtbl;
        let release_fn: unsafe extern "system" fn(*mut c_void) -> ULONG =
            std::mem::transmute(*(unk_vtbl.add(2)));

        let mut async_info: *mut c_void = null_mut();
        let hr = qi_fn(op, &IID_IASYNC_INFO, &mut async_info);
        if hr < 0 || async_info.is_null() {
            release_fn(op);
            return Err(format!("QueryInterface(IAsyncInfo) 失败: 0x{:08X}", hr as u32));
        }

        let ai_vtbl = *(async_info as *const *const *const c_void);
        let get_status_fn: unsafe extern "system" fn(*mut c_void, *mut i32) -> HRESULT =
            std::mem::transmute(*(ai_vtbl.add(7)));
        let close_fn: unsafe extern "system" fn(*mut c_void) -> HRESULT =
            std::mem::transmute(*(ai_vtbl.add(10)));
        let ai_release_fn: unsafe extern "system" fn(*mut c_void) -> ULONG =
            std::mem::transmute(*(ai_vtbl.add(2)));

        let start = Instant::now();
        let mut status: i32 = 0;
        loop {
            let s_hr = get_status_fn(async_info, &mut status);
            if s_hr < 0 || status != 0 {
                break;
            }
            if start.elapsed() > Duration::from_millis(timeout_ms) {
                let _ = close_fn(async_info);
                ai_release_fn(async_info);
                release_fn(op);
                return Err("等待 AMPLibraryAgent 异步命令超时".to_string());
            }
            std::thread::sleep(Duration::from_millis(12));
        }

        let mut output = String::new();
        if status == 1 {
            let op_vtbl = *(op as *const *const *const c_void);
            let get_results_fn: unsafe extern "system" fn(*mut c_void, *mut HSTRING) -> HRESULT =
                std::mem::transmute(*(op_vtbl.add(8)));
            let mut h_res: HSTRING = null_mut();
            let r_hr = get_results_fn(op, &mut h_res);
            if r_hr >= 0 && !h_res.is_null() {
                output = hstring_to_rust(h_res);
                let _ = WindowsDeleteString(h_res);
            }
        }

        let _ = close_fn(async_info);
        ai_release_fn(async_info);
        release_fn(op);

        if status == 1 {
            Ok(output)
        } else {
            Err(format!("AMPLibraryAgent 异步状态异常: status={status}"))
        }
    }

    fn ensure_amp_proxy_dll() -> Result<std::path::PathBuf, String> {
        let mut candidates = Vec::new();
        if let Ok(exe_path) = std::env::current_exe() {
            if let Some(dir) = exe_path.parent() {
                candidates.push(dir.join("amp_proxy.dll"));
            }
        }
        candidates.push(std::env::temp_dir().join("am_light_amp_proxy.dll"));

        for dll_path in &candidates {
            let needs_write = match fs::metadata(dll_path) {
                Ok(m) => m.len() != AMP_PROXY_DLL_BYTES.len() as u64,
                Err(_) => true,
            };
            if !needs_write || fs::write(dll_path, AMP_PROXY_DLL_BYTES).is_ok() {
                if dll_path.exists() {
                    return Ok(dll_path.clone());
                }
            }
        }
        Err("释放 amp_proxy.dll 失败".to_string())
    }

    /// RAII COM MTA guard that balances every successful `CoInitializeEx` (`S_OK` / `S_FALSE`)
    /// with `CoUninitialize` on Drop, eliminating COM initialization refcount leaks on worker threads.
    struct ComGuard {
        should_uninit: bool,
    }

    impl ComGuard {
        unsafe fn init_mta() -> Self {
            let hr = CoInitializeEx(null_mut(), 0); // COINIT_MULTITHREADED = 0
            Self {
                should_uninit: hr == 0 || hr == 1,
            }
        }
    }

    impl Drop for ComGuard {
        fn drop(&mut self) {
            if self.should_uninit {
                unsafe {
                    CoUninitialize();
                }
            }
        }
    }

    static COM_SEC_ONCE: Once = Once::new();
    static COM_SEC_HR: AtomicI32 = AtomicI32::new(i32::MIN);

    pub fn init_process_com_security() -> i32 {
        unsafe {
            COM_SEC_ONCE.call_once(|| {
                // NULL security descriptor + RPC_C_AUTHN_LEVEL_NONE disables DCOM ACL rejection
                // for reverse callbacks from MSIX AppContainer `AMPLibraryAgent.exe`.
                let mut hr = CoInitializeSecurity(
                    null_mut(),
                    -1,
                    null_mut(),
                    null_mut(),
                    1, // RPC_C_AUTHN_LEVEL_NONE
                    2, // RPC_C_IMP_LEVEL_IDENTIFY
                    null_mut(),
                    0, // EOAC_NONE
                    null_mut(),
                );
                if hr == 0x8004_01F0u32 as i32 {
                    let _com_guard = ComGuard::init_mta();
                    hr = CoInitializeSecurity(
                        null_mut(),
                        -1,
                        null_mut(),
                        null_mut(),
                        1, // RPC_C_AUTHN_LEVEL_NONE
                        2, // RPC_C_IMP_LEVEL_IDENTIFY
                        null_mut(),
                        0,
                        null_mut(),
                    );
                }
                if hr == 0x8001_0119u32 as i32 {
                    hr = 0;
                }
                COM_SEC_HR.store(hr, Ordering::Release);
            });
            COM_SEC_HR.load(Ordering::Acquire)
        }
    }

    pub fn com_security_init_hr() -> i32 {
        COM_SEC_HR.load(Ordering::Acquire)
    }

    pub fn playback_event_count() -> u64 {
        PB_EVENT_COUNT.load(Ordering::Relaxed)
    }

    pub fn playback_reg_diagnostics() -> (i32, i32, u64) {
        let hrs = LAST_PB_REG_HRS.load(Ordering::Acquire);
        let toks = LAST_PB_REG_TOKS.load(Ordering::Acquire);
        ((hrs >> 32) as u32 as i32, (hrs & 0xFFFF_FFFF) as u32 as i32, toks)
    }

    pub fn query_playback_delegate_iid(data1: u32, data2: u16, data3: u16, data4: [u8; 8]) -> i32 {
        unsafe {
            let iid = GUID {
                data1,
                data2,
                data3,
                data4,
            };
            let mut out: *mut c_void = null_mut();
            let hr = pb_qi(&raw mut PB_DELEGATE, &iid, &mut out);
            if hr >= 0 && !out.is_null() {
                let _ = pb_release(&raw mut PB_DELEGATE);
            }
            hr
        }
    }

    pub fn dispatch_playback_event_plist(plist: &PlistValue) {
        PB_EVENT_COUNT.fetch_add(1, Ordering::Relaxed);
        handle_incoming_playback_event(plist);
    }

    #[must_use]
    unsafe fn init_com_and_security() -> ComGuard {
        let guard = ComGuard::init_mta();
        let _ = init_process_com_security();
        guard
    }

    pub fn list_matching_pids(exe_name_lower: &str) -> Vec<u32> {
        let mut pids = Vec::new();
        unsafe {
            let snap = CreateToolhelp32Snapshot(0x0000_0002 /* TH32CS_SNAPPROCESS */, 0);
            if snap.is_null() || (snap as isize) == -1 {
                return pids;
            }
            let mut entry: PROCESSENTRY32W = zeroed();
            entry.dw_size = size_of::<PROCESSENTRY32W>() as u32;
            if Process32FirstW(snap, &mut entry) != 0 {
                loop {
                    let end = entry
                        .sz_exe_file
                        .iter()
                        .position(|&c| c == 0)
                        .unwrap_or(entry.sz_exe_file.len());
                    let name = String::from_utf16_lossy(&entry.sz_exe_file[..end]);
                    if name.eq_ignore_ascii_case(exe_name_lower) {
                        pids.push(entry.th32_process_id);
                    }
                    if Process32NextW(snap, &mut entry) == 0 {
                        break;
                    }
                }
            }
            let _ = CloseHandle(snap);
        }
        pids
    }

    unsafe extern "system" fn close_window_for_pid_proc(hwnd: *mut c_void, lparam: isize) -> i32 {
        let target_pid = lparam as u32;
        let mut wnd_pid: u32 = 0;
        GetWindowThreadProcessId(hwnd, &mut wnd_pid);
        if wnd_pid == target_pid {
            let _ = PostMessageW(hwnd, 0x0010 /* WM_CLOSE */, 0, 0);
        }
        1
    }

    pub fn close_apple_music_frontend_if_running() {
        let pids = list_matching_pids("AppleMusic.exe");
        if pids.is_empty() {
            return;
        }
        unsafe {
            for &pid in &pids {
                let _ = EnumWindows(close_window_for_pid_proc, pid as isize);
            }
        }
        std::thread::sleep(Duration::from_millis(280));
        let remaining = list_matching_pids("AppleMusic.exe");
        unsafe {
            for pid in remaining {
                let h = OpenProcess(0x0001 /* PROCESS_TERMINATE */, 0, pid);
                if !h.is_null() {
                    let _ = TerminateProcess(h, 0);
                    let _ = CloseHandle(h);
                }
            }
        }
        if !pids.is_empty() {
            std::thread::sleep(Duration::from_millis(180));
        }
    }

    struct FindAppWindowCtx {
        target_pid: u32,
        visible_hwnd: *mut c_void,
        hidden_hwnd: *mut c_void,
    }

    unsafe extern "system" fn find_app_window_proc(hwnd: *mut c_void, lparam: isize) -> i32 {
        let ctx = &mut *(lparam as *mut FindAppWindowCtx);
        let mut wnd_pid: u32 = 0;
        GetWindowThreadProcessId(hwnd, &mut wnd_pid);
        if wnd_pid == ctx.target_pid {
            let mut cls_buf = [0u16; 64];
            let cls_len = GetClassNameW(hwnd, cls_buf.as_mut_ptr(), cls_buf.len() as i32);
            if cls_len > 0 {
                let cls_name = String::from_utf16_lossy(&cls_buf[..cls_len as usize]);
                if cls_name == "AMLightNativeWindowClass" {
                    if IsWindowVisible(hwnd) != 0 {
                        ctx.visible_hwnd = hwnd;
                        return 0;
                    } else if ctx.hidden_hwnd.is_null() {
                        ctx.hidden_hwnd = hwnd;
                    }
                }
            }
        }
        1
    }

    pub fn ensure_single_ui_instance_or_focus() -> bool {
        unsafe {
            let my_pid = GetCurrentProcessId();
            let exe_name = std::env::current_exe()
                .ok()
                .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
                .unwrap_or_else(|| "AM-Light.exe".to_string());

            let mut killed_zombie = false;
            for pid in list_matching_pids(&exe_name) {
                if pid == my_pid {
                    continue;
                }
                let mut ctx = FindAppWindowCtx {
                    target_pid: pid,
                    visible_hwnd: null_mut(),
                    hidden_hwnd: null_mut(),
                };
                let _ = EnumWindows(
                    find_app_window_proc,
                    (&mut ctx as *mut FindAppWindowCtx) as isize,
                );
                let target_hwnd = if !ctx.visible_hwnd.is_null() {
                    ctx.visible_hwnd
                } else {
                    ctx.hidden_hwnd
                };
                if !target_hwnd.is_null() {
                    let _ = ShowWindow(target_hwnd, 5 /* SW_SHOW */);
                    if IsIconic(target_hwnd) != 0 {
                        let _ = ShowWindow(target_hwnd, 9 /* SW_RESTORE */);
                    }
                    let _ = SetForegroundWindow(target_hwnd);
                    let _ = PostMessageW(
                        target_hwnd,
                        crate::app_ui::WM_APP_TRAY_RESTORE_WINDOW,
                        0,
                        0,
                    );
                    return false;
                } else {
                    let h = OpenProcess(0x0001 /* PROCESS_TERMINATE */, 0, pid);
                    if !h.is_null() {
                        let _ = TerminateProcess(h, 0);
                        let _ = CloseHandle(h);
                        killed_zombie = true;
                    }
                }
            }
            if killed_zombie {
                std::thread::sleep(Duration::from_millis(380));
            }
            true
        }
    }

    pub fn show_fatal_error_dialog(msg: &str) {
        unsafe {
            let mut text_w: Vec<u16> = msg.encode_utf16().collect();
            text_w.push(0);
            let mut title_w: Vec<u16> = "AM Light 启动异常".encode_utf16().collect();
            title_w.push(0);
            let _ = MessageBoxW(null_mut(), text_w.as_ptr(), title_w.as_ptr(), 0x10 /* MB_ICONERROR */);
        }
    }

    enum WorkerCmd {
        PlayTracks {
            tracks: Vec<AgentTrackInput>,
            start_index: usize,
            reply: mpsc::SyncSender<Result<SmtcState, String>>,
        },
        QueueNext {
            track: AgentTrackInput,
            reply: mpsc::SyncSender<Result<SmtcState, String>>,
        },
        Control {
            action: String,
            value: Option<f64>,
            reply: mpsc::SyncSender<Result<SmtcState, String>>,
        },
        EnsureConnected {
            reply: mpsc::SyncSender<Result<AgentStatus, String>>,
        },
        GetPrefs {
            reply: mpsc::SyncSender<Result<AudioPrefs, String>>,
        },
        SetPrefs {
            prefs: AudioPrefs,
            reply: mpsc::SyncSender<Result<AudioPrefs, String>>,
        },
        DownloadQueueAction {
            pause: bool,
            reply: mpsc::SyncSender<Result<(), String>>,
        },
        SaveAgentLog {
            folder: String,
            filename: String,
            reply: mpsc::SyncSender<Result<String, String>>,
        },
        GetLyrics {
            adam_id: String,
            connect_if_needed: bool,
            reply: mpsc::SyncSender<Result<Option<(String, bool)>, String>>,
        },
        InspectCommandTable {
            connect_if_needed: bool,
            reply: mpsc::SyncSender<Result<crate::amp_compat::AmpCompatReport, String>>,
        },
        Disconnect {
            reply: mpsc::SyncSender<Result<(), String>>,
        },
        #[cfg(test)]
        QueryLiveQueueSections {
            reply: mpsc::SyncSender<
                Result<(Option<LiveQueueItemSnapshot>, Vec<LiveQueueItemSnapshot>), String>,
            >,
        },
    }

    fn plist_bool_or(dict: &PlistValue, key: &str, default: bool) -> bool {
        dict.get(key)
            .and_then(|v| v.as_bool().or_else(|| v.as_i64().map(|n| n != 0)))
            .unwrap_or(default)
    }

    fn plist_i64_or(dict: &PlistValue, key: &str, default: i64) -> i64 {
        dict.get(key).and_then(PlistValue::as_i64).unwrap_or(default)
    }

    struct LiveQueueSnapshot {
        current: Option<AgentTrackInput>,
        up_next: Vec<AgentTrackInput>,
    }

    struct AgentSession {
        lib: *mut IAMPLibrary,
        my_pid: u32,
        agent_pid: Option<u32>,
        client_id: u32,
        pb_tok: EventRegistrationToken,
        pbcb_tok: EventRegistrationToken,
        next_cid: u64,
        next_fid: u64,
        next_seqid: u32,
        library_dbid: Option<u64>,
        cloud_lib_id_cache: HashMap<String, String>,
        grace_until: Instant,
        last_queue: Vec<AgentTrackInput>,
        last_queue_pos: usize,
        last_up_next_len: usize,
        started_via_library_params: bool,
        loaded_queue_prefix_offset: usize,
        loaded_queue_initial_end_offset: usize,
        pending_queue_later: Option<PendingQueueLater>,
        pending_user_queue_next: Option<PendingUserQueueNext>,
        in_flight_store_queue_wait: Option<(Instant, usize)>,
        cmds: crate::amp_compat::PlaybackCommandTable,
        compat_report: crate::amp_compat::AmpCompatReport,
    }

    impl AgentSession {
        unsafe fn connect() -> Result<Self, String> {
            let _ = ensure_amp_proxy_dll()?;
            let _connect_com = init_com_and_security();

            // Ensure AppleMusic.exe UI frontend is NOT occupying the single Music MediaApp slot.
            close_apple_music_frontend_if_running();

            let mut raw_lib: *mut c_void = null_mut();
            let hr = CoCreateInstance(
                &CLSID_AMP_MUSIC_LIBRARY,
                null_mut(),
                0x4, // CLSCTX_LOCAL_SERVER
                &IID_IAMP_LIBRARY,
                &mut raw_lib,
            );
            if hr < 0 || raw_lib.is_null() {
                if (hr as u32) == 0x80070005 {
                    return Err(
                        "连接 Apple Music 播放服务被系统权限拦截 (0x80070005：当前 exe 处于 Windows 低完整性级别 Low Mandatory Level)。请打开正常权限目录下的 AM-Light.exe，或在终端执行 icacls \"程序目录\" /setintegritylevel Medium /T".to_string(),
                    );
                }
                return Err(format!(
                    "连接 Apple Music 播放服务 (AMPLibraryAgent) 失败 (HRESULT=0x{:08X})。请确认系统已安装 Apple Music。",
                    hr as u32
                ));
            }
            let lib = raw_lib as *mut IAMPLibrary;
            set_active_lib_ptr(lib);

            struct ConnectLibGuard {
                lib: *mut IAMPLibrary,
                pb_tok: EventRegistrationToken,
                pbcb_tok: EventRegistrationToken,
            }

            impl ConnectLibGuard {
                fn disarm(&mut self) {
                    self.lib = null_mut();
                    self.pb_tok.value = 0;
                    self.pbcb_tok.value = 0;
                }
            }

            impl Drop for ConnectLibGuard {
                fn drop(&mut self) {
                    if self.lib.is_null() {
                        return;
                    }
                    unsafe {
                        if self.pbcb_tok.value != 0 {
                            let _ = ((*(*self.lib).lp_vtbl)
                                .remove_playback_event_with_callback_handler)(
                                self.lib,
                                self.pbcb_tok,
                            );
                        }
                        if self.pb_tok.value != 0 {
                            let _ = ((*(*self.lib).lp_vtbl).remove_playback_event_handler)(
                                self.lib,
                                self.pb_tok,
                            );
                        }
                        clear_active_lib_ptr_if_matches(self.lib);
                        let _ = ((*(*self.lib).lp_vtbl).release)(self.lib);
                    }
                    self.lib = null_mut();
                }
            }

            let mut connect_guard = ConnectLibGuard {
                lib,
                pb_tok: EventRegistrationToken::default(),
                pbcb_tok: EventRegistrationToken::default(),
            };

            let my_pid = GetCurrentProcessId();
            let mut agent_pid: u32 = 0;
            let mut setup_res: i32 = 0;
            let hr_setup = ((*(*lib).lp_vtbl).setup)(lib, my_pid, &mut agent_pid, &mut setup_res);
            if hr_setup < 0 {
                if (hr_setup as u32) == 0x80070005 {
                    return Err(
                        "AMPLibrary.Setup 被系统权限拦截 (0x80070005：当前 exe 处于 Windows 低完整性级别)。请打开正常权限目录下的 AM-Light.exe，或执行 icacls \"程序目录\" /setintegritylevel Medium /T".to_string(),
                    );
                }
                return Err(format!("AMPLibrary.Setup 失败: 0x{:08X}", hr_setup as u32));
            }

            let mut pb_tok = EventRegistrationToken::default();
            let mut pbcb_tok = EventRegistrationToken::default();
            let hr_pb = ((*(*lib).lp_vtbl).add_playback_event_handler)(
                lib,
                (&raw mut PB_DELEGATE) as *mut c_void,
                &mut pb_tok,
            );
            connect_guard.pb_tok = pb_tok;
            let hr_pbcb = ((*(*lib).lp_vtbl).add_playback_event_with_callback_handler)(
                lib,
                (&raw mut PBCB_DELEGATE) as *mut c_void,
                &mut pbcb_tok,
            );
            connect_guard.pbcb_tok = pbcb_tok;
            LAST_PB_REG_HRS.store(((hr_pb as u32 as u64) << 32) | (hr_pbcb as u32 as u64), Ordering::Release);
            LAST_PB_REG_TOKS.store(((pb_tok.value as u64) << 32) | (pbcb_tok.value as u32 as u64), Ordering::Release);

            let mut h_start_res: HSTRING = null_mut();
            let hr_start = ((*(*lib).lp_vtbl).media_app_starting)(lib, 1 /* Music */, &mut h_start_res);
            if !h_start_res.is_null() {
                let _ = WindowsDeleteString(h_start_res);
            }
            if hr_start < 0 {
                return Err(format!(
                    "AMPLibrary.MediaAppStarting 失败: 0x{:08X}",
                    hr_start as u32
                ));
            }

            let mut open_op: *mut c_void = null_mut();
            let hr_open = ((*(*lib).lp_vtbl).media_app_open_library_async)(lib, &mut open_op);
            if hr_open < 0 {
                return Err(format!(
                    "AMPLibrary.MediaAppOpenLibraryAsync 失败: 0x{:08X}",
                    hr_open as u32
                ));
            }
            let open_hex = await_async_hstring(open_op, 20_000)?;
            let open_dbid = decode_bplist_hex(&open_hex)
                .ok()
                .and_then(|p| extract_library_dbid_from_plist(&p));

            // Query library location URL & persistent database ID (`library_dbid`)
            let mut lib_loc_url: Option<String> = None;
            let mut info_dbid: Option<u64> = None;
            let mut info_op: *mut c_void = null_mut();
            if ((*(*lib).lp_vtbl).media_app_get_library_info_async)(lib, &mut info_op) >= 0
                && !info_op.is_null()
            {
                if let Ok(info_hex) = await_async_hstring(info_op, 5_000) {
                    if let Ok(info_plist) = decode_bplist_hex(&info_hex) {
                        lib_loc_url = info_plist
                            .get("responseDict")
                            .and_then(|d| d.get("library-location-url"))
                            .and_then(PlistValue::as_str)
                            .map(|s| s.to_string());
                        info_dbid = extract_library_dbid_from_plist(&info_plist);
                    }
                }
            }
            let library_dbid = info_dbid.or(open_dbid);
            if let Some(dbid) = library_dbid {
                crate::logger::info(
                    "AMAgent",
                    &format!("已获取本机 Apple Music 资料库 DBID=0x{dbid:016x}"),
                );
            } else {
                crate::logger::warn(
                    "AMAgent",
                    "未能从 MediaAppGetLibraryInfoAsync / OpenLibraryAsync 提取 library persistent-id",
                );
            }

            let mut client_id: u32 = 0;
            let _ = ((*(*lib).lp_vtbl).get_client_id)(lib, &mut client_id);
            if client_id == 0 {
                if let Ok(h_name) = rust_to_hstring("Music") {
                    let mut reg_res = RegisterClientResult::default();
                    let _ = ((*(*lib).lp_vtbl).register_library_client)(lib, h_name, 200, &mut reg_res);
                    let _ = WindowsDeleteString(h_name);
                    if reg_res.client_id != 0 {
                        client_id = reg_res.client_id;
                    }
                }
                let _ = ((*(*lib).lp_vtbl).get_client_id)(lib, &mut client_id);
                if client_id == 0 {
                    client_id = 200;
                }
            }

            if let Ok(h_empty) = rust_to_hstring(&empty_dict_hex()) {
                let mut dom_op: *mut c_void = null_mut();
                if ((*(*lib).lp_vtbl).open_domains_async)(lib, 1, client_id, h_empty, &mut dom_op) >= 0
                    && !dom_op.is_null()
                {
                    let _ = await_async_hstring(dom_op, 12_000);
                }
                let _ = WindowsDeleteString(h_empty);
            }

            let mut state_code: i32 = 0;
            let _ = ((*(*lib).lp_vtbl).get_state)(lib, &mut state_code);

            let resolved_agent_pid = if agent_pid > 0 {
                Some(agent_pid)
            } else {
                list_matching_pids("AMPLibraryAgent.exe").into_iter().next()
            };
            let (mut compat_report, full_cmds) =
                crate::amp_compat::resolve_compat_report_for_pid(resolved_agent_pid);

            let initial_vol = SHARED.read().map(|s| s.volume).unwrap_or(0.75);
            LAST_KNOWN_CONNECTED.store(true, Ordering::Release);
            if let Ok(mut snap) = SHARED.write() {
                snap.connected = true;
                snap.agent_pid = resolved_agent_pid;
                snap.client_id = client_id;
                snap.state_code = state_code;
                snap.compat_report = Some(compat_report.clone());
                if let Some(loc) = lib_loc_url {
                    snap.prefs.library_location_url = Some(loc);
                }
            }

            connect_guard.disarm();
            let mut sess = Self {
                lib,
                my_pid,
                agent_pid: resolved_agent_pid,
                client_id,
                pb_tok,
                pbcb_tok,
                next_cid: 100,
                next_fid: 1,
                next_seqid: 1,
                library_dbid,
                cloud_lib_id_cache: HashMap::new(),
                grace_until: Instant::now(),
                last_queue: Vec::new(),
                last_queue_pos: 0,
                last_up_next_len: 0,
                started_via_library_params: false,
                loaded_queue_prefix_offset: 0,
                loaded_queue_initial_end_offset: 0,
                pending_queue_later: None,
                pending_user_queue_next: None,
                in_flight_store_queue_wait: None,
                cmds: compat_report.cmd_table,
                compat_report: compat_report.clone(),
            };

            // Layer 3: Read-only live IPC probe verification (`GetPrefs` & `GetPlayQueueState`)
            sess.run_live_compat_probes(&mut compat_report);
            sess.cmds = compat_report.cmd_table;
            sess.compat_report = compat_report.clone();
            if let Ok(mut snap) = SHARED.write() {
                snap.compat_report = Some(compat_report.clone());
            }

            let summary_line = format!(
                "Connected AMPLibraryAgent pid={:?} | {} | outdated={} | profile={} source={} live_verified={} probe=[{}] | {}",
                resolved_agent_pid,
                compat_report.version_display(),
                compat_report.is_outdated,
                compat_report.profile_id.as_str(),
                compat_report.resolution_source.as_str(),
                compat_report.live_verified,
                compat_report.live_probe_note.as_deref().unwrap_or("-"),
                compat_report.core_cmd_summary(),
            );
            if compat_report.live_verified
                && compat_report.profile_diff_notes.is_empty()
                && !compat_report.is_outdated
            {
                crate::logger::info("amp_compat", &summary_line);
            } else {
                crate::logger::warn("amp_compat", &summary_line);
                if !compat_report.live_verified || !compat_report.profile_diff_notes.is_empty() {
                    crate::amp_compat::dump_command_table_to_log(
                        &compat_report,
                        full_cmds.as_ref(),
                    );
                }
            }

            // Apply initial volume and sync live audio quality prefs from AMPLibraryAgent
            let _ = sess.exec_playback_cmd(
                sess.cmds.set_volume,
                Some(PlistValue::dict([("volume", PlistValue::Real(initial_vol))])),
            );
            let _ = sess.sync_prefs_from_agent();

            Ok(sess)
        }

        unsafe fn probe_get_prefs_cmd(&mut self, cmd_id: u32) -> bool {
            let params = PlistValue::dict([(
                "[prefNames]",
                PlistValue::Array(vec![PlistValue::String("losslessEnabled".to_string())]),
            )]);
            match self.exec_playback_cmd(cmd_id, Some(params)) {
                Ok(resp) => {
                    let err = resp.get("err").and_then(PlistValue::as_i64).unwrap_or(0);
                    err == 0
                        && resp
                            .get("responseDict")
                            .and_then(|d| d.get("prefsDict"))
                            .is_some()
                }
                Err(_) => false,
            }
        }

        unsafe fn probe_get_play_queue_state_cmd(&mut self, cmd_id: u32) -> (bool, bool) {
            match self.exec_playback_cmd(cmd_id, None) {
                Ok(resp) => {
                    let err = resp.get("err").and_then(PlistValue::as_i64).unwrap_or(0);
                    let has_sections = resp
                        .get("responseDict")
                        .and_then(|d| d.get("Sections"))
                        .is_some();
                    (err == 0, has_sections)
                }
                Err(_) => (false, false),
            }
        }

        unsafe fn run_live_compat_probes(
            &mut self,
            report: &mut crate::amp_compat::AmpCompatReport,
        ) {
            let mut probe_notes = Vec::new();
            let mut used_fallback = false;

            // 1. Read-only GetPrefs probe (expect err==0 & responseDict.prefsDict)
            let primary_prefs = report.cmd_table.get_prefs;
            let mut prefs_ok = self.probe_get_prefs_cmd(primary_prefs);
            if !prefs_ok {
                for &cand in &[5036u32, 5031u32] {
                    if cand == primary_prefs {
                        continue;
                    }
                    if self.probe_get_prefs_cmd(cand) {
                        prefs_ok = true;
                        used_fallback = true;
                        report.cmd_table.get_prefs = cand;
                        report.cmd_table.set_prefs = cand + 1;
                        if cand == 5031 && report.cmd_table.get_lyrics == 5028 {
                            report.cmd_table.get_lyrics = 5023;
                        } else if cand == 5036 && report.cmd_table.get_lyrics == 5023 {
                            report.cmd_table.get_lyrics = 5028;
                        }
                        report.profile_diff_notes.push(format!(
                            "LiveProbeFallback: GetPrefs {primary_prefs} -> {cand}, SetPrefs -> {}",
                            cand + 1
                        ));
                        break;
                    }
                }
            }
            probe_notes.push(format!(
                "GetPrefs({})={}",
                report.cmd_table.get_prefs,
                if prefs_ok { "OK" } else { "FAIL" }
            ));

            // 2. Read-only GetPlayQueueState probe (expect err==0, preferring responseDict.Sections)
            let primary_queue = report.cmd_table.get_play_queue_state;
            let (primary_q_ok, primary_q_sections) =
                self.probe_get_play_queue_state_cmd(primary_queue);
            let mut queue_ok = primary_q_ok;
            if !primary_q_ok || !primary_q_sections {
                for &cand in &[5030u32, 5025u32] {
                    if cand == primary_queue {
                        continue;
                    }
                    let (cand_ok, cand_sections) = self.probe_get_play_queue_state_cmd(cand);
                    let prefer_cand = (!primary_q_ok && cand_ok)
                        || (!primary_q_sections && cand_ok && cand_sections);
                    if prefer_cand {
                        queue_ok = true;
                        used_fallback = true;
                        report.cmd_table.get_play_queue_state = cand;
                        report.profile_diff_notes.push(format!(
                            "LiveProbeFallback: GetPlayQueueState {primary_queue} -> {cand}"
                        ));
                        break;
                    }
                }
            }
            probe_notes.push(format!(
                "GetPlayQueueState({})={}",
                report.cmd_table.get_play_queue_state,
                if queue_ok { "OK" } else { "FAIL" }
            ));

            if used_fallback {
                report.resolution_source =
                    crate::amp_compat::CommandResolutionSource::LiveProbeFallback;
                report.profile_id = report.cmd_table.matching_known_profile();
            }
            report.live_verified = prefs_ok && queue_ok;
            report.live_probe_note = Some(probe_notes.join(" · "));
        }

        unsafe fn exec_subsystem_cmd(
            &mut self,
            subsystem_id: i64,
            command_id: u32,
            params: Option<PlistValue>,
        ) -> Result<PlistValue, String> {
            self.next_cid += 1;
            let mut envelope = BTreeMap::new();
            envelope.insert("cid".to_string(), PlistValue::UInt(self.next_cid));
            envelope.insert("subsystem-id".to_string(), PlistValue::Int(subsystem_id));
            envelope.insert("command-id".to_string(), PlistValue::Int(command_id as i64));
            if let Some(p) = params {
                envelope.insert("command-params".to_string(), p);
            }

            let hex_cmd = encode_bplist_hex(&PlistValue::Dict(envelope));
            let h_cmd = rust_to_hstring(&hex_cmd)?;
            let mut op: *mut c_void = null_mut();
            let hr = ((*(*self.lib).lp_vtbl).media_app_exec_agent_command_async)(
                self.lib,
                h_cmd,
                &mut op,
            );
            let _ = WindowsDeleteString(h_cmd);
            if hr < 0 {
                return Err(format!(
                    "执行播放服务指令 ({subsystem_id}:{command_id}) 失败: HRESULT=0x{:08X}",
                    hr as u32
                ));
            }
            let out_hex = await_async_hstring(op, 15_000)?;
            decode_bplist_hex(&out_hex)
        }

        unsafe fn exec_playback_cmd(
            &mut self,
            command_id: u32,
            params: Option<PlistValue>,
        ) -> Result<PlistValue, String> {
            self.exec_subsystem_cmd(2, command_id, params)
        }

        /// Queries `AMPLibraryAgent` via `MediaAppExecFetchRequestAsync` (`DBFetchKind::eFindLibraryItems = 0x6d`)
        /// to resolve an uploaded/cloud `cloudUniversalLibraryID` (`i.*`) into its local canonical `libraryItemID`
        /// (`DBID:0x...-PID:0x...-PPID:0x...-PIPID:0x...-IKIND:eSong|eMusicVideo`).
        /// Always releases and closes the server-side fetch request via RAII guards, even on early error returns.
        unsafe fn resolve_cloud_library_item_id(
            &mut self,
            cloud_id: &str,
            kind: Option<&str>,
        ) -> Result<String, LibraryResolveError> {
            self.resolve_cloud_library_item_id_with_timeout(cloud_id, kind, 12_000)
        }

        unsafe fn resolve_cloud_library_item_id_with_timeout(
            &mut self,
            cloud_id: &str,
            kind: Option<&str>,
            timeout_ms: u64,
        ) -> Result<String, LibraryResolveError> {
            let cid = cloud_id.trim();
            if cid.is_empty() {
                return Err(LibraryResolveError::NotSynced(
                    CLOUD_TRACK_UNSYNCED_ERROR.to_string(),
                ));
            }
            if cid.starts_with("DBID:0x") && cid.contains("-PID:0x") {
                return Ok(cid.to_string());
            }
            if let Some(cached) = self.cloud_lib_id_cache.get(cid) {
                return Ok(cached.clone());
            }
            let Some(dbid) = self.library_dbid.filter(|&d| d != 0) else {
                crate::logger::warn(
                    "AMAgent",
                    &format!("resolve_cloud_library_item_id({cid}): 缺少 library_dbid"),
                );
                return Err(LibraryResolveError::NotSynced(
                    CLOUD_TRACK_UNSYNCED_ERROR.to_string(),
                ));
            };

            let fid = self.next_fid.max(1);
            self.next_fid = fid.wrapping_add(1).max(1);
            let seqid = self.next_seqid.max(1);
            self.next_seqid = seqid.wrapping_add(1).max(1);

            let req = build_find_library_items_request_plist(dbid, fid, seqid, cid, kind);
            let hex_req = encode_bplist_hex(&req);
            let h_req = rust_to_hstring(&hex_req).map_err(LibraryResolveError::Transport)?;
            let mut op: *mut c_void = null_mut();
            let hr = ((*(*self.lib).lp_vtbl).media_app_exec_fetch_request_async)(
                self.lib,
                h_req,
                &mut op,
            );
            let _ = WindowsDeleteString(h_req);
            if hr < 0 || op.is_null() {
                return Err(LibraryResolveError::Transport(format!(
                    "执行资料库曲目查询 (eFindLibraryItems) 失败: HRESULT=0x{:08X}",
                    hr as u32
                )));
            }

            // Construct RAII cleanup guard IMMEDIATELY after `media_app_exec_fetch_request_async`
            // succeeds so server-side fetch state is always released/closed even if awaiting or
            // decoding the response fails.
            let mut fetch_cleanup = FetchRequestCleanupGuard {
                lib: self.lib,
                dbid,
                fid,
            };

            let out_hex = await_async_hstring(op, timeout_ms.max(250))
                .map_err(LibraryResolveError::Transport)?;
            let resp = decode_bplist_hex(&out_hex).map_err(LibraryResolveError::Transport)?;
            if let Some(echoed_fid) = resp
                .get("fid")
                .and_then(PlistValue::as_u64)
                .filter(|&f| f != 0)
            {
                fetch_cleanup.fid = echoed_fid;
            }

            let err_code = resp.get("err").and_then(PlistValue::as_i64).unwrap_or(0);
            if err_code != 0 {
                crate::logger::warn(
                    "AMAgent",
                    &format!("eFindLibraryItems({cid}) 返回 err={err_code}"),
                );
                return Err(LibraryResolveError::NotSynced(
                    CLOUD_TRACK_UNSYNCED_ERROR.to_string(),
                ));
            }

            let resp_dict = resp.get("responseDict").ok_or_else(|| {
                crate::logger::warn(
                    "AMAgent",
                    &format!("eFindLibraryItems({cid}) 响应缺少 responseDict"),
                );
                LibraryResolveError::NotSynced(CLOUD_TRACK_UNSYNCED_ERROR.to_string())
            })?;
            let resp_dbid = resp_dict
                .get("dbID")
                .and_then(plist_u64_bits)
                .filter(|&d| d != 0)
                .unwrap_or(dbid);
            let sections = resp_dict
                .get("sectionArray")
                .and_then(PlistValue::as_array)
                .ok_or_else(|| {
                    crate::logger::warn(
                        "AMAgent",
                        &format!("eFindLibraryItems({cid}) 响应缺少 sectionArray"),
                    );
                    LibraryResolveError::NotSynced(CLOUD_TRACK_UNSYNCED_ERROR.to_string())
                })?;

            let mut resolved_lib_id: Option<String> = None;
            for sec in sections {
                // Apple's AMPLibraryAgent literally spells this key `"sectioKind"` (missing `'n'`).
                // Check both spellings defensively in case a future Apple Music build fixes the typo.
                let sec_kind = sec
                    .get("sectioKind")
                    .or_else(|| sec.get("sectionKind"))
                    .and_then(PlistValue::as_i64)
                    .unwrap_or(0);
                if sec_kind != 1 {
                    continue;
                }
                let item_count = sec
                    .get("itemCount")
                    .and_then(PlistValue::as_u64)
                    .unwrap_or(0) as usize;
                if item_count == 0 {
                    break;
                }
                // Small fetch responses (`useSMB == false`) embed results inline in `resultsArray`;
                // larger responses (`useSMB == true`) stream 40-byte `DBItemIdentifier` records via Win32 shared memory.
                if let Some(results_arr) = sec.get("resultsArray").and_then(PlistValue::as_array) {
                    let records = parse_fetch_results_array_identifiers(results_arr, resp_dbid);
                    resolved_lib_id = records.into_iter().find_map(|r| r.to_library_item_id());
                    break;
                }
                let Some(buf_name) = sec
                    .get("bufferName")
                    .and_then(PlistValue::as_str)
                    .filter(|s| !s.is_empty())
                else {
                    break;
                };
                let buf_size = sec
                    .get("bufferSize")
                    .and_then(PlistValue::as_u64)
                    .unwrap_or(0) as usize;
                if let Err(bounds_err) =
                    validate_db_item_identifiers_shm_bounds(item_count, buf_size)
                {
                    crate::logger::warn(
                        "AMAgent",
                        &format!("eFindLibraryItems({cid}) 共享内存边界校验失败: {bounds_err}"),
                    );
                    break;
                }
                let mapped = MappedSharedMemoryGuard::open_read(buf_name, buf_size).map_err(
                    |e| {
                        crate::logger::warn(
                            "AMAgent",
                            &format!("eFindLibraryItems({cid}) 映射共享内存失败: {e}"),
                        );
                        LibraryResolveError::NotSynced(CLOUD_TRACK_UNSYNCED_ERROR.to_string())
                    },
                )?;
                let records = parse_db_item_identifiers_buffer(mapped.as_bytes(), item_count);
                drop(mapped);
                resolved_lib_id = records.into_iter().find_map(|r| r.to_library_item_id());
                break;
            }

            if let Some(lib_id) = resolved_lib_id {
                self.cloud_lib_id_cache.insert(cid.to_string(), lib_id.clone());
                Ok(lib_id)
            } else {
                crate::logger::warn(
                    "AMAgent",
                    &format!("eFindLibraryItems({cid}) 未在本机资料库缓存中找到匹配曲目"),
                );
                Err(LibraryResolveError::NotSynced(
                    CLOUD_TRACK_UNSYNCED_ERROR.to_string(),
                ))
            }
        }

        /// Resolves a list of `(cloud_id, kind)` pairs deterministically 1-by-1 (backed by
        /// `self.cloud_lib_id_cache`) within a bounded 20s wall-clock budget so a huge library
        /// query can never head-of-line block queued `control()` commands indefinitely.
        unsafe fn resolve_cloud_library_item_ids(
            &mut self,
            items: &[(&str, Option<&str>)],
        ) -> HashMap<String, String> {
            const CLOUD_LIBRARY_BATCH_RESOLVE_BUDGET: Duration = Duration::from_secs(20);
            let deadline = Instant::now() + CLOUD_LIBRARY_BATCH_RESOLVE_BUDGET;
            let mut out = HashMap::new();
            for (idx, &(cloud_id, kind)) in items.iter().enumerate() {
                let cid = cloud_id.trim();
                if cid.is_empty() || out.contains_key(cid) {
                    continue;
                }
                if let Some(cached) = self.cloud_lib_id_cache.get(cid) {
                    out.insert(cid.to_string(), cached.clone());
                    continue;
                }
                let remaining_ms = deadline
                    .saturating_duration_since(Instant::now())
                    .as_millis() as u64;
                if remaining_ms < 250 {
                    crate::logger::warn(
                        "AMAgent",
                        &format!(
                            "批量解析上传曲目达到 {}s 总耗时预算，已解析 {} 首，剩余 {} 首延后以避免阻塞控制指令",
                            CLOUD_LIBRARY_BATCH_RESOLVE_BUDGET.as_secs(),
                            out.len(),
                            items.len().saturating_sub(idx),
                        ),
                    );
                    break;
                }
                let per_item_timeout = remaining_ms.min(12_000);
                match self.resolve_cloud_library_item_id_with_timeout(cid, kind, per_item_timeout) {
                    Ok(lib_id) => {
                        out.insert(cid.to_string(), lib_id);
                    }
                    Err(e) => {
                        crate::logger::warn(
                            "AMAgent",
                            &format!("批量解析上传曲目失败 cloud_id={cid}: {}", e.as_str()),
                        );
                    }
                }
            }
            out
        }

        fn cancel_pending_queue_later(&mut self) {
            self.pending_queue_later = None;
        }

        fn cancel_pending_user_queue_next(&mut self) {
            self.pending_user_queue_next = None;
            self.in_flight_store_queue_wait = None;
        }

        fn cancel_pending_user_queue_next_with_rollback(&mut self) -> usize {
            self.in_flight_store_queue_wait = None;
            let Some(pending) = self.pending_user_queue_next.take() else {
                return 0;
            };
            let expected_epoch = pending.cmd_epoch;
            let undispatched = pending.into_undispatched_tracks();
            self.rollback_undispatched_user_queue_next(&undispatched, expected_epoch)
        }

        fn has_pending_queue_later(&self) -> bool {
            self.pending_queue_later
                .as_ref()
                .is_some_and(|p| !p.runs.is_empty())
        }

        fn has_pending_user_queue_next(&self) -> bool {
            self.pending_user_queue_next
                .as_ref()
                .is_some_and(|p| !p.entries.is_empty())
        }

        fn has_any_pending_queue_work(&self) -> bool {
            self.has_pending_queue_later() || self.has_pending_user_queue_next()
        }

        unsafe fn check_in_flight_store_queue_wait(
            &mut self,
            now: Instant,
        ) -> Option<(Instant, usize)> {
            let (sent_at, prev_up_next_len) = self.in_flight_store_queue_wait?;
            if self.last_up_next_len > prev_up_next_len
                || now.saturating_duration_since(sent_at) >= PENDING_QUEUE_LATER_STORE_STEP_WAIT
            {
                self.in_flight_store_queue_wait = None;
                return None;
            }
            let _ = self.sync_queue_state();
            if self.last_up_next_len > prev_up_next_len
                || Instant::now().saturating_duration_since(sent_at)
                    >= PENDING_QUEUE_LATER_STORE_STEP_WAIT
            {
                self.in_flight_store_queue_wait = None;
                None
            } else {
                Some((sent_at, prev_up_next_len))
            }
        }

        fn insert_track_into_last_queue(
            &mut self,
            track: AgentTrackInput,
            snap_adam_id: Option<&str>,
            snap_cloud_id: Option<&str>,
            snap_req_id: Option<&str>,
            snap_lib_id: Option<&str>,
            snap_title: &str,
            snap_artist: &str,
            current_fallback: Option<AgentTrackInput>,
            live_seed: Option<Vec<AgentTrackInput>>,
        ) {
            if self.last_queue.is_empty() {
                if let Some(seed) = live_seed {
                    self.last_queue = seed;
                    self.last_queue_pos = 0;
                }
            }
            let cur_pos = find_track_pos_in_queue_with_meta_fallback(
                &self.last_queue,
                snap_adam_id,
                snap_cloud_id,
                snap_req_id,
                snap_lib_id,
                snap_title,
                snap_artist,
                &self.cloud_lib_id_cache,
            )
            .or_else(|| {
                (!self.last_queue.is_empty() && self.last_queue_pos < self.last_queue.len())
                    .then_some(self.last_queue_pos)
            });
            let insert_idx = insert_track_after_current_in_queue(
                &mut self.last_queue,
                track,
                cur_pos,
                current_fallback,
            );
            if insert_idx <= self.loaded_queue_prefix_offset {
                self.loaded_queue_prefix_offset = self.loaded_queue_prefix_offset.saturating_add(1);
            }
            if insert_idx <= self.loaded_queue_initial_end_offset.saturating_add(1) {
                self.loaded_queue_initial_end_offset = self
                    .loaded_queue_initial_end_offset
                    .saturating_add(1)
                    .min(self.last_queue.len().saturating_sub(1));
            }
        }

        fn rollback_tracks_from_last_queue(
            &mut self,
            undispatched: &[AgentTrackInput],
            snap_adam_id: Option<&str>,
            snap_cloud_id: Option<&str>,
            snap_req_id: Option<&str>,
            snap_lib_id: Option<&str>,
            snap_title: &str,
            snap_artist: &str,
        ) -> usize {
            if self.last_queue.is_empty() || undispatched.is_empty() {
                return 0;
            }
            let cur_pos = find_track_pos_in_queue_with_meta_fallback(
                &self.last_queue,
                snap_adam_id,
                snap_cloud_id,
                snap_req_id,
                snap_lib_id,
                snap_title,
                snap_artist,
                &self.cloud_lib_id_cache,
            )
            .or_else(|| {
                (!self.last_queue.is_empty() && self.last_queue_pos < self.last_queue.len())
                    .then_some(self.last_queue_pos)
            });
            let mut last_pos = self.last_queue_pos;
            let mut prefix_off = self.loaded_queue_prefix_offset;
            let mut end_off = self.loaded_queue_initial_end_offset;
            let removed = rollback_undispatched_queue_next_entries_with_indices(
                &mut self.last_queue,
                cur_pos,
                undispatched,
                |removed_idx| {
                    if removed_idx < last_pos {
                        last_pos = last_pos.saturating_sub(1);
                    }
                    if removed_idx < prefix_off {
                        prefix_off = prefix_off.saturating_sub(1);
                    }
                    if removed_idx <= end_off {
                        end_off = end_off.saturating_sub(1);
                    }
                },
            );
            if removed > 0 {
                let max_idx = self.last_queue.len().saturating_sub(1);
                self.last_queue_pos = last_pos.min(max_idx);
                self.loaded_queue_prefix_offset = prefix_off.min(max_idx);
                self.loaded_queue_initial_end_offset = end_off.min(max_idx);
            }
            removed
        }

        fn rollback_undispatched_user_queue_next(
            &mut self,
            undispatched: &[AgentTrackInput],
            expected_cmd_epoch: u64,
        ) -> usize {
            if undispatched.is_empty() {
                return 0;
            }
            let snap_ctx = SHARED.write().ok().map(|mut snap| {
                if snap.cmd_epoch != expected_cmd_epoch {
                    return (
                        false,
                        0usize,
                        None,
                        None,
                        None,
                        None,
                        String::new(),
                        String::new(),
                    );
                }
                let desc_ids =
                    extract_track_identities_from_desc(snap.current_descriptor.as_ref());
                let s_aid = snap.adam_id.clone().or(desc_ids.primary_id);
                let s_cid = desc_ids.cloud_universal_id;
                let s_rid = snap.requested_track_id.clone();
                let s_lid = desc_ids
                    .library_item_id
                    .or_else(|| snap.requested_library_item_id.clone());
                let s_title = snap.title.clone();
                let s_artist = snap.artist.clone();
                let removed_shared = rollback_queue_next_from_shared_snapshot(
                    &mut snap,
                    expected_cmd_epoch,
                    undispatched,
                    &self.cloud_lib_id_cache,
                );
                (
                    true,
                    removed_shared,
                    s_aid,
                    s_cid,
                    s_rid,
                    s_lid,
                    s_title,
                    s_artist,
                )
            });
            let Some((same_epoch, removed_shared, s_aid, s_cid, s_rid, s_lid, s_title, s_artist)) =
                snap_ctx
            else {
                return 0;
            };
            if !same_epoch {
                return 0;
            }
            let removed_local = self.rollback_tracks_from_last_queue(
                undispatched,
                s_aid.as_deref(),
                s_cid.as_deref(),
                s_rid.as_deref(),
                s_lid.as_deref(),
                &s_title,
                &s_artist,
            );
            if removed_shared > 0 {
                bump_state_seq();
                crate::audio_viz::wake_registered_ui_window();
            }
            removed_shared.max(removed_local)
        }

        unsafe fn dispatch_user_queue_next(
            &mut self,
            track: &AgentTrackInput,
        ) -> Result<(&'static str, i64), String> {
            match build_queue_next_segment(track) {
                PlannedPlaybackSegment::Store { .. } => {
                    let params = build_queue_next_plist(track, None)?;
                    let resp =
                        self.exec_playback_cmd(self.cmds.start_or_queue_playback, Some(params))?;
                    let err_code = resp.get("err").and_then(PlistValue::as_i64).unwrap_or(0);
                    if err_code != 0 {
                        crate::logger::warn(
                            "AMAgent",
                            &format!(
                                "queueNext (storeParams, id={}, title='{}') 返回 err={err_code}",
                                track.effective_adam_id(),
                                track.name
                            ),
                        );
                        return Err(format!(
                            "AMPLibraryAgent queueNext (storeParams) 返回错误码 err={err_code}"
                        ));
                    }
                    Ok(("storeParams", err_code))
                }
                PlannedPlaybackSegment::Library { .. } => {
                    let cid = track.id.trim();
                    let resolved_map =
                        self.resolve_cloud_library_item_ids(&[(cid, track.kind.as_deref())]);
                    let Some(lib_id) = resolved_map.get(cid).cloned() else {
                        crate::logger::warn(
                            "AMAgent",
                            &format!(
                                "queueNext 解析上传曲目失败 id={} title='{}'",
                                track.id, track.name
                            ),
                        );
                        return Err(CLOUD_TRACK_UNSYNCED_ERROR.to_string());
                    };
                    cache_library_item_meta(track, &lib_id);
                    let params = build_queue_next_plist(track, Some(&lib_id))?;
                    let resp =
                        self.exec_playback_cmd(self.cmds.start_or_queue_playback, Some(params))?;
                    let err_code = resp.get("err").and_then(PlistValue::as_i64).unwrap_or(0);
                    if err_code != 0 {
                        crate::logger::warn(
                            "AMAgent",
                            &format!(
                                "queueNext (libraryParams, id={}, lib_id={lib_id}, title='{}') 返回 err={err_code}",
                                track.id, track.name
                            ),
                        );
                        return Err(format!(
                            "AMPLibraryAgent queueNext (libraryParams) 返回错误码 err={err_code}"
                        ));
                    }
                    Ok(("libraryParams", err_code))
                }
            }
        }

        unsafe fn dispatch_queue_later_segment(
            &mut self,
            seg: &PlannedPlaybackSegment,
            queue_action: &str,
        ) -> Option<(&'static str, usize, i64)> {
            match seg {
                PlannedPlaybackSegment::Store { tracks, .. } => {
                    if tracks.is_empty() {
                        return None;
                    }
                    let params = build_store_queue_params(tracks, queue_action);
                    match self.exec_playback_cmd(self.cmds.start_or_queue_playback, Some(params)) {
                        Ok(q_resp) => {
                            let q_err = q_resp
                                .get("err")
                                .and_then(PlistValue::as_i64)
                                .unwrap_or(0);
                            if q_err != 0 {
                                crate::logger::warn(
                                    "AMAgent",
                                    &format!(
                                        "{queue_action} (storeParams, len={}) 返回 err={q_err}",
                                        tracks.len()
                                    ),
                                );
                            }
                            Some(("storeParams", tracks.len(), q_err))
                        }
                        Err(e) => {
                            crate::logger::warn(
                                "AMAgent",
                                &format!(
                                    "{queue_action} (storeParams, len={}) 失败: {e}",
                                    tracks.len()
                                ),
                            );
                            None
                        }
                    }
                }
                PlannedPlaybackSegment::Library { tracks } => {
                    if tracks.is_empty() {
                        return None;
                    }
                    let lookup_items: Vec<(&str, Option<&str>)> = tracks
                        .iter()
                        .map(|t| (t.id.trim(), t.kind.as_deref()))
                        .collect();
                    let resolved_map = self.resolve_cloud_library_item_ids(&lookup_items);
                    let mut lib_descs = Vec::with_capacity(tracks.len());
                    let mut queued_lib_ids = Vec::with_capacity(tracks.len());
                    for t in tracks {
                        if let Some(lib_id) = resolved_map.get(t.id.trim()) {
                            cache_library_item_meta(t, lib_id);
                            queued_lib_ids.push(lib_id.clone());
                            lib_descs.push(build_library_item_descriptor(
                                lib_id,
                                t.kind.as_deref(),
                            ));
                        } else {
                            crate::logger::warn(
                                "AMAgent",
                                &format!(
                                    "跳过 {queue_action} 中未同步到本机的上传曲目 id={} title='{}'",
                                    t.id, t.name
                                ),
                            );
                        }
                    }
                    if lib_descs.is_empty() {
                        return None;
                    }
                    let queued_len = lib_descs.len();
                    let params = build_library_playback_params(lib_descs, queue_action);
                    match self.exec_playback_cmd(self.cmds.start_or_queue_playback, Some(params)) {
                        Ok(q_resp) => {
                            let q_err = q_resp
                                .get("err")
                                .and_then(PlistValue::as_i64)
                                .unwrap_or(0);
                            if q_err != 0 {
                                crate::logger::warn(
                                    "AMAgent",
                                    &format!(
                                        "{queue_action} (libraryParams, action={queue_action}, len={queued_len}, ids={:?}) 返回 err={q_err}",
                                        queued_lib_ids
                                    ),
                                );
                            }
                            Some(("libraryParams", queued_len, q_err))
                        }
                        Err(e) => {
                            crate::logger::warn(
                                "AMAgent",
                                &format!(
                                    "{queue_action} (libraryParams, len={queued_len}) 失败: {e}"
                                ),
                            );
                            None
                        }
                    }
                }
            }
        }

        /// Flushes deferred mixed-queue `queueLater`/`queueNext` segments strictly AFTER the primary `play`
        /// track for `cmd_epoch` has settled inside `AMPLibraryAgent` (preventing synchronous
        /// `libraryParams` queuing from cancelling or preempting `AMPLibraryAgent`'s single
        /// in-flight `mPreflightHandler` slot for async `storeParams` `play`).
        unsafe fn try_flush_pending_queue_later(&mut self) -> Vec<(&'static str, usize, i64)> {
            let mut dispatched = Vec::new();
            loop {
                let Some(ref pending) = self.pending_queue_later else {
                    break;
                };
                let queue_action = pending.queue_action;
                let action = SHARED
                    .read()
                    .ok()
                    .map(|snap| {
                        pending.evaluate(&snap, Some(self.last_up_next_len), Instant::now())
                    })
                    .unwrap_or(PendingQueueLaterAction::Discard);
                match action {
                    PendingQueueLaterAction::Discard => {
                        self.pending_queue_later = None;
                        break;
                    }
                    PendingQueueLaterAction::Wait => {
                        break;
                    }
                    PendingQueueLaterAction::DispatchNext => {
                        let Some(seg) = self
                            .pending_queue_later
                            .as_mut()
                            .and_then(|p| p.runs.pop_front())
                        else {
                            self.pending_queue_later = None;
                            break;
                        };
                        if let Some(p) = self.pending_queue_later.as_mut() {
                            p.awaiting_store_run_since = None;
                        }
                        let is_store = matches!(seg, PlannedPlaybackSegment::Store { .. });
                        let has_more = self
                            .pending_queue_later
                            .as_ref()
                            .is_some_and(|p| !p.runs.is_empty());
                        let has_user_next = self.has_pending_user_queue_next();
                        if is_store && (has_more || has_user_next) {
                            // Refresh authoritative `self.last_up_next_len` BEFORE sending an async
                            // `storeParams` run followed by more segments or user `queueNext` items,
                            // so neither a preceding synchronous `libraryParams` run nor a stale
                            // count can prematurely fire or stall `awaiting_store_run_since`.
                            let _ = self.sync_queue_state();
                        }
                        let pre_store_up_next_len = self.last_up_next_len;
                        let dispatch_res = self.dispatch_queue_later_segment(&seg, queue_action);
                        let store_dispatched_ok =
                            dispatch_res.is_some_and(|(_, _, err)| err == 0);
                        if let Some(res) = dispatch_res {
                            if res.0 == "libraryParams" && res.2 == 0 {
                                self.last_up_next_len =
                                    self.last_up_next_len.saturating_add(res.1);
                            }
                            dispatched.push(res);
                        }
                        if !has_more {
                            self.pending_queue_later = None;
                            if is_store && store_dispatched_ok {
                                let wait_mark = Some((Instant::now(), pre_store_up_next_len));
                                self.in_flight_store_queue_wait = wait_mark;
                                if let Some(u) = self.pending_user_queue_next.as_mut() {
                                    u.awaiting_store_run_since = wait_mark;
                                }
                            }
                            break;
                        }
                        if is_store && store_dispatched_ok {
                            if let Some(p) = self.pending_queue_later.as_mut() {
                                p.awaiting_store_run_since =
                                    Some((Instant::now(), pre_store_up_next_len));
                            }
                            break;
                        }
                    }
                }
            }
            dispatched
        }

        /// Flushes user-initiated `"queueNext"` tracks strictly AFTER primary play settles AND
        /// `self.pending_queue_later` has finished draining. Dispatches oldest-first (`pop_front`)
        /// so Apple Music's prepend-at-`upNext[0]` behavior leaves the newest click at `upNext[0]`.
        unsafe fn try_flush_pending_user_queue_next(&mut self) -> Vec<(&'static str, i64)> {
            let mut dispatched = Vec::new();
            loop {
                let has_pending_later = self.has_pending_queue_later();
                let Some(ref pending) = self.pending_user_queue_next else {
                    break;
                };
                let action = SHARED
                    .read()
                    .ok()
                    .map(|snap| {
                        pending.evaluate(
                            &snap,
                            has_pending_later,
                            Some(self.last_up_next_len),
                            Instant::now(),
                        )
                    })
                    .unwrap_or(PendingUserQueueNextAction::Discard);
                match action {
                    PendingUserQueueNextAction::Discard => {
                        if let Some(pending) = self.pending_user_queue_next.take() {
                            self.in_flight_store_queue_wait = None;
                            let expected_epoch = pending.cmd_epoch;
                            let undispatched = pending.into_undispatched_tracks();
                            self.rollback_undispatched_user_queue_next(
                                &undispatched,
                                expected_epoch,
                            );
                        }
                        break;
                    }
                    PendingUserQueueNextAction::Wait => {
                        break;
                    }
                    PendingUserQueueNextAction::DispatchNext => {
                        let Some(entry) = self
                            .pending_user_queue_next
                            .as_mut()
                            .and_then(|p| p.entries.pop_front())
                        else {
                            self.pending_user_queue_next = None;
                            break;
                        };
                        if let Some(p) = self.pending_user_queue_next.as_mut() {
                            p.awaiting_store_run_since = None;
                        }
                        self.in_flight_store_queue_wait = None;
                        let is_store = track_uses_store_catalog_id(&entry.track);
                        let has_more = self
                            .pending_user_queue_next
                            .as_ref()
                            .is_some_and(|p| !p.entries.is_empty());
                        if is_store {
                            let _ = self.sync_queue_state();
                        }
                        let pre_store_up_next_len = self.last_up_next_len;
                        match self.dispatch_user_queue_next(&entry.track) {
                            Ok((mode, err_code)) => {
                                if err_code != 0 {
                                    self.rollback_undispatched_user_queue_next(
                                        std::slice::from_ref(&entry.track),
                                        entry.cmd_epoch,
                                    );
                                } else if mode == "libraryParams" {
                                    self.last_up_next_len =
                                        self.last_up_next_len.saturating_add(1);
                                }
                                dispatched.push((mode, err_code));
                                if !has_more {
                                    self.pending_user_queue_next = None;
                                    if is_store && err_code == 0 {
                                        self.in_flight_store_queue_wait =
                                            Some((Instant::now(), pre_store_up_next_len));
                                    }
                                    break;
                                }
                                if is_store && err_code == 0 {
                                    let wait_mark = Some((Instant::now(), pre_store_up_next_len));
                                    self.in_flight_store_queue_wait = wait_mark;
                                    if let Some(p) = self.pending_user_queue_next.as_mut() {
                                        p.awaiting_store_run_since = wait_mark;
                                    }
                                    break;
                                }
                            }
                            Err(e) => {
                                crate::logger::warn(
                                    "AMAgent",
                                    &format!(
                                        "延迟 queueNext 派发失败 id={} title='{}': {e}",
                                        entry.track.id, entry.track.name
                                    ),
                                );
                                self.rollback_undispatched_user_queue_next(
                                    std::slice::from_ref(&entry.track),
                                    entry.cmd_epoch,
                                );
                                if !has_more {
                                    self.pending_user_queue_next = None;
                                    break;
                                }
                            }
                        }
                    }
                }
            }
            dispatched
        }

        unsafe fn try_flush_all_pending_queues(&mut self) {
            let _ = self.try_flush_pending_queue_later();
            let _ = self.try_flush_pending_user_queue_next();
        }

        /// Unified playback & mixed-queue dispatcher shared by `PlayTracks`,
        /// `reload_active_stream_at_position`, `resume_queue_on_fresh_session`, and
        /// seamless `SkipPrevious` on `libraryParams`-started sessions.
        ///
        /// Sends ONLY the primary `plan.initial` segment synchronously and arms
        /// `self.pending_queue_later` for `cmd_epoch` so trailing mixed-queue `queueLater`
        /// runs flush strictly after the primary track settles inside `AMPLibraryAgent`.
        unsafe fn start_or_queue_tracks_window(
            &mut self,
            windowed: &[AgentTrackInput],
            rel_selected: usize,
            start_action: &str,
            cmd_epoch: u64,
            on_resolved_library_id: impl FnOnce(&str),
        ) -> Result<WindowStartResult, LibraryResolveError> {
            // Cancel any deferred `queueLater` or user `queueNext` armed by an earlier play epoch before starting anew.
            self.cancel_pending_queue_later();
            self.cancel_pending_user_queue_next();

            let Some(plan) = plan_window_playback(windowed, rel_selected) else {
                return Err(LibraryResolveError::NotSynced("无可播放曲目".to_string()));
            };

            let (resp, chosen_library_item_id) = match &plan.initial {
                PlannedPlaybackSegment::Store {
                    tracks,
                    selected_index,
                } => {
                    let items_plist: Vec<PlistValue> =
                        tracks.iter().map(build_store_item_plist).collect();
                    let params = PlistValue::dict([
                        (
                            "storeParams",
                            PlistValue::dict([
                                ("items", PlistValue::Array(items_plist)),
                                (
                                    "selectedTrackIndex",
                                    PlistValue::Int(*selected_index as i64),
                                ),
                            ]),
                        ),
                        ("action", PlistValue::String(start_action.to_string())),
                    ]);
                    self.grace_until = Instant::now() + Duration::from_secs(6);
                    let resp = self
                        .exec_playback_cmd(self.cmds.start_or_queue_playback, Some(params))
                        .map_err(LibraryResolveError::Transport)?;
                    (resp, None)
                }
                PlannedPlaybackSegment::Library { tracks } => {
                    let chosen = tracks.first().ok_or_else(|| {
                        LibraryResolveError::NotSynced("无可播放曲目".to_string())
                    })?;
                    let lib_id = self.resolve_cloud_library_item_id(
                        chosen.id.trim(),
                        chosen.kind.as_deref(),
                    )?;
                    cache_library_item_meta(chosen, &lib_id);
                    on_resolved_library_id(&lib_id);

                    // `StartLibraryPlayback` strictly requires `items.len() == 1` when `action == "play"`,
                    // and reads `"action"`, `"items"`, `"shuffle"`, `"queueAfterID"` from INSIDE `"libraryParams"`.
                    let desc = build_library_item_descriptor(&lib_id, chosen.kind.as_deref());
                    let params = build_library_playback_params(vec![desc], "play");
                    self.grace_until = Instant::now() + Duration::from_secs(6);
                    let resp = self
                        .exec_playback_cmd(self.cmds.start_or_queue_playback, Some(params))
                        .map_err(LibraryResolveError::Transport)?;
                    let play_err = resp.get("err").and_then(PlistValue::as_i64).unwrap_or(0);
                    if play_err != 0 {
                        crate::logger::warn(
                            "AMAgent",
                            &format!(
                                "StartOrQueuePlayback (libraryParams, action=play, id={}, lib_id={lib_id}) 返回 err={play_err}",
                                chosen.id
                            ),
                        );
                    } else if start_action == "pause" {
                        let _ = self.exec_playback_cmd(self.cmds.pause, None);
                    }
                    (resp, Some(lib_id))
                }
            };

            self.last_queue = windowed.to_vec();
            self.last_queue_pos = rel_selected.min(windowed.len().saturating_sub(1));
            self.started_via_library_params = plan.started_via_library_params;
            self.loaded_queue_prefix_offset = plan.loaded_prefix_offset;
            self.loaded_queue_initial_end_offset = plan.loaded_initial_end_offset;

            let initial_err = resp.get("err").and_then(PlistValue::as_i64).unwrap_or(0);
            if initial_err == 0 && !plan.queue_later.is_empty() {
                self.pending_queue_later = PendingQueueLater::new(
                    cmd_epoch,
                    plan.queue_later,
                    plan.started_via_library_params,
                    Instant::now(),
                );
            }

            Ok(WindowStartResult {
                response: resp,
                chosen_library_item_id,
                used_library_params: plan.started_via_library_params,
            })
        }

        unsafe fn sync_prefs_from_agent(&mut self) -> Result<AudioPrefs, String> {
            let names = [
                "losslessEnabled",
                "streamingAudioQuality",
                "downloadAudioQuality",
                "dolbyAtmosSetting",
                "downloadMultichannelAudio",
                "soundCheckEnabled",
                "crossfadeSongsEnabled",
                "crossfadeSongsSeconds",
            ]
            .into_iter()
            .map(|s| PlistValue::String(s.to_string()))
            .collect();

            let resp = self.exec_playback_cmd(
                self.cmds.get_prefs,
                Some(PlistValue::dict([("[prefNames]", PlistValue::Array(names))])),
            )?;

            let err_code = resp.get("err").and_then(PlistValue::as_i64).unwrap_or(0);
            if err_code != 0 {
                return Err(format!("读取 AMPLibraryAgent 音质配置失败 (err={err_code})"));
            }

            let cur = SHARED.read().map(|s| s.prefs.clone()).unwrap_or_default();
            let next = if let Some(pdict) = resp.get("responseDict").and_then(|d| d.get("prefsDict"))
            {
                AudioPrefs {
                    lossless_enabled: plist_bool_or(pdict, "losslessEnabled", cur.lossless_enabled),
                    streaming_audio_quality: plist_i64_or(
                        pdict,
                        "streamingAudioQuality",
                        cur.streaming_audio_quality,
                    ),
                    download_audio_quality: plist_i64_or(
                        pdict,
                        "downloadAudioQuality",
                        cur.download_audio_quality,
                    ),
                    dolby_atmos_setting: plist_i64_or(
                        pdict,
                        "dolbyAtmosSetting",
                        cur.dolby_atmos_setting,
                    ),
                    download_multichannel_audio: plist_bool_or(
                        pdict,
                        "downloadMultichannelAudio",
                        cur.download_multichannel_audio,
                    ),
                    sound_check_enabled: plist_bool_or(
                        pdict,
                        "soundCheckEnabled",
                        cur.sound_check_enabled,
                    ),
                    crossfade_songs_enabled: plist_bool_or(
                        pdict,
                        "crossfadeSongsEnabled",
                        cur.crossfade_songs_enabled,
                    ),
                    crossfade_songs_seconds: plist_i64_or(
                        pdict,
                        "crossfadeSongsSeconds",
                        cur.crossfade_songs_seconds,
                    ),
                    library_location_url: cur.library_location_url,
                }
                .sanitized()
            } else {
                cur
            };

            if let Ok(mut snap) = SHARED.write() {
                snap.prefs = next.clone();
                snap.recompute_current_stream_specs();
            }

            Ok(next)
        }

        unsafe fn wait_until_player_seekable(&mut self, max_wait_ms: u64) {
            let start = Instant::now();
            let mut resolved_since: Option<Instant> = None;
            let mut step = 0u32;
            while start.elapsed() < Duration::from_millis(max_wait_ms) {
                if SHARED.read().map(|s| s.can_be_positioned).unwrap_or(false) {
                    std::thread::sleep(Duration::from_millis(90));
                    return;
                }
                if step % 3 == 2 {
                    if let Ok(resp) = self.exec_playback_cmd(self.cmds.get_play_queue_state, None) {
                        let dur = resp
                            .get("responseDict")
                            .and_then(|d| d.get("Sections"))
                            .and_then(PlistValue::as_array)
                            .and_then(|secs| {
                                secs.iter().find(|s| {
                                    s.get("kind").and_then(PlistValue::as_str) == Some("current")
                                })
                            })
                            .and_then(|s| s.get("items"))
                            .and_then(PlistValue::as_array)
                            .and_then(|items| items.first())
                            .and_then(|it| it.get("duration"))
                            .and_then(PlistValue::as_f64)
                            .unwrap_or(0.0);
                        if dur > 0.0 {
                            let t0 = *resolved_since.get_or_insert_with(Instant::now);
                            if t0.elapsed() >= Duration::from_millis(520) {
                                return;
                            }
                        }
                    }
                }
                step += 1;
                std::thread::sleep(Duration::from_millis(80));
            }
        }

        unsafe fn reload_active_stream_at_position(&mut self) {
            let reload_ctx = SHARED.read().ok().and_then(|snap| {
                if !snap.active {
                    return None;
                }
                let aid = snap.adam_id.clone()?;
                if aid.is_empty() {
                    return None;
                }
                Some((
                    aid,
                    snap.requested_track_id.clone(),
                    snap.requested_library_item_id.clone(),
                    snap.current_position_sec(),
                    snap.status == "Playing",
                    snap.volume,
                    snap.title.clone(),
                    snap.artist.clone(),
                    snap.album.clone(),
                    snap.duration_sec,
                    snap.artwork_url.clone(),
                ))
            });

            let Some((
                aid,
                req_id,
                req_lib_id,
                resume_sec,
                was_playing,
                cur_vol,
                title,
                artist,
                album,
                dur,
                art,
            )) = reload_ctx
            else {
                return;
            };

            let (queue_tracks, selected_idx) = if let Some(pos) = find_track_pos_in_queue(
                &self.last_queue,
                Some(aid.as_str()),
                req_id.as_deref(),
                req_id.as_deref(),
                req_lib_id.as_deref(),
                &self.cloud_lib_id_cache,
            ) {
                (self.last_queue.clone(), pos)
            } else {
                let is_numeric = crate::am_api::is_apple_catalog_numeric_id(&aid);
                let fallback_track = AgentTrackInput {
                    id: req_id.unwrap_or_else(|| aid.clone()),
                    catalog_id: is_numeric.then_some(aid),
                    kind: Some("song".to_string()),
                    name: title,
                    artist_name: artist,
                    album_name: album,
                    duration_sec: dur,
                    artwork_url: art,
                    audio_traits: Vec::new(),
                };
                (vec![fallback_track], 0)
            };

            let action_str = if was_playing { "play" } else { "pause" };
            let target_sec = resume_sec.max(0.0);
            let reload_cmd_ep = PLAY_CMD_EPOCH.fetch_add(1, Ordering::AcqRel) + 1;
            if let Ok(mut snap) = SHARED.write() {
                snap.transition_from_pqi = snap.pqi_id;
                snap.pending_play_tracks = true;
                snap.cmd_epoch = reload_cmd_ep;
                snap.resolved_epoch = 0;
                snap.settled_play_epoch = 0;
                snap.can_be_positioned = false;
                snap.pending_reload_seek = (target_sec > 0.4).then_some(target_sec);
            }

            // Mute during stream re-negotiation with an unconditional RAII volume-restore guard so
            // COM errors or early returns can NEVER leave `AMPLibraryAgent` muted at `0.0`!
            struct ReloadVolumeRestoreGuard<'a> {
                sess: &'a mut AgentSession,
                restore_vol: f64,
                restored: bool,
            }
            impl<'a> ReloadVolumeRestoreGuard<'a> {
                unsafe fn restore_now(&mut self) {
                    if !self.restored {
                        self.restored = true;
                        let v = self.restore_vol.clamp(0.0, 1.0);
                        if self
                            .sess
                            .exec_playback_cmd(
                                self.sess.cmds.set_volume,
                                Some(PlistValue::dict([("volume", PlistValue::Real(v))])),
                            )
                            .is_err()
                        {
                            std::thread::sleep(Duration::from_millis(40));
                            let _ = self.sess.exec_playback_cmd(
                                self.sess.cmds.set_volume,
                                Some(PlistValue::dict([("volume", PlistValue::Real(v))])),
                            );
                        }
                    }
                }
            }
            impl<'a> Drop for ReloadVolumeRestoreGuard<'a> {
                fn drop(&mut self) {
                    unsafe {
                        self.restore_now();
                    }
                    if let Ok(mut snap) = SHARED.write() {
                        snap.pending_reload_seek = None;
                    }
                }
            }

            let _ = self.exec_playback_cmd(
                self.cmds.set_volume,
                Some(PlistValue::dict([("volume", PlistValue::Real(0.0))])),
            );
            let mut vol_guard = ReloadVolumeRestoreGuard {
                sess: self,
                restore_vol: cur_vol,
                restored: false,
            };

            vol_guard.sess.grace_until = Instant::now() + Duration::from_secs(6);
            if let Ok(started) = vol_guard.sess.start_or_queue_tracks_window(
                &queue_tracks,
                selected_idx,
                action_str,
                reload_cmd_ep,
                |_| {},
            ) {
                if started
                    .response
                    .get("err")
                    .and_then(PlistValue::as_i64)
                    .unwrap_or(0)
                    == 0
                {
                    if target_sec > 0.4 {
                        vol_guard.sess.wait_until_player_seekable(2_800);
                        let _ = vol_guard.sess.exec_playback_cmd(
                            vol_guard.sess.cmds.set_position,
                            Some(PlistValue::dict([(
                                "currentTime",
                                PlistValue::Real(target_sec),
                            )])),
                        );
                    }
                    vol_guard.restore_now();
                    if let Ok(mut snap) = SHARED.write() {
                        snap.pqi_id = None;
                        snap.pending_reload_seek = None;
                        snap.awaiting_audio_onset = false;
                        snap.onset_playing_confirmed_at = None;
                        snap.scrubber_indeterminate = false;
                        snap.desired_playing = was_playing;
                        snap.play_btn_shows_pause = was_playing;
                        snap.anchor_pos_sec = target_sec;
                        snap.anchor_instant = was_playing.then(Instant::now);
                        snap.status = if was_playing {
                            "Playing".to_string()
                        } else {
                            "Paused".to_string()
                        };
                    }
                }
            }
            drop(vol_guard);
        }

        unsafe fn apply_prefs_to_agent(&mut self, prefs: AudioPrefs) -> Result<AudioPrefs, String> {
            let prev = SHARED.read().map(|s| s.prefs.clone()).unwrap_or_default();
            let clean = prefs.sanitized();
            let stream_tier_changed = prev.lossless_enabled != clean.lossless_enabled
                || prev.streaming_audio_quality != clean.streaming_audio_quality
                || prev.dolby_atmos_setting != clean.dolby_atmos_setting;

            let prefs_dict = PlistValue::dict([
                ("losslessEnabled", PlistValue::Bool(clean.lossless_enabled)),
                (
                    "streamingAudioQuality",
                    PlistValue::Int(clean.streaming_audio_quality),
                ),
                (
                    "downloadAudioQuality",
                    PlistValue::Int(clean.download_audio_quality),
                ),
                (
                    "dolbyAtmosSetting",
                    PlistValue::Int(clean.dolby_atmos_setting),
                ),
                (
                    "downloadMultichannelAudio",
                    PlistValue::Bool(clean.download_multichannel_audio),
                ),
                (
                    "soundCheckEnabled",
                    PlistValue::Bool(clean.sound_check_enabled),
                ),
                (
                    "crossfadeSongsEnabled",
                    PlistValue::Bool(clean.crossfade_songs_enabled),
                ),
                (
                    "crossfadeSongsSeconds",
                    PlistValue::Int(clean.crossfade_songs_seconds),
                ),
            ]);

            let resp = self.exec_playback_cmd(
                self.cmds.set_prefs,
                Some(PlistValue::dict([("prefsDict", prefs_dict)])),
            )?;
            let err_code = resp.get("err").and_then(PlistValue::as_i64).unwrap_or(0);
            if err_code != 0 {
                return Err(format!("写入 AMPLibraryAgent 音质配置失败 (err={err_code})"));
            }

            let synced = self.sync_prefs_from_agent()?;
            if stream_tier_changed {
                self.reload_active_stream_at_position();
            }
            Ok(synced)
        }

        unsafe fn sync_queue_state(&mut self) -> Result<(), String> {
            self.sync_queue_state_inner(false).map(|_| ())
        }

        unsafe fn sync_queue_state_inner(
            &mut self,
            collect_live_tracks: bool,
        ) -> Result<Option<LiveQueueSnapshot>, String> {
            let resp = self.exec_playback_cmd(self.cmds.get_play_queue_state, None)?;
            let err_code = resp.get("err").and_then(PlistValue::as_i64).unwrap_or(0);
            if err_code != 0 {
                crate::logger::warn(
                    "amp_compat",
                    &format!(
                        "GetPlayQueueState ({}) returned err={err_code}",
                        self.cmds.get_play_queue_state
                    ),
                );
                return Ok(None);
            }
            let Some(resp_dict) = resp.get("responseDict") else {
                return Ok(None);
            };
            let Some(sections) = resp_dict.get("Sections").and_then(PlistValue::as_array) else {
                return Ok(None);
            };

            let mut current_item: Option<&PlistValue> = None;
            let mut up_next_items_raw: Vec<&PlistValue> = Vec::new();
            let mut up_next_count: usize = 0;
            for sec in sections {
                let kind = sec.get("kind").and_then(PlistValue::as_str).unwrap_or("");
                let items = sec
                    .get("items")
                    .and_then(PlistValue::as_array)
                    .unwrap_or(&[]);
                if kind == "current" {
                    current_item = items.first();
                } else if matches!(
                    kind,
                    "manual" | "main" | "upNext" | "next" | "queued" | "upcoming"
                ) {
                    up_next_count = up_next_count.saturating_add(items.len());
                    if collect_live_tracks {
                        up_next_items_raw.extend(items.iter());
                    }
                }
            }
            self.last_up_next_len = up_next_count;

            let mut mismatch_to_log: Option<MismatchLogRecord> = None;
            let mut should_wake = false;
            let mut need_onset_reset = false;
            let mut observed_queue_pos: Option<usize> = None;
            let mut live_snapshot: Option<LiveQueueSnapshot> = None;
            {
                let Ok(mut snap) = SHARED.write() else {
                    return Ok(None);
                };

                if let Some(item) = current_item {
                    let pqi_id = item.get("pqiID").and_then(PlistValue::as_u64);
                    let item_desc = item.get("descriptor").cloned();
                    let item_ids = extract_track_identities_from_desc(item_desc.as_ref());
                    let adam_id = item_ids.primary_id.clone();
                    let cloud_id = item_ids.cloud_universal_id.as_deref();
                    let lib_id = item_ids.library_item_id.as_deref();
                    let dur = item.get("duration").and_then(PlistValue::as_f64).unwrap_or(0.0);
                    let line1 = item
                        .get("line1")
                        .and_then(PlistValue::as_str)
                        .unwrap_or_default()
                        .to_string();
                    let line2 = item
                        .get("line2")
                        .and_then(PlistValue::as_str)
                        .unwrap_or_default()
                        .to_string();

                    let is_stale_outgoing = pqi_id.is_some()
                        && snap.transition_from_pqi == pqi_id
                        && snap
                            .track_started_at
                            .is_none_or(|t0| t0.elapsed() < OUTGOING_PQI_GUARD_MAX_AGE)
                        && snap.pending_play_tracks;
                    if is_stale_outgoing {
                        return Ok(None);
                    }

                    let line1_opt = (!line1.is_empty()).then_some(line1.as_str());
                    let line2_artist = (!line2.is_empty()).then(|| {
                        line2
                            .split_once(" — ")
                            .map(|(ar, _)| ar)
                            .unwrap_or(line2.as_str())
                    });
                    let queue_item_is_placeholder = snap.is_unsettled_placeholder_metadata(
                        adam_id.as_deref(),
                        line1_opt,
                        line2_artist,
                    );
                    let settled_adam_id = (!queue_item_is_placeholder)
                        .then_some(adam_id.as_ref())
                        .flatten();

                    if !queue_item_is_placeholder {
                        if let Some(desc) = item_desc {
                            snap.current_descriptor = Some(desc);
                        }
                    }

                    if let Some(rec) = snap.evaluate_settled_play_track_with_identities(
                        adam_id.as_deref(),
                        cloud_id,
                        lib_id,
                        line1_opt,
                        line2_artist,
                        pqi_id,
                        "sync_queue_state",
                    ) {
                        mismatch_to_log = Some(rec);
                        should_wake = true;
                    }
                    snap.clear_skip_expectation_if_track_changed(
                        pqi_id,
                        settled_adam_id.map(String::as_str),
                    );

                    let expected_req_id = snap.requested_track_id.clone();
                    let expected_lib_id = snap.requested_library_item_id.clone();

                    if snap.pending_play_tracks {
                    let mut switched_unaliased = false;
                    if let (Some(ref prev_aid), Some(resolved_aid)) =
                        (&snap.adam_id.clone(), settled_adam_id)
                    {
                        if prev_aid != resolved_aid {
                            let aliased = if !snap.track_cache.contains_key(resolved_aid) {
                                if let Some(meta) = snap.track_cache.get(prev_aid).cloned() {
                                    if should_alias_cached_track_meta_with_identities(
                                        prev_aid,
                                        resolved_aid,
                                        &meta,
                                        line1_opt,
                                        line2_artist,
                                        cloud_id,
                                        lib_id,
                                        expected_req_id.as_deref(),
                                        expected_lib_id.as_deref(),
                                    ) {
                                        snap.track_cache.insert(resolved_aid.clone(), meta);
                                        true
                                    } else {
                                        false
                                    }
                                } else {
                                    false
                                }
                            } else {
                                false
                            };
                            switched_unaliased = !aliased;
                        }
                    }
                    if pqi_id.is_some() {
                        snap.pqi_id = pqi_id;
                    }
                    if let Some(resolved_aid) = settled_adam_id {
                        snap.adam_id = Some(resolved_aid.clone());
                        if switched_unaliased {
                            if let Some(meta) = snap
                                .track_cache
                                .get_cloned_touch(resolved_aid)
                                .or_else(|| {
                                    cloud_id.and_then(|cid| snap.track_cache.get_cloned_touch(cid))
                                })
                                .or_else(|| {
                                    lib_id.and_then(|lid| snap.track_cache.get_cloned_touch(lid))
                                })
                            {
                                if !meta.title.is_empty() {
                                    snap.title = meta.title;
                                }
                                snap.artist = meta.artist;
                                snap.album = meta.album;
                                snap.artwork_url = meta.artwork_url;
                                snap.audio_quality = meta.audio_quality;
                                if meta.duration_sec > 0.0 {
                                    snap.duration_sec = meta.duration_sec;
                                }
                            } else if line1_opt.is_some_and(|t| t != snap.title) {
                                snap.artwork_url = None;
                                snap.audio_quality = None;
                            }
                        }
                    }
                    if dur > 0.0 && snap.duration_sec <= 0.0 {
                        snap.duration_sec = dur;
                    }
                    snap.transition_from_pqi = None;
                    snap.pending_play_tracks = false;
                    snap.resolved_epoch = snap.cmd_epoch.max(1);
                    snap.active = true;
                    snap.recompute_current_stream_specs();
                    AGENT_STATE_SEQ.fetch_add(1, Ordering::Release);
                } else {
                    let recently_started = snap
                        .track_started_at
                        .is_some_and(|t0| t0.elapsed() < Duration::from_secs(6));
                    let pqi_switched =
                        pqi_id.is_some() && snap.pqi_id.is_some() && snap.pqi_id != pqi_id;
                    let aid_switched_without_pqi = !queue_item_is_placeholder
                        && pqi_id.is_none()
                        && settled_adam_id.is_some()
                        && snap.adam_id.as_ref() != settled_adam_id
                        && !recently_started;
                    let track_changed = pqi_switched || aid_switched_without_pqi;

                    let mut aid_switched_unaliased = false;
                    if snap.pqi_id.is_none() && pqi_id.is_some() && recently_started {
                        if let (Some(ref prev_aid), Some(resolved_aid)) =
                            (&snap.adam_id.clone(), settled_adam_id)
                        {
                            if prev_aid != resolved_aid {
                                let aliased = if !snap.track_cache.contains_key(resolved_aid) {
                                    if let Some(meta) = snap.track_cache.get(prev_aid).cloned() {
                                        if should_alias_cached_track_meta_with_identities(
                                            prev_aid,
                                            resolved_aid,
                                            &meta,
                                            line1_opt,
                                            line2_artist,
                                            cloud_id,
                                            lib_id,
                                            expected_req_id.as_deref(),
                                            expected_lib_id.as_deref(),
                                        ) {
                                            snap.track_cache.insert(resolved_aid.clone(), meta);
                                            true
                                        } else {
                                            false
                                        }
                                    } else {
                                        false
                                    }
                                } else {
                                    false
                                };
                                aid_switched_unaliased = !aliased;
                            }
                        }
                    }

                    snap.pqi_id = pqi_id;
                    if snap.pending_play_tracks {
                        snap.pending_play_tracks = false;
                        snap.transition_from_pqi = None;
                        if !queue_item_is_placeholder {
                            snap.requested_track_id = None;
                            snap.requested_library_item_id = None;
                        }
                        snap.duration_sec = if dur > 0.0 { dur } else { snap.duration_sec };
                        snap.resolved_epoch = snap
                            .cmd_epoch
                            .max(PLAY_CMD_EPOCH.load(Ordering::Acquire))
                            .max(1);
                    } else if track_changed {
                        let keep_playing = snap.desired_playing || snap.status == "Playing";
                        snap.desired_playing = keep_playing;
                        snap.anchor_pos_sec = 0.0;
                        snap.awaiting_audio_onset = keep_playing;
                        snap.onset_playing_confirmed_at = None;
                        snap.anchor_instant = None;
                        snap.track_started_at = Some(Instant::now());
                        snap.play_btn_shows_pause = keep_playing;
                        snap.status = if keep_playing {
                            need_onset_reset = true;
                            snap.audio_onset_watch_epoch = 0;
                            "Playing".to_string()
                        } else {
                            snap.audio_onset_watch_epoch = 0;
                            "Paused".to_string()
                        };
                        snap.transition_from_pqi = None;
                        snap.live_agent_sample_rate = None;
                        snap.live_agent_bit_depth = None;
                        snap.live_agent_format = None;
                        if !queue_item_is_placeholder {
                            snap.requested_track_id = cloud_id.map(str::to_string);
                            snap.requested_library_item_id = lib_id.map(str::to_string);
                            snap.duration_sec = if dur > 0.0 { dur } else { 0.0 };
                            snap.artwork_url = None;
                            snap.audio_quality = None;
                        }
                        snap.resolved_epoch = snap
                            .cmd_epoch
                            .max(PLAY_CMD_EPOCH.load(Ordering::Acquire))
                            .max(1);
                    } else if snap.resolved_epoch == 0 && pqi_id.is_some() {
                        snap.transition_from_pqi = None;
                        snap.resolved_epoch = snap
                            .cmd_epoch
                            .max(PLAY_CMD_EPOCH.load(Ordering::Acquire))
                            .max(1);
                    }
                    snap.active = true;
                    if !queue_item_is_placeholder && snap.status == "Stopped" {
                        snap.status = "Paused".to_string();
                    }

                    let lookup_aid = settled_adam_id.or(snap.adam_id.as_ref()).cloned();
                    let cached = lookup_aid
                        .as_deref()
                        .and_then(|id| snap.track_cache.get_cloned_touch(id))
                        .or_else(|| {
                            (!queue_item_is_placeholder)
                                .then_some(cloud_id)
                                .flatten()
                                .and_then(|cid| snap.track_cache.get_cloned_touch(cid))
                        })
                        .or_else(|| {
                            (!queue_item_is_placeholder)
                                .then_some(lib_id)
                                .flatten()
                                .and_then(|lid| snap.track_cache.get_cloned_touch(lid))
                        });

                    if let Some(aid) = settled_adam_id {
                        if let Some(ref meta) = cached {
                            if !snap.track_cache.contains_key(aid) {
                                snap.track_cache.insert(aid.clone(), meta.clone());
                            }
                        }
                        snap.adam_id = Some(aid.clone());
                    } else if !queue_item_is_placeholder
                        && track_changed
                        && !line1.is_empty()
                        && line1 != snap.title
                    {
                        snap.adam_id = None;
                    }
                    if let Some(meta) = cached {
                        if !meta.title.is_empty() {
                            snap.title = meta.title;
                        } else if !queue_item_is_placeholder && !line1.is_empty() {
                            snap.title = line1;
                        }
                        snap.artist = meta.artist;
                        snap.album = meta.album;
                        snap.artwork_url = meta.artwork_url;
                        snap.audio_quality = meta.audio_quality;
                        snap.duration_sec = if dur > 0.0 { dur } else { meta.duration_sec };
                    } else if !queue_item_is_placeholder {
                        if aid_switched_unaliased {
                            snap.artwork_url = None;
                            snap.audio_quality = None;
                        }
                        if !line1.is_empty() {
                            snap.title = line1;
                        }
                        if !line2.is_empty() {
                            if let Some((ar, al)) = line2.split_once(" — ") {
                                snap.artist = ar.to_string();
                                snap.album = al.to_string();
                            } else {
                                snap.artist = line2;
                            }
                        }
                        if dur > 0.0 {
                            snap.duration_sec = dur;
                        }
                    }
                    snap.recompute_current_stream_specs();
                    if track_changed {
                        AGENT_STATE_SEQ.fetch_add(1, Ordering::Release);
                    }
                }
                if !queue_item_is_placeholder
                    && pqi_id.is_some()
                    && snap.transition_from_pqi.is_none()
                    && !snap.pending_play_tracks
                {
                    let ep = snap.cmd_epoch.max(1);
                    if snap.settled_play_epoch < ep {
                        snap.settled_play_epoch = ep;
                    }
                }
                if !queue_item_is_placeholder {
                    observed_queue_pos = find_track_pos_in_queue(
                        &self.last_queue,
                        item_ids.primary_id.as_deref(),
                        cloud_id,
                        snap.requested_track_id.as_deref(),
                        lib_id.or(snap.requested_library_item_id.as_deref()),
                        &self.cloud_lib_id_cache,
                    );
                }
                if collect_live_tracks {
                    let cur_track = parse_queue_item_plist_to_track(
                        item,
                        &snap.track_cache,
                        &snap.track_traits_cache,
                    );
                    let up_next_tracks = up_next_items_raw
                        .iter()
                        .filter_map(|it| {
                            parse_queue_item_plist_to_track(
                                it,
                                &snap.track_cache,
                                &snap.track_traits_cache,
                            )
                        })
                        .collect();
                    live_snapshot = Some(LiveQueueSnapshot {
                        current: cur_track,
                        up_next: up_next_tracks,
                    });
                }
            } else if Instant::now() > self.grace_until && snap.active {
                snap.active = false;
                snap.desired_playing = false;
                snap.awaiting_audio_onset = false;
                snap.onset_playing_confirmed_at = None;
                snap.audio_onset_watch_epoch = 0;
                snap.status = "Stopped".to_string();
                snap.anchor_pos_sec = 0.0;
                snap.anchor_instant = None;
                snap.pqi_id = None;
                snap.settled_play_epoch = 0;
                snap.requested_library_item_id = None;
                snap.stream_specs = None;
                snap.pending_expectation = None;
                crate::audio_viz::clear_amp_agent_audio_onset_watch();
            }
            }

            if need_onset_reset {
                let onset_ep = crate::audio_viz::reset_amp_agent_audio_onset();
                if let Ok(mut snap) = SHARED.write() {
                    if snap.awaiting_audio_onset
                        && snap.desired_playing
                        && snap.audio_onset_watch_epoch == 0
                    {
                        snap.audio_onset_watch_epoch = onset_ep;
                    }
                }
            }

            if let Some(pos) = observed_queue_pos {
                self.last_queue_pos = pos;
            }

            if let Some(rec) = mismatch_to_log {
                log_playback_mismatch(&rec);
            }
            if should_wake {
                bump_state_seq();
                crate::audio_viz::wake_registered_ui_window();
            }

            Ok(live_snapshot)
        }

        unsafe fn resume_queue_on_fresh_session(
            &mut self,
            preferred_aid: Option<&str>,
            preferred_req_id: Option<&str>,
            resume_sec: f64,
        ) -> Result<PlistValue, String> {
            let queue = if !self.last_queue.is_empty() {
                self.last_queue.clone()
            } else {
                SHARED
                    .read()
                    .ok()
                    .map(|s| {
                        let all = &s.queue_tracks;
                        if all.is_empty() {
                            return Vec::new();
                        }
                        let anchor = find_track_pos_in_queue(
                            all,
                            preferred_aid,
                            preferred_req_id,
                            preferred_req_id,
                            s.requested_library_item_id.as_deref(),
                            &self.cloud_lib_id_cache,
                        )
                        .unwrap_or(0);
                        let win_start = anchor.saturating_sub(25);
                        let win_end = (win_start + 120).min(all.len());
                        all[win_start..win_end].to_vec()
                    })
                    .unwrap_or_default()
            };
            if queue.is_empty() {
                return self.exec_playback_cmd(self.cmds.play, None);
            }
            let selected_idx = find_track_pos_in_queue(
                &queue,
                preferred_aid,
                preferred_req_id,
                preferred_req_id,
                None,
                &self.cloud_lib_id_cache,
            )
            .unwrap_or(0);
            let resume_cmd_ep = PLAY_CMD_EPOCH.fetch_add(1, Ordering::AcqRel) + 1;
            if let Ok(mut snap) = SHARED.write() {
                snap.transition_from_pqi = snap.pqi_id;
                snap.pending_play_tracks = true;
                snap.cmd_epoch = resume_cmd_ep;
                snap.resolved_epoch = 0;
                snap.settled_play_epoch = 0;
            }
            let started = self
                .start_or_queue_tracks_window(&queue, selected_idx, "play", resume_cmd_ep, |_| {})
                .map_err(LibraryResolveError::into_message)?;
            let resp = started.response;
            if resp.get("err").and_then(PlistValue::as_i64).unwrap_or(0) == 0 && resume_sec > 1.5 {
                self.wait_until_player_seekable(2_400);
                let _ = self.exec_playback_cmd(
                    self.cmds.set_position_with_confirmation,
                    Some(PlistValue::dict([("currentTime", PlistValue::Real(resume_sec))])),
                );
            }
            Ok(resp)
        }

        unsafe fn release_com_resources(&mut self, full_shutdown: bool) {
            self.cancel_pending_queue_later();
            if full_shutdown {
                let _ = self.cancel_pending_user_queue_next_with_rollback();
            } else {
                self.cancel_pending_user_queue_next();
            }
            if self.lib.is_null() {
                return;
            }
            let lib = self.lib;
            if full_shutdown {
                let _ = self.exec_playback_cmd(self.cmds.stop, None);
            }
            if self.pbcb_tok.value != 0 {
                let tok = self.pbcb_tok;
                self.pbcb_tok.value = 0;
                let _ = ((*(*lib).lp_vtbl).remove_playback_event_with_callback_handler)(lib, tok);
            }
            if self.pb_tok.value != 0 {
                let tok = self.pb_tok;
                self.pb_tok.value = 0;
                let _ = ((*(*lib).lp_vtbl).remove_playback_event_handler)(lib, tok);
            }
            if full_shutdown {
                let mut dummy: i32 = 0;
                if self.client_id != 0 {
                    let _ = ((*(*lib).lp_vtbl).close_domains_for_client_id)(
                        lib,
                        self.client_id,
                        &mut dummy,
                    );
                }
                let _ = ((*(*lib).lp_vtbl).media_app_quitting)(lib, &mut dummy);
                let _ = ((*(*lib).lp_vtbl).cleanup)(lib, self.my_pid, &mut dummy);
            }
            // Clear `ACTIVE_LIB_LOCK` BEFORE `release(lib)` so `pbcb_invoke` can never observe a
            // dangling proxy pointer.
            clear_active_lib_ptr_if_matches(lib);
            self.lib = null_mut();
            let _ = ((*(*lib).lp_vtbl).release)(lib);
        }

        unsafe fn shutdown(mut self) {
            self.release_com_resources(true);

            LAST_KNOWN_CONNECTED.store(false, Ordering::Release);
            LAST_KNOWN_ACTIVE.store(false, Ordering::Release);
            if let Ok(mut snap) = SHARED.write() {
                snap.connected = false;
                snap.active = false;
                snap.desired_playing = false;
                snap.awaiting_audio_onset = false;
                snap.onset_playing_confirmed_at = None;
                snap.audio_onset_watch_epoch = 0;
                snap.status = "Stopped".to_string();
                snap.agent_pid = None;
                snap.anchor_pos_sec = 0.0;
                snap.anchor_instant = None;
                snap.pqi_id = None;
                snap.settled_play_epoch = 0;
                snap.pending_expectation = None;
            }
            crate::audio_viz::clear_amp_agent_audio_onset_watch();
        }
    }

    impl Drop for AgentSession {
        fn drop(&mut self) {
            unsafe {
                self.release_com_resources(false);
            }
        }
    }

    unsafe fn try_complete_audio_onset_from_meter() -> bool {
        let (onset_ep, fallback_ready) = SHARED
            .read()
            .ok()
            .map(|s| {
                let waiting = s.awaiting_audio_onset && s.desired_playing;
                let fb = waiting
                    && s.status == "Playing"
                    && s.play_btn_shows_pause
                    && !s.scrubber_indeterminate
                    && s.can_be_positioned
                    && s.onset_playing_confirmed_at
                        .is_some_and(|t0| t0.elapsed() >= AUDIO_ONSET_FALLBACK_TIMEOUT);
                (if waiting { s.audio_onset_watch_epoch } else { 0 }, fb)
            })
            .unwrap_or((0, false));
        let meter_ready =
            onset_ep != 0 && crate::audio_viz::has_amp_agent_audio_onset_since(onset_ep);
        if !meter_ready && !fallback_ready {
            return false;
        }
        let mut promoted = false;
        if let Ok(mut snap) = SHARED.write() {
            let fb_still_ready = fallback_ready
                && snap.status == "Playing"
                && snap.play_btn_shows_pause
                && !snap.scrubber_indeterminate
                && snap.can_be_positioned
                && snap
                    .onset_playing_confirmed_at
                    .is_some_and(|t0| t0.elapsed() >= AUDIO_ONSET_FALLBACK_TIMEOUT);
            if snap.awaiting_audio_onset && snap.desired_playing && (meter_ready || fb_still_ready)
            {
                snap.awaiting_audio_onset = false;
                snap.onset_playing_confirmed_at = None;
                snap.scrubber_indeterminate = false;
                snap.play_btn_shows_pause = true;
                snap.status = "Playing".to_string();
                snap.active = true;
                if snap.anchor_instant.is_none() {
                    snap.anchor_instant = Some(Instant::now());
                }
                if snap.resolved_epoch == 0 {
                    snap.resolved_epoch = snap
                        .cmd_epoch
                        .max(PLAY_CMD_EPOCH.load(Ordering::Acquire))
                        .max(1);
                }
                promoted = true;
            }
        }
        if promoted {
            AGENT_STATE_SEQ.fetch_add(1, Ordering::Release);
            crate::audio_viz::wake_registered_ui_window();
        }
        promoted
    }

    static WORKER_TX: Lazy<Mutex<Option<(u64, Sender<WorkerCmd>)>>> = Lazy::new(|| Mutex::new(None));
    static WORKER_GEN: AtomicU64 = AtomicU64::new(0);
    static WORKER_TX_POISON_REPORTED: AtomicBool = AtomicBool::new(false);

    fn report_worker_tx_poison_once(site: &'static str) {
        if !WORKER_TX_POISON_REPORTED.swap(true, Ordering::AcqRel) {
            let msg = crate::sync_guard::format_poison_recovered_banner("am_agent::WORKER_TX", site);
            crate::logger::error("AMAgent", &msg);
            crate::sync_guard::push_lock_fault_banner(msg);
        }
    }

    fn clear_worker_tx_if_gen(worker_gen: u64) {
        let mut guard = WORKER_TX.lock().unwrap_or_else(|poisoned| {
            report_worker_tx_poison_once("clear_worker_tx_if_gen");
            poisoned.into_inner()
        });
        if guard.as_ref().is_some_and(|(g, _)| *g == worker_gen) {
            *guard = None;
        }
    }

    struct WorkerTxResetGuard {
        worker_gen: u64,
    }

    impl Drop for WorkerTxResetGuard {
        fn drop(&mut self) {
            clear_worker_tx_if_gen(self.worker_gen);
        }
    }

    unsafe fn execute_worker_play_tracks(
        session: &mut Option<AgentSession>,
        last_queue_sync: &mut Instant,
        tracks: Vec<AgentTrackInput>,
        start_index: usize,
    ) -> Result<SmtcState, String> {
        if tracks.is_empty() {
            return Err("无可播放曲目".to_string());
        }
        if session.is_none() {
            *session = Some(AgentSession::connect()?);
        }

        // Slice window of up to 120 tracks around start_index for fast IPC
        let safe_idx = start_index.min(tracks.len() - 1);
        let win_start = safe_idx.saturating_sub(25);
        let win_end = (win_start + 120).min(tracks.len());
        let rel_selected = safe_idx - win_start;
        let windowed = &tracks[win_start..win_end];

        if let Ok(mut snap) = SHARED.write() {
            snap.queue_tracks = tracks.clone();
            for t in &tracks {
                cache_track_meta_in_snapshot(&mut snap, t);
            }
        }

        let chosen = &tracks[safe_idx];
        let cmd_ep = PLAY_CMD_EPOCH.fetch_add(1, Ordering::AcqRel) + 1;
        let onset_ep = crate::audio_viz::reset_amp_agent_audio_onset();
        let mut start_cmd_id = session
            .as_ref()
            .map(|s| s.cmds.start_or_queue_playback)
            .unwrap_or(
                crate::amp_compat::PlaybackCommandTable::MODERN_11792_PLUS
                    .start_or_queue_playback,
            );
        let chosen_mode = if track_uses_store_catalog_id(chosen) {
            "store"
        } else {
            "library"
        };
        let mut sent_params_summary = format!(
            "mode={chosen_mode}, selectedTrackIndex={rel_selected}, window_len={}, req_id={}, adam_id={}, title='{}'",
            windowed.len(),
            chosen.id,
            chosen.effective_adam_id(),
            chosen.name
        );
        // Initialize clean pre-buffering state BEFORE `StartOrQueuePlayback` while
        // preserving `transition_from_pqi = snap.pqi_id` so out-of-proc `pb_invoke`
        // callbacks from the outgoing track are strictly rejected!
        if let Ok(mut snap) = SHARED.write() {
            snap.transition_from_pqi = snap.pqi_id;
            snap.cmd_in_flight = true;
            snap.pending_play_tracks = true;
            snap.cmd_epoch = cmd_ep;
            snap.resolved_epoch = 0;
            snap.settled_play_epoch = 0;
            snap.desired_playing = true;
            snap.audio_onset_watch_epoch = onset_ep;
            snap.play_btn_shows_pause = false;
            snap.seeking_in_flight = 0;
            snap.optimistic_seek_target = None;
            clear_optimistic_pause_atomic();
            snap.optimistic_pause_until = None;
            snap.post_resume_resync_until = None;
            snap.active = true;
            snap.status = "Paused".to_string();
            snap.requested_track_id = Some(chosen.id.clone());
            snap.requested_library_item_id = None;
            snap.adam_id = Some(chosen.effective_adam_id());
            snap.current_descriptor = None;
            snap.title = chosen.name.clone();
            snap.artist = chosen.artist_name.clone();
            snap.album = chosen.album_name.clone();
            snap.duration_sec = chosen.duration_sec;
            snap.artwork_url = chosen.artwork_url.clone();
            snap.audio_quality = format_audio_traits_badge(&chosen.audio_traits);
            snap.live_agent_sample_rate = None;
            snap.live_agent_bit_depth = None;
            snap.live_agent_format = None;
            snap.anchor_pos_sec = 0.0;
            snap.anchor_instant = None;
            snap.track_started_at = Some(Instant::now());
            snap.awaiting_audio_onset = true;
            snap.onset_playing_confirmed_at = None;
            snap.scrubber_indeterminate = true;
            snap.can_be_positioned = false;
            snap.pending_reload_seek = None;
            snap.pending_expectation = Some(PendingPlaybackExpectation::PlayTrack {
                cmd_epoch: cmd_ep,
                command_id: start_cmd_id,
                expected_adam_id: chosen.effective_adam_id(),
                expected_requested_id: chosen.id.clone(),
                expected_library_item_id: None,
                expected_title: chosen.name.clone(),
                expected_artist: chosen.artist_name.clone(),
                sent_params_summary: sent_params_summary.clone(),
                sent_at: Instant::now(),
            });
            snap.recompute_current_stream_specs();
        }
        bump_state_seq();

        let record_resolved_lib_id = |lib_id: &str| {
            if let Ok(mut snap) = SHARED.write() {
                snap.requested_library_item_id = Some(lib_id.to_string());
                if let Some(PendingPlaybackExpectation::PlayTrack {
                    cmd_epoch,
                    expected_library_item_id,
                    sent_params_summary: exp_summary,
                    ..
                }) = snap.pending_expectation.as_mut()
                {
                    if *cmd_epoch == cmd_ep {
                        *expected_library_item_id = Some(lib_id.to_string());
                        if !exp_summary.contains("libraryItemID=") {
                            exp_summary.push_str(", libraryItemID=");
                            exp_summary.push_str(lib_id);
                        }
                    }
                }
            }
        };

        let mut cmd_res = if let Some(sess) = session.as_mut() {
            start_cmd_id = sess.cmds.start_or_queue_playback;
            sess.start_or_queue_tracks_window(
                windowed,
                rel_selected,
                "play",
                cmd_ep,
                record_resolved_lib_id,
            )
        } else {
            Err(LibraryResolveError::Transport("会话未初始化".to_string()))
        };

        // Auto-reconnect once ONLY on COM/RPC transport failure (never when the
        // track is genuinely missing from the local synced Apple Music library DB).
        if cmd_res.as_ref().is_err_and(LibraryResolveError::is_transport) {
            *session = None;
            if let Ok(mut fresh) = AgentSession::connect() {
                start_cmd_id = fresh.cmds.start_or_queue_playback;
                cmd_res = fresh.start_or_queue_tracks_window(
                    windowed,
                    rel_selected,
                    "play",
                    cmd_ep,
                    record_resolved_lib_id,
                );
                *session = Some(fresh);
            }
        }

        if let Ok(mut snap) = SHARED.write() {
            snap.cmd_in_flight = false;
        }

        match cmd_res {
            Ok(started) => {
                if let Some(ref lib_id) = started.chosen_library_item_id {
                    sent_params_summary.push_str(&format!(
                        ", used_library_params={}, libraryItemID={lib_id}",
                        started.used_library_params
                    ));
                }
                let resp = started.response;
                let err_code = resp.get("err").and_then(PlistValue::as_i64).unwrap_or(0);
                if err_code != 0 {
                    if let Some(sess) = session.as_mut() {
                        sess.cancel_pending_queue_later();
                        sess.cancel_pending_user_queue_next();
                    }
                    let err_rec = if let Ok(mut snap) = SHARED.write() {
                        snap.status = "Stopped".to_string();
                        snap.active = false;
                        snap.desired_playing = false;
                        snap.awaiting_audio_onset = false;
                        snap.onset_playing_confirmed_at = None;
                        snap.audio_onset_watch_epoch = 0;
                        snap.scrubber_indeterminate = false;
                        snap.pending_play_tracks = false;
                        snap.transition_from_pqi = None;
                        snap.settled_play_epoch = 0;
                        snap.requested_library_item_id = None;
                        snap.pending_expectation = None;
                        Some(snap.record_command_error_mismatch(
                            "StartOrQueuePlayback",
                            start_cmd_id,
                            err_code,
                            chosen.name.clone(),
                            chosen.effective_adam_id(),
                            sent_params_summary,
                        ))
                    } else {
                        None
                    };
                    if let Some(rec) = err_rec {
                        log_playback_mismatch(&rec);
                    }
                    crate::audio_viz::clear_amp_agent_audio_onset_watch();
                    bump_state_seq();
                    crate::audio_viz::wake_registered_ui_window();
                    return Err(format!(
                        "AMPLibraryAgent 返回错误码 err={err_code}（请确认桌面版 Apple Music 已登录订阅账号）"
                    ));
                }
                let cur_vol = SHARED.read().map(|s| s.volume).unwrap_or(0.75);
                if let Some(sess) = session.as_mut() {
                    let _ = sess.exec_playback_cmd(
                        sess.cmds.set_volume,
                        Some(PlistValue::dict([(
                            "volume",
                            PlistValue::Real(cur_vol.clamp(0.0, 1.0)),
                        )])),
                    );
                    let desired_shuf = if DESIRED_SHUFFLE.load(Ordering::Acquire) {
                        "tracks"
                    } else {
                        "off"
                    };
                    let _ = sess.exec_playback_cmd(
                        sess.cmds.set_shuffle_mode,
                        Some(PlistValue::dict([(
                            "shuffle",
                            PlistValue::String(desired_shuf.to_string()),
                        )])),
                    );
                    let desired_rep = RepeatMode::from_u8(DESIRED_REPEAT_MODE.load(Ordering::Acquire));
                    let _ = sess.exec_playback_cmd(
                        sess.cmds.set_repeat_mode,
                        Some(PlistValue::dict([(
                            "repeat",
                            PlistValue::String(desired_rep.amp_str().to_string()),
                        )])),
                    );
                    // Sync initial `pqiID` & `descriptor` right away so `GetLyrics`
                    // and gapless queue tracking have the exact item descriptor immediately!
                    let _ = sess.sync_queue_state();
                    // Fast-path flush for synchronous `libraryParams` starts whose
                    // primary item has already settled; async `storeParams` starts stay
                    // deferred until their primary track settles past placeholders!
                    sess.try_flush_all_pending_queues();
                }
                let _ = try_complete_audio_onset_from_meter();
                *last_queue_sync = Instant::now();
                let state = if let Ok(mut snap) = SHARED.write() {
                    snap.active = true;
                    if snap.resolved_epoch == 0 {
                        snap.resolved_epoch = cmd_ep;
                        // Keep `transition_from_pqi` & `pending_play_tracks` armed
                        // when switching away from an outgoing track whose `pqi` has
                        // not yet been replaced by an async `storeParams` load!
                        if snap.transition_from_pqi.is_none() {
                            snap.pending_play_tracks = false;
                        }
                    }
                    snap.recompute_current_stream_specs();
                    snap.to_smtc_state()
                } else {
                    SmtcState::default()
                };
                bump_state_seq();
                Ok(state)
            }
            Err(e) => {
                if let Some(sess) = session.as_mut() {
                    sess.cancel_pending_queue_later();
                    sess.cancel_pending_user_queue_next();
                }
                if let Ok(mut snap) = SHARED.write() {
                    snap.status = "Stopped".to_string();
                    snap.active = false;
                    snap.desired_playing = false;
                    snap.awaiting_audio_onset = false;
                    snap.onset_playing_confirmed_at = None;
                    snap.audio_onset_watch_epoch = 0;
                    snap.scrubber_indeterminate = false;
                    snap.pending_play_tracks = false;
                    snap.transition_from_pqi = None;
                    snap.settled_play_epoch = 0;
                    snap.requested_library_item_id = None;
                    snap.pending_expectation = None;
                }
                crate::audio_viz::clear_amp_agent_audio_onset_watch();
                bump_state_seq();
                Err(e.into_message())
            }
        }
    }

    unsafe fn execute_worker_queue_next(
        session: &mut Option<AgentSession>,
        last_queue_sync: &mut Instant,
        track: AgentTrackInput,
    ) -> Result<SmtcState, String> {
        let mut just_connected = false;
        if session.is_none() {
            *session = Some(AgentSession::connect()?);
            just_connected = true;
        }

        let (snap_active, snap_stopped, snap_empty_title, snap_queue_empty) = SHARED
            .read()
            .map(|s| {
                (
                    s.active,
                    s.status == "Stopped",
                    s.title.trim().is_empty(),
                    s.queue_tracks.is_empty(),
                )
            })
            .unwrap_or((false, true, true, true));

        let mut did_sync = false;
        let mut live_snapshot: Option<LiveQueueSnapshot> = None;
        let need_live_probe = just_connected
            || !snap_active
            || snap_stopped
            || snap_empty_title
            || snap_queue_empty;
        if need_live_probe {
            let mut sync_res = if let Some(sess) = session.as_mut() {
                sess.sync_queue_state_inner(true)
            } else {
                Err("播放服务未连接".to_string())
            };
            if sync_res.is_err() && !just_connected {
                *session = None;
                let mut fresh = AgentSession::connect()?;
                sync_res = fresh.sync_queue_state_inner(true);
                *session = Some(fresh);
            }
            live_snapshot = sync_res?;
            *last_queue_sync = Instant::now();
            did_sync = true;
        }

        let is_idle_after_probe = SHARED
            .read()
            .map(|s| !s.active || s.status == "Stopped" || s.title.trim().is_empty())
            .unwrap_or(true)
            && live_snapshot
                .as_ref()
                .and_then(|l| l.current.as_ref())
                .is_none();
        if is_idle_after_probe {
            return execute_worker_play_tracks(session, last_queue_sync, vec![track], 0);
        }

        let live_seed: Option<Vec<AgentTrackInput>> = if snap_queue_empty {
            live_snapshot.and_then(|live| {
                let snap_cur = SHARED
                    .read()
                    .ok()
                    .and_then(|s| snapshot_current_track_fallback(&s));
                let cur = snap_cur.or(live.current);
                let mut seeded = Vec::with_capacity(live.up_next.len() + 1);
                if let Some(c) = cur {
                    seeded.push(c);
                }
                seeded.extend(live.up_next);
                (!seeded.is_empty()).then_some(seeded)
            })
        } else {
            None
        };

        let (has_pending_later, has_pending_user, active_store_wait) = {
            let Some(sess) = session.as_mut() else {
                return Err("播放服务未连接".to_string());
            };
            // For uploaded iCloud library tracks (`i.*` without numeric catalog ID), eagerly resolve
            // `libraryItemID` and cache metadata so unsynced tracks fail fast without mutating the queue.
            if matches!(
                build_queue_next_segment(&track),
                PlannedPlaybackSegment::Library { .. }
            ) {
                let cid = track.id.trim();
                let resolved_map =
                    sess.resolve_cloud_library_item_ids(&[(cid, track.kind.as_deref())]);
                let Some(lib_id) = resolved_map.get(cid) else {
                    return Err(CLOUD_TRACK_UNSYNCED_ERROR.to_string());
                };
                cache_library_item_meta(&track, lib_id);
            }
            let has_later = sess.has_pending_queue_later();
            let has_user = sess.has_pending_user_queue_next();
            let store_wait = sess.check_in_flight_store_queue_wait(Instant::now());
            (has_later, has_user, store_wait)
        };

        let (is_settled, cmd_epoch) = SHARED
            .read()
            .map(|s| (s.is_playback_settled_for_queue_next(), s.cmd_epoch))
            .unwrap_or((false, 0));

        if !is_settled || has_pending_later || has_pending_user || active_store_wait.is_some() {
            if let Some(sess) = session.as_mut() {
                let now = Instant::now();
                match sess.pending_user_queue_next.as_mut() {
                    Some(p) if p.cmd_epoch == cmd_epoch => {
                        p.enqueue(track.clone(), now);
                        if p.awaiting_store_run_since.is_none() {
                            p.awaiting_store_run_since = active_store_wait;
                        }
                    }
                    _ => {
                        let mut p = PendingUserQueueNext::new(cmd_epoch, track.clone(), now);
                        p.awaiting_store_run_since = active_store_wait;
                        sess.pending_user_queue_next = Some(p);
                    }
                }
            }
        } else {
            if !did_sync {
                let sync_err = session
                    .as_mut()
                    .map(|sess| sess.sync_queue_state().is_err())
                    .unwrap_or(true);
                if sync_err {
                    *session = None;
                    let mut fresh = AgentSession::connect()?;
                    let fresh_live = fresh.sync_queue_state_inner(true)?;
                    *last_queue_sync = Instant::now();
                    let still_idle = SHARED
                        .read()
                        .map(|s| !s.active || s.status == "Stopped" || s.title.trim().is_empty())
                        .unwrap_or(true)
                        && fresh_live
                            .as_ref()
                            .and_then(|l| l.current.as_ref())
                            .is_none();
                    *session = Some(fresh);
                    if still_idle {
                        return execute_worker_play_tracks(
                            session,
                            last_queue_sync,
                            vec![track],
                            0,
                        );
                    }
                } else {
                    *last_queue_sync = Instant::now();
                    let stopped_during_sync = SHARED
                        .read()
                        .map(|s| !s.active || s.status == "Stopped" || s.title.trim().is_empty())
                        .unwrap_or(true);
                    if stopped_during_sync {
                        return execute_worker_play_tracks(
                            session,
                            last_queue_sync,
                            vec![track],
                            0,
                        );
                    }
                }
            }
            let Some(sess) = session.as_mut() else {
                return Err("播放服务未连接".to_string());
            };
            let pre_up_next_len = sess.last_up_next_len;
            let (mode, _err_code) = sess.dispatch_user_queue_next(&track)?;
            if mode == "storeParams" {
                sess.in_flight_store_queue_wait = Some((Instant::now(), pre_up_next_len));
            } else {
                sess.last_up_next_len = sess.last_up_next_len.saturating_add(1);
            }
        }

        // Immediately insert into `SHARED.queue_tracks` (and `sess.last_queue`) right after the
        // currently playing track, populate caches, and bump `AGENT_STATE_SEQ` so the UI refreshes!
        let (
            state,
            snap_adam_id,
            snap_cloud_id,
            snap_req_id,
            snap_lib_id,
            snap_title,
            snap_artist,
            current_fallback,
        ) = {
            let cloud_lib_cache = session
                .as_ref()
                .map(|s| s.cloud_lib_id_cache.clone())
                .unwrap_or_default();
            if let Ok(mut snap) = SHARED.write() {
                let desc_ids =
                    extract_track_identities_from_desc(snap.current_descriptor.as_ref());
                let cur_fallback = snapshot_current_track_fallback(&snap);
                let s_aid = snap.adam_id.clone().or(desc_ids.primary_id);
                let s_cid = desc_ids.cloud_universal_id;
                let s_rid = snap.requested_track_id.clone();
                let s_lid = desc_ids
                    .library_item_id
                    .or_else(|| snap.requested_library_item_id.clone());
                let s_title = snap.title.clone();
                let s_artist = snap.artist.clone();
                let (_idx, st) = apply_queue_next_to_shared_snapshot(
                    &mut snap,
                    track.clone(),
                    &cloud_lib_cache,
                    live_seed.clone(),
                );
                (
                    st,
                    s_aid,
                    s_cid,
                    s_rid,
                    s_lid,
                    s_title,
                    s_artist,
                    cur_fallback,
                )
            } else {
                (
                    SmtcState::default(),
                    None,
                    None,
                    None,
                    None,
                    String::new(),
                    String::new(),
                    None,
                )
            }
        };

        if let Some(sess) = session.as_mut() {
            sess.insert_track_into_last_queue(
                track,
                snap_adam_id.as_deref(),
                snap_cloud_id.as_deref(),
                snap_req_id.as_deref(),
                snap_lib_id.as_deref(),
                &snap_title,
                &snap_artist,
                current_fallback,
                live_seed,
            );
        }

        bump_state_seq();
        crate::audio_viz::wake_registered_ui_window();
        Ok(state)
    }

    fn get_worker_sender_with_gen() -> Result<(u64, Sender<WorkerCmd>), String> {
        let mut guard = WORKER_TX.lock().unwrap_or_else(|poisoned| {
            report_worker_tx_poison_once("get_worker_sender");
            poisoned.into_inner()
        });
        if let Some((gen_id, tx)) = guard.as_ref() {
            return Ok((*gen_id, tx.clone()));
        }

        let worker_gen = WORKER_GEN.fetch_add(1, Ordering::AcqRel) + 1;
        let (tx, rx) = mpsc::channel::<WorkerCmd>();
        std::thread::Builder::new()
            .name("am-playback-service".to_string())
            .stack_size(512 * 1024)
            .spawn(move || unsafe {
                // LIFO drop order guarantees `session` unregisters delegates & releases COM proxy
                // before `_com_guard` calls `CoUninitialize`, and `_tx_reset_guard` clears
                // `WORKER_TX` even if the worker exits unexpectedly or panics.
                let _tx_reset_guard = WorkerTxResetGuard { worker_gen };
                let _com_guard = init_com_and_security();
                let mut session: Option<AgentSession> = None;
                let mut last_queue_sync = Instant::now();

                loop {
                    let timeout = if session.is_some() {
                        let has_pending_queue_work = session
                            .as_ref()
                            .is_some_and(AgentSession::has_any_pending_queue_work);
                        let (awaiting, active_playing, has_pending_skip) = SHARED
                            .read()
                            .map(|s| {
                                (
                                    s.awaiting_audio_onset && s.desired_playing,
                                    s.active && s.status == "Playing",
                                    matches!(
                                        s.pending_expectation,
                                        Some(PendingPlaybackExpectation::SkipTrack { .. })
                                    ),
                                )
                            })
                            .unwrap_or((false, false, false));
                        if awaiting || has_pending_queue_work {
                            Duration::from_millis(50)
                        } else if has_pending_skip {
                            Duration::from_millis(250)
                        } else if active_playing {
                            Duration::from_millis(950)
                        } else {
                            Duration::from_secs(30)
                        }
                    } else {
                        Duration::from_secs(30)
                    };

                    match rx.recv_timeout(timeout) {
                        Ok(WorkerCmd::EnsureConnected { reply }) => {
                            if session.is_none() {
                                match AgentSession::connect() {
                                    Ok(s) => session = Some(s),
                                    Err(e) => {
                                        let _ = reply.send(Err(e));
                                        continue;
                                    }
                                }
                            }
                            let _ = reply.send(Ok(get_agent_status()));
                        }
                        Ok(WorkerCmd::PlayTracks {
                            tracks,
                            start_index,
                            reply,
                        }) => {
                            let res = execute_worker_play_tracks(
                                &mut session,
                                &mut last_queue_sync,
                                tracks,
                                start_index,
                            );
                            let _ = reply.send(res);
                        }
                        Ok(WorkerCmd::QueueNext { track, reply }) => {
                            let res = execute_worker_queue_next(
                                &mut session,
                                &mut last_queue_sync,
                                track,
                            );
                            let _ = reply.send(res);
                        }
                        Ok(WorkerCmd::GetPrefs { reply }) => {
                            if session.is_none() {
                                match AgentSession::connect() {
                                    Ok(s) => session = Some(s),
                                    Err(e) => {
                                        let _ = reply.send(Err(e));
                                        continue;
                                    }
                                }
                            }
                            let res = if let Some(sess) = session.as_mut() {
                                sess.sync_prefs_from_agent()
                            } else {
                                Err("播放服务未连接".to_string())
                            };
                            let _ = reply.send(res);
                        }
                        Ok(WorkerCmd::SetPrefs { prefs, reply }) => {
                            if session.is_none() {
                                match AgentSession::connect() {
                                    Ok(s) => session = Some(s),
                                    Err(e) => {
                                        let _ = reply.send(Err(e));
                                        continue;
                                    }
                                }
                            }
                            let res = if let Some(sess) = session.as_mut() {
                                sess.apply_prefs_to_agent(prefs)
                            } else {
                                Err("播放服务未连接".to_string())
                            };
                            let _ = reply.send(res);
                        }
                        Ok(WorkerCmd::DownloadQueueAction { pause, reply }) => {
                            if session.is_none() {
                                match AgentSession::connect() {
                                    Ok(s) => session = Some(s),
                                    Err(e) => {
                                        let _ = reply.send(Err(e));
                                        continue;
                                    }
                                }
                            }
                            let cmd_id = if pause { 1005 } else { 1006 };
                            let res = if let Some(sess) = session.as_mut() {
                                sess.exec_subsystem_cmd(4, cmd_id, None).map(|_| ())
                            } else {
                                Err("播放服务未连接".to_string())
                            };
                            let _ = reply.send(res);
                        }
                        Ok(WorkerCmd::Control {
                            action,
                            value,
                            reply,
                        }) => {
                            if let Err(err) = validate_control_value(&action, value) {
                                let _ = reply.send(Err(err));
                                continue;
                            }
                            let (
                                prev_active,
                                prev_status,
                                prev_aid,
                                prev_req_id,
                                prev_lib_id,
                                prev_pqi,
                                prev_title,
                                prev_pos,
                                mut last_queue_backup,
                                mut shared_queue_backup,
                            ) = {
                                let snap_ctx = SHARED
                                    .read()
                                    .ok()
                                    .map(|s| {
                                        (
                                            s.active,
                                            s.status.clone(),
                                            s.adam_id.clone(),
                                            s.requested_track_id.clone(),
                                            s.requested_library_item_id.clone(),
                                            s.pqi_id,
                                            s.title.clone(),
                                            s.current_position_sec(),
                                            s.queue_tracks.clone(),
                                        )
                                    })
                                    .unwrap_or_else(|| {
                                        (
                                            false,
                                            "Stopped".to_string(),
                                            None,
                                            None,
                                            None,
                                            None,
                                            String::new(),
                                            0.0,
                                            Vec::new(),
                                        )
                                    });
                                let q = session
                                    .as_ref()
                                    .map(|s| s.last_queue.clone())
                                    .unwrap_or_default();
                                (
                                    snap_ctx.0,
                                    snap_ctx.1,
                                    snap_ctx.2,
                                    snap_ctx.3,
                                    snap_ctx.4,
                                    snap_ctx.5,
                                    snap_ctx.6,
                                    snap_ctx.7,
                                    q,
                                    snap_ctx.8,
                                )
                            };

                            let has_any_queue =
                                !last_queue_backup.is_empty() || !shared_queue_backup.is_empty();
                            match decide_idle_control(
                                &action,
                                session.is_some(),
                                prev_active,
                                has_any_queue,
                            ) {
                                IdleControlDecision::NoOpReturnState => {
                                    let _ = reply.send(Ok(get_playback_state()));
                                    continue;
                                }
                                IdleControlDecision::UpdateLocalVolumeOnly => {
                                    let vol = value.unwrap_or(0.75).clamp(0.0, 1.0);
                                    if let Ok(mut snap) = SHARED.write() {
                                        snap.volume = vol;
                                    }
                                    bump_state_seq();
                                    let _ = reply.send(Ok(get_playback_state()));
                                    continue;
                                }
                                IdleControlDecision::Proceed => {}
                            }

                            let mut just_connected = false;
                            if session.is_none() {
                                match AgentSession::connect() {
                                    Ok(mut s) => {
                                        s.last_queue = last_queue_backup.clone();
                                        session = Some(s);
                                        just_connected = true;
                                    }
                                    Err(e) => {
                                        let _ = reply.send(Err(e));
                                        continue;
                                    }
                                }
                            }

                            let mut effective_action = if action == "toggle" {
                                if just_connected || prev_status != "Playing" {
                                    "play"
                                } else {
                                    "pause"
                                }
                            } else {
                                action.as_str()
                            };

                            let was_paused_before_skip = prev_status != "Playing";
                            let mut used_start_or_queue_play = false;
                            let mut sent_cmd_name: &'static str = "Control";
                            let mut sent_cmd_id: u32 = 0;
                            let mut sent_params_summary = format!("action={effective_action}");
                            let mut prev_snap_backup: Option<SharedSnapshot> = None;
                            let mut skip_arm_ctx: Option<(
                                u64,
                                u32,
                                String,
                                Option<u64>,
                                Option<String>,
                                String,
                                f64,
                                bool,
                                String,
                                String,
                            )> = None;

                            let mut res = if let Some(sess) = session.as_mut() {
                                match effective_action {
                                    "play" => {
                                        clear_optimistic_pause_atomic();
                                        if let Ok(mut snap) = SHARED.write() {
                                            snap.optimistic_pause_until = None;
                                        }
                                        if just_connected {
                                            sent_cmd_name = if sess.last_queue.is_empty()
                                                && shared_queue_backup.is_empty()
                                            {
                                                sent_cmd_id = sess.cmds.play;
                                                "Play"
                                            } else {
                                                sent_cmd_id = sess.cmds.start_or_queue_playback;
                                                "StartOrQueuePlayback"
                                            };
                                            sess.resume_queue_on_fresh_session(
                                                prev_aid.as_deref(),
                                                prev_req_id.as_deref(),
                                                prev_pos,
                                            )
                                        } else {
                                            sent_cmd_name = "Play";
                                            sent_cmd_id = sess.cmds.play;
                                            sess.exec_playback_cmd(sent_cmd_id, None)
                                        }
                                    }
                                    "pause" => {
                                        let mut froze_now = false;
                                        if let Ok(mut snap) = SHARED.write() {
                                            if snap.active
                                                && (snap.status == "Playing"
                                                    || !is_optimistic_pause_active_atomic())
                                            {
                                                let frozen = snap.current_position_sec();
                                                snap.anchor_pos_sec = frozen;
                                                snap.anchor_instant = None;
                                                snap.status = "Paused".to_string();
                                                snap.desired_playing = false;
                                                snap.play_btn_shows_pause = false;
                                                snap.post_resume_resync_until = None;
                                                arm_optimistic_pause_ms(OPTIMISTIC_PAUSE_WINDOW_MS);
                                                snap.optimistic_pause_until = Some(
                                                    Instant::now()
                                                        + Duration::from_millis(
                                                            OPTIMISTIC_PAUSE_WINDOW_MS,
                                                        ),
                                                );
                                                froze_now = true;
                                            }
                                        }
                                        if froze_now {
                                            bump_state_seq();
                                        }
                                        sent_cmd_name = "Pause";
                                        sent_cmd_id = sess.cmds.pause;
                                        sess.exec_playback_cmd(sent_cmd_id, None)
                                    }
                                    "stop" => {
                                        clear_optimistic_pause_atomic();
                                        if let Ok(mut snap) = SHARED.write() {
                                            snap.optimistic_pause_until = None;
                                            snap.post_resume_resync_until = None;
                                        }
                                        sess.cancel_pending_queue_later();
                                        if sess.cancel_pending_user_queue_next_with_rollback() > 0 {
                                            last_queue_backup = sess.last_queue.clone();
                                        }
                                        sent_cmd_name = "Stop";
                                        sent_cmd_id = sess.cmds.stop;
                                        sess.exec_playback_cmd(sent_cmd_id, None)
                                    }
                                    "prev" => {
                                        sess.cancel_pending_queue_later();
                                        if sess.cancel_pending_user_queue_next_with_rollback() > 0 {
                                            last_queue_backup = sess.last_queue.clone();
                                            if let Ok(snap) = SHARED.read() {
                                                shared_queue_backup = snap.queue_tracks.clone();
                                            }
                                        }
                                        let cmd_ep =
                                            PLAY_CMD_EPOCH.fetch_add(1, Ordering::AcqRel) + 1;
                                        let onset_ep =
                                            crate::audio_viz::reset_amp_agent_audio_onset();
                                        if let Some(live_pos) = find_track_pos_in_queue(
                                            &sess.last_queue,
                                            prev_aid.as_deref(),
                                            prev_req_id.as_deref(),
                                            prev_req_id.as_deref(),
                                            prev_lib_id.as_deref(),
                                            &sess.cloud_lib_id_cache,
                                        ) {
                                            sess.last_queue_pos = live_pos;
                                        }
                                        let needs_seamless_prev_replay = prev_pos <= 3.0
                                            && (sess.started_via_library_params
                                                || sess.last_queue_pos
                                                    <= sess.loaded_queue_prefix_offset
                                                || sess.last_queue_pos
                                                    > sess.loaded_queue_initial_end_offset)
                                            && sess.last_queue_pos > 0
                                            && sess.last_queue_pos <= sess.last_queue.len();

                                        if needs_seamless_prev_replay {
                                            used_start_or_queue_play = true;
                                            let prev_idx = sess.last_queue_pos - 1;
                                            let queue_clone = sess.last_queue.clone();
                                            let target = queue_clone[prev_idx].clone();
                                            sent_cmd_name = "StartOrQueuePlayback";
                                            sent_cmd_id = sess.cmds.start_or_queue_playback;
                                            sent_params_summary = format!(
                                                "action=prev_seamless_replay, prev_idx={prev_idx}, req_id={}, adam_id={}, title='{}'",
                                                target.id,
                                                target.effective_adam_id(),
                                                target.name
                                            );
                                            clear_optimistic_pause_atomic();
                                            if let Ok(mut snap) = SHARED.write() {
                                                prev_snap_backup = Some(snap.clone());
                                                snap.transition_from_pqi = snap.pqi_id;
                                                snap.cmd_in_flight = true;
                                                snap.pending_play_tracks = true;
                                                snap.cmd_epoch = cmd_ep;
                                                snap.resolved_epoch = 0;
                                                snap.settled_play_epoch = 0;
                                                snap.desired_playing = true;
                                                snap.audio_onset_watch_epoch = onset_ep;
                                                snap.play_btn_shows_pause = false;
                                                snap.seeking_in_flight = 0;
                                                snap.optimistic_seek_target = None;
                                                snap.optimistic_pause_until = None;
                                                snap.post_resume_resync_until = None;
                                                snap.active = true;
                                                snap.status = "Paused".to_string();
                                                snap.requested_track_id = Some(target.id.clone());
                                                snap.requested_library_item_id = None;
                                                snap.adam_id = Some(target.effective_adam_id());
                                                snap.current_descriptor = None;
                                                snap.title = target.name.clone();
                                                snap.artist = target.artist_name.clone();
                                                snap.album = target.album_name.clone();
                                                snap.duration_sec = target.duration_sec;
                                                snap.artwork_url = target.artwork_url.clone();
                                                snap.audio_quality =
                                                    format_audio_traits_badge(&target.audio_traits);
                                                snap.anchor_pos_sec = 0.0;
                                                snap.anchor_instant = None;
                                                snap.track_started_at = Some(Instant::now());
                                                snap.awaiting_audio_onset = true;
                                                snap.onset_playing_confirmed_at = None;
                                                snap.scrubber_indeterminate = true;
                                                snap.can_be_positioned = false;
                                                snap.pending_expectation = Some(
                                                    PendingPlaybackExpectation::PlayTrack {
                                                        cmd_epoch: cmd_ep,
                                                        command_id: sent_cmd_id,
                                                        expected_adam_id: target.effective_adam_id(),
                                                        expected_requested_id: target.id.clone(),
                                                        expected_library_item_id: None,
                                                        expected_title: target.name.clone(),
                                                        expected_artist: target.artist_name.clone(),
                                                        sent_params_summary: sent_params_summary
                                                            .clone(),
                                                        sent_at: Instant::now(),
                                                    },
                                                );
                                                snap.recompute_current_stream_specs();
                                            }
                                            AGENT_STATE_SEQ.fetch_add(1, Ordering::Release);
                                            sess.start_or_queue_tracks_window(
                                                &queue_clone,
                                                prev_idx,
                                                "play",
                                                cmd_ep,
                                                |lib_id| {
                                                    if let Ok(mut snap) = SHARED.write() {
                                                        snap.requested_library_item_id =
                                                            Some(lib_id.to_string());
                                                        if let Some(
                                                            PendingPlaybackExpectation::PlayTrack {
                                                                cmd_epoch,
                                                                expected_library_item_id,
                                                                ..
                                                            },
                                                        ) = snap.pending_expectation.as_mut()
                                                        {
                                                            if *cmd_epoch == cmd_ep {
                                                                *expected_library_item_id =
                                                                    Some(lib_id.to_string());
                                                            }
                                                        }
                                                    }
                                                },
                                            )
                                            .map(|started| started.response)
                                            .map_err(LibraryResolveError::into_message)
                                        } else {
                                            sent_cmd_name = "SkipPrevious";
                                            sent_cmd_id = sess.cmds.skip_previous;
                                            let is_prev_restart = prev_pos > 3.0;
                                            let active_q = if !sess.last_queue.is_empty() {
                                                &sess.last_queue
                                            } else {
                                                &shared_queue_backup
                                            };
                                            let adj = find_adjacent_queue_track(
                                                active_q,
                                                prev_aid.as_deref(),
                                                prev_req_id.as_deref(),
                                                "prev",
                                            );
                                            let (has_adj, exp_next_title, exp_next_aid) = match adj {
                                                Some((t, a)) => (true, t, a),
                                                None => (false, String::new(), String::new()),
                                            };
                                            sent_params_summary = format!(
                                                "action=prev, from_pos={prev_pos:.1}s, has_adjacent={has_adj}"
                                            );
                                            skip_arm_ctx = Some((
                                                cmd_ep,
                                                sent_cmd_id,
                                                "prev".to_string(),
                                                prev_pqi,
                                                prev_aid.clone(),
                                                prev_title.clone(),
                                                prev_pos,
                                                has_adj,
                                                exp_next_title,
                                                exp_next_aid,
                                            ));
                                            clear_optimistic_pause_atomic();
                                            if let Ok(mut snap) = SHARED.write() {
                                                // When restarting the current track (`prev_pos > 3.0s`),
                                                // `pqi_id` stays the SAME — never arm `transition_from_pqi`
                                                // or callbacks for the restarted track get dropped for 2.2s!
                                                snap.transition_from_pqi = if is_prev_restart {
                                                    None
                                                } else {
                                                    snap.pqi_id
                                                };
                                                snap.cmd_in_flight = true;
                                                snap.pending_play_tracks = false;
                                                snap.pending_expectation = None;
                                                snap.cmd_epoch = cmd_ep;
                                                snap.resolved_epoch = 0;
                                                snap.settled_play_epoch = 0;
                                                snap.desired_playing = true;
                                                snap.audio_onset_watch_epoch = onset_ep;
                                                snap.play_btn_shows_pause = false;
                                                snap.seeking_in_flight = 0;
                                                snap.optimistic_seek_target = if is_prev_restart {
                                                    Some((
                                                        0.0,
                                                        Instant::now()
                                                            + Duration::from_millis(1200),
                                                    ))
                                                } else {
                                                    None
                                                };
                                                snap.optimistic_pause_until = None;
                                                snap.post_resume_resync_until = None;
                                                snap.anchor_pos_sec = 0.0;
                                                snap.anchor_instant = None;
                                                snap.track_started_at = Some(Instant::now());
                                                snap.awaiting_audio_onset = true;
                                                snap.onset_playing_confirmed_at = None;
                                                snap.scrubber_indeterminate = true;
                                                snap.can_be_positioned = false;
                                                snap.status = "Paused".to_string();
                                            }
                                            AGENT_STATE_SEQ.fetch_add(1, Ordering::Release);
                                            sess.grace_until =
                                                Instant::now() + Duration::from_secs(5);
                                            sess.exec_playback_cmd(sent_cmd_id, None)
                                        }
                                    }
                                    "next" => {
                                        if sess.cancel_pending_user_queue_next_with_rollback() > 0 {
                                            last_queue_backup = sess.last_queue.clone();
                                            if let Ok(snap) = SHARED.read() {
                                                shared_queue_backup = snap.queue_tracks.clone();
                                            }
                                        }
                                        let cmd_ep =
                                            PLAY_CMD_EPOCH.fetch_add(1, Ordering::AcqRel) + 1;
                                        let onset_ep =
                                            crate::audio_viz::reset_amp_agent_audio_onset();
                                        let direct_next_from_pending =
                                            resolve_direct_next_from_pending_queue(
                                                sess.pending_queue_later.as_ref(),
                                                &sess.last_queue,
                                                sess.last_queue_pos,
                                                &shared_queue_backup,
                                                prev_aid.as_deref(),
                                                prev_req_id.as_deref(),
                                                prev_lib_id.as_deref(),
                                                &sess.cloud_lib_id_cache,
                                            );
                                        if let Some((queue_clone, next_idx)) =
                                            direct_next_from_pending
                                        {
                                            // `pending_queue_later` still holds upcoming tracks that
                                            // have NOT been flushed into `AMPLibraryAgent` yet: play
                                            // the next track directly from the known queue instead of
                                            // cancelling `pending_queue_later` and sending `SkipNext`
                                            // to an empty agent queue!
                                            used_start_or_queue_play = true;
                                            let target = queue_clone[next_idx].clone();
                                            sent_cmd_name = "StartOrQueuePlayback";
                                            sent_cmd_id = sess.cmds.start_or_queue_playback;
                                            sent_params_summary = format!(
                                                "action=next_from_pending_queue, next_idx={next_idx}, req_id={}, adam_id={}, title='{}'",
                                                target.id,
                                                target.effective_adam_id(),
                                                target.name
                                            );
                                            clear_optimistic_pause_atomic();
                                            if let Ok(mut snap) = SHARED.write() {
                                                prev_snap_backup = Some(snap.clone());
                                                snap.transition_from_pqi = snap.pqi_id;
                                                snap.cmd_in_flight = true;
                                                snap.pending_play_tracks = true;
                                                snap.cmd_epoch = cmd_ep;
                                                snap.resolved_epoch = 0;
                                                snap.settled_play_epoch = 0;
                                                snap.desired_playing = true;
                                                snap.audio_onset_watch_epoch = onset_ep;
                                                snap.play_btn_shows_pause = false;
                                                snap.seeking_in_flight = 0;
                                                snap.optimistic_seek_target = None;
                                                snap.optimistic_pause_until = None;
                                                snap.post_resume_resync_until = None;
                                                snap.active = true;
                                                snap.status = "Paused".to_string();
                                                snap.requested_track_id = Some(target.id.clone());
                                                snap.requested_library_item_id = None;
                                                snap.adam_id = Some(target.effective_adam_id());
                                                snap.current_descriptor = None;
                                                snap.title = target.name.clone();
                                                snap.artist = target.artist_name.clone();
                                                snap.album = target.album_name.clone();
                                                snap.duration_sec = target.duration_sec;
                                                snap.artwork_url = target.artwork_url.clone();
                                                snap.audio_quality =
                                                    format_audio_traits_badge(&target.audio_traits);
                                                snap.anchor_pos_sec = 0.0;
                                                snap.anchor_instant = None;
                                                snap.track_started_at = Some(Instant::now());
                                                snap.awaiting_audio_onset = true;
                                                snap.onset_playing_confirmed_at = None;
                                                snap.scrubber_indeterminate = true;
                                                snap.can_be_positioned = false;
                                                snap.pending_expectation = Some(
                                                    PendingPlaybackExpectation::PlayTrack {
                                                        cmd_epoch: cmd_ep,
                                                        command_id: sent_cmd_id,
                                                        expected_adam_id: target.effective_adam_id(),
                                                        expected_requested_id: target.id.clone(),
                                                        expected_library_item_id: None,
                                                        expected_title: target.name.clone(),
                                                        expected_artist: target.artist_name.clone(),
                                                        sent_params_summary: sent_params_summary
                                                            .clone(),
                                                        sent_at: Instant::now(),
                                                    },
                                                );
                                                snap.recompute_current_stream_specs();
                                            }
                                            AGENT_STATE_SEQ.fetch_add(1, Ordering::Release);
                                            sess.start_or_queue_tracks_window(
                                                &queue_clone,
                                                next_idx,
                                                "play",
                                                cmd_ep,
                                                |lib_id| {
                                                    if let Ok(mut snap) = SHARED.write() {
                                                        snap.requested_library_item_id =
                                                            Some(lib_id.to_string());
                                                        if let Some(
                                                            PendingPlaybackExpectation::PlayTrack {
                                                                cmd_epoch,
                                                                expected_library_item_id,
                                                                ..
                                                            },
                                                        ) = snap.pending_expectation.as_mut()
                                                        {
                                                            if *cmd_epoch == cmd_ep {
                                                                *expected_library_item_id =
                                                                    Some(lib_id.to_string());
                                                            }
                                                        }
                                                    }
                                                },
                                            )
                                            .map(|started| started.response)
                                            .map_err(LibraryResolveError::into_message)
                                        } else {
                                            sess.cancel_pending_queue_later();
                                            sent_cmd_name = "SkipNext";
                                            sent_cmd_id = sess.cmds.skip_next;
                                            let active_q = if !sess.last_queue.is_empty() {
                                                &sess.last_queue
                                            } else {
                                                &shared_queue_backup
                                            };
                                            let adj = find_adjacent_queue_track(
                                                active_q,
                                                prev_aid.as_deref(),
                                                prev_req_id.as_deref(),
                                                "next",
                                            );
                                            let (has_adj, exp_next_title, exp_next_aid) = match adj {
                                                Some((t, a)) => (true, t, a),
                                                None => (false, String::new(), String::new()),
                                            };
                                            sent_params_summary = format!(
                                                "action=next, from_pos={prev_pos:.1}s, has_adjacent={has_adj}"
                                            );
                                            skip_arm_ctx = Some((
                                                cmd_ep,
                                                sent_cmd_id,
                                                "next".to_string(),
                                                prev_pqi,
                                                prev_aid.clone(),
                                                prev_title.clone(),
                                                prev_pos,
                                                has_adj,
                                                exp_next_title,
                                                exp_next_aid,
                                            ));
                                            clear_optimistic_pause_atomic();
                                            if let Ok(mut snap) = SHARED.write() {
                                                snap.transition_from_pqi = snap.pqi_id;
                                                snap.cmd_in_flight = true;
                                                snap.pending_play_tracks = false;
                                                snap.pending_expectation = None;
                                                snap.cmd_epoch = cmd_ep;
                                                snap.resolved_epoch = 0;
                                                snap.settled_play_epoch = 0;
                                                snap.desired_playing = true;
                                                snap.audio_onset_watch_epoch = onset_ep;
                                                snap.play_btn_shows_pause = false;
                                                snap.seeking_in_flight = 0;
                                                snap.optimistic_seek_target = None;
                                                snap.optimistic_pause_until = None;
                                                snap.post_resume_resync_until = None;
                                                snap.anchor_pos_sec = 0.0;
                                                snap.anchor_instant = None;
                                                snap.track_started_at = Some(Instant::now());
                                                snap.awaiting_audio_onset = true;
                                                snap.onset_playing_confirmed_at = None;
                                                snap.scrubber_indeterminate = true;
                                                snap.can_be_positioned = false;
                                                snap.status = "Paused".to_string();
                                            }
                                            AGENT_STATE_SEQ.fetch_add(1, Ordering::Release);
                                            sess.grace_until =
                                                Instant::now() + Duration::from_secs(5);
                                            sess.exec_playback_cmd(sent_cmd_id, None)
                                        }
                                    }
                                    "seek" => {
                                        let sec = value.unwrap_or(0.0).max(0.0);
                                        sent_params_summary = format!("currentTime={sec:.2}");
                                        clear_optimistic_pause_atomic();
                                        if let Ok(mut snap) = SHARED.write() {
                                            snap.seeking_in_flight =
                                                snap.seeking_in_flight.saturating_add(1);
                                            snap.anchor_pos_sec = sec;
                                            snap.anchor_instant = None;
                                            snap.optimistic_pause_until = None;
                                            snap.post_resume_resync_until = None;
                                            snap.optimistic_seek_target = Some((
                                                sec,
                                                Instant::now() + Duration::from_millis(2400),
                                            ));
                                        }
                                        let needs_wait = !SHARED
                                            .read()
                                            .map(|s| s.can_be_positioned)
                                            .unwrap_or(true)
                                            && Instant::now() < sess.grace_until;
                                        if needs_wait {
                                            sess.wait_until_player_seekable(2_400);
                                        }
                                        let seek_params = PlistValue::dict([(
                                            "currentTime",
                                            PlistValue::Real(sec),
                                        )]);
                                        let confirm_id = sess.cmds.set_position_with_confirmation;
                                        let r_confirm = sess.exec_playback_cmd(
                                            confirm_id,
                                            Some(seek_params.clone()),
                                        );
                                        match r_confirm {
                                            Ok(ref p)
                                                if p.get("err")
                                                    .and_then(PlistValue::as_i64)
                                                    .unwrap_or(0)
                                                    == 0 =>
                                            {
                                                sent_cmd_name = "SetPositionWithConfirmation";
                                                sent_cmd_id = confirm_id;
                                                r_confirm
                                            }
                                            _ => {
                                                sent_cmd_name = "SetPosition";
                                                sent_cmd_id = sess.cmds.set_position;
                                                sess.exec_playback_cmd(sent_cmd_id, Some(seek_params))
                                            }
                                        }
                                    }
                                    "volume" => {
                                        let vol = value.unwrap_or(0.75).clamp(0.0, 1.0);
                                        sent_cmd_name = "SetVolume";
                                        sent_cmd_id = sess.cmds.set_volume;
                                        sent_params_summary = format!("volume={vol:.3}");
                                        sess.exec_playback_cmd(
                                            sent_cmd_id,
                                            Some(PlistValue::dict([(
                                                "volume",
                                                PlistValue::Real(vol),
                                            )])),
                                        )
                                    }
                                    "shuffle" => {
                                        let on = value.unwrap_or(0.0) >= 0.5;
                                        DESIRED_SHUFFLE.store(on, Ordering::Release);
                                        let mode_str = if on { "tracks" } else { "off" };
                                        sent_cmd_name = "SetShuffleMode";
                                        sent_cmd_id = sess.cmds.set_shuffle_mode;
                                        sent_params_summary = format!("shuffle={mode_str}");
                                        sess.exec_playback_cmd(
                                            sent_cmd_id,
                                            Some(PlistValue::dict([(
                                                "shuffle",
                                                PlistValue::String(mode_str.to_string()),
                                            )])),
                                        )
                                    }
                                    "repeat" => {
                                        let mode = RepeatMode::from_u8(
                                            value.unwrap_or(0.0).round().clamp(0.0, 2.0) as u8,
                                        );
                                        DESIRED_REPEAT_MODE.store(mode.to_u8(), Ordering::Release);
                                        sent_cmd_name = "SetRepeatMode";
                                        sent_cmd_id = sess.cmds.set_repeat_mode;
                                        sent_params_summary = format!("repeat={}", mode.amp_str());
                                        sess.exec_playback_cmd(
                                            sent_cmd_id,
                                            Some(PlistValue::dict([(
                                                "repeat",
                                                PlistValue::String(mode.amp_str().to_string()),
                                            )])),
                                        )
                                    }
                                    other => Err(format!("未知播放控制动作: {other}")),
                                }
                            } else {
                                Err("播放服务尚未启动".to_string())
                            };

                            // Seamless auto-reconnect once if AMPLibraryAgent died/restarted externally
                            let mut reconnected_fresh = just_connected;
                            if res.is_err()
                                && !res.as_ref().is_err_and(|e| e == CLOUD_TRACK_UNSYNCED_ERROR)
                                && !just_connected
                                && matches!(
                                    effective_action,
                                    "play" | "pause" | "stop" | "prev" | "next" | "seek" | "volume"
                                )
                            {
                                // Drop old `AgentSession` cleanly via `Drop` (unregisters delegates,
                                // clears `ACTIVE_LIB_LOCK`, and releases COM proxy).
                                session = None;
                                if let Ok(mut fresh) = AgentSession::connect() {
                                    fresh.last_queue = last_queue_backup;
                                    reconnected_fresh = true;
                                    if action == "toggle" {
                                        effective_action = "play";
                                    }
                                    res = match effective_action {
                                        "play" | "next" | "prev" => {
                                            sent_cmd_name = "StartOrQueuePlayback";
                                            sent_cmd_id = fresh.cmds.start_or_queue_playback;
                                            let reconnect_q = if !fresh.last_queue.is_empty() {
                                                &fresh.last_queue
                                            } else {
                                                &shared_queue_backup
                                            };
                                            let (target_aid, target_req_id, target_pos) =
                                                resolve_reconnect_target_for_action(
                                                    reconnect_q,
                                                    effective_action,
                                                    prev_aid.as_deref(),
                                                    prev_req_id.as_deref(),
                                                    prev_lib_id.as_deref(),
                                                    prev_pos,
                                                    &fresh.cloud_lib_id_cache,
                                                );
                                            fresh.resume_queue_on_fresh_session(
                                                target_aid.as_deref(),
                                                target_req_id.as_deref(),
                                                target_pos,
                                            )
                                        }
                                        "pause" | "stop" => Ok(PlistValue::Null),
                                        "seek" => {
                                            sent_cmd_name = "StartOrQueuePlayback";
                                            sent_cmd_id = fresh.cmds.start_or_queue_playback;
                                            fresh.resume_queue_on_fresh_session(
                                                prev_aid.as_deref(),
                                                prev_req_id.as_deref(),
                                                value.unwrap_or(0.0).max(0.0),
                                            )
                                        }
                                        "volume" => {
                                            let vol = value.unwrap_or(0.75).clamp(0.0, 1.0);
                                            sent_cmd_name = "SetVolume";
                                            sent_cmd_id = fresh.cmds.set_volume;
                                            fresh.exec_playback_cmd(
                                                sent_cmd_id,
                                                Some(PlistValue::dict([(
                                                    "volume",
                                                    PlistValue::Real(vol),
                                                )])),
                                            )
                                        }
                                        _ => Err("未知播放控制动作".to_string()),
                                    };
                                    session = Some(fresh);
                                }
                            }

                            if matches!(effective_action, "next" | "prev") {
                                if let Ok(mut snap) = SHARED.write() {
                                    snap.cmd_in_flight = false;
                                }
                            }

                            match res {
                                Ok(resp) => {
                                    let err_code =
                                        resp.get("err").and_then(PlistValue::as_i64).unwrap_or(0);
                                    if err_code != 0 {
                                        let (exp_title, exp_aid) = skip_arm_ctx
                                            .as_ref()
                                            .map(|c| (c.8.clone(), c.9.clone()))
                                            .unwrap_or_else(|| {
                                                (
                                                    prev_title.clone(),
                                                    prev_aid.clone().unwrap_or_default(),
                                                )
                                            });
                                        let err_rec = if let Ok(mut snap) = SHARED.write() {
                                            if effective_action == "seek" {
                                                snap.seeking_in_flight =
                                                    snap.seeking_in_flight.saturating_sub(1);
                                            }
                                            if effective_action == "pause" {
                                                clear_optimistic_pause_atomic();
                                                snap.optimistic_pause_until = None;
                                            }
                                            if matches!(effective_action, "next" | "prev") {
                                                if let Some(saved) = prev_snap_backup.take() {
                                                    snap.active = saved.active;
                                                    snap.status = saved.status;
                                                    snap.adam_id = saved.adam_id;
                                                    snap.requested_track_id = saved.requested_track_id;
                                                    snap.requested_library_item_id =
                                                        saved.requested_library_item_id;
                                                    snap.pqi_id = saved.pqi_id;
                                                    snap.current_descriptor = saved.current_descriptor;
                                                    snap.title = saved.title;
                                                    snap.artist = saved.artist;
                                                    snap.album = saved.album;
                                                    snap.duration_sec = saved.duration_sec;
                                                    snap.artwork_url = saved.artwork_url;
                                                    snap.audio_quality = saved.audio_quality;
                                                    snap.desired_playing = saved.desired_playing;
                                                    snap.play_btn_shows_pause =
                                                        saved.play_btn_shows_pause;
                                                    snap.anchor_pos_sec = saved.anchor_pos_sec;
                                                    snap.anchor_instant = saved.anchor_instant;
                                                    snap.track_started_at = saved.track_started_at;
                                                    snap.awaiting_audio_onset =
                                                        saved.awaiting_audio_onset;
                                                    snap.onset_playing_confirmed_at =
                                                        saved.onset_playing_confirmed_at;
                                                    snap.scrubber_indeterminate =
                                                        saved.scrubber_indeterminate;
                                                    snap.can_be_positioned =
                                                        saved.can_be_positioned;
                                                    snap.audio_onset_watch_epoch =
                                                        saved.audio_onset_watch_epoch;
                                                    snap.stream_specs = saved.stream_specs;
                                                    snap.resolved_epoch =
                                                        saved.resolved_epoch.max(saved.cmd_epoch);
                                                    snap.settled_play_epoch =
                                                        saved.settled_play_epoch;
                                                } else {
                                                    snap.awaiting_audio_onset = false;
                                                    snap.onset_playing_confirmed_at = None;
                                                    snap.scrubber_indeterminate = false;
                                                }
                                                snap.cmd_in_flight = false;
                                                snap.pending_play_tracks = false;
                                                snap.transition_from_pqi = None;
                                                snap.pending_expectation = None;
                                            }
                                            Some(snap.record_command_error_mismatch(
                                                sent_cmd_name,
                                                sent_cmd_id,
                                                err_code,
                                                exp_title,
                                                exp_aid,
                                                sent_params_summary,
                                            ))
                                        } else {
                                            None
                                        };
                                        if let Some(rec) = err_rec {
                                            log_playback_mismatch(&rec);
                                        }
                                        AGENT_STATE_SEQ.fetch_add(1, Ordering::Release);
                                        crate::audio_viz::wake_registered_ui_window();
                                        let _ = reply.send(Err(format!(
                                            "AMPLibraryAgent 执行 {sent_cmd_name} ({sent_cmd_id}) 失败 (err={err_code})"
                                        )));
                                        continue;
                                    }

                                    if let Ok(mut snap) = SHARED.write() {
                                        match effective_action {
                                            "play" => {
                                                let has_playable_context = prev_active
                                                    || has_any_queue
                                                    || snap.active
                                                    || !snap.title.trim().is_empty()
                                                    || snap.pqi_id.is_some();
                                                if has_playable_context {
                                                    let already_advancing = snap.status == "Playing"
                                                        && snap.anchor_instant.is_some();
                                                    clear_optimistic_pause_atomic();
                                                    snap.desired_playing = true;
                                                    snap.play_btn_shows_pause = true;
                                                    snap.status = "Playing".to_string();
                                                    snap.active = true;
                                                    snap.optimistic_pause_until = None;
                                                    snap.post_resume_resync_until = Some(
                                                        Instant::now() + POST_RESUME_RESYNC_WINDOW,
                                                    );
                                                    if reconnected_fresh
                                                        || snap.anchor_pos_sec
                                                            > AUDIO_ONSET_MIN_ADVANCE_SEC
                                                        || (!snap.awaiting_audio_onset
                                                            && snap.can_be_positioned)
                                                    {
                                                        snap.awaiting_audio_onset = false;
                                                        snap.onset_playing_confirmed_at = None;
                                                        snap.scrubber_indeterminate = false;
                                                        if snap.resolved_epoch == 0 {
                                                            snap.resolved_epoch = snap
                                                                .cmd_epoch
                                                                .max(PLAY_CMD_EPOCH.load(Ordering::Acquire))
                                                                .max(1);
                                                        }
                                                    }
                                                    // Do NOT start wall-clock `anchor_instant` prematurely
                                                    // on Resume before `AMPLibraryAgent` confirms `Playing`:
                                                    // keep `anchor_instant` frozen (`None`) unless already
                                                    // confirmed advancing or fresh-reconnected, and snap
                                                    // with zero deadband on the first `Playing` callback!
                                                    if !already_advancing
                                                        && reconnected_fresh
                                                        && snap.anchor_instant.is_none()
                                                        && !snap.awaiting_audio_onset
                                                        && !snap.scrubber_indeterminate
                                                        && snap.seeking_in_flight == 0
                                                    {
                                                        snap.anchor_instant = Some(Instant::now());
                                                    }
                                                }
                                            }
                                            "pause" => {
                                                let cur = snap.current_position_sec();
                                                snap.desired_playing = false;
                                                snap.awaiting_audio_onset = false;
                                                snap.onset_playing_confirmed_at = None;
                                                snap.audio_onset_watch_epoch = 0;
                                                snap.anchor_pos_sec = cur;
                                                snap.anchor_instant = None;
                                                snap.play_btn_shows_pause = false;
                                                snap.status = "Paused".to_string();
                                                snap.post_resume_resync_until = None;
                                                if is_optimistic_pause_active_atomic()
                                                    || snap.optimistic_pause_until.is_some()
                                                {
                                                    arm_optimistic_pause_ms(
                                                        OPTIMISTIC_PAUSE_WINDOW_MS,
                                                    );
                                                    snap.optimistic_pause_until = Some(
                                                        Instant::now()
                                                            + Duration::from_millis(
                                                                OPTIMISTIC_PAUSE_WINDOW_MS,
                                                            ),
                                                    );
                                                }
                                                crate::audio_viz::clear_amp_agent_audio_onset_watch();
                                            }
                                            "stop" => {
                                                clear_optimistic_pause_atomic();
                                                snap.active = false;
                                                snap.desired_playing = false;
                                                snap.status = "Stopped".to_string();
                                                snap.anchor_pos_sec = 0.0;
                                                snap.anchor_instant = None;
                                                snap.awaiting_audio_onset = false;
                                                snap.onset_playing_confirmed_at = None;
                                                snap.audio_onset_watch_epoch = 0;
                                                snap.scrubber_indeterminate = false;
                                                snap.play_btn_shows_pause = false;
                                                snap.seeking_in_flight = 0;
                                                snap.optimistic_pause_until = None;
                                                snap.post_resume_resync_until = None;
                                                snap.settled_play_epoch = 0;
                                                snap.stream_specs = None;
                                                snap.pending_expectation = None;
                                                crate::audio_viz::clear_amp_agent_audio_onset_watch();
                                            }
                                            "seek" => {
                                                let sec = value.unwrap_or(0.0).max(0.0);
                                                clear_optimistic_pause_atomic();
                                                snap.seeking_in_flight =
                                                    snap.seeking_in_flight.saturating_sub(1);
                                                snap.awaiting_audio_onset = false;
                                                snap.onset_playing_confirmed_at = None;
                                                snap.scrubber_indeterminate = false;
                                                snap.optimistic_pause_until = None;
                                                snap.post_resume_resync_until = None;
                                                if snap.seeking_in_flight == 0 {
                                                    snap.optimistic_seek_target = None;
                                                    if snap.anchor_instant.is_none()
                                                        || (snap.current_position_sec() - sec).abs()
                                                            > 0.30
                                                    {
                                                        snap.anchor_pos_sec = sec;
                                                        snap.anchor_instant =
                                                            (snap.status == "Playing")
                                                                .then(Instant::now);
                                                    }
                                                }
                                            }
                                            "volume" => {
                                                snap.volume = value.unwrap_or(0.75).clamp(0.0, 1.0);
                                            }
                                            "next" | "prev" => {
                                                if reconnected_fresh {
                                                    snap.desired_playing = true;
                                                    snap.play_btn_shows_pause = true;
                                                    snap.awaiting_audio_onset = false;
                                                    snap.onset_playing_confirmed_at = None;
                                                    snap.scrubber_indeterminate = false;
                                                    snap.status = "Playing".to_string();
                                                    snap.anchor_instant = Some(Instant::now());
                                                    snap.pending_expectation = None;
                                                } else if let Some((
                                                    cmd_ep,
                                                    cmd_id,
                                                    skip_act,
                                                    from_pqi,
                                                    from_aid,
                                                    from_t,
                                                    from_p,
                                                    has_adj,
                                                    exp_next_t,
                                                    exp_next_a,
                                                )) = skip_arm_ctx.take()
                                                {
                                                    let still_same_track = (from_pqi.is_none()
                                                        || snap.pqi_id == from_pqi)
                                                        && (from_aid.is_none()
                                                            || snap.adam_id == from_aid);
                                                    if still_same_track && snap.cmd_epoch == cmd_ep
                                                    {
                                                        snap.pending_expectation = Some(
                                                            PendingPlaybackExpectation::SkipTrack {
                                                                cmd_epoch: cmd_ep,
                                                                action: skip_act,
                                                                command_id: cmd_id,
                                                                from_pqi,
                                                                from_adam_id: from_aid,
                                                                from_title: from_t,
                                                                from_pos_sec: from_p,
                                                                has_adjacent_track: has_adj,
                                                                expected_next_title: exp_next_t,
                                                                expected_next_adam_id: exp_next_a,
                                                                saw_backend_restart_pos: false,
                                                                sent_at: Instant::now(),
                                                            },
                                                        );
                                                    }
                                                }
                                            }
                                            _ => {}
                                        }
                                    }
                                    if effective_action == "shuffle" {
                                        if let Some(sess) = session.as_mut() {
                                            std::thread::sleep(Duration::from_millis(90));
                                            if let Ok(Some(live_q)) = sess.sync_queue_state_inner(true) {
                                                let mut rebuilt: Vec<AgentTrackInput> = Vec::new();
                                                if let Some(cur) = live_q.current {
                                                    rebuilt.push(cur);
                                                }
                                                rebuilt.extend(live_q.up_next);
                                                if !rebuilt.is_empty() {
                                                    sess.last_queue = rebuilt.clone();
                                                    sess.last_queue_pos = 0;
                                                    if let Ok(mut snap) = SHARED.write() {
                                                        snap.queue_tracks = rebuilt;
                                                    }
                                                }
                                            }
                                            last_queue_sync = Instant::now();
                                        }
                                    } else if matches!(effective_action, "next" | "prev")
                                        || reconnected_fresh
                                    {
                                        if let Some(sess) = session.as_mut() {
                                            std::thread::sleep(Duration::from_millis(140));
                                            let _ = sess.sync_queue_state();
                                            if matches!(effective_action, "next" | "prev") {
                                                let (
                                                    settled_active,
                                                    settled_status,
                                                    settled_play_btn,
                                                    settled_awaiting,
                                                ) = SHARED
                                                    .read()
                                                    .map(|s| {
                                                        (
                                                            s.active,
                                                            s.status.clone(),
                                                            s.play_btn_shows_pause,
                                                            s.awaiting_audio_onset,
                                                        )
                                                    })
                                                    .unwrap_or((false, String::new(), false, false));
                                                if should_send_play_after_skip(
                                                    was_paused_before_skip,
                                                    used_start_or_queue_play,
                                                    reconnected_fresh,
                                                    is_optimistic_pause_active_atomic(),
                                                    settled_active,
                                                    &settled_status,
                                                    settled_play_btn,
                                                    settled_awaiting,
                                                ) {
                                                    let _ = sess.exec_playback_cmd(
                                                        sess.cmds.play,
                                                        None,
                                                    );
                                                    if let Ok(mut snap) = SHARED.write() {
                                                        snap.desired_playing = true;
                                                        snap.post_resume_resync_until = Some(
                                                            Instant::now()
                                                                + POST_RESUME_RESYNC_WINDOW,
                                                        );
                                                    }
                                                }
                                            }
                                            sess.try_flush_all_pending_queues();
                                            last_queue_sync = Instant::now();
                                        }
                                        if reconnected_fresh
                                            && matches!(effective_action, "play" | "next" | "prev")
                                        {
                                            if let Ok(mut snap) = SHARED.write() {
                                                snap.desired_playing = true;
                                                snap.play_btn_shows_pause = true;
                                                snap.awaiting_audio_onset = false;
                                                snap.onset_playing_confirmed_at = None;
                                                snap.scrubber_indeterminate = false;
                                                snap.status = "Playing".to_string();
                                                if snap.anchor_instant.is_none() {
                                                    snap.anchor_instant = Some(Instant::now());
                                                }
                                            }
                                        }
                                    }
                                    let _ = try_complete_audio_onset_from_meter();
                                    AGENT_STATE_SEQ.fetch_add(1, Ordering::Release);
                                    let _ = reply.send(Ok(get_playback_state()));
                                }
                                Err(e) => {
                                    if effective_action == "seek" {
                                        if let Ok(mut snap) = SHARED.write() {
                                            snap.seeking_in_flight =
                                                snap.seeking_in_flight.saturating_sub(1);
                                            if snap.seeking_in_flight == 0
                                                && snap.status == "Playing"
                                                && !snap.awaiting_audio_onset
                                                && !snap.scrubber_indeterminate
                                                && snap.anchor_instant.is_none()
                                            {
                                                snap.anchor_instant = Some(Instant::now());
                                            }
                                        }
                                    } else if effective_action == "pause" {
                                        clear_optimistic_pause_atomic();
                                        if let Ok(mut snap) = SHARED.write() {
                                            snap.optimistic_pause_until = None;
                                        }
                                    } else if matches!(effective_action, "next" | "prev") {
                                        let was_seamless_prev = prev_snap_backup.is_some();
                                        if let Ok(mut snap) = SHARED.write() {
                                            if let Some(saved) = prev_snap_backup.take() {
                                                snap.active = saved.active;
                                                snap.status = saved.status;
                                                snap.adam_id = saved.adam_id;
                                                snap.requested_track_id = saved.requested_track_id;
                                                snap.requested_library_item_id =
                                                    saved.requested_library_item_id;
                                                snap.pqi_id = saved.pqi_id;
                                                snap.current_descriptor = saved.current_descriptor;
                                                snap.title = saved.title;
                                                snap.artist = saved.artist;
                                                snap.album = saved.album;
                                                snap.duration_sec = saved.duration_sec;
                                                snap.artwork_url = saved.artwork_url;
                                                snap.audio_quality = saved.audio_quality;
                                                snap.desired_playing = saved.desired_playing;
                                                snap.play_btn_shows_pause =
                                                    saved.play_btn_shows_pause;
                                                snap.anchor_pos_sec = saved.anchor_pos_sec;
                                                snap.anchor_instant = saved.anchor_instant;
                                                snap.track_started_at = saved.track_started_at;
                                                snap.awaiting_audio_onset =
                                                    saved.awaiting_audio_onset;
                                                snap.onset_playing_confirmed_at =
                                                    saved.onset_playing_confirmed_at;
                                                snap.scrubber_indeterminate =
                                                    saved.scrubber_indeterminate;
                                                snap.can_be_positioned = saved.can_be_positioned;
                                                snap.audio_onset_watch_epoch =
                                                    saved.audio_onset_watch_epoch;
                                                snap.stream_specs = saved.stream_specs;
                                                snap.resolved_epoch =
                                                    saved.resolved_epoch.max(saved.cmd_epoch);
                                                snap.settled_play_epoch = saved.settled_play_epoch;
                                            } else {
                                                snap.awaiting_audio_onset = false;
                                                snap.onset_playing_confirmed_at = None;
                                                snap.scrubber_indeterminate = false;
                                            }
                                            snap.cmd_in_flight = false;
                                            snap.pending_play_tracks = false;
                                            snap.transition_from_pqi = None;
                                            snap.pending_expectation = None;
                                        }
                                        if was_seamless_prev && e == CLOUD_TRACK_UNSYNCED_ERROR {
                                            if let Some(sess) = session.as_mut() {
                                                let _ = sess.sync_queue_state();
                                            }
                                        }
                                        AGENT_STATE_SEQ.fetch_add(1, Ordering::Release);
                                        crate::audio_viz::wake_registered_ui_window();
                                    }
                                    let _ = reply.send(Err(e));
                                }
                            }
                        }
                        Ok(WorkerCmd::SaveAgentLog {
                            folder,
                            filename,
                            reply,
                        }) => {
                            let Some(sess) = session.as_mut() else {
                                let _ = reply.send(Err("播放服务未连接".to_string()));
                                continue;
                            };
                            let res = (|| -> Result<String, String> {
                                let h_dir = rust_to_hstring(&folder)?;
                                let h_name = rust_to_hstring(&filename)?;
                                let mut op: *mut c_void = null_mut();
                                let hr = ((*(*sess.lib).lp_vtbl).save_agent_log_to_file_async)(
                                    sess.lib,
                                    h_dir,
                                    h_name,
                                    &mut op,
                                );
                                let _ = WindowsDeleteString(h_dir);
                                let _ = WindowsDeleteString(h_name);
                                if hr < 0 {
                                    return Err(format!(
                                        "SaveAgentLogToFileAsync 失败: 0x{:08X}",
                                        hr as u32
                                    ));
                                }
                                await_async_hstring(op, 10_000)
                            })();
                            let _ = reply.send(res);
                        }
                        Ok(WorkerCmd::GetLyrics {
                            adam_id,
                            connect_if_needed,
                            reply,
                        }) => {
                            let cached_hit = SHARED.read().ok().and_then(|s| {
                                s.agent_lyrics_cache.get(&adam_id).cloned().or_else(|| {
                                    if s.requested_track_id.as_deref() == Some(adam_id.as_str()) {
                                        s.adam_id
                                            .as_ref()
                                            .and_then(|aid| s.agent_lyrics_cache.get(aid).cloned())
                                    } else {
                                        None
                                    }
                                })
                            });
                            if let Some(hit) = cached_hit {
                                let _ = reply.send(Ok(Some(hit)));
                                continue;
                            }
                            if session.is_none() {
                                if !connect_if_needed {
                                    let _ = reply.send(Ok(None));
                                    continue;
                                }
                                match AgentSession::connect() {
                                    Ok(s) => session = Some(s),
                                    Err(e) => {
                                        let _ = reply.send(Err(e));
                                        continue;
                                    }
                                }
                            }
                            let Some(sess) = session.as_mut() else {
                                let _ = reply.send(Ok(None));
                                continue;
                            };

                            // Build exact `descriptor` for Command 5023 (`DoGetLyricsAsync@AMPPlaybackAgentShim`):
                            // Prefer the active queue item's descriptor when `storeAdamID` or `requested_track_id`
                            // (`i.xxxx`) matches `adam_id` (or when `adam_id` is non-numeric on an active item);
                            // otherwise construct a store song descriptor from `adam_id` (or resolved `s.adam_id`).
                            let is_numeric_req = adam_id.trim().bytes().all(|b| b.is_ascii_digit());
                            let maybe_desc = SHARED
                                .read()
                                .ok()
                                .and_then(|s| {
                                    let matches_active =
                                        s.adam_id.as_deref() == Some(adam_id.as_str())
                                            || s.requested_track_id.as_deref()
                                                == Some(adam_id.as_str())
                                            || (!is_numeric_req
                                                && s.active
                                                && s.current_descriptor.is_some());
                                    if matches_active {
                                        if let Some(d) = s.current_descriptor.clone() {
                                            return Some(d);
                                        }
                                        if let Some(resolved_i64) =
                                            s.adam_id.as_deref().and_then(|a| a.parse::<i64>().ok())
                                        {
                                            return Some(PlistValue::dict([
                                                (
                                                    "kind",
                                                    PlistValue::String("song".to_string()),
                                                ),
                                                (
                                                    "identifiers",
                                                    PlistValue::dict([(
                                                        "storeAdamID",
                                                        PlistValue::Int(resolved_i64),
                                                    )]),
                                                ),
                                            ]));
                                        }
                                    }
                                    None
                                })
                                .or_else(|| {
                                    let aid_i64 = adam_id.trim().parse::<i64>().ok()?;
                                    Some(PlistValue::dict([
                                        ("kind", PlistValue::String("song".to_string())),
                                        (
                                            "identifiers",
                                            PlistValue::dict([(
                                                "storeAdamID",
                                                PlistValue::Int(aid_i64),
                                            )]),
                                        ),
                                    ]))
                                });

                            let Some(desc) = maybe_desc else {
                                let _ = reply.send(Ok(None));
                                continue;
                            };

                            let app_ver = sess
                                .compat_report
                                .package_version
                                .map(|v| v.to_string())
                                .unwrap_or_else(|| {
                                    crate::amp_compat::RECOMMENDED_AM_PACKAGE_VERSION.to_string()
                                });
                            let ua_ver = sess
                                .compat_report
                                .agent_file_version
                                .map(|v| format!("{}.{}.{}", v.0, v.1, v.2))
                                .unwrap_or_else(|| "1.7.0".to_string());
                            let req_params = PlistValue::dict([
                                ("descriptor", desc),
                                ("lyricsSource", PlistValue::String("store".to_string())),
                                (
                                    "metrics",
                                    PlistValue::dict([
                                        ("AppVersion", PlistValue::String(app_ver)),
                                        (
                                            "AppUserAgentString",
                                            PlistValue::String(format!(
                                                "AMPWin/{ua_ver} (Windows; 10.0)"
                                            )),
                                        ),
                                    ]),
                                ),
                            ]);

                            match sess.exec_playback_cmd(sess.cmds.get_lyrics, Some(req_params)) {
                                Ok(resp) => {
                                    let err_code =
                                        resp.get("err").and_then(PlistValue::as_i64).unwrap_or(0);
                                    if err_code != 0 {
                                        let _ = reply.send(Ok(None));
                                        continue;
                                    }
                                    let rdict = resp.get("responseDict").unwrap_or(&resp);
                                    let ldict = rdict.get("lyricsInfo").unwrap_or(rdict);
                                    let st_str = ldict
                                        .get("lyricsState")
                                        .or_else(|| rdict.get("lyricsState"))
                                        .and_then(PlistValue::as_str)
                                        .unwrap_or("");
                                    let body_opt = ldict
                                        .get("lyrics")
                                        .or_else(|| rdict.get("lyrics"))
                                        .and_then(PlistValue::as_str)
                                        .map(|s| s.trim().to_string())
                                        .filter(|s| !s.is_empty());

                                    if let Some(body) = body_opt {
                                        let is_ttml = st_str.eq_ignore_ascii_case("ttml")
                                            || body.contains("<tt");
                                        if let Ok(mut snap) = SHARED.write() {
                                            snap.cache_lyrics_bounded(
                                                adam_id.clone(),
                                                body.clone(),
                                                is_ttml,
                                            );
                                            if snap.requested_track_id.as_deref()
                                                == Some(adam_id.as_str())
                                            {
                                                if let Some(resolved_aid) = snap.adam_id.clone() {
                                                    if resolved_aid != adam_id {
                                                        snap.cache_lyrics_bounded(
                                                            resolved_aid,
                                                            body.clone(),
                                                            is_ttml,
                                                        );
                                                    }
                                                }
                                            }
                                        }
                                        let _ = reply.send(Ok(Some((body, is_ttml))));
                                    } else {
                                        let _ = reply.send(Ok(None));
                                    }
                                }
                                Err(_) => {
                                    let _ = reply.send(Ok(None));
                                }
                            }
                        }
                        Ok(WorkerCmd::InspectCommandTable {
                            connect_if_needed,
                            reply,
                        }) => {
                            if session.is_none() && connect_if_needed {
                                match AgentSession::connect() {
                                    Ok(s) => session = Some(s),
                                    Err(e) => {
                                        let _ = reply.send(Err(e));
                                        continue;
                                    }
                                }
                            }
                            if let Some(sess) = session.as_mut() {
                                let (mut report, full_cmds) =
                                    crate::amp_compat::resolve_compat_report_for_pid(sess.agent_pid);
                                sess.run_live_compat_probes(&mut report);
                                sess.cmds = report.cmd_table;
                                sess.compat_report = report.clone();
                                if let Ok(mut snap) = SHARED.write() {
                                    snap.compat_report = Some(report.clone());
                                }
                                crate::amp_compat::dump_command_table_to_log(
                                    &report,
                                    full_cmds.as_ref(),
                                );
                                AGENT_STATE_SEQ.fetch_add(1, Ordering::Release);
                                let _ = reply.send(Ok(report));
                            } else {
                                let (report, full_cmds) =
                                    crate::amp_compat::resolve_compat_report_for_pid(None);
                                if let Ok(mut snap) = SHARED.write() {
                                    snap.compat_report = Some(report.clone());
                                }
                                crate::amp_compat::dump_command_table_to_log(
                                    &report,
                                    full_cmds.as_ref(),
                                );
                                AGENT_STATE_SEQ.fetch_add(1, Ordering::Release);
                                let _ = reply.send(Ok(report));
                            }
                        }
                        Ok(WorkerCmd::Disconnect { reply }) => {
                            if let Some(sess) = session.take() {
                                sess.shutdown();
                            }
                            let _ = reply.send(Ok(()));
                        }
                        #[cfg(test)]
                        Ok(WorkerCmd::QueryLiveQueueSections { reply }) => {
                            let res = if let Some(sess) = session.as_mut() {
                                query_live_queue_sections(sess)
                            } else {
                                Err("播放服务未连接".to_string())
                            };
                            let _ = reply.send(res);
                        }
                        Err(mpsc::RecvTimeoutError::Timeout) => {
                            let _ = try_complete_audio_onset_from_meter();
                            let has_pending_queue_work = session
                                .as_ref()
                                .is_some_and(AgentSession::has_any_pending_queue_work);
                            let (is_active, need_fast_sync, skip_watch_due) = SHARED
                                .read()
                                .map(|s| {
                                    let due = matches!(
                                        s.pending_expectation,
                                        Some(PendingPlaybackExpectation::SkipTrack { sent_at, .. })
                                            if sent_at.elapsed() >= SKIP_NOOP_DETECT_DELAY
                                    );
                                    (
                                        s.active,
                                        s.active
                                            && (s.pending_play_tracks
                                                || s.pqi_id.is_none()
                                                || has_pending_queue_work
                                                || matches!(
                                                    s.pending_expectation,
                                                    Some(PendingPlaybackExpectation::PlayTrack { .. })
                                                )),
                                        due,
                                    )
                                })
                                .unwrap_or((false, false, false));
                            let fast_sync_interval = if has_pending_queue_work {
                                Duration::from_millis(160)
                            } else {
                                Duration::from_millis(320)
                            };
                            if is_active
                                && (skip_watch_due
                                    || last_queue_sync.elapsed() >= Duration::from_millis(900)
                                    || (need_fast_sync
                                        && last_queue_sync.elapsed() >= fast_sync_interval))
                            {
                                last_queue_sync = Instant::now();
                                if let Some(sess) = session.as_mut() {
                                    if sess.sync_queue_state().is_err() {
                                        session = None;
                                        LAST_KNOWN_CONNECTED.store(false, Ordering::Release);
                                        LAST_KNOWN_ACTIVE.store(false, Ordering::Release);
                                        if let Ok(mut snap) = SHARED.write() {
                                            snap.connected = false;
                                            snap.active = false;
                                            snap.desired_playing = false;
                                            snap.awaiting_audio_onset = false;
                                            snap.onset_playing_confirmed_at = None;
                                            snap.audio_onset_watch_epoch = 0;
                                            snap.status = "Stopped".to_string();
                                            snap.settled_play_epoch = 0;
                                            snap.pending_expectation = None;
                                        }
                                        crate::audio_viz::clear_amp_agent_audio_onset_watch();
                                    }
                                }
                            }
                            if let Some(sess) = session.as_mut() {
                                sess.try_flush_all_pending_queues();
                            }
                            let skip_mismatch = SHARED
                                .write()
                                .ok()
                                .and_then(|mut snap| snap.evaluate_skip_noop(Instant::now()));
                            if let Some(rec) = skip_mismatch {
                                log_playback_mismatch(&rec);
                                AGENT_STATE_SEQ.fetch_add(1, Ordering::Release);
                                crate::audio_viz::wake_registered_ui_window();
                            }
                        }
                        Err(mpsc::RecvTimeoutError::Disconnected) => {
                            if let Some(sess) = session.take() {
                                sess.shutdown();
                            }
                            break;
                        }
                    }
                }
            })
            .map_err(|e| format!("启动播放服务工作线程失败: {e}"))?;

        *guard = Some((worker_gen, tx.clone()));
        Ok((worker_gen, tx))
    }

    fn send_to_worker(cmd: WorkerCmd) -> Result<(), String> {
        let (gen1, tx1) = get_worker_sender_with_gen()?;
        match tx1.send(cmd) {
            Ok(()) => Ok(()),
            Err(mpsc::SendError(cmd_back)) => {
                crate::logger::warn(
                    "AMAgent",
                    "播放服务工作线程通道已失效，正在自动清理并重建工作线程",
                );
                clear_worker_tx_if_gen(gen1);
                let (_gen2, tx2) = get_worker_sender_with_gen()?;
                tx2.send(cmd_back)
                    .map_err(|_| "播放服务工作线程已停止".to_string())
            }
        }
    }

    pub fn is_agent_active() -> bool {
        match SHARED.try_read() {
            Ok(s) => {
                LAST_KNOWN_ACTIVE.store(s.active, Ordering::Release);
                s.active
            }
            Err(TryLockError::WouldBlock) => LAST_KNOWN_ACTIVE.load(Ordering::Acquire),
            Err(TryLockError::Poisoned(p)) => {
                report_shared_poison_once("is_agent_active");
                let active = p.into_inner().active;
                LAST_KNOWN_ACTIVE.store(active, Ordering::Release);
                active
            }
        }
    }

    pub fn is_agent_connected() -> bool {
        match SHARED.try_read() {
            Ok(s) => {
                LAST_KNOWN_CONNECTED.store(s.connected, Ordering::Release);
                s.connected
            }
            Err(TryLockError::WouldBlock) => LAST_KNOWN_CONNECTED.load(Ordering::Acquire),
            Err(TryLockError::Poisoned(p)) => {
                report_shared_poison_once("is_agent_connected");
                let connected = p.into_inner().connected;
                LAST_KNOWN_CONNECTED.store(connected, Ordering::Release);
                connected
            }
        }
    }

    pub fn get_playback_state() -> SmtcState {
        match SHARED.try_read() {
            Ok(s) => {
                LAST_KNOWN_ACTIVE.store(s.active, Ordering::Release);
                LAST_KNOWN_CONNECTED.store(s.connected, Ordering::Release);
                let state = s.to_smtc_state();
                TL_PLAYBACK_STATE_CACHE.with(|c| *c.borrow_mut() = state.clone());
                state
            }
            Err(TryLockError::WouldBlock) => {
                TL_PLAYBACK_STATE_CACHE.with(|c| c.borrow().clone())
            }
            Err(TryLockError::Poisoned(p)) => {
                report_shared_poison_once("get_playback_state");
                let s = p.into_inner();
                let state = s.to_smtc_state();
                TL_PLAYBACK_STATE_CACHE.with(|c| *c.borrow_mut() = state.clone());
                state
            }
        }
    }

    pub fn get_agent_status() -> AgentStatus {
        let apple_music_ui_running = !list_matching_pids("AppleMusic.exe").is_empty();
        let live_agent_pid = list_matching_pids("AMPLibraryAgent.exe").into_iter().next();
        match SHARED.try_read() {
            Ok(snap) => {
                LAST_KNOWN_CONNECTED.store(snap.connected, Ordering::Release);
                let cached = (
                    snap.connected,
                    snap.agent_pid,
                    snap.client_id,
                    snap.state_code,
                    snap.volume,
                );
                TL_AGENT_STATUS_SNAP.with(|c| *c.borrow_mut() = cached);
                AgentStatus {
                    connected: snap.connected,
                    agent_pid: snap.agent_pid.or(live_agent_pid),
                    apple_music_ui_running,
                    client_id: snap.client_id,
                    state_code: snap.state_code,
                    volume: snap.volume,
                }
            }
            Err(TryLockError::WouldBlock) => {
                let (connected, agent_pid, client_id, state_code, volume) =
                    TL_AGENT_STATUS_SNAP.with(|c| *c.borrow());
                AgentStatus {
                    connected,
                    agent_pid: agent_pid.or(live_agent_pid),
                    apple_music_ui_running,
                    client_id,
                    state_code,
                    volume,
                }
            }
            Err(TryLockError::Poisoned(p)) => {
                report_shared_poison_once("get_agent_status");
                let snap = p.into_inner();
                let cached = (
                    snap.connected,
                    snap.agent_pid,
                    snap.client_id,
                    snap.state_code,
                    snap.volume,
                );
                TL_AGENT_STATUS_SNAP.with(|c| *c.borrow_mut() = cached);
                AgentStatus {
                    connected: snap.connected,
                    agent_pid: snap.agent_pid.or(live_agent_pid),
                    apple_music_ui_running,
                    client_id: snap.client_id,
                    state_code: snap.state_code,
                    volume: snap.volume,
                }
            }
        }
    }

    pub fn ensure_agent_connected() -> Result<AgentStatus, String> {
        let (r_tx, r_rx) = mpsc::sync_channel(1);
        send_to_worker(WorkerCmd::EnsureConnected { reply: r_tx })?;
        r_rx.recv_timeout(Duration::from_secs(25))
            .map_err(|_| "初始化 AMPLibraryAgent 超时".to_string())?
    }

    pub fn get_audio_prefs(connect_if_needed: bool) -> Result<AudioPrefs, String> {
        if !connect_if_needed && !is_agent_connected() {
            return Ok(SHARED.read().map(|s| s.prefs.clone()).unwrap_or_default());
        }
        let (r_tx, r_rx) = mpsc::sync_channel(1);
        send_to_worker(WorkerCmd::GetPrefs { reply: r_tx })?;
        r_rx.recv_timeout(Duration::from_secs(20))
            .map_err(|_| "读取音质配置超时".to_string())?
    }

    pub fn set_audio_prefs(prefs: AudioPrefs) -> Result<AudioPrefs, String> {
        let (r_tx, r_rx) = mpsc::sync_channel(1);
        send_to_worker(WorkerCmd::SetPrefs {
            prefs,
            reply: r_tx,
        })?;
        r_rx.recv_timeout(Duration::from_secs(20))
            .map_err(|_| "保存音质配置超时".to_string())?
    }

    pub fn control_downloads_queue(pause: bool) -> Result<(), String> {
        let (r_tx, r_rx) = mpsc::sync_channel(1);
        send_to_worker(WorkerCmd::DownloadQueueAction {
            pause,
            reply: r_tx,
        })?;
        r_rx.recv_timeout(Duration::from_secs(15))
            .map_err(|_| "控制离线下载队列超时".to_string())?
    }

    pub fn play_tracks(
        tracks: Vec<AgentTrackInput>,
        start_index: usize,
    ) -> Result<SmtcState, String> {
        let _guard = enter_play_cmd_in_flight();
        let (r_tx, r_rx) = mpsc::sync_channel(1);
        send_to_worker(WorkerCmd::PlayTracks {
            tracks,
            start_index,
            reply: r_tx,
        })?;
        r_rx.recv_timeout(Duration::from_secs(25))
            .map_err(|_| "发送播放指令超时".to_string())?
    }

    pub fn queue_next_track(track: AgentTrackInput) -> Result<SmtcState, String> {
        let (r_tx, r_rx) = mpsc::sync_channel(1);
        send_to_worker(WorkerCmd::QueueNext { track, reply: r_tx })?;
        r_rx.recv_timeout(Duration::from_secs(25))
            .map_err(|_| "发送下一首播放指令超时".to_string())?
    }

    pub fn set_shuffle_mode(enabled: bool) -> Result<SmtcState, String> {
        set_desired_shuffle(enabled);
        control("shuffle", Some(if enabled { 1.0 } else { 0.0 }))
    }

    pub fn set_repeat_mode(mode: RepeatMode) -> Result<SmtcState, String> {
        set_desired_repeat_mode(mode);
        control("repeat", Some(mode.to_u8() as f64))
    }

    pub fn control(action: &str, value: Option<f64>) -> Result<SmtcState, String> {
        validate_control_value(action, value)?;
        // Fast-path disconnected/idle checks so idle clicks never wake/spawn `AMPLibraryAgent`
        // or kill `AppleMusic.exe`.
        let (connected, active, has_queue) = match SHARED.read() {
            Ok(s) => (s.connected, s.active, !s.queue_tracks.is_empty()),
            Err(p) => {
                report_shared_poison_once("control::preflight");
                let s = p.into_inner();
                (s.connected, s.active, !s.queue_tracks.is_empty())
            }
        };
        if !connected {
            match decide_idle_control(action, false, active, has_queue) {
                IdleControlDecision::NoOpReturnState => {
                    return Ok(get_playback_state());
                }
                IdleControlDecision::UpdateLocalVolumeOnly => {
                    let vol = value.unwrap_or(0.75).clamp(0.0, 1.0);
                    match SHARED.write() {
                        Ok(mut snap) => snap.volume = vol,
                        Err(p) => {
                            report_shared_poison_once("control::local_volume");
                            p.into_inner().volume = vol;
                        }
                    }
                    bump_state_seq();
                    return Ok(get_playback_state());
                }
                IdleControlDecision::Proceed => {}
            }
        }
        let _guard = matches!(action, "next" | "prev").then(enter_play_cmd_in_flight);
        let (r_tx, r_rx) = mpsc::sync_channel(1);
        send_to_worker(WorkerCmd::Control {
            action: action.to_string(),
            value,
            reply: r_tx,
        })?;
        r_rx.recv_timeout(Duration::from_secs(15))
            .map_err(|_| "执行播放控制指令超时".to_string())?
    }

    /// Immediately freezes the lock-free playhead anchor on the UI thread when the user pauses,
    /// preventing 60-240Hz `get_live_agent_playhead_ext` frames from advancing ahead of the
    /// actual pause timestamp and suppressing stale in-flight `Playing` COM callbacks during
    /// the ~550ms async pause IPC window.
    pub fn notify_optimistic_pause() {
        let mut bumped = false;
        match SHARED.try_write() {
            Ok(mut snap) => {
                if snap.active && snap.status == "Playing" {
                    let frozen = snap.current_position_sec();
                    snap.anchor_pos_sec = frozen;
                    snap.anchor_instant = None;
                    snap.status = "Paused".to_string();
                    snap.desired_playing = false;
                    snap.play_btn_shows_pause = false;
                    snap.post_resume_resync_until = None;
                    arm_optimistic_pause_ms(OPTIMISTIC_PAUSE_WINDOW_MS);
                    snap.optimistic_pause_until =
                        Some(Instant::now() + Duration::from_millis(OPTIMISTIC_PAUSE_WINDOW_MS));
                    bumped = true;
                }
            }
            Err(TryLockError::WouldBlock) => {
                if LAST_KNOWN_ACTIVE.load(Ordering::Acquire) {
                    arm_optimistic_pause_ms(OPTIMISTIC_PAUSE_WINDOW_MS);
                }
            }
            Err(TryLockError::Poisoned(p)) => {
                report_shared_poison_once("notify_optimistic_pause");
                let mut snap = p.into_inner();
                if snap.active && snap.status == "Playing" {
                    let frozen = snap.current_position_sec();
                    snap.anchor_pos_sec = frozen;
                    snap.anchor_instant = None;
                    snap.status = "Paused".to_string();
                    snap.desired_playing = false;
                    snap.play_btn_shows_pause = false;
                    snap.post_resume_resync_until = None;
                    arm_optimistic_pause_ms(OPTIMISTIC_PAUSE_WINDOW_MS);
                    snap.optimistic_pause_until =
                        Some(Instant::now() + Duration::from_millis(OPTIMISTIC_PAUSE_WINDOW_MS));
                    bumped = true;
                }
            }
        }
        if bumped {
            bump_state_seq();
        }
    }

    pub fn clear_optimistic_pause() {
        // Lock-free atomic clear guarantees rapid Pause->Play NEVER drops the clear under SHARED contention!
        clear_optimistic_pause_atomic();
        match SHARED.try_write() {
            Ok(mut snap) => {
                snap.optimistic_pause_until = None;
            }
            Err(TryLockError::WouldBlock) => {}
            Err(TryLockError::Poisoned(p)) => {
                report_shared_poison_once("clear_optimistic_pause");
                p.into_inner().optimistic_pause_until = None;
            }
        }
    }

    pub fn save_agent_log(folder: &str, filename: &str) -> Result<String, String> {
        let (r_tx, r_rx) = mpsc::sync_channel(1);
        send_to_worker(WorkerCmd::SaveAgentLog {
            folder: folder.to_string(),
            filename: filename.to_string(),
            reply: r_tx,
        })?;
        r_rx.recv_timeout(Duration::from_secs(12))
            .map_err(|_| "导出诊断日志超时".to_string())?
    }

    /// Queries official Apple Music store TTML syllable-synced lyrics directly via `AMPLibraryAgent`
    /// Command 5023 (`GetLyrics` -> `bag://musicSubscription/ttmlLyrics`) using the user's native
    /// signed-in desktop Apple Music session — works with ZERO manual `Media-User-Token`!
    pub fn get_store_lyrics_via_agent(
        adam_id: &str,
        connect_if_needed: bool,
    ) -> Result<Option<(String, bool)>, String> {
        let clean_id = adam_id.trim();
        if clean_id.is_empty() {
            return Ok(None);
        }
        let check_cache = || -> Option<(String, bool)> {
            SHARED.read().ok().and_then(|s| {
                s.agent_lyrics_cache.get(clean_id).cloned().or_else(|| {
                    if s.requested_track_id.as_deref() == Some(clean_id) {
                        s.adam_id
                            .as_ref()
                            .and_then(|aid| s.agent_lyrics_cache.get(aid).cloned())
                    } else {
                        None
                    }
                })
            })
        };
        if let Some(hit) = check_cache() {
            return Ok(Some(hit));
        }

        let is_numeric_aid = clean_id.bytes().all(|b| b.is_ascii_digit());
        let recent_play_intent = || -> bool {
            let last_ms = LAST_PLAY_INTENT_MS.load(Ordering::Acquire);
            last_ms > 0 && mono_ms_now().saturating_sub(last_ms) < 2_200
        };
        let play_in_flight =
            || PLAY_CMD_IN_FLIGHT_COUNT.load(Ordering::Acquire) > 0 || recent_play_intent();

        if !connect_if_needed && !is_agent_connected() && !play_in_flight() {
            return Ok(None);
        }

        // Wait up to 850ms when cold-start `PlayTracks` is connecting or resolving an `i.xxxx` descriptor
        // so `GetLyrics` never races ahead of `PlayTracks` or hangs UI lyrics startup!
        let wait_start = Instant::now();
        while wait_start.elapsed() < Duration::from_millis(850) {
            if let Some(hit) = check_cache() {
                return Ok(Some(hit));
            }
            let connected = is_agent_connected();
            let in_flight = PLAY_CMD_IN_FLIGHT_COUNT.load(Ordering::Acquire) > 0;
            if is_numeric_aid {
                if connected && !in_flight {
                    break;
                }
                if !in_flight && !recent_play_intent() {
                    break;
                }
            } else {
                let has_active_desc = SHARED
                    .read()
                    .ok()
                    .is_some_and(|s| s.active && (s.current_descriptor.is_some() || s.adam_id.as_deref().is_some_and(|a| a.bytes().all(|b| b.is_ascii_digit()))));
                if connected && has_active_desc && !in_flight {
                    break;
                }
                if !in_flight && !recent_play_intent() {
                    break;
                }
            }
            std::thread::sleep(Duration::from_millis(35));
        }

        if let Some(hit) = check_cache() {
            return Ok(Some(hit));
        }
        if !connect_if_needed && !is_agent_connected() {
            return Ok(None);
        }
        let (r_tx, r_rx) = mpsc::sync_channel(1);
        send_to_worker(WorkerCmd::GetLyrics {
            adam_id: clean_id.to_string(),
            connect_if_needed,
            reply: r_tx,
        })?;
        r_rx.recv_timeout(Duration::from_secs(9))
            .map_err(|_| "获取 Apple Music 歌词超时".to_string())?
    }

    pub fn inspect_and_log_command_table(
        connect_if_needed: bool,
    ) -> Result<crate::amp_compat::AmpCompatReport, String> {
        if !connect_if_needed && !is_agent_connected() {
            let (report, full_cmds) = crate::amp_compat::resolve_compat_report_for_pid(None);
            if let Ok(mut snap) = SHARED.write() {
                snap.compat_report = Some(report.clone());
            }
            crate::amp_compat::dump_command_table_to_log(&report, full_cmds.as_ref());
            AGENT_STATE_SEQ.fetch_add(1, Ordering::Release);
            return Ok(report);
        }
        let (r_tx, r_rx) = mpsc::sync_channel(1);
        send_to_worker(WorkerCmd::InspectCommandTable {
            connect_if_needed,
            reply: r_tx,
        })?;
        r_rx.recv_timeout(Duration::from_secs(25))
            .map_err(|_| "检测 AMPLibraryAgent 命令表超时".to_string())?
    }

    pub fn disconnect_agent() -> Result<(), String> {
        let maybe_tx = {
            let guard = WORKER_TX.lock().unwrap_or_else(|poisoned| {
                report_worker_tx_poison_once("disconnect_agent");
                poisoned.into_inner()
            });
            guard.clone()
        };
        let Some((worker_gen, tx)) = maybe_tx else {
            return Ok(());
        };
        let (r_tx, r_rx) = mpsc::sync_channel(1);
        if tx.send(WorkerCmd::Disconnect { reply: r_tx }).is_ok() {
            let _ = r_rx.recv_timeout(Duration::from_secs(5));
        } else {
            clear_worker_tx_if_gen(worker_gen);
        }
        Ok(())
    }

    #[cfg(test)]
    pub(super) fn test_query_live_queue_sections(
    ) -> Result<(Option<LiveQueueItemSnapshot>, Vec<LiveQueueItemSnapshot>), String> {
        let (r_tx, r_rx) = mpsc::sync_channel(1);
        send_to_worker(WorkerCmd::QueryLiveQueueSections { reply: r_tx })?;
        r_rx.recv_timeout(Duration::from_secs(10))
            .map_err(|_| "查询实时播放队列超时".to_string())?
    }

    #[cfg(test)]
    pub(super) fn live_resolve_cloud_library_items_readonly(
        items: &[(&str, Option<&str>)],
    ) -> Result<(Option<u64>, HashMap<String, String>), String> {
        unsafe {
            let _com_guard = init_com_and_security();
            let mut sess = AgentSession::connect()?;
            let dbid = sess.library_dbid;
            let resolved = sess.resolve_cloud_library_item_ids(items);
            sess.shutdown();
            Ok((dbid, resolved))
        }
    }

    #[cfg(test)]
    #[derive(Debug)]
    #[allow(dead_code)]
    pub(super) struct LiveQueueItemSnapshot {
        pub section_kind: String,
        pub pqi_id: Option<u64>,
        pub line1: String,
        pub line2: String,
        pub primary_id: Option<String>,
        pub cloud_id: Option<String>,
        pub library_item_id: Option<String>,
    }

    #[cfg(test)]
    #[derive(Debug)]
    pub(super) struct LivePlayVerifyStep {
        pub requested_id: String,
        pub resolved_library_item_id: Option<String>,
        pub play_err: i64,
        pub queue_later_errs: Vec<(&'static str, usize, i64)>,
        pub current: Option<LiveQueueItemSnapshot>,
        pub up_next: Vec<LiveQueueItemSnapshot>,
    }

    #[cfg(test)]
    fn parse_live_queue_item(section_kind: &str, item: &PlistValue) -> LiveQueueItemSnapshot {
        let pqi_id = item.get("pqiID").and_then(PlistValue::as_u64);
        let line1 = item
            .get("line1")
            .and_then(PlistValue::as_str)
            .unwrap_or_default()
            .to_string();
        let line2 = item
            .get("line2")
            .and_then(PlistValue::as_str)
            .unwrap_or_default()
            .to_string();
        let ids = extract_track_identities_from_desc(item.get("descriptor"));
        LiveQueueItemSnapshot {
            section_kind: section_kind.to_string(),
            pqi_id,
            line1,
            line2,
            primary_id: ids.primary_id,
            cloud_id: ids.cloud_universal_id,
            library_item_id: ids.library_item_id,
        }
    }

    #[cfg(test)]
    unsafe fn query_live_queue_sections(
        sess: &mut AgentSession,
    ) -> Result<(Option<LiveQueueItemSnapshot>, Vec<LiveQueueItemSnapshot>), String> {
        let resp = sess.exec_playback_cmd(sess.cmds.get_play_queue_state, None)?;
        let err = resp.get("err").and_then(PlistValue::as_i64).unwrap_or(0);
        if err != 0 {
            return Err(format!("GetPlayQueueState 返回 err={err}"));
        }
        let mut current = None;
        let mut up_next = Vec::new();
        if let Some(sections) = resp
            .get("responseDict")
            .and_then(|d| d.get("Sections"))
            .and_then(PlistValue::as_array)
        {
            for sec in sections {
                let kind = sec.get("kind").and_then(PlistValue::as_str).unwrap_or("");
                let items = sec
                    .get("items")
                    .and_then(PlistValue::as_array)
                    .unwrap_or(&[]);
                if kind == "current" {
                    current = items.first().map(|it| parse_live_queue_item(kind, it));
                } else if matches!(
                    kind,
                    "manual" | "main" | "upNext" | "next" | "queued" | "upcoming"
                ) {
                    up_next.extend(items.iter().map(|it| parse_live_queue_item(kind, it)));
                }
            }
        }
        Ok((current, up_next))
    }

    #[cfg(test)]
    pub(super) fn live_play_uploaded_cloud_library_verify(
        tracks: &[AgentTrackInput],
        steps: &[(usize, &str)],
    ) -> Result<Vec<LivePlayVerifyStep>, String> {
        struct SilentSessionGuard {
            sess: Option<AgentSession>,
            prev_vol: f64,
        }
        impl Drop for SilentSessionGuard {
            fn drop(&mut self) {
                unsafe {
                    if let Some(mut sess) = self.sess.take() {
                        let _ = sess.exec_playback_cmd(sess.cmds.stop, None);
                        let _ = sess.exec_playback_cmd(
                            sess.cmds.set_volume,
                            Some(PlistValue::dict([(
                                "volume",
                                PlistValue::Real(self.prev_vol.clamp(0.0, 1.0)),
                            )])),
                        );
                        sess.shutdown();
                    }
                }
                set_saved_volume(self.prev_vol);
            }
        }

        unsafe {
            let _com_guard = init_com_and_security();
            let prev_vol = get_saved_volume();
            // Mute BEFORE connect so `AgentSession::connect()` sets 0.0 immediately!
            set_saved_volume(0.0);
            let mut guard = SilentSessionGuard {
                sess: Some(AgentSession::connect()?),
                prev_vol,
            };
            let sess = guard.sess.as_mut().expect("session present");
            let vol_resp = sess.exec_playback_cmd(
                sess.cmds.set_volume,
                Some(PlistValue::dict([("volume", PlistValue::Real(0.0))])),
            )?;
            let vol_err = vol_resp.get("err").and_then(PlistValue::as_i64).unwrap_or(0);
            if vol_err != 0 {
                return Err(format!("SetVolume(0.0) 返回 err={vol_err}"));
            }

            let mut results = Vec::with_capacity(steps.len());
            for &(start_idx, expected_title_substr) in steps {
                let target = &tracks[start_idx];
                let step_epoch = PLAY_CMD_EPOCH.fetch_add(1, Ordering::AcqRel) + 1;
                if let Ok(mut snap) = SHARED.write() {
                    snap.transition_from_pqi = snap.pqi_id;
                    snap.pending_play_tracks = true;
                    snap.cmd_epoch = step_epoch;
                    snap.resolved_epoch = 0;
                    snap.settled_play_epoch = 0;
                    snap.active = true;
                    snap.status = "Paused".to_string();
                    snap.requested_track_id = Some(target.id.clone());
                    snap.requested_library_item_id = None;
                    snap.adam_id = Some(target.effective_adam_id());
                    snap.title = target.name.clone();
                    snap.track_started_at = Some(Instant::now());
                }
                let started = sess
                    .start_or_queue_tracks_window(tracks, start_idx, "play", step_epoch, |lib_id| {
                        if let Ok(mut snap) = SHARED.write() {
                            snap.requested_library_item_id = Some(lib_id.to_string());
                        }
                    })
                    .map_err(LibraryResolveError::into_message)?;
                let play_err = started
                    .response
                    .get("err")
                    .and_then(PlistValue::as_i64)
                    .unwrap_or(0);
                let expected_lib_id = started.chosen_library_item_id.clone();

                let mut queue_later_errs = Vec::new();
                let deadline = Instant::now() + Duration::from_millis(3200);
                let mut latest_cur = None;
                let mut latest_up_next = Vec::new();
                while Instant::now() < deadline {
                    std::thread::sleep(Duration::from_millis(180));
                    let _ = sess.sync_queue_state();
                    queue_later_errs.extend(sess.try_flush_pending_queue_later());
                    let (cur, up_next) = query_live_queue_sections(sess)?;
                    let matched_cur = cur.as_ref().is_some_and(|c| {
                        let title_ok = !expected_title_substr.is_empty()
                            && c.line1
                                .to_lowercase()
                                .contains(&expected_title_substr.to_lowercase());
                        let lid_ok = expected_lib_id
                            .as_deref()
                            .is_some_and(|el| c.library_item_id.as_deref() == Some(el));
                        let cid_ok = c.cloud_id.as_deref() == Some(target.id.trim());
                        !is_transient_playback_placeholder_title(&c.line1)
                            && (title_ok || lid_ok || cid_ok)
                    });
                    let expect_up_next = start_idx + 1 < tracks.len();
                    latest_cur = cur;
                    latest_up_next = up_next;
                    if matched_cur
                        && !sess.has_pending_queue_later()
                        && (!expect_up_next || !latest_up_next.is_empty())
                    {
                        break;
                    }
                }

                results.push(LivePlayVerifyStep {
                    requested_id: target.id.clone(),
                    resolved_library_item_id: expected_lib_id,
                    play_err,
                    queue_later_errs,
                    current: latest_cur,
                    up_next: latest_up_next,
                });
            }

            // Explicit Stop + volume restore + disconnect via guard Drop
            drop(guard);
            Ok(results)
        }
    }
}

#[cfg(not(target_os = "windows"))]
mod win {
    use super::*;

    pub fn is_agent_active() -> bool {
        false
    }
    pub fn is_agent_connected() -> bool {
        false
    }
    pub fn get_playback_state() -> SmtcState {
        SmtcState::default()
    }
    pub fn get_agent_status() -> AgentStatus {
        AgentStatus::default()
    }
    pub fn ensure_agent_connected() -> Result<AgentStatus, String> {
        Err("仅支持 Windows 平台".to_string())
    }
    pub fn get_audio_prefs(_connect_if_needed: bool) -> Result<AudioPrefs, String> {
        Ok(AudioPrefs::default())
    }
    pub fn set_audio_prefs(_prefs: AudioPrefs) -> Result<AudioPrefs, String> {
        Err("仅支持 Windows 平台".to_string())
    }
    pub fn control_downloads_queue(_pause: bool) -> Result<(), String> {
        Err("仅支持 Windows 平台".to_string())
    }
    pub fn play_tracks(
        _tracks: Vec<AgentTrackInput>,
        _start_index: usize,
    ) -> Result<SmtcState, String> {
        Err("仅支持 Windows 平台".to_string())
    }
    pub fn queue_next_track(_track: AgentTrackInput) -> Result<SmtcState, String> {
        Err("仅支持 Windows 平台".to_string())
    }
    pub fn set_shuffle_mode(enabled: bool) -> Result<SmtcState, String> {
        set_desired_shuffle(enabled);
        Ok(SmtcState::default())
    }
    pub fn set_repeat_mode(mode: RepeatMode) -> Result<SmtcState, String> {
        set_desired_repeat_mode(mode);
        Ok(SmtcState::default())
    }
    pub fn control(_action: &str, _value: Option<f64>) -> Result<SmtcState, String> {
        Err("仅支持 Windows 平台".to_string())
    }
    pub fn notify_optimistic_pause() {}
    pub fn clear_optimistic_pause() {}
    pub fn save_agent_log(_folder: &str, _filename: &str) -> Result<String, String> {
        Err("仅支持 Windows 平台".to_string())
    }
    pub fn get_store_lyrics_via_agent(
        _adam_id: &str,
        _connect_if_needed: bool,
    ) -> Result<Option<(String, bool)>, String> {
        Ok(None)
    }
    pub fn ensure_single_ui_instance_or_focus() -> bool {
        true
    }
    pub fn show_fatal_error_dialog(msg: &str) {
        eprintln!("AM Light fatal error: {msg}");
    }
    pub fn inspect_and_log_command_table(
        _connect_if_needed: bool,
    ) -> Result<crate::amp_compat::AmpCompatReport, String> {
        let (report, full_cmds) = crate::amp_compat::resolve_compat_report_for_pid(None);
        if let Ok(mut snap) = SHARED.write() {
            snap.compat_report = Some(report.clone());
        }
        crate::amp_compat::dump_command_table_to_log(&report, full_cmds.as_ref());
        Ok(report)
    }
    pub fn disconnect_agent() -> Result<(), String> {
        Ok(())
    }
    pub fn init_process_com_security() -> i32 {
        0
    }
    pub fn com_security_init_hr() -> i32 {
        0
    }
    pub fn playback_event_count() -> u64 {
        0
    }
    pub fn playback_reg_diagnostics() -> (i32, i32, u64) {
        (0, 0, 0)
    }
    pub fn query_playback_delegate_iid(
        _data1: u32,
        _data2: u16,
        _data3: u16,
        _data4: [u8; 8],
    ) -> i32 {
        0
    }
    pub fn dispatch_playback_event_plist(_plist: &PlistValue) {}
}

pub use win::{
    clear_optimistic_pause, com_security_init_hr, control, control_downloads_queue,
    disconnect_agent, dispatch_playback_event_plist, ensure_agent_connected,
    ensure_single_ui_instance_or_focus, get_agent_status, get_audio_prefs, get_playback_state,
    get_store_lyrics_via_agent, init_process_com_security, inspect_and_log_command_table,
    is_agent_active, is_agent_connected, notify_optimistic_pause, play_tracks,
    playback_event_count, playback_reg_diagnostics, query_playback_delegate_iid, queue_next_track,
    save_agent_log, set_audio_prefs, set_repeat_mode, set_shuffle_mode, show_fatal_error_dialog,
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

    tokio::task::spawn_blocking(move || play_tracks(tracks, 0))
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
mod tests {
    use super::*;

    fn sample_track(id: &str, catalog_id: Option<&str>, name: &str, artist: &str) -> AgentTrackInput {
        AgentTrackInput {
            id: id.to_string(),
            catalog_id: catalog_id.map(str::to_string),
            kind: Some("song".to_string()),
            name: name.to_string(),
            artist_name: artist.to_string(),
            album_name: "Album".to_string(),
            duration_sec: 210.0,
            artwork_url: None,
            audio_traits: Vec::new(),
        }
    }

    fn arm_play_expectation(
        snap: &mut SharedSnapshot,
        epoch: u64,
        req_id: &str,
        adam_id: &str,
        title: &str,
        artist: &str,
    ) {
        snap.cmd_epoch = epoch;
        snap.active = true;
        snap.status = "Playing".to_string();
        snap.pending_expectation = Some(PendingPlaybackExpectation::PlayTrack {
            cmd_epoch: epoch,
            command_id: 5000,
            expected_adam_id: adam_id.to_string(),
            expected_requested_id: req_id.to_string(),
            expected_library_item_id: None,
            expected_title: title.to_string(),
            expected_artist: artist.to_string(),
            sent_params_summary: format!("req={req_id}, adam={adam_id}"),
            sent_at: Instant::now(),
        });
    }

    #[test]
    fn play_track_mismatch_detected_once_and_anti_false_positives_pass() {
        // 1. Real mismatch: requested Track A (1001), settled Track B (2002)
        let mut snap = SharedSnapshot::default();
        arm_play_expectation(&mut snap, 7, "1001", "1001", "Song Alpha", "Artist A");
        let rec = snap
            .evaluate_settled_play_track(
                Some("2002"),
                Some("Song Beta"),
                Some("Artist B"),
                Some(42),
                "playback_event",
            )
            .expect("Must detect play_track_mismatch");
        assert_eq!(rec.event.kind, "play_track_mismatch");
        assert_eq!(rec.event.command_name, "StartOrQueuePlayback");
        assert_eq!(rec.event.command_id, 5000);
        assert_eq!(rec.event.expected_adam_id, "1001");
        assert_eq!(rec.event.actual_adam_id, "2002");
        assert_eq!(snap.pending_mismatches.len(), 1);
        assert_eq!(snap.recent_mismatches.len(), 1);
        // Second call must NOT double-fire
        assert!(snap
            .evaluate_settled_play_track(
                Some("2002"),
                Some("Song Beta"),
                Some("Artist B"),
                Some(42),
                "sync_queue_state",
            )
            .is_none());

        // 2. Anti-FP: exact adam_id match
        let mut snap2 = SharedSnapshot::default();
        arm_play_expectation(&mut snap2, 8, "1001", "1001", "Song Alpha", "Artist A");
        assert!(snap2
            .evaluate_settled_play_track(
                Some("1001"),
                Some("Different Localized Title"),
                Some("Artist A"),
                Some(43),
                "playback_event",
            )
            .is_none());

        // 3. Anti-FP: library ID `i.xxxx` resolving to catalog storeAdamID without title yet
        let mut snap3 = SharedSnapshot::default();
        arm_play_expectation(
            &mut snap3,
            9,
            "i.AbCdEf123",
            "i.AbCdEf123",
            "My Library Track",
            "Artist C",
        );
        assert!(snap3
            .evaluate_settled_play_track(Some("99887766"), None, None, Some(44), "playback_event")
            .is_none());

        // 4. Anti-FP: storefront catalog ID remap with matching normalized title
        let mut snap4 = SharedSnapshot::default();
        arm_play_expectation(
            &mut snap4,
            10,
            "1001",
            "1001",
            "Bohemian Rhapsody (Remastered 2011)",
            "Queen",
        );
        assert!(snap4
            .evaluate_settled_play_track(
                Some("777777"),
                Some("Bohemian Rhapsody"),
                Some("Queen"),
                Some(45),
                "sync_queue_state",
            )
            .is_none());

        // 5. Anti-FP: empty packet without adam ID or title must NOT consume or trigger
        let mut snap5 = SharedSnapshot::default();
        arm_play_expectation(&mut snap5, 11, "1001", "1001", "Song Alpha", "Artist A");
        assert!(snap5
            .evaluate_settled_play_track(None, None, None, Some(46), "playback_event")
            .is_none());
        assert!(snap5.pending_expectation.is_some());

        // 6. Anti-FP: superseded cmd_epoch must NOT trigger
        let mut snap6 = SharedSnapshot::default();
        arm_play_expectation(&mut snap6, 12, "1001", "1001", "Song Alpha", "Artist A");
        snap6.cmd_epoch = 13;
        assert!(snap6
            .evaluate_settled_play_track(
                Some("2002"),
                Some("Song Beta"),
                Some("Artist B"),
                Some(47),
                "playback_event",
            )
            .is_none());
    }

    #[test]
    fn skip_noop_detection_and_anti_false_positives() {
        let base_now = Instant::now();
        let after_delay = base_now + Duration::from_millis(1700);
        let before_delay = base_now + Duration::from_millis(800);

        let make_skip_snap = |action: &str,
                              from_pos: f64,
                              cur_pos: f64,
                              has_adj: bool,
                              saw_restart: bool,
                              transition_pending: bool| {
            let mut snap = SharedSnapshot::default();
            snap.active = true;
            snap.status = "Playing".to_string();
            snap.cmd_epoch = 20;
            snap.pqi_id = Some(500);
            snap.adam_id = Some("1001".to_string());
            snap.title = "Track 1".to_string();
            snap.anchor_pos_sec = cur_pos;
            snap.anchor_instant = None;
            snap.transition_from_pqi = transition_pending.then_some(500);
            snap.pending_expectation = Some(PendingPlaybackExpectation::SkipTrack {
                cmd_epoch: 20,
                action: action.to_string(),
                command_id: if action == "next" { 5007 } else { 5006 },
                from_pqi: Some(500),
                from_adam_id: Some("1001".to_string()),
                from_title: "Track 1".to_string(),
                from_pos_sec: from_pos,
                has_adjacent_track: has_adj,
                expected_next_title: "Track 2".to_string(),
                expected_next_adam_id: "1002".to_string(),
                saw_backend_restart_pos: saw_restart,
                sent_at: base_now,
            });
            snap
        };

        // 1. Before 1.6s delay -> must NOT fire yet
        let mut s_early = make_skip_snap("next", 10.0, 10.8, true, false, true);
        assert!(s_early.evaluate_skip_noop(before_delay).is_none());
        assert!(s_early.pending_expectation.is_some());

        // 2. Real next no-op after 1.6s -> MUST fire skip_noop
        let rec = s_early
            .evaluate_skip_noop(after_delay)
            .expect("Must detect skip_noop for SkipNext");
        assert_eq!(rec.event.kind, "skip_noop");
        assert_eq!(rec.event.command_name, "SkipNext");
        assert_eq!(rec.event.command_id, 5007);
        assert_eq!(rec.event.expected_title, "Track 2");
        assert_eq!(rec.event.actual_title, "Track 1");

        // 3. Anti-FP: end of queue (`has_adjacent_track == false`) -> NO fire
        let mut s_end = make_skip_snap("next", 10.0, 11.6, false, false, true);
        assert!(s_end.evaluate_skip_noop(after_delay).is_none());

        // 4. Anti-FP: pqi changed -> cleared, NO fire
        let mut s_moved = make_skip_snap("next", 10.0, 0.5, true, false, false);
        s_moved.pqi_id = Some(501);
        assert!(s_moved.evaluate_skip_noop(after_delay).is_none());

        // 5. Anti-FP: prev restarting from > 3.0s back to < 2.5s -> NO fire
        let mut s_prev_restart = make_skip_snap("prev", 15.0, 1.2, true, true, false);
        assert!(s_prev_restart.evaluate_skip_noop(after_delay).is_none());

        // 6. Real prev no-op from > 3.0s where position stayed high (16.6s) -> MUST fire
        let mut s_prev_stuck_high = make_skip_snap("prev", 15.0, 16.6, true, false, false);
        let rec_prev = s_prev_stuck_high
            .evaluate_skip_noop(after_delay)
            .expect("Must detect SkipPrevious no-op when track did not restart or switch");
        assert_eq!(rec_prev.event.kind, "skip_noop");
        assert_eq!(rec_prev.event.command_name, "SkipPrevious");
        assert_eq!(rec_prev.event.command_id, 5006);

        // 7. Real prev no-op from > 3.0s where optimistic anchor was 0.0 but transition never cleared
        let mut s_prev_stuck_opt0 = make_skip_snap("prev", 15.0, 0.0, true, false, true);
        assert!(s_prev_stuck_opt0.evaluate_skip_noop(after_delay).is_some());

        // 8. Real prev no-op from <= 3.0s -> MUST fire
        let mut s_prev_early = make_skip_snap("prev", 1.5, 0.2, true, false, false);
        assert!(s_prev_early.evaluate_skip_noop(after_delay).is_some());

        // 9. Anti-FP: player stopped -> NO fire
        let mut s_stopped = make_skip_snap("next", 10.0, 0.0, true, false, false);
        s_stopped.status = "Stopped".to_string();
        assert!(s_stopped.evaluate_skip_noop(after_delay).is_none());

        // 10. Anti-FP: superseded cmd_epoch -> NO fire
        let mut s_superseded = make_skip_snap("next", 10.0, 11.6, true, false, true);
        s_superseded.cmd_epoch = 21;
        assert!(s_superseded.evaluate_skip_noop(after_delay).is_none());
    }

    #[test]
    fn command_error_recording_ring_cap_and_adjacent_queue_lookup() {
        let mut snap = SharedSnapshot::default();
        snap.title = "Now Playing".to_string();
        snap.adam_id = Some("3003".to_string());
        for i in 0..15 {
            let rec = snap.record_command_error_mismatch(
                "SkipNext",
                5007,
                -50 - i,
                "Expected".to_string(),
                "4004".to_string(),
                "action=next".to_string(),
            );
            assert_eq!(rec.event.kind, "command_error");
            assert_eq!(rec.event.err_code, -50 - i);
            assert_eq!(rec.event.command_id, 5007);
        }
        assert_eq!(snap.recent_mismatches.len(), RECENT_MISMATCH_RING_CAP);
        assert_eq!(snap.recent_mismatches.front().unwrap().err_code, -55);
        assert_eq!(snap.recent_mismatches.back().unwrap().err_code, -64);

        let q = vec![
            sample_track("i.1", Some("101"), "First", "A"),
            sample_track("i.2", Some("102"), "Second", "B"),
            sample_track("i.3", Some("103"), "Third", "C"),
        ];
        assert_eq!(
            find_adjacent_queue_track(&q, Some("101"), None, "prev"),
            None
        );
        assert_eq!(
            find_adjacent_queue_track(&q, Some("101"), None, "next"),
            Some(("Second".to_string(), "102".to_string()))
        );
        assert_eq!(
            find_adjacent_queue_track(&q, None, Some("i.2"), "prev"),
            Some(("First".to_string(), "101".to_string()))
        );
        assert_eq!(
            find_adjacent_queue_track(&q, Some("103"), None, "next"),
            None
        );
    }

    #[cfg(target_os = "windows")]
    static TEST_SHARED_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    #[test]
    fn transient_playback_placeholder_title_matches_known_locales_only() {
        for placeholder in [
            "正在连接…",
            "正在连接...",
            "  正在連線…  ",
            "正在加载。",
            "正在载入·",
            "加载中…",
            "載入中",
            "连接中...",
            "連線中",
            "缓冲中…",
            "緩衝中",
            "准备中…",
            "準備中",
            "Connecting…",
            "CONNECTING...",
            "  loading  ",
            "Buffering…",
            "Preparing.",
            "接続中…",
            "読み込み中",
            "読込中...",
            "연결 중…",
            "로딩 중",
            "불러오는 중…",
            "Verbinden…",
            "Laden...",
            "Connexion…",
            "Chargement",
            "Conectando…",
            "Cargando...",
        ] {
            assert!(
                is_transient_playback_placeholder_title(placeholder),
                "expected placeholder title to match: {placeholder:?}"
            );
        }

        for real_or_unknown in [
            "",
            "   ",
            "…",
            "...",
            "海鸥",
            "Bohemian Rhapsody",
            "Connecting People",
            "Łączenie…",
        ] {
            assert!(
                !is_transient_playback_placeholder_title(real_or_unknown),
                "expected non-placeholder title NOT to match static table: {real_or_unknown:?}"
            );
        }
    }

    #[test]
    fn unknown_locale_connecting_placeholder_waits_then_detects_wrong_track() {
        // 1. Unknown-locale connecting placeholder (`Łączenie…`, no adam ID, no artist, awaiting onset)
        // must NOT trigger mismatch and must leave `pending_expectation` armed.
        let mut snap = SharedSnapshot::default();
        snap.title = "海鸥".to_string();
        snap.adam_id = Some("1440857781".to_string());
        snap.duration_sec = 240.0;
        snap.can_be_positioned = true;
        snap.scrubber_indeterminate = false;
        snap.awaiting_audio_onset = true;
        arm_play_expectation(&mut snap, 31, "1440857781", "1440857781", "海鸥", "逃跑计划");

        assert!(snap
            .evaluate_settled_play_track(
                None,
                Some("Łączenie…"),
                None,
                Some(11109),
                "playback_event",
            )
            .is_none());
        assert!(
            snap.pending_expectation.is_some(),
            "pending_expectation must stay armed past unknown-locale connecting placeholder"
        );

        // 2. Subsequent WRONG real track carrying storeAdamID MUST trigger `play_track_mismatch`.
        let rec = snap
            .evaluate_settled_play_track(
                Some("99999999"),
                Some("Wrong Track"),
                None,
                Some(11109),
                "playback_event",
            )
            .expect("Must detect play_track_mismatch on subsequent wrong real track");
        assert_eq!(rec.event.kind, "play_track_mismatch");
        assert_eq!(rec.event.expected_adam_id, "1440857781");
        assert_eq!(rec.event.actual_adam_id, "99999999");
        assert_eq!(rec.event.actual_title, "Wrong Track");
        assert!(snap.pending_expectation.is_none());

        // 3. Real wrong track without adam ID but with settled artist still triggers mismatch.
        let mut snap_artist = SharedSnapshot::default();
        snap_artist.awaiting_audio_onset = true;
        arm_play_expectation(
            &mut snap_artist,
            32,
            "1440857781",
            "1440857781",
            "海鸥",
            "逃跑计划",
        );
        let rec_artist = snap_artist
            .evaluate_settled_play_track(
                None,
                Some("Wrong Track"),
                Some("Wrong Artist"),
                Some(11110),
                "playback_event",
            )
            .expect("Real wrong track with artist must still trigger mismatch");
        assert_eq!(rec_artist.event.kind, "play_track_mismatch");

        // 4. Real wrong track without adam ID or artist still triggers once playback is settled.
        let mut snap_settled = SharedSnapshot::default();
        snap_settled.scrubber_indeterminate = false;
        snap_settled.awaiting_audio_onset = false;
        snap_settled.can_be_positioned = true;
        snap_settled.duration_sec = 215.0;
        arm_play_expectation(
            &mut snap_settled,
            33,
            "1440857781",
            "1440857781",
            "海鸥",
            "逃跑计划",
        );
        let rec_settled = snap_settled
            .evaluate_settled_play_track(
                None,
                Some("Wrong Track"),
                None,
                Some(11111),
                "playback_event",
            )
            .expect("Settled real wrong track must still trigger mismatch");
        assert_eq!(rec_settled.event.kind, "play_track_mismatch");
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn connecting_placeholder_plist_sequence_and_unknown_locale_wrong_track_e2e() {
        let _guard = TEST_SHARED_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_playback_mismatches();

        // Scenario A: Real AMPLibraryAgent plist sequence (`pending_play_tracks = true`):
        // pb_invoke(pqiID=11109, line1="正在连接…", no descriptor) -> 0 mismatch, stays armed,
        // snap.title & snap.adam_id preserved -> subsequent pb_invoke with matching storeAdamID
        // -> 0 mismatch, pending_expectation cleared.
        let epoch_a = 9101u64;
        if let Ok(mut snap) = SHARED.write() {
            *snap = SharedSnapshot::default();
            snap.cmd_epoch = epoch_a;
            snap.active = true;
            snap.status = "Paused".to_string();
            snap.pending_play_tracks = true;
            snap.pqi_id = Some(11108);
            snap.transition_from_pqi = Some(11108);
            snap.adam_id = Some("1440857781".to_string());
            snap.title = "海鸥".to_string();
            snap.artist = "逃跑计划".to_string();
            snap.duration_sec = 240.0;
            snap.awaiting_audio_onset = true;
            snap.scrubber_indeterminate = true;
            snap.can_be_positioned = false;
            snap.pending_expectation = Some(PendingPlaybackExpectation::PlayTrack {
                cmd_epoch: epoch_a,
                command_id: 5000,
                expected_adam_id: "1440857781".to_string(),
                expected_requested_id: "1440857781".to_string(),
                expected_library_item_id: None,
                expected_title: "海鸥".to_string(),
                expected_artist: "逃跑计划".to_string(),
                sent_params_summary: "test_connecting_seq".to_string(),
                sent_at: Instant::now(),
            });
        }

        let connecting_pkt = PlistValue::dict([(
            "nowplaying",
            PlistValue::dict([
                ("pqiID", PlistValue::UInt(11109)),
                ("line1", PlistValue::String("正在连接…".to_string())),
            ]),
        )]);
        dispatch_playback_event_plist(&connecting_pkt);

        assert!(take_pending_playback_mismatches().is_empty());
        {
            let snap = SHARED.read().unwrap();
            assert!(
                snap.pending_expectation.is_some(),
                "pending_expectation must stay armed after connecting placeholder"
            );
            assert_eq!(snap.title, "海鸥");
            assert_eq!(snap.adam_id.as_deref(), Some("1440857781"));
            assert_eq!(snap.pqi_id, Some(11109));
        }

        let settled_match_pkt = PlistValue::dict([(
            "nowplaying",
            PlistValue::dict([
                ("pqiID", PlistValue::UInt(11109)),
                ("line1", PlistValue::String("海鸥".to_string())),
                ("line2", PlistValue::String("逃跑计划 — 世界".to_string())),
                (
                    "descriptor",
                    PlistValue::dict([(
                        "identifiers",
                        PlistValue::dict([("storeAdamID", PlistValue::String("1440857781".to_string()))]),
                    )]),
                ),
            ]),
        )]);
        dispatch_playback_event_plist(&settled_match_pkt);

        assert!(take_pending_playback_mismatches().is_empty());
        {
            let snap = SHARED.read().unwrap();
            assert!(
                snap.pending_expectation.is_none(),
                "pending_expectation must clear cleanly on matching storeAdamID"
            );
            assert_eq!(snap.title, "海鸥");
            assert_eq!(snap.adam_id.as_deref(), Some("1440857781"));
        }

        // Scenario B: `pqi_switched` with `pending_play_tracks = false` + `正在连接…` (no descriptor)
        // must NOT overwrite snap.title or wipe snap.adam_id, and subsequent `sync_queue_state`
        // with matching storeAdamID clears `pending_expectation` cleanly.
        let epoch_b = 9102u64;
        if let Ok(mut snap) = SHARED.write() {
            *snap = SharedSnapshot::default();
            snap.cmd_epoch = epoch_b;
            snap.active = true;
            snap.status = "Paused".to_string();
            snap.pending_play_tracks = false;
            snap.pqi_id = Some(11108);
            snap.adam_id = Some("1440857781".to_string());
            snap.title = "海鸥".to_string();
            snap.artist = "逃跑计划".to_string();
            snap.duration_sec = 240.0;
            snap.awaiting_audio_onset = true;
            snap.scrubber_indeterminate = true;
            snap.can_be_positioned = false;
            snap.pending_expectation = Some(PendingPlaybackExpectation::PlayTrack {
                cmd_epoch: epoch_b,
                command_id: 5000,
                expected_adam_id: "1440857781".to_string(),
                expected_requested_id: "1440857781".to_string(),
                expected_library_item_id: None,
                expected_title: "海鸥".to_string(),
                expected_artist: "逃跑计划".to_string(),
                sent_params_summary: "test_pqi_switched_placeholder".to_string(),
                sent_at: Instant::now(),
            });
        }
        dispatch_playback_event_plist(&connecting_pkt);

        assert!(take_pending_playback_mismatches().is_empty());
        {
            let mut snap = SHARED.write().unwrap();
            assert!(snap.pending_expectation.is_some());
            assert_eq!(snap.title, "海鸥");
            assert_eq!(snap.adam_id.as_deref(), Some("1440857781"));
            assert_eq!(snap.duration_sec, 240.0);
            assert!(snap
                .evaluate_settled_play_track(
                    Some("1440857781"),
                    Some("海鸥"),
                    Some("逃跑计划"),
                    Some(11109),
                    "sync_queue_state",
                )
                .is_none());
            assert!(snap.pending_expectation.is_none());
        }

        // Scenario C: Unknown-locale connecting placeholder (`Łączenie…`, no adam ID, no artist,
        // `awaiting_audio_onset = true`) -> 0 mismatch, stays armed, title/adam_id preserved ->
        // followed by WRONG real track (`storeAdamID="99999999"`, `line1="Wrong Track"`) ->
        // DOES emit `play_track_mismatch`.
        let epoch_c = 9103u64;
        if let Ok(mut snap) = SHARED.write() {
            *snap = SharedSnapshot::default();
            snap.cmd_epoch = epoch_c;
            snap.active = true;
            snap.status = "Paused".to_string();
            snap.pending_play_tracks = false;
            snap.pqi_id = Some(11108);
            snap.adam_id = Some("1440857781".to_string());
            snap.title = "海鸥".to_string();
            snap.artist = "逃跑计划".to_string();
            snap.duration_sec = 240.0;
            snap.awaiting_audio_onset = true;
            snap.scrubber_indeterminate = false;
            snap.can_be_positioned = true;
            snap.pending_expectation = Some(PendingPlaybackExpectation::PlayTrack {
                cmd_epoch: epoch_c,
                command_id: 5000,
                expected_adam_id: "1440857781".to_string(),
                expected_requested_id: "1440857781".to_string(),
                expected_library_item_id: None,
                expected_title: "海鸥".to_string(),
                expected_artist: "逃跑计划".to_string(),
                sent_params_summary: "test_unknown_locale_placeholder".to_string(),
                sent_at: Instant::now(),
            });
        }

        let unknown_locale_pkt = PlistValue::dict([(
            "nowplaying",
            PlistValue::dict([
                ("pqiID", PlistValue::UInt(11109)),
                ("line1", PlistValue::String("Łączenie…".to_string())),
            ]),
        )]);
        dispatch_playback_event_plist(&unknown_locale_pkt);

        assert!(take_pending_playback_mismatches().is_empty());
        {
            let snap = SHARED.read().unwrap();
            assert!(snap.pending_expectation.is_some());
            assert_eq!(snap.title, "海鸥");
            assert_eq!(snap.adam_id.as_deref(), Some("1440857781"));
        }

        let wrong_real_pkt = PlistValue::dict([(
            "nowplaying",
            PlistValue::dict([
                ("pqiID", PlistValue::UInt(11109)),
                ("line1", PlistValue::String("Wrong Track".to_string())),
                (
                    "descriptor",
                    PlistValue::dict([(
                        "identifiers",
                        PlistValue::dict([(
                            "storeAdamID",
                            PlistValue::String("99999999".to_string()),
                        )]),
                    )]),
                ),
            ]),
        )]);
        dispatch_playback_event_plist(&wrong_real_pkt);

        let pending = take_pending_playback_mismatches();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].kind, "play_track_mismatch");
        assert_eq!(pending[0].expected_adam_id, "1440857781");
        assert_eq!(pending[0].actual_adam_id, "99999999");
        assert_eq!(pending[0].actual_title, "Wrong Track");
        {
            let snap = SHARED.read().unwrap();
            assert!(snap.pending_expectation.is_none());
            assert_eq!(snap.adam_id.as_deref(), Some("99999999"));
            assert_eq!(snap.title, "Wrong Track");
        }

        clear_playback_mismatches();
        if let Ok(mut snap) = SHARED.write() {
            *snap = SharedSnapshot::default();
        }
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn public_mismatch_queue_and_dispatch_playback_event_plist_end_to_end() {
        let _guard = TEST_SHARED_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_playback_mismatches();
        let rep = get_compat_report();
        assert!(!rep.core_cmd_summary().is_empty());

        let epoch = 9001u64;
        if let Ok(mut snap) = SHARED.write() {
            snap.cmd_epoch = epoch;
            snap.active = true;
            snap.pending_play_tracks = true;
            snap.transition_from_pqi = Some(10);
            snap.adam_id = Some("11111".to_string());
            snap.title = "Expected Song".to_string();
            snap.pending_expectation = Some(PendingPlaybackExpectation::PlayTrack {
                cmd_epoch: epoch,
                command_id: 5000,
                expected_adam_id: "11111".to_string(),
                expected_requested_id: "11111".to_string(),
                expected_library_item_id: None,
                expected_title: "Expected Song".to_string(),
                expected_artist: "Expected Artist".to_string(),
                sent_params_summary: "test".to_string(),
                sent_at: Instant::now(),
            });
        }

        // Stale outgoing pqi=10 must be rejected without triggering a false mismatch
        let stale_pkt = PlistValue::dict([
            (
                "nowplaying",
                PlistValue::dict([
                    ("pqiID", PlistValue::UInt(10)),
                    ("line1", PlistValue::String("Outgoing Song".to_string())),
                    (
                        "descriptor",
                        PlistValue::dict([(
                            "identifiers",
                            PlistValue::dict([("storeAdamID", PlistValue::Int(99999))]),
                        )]),
                    ),
                ]),
            ),
            ("currentTime", PlistValue::Real(45.0)),
        ]);
        dispatch_playback_event_plist(&stale_pkt);
        assert!(take_pending_playback_mismatches().is_empty());

        // New pqi=20 settling on a genuinely wrong track -> MUST emit play_track_mismatch
        let wrong_pkt = PlistValue::dict([(
            "nowplaying",
            PlistValue::dict([
                ("pqiID", PlistValue::UInt(20)),
                ("line1", PlistValue::String("Completely Different Song".to_string())),
                ("artist", PlistValue::String("Other Artist".to_string())),
                (
                    "descriptor",
                    PlistValue::dict([(
                        "identifiers",
                        PlistValue::dict([("storeAdamID", PlistValue::Int(22222))]),
                    )]),
                ),
            ]),
        )]);
        dispatch_playback_event_plist(&wrong_pkt);

        let pending = take_pending_playback_mismatches();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].kind, "play_track_mismatch");
        assert_eq!(pending[0].expected_adam_id, "11111");
        assert_eq!(pending[0].actual_adam_id, "22222");
        assert_eq!(recent_playback_mismatches().len(), 1);
        assert!(take_pending_playback_mismatches().is_empty());

        clear_playback_mismatches();
        assert!(recent_playback_mismatches().is_empty());
        if let Ok(mut snap) = SHARED.write() {
            snap.pending_expectation = None;
            snap.pending_play_tracks = false;
            snap.transition_from_pqi = None;
            snap.active = false;
        }
    }

    #[test]
    fn should_alias_cached_track_meta_enforces_edition_parity_and_numeric_strictness() {
        let studio_meta = CachedTrackMeta {
            title: "safety net (feat. Ty Dolla $ign)".to_string(),
            artist: "Ariana Grande".to_string(),
            album: "Positions".to_string(),
            duration_sec: 208.5,
            artwork_url: Some("https://is1-ssl.mzstatic.com/studio/600x600bb.jpg".to_string()),
            audio_quality: None,
        };
        let live_meta = CachedTrackMeta {
            title: "safety net (feat. Ty Dolla $ign) [live from Vevo]".to_string(),
            artist: "Ariana Grande".to_string(),
            album: "Positions (Vevo Live Performances) - EP".to_string(),
            duration_sec: 211.9,
            artwork_url: Some("https://is1-ssl.mzstatic.com/live/600x600bb.jpg".to_string()),
            audio_quality: None,
        };

        // Issue #2 regression: studio 1537476955 <-> live 1849204391 MUST NEVER alias in either direction
        assert!(!should_alias_cached_track_meta(
            "1537476955",
            "1849204391",
            &studio_meta,
            Some("safety net (feat. Ty Dolla $ign) [live from Vevo]"),
            Some("Ariana Grande"),
        ));
        assert!(!should_alias_cached_track_meta(
            "1849204391",
            "1537476955",
            &live_meta,
            Some("safety net (feat. Ty Dolla $ign)"),
            Some("Ariana Grande"),
        ));
        // Even library ID -> catalog ID must reject studio <-> live mismatch
        assert!(!should_alias_cached_track_meta(
            "i.lib_studio",
            "1849204391",
            &studio_meta,
            Some("safety net (feat. Ty Dolla $ign) [live from Vevo]"),
            Some("Ariana Grande"),
        ));

        // Other edition mismatches (acoustic, remix, CJK live/伴奏) blocked bidirectionally
        assert!(!should_alias_cached_track_meta(
            "1001",
            "2002",
            &CachedTrackMeta {
                title: "晴天".to_string(),
                artist: "周杰伦".to_string(),
                ..CachedTrackMeta::default()
            },
            Some("晴天 (现场)"),
            Some("周杰伦"),
        ));
        assert!(!should_alias_cached_track_meta(
            "1001",
            "2002",
            &CachedTrackMeta {
                title: "Hello (Acoustic)".to_string(),
                artist: "Adele".to_string(),
                ..CachedTrackMeta::default()
            },
            Some("Hello"),
            Some("Adele"),
        ));

        // Substring & edition qualifier drift between two distinct numeric IDs MUST NOT alias
        assert!(!should_alias_cached_track_meta(
            "1001",
            "2002",
            &CachedTrackMeta {
                title: "Love".to_string(),
                artist: "Artist A".to_string(),
                ..CachedTrackMeta::default()
            },
            Some("Love Story"),
            Some("Artist A"),
        ));
        assert!(!should_alias_cached_track_meta(
            "1001",
            "2002",
            &CachedTrackMeta {
                title: "All Too Well (10 Minute Version)".to_string(),
                artist: "Taylor Swift".to_string(),
                ..CachedTrackMeta::default()
            },
            Some("All Too Well"),
            Some("Taylor Swift"),
        ));

        // Legitimate aliases still work: exact same recording storefront remap & library -> catalog
        assert!(should_alias_cached_track_meta(
            "1537476955",
            "1553944299",
            &studio_meta,
            Some("safety net (feat. Ty Dolla $ign)"),
            Some("Ariana Grande"),
        ));
        assert!(should_alias_cached_track_meta(
            "i.lib_live",
            "1849204391",
            &live_meta,
            Some("safety net (feat. Ty Dolla $ign) [live from Vevo]"),
            Some("Ariana Grande"),
        ));
    }

    #[cfg(target_os = "windows")]
    #[test]
    #[ignore = "Live AMPLibraryAgent IPC verification; run with --ignored --nocapture"]
    fn live_amp_library_agent_compat_ipc_verification() {
        let _ = init_process_com_security();
        let report = inspect_and_log_command_table(true)
            .expect("inspect_and_log_command_table(true) should connect and probe live agent");
        println!(
            "[LIVE COMPAT] {} | profile={:?} source={:?} live_verified={} probe={:?} cmds={}",
            report.version_display(),
            report.profile_id,
            report.resolution_source,
            report.live_verified,
            report.live_probe_note,
            report.core_cmd_summary()
        );
        assert!(
            report.live_verified,
            "Live GetPrefs & GetPlayQueueState probes must succeed: {:?}",
            report.live_probe_note
        );
        let prefs = get_audio_prefs(true)
            .expect("get_audio_prefs(true) must succeed with resolved command table");
        println!("[LIVE PREFS] {:?}", prefs);
        let _ = disconnect_agent();
    }

    #[test]
    fn parse_db_item_identifier_40b_and_format_library_item_id() {
        let mut buf = Vec::new();

        // Record 0: eSong (itemKind = 5), bit-63 set on dbid, leading zeros on pid, ppid/pipid = 0
        let mut rec0 = [0u8; DB_ITEM_IDENTIFIER_SIZE];
        rec0[0x00..0x08].copy_from_slice(&0x91ab_cdef_0123_4567u64.to_le_bytes());
        rec0[0x08..0x10].copy_from_slice(&0x0000_0000_00ab_cdefu64.to_le_bytes());
        rec0[0x10] = 5; // eSong
        rec0[0x14..0x18].copy_from_slice(&0x0000_0002u32.to_le_bytes());
        rec0[0x18..0x20].copy_from_slice(&0u64.to_le_bytes());
        rec0[0x20..0x28].copy_from_slice(&0u64.to_le_bytes());
        buf.extend_from_slice(&rec0);

        // Record 1: eMusicVideo (itemKind = 6) with non-zero ppid & pipid
        let mut rec1 = [0u8; DB_ITEM_IDENTIFIER_SIZE];
        rec1[0x00..0x08].copy_from_slice(&0x0011_2233_4455_6677u64.to_le_bytes());
        rec1[0x08..0x10].copy_from_slice(&0x8899_aabb_ccdd_eeffu64.to_le_bytes());
        rec1[0x10] = 6; // eMusicVideo
        rec1[0x14..0x18].copy_from_slice(&0x0000_0001u32.to_le_bytes());
        rec1[0x18..0x20].copy_from_slice(&0x1234u64.to_le_bytes());
        rec1[0x20..0x28].copy_from_slice(&0x56u64.to_le_bytes());
        buf.extend_from_slice(&rec1);

        // Trailing partial bytes (must be safely ignored)
        buf.extend_from_slice(&[0xFF; 13]);

        let parsed = parse_db_item_identifiers_buffer(&buf, 5);
        assert_eq!(parsed.len(), 2);

        assert_eq!(parsed[0].dbid, 0x91ab_cdef_0123_4567);
        assert_eq!(parsed[0].pid, 0x0000_0000_00ab_cdef);
        assert_eq!(parsed[0].item_kind, 5);
        assert_eq!(parsed[0].sub_kind, 2);
        assert_eq!(parsed[0].ppid, 0);
        assert_eq!(parsed[0].pipid, 0);
        assert_eq!(
            parsed[0].to_library_item_id().as_deref(),
            Some("DBID:0x91abcdef01234567-PID:0x0000000000abcdef-PPID:0x0-PIPID:0x0-IKIND:eSong")
        );

        assert_eq!(parsed[1].item_kind, 6);
        assert_eq!(parsed[1].sub_kind, 1);
        assert_eq!(
            parsed[1].to_library_item_id().as_deref(),
            Some("DBID:0x0011223344556677-PID:0x8899aabbccddeeff-PPID:0x1234-PIPID:0x56-IKIND:eMusicVideo")
        );

        // Invalid dbid=0 / pid=0 / unknown itemKind must return None
        assert_eq!(format_library_item_id(0, 1, 0, 0, 5), None);
        assert_eq!(format_library_item_id(1, 0, 0, 0, 5), None);
        assert_eq!(format_library_item_id(1, 2, 0, 0, 99), None);

        // Persistent DBID extraction (UInt, positive Int, bit-63 signed Int, zero -> None)
        let plist_uint = PlistValue::dict([(
            "responseDict",
            PlistValue::dict([("persistent-id", PlistValue::UInt(0x1234_5678_9abc_def0))]),
        )]);
        assert_eq!(
            extract_library_dbid_from_plist(&plist_uint),
            Some(0x1234_5678_9abc_def0)
        );
        let plist_pos_int = PlistValue::dict([(
            "responseDict",
            PlistValue::dict([("persistent-id", PlistValue::Int(0x0012_3456_789a_bcde))]),
        )]);
        assert_eq!(
            extract_library_dbid_from_plist(&plist_pos_int),
            Some(0x0012_3456_789a_bcde)
        );
        let high_bit_u64: u64 = 0x8000_1234_5678_9abc;
        let plist_neg_int = PlistValue::dict([(
            "responseDict",
            PlistValue::dict([("persistent-id", PlistValue::Int(high_bit_u64 as i64))]),
        )]);
        assert_eq!(
            extract_library_dbid_from_plist(&plist_neg_int),
            Some(high_bit_u64)
        );
        let plist_zero = PlistValue::dict([(
            "responseDict",
            PlistValue::dict([("persistent-id", PlistValue::Int(0))]),
        )]);
        assert_eq!(extract_library_dbid_from_plist(&plist_zero), None);

        // Request plist schema matches verified eFindLibraryItems (0x6d) wire format
        let req = build_find_library_items_request_plist(
            0x1122_3344_5566_7788,
            7,
            3,
            "i.JL1aExKS86bMzEe",
            Some("song"),
        );
        assert_eq!(req.get("dbid").and_then(PlistValue::as_u64), Some(0x1122_3344_5566_7788));
        assert_eq!(req.get("fid").and_then(PlistValue::as_u64), Some(7));
        assert_eq!(req.get("seqid").and_then(PlistValue::as_u64), Some(3));
        assert_eq!(req.get("media-domains").and_then(PlistValue::as_u64), Some(1));
        assert_eq!(req.get("fetch-kind").and_then(PlistValue::as_u64), Some(0x6d));
        assert_eq!(req.get("fetch-options").and_then(PlistValue::as_u64), Some(0));
        assert_eq!(req.get("fetch-props-setting").and_then(PlistValue::as_u64), Some(1));
        assert_eq!(req.get("range-start").and_then(PlistValue::as_u64), Some(0));
        assert_eq!(req.get("range-count").and_then(PlistValue::as_u64), Some(0));
        assert_eq!(req.get("scoped-playlist-pid").and_then(PlistValue::as_u64), Some(0));
        assert_eq!(req.get("filter-string").and_then(PlistValue::as_str), Some(""));
        let descs = req
            .get("[scoped-descriptors]")
            .and_then(PlistValue::as_array)
            .expect("[scoped-descriptors] must be an array");
        assert_eq!(descs.len(), 1);
        assert_eq!(descs[0].get("kind").and_then(PlistValue::as_str), Some("song"));
        assert_eq!(
            descs[0]
                .get("identifiers")
                .and_then(|i| i.get("cloudUniversalLibraryID"))
                .and_then(PlistValue::as_str),
            Some("i.JL1aExKS86bMzEe")
        );

        let mv_desc = build_library_item_descriptor(
            "DBID:0x0011223344556677-PID:0x8899aabbccddeeff-PPID:0x0-PIPID:0x0-IKIND:eMusicVideo",
            Some("song"),
        );
        assert_eq!(mv_desc.get("kind").and_then(PlistValue::as_str), Some("musicVideo"));

        // Verify `build_library_playback_params` matches disassembled `AMP.Services.dll` &
        // `AMPLibraryAgent.exe::StartLibraryPlayback`: `action`, `items`, `shuffle`, `queueAfterID`
        // MUST all live INSIDE `"libraryParams"` (NOT at top level!).
        let play_params = build_library_playback_params(vec![mv_desc.clone()], "play");
        assert!(
            play_params.get("action").is_none(),
            "action must NOT be at top level for libraryParams"
        );
        let lp_play = play_params
            .get("libraryParams")
            .expect("libraryParams dict must exist");
        assert_eq!(lp_play.get("action").and_then(PlistValue::as_str), Some("play"));
        assert_eq!(lp_play.get("shuffle").and_then(PlistValue::as_str), Some("off"));
        assert_eq!(lp_play.get("queueAfterID").and_then(PlistValue::as_u64), Some(0));
        assert_eq!(
            lp_play.get("items").and_then(PlistValue::as_array).map(|a| a.len()),
            Some(1)
        );

        let song_desc = build_library_item_descriptor(
            "DBID:0x1c5bff6fd121747b-PID:0x962574050271b389-PPID:0x0-PIPID:0x0-IKIND:eSong",
            Some("song"),
        );
        let q_params =
            build_library_playback_params(vec![song_desc.clone(), mv_desc.clone()], "queueLater");
        assert!(q_params.get("action").is_none());
        let lp_q = q_params
            .get("libraryParams")
            .expect("libraryParams dict must exist");
        assert_eq!(
            lp_q.get("action").and_then(PlistValue::as_str),
            Some("queueLater")
        );
        assert_eq!(lp_q.get("shuffle").and_then(PlistValue::as_str), Some("off"));
        assert_eq!(lp_q.get("queueAfterID").and_then(PlistValue::as_u64), Some(0));
        assert_eq!(
            lp_q.get("items").and_then(PlistValue::as_array).map(|a| a.len()),
            Some(2)
        );

        // Inline `resultsArray` (`useSMB: false`) with signed 64-bit bit-63 PID preserves exact hex bits
        let inline_results = vec![PlistValue::dict([
            ("itemKind", PlistValue::Int(5)),
            ("pid", PlistValue::Int(-7_627_562_829_017_402_487i64)),
            ("runtimeID", PlistValue::Int(6759)),
        ])];
        let inline_parsed =
            parse_fetch_results_array_identifiers(&inline_results, 0x1c5b_ff6f_d121_747b);
        assert_eq!(inline_parsed.len(), 1);
        assert_eq!(
            inline_parsed[0].to_library_item_id().as_deref(),
            Some("DBID:0x1c5bff6fd121747b-PID:0x962574050271b389-PPID:0x0-PIPID:0x0-IKIND:eSong")
        );

        // Shared-memory bounds validation rejects zero, undersized, overflowing, and > isize::MAX buffers
        assert!(validate_db_item_identifiers_shm_bounds(0, 40).is_err());
        assert!(validate_db_item_identifiers_shm_bounds(1, 0).is_err());
        assert!(validate_db_item_identifiers_shm_bounds(2, 79).is_err());
        assert!(validate_db_item_identifiers_shm_bounds(usize::MAX, 40).is_err());
        assert!(validate_db_item_identifiers_shm_bounds(1, (isize::MAX as usize) + 1).is_err());
        assert_eq!(validate_db_item_identifiers_shm_bounds(2, 80), Ok(80));
        assert_eq!(validate_db_item_identifiers_shm_bounds(2, 128), Ok(80));
    }

    #[test]
    fn mixed_queue_run_planner_splits_catalog_and_library_runs_cleanly() {
        let t_cat1 = sample_track("1001", Some("1001"), "Cat 1", "A");
        let t_cat2 = sample_track("1002", Some("1002"), "Cat 2", "A");
        let t_cat3 = sample_track("2001", Some("2001"), "Cat 3", "B");
        let t_cat4 = sample_track("2002", Some("2002"), "Cat 4", "B");
        let t_lib1 = sample_track("i.WmYR0bvC6expdBq", None, "人是猫", "Artist");
        let t_lib2 = sample_track("i.4YBN6lNTxl2kX64", None, "my strange addiction", "Billie");
        let t_lib3 = sample_track("i.JL1aExKS86bMzEe", None, "不是总有人陪你到终点", "Upload");

        // 1. Pure catalog fast path -> single Store segment, no queue_later
        let pure_cat = vec![t_cat1.clone(), t_cat2.clone(), t_cat3.clone()];
        let plan_fast = plan_window_playback(&pure_cat, 1).expect("plan");
        assert!(!plan_fast.started_via_library_params);
        assert_eq!(plan_fast.loaded_prefix_offset, 0);
        assert_eq!(plan_fast.loaded_initial_end_offset, 2);
        assert!(plan_fast.queue_later.is_empty());
        assert_eq!(
            plan_fast.initial,
            PlannedPlaybackSegment::Store {
                tracks: pure_cat,
                selected_index: 1,
            }
        );

        // 2. Mixed queue with chosen = i.* -> strict single-item Library play + contiguous queueLater runs
        let mixed = vec![
            t_cat1.clone(),
            t_cat2.clone(),
            t_lib1.clone(),
            t_lib2.clone(),
            t_cat3.clone(),
            t_cat4.clone(),
            t_lib3.clone(),
        ];
        let plan_lib = plan_window_playback(&mixed, 2).expect("plan_lib");
        assert!(plan_lib.started_via_library_params);
        assert_eq!(plan_lib.loaded_prefix_offset, 2);
        assert_eq!(plan_lib.loaded_initial_end_offset, 2);
        assert_eq!(
            plan_lib.initial,
            PlannedPlaybackSegment::Library {
                tracks: vec![t_lib1.clone()],
            }
        );
        assert_eq!(
            plan_lib.queue_later,
            vec![
                PlannedPlaybackSegment::Library {
                    tracks: vec![t_lib2.clone()],
                },
                PlannedPlaybackSegment::Store {
                    tracks: vec![t_cat3.clone(), t_cat4.clone()],
                    selected_index: 0,
                },
                PlannedPlaybackSegment::Library {
                    tracks: vec![t_lib3.clone()],
                },
            ]
        );

        // 3. Mixed queue with chosen = numeric catalog inside a middle run -> contiguous Store run + tail runs
        let mixed_mid = vec![
            t_lib1.clone(),
            t_cat1.clone(),
            t_cat2.clone(),
            t_lib2.clone(),
            t_cat3.clone(),
        ];
        let plan_mid = plan_window_playback(&mixed_mid, 2).expect("plan_mid");
        assert!(!plan_mid.started_via_library_params);
        assert_eq!(plan_mid.loaded_prefix_offset, 1);
        assert_eq!(plan_mid.loaded_initial_end_offset, 2);
        assert_eq!(
            plan_mid.initial,
            PlannedPlaybackSegment::Store {
                tracks: vec![t_cat1.clone(), t_cat2.clone()],
                selected_index: 1,
            }
        );
        assert_eq!(
            plan_mid.queue_later,
            vec![
                PlannedPlaybackSegment::Library {
                    tracks: vec![t_lib2.clone()],
                },
                PlannedPlaybackSegment::Store {
                    tracks: vec![t_cat3.clone()],
                    selected_index: 0,
                },
            ]
        );

        // 4. Queue position lookup resolves uploaded tracks via cloud_lib_cache even with libraryItemID only,
        //    and live descriptor `libraryItemID` takes precedence over a stale `req_id` from the previous track!
        let mut cache = HashMap::new();
        cache.insert(
            "i.WmYR0bvC6expdBq".to_string(),
            "DBID:0x0000000000000001-PID:0x0000000000000011-PPID:0x0-PIPID:0x0-IKIND:eSong"
                .to_string(),
        );
        cache.insert(
            "i.JL1aExKS86bMzEe".to_string(),
            "DBID:0x0000000000000001-PID:0x0000000000000099-PPID:0x0-PIPID:0x0-IKIND:eSong"
                .to_string(),
        );
        assert_eq!(
            find_track_pos_in_queue(
                &mixed,
                None,
                None,
                Some("i.WmYR0bvC6expdBq"), // stale previous track requested_track_id
                Some("DBID:0x0000000000000001-PID:0x0000000000000099-PPID:0x0-PIPID:0x0-IKIND:eSong"),
                &cache,
            ),
            Some(6)
        );
    }

    #[test]
    fn descriptor_identity_and_localized_cloud_title_no_false_mismatch() {
        // 1. Extract storeAdamID, cloudUniversalLibraryID, storeCloudID, and libraryItemID
        let localized_desc = PlistValue::dict([(
            "identifiers",
            PlistValue::dict([
                ("storeAdamID", PlistValue::String("6807271454".to_string())),
                (
                    "cloudUniversalLibraryID",
                    PlistValue::String("i.WmYR0bvC6expdBq".to_string()),
                ),
                (
                    "libraryItemID",
                    PlistValue::String(
                        "DBID:0x1111222233334444-PID:0x000000000000abcd-PPID:0x0-PIPID:0x0-IKIND:eSong"
                            .to_string(),
                    ),
                ),
            ]),
        )]);
        let ids_loc = extract_track_identities_from_desc(Some(&localized_desc));
        assert_eq!(ids_loc.primary_id.as_deref(), Some("6807271454"));
        assert_eq!(
            ids_loc.cloud_universal_id.as_deref(),
            Some("i.WmYR0bvC6expdBq")
        );
        assert_eq!(
            ids_loc.library_item_id.as_deref(),
            Some("DBID:0x1111222233334444-PID:0x000000000000abcd-PPID:0x0-PIPID:0x0-IKIND:eSong")
        );

        let pure_upload_desc = PlistValue::dict([(
            "identifiers",
            PlistValue::dict([(
                "libraryItemID",
                PlistValue::String(
                    "DBID:0x1111222233334444-PID:0x0000000000009999-PPID:0x0-PIPID:0x0-IKIND:eSong"
                        .to_string(),
                ),
            )]),
        )]);
        let ids_up = extract_track_identities_from_desc(Some(&pure_upload_desc));
        assert_eq!(
            ids_up.primary_id.as_deref(),
            Some("DBID:0x1111222233334444-PID:0x0000000000009999-PPID:0x0-PIPID:0x0-IKIND:eSong")
        );
        assert_eq!(ids_up.cloud_universal_id, None);
        assert_eq!(ids_up.library_item_id, ids_up.primary_id);

        // 2. Regression for 12:52:47 false mismatch: `人是猫` (i.WmYR0bvC6expdBq) -> `Humans Are Cats` (6807271454)
        //    with matching cloudUniversalLibraryID => 0 mismatch AND authoritative metadata aliasing!
        let mut snap_loc = SharedSnapshot::default();
        arm_play_expectation(
            &mut snap_loc,
            101,
            "i.WmYR0bvC6expdBq",
            "i.WmYR0bvC6expdBq",
            "人是猫",
            "Artist",
        );
        assert!(snap_loc
            .evaluate_settled_play_track_with_identities(
                ids_loc.primary_id.as_deref(),
                ids_loc.cloud_universal_id.as_deref(),
                ids_loc.library_item_id.as_deref(),
                Some("Humans Are Cats"),
                Some("Artist"),
                Some(11416),
                "playback_event",
            )
            .is_none());
        assert!(snap_loc.pending_expectation.is_none());

        let cn_meta = CachedTrackMeta {
            title: "人是猫".to_string(),
            artist: "Artist".to_string(),
            artwork_url: Some("https://example.com/cat.jpg".to_string()),
            ..CachedTrackMeta::default()
        };
        assert!(should_alias_cached_track_meta_with_identities(
            "i.WmYR0bvC6expdBq",
            "6807271454",
            &cn_meta,
            Some("Humans Are Cats"),
            Some("Artist"),
            Some("i.WmYR0bvC6expdBq"),
            ids_loc.library_item_id.as_deref(),
            Some("i.WmYR0bvC6expdBq"),
            None,
        ));

        // 3. Pure uploaded track played via libraryParams (`expected_library_item_id` matches `libraryItemID`)
        //    => 0 mismatch & authoritative aliasing even without storeAdamID or cloudUniversalLibraryID!
        let mut snap_up = SharedSnapshot::default();
        snap_up.cmd_epoch = 102;
        snap_up.active = true;
        snap_up.status = "Playing".to_string();
        snap_up.pending_expectation = Some(PendingPlaybackExpectation::PlayTrack {
            cmd_epoch: 102,
            command_id: 5000,
            expected_adam_id: "i.JL1aExKS86bMzEe".to_string(),
            expected_requested_id: "i.JL1aExKS86bMzEe".to_string(),
            expected_library_item_id: ids_up.library_item_id.clone(),
            expected_title: "不是总有人陪你到终点".to_string(),
            expected_artist: "Upload Artist".to_string(),
            sent_params_summary: "mode=library".to_string(),
            sent_at: Instant::now(),
        });
        assert!(snap_up
            .evaluate_settled_play_track_with_identities(
                ids_up.primary_id.as_deref(),
                ids_up.cloud_universal_id.as_deref(),
                ids_up.library_item_id.as_deref(),
                Some("不是总有人陪你到终点"),
                Some("Upload Artist"),
                Some(11420),
                "playback_event",
            )
            .is_none());
        assert!(snap_up.pending_expectation.is_none());

        // 4. Genuine mismatch STILL detected (e.g. uploaded track erroneously falls back to `500 MILES` 1715979014)
        let mut snap_bad = SharedSnapshot::default();
        snap_bad.cmd_epoch = 103;
        snap_bad.active = true;
        snap_bad.status = "Playing".to_string();
        snap_bad.pending_expectation = Some(PendingPlaybackExpectation::PlayTrack {
            cmd_epoch: 103,
            command_id: 5000,
            expected_adam_id: "i.JL1aExKS86bMzEe".to_string(),
            expected_requested_id: "i.JL1aExKS86bMzEe".to_string(),
            expected_library_item_id: ids_up.library_item_id.clone(),
            expected_title: "不是总有人陪你到终点".to_string(),
            expected_artist: "Upload Artist".to_string(),
            sent_params_summary: "mode=library".to_string(),
            sent_at: Instant::now(),
        });
        let mismatch = snap_bad
            .evaluate_settled_play_track_with_identities(
                Some("1715979014"),
                None,
                Some("DBID:0x1111222233334444-PID:0x0000000000000001-PPID:0x0-PIPID:0x0-IKIND:eSong"),
                Some("500 MILES"),
                Some("Other Artist"),
                Some(11421),
                "playback_event",
            )
            .expect("Real track mismatch must still be detected");
        assert_eq!(mismatch.event.kind, "play_track_mismatch");
        assert_eq!(mismatch.event.actual_adam_id, "1715979014");
    }

    #[cfg(target_os = "windows")]
    #[test]
    #[ignore = "Live read-only AMPLibraryAgent eFindLibraryItems IPC verification; run with --ignored --nocapture"]
    fn live_resolve_uploaded_cloud_library_item_id() {
        let _ = init_process_com_security();
        let targets: [(&str, Option<&str>); 3] = [
            ("i.JL1aExKS86bMzEe", Some("song")),
            ("i.4YBN6lNTxl2kX64", Some("song")),
            ("i.WmYR0bvC6expdBq", Some("song")),
        ];
        let (dbid_opt, resolved) = win::live_resolve_cloud_library_items_readonly(&targets)
            .expect("live_resolve_cloud_library_items_readonly must connect to AMPLibraryAgent");
        println!(
            "[LIVE CLOUD RESOLVE] library_dbid={:?}",
            dbid_opt.map(|d| format!("0x{d:016x}"))
        );
        assert!(
            dbid_opt.is_some(),
            "AgentSession::connect() must capture non-zero library_dbid from AMPLibraryAgent"
        );
        for (cid, _) in &targets {
            let val = resolved.get(*cid);
            println!("[LIVE CLOUD RESOLVE] {cid} -> {val:?}");
            if let Some(lib_id) = val {
                assert!(
                    lib_id.starts_with("DBID:0x")
                        && lib_id.contains("-PID:0x")
                        && lib_id.contains("-PPID:0x")
                        && lib_id.contains("-PIPID:0x")
                        && lib_id.contains("-IKIND:e"),
                    "Malformed libraryItemID: {lib_id}"
                );
            }
        }
        assert!(
            !resolved.is_empty(),
            "Expected at least one uploaded cloudUniversalLibraryID to resolve on this machine"
        );
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn transient_connecting_placeholder_with_dbid1_produces_zero_mismatch_and_zero_corruption() {
        let _guard = TEST_SHARED_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_playback_mismatches();

        // Exact reproduction of 17:26:14 amlight.log regression:
        // expected=(title='Aoi' id='604748207')
        // actual=(title='正在连接…' id='DBID:0x0000000000000001-PID:0x7ecc2344fb93c26d-PPID:0x0-PIPID:0x0-IKIND:eSong' pqi=Some(11608))
        let dummy_dbid1 =
            "DBID:0x0000000000000001-PID:0x7ecc2344fb93c26d-PPID:0x0-PIPID:0x0-IKIND:eSong";
        let epoch = 9201u64;
        if let Ok(mut snap) = SHARED.write() {
            *snap = SharedSnapshot::default();
            snap.cmd_epoch = epoch;
            snap.active = true;
            snap.status = "Paused".to_string();
            snap.pending_play_tracks = true;
            snap.pqi_id = Some(11607);
            snap.transition_from_pqi = Some(11607);
            snap.adam_id = Some("604748207".to_string());
            snap.requested_track_id = Some("604748207".to_string());
            snap.requested_library_item_id = None;
            snap.title = "Aoi".to_string();
            snap.artist = "サカナクション".to_string();
            snap.artwork_url = Some("https://example.com/aoi.jpg".to_string());
            snap.duration_sec = 255.0;
            snap.awaiting_audio_onset = true;
            snap.scrubber_indeterminate = true;
            snap.can_be_positioned = false;
            snap.pending_expectation = Some(PendingPlaybackExpectation::PlayTrack {
                cmd_epoch: epoch,
                command_id: 5000,
                expected_adam_id: "604748207".to_string(),
                expected_requested_id: "604748207".to_string(),
                expected_library_item_id: None,
                expected_title: "Aoi".to_string(),
                expected_artist: "サカナクション".to_string(),
                sent_params_summary: "mode=store, title='Aoi'".to_string(),
                sent_at: Instant::now(),
            });
        }

        let connecting_with_dbid1 = PlistValue::dict([(
            "nowplaying",
            PlistValue::dict([
                ("pqiID", PlistValue::UInt(11608)),
                ("line1", PlistValue::String("正在连接…".to_string())),
                (
                    "descriptor",
                    PlistValue::dict([
                        ("kind", PlistValue::String("song".to_string())),
                        (
                            "identifiers",
                            PlistValue::dict([(
                                "libraryItemID",
                                PlistValue::String(dummy_dbid1.to_string()),
                            )]),
                        ),
                    ]),
                ),
            ]),
        )]);
        dispatch_playback_event_plist(&connecting_with_dbid1);

        assert!(
            take_pending_playback_mismatches().is_empty(),
            "正在连接… + DBID:0x0000000000000001 must NOT trigger play_track_mismatch"
        );
        {
            let snap = SHARED.read().unwrap();
            assert!(
                snap.pending_expectation.is_some(),
                "pending_expectation must remain armed past connecting DBID=1 packet"
            );
            assert_eq!(snap.title, "Aoi", "snap.title must NOT be overwritten by 正在连接…");
            assert_eq!(
                snap.adam_id.as_deref(),
                Some("604748207"),
                "snap.adam_id must NOT be overwritten by dummy DBID=1"
            );
            assert_eq!(
                snap.artwork_url.as_deref(),
                Some("https://example.com/aoi.jpg"),
                "snap.artwork_url must NOT be wiped by dummy DBID=1"
            );
            assert!(
                snap.current_descriptor.is_none(),
                "snap.current_descriptor must NOT be overwritten by dummy DBID=1"
            );
            assert_eq!(snap.pqi_id, Some(11608));
        }

        // Second connecting callback on same pqiID (including unknown-locale title + dummy DBID=1)
        // must STILL defer and preserve Aoi metadata!
        let unknown_locale_dbid1 = PlistValue::dict([(
            "nowplaying",
            PlistValue::dict([
                ("pqiID", PlistValue::UInt(11608)),
                ("line1", PlistValue::String("Łączenie…".to_string())),
                (
                    "descriptor",
                    PlistValue::dict([(
                        "identifiers",
                        PlistValue::dict([(
                            "libraryItemID",
                            PlistValue::String(dummy_dbid1.to_string()),
                        )]),
                    )]),
                ),
            ]),
        )]);
        dispatch_playback_event_plist(&unknown_locale_dbid1);
        assert!(take_pending_playback_mismatches().is_empty());
        {
            let snap = SHARED.read().unwrap();
            assert!(snap.pending_expectation.is_some());
            assert_eq!(snap.title, "Aoi");
            assert_eq!(snap.adam_id.as_deref(), Some("604748207"));
        }

        // Real settled Aoi packet arrives with storeAdamID=604748207 -> clears cleanly, 0 mismatch!
        let settled_aoi = PlistValue::dict([(
            "nowplaying",
            PlistValue::dict([
                ("pqiID", PlistValue::UInt(11608)),
                ("line1", PlistValue::String("Aoi".to_string())),
                ("line2", PlistValue::String("サカナクション — sakanaction".to_string())),
                (
                    "descriptor",
                    PlistValue::dict([(
                        "identifiers",
                        PlistValue::dict([
                            ("storeAdamID", PlistValue::String("604748207".to_string())),
                            ("libraryItemID", PlistValue::String(dummy_dbid1.to_string())),
                        ]),
                    )]),
                ),
            ]),
        )]);
        dispatch_playback_event_plist(&settled_aoi);
        assert!(take_pending_playback_mismatches().is_empty());
        {
            let snap = SHARED.read().unwrap();
            assert!(snap.pending_expectation.is_none());
            assert_eq!(snap.title, "Aoi");
            assert_eq!(snap.adam_id.as_deref(), Some("604748207"));
            assert!(snap.current_descriptor.is_some());
        }

        // Also confirm `pqi_switched` placeholder with DBID=1 preserves `requested_library_item_id`
        let real_lib_id =
            "DBID:0x1c5bff6fd121747b-PID:0x962574050271b389-PPID:0x0-PIPID:0x0-IKIND:eSong";
        let mut snap_lib = SharedSnapshot::default();
        snap_lib.cmd_epoch = 9202;
        snap_lib.requested_library_item_id = Some(real_lib_id.to_string());
        snap_lib.pending_expectation = Some(PendingPlaybackExpectation::PlayTrack {
            cmd_epoch: 9202,
            command_id: 5000,
            expected_adam_id: "i.JL1aExKS86bMzEe".to_string(),
            expected_requested_id: "i.JL1aExKS86bMzEe".to_string(),
            expected_library_item_id: Some(real_lib_id.to_string()),
            expected_title: "不是总有人陪你到终点".to_string(),
            expected_artist: "Upload Artist".to_string(),
            sent_params_summary: "mode=library".to_string(),
            sent_at: Instant::now(),
        });
        assert!(snap_lib.is_unsettled_placeholder_metadata(
            Some(dummy_dbid1),
            Some("正在连接…"),
            None,
        ));
        assert!(snap_lib
            .evaluate_settled_play_track_with_identities(
                Some(dummy_dbid1),
                None,
                Some(dummy_dbid1),
                Some("正在连接…"),
                None,
                Some(11609),
                "playback_event",
            )
            .is_none());
        assert!(snap_lib.pending_expectation.is_some());
        // Genuine wrong real catalog track STILL triggers mismatch even when descriptor also carries DBID=1
        let bad = snap_lib
            .evaluate_settled_play_track_with_identities(
                Some("604748207"),
                None,
                Some(dummy_dbid1),
                Some("Aoi"),
                Some("サカナクション"),
                Some(11609),
                "sync_queue_state",
            )
            .expect("Real wrong catalog track must still emit mismatch");
        assert_eq!(bad.event.kind, "play_track_mismatch");
        assert_eq!(bad.event.actual_adam_id, "604748207");

        clear_playback_mismatches();
        if let Ok(mut snap) = SHARED.write() {
            *snap = SharedSnapshot::default();
        }
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn deferred_pending_queue_later_waits_for_settled_primary_and_cancels_stale_epoch() {
        let _guard = TEST_SHARED_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_playback_mismatches();

        let t_lib1 = sample_track("i.WmYR0bvC6expdBq", None, "人是猫", "张卡斯 / 洛天依");
        let t_lib2 = sample_track("i.4YBN6lNTxl2kX64", None, "my strange addiction", "小心鱼");
        let t_cat = sample_track("604748207", Some("604748207"), "Aoi", "サカナクション");

        let now = Instant::now();
        // 1. `storeParams` start preserves FIFO order with `"queueLater"`
        let p_store = PendingQueueLater::new(
            701,
            vec![
                PlannedPlaybackSegment::Library {
                    tracks: vec![t_lib1.clone()],
                },
                PlannedPlaybackSegment::Store {
                    tracks: vec![t_cat.clone()],
                    selected_index: 0,
                },
            ],
            false,
            now,
        )
        .expect("store pending queue");
        assert_eq!(p_store.queue_action, "queueLater");
        assert!(matches!(
            p_store.runs.front(),
            Some(PlannedPlaybackSegment::Library { .. })
        ));

        // 2. `libraryParams` start reverses runs with `"queueNext"` so prepends keep exact order
        let mut p_lib = PendingQueueLater::new(
            702,
            vec![
                PlannedPlaybackSegment::Library {
                    tracks: vec![t_lib2.clone()],
                },
                PlannedPlaybackSegment::Store {
                    tracks: vec![t_cat.clone()],
                    selected_index: 0,
                },
            ],
            true,
            now,
        )
        .expect("library pending queue");
        assert_eq!(p_lib.queue_action, "queueNext");
        assert!(matches!(
            p_lib.runs.front(),
            Some(PlannedPlaybackSegment::Store { .. })
        ));

        // 3. Drive real `dispatch_playback_event_plist`: must WAIT across outgoing pqi AND
        //    `"正在连接…"` + `DBID:0x1` placeholder, and ONLY emit DispatchNext after settled `Aoi`!
        let epoch = 701u64;
        if let Ok(mut snap) = SHARED.write() {
            *snap = SharedSnapshot::default();
            snap.cmd_epoch = epoch;
            snap.resolved_epoch = epoch;
            snap.settled_play_epoch = 0;
            snap.active = true;
            snap.status = "Paused".to_string();
            snap.pending_play_tracks = true;
            snap.pqi_id = Some(11195);
            snap.transition_from_pqi = Some(11195);
            snap.adam_id = Some("604748207".to_string());
            snap.requested_track_id = Some("604748207".to_string());
            snap.title = "Aoi".to_string();
            snap.track_started_at = Some(now);
            snap.pending_expectation = Some(PendingPlaybackExpectation::PlayTrack {
                cmd_epoch: epoch,
                command_id: 5000,
                expected_adam_id: "604748207".to_string(),
                expected_requested_id: "604748207".to_string(),
                expected_library_item_id: None,
                expected_title: "Aoi".to_string(),
                expected_artist: "サカナクション".to_string(),
                sent_params_summary: "mode=store".to_string(),
                sent_at: now,
            });
        }
        {
            let snap = SHARED.read().unwrap();
            assert_eq!(
                p_store.evaluate(&snap, Some(0), now),
                PendingQueueLaterAction::Wait,
                "Must wait while pending_play_tracks is still true"
            );
        }

        // Stale outgoing callback for `人是猫` (pqi=11195) must be ignored & keep waiting!
        let stale_outgoing = PlistValue::dict([(
            "nowplaying",
            PlistValue::dict([
                ("pqiID", PlistValue::UInt(11195)),
                ("line1", PlistValue::String("人是猫".to_string())),
                (
                    "descriptor",
                    PlistValue::dict([(
                        "identifiers",
                        PlistValue::dict([(
                            "cloudUniversalLibraryID",
                            PlistValue::String("i.WmYR0bvC6expdBq".to_string()),
                        )]),
                    )]),
                ),
            ]),
        )]);
        dispatch_playback_event_plist(&stale_outgoing);
        assert!(take_pending_playback_mismatches().is_empty());
        {
            let snap = SHARED.read().unwrap();
            assert_eq!(snap.settled_play_epoch, 0);
            assert_eq!(
                p_store.evaluate(&snap, Some(0), now),
                PendingQueueLaterAction::Wait
            );
        }

        // Intermediate `"正在连接…"` + `DBID=1` on fresh pqi=11200 must STILL keep waiting!
        let placeholder_evt = PlistValue::dict([(
            "nowplaying",
            PlistValue::dict([
                ("pqiID", PlistValue::UInt(11200)),
                ("line1", PlistValue::String("正在连接…".to_string())),
                (
                    "descriptor",
                    PlistValue::dict([(
                        "identifiers",
                        PlistValue::dict([(
                            "libraryItemID",
                            PlistValue::String(
                                "DBID:0x0000000000000001-PID:0x7ecc2344fb93c26d-PPID:0x0-PIPID:0x0-IKIND:eSong"
                                    .to_string(),
                            ),
                        )]),
                    )]),
                ),
            ]),
        )]);
        dispatch_playback_event_plist(&placeholder_evt);
        assert!(take_pending_playback_mismatches().is_empty());
        {
            let snap = SHARED.read().unwrap();
            assert_eq!(snap.pqi_id, Some(11200));
            assert_eq!(snap.settled_play_epoch, 0);
            assert_eq!(
                p_store.evaluate(&snap, Some(0), now),
                PendingQueueLaterAction::Wait,
                "Must NOT flush queueLater while primary track is still 正在连接…"
            );
        }

        // Settled `Aoi` arrives on pqi=11200 -> settled_play_epoch advances & DispatchNext fires!
        let settled_evt = PlistValue::dict([(
            "nowplaying",
            PlistValue::dict([
                ("pqiID", PlistValue::UInt(11200)),
                ("line1", PlistValue::String("Aoi".to_string())),
                ("line2", PlistValue::String("サカナクション — sakanaction".to_string())),
                (
                    "descriptor",
                    PlistValue::dict([(
                        "identifiers",
                        PlistValue::dict([("storeAdamID", PlistValue::String("604748207".to_string()))]),
                    )]),
                ),
            ]),
        )]);
        dispatch_playback_event_plist(&settled_evt);
        assert!(take_pending_playback_mismatches().is_empty());
        {
            let snap = SHARED.read().unwrap();
            assert_eq!(snap.settled_play_epoch, epoch);
            assert_eq!(
                p_store.evaluate(&snap, Some(0), now),
                PendingQueueLaterAction::DispatchNext,
                "Must flush queueLater once primary track has truly settled"
            );
        }

        // 4. Rapid re-click bumps cmd_epoch -> old epoch is IMMEDIATELY discarded!
        {
            let mut snap = SHARED.write().unwrap();
            snap.cmd_epoch = epoch + 1;
            assert_eq!(
                p_store.evaluate(&snap, Some(0), now),
                PendingQueueLaterAction::Discard,
                "Stale cmd_epoch must be discarded immediately after rapid re-click"
            );

            // Stopped / inactive snapshot -> discarded!
            snap.cmd_epoch = 702;
            snap.resolved_epoch = 702;
            snap.settled_play_epoch = 702;
            snap.status = "Stopped".to_string();
            assert_eq!(
                p_lib.evaluate(&snap, Some(0), now),
                PendingQueueLaterAction::Discard
            );

            // Multi-segment async store wait: waits until up_next grows or step timeout elapses
            snap.status = "Playing".to_string();
            snap.active = true;
            p_lib.awaiting_store_run_since = Some((now, 2));
            assert_eq!(
                p_lib.evaluate(&snap, Some(2), now + Duration::from_millis(100)),
                PendingQueueLaterAction::Wait
            );
            assert_eq!(
                p_lib.evaluate(&snap, Some(3), now + Duration::from_millis(100)),
                PendingQueueLaterAction::DispatchNext
            );
            assert_eq!(
                p_lib.evaluate(
                    &snap,
                    Some(2),
                    now + PENDING_QUEUE_LATER_STORE_STEP_WAIT + Duration::from_millis(10)
                ),
                PendingQueueLaterAction::DispatchNext
            );

            // Expired armed_at -> discarded!
            p_lib.awaiting_store_run_since = None;
            assert_eq!(
                p_lib.evaluate(
                    &snap,
                    Some(0),
                    now + PENDING_QUEUE_LATER_MAX_AGE + Duration::from_millis(1)
                ),
                PendingQueueLaterAction::Discard
            );
        }

        clear_playback_mismatches();
        if let Ok(mut snap) = SHARED.write() {
            *snap = SharedSnapshot::default();
        }
    }

    #[cfg(target_os = "windows")]
    #[test]
    #[ignore = "Live SILENT AMPLibraryAgent libraryParams playback verification; run with --ignored --nocapture"]
    fn live_play_uploaded_cloud_library_track_verify() {
        let _guard = TEST_SHARED_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _ = init_process_com_security();

        let tracks = vec![
            sample_track("i.JL1aExKS86bMzEe", None, "不是总有人陪你到终点", ""),
            sample_track("i.4YBN6lNTxl2kX64", None, "my strange addiction", ""),
            sample_track("i.WmYR0bvC6expdBq", None, "人是猫", ""),
            sample_track("604748207", Some("604748207"), "Aoi", "サカナクション"),
        ];

        let steps = win::live_play_uploaded_cloud_library_verify(
            &tracks,
            &[(0, "不是总有人陪你到终点"), (1, "my strange addiction")],
        )
        .expect("live_play_uploaded_cloud_library_verify must connect and run cleanly");

        assert_eq!(steps.len(), 2);

        // Step 1: Start on `i.JL1aExKS86bMzEe` (`不是总有人陪你到终点`), queue remaining tracks
        let step0 = &steps[0];
        println!(
            "[LIVE LIBRARY PLAY STEP 0] req={} resolved={:?} play_err={} queue_later_errs={:?}",
            step0.requested_id,
            step0.resolved_library_item_id,
            step0.play_err,
            step0.queue_later_errs
        );
        println!("[LIVE LIBRARY PLAY STEP 0] current={:?}", step0.current);
        println!("[LIVE LIBRARY PLAY STEP 0] up_next={:?}", step0.up_next);

        assert_eq!(step0.play_err, 0, "StartOrQueuePlayback(play) must return err=0");
        assert!(
            !step0.queue_later_errs.is_empty(),
            "Expected queueLater calls for remaining tracks"
        );
        for &(mode, len, err) in &step0.queue_later_errs {
            assert_eq!(
                err, 0,
                "queueLater ({mode}, len={len}) returned err={err} (expected 0!)"
            );
        }
        let cur0 = step0
            .current
            .as_ref()
            .expect("GetPlayQueueState must return a current item for step 0");
        let step0_matched = cur0.line1.contains("不是总有人陪你到终点")
            || step0
                .resolved_library_item_id
                .as_deref()
                .is_some_and(|el| cur0.library_item_id.as_deref() == Some(el))
            || cur0.cloud_id.as_deref() == Some("i.JL1aExKS86bMzEe");
        assert!(
            step0_matched,
            "current item must actually be 不是总有人陪你到终点 (got {:?})",
            cur0
        );
        assert!(
            !cur0.line1.eq_ignore_ascii_case("Aoi")
                && !cur0.line1.eq_ignore_ascii_case("500 MILES"),
            "current item must NOT remain stuck on previous track (got {:?})",
            cur0
        );
        assert!(
            !step0.up_next.is_empty(),
            "upNext must contain remaining queued tracks after queueLater"
        );
        let up_next_has_addiction = step0.up_next.iter().any(|u| {
            u.line1.to_lowercase().contains("my strange addiction")
                || u.cloud_id.as_deref() == Some("i.4YBN6lNTxl2kX64")
        });
        assert!(
            up_next_has_addiction,
            "upNext should contain my strange addiction (got {:?})",
            step0.up_next
        );

        // Step 2: Switch directly to `i.4YBN6lNTxl2kX64` (`my strange addiction`)
        let step1 = &steps[1];
        println!(
            "[LIVE LIBRARY PLAY STEP 1] req={} resolved={:?} play_err={} queue_later_errs={:?}",
            step1.requested_id,
            step1.resolved_library_item_id,
            step1.play_err,
            step1.queue_later_errs
        );
        println!("[LIVE LIBRARY PLAY STEP 1] current={:?}", step1.current);
        println!("[LIVE LIBRARY PLAY STEP 1] up_next={:?}", step1.up_next);

        assert_eq!(
            step1.play_err, 0,
            "StartOrQueuePlayback(play) for step 1 must return err=0"
        );
        for &(mode, len, err) in &step1.queue_later_errs {
            assert_eq!(
                err, 0,
                "step 1 queueLater ({mode}, len={len}) returned err={err}"
            );
        }
        let cur1 = step1
            .current
            .as_ref()
            .expect("GetPlayQueueState must return a current item for step 1");
        let step1_matched = cur1.line1.to_lowercase().contains("my strange addiction")
            || step1
                .resolved_library_item_id
                .as_deref()
                .is_some_and(|el| cur1.library_item_id.as_deref() == Some(el))
            || cur1.cloud_id.as_deref() == Some("i.4YBN6lNTxl2kX64");
        assert!(
            step1_matched,
            "current item must switch to my strange addiction (got {:?})",
            cur1
        );
    }

    #[cfg(target_os = "windows")]
    #[test]
    #[ignore = "Live SILENT bidirectional mixed-playlist switching E2E verification; run with --ignored --nocapture"]
    fn live_mixed_playlist_bidirectional_switch_verify() {
        let _guard = TEST_SHARED_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _ = init_process_com_security();
        clear_playback_mismatches();

        struct SilentWorkerGuard {
            prev_vol: f64,
        }
        impl Drop for SilentWorkerGuard {
            fn drop(&mut self) {
                let _ = control("stop", None);
                let _ = control("volume", Some(self.prev_vol.clamp(0.0, 1.0)));
                let _ = disconnect_agent();
                set_saved_volume(self.prev_vol);
            }
        }

        let prev_vol = get_saved_volume();
        // Mute BEFORE connect so AMPLibraryAgent starts completely silent.
        set_saved_volume(0.0);
        let _silent = SilentWorkerGuard { prev_vol };

        let status0 = ensure_agent_connected().expect("ensure_agent_connected must succeed");
        let _ = control("volume", Some(0.0)).expect("SetVolume(0.0) must succeed");
        println!(
            "[LIVE MIXED SWITCH] Connected pid={:?} client_id={} vol={:.2}",
            status0.agent_pid, status0.client_id, status0.volume
        );

        let playlist = vec![
            sample_track("1715979014", Some("1715979014"), "500 MILES", "The Journeymen"),
            sample_track("1731472752", Some("1731472752"), "The Finals", "Embroidery"),
            sample_track("1795905600", Some("1795905600"), "怪獣", "サカナクション"),
            sample_track("1542182776", Some("1542182776"), "夜に駆ける", "YOASOBI"),
            sample_track("1857545617", Some("1857545617"), "起风了", "买辣椒也用券"),
            sample_track("604748207", Some("604748207"), "Aoi", "サカナクション"),
            sample_track("i.WmYR0bvC6expdBq", None, "人是猫", "张卡斯 / 洛天依"),
            sample_track("i.4YBN6lNTxl2kX64", None, "my strange addiction", "小心鱼"),
            sample_track("i.JL1aExKS86bMzEe", None, "不是总有人陪你到终点", "小心鱼"),
        ];

        let item_matches = |item: &win::LiveQueueItemSnapshot,
                            expected_id: &str,
                            expected_title: &str|
         -> bool {
            if is_transient_playback_placeholder_title(&item.line1) {
                return false;
            }
            if item.primary_id.as_deref() == Some(expected_id)
                || item.cloud_id.as_deref() == Some(expected_id)
            {
                return true;
            }
            let l1 = item.line1.to_lowercase();
            let et = expected_title.to_lowercase();
            !et.is_empty() && l1.contains(&et)
        };

        let wait_settled = |expected_id: &str,
                            expected_title: &str,
                            expect_up_next_ids: &[(&str, &str)],
                            timeout_ms: u64|
         -> (Option<win::LiveQueueItemSnapshot>, Vec<win::LiveQueueItemSnapshot>) {
            let deadline = Instant::now() + Duration::from_millis(timeout_ms);
            let mut latest_cur = None;
            let mut latest_up = Vec::new();
            while Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(180));
                if let Ok((cur, up)) = win::test_query_live_queue_sections() {
                    let cur_ok = cur
                        .as_ref()
                        .is_some_and(|c| item_matches(c, expected_id, expected_title));
                    let up_ok = expect_up_next_ids.iter().all(|&(eid, et)| {
                        up.iter().any(|u| item_matches(u, eid, et))
                    });
                    latest_cur = cur;
                    latest_up = up;
                    if cur_ok && up_ok {
                        break;
                    }
                }
            }
            (latest_cur, latest_up)
        };

        let mut failures: Vec<String> = Vec::new();

        // Case 1: Start on AM catalog (`Aoi`, index 5) -> current IS `Aoi`, up_next has uploaded tail
        let _ = play_tracks(playlist.clone(), 5).expect("Case 1 play_tracks(Aoi) failed");
        let (cur1, up1) = wait_settled(
            "604748207",
            "Aoi",
            &[
                ("i.WmYR0bvC6expdBq", "人是猫"),
                ("i.4YBN6lNTxl2kX64", "my strange addiction"),
                ("i.JL1aExKS86bMzEe", "不是总有人陪你到终点"),
            ],
            5500,
        );
        println!("[CASE 1: AM Aoi (idx 5)] current={cur1:?}");
        println!("[CASE 1: AM Aoi (idx 5)] up_next={up1:?}");
        if !cur1
            .as_ref()
            .is_some_and(|c| item_matches(c, "604748207", "Aoi"))
        {
            failures.push(format!("Case 1 current expected Aoi(604748207), got {cur1:?}"));
        }
        for &(eid, et) in &[
            ("i.WmYR0bvC6expdBq", "人是猫"),
            ("i.4YBN6lNTxl2kX64", "my strange addiction"),
            ("i.JL1aExKS86bMzEe", "不是总有人陪你到终点"),
        ] {
            if !up1.iter().any(|u| item_matches(u, eid, et)) {
                failures.push(format!("Case 1 up_next missing {et}({eid}), got {up1:?}"));
            }
        }

        // Case 2: Immediately switch in SAME session to Uploaded (`人是猫`, index 6)
        let _ = play_tracks(playlist.clone(), 6).expect("Case 2 play_tracks(人是猫) failed");
        let (cur2, up2) = wait_settled(
            "i.WmYR0bvC6expdBq",
            "人是猫",
            &[
                ("i.4YBN6lNTxl2kX64", "my strange addiction"),
                ("i.JL1aExKS86bMzEe", "不是总有人陪你到终点"),
            ],
            5500,
        );
        // Also allow a brief settle tick so deferred `queueNext` places the playlist tail at up_next[0..2]
        let (cur2, up2) = {
            let deadline2 = Instant::now() + Duration::from_millis(1500);
            let mut c = cur2;
            let mut u = up2;
            while Instant::now() < deadline2 {
                let head_ok = u.first().is_some_and(|x| {
                    item_matches(x, "i.4YBN6lNTxl2kX64", "my strange addiction")
                }) && u.get(1).is_some_and(|x| {
                    item_matches(x, "i.JL1aExKS86bMzEe", "不是总有人陪你到终点")
                });
                if head_ok {
                    break;
                }
                std::thread::sleep(Duration::from_millis(120));
                if let Ok((nc, nu)) = win::test_query_live_queue_sections() {
                    c = nc;
                    u = nu;
                }
            }
            (c, u)
        };
        println!("[CASE 2: Uploaded 人是猫 (idx 6)] current={cur2:?}");
        println!(
            "[CASE 2: Uploaded 人是猫 (idx 6)] up_next_head={:?} (total={})",
            &up2[..up2.len().min(4)],
            up2.len()
        );
        if !cur2
            .as_ref()
            .is_some_and(|c| item_matches(c, "i.WmYR0bvC6expdBq", "人是猫"))
        {
            failures.push(format!(
                "Case 2 current expected 人是猫(i.WmYR0bvC6expdBq), got {cur2:?}"
            ));
        }
        if !up2.first().is_some_and(|u| {
            item_matches(u, "i.4YBN6lNTxl2kX64", "my strange addiction")
        }) || !up2.get(1).is_some_and(|u| {
            item_matches(u, "i.JL1aExKS86bMzEe", "不是总有人陪你到终点")
        }) {
            failures.push(format!(
                "Case 2 up_next[0..2] expected [my strange addiction, 不是总有人陪你到终点], got {:?}",
                &up2[..up2.len().min(4)]
            ));
        }

        // Case 3: Immediately switch in SAME session back to AM catalog (`500 MILES`, index 0)
        let _ = play_tracks(playlist.clone(), 0).expect("Case 3 play_tracks(500 MILES) failed");
        let (cur3, up3) = wait_settled(
            "1715979014",
            "500 MILES",
            &[("i.WmYR0bvC6expdBq", "人是猫")],
            5500,
        );
        println!("[CASE 3: AM 500 MILES (idx 0)] current={cur3:?}");
        println!("[CASE 3: AM 500 MILES (idx 0)] up_next_len={}", up3.len());
        if !cur3
            .as_ref()
            .is_some_and(|c| item_matches(c, "1715979014", "500 MILES"))
        {
            failures.push(format!(
                "Case 3 current expected 500 MILES(1715979014), got {cur3:?}"
            ));
        }

        // Case 4: Immediately switch in SAME session back to Uploaded (`不是总有人陪你到终点`, index 8)
        let _ = play_tracks(playlist.clone(), 8)
            .expect("Case 4 play_tracks(不是总有人陪你到终点) failed");
        let (cur4, up4) = wait_settled("i.JL1aExKS86bMzEe", "不是总有人陪你到终点", &[], 5500);
        println!("[CASE 4: Uploaded 不是总有人陪你到终点 (idx 8)] current={cur4:?}");
        println!("[CASE 4: Uploaded 不是总有人陪你到终点 (idx 8)] up_next={up4:?}");
        if !cur4
            .as_ref()
            .is_some_and(|c| item_matches(c, "i.JL1aExKS86bMzEe", "不是总有人陪你到终点"))
        {
            failures.push(format!(
                "Case 4 current expected 不是总有人陪你到终点(i.JL1aExKS86bMzEe), got {cur4:?}"
            ));
        }

        // Case 5: Switch to AM catalog (`Aoi`, index 5), wait for settle + deferred queueLater flush,
        // then send SkipNext (5007) -> verify seamless advance from AM catalog Aoi to Uploaded 人是猫!
        let _ = play_tracks(playlist.clone(), 5).expect("Case 5 play_tracks(Aoi) failed");
        let (cur5a, up5a) = wait_settled(
            "604748207",
            "Aoi",
            &[("i.WmYR0bvC6expdBq", "人是猫")],
            5500,
        );
        println!("[CASE 5a: AM Aoi settled before SkipNext] current={cur5a:?} up_next_len={}", up5a.len());
        if !cur5a
            .as_ref()
            .is_some_and(|c| item_matches(c, "604748207", "Aoi"))
        {
            failures.push(format!(
                "Case 5a current expected Aoi(604748207) before SkipNext, got {cur5a:?}"
            ));
        }
        let _ = control("next", None).expect("Case 5 SkipNext failed");
        let (cur5b, up5b) = wait_settled("i.WmYR0bvC6expdBq", "人是猫", &[], 5500);
        println!("[CASE 5b: SkipNext -> Uploaded 人是猫] current={cur5b:?} up_next_len={}", up5b.len());
        if !cur5b
            .as_ref()
            .is_some_and(|c| item_matches(c, "i.WmYR0bvC6expdBq", "人是猫"))
        {
            failures.push(format!(
                "Case 5b SkipNext expected 人是猫(i.WmYR0bvC6expdBq), got {cur5b:?}"
            ));
        }

        // Case 6: From Uploaded `人是猫` (with pos <= 3.0s), send SkipPrevious -> seamlessly goes back to `Aoi`!
        let _ = control("prev", None).expect("Case 6 SkipPrevious failed");
        let (cur6, up6) = wait_settled("604748207", "Aoi", &[], 5500);
        println!("[CASE 6: SkipPrevious -> AM Aoi] current={cur6:?} up_next_len={}", up6.len());
        if !cur6
            .as_ref()
            .is_some_and(|c| item_matches(c, "604748207", "Aoi"))
        {
            failures.push(format!(
                "Case 6 SkipPrevious expected Aoi(604748207), got {cur6:?}"
            ));
        }

        let status_end = get_agent_status();
        let mismatches = take_pending_playback_mismatches();
        println!(
            "[LIVE MIXED SWITCH SUMMARY] end_pid={:?} client_id={} mismatch_count={} mismatches={:?}",
            status_end.agent_pid,
            status_end.client_id,
            mismatches.len(),
            mismatches
        );

        assert_eq!(
            status_end.agent_pid, status0.agent_pid,
            "All 6 cases must stay in ONE single AMPLibraryAgent session without restart"
        );
        assert!(
            failures.is_empty(),
            "Bidirectional switch failures:\n{}",
            failures.join("\n")
        );
        assert!(
            mismatches.is_empty(),
            "Expected 0 playback mismatches across all 6 cases, got: {:?}",
            mismatches
        );
    }

    #[test]
    fn insert_track_after_current_in_queue_semantics() {
        let cur = sample_track("100", Some("100"), "Current", "Artist");
        let t1 = sample_track("101", Some("101"), "Track 1", "Artist");
        let t2 = sample_track("102", Some("102"), "Track 2", "Artist");
        let t3 = sample_track("103", Some("103"), "Track 3", "Artist");
        let t4 = sample_track("104", Some("104"), "Track 4", "Artist");
        let a = sample_track("201", Some("201"), "Next A", "Artist A");
        let b = sample_track("202", Some("202"), "Next B", "Artist B");

        // 1. Insert after index 0
        let mut q = vec![cur.clone(), t1.clone(), t2.clone()];
        let idx = insert_track_after_current_in_queue(&mut q, a.clone(), Some(0), None);
        assert_eq!(idx, 1);
        assert_eq!(
            q.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(),
            vec!["100", "201", "101", "102"]
        );

        // 2. Insert mid-queue at index 3
        let mut q_mid = vec![cur.clone(), t1.clone(), t2.clone(), t3.clone(), t4.clone()];
        let idx_mid = insert_track_after_current_in_queue(&mut q_mid, a.clone(), Some(3), None);
        assert_eq!(idx_mid, 4);
        assert_eq!(
            q_mid.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(),
            vec!["100", "101", "102", "103", "201", "104"]
        );

        // 3. Two consecutive Play Next insertions -> LIFO-at-head `[cur, B, A, old_next]`
        let mut q_lifo = vec![cur.clone(), t1.clone()];
        assert_eq!(
            insert_track_after_current_in_queue(&mut q_lifo, a.clone(), Some(0), None),
            1
        );
        assert_eq!(
            insert_track_after_current_in_queue(&mut q_lifo, b.clone(), Some(0), None),
            1
        );
        assert_eq!(
            q_lifo.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(),
            vec!["100", "202", "201", "101"]
        );

        // 4. Non-empty queue with `cur_pos = None` inserts at `1.min(len)`
        let mut q_none = vec![cur.clone(), t1.clone()];
        let idx_none = insert_track_after_current_in_queue(&mut q_none, a.clone(), None, None);
        assert_eq!(idx_none, 1);
        assert_eq!(
            q_none.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(),
            vec!["100", "201", "101"]
        );

        // 5. Empty queue WITH valid `current_fallback` pushes `[cur, track]` and returns 1
        let mut q_empty_fb = Vec::new();
        let idx_fb =
            insert_track_after_current_in_queue(&mut q_empty_fb, a.clone(), None, Some(cur.clone()));
        assert_eq!(idx_fb, 1);
        assert_eq!(
            q_empty_fb.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(),
            vec!["100", "201"]
        );

        // 6. Empty queue with whitespace-only fallback title or `None` pushes `[track]` and returns 0
        let blank_cur = sample_track("999", None, "   ", "Artist");
        let mut q_empty_blank = Vec::new();
        assert_eq!(
            insert_track_after_current_in_queue(&mut q_empty_blank, a.clone(), None, Some(blank_cur)),
            0
        );
        assert_eq!(
            q_empty_blank.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(),
            vec!["201"]
        );

        let mut q_empty_none = Vec::new();
        assert_eq!(
            insert_track_after_current_in_queue(&mut q_empty_none, a.clone(), None, None),
            0
        );
        assert_eq!(
            q_empty_none.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(),
            vec!["201"]
        );
    }

    #[test]
    fn find_track_pos_meta_fallback_and_shared_snapshot_queue_next() {
        let mut t0 = sample_track("100", Some("100"), "First Song", "Artist One");
        t0.audio_traits = vec!["lossless".to_string()];
        let t1 = sample_track("101", Some("101"), "Aoi (Remastered)", "サカナクション");
        let t2 = sample_track("102", Some("102"), "Third Song", "Artist Three");
        let mut next_tr = sample_track("i.libWithCat", Some("604748207"), "Queued Next", "Next Artist");
        next_tr.audio_traits = vec!["hi-res-lossless".to_string(), "lossless".to_string()];
        next_tr.artwork_url = Some("https://example.com/art.jpg".to_string());

        let queue = vec![t0.clone(), t1.clone(), t2.clone()];
        let empty_cache = HashMap::new();

        // Fallback matches normalized title + artist when IDs aren't matched yet
        let matched = find_track_pos_in_queue_with_meta_fallback(
            &queue,
            Some("999999"),
            None,
            None,
            None,
            "aoi",
            "サカナクション",
            &empty_cache,
        );
        assert_eq!(matched, Some(1));

        // Apply to SharedSnapshot with existing queue -> inserts after index 1, caches meta & traits
        let mut snap = SharedSnapshot::default();
        snap.active = true;
        snap.status = "Playing".to_string();
        snap.title = "Aoi".to_string();
        snap.artist = "サカナクション".to_string();
        snap.queue_tracks = queue;

        let seq_before = state_seq();
        let (ins_idx, smtc) = apply_queue_next_to_shared_snapshot(
            &mut snap,
            next_tr.clone(),
            &empty_cache,
            None,
        );
        bump_state_seq();
        assert!(state_seq() > seq_before, "bump_state_seq must advance state_seq");
        assert_eq!(ins_idx, 2);
        assert_eq!(smtc.title, "Aoi");
        assert_eq!(
            snap.queue_tracks
                .iter()
                .map(|t| t.id.as_str())
                .collect::<Vec<_>>(),
            vec!["100", "101", "i.libWithCat", "102"]
        );
        assert!(snap.track_cache.contains_key("604748207"));
        assert!(snap.track_cache.contains_key("i.libWithCat"));
        assert_eq!(
            snap.track_traits_cache.get("604748207").map(Vec::as_slice),
            Some(&["hi-res-lossless".to_string(), "lossless".to_string()][..])
        );

        // Apply to SharedSnapshot when `queue_tracks` was empty (external live queue seeded)
        let mut ext_snap = SharedSnapshot::default();
        ext_snap.active = true;
        ext_snap.status = "Playing".to_string();
        ext_snap.adam_id = Some("100".to_string());
        ext_snap.title = "First Song".to_string();
        ext_snap.artist = "Artist One".to_string();
        let (ext_idx, _) = apply_queue_next_to_shared_snapshot(
            &mut ext_snap,
            next_tr.clone(),
            &empty_cache,
            Some(vec![t0.clone(), t2.clone()]),
        );
        assert_eq!(ext_idx, 1);
        assert_eq!(
            ext_snap
                .queue_tracks
                .iter()
                .map(|t| t.id.as_str())
                .collect::<Vec<_>>(),
            vec!["100", "i.libWithCat", "102"]
        );
    }

    #[test]
    fn build_queue_next_segment_and_plist_structure() {
        // 1. Catalog track -> `storeParams` with top-level `"action": "queueNext"`
        let mut cat = sample_track("604748207", Some("604748207"), "Aoi", "サカナクション");
        cat.audio_traits = vec!["lossless".to_string()];
        assert!(matches!(
            build_queue_next_segment(&cat),
            PlannedPlaybackSegment::Store { ref tracks, selected_index: 0 } if tracks.len() == 1
        ));
        let store_plist =
            build_queue_next_plist(&cat, None).expect("catalog queueNext plist must build");
        assert_eq!(
            store_plist.get("action").and_then(PlistValue::as_str),
            Some("queueNext"),
            "storeParams queueNext MUST carry top-level action=queueNext"
        );
        assert!(
            store_plist.get("libraryParams").is_none(),
            "storeParams queueNext must NOT carry libraryParams"
        );
        let store_items = store_plist
            .get("storeParams")
            .and_then(|d| d.get("items"))
            .and_then(PlistValue::as_array)
            .expect("storeParams.items array");
        assert_eq!(store_items.len(), 1);
        assert_eq!(
            store_items[0].get("id").and_then(PlistValue::as_str),
            Some("604748207")
        );
        assert!(
            store_items[0]
                .get("attributes")
                .and_then(|a| a.get("audioTraits"))
                .and_then(PlistValue::as_array)
                .is_some_and(|arr| arr.iter().any(|v| v.as_str() == Some("lossless"))),
            "storeParams item must preserve attributes.audioTraits"
        );

        // Library track WITH numeric catalog_id also routes to `storeParams`
        let lib_with_cat = sample_track("i.abc123", Some("1715979014"), "500 MILES", "Artist");
        assert!(matches!(
            build_queue_next_segment(&lib_with_cat),
            PlannedPlaybackSegment::Store { .. }
        ));

        // 2. Uploaded `i.*` track (without numeric catalog_id) -> `libraryParams` with nested `"action": "queueNext"`
        let uploaded = sample_track("i.WmYR0bvC6expdBq", None, "人是猫", "张卡斯 / 洛天依");
        assert!(matches!(
            build_queue_next_segment(&uploaded),
            PlannedPlaybackSegment::Library { ref tracks } if tracks.len() == 1
        ));
        assert!(
            build_queue_next_plist(&uploaded, None).is_err(),
            "uploaded track without resolved libraryItemID must fail cleanly"
        );
        let lib_id = "DBID:0x0000000000001234-PID:0x1122334455667788-PPID:0x0-PIPID:0x0-IKIND:eSong";
        let lib_plist = build_queue_next_plist(&uploaded, Some(lib_id))
            .expect("uploaded queueNext plist must build");
        assert!(
            lib_plist.get("action").is_none(),
            "libraryParams queueNext must NOT place action at top level"
        );
        assert!(
            lib_plist.get("storeParams").is_none(),
            "libraryParams queueNext must NOT carry storeParams"
        );
        let lp = lib_plist
            .get("libraryParams")
            .expect("libraryParams dict must exist");
        assert_eq!(
            lp.get("action").and_then(PlistValue::as_str),
            Some("queueNext"),
            "action=queueNext MUST live inside libraryParams"
        );
        assert_eq!(lp.get("shuffle").and_then(PlistValue::as_str), Some("off"));
        assert_eq!(lp.get("queueAfterID").and_then(PlistValue::as_u64), Some(0));
        let lib_items = lp
            .get("items")
            .and_then(PlistValue::as_array)
            .expect("libraryParams.items array");
        assert_eq!(lib_items.len(), 1);
        assert_eq!(
            lib_items[0].get("kind").and_then(PlistValue::as_str),
            Some("song")
        );
        assert_eq!(
            lib_items[0]
                .get("identifiers")
                .and_then(|i| i.get("libraryItemID"))
                .and_then(PlistValue::as_str),
            Some(lib_id)
        );

        // Uploaded music video preserves `kind = "musicVideo"`
        let mut uploaded_mv = sample_track("i.mv123", None, "Uploaded MV", "Artist");
        uploaded_mv.kind = Some("music-videos".to_string());
        let mv_lib_id =
            "DBID:0x0000000000001234-PID:0x9988776655443322-PPID:0x0-PIPID:0x0-IKIND:eMusicVideo";
        let mv_plist = build_queue_next_plist(&uploaded_mv, Some(mv_lib_id))
            .expect("uploaded MV queueNext plist must build");
        let mv_items = mv_plist
            .get("libraryParams")
            .and_then(|d| d.get("items"))
            .and_then(PlistValue::as_array)
            .expect("MV libraryParams.items");
        assert_eq!(
            mv_items[0].get("kind").and_then(PlistValue::as_str),
            Some("musicVideo")
        );
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn pending_user_queue_next_defers_until_settled_and_queue_later_drained_and_cancels_on_epoch() {
        let _guard = TEST_SHARED_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_playback_mismatches();

        let track_a = sample_track("1001", Some("1001"), "Song A", "Artist A");
        let track_b = sample_track("i.WmYR0bvC6expdBq", None, "Song B", "Artist B");

        let now = Instant::now();
        let epoch = 810u64;
        let mut pending = PendingUserQueueNext::new(epoch, track_a.clone(), now);
        pending.enqueue(track_b.clone(), now + Duration::from_millis(20));

        // Oldest-first FIFO ordering inside `entries` ensures A dispatches first then B prepends
        // ahead of A at `upNext[0]`, yielding `[B, A, old_next]`!
        assert_eq!(
            pending
                .entries
                .iter()
                .map(|e| (e.track.id.as_str(), e.cmd_epoch))
                .collect::<Vec<_>>(),
            vec![("1001", epoch), ("i.WmYR0bvC6expdBq", epoch)]
        );

        // 1. Primary play still settling (`pending_play_tracks = true`) -> Wait
        if let Ok(mut snap) = SHARED.write() {
            *snap = SharedSnapshot::default();
            snap.cmd_epoch = epoch;
            snap.resolved_epoch = epoch;
            snap.settled_play_epoch = 0;
            snap.active = true;
            snap.status = "Paused".to_string();
            snap.pending_play_tracks = true;
            snap.pqi_id = Some(22001);
            snap.transition_from_pqi = Some(22001);
            snap.adam_id = Some("604748207".to_string());
            snap.requested_track_id = Some("604748207".to_string());
            snap.title = "Aoi".to_string();
            snap.track_started_at = Some(now);
        }
        {
            let snap = SHARED.read().unwrap();
            assert_eq!(
                pending.evaluate(&snap, false, Some(0), now),
                PendingUserQueueNextAction::Wait,
                "Must wait while primary play is still settling"
            );
        }

        // Intermediate `"正在连接…"` + `DBID=1` placeholder -> STILL Wait
        let placeholder_evt = PlistValue::dict([(
            "nowplaying",
            PlistValue::dict([
                ("pqiID", PlistValue::UInt(22002)),
                ("line1", PlistValue::String("正在连接…".to_string())),
                (
                    "descriptor",
                    PlistValue::dict([(
                        "identifiers",
                        PlistValue::dict([(
                            "libraryItemID",
                            PlistValue::String(
                                "DBID:0x0000000000000001-PID:0x7ecc2344fb93c26d-PPID:0x0-PIPID:0x0-IKIND:eSong"
                                    .to_string(),
                            ),
                        )]),
                    )]),
                ),
            ]),
        )]);
        dispatch_playback_event_plist(&placeholder_evt);
        {
            let snap = SHARED.read().unwrap();
            assert_eq!(
                pending.evaluate(&snap, false, Some(0), now),
                PendingUserQueueNextAction::Wait,
                "Must wait across transient connecting placeholder"
            );
        }

        // 2. Settled primary track arrives -> still Wait while `pending_queue_later` is draining,
        //    then DispatchNext once `pending_queue_later` finishes!
        let settled_evt = PlistValue::dict([(
            "nowplaying",
            PlistValue::dict([
                ("pqiID", PlistValue::UInt(22002)),
                ("line1", PlistValue::String("Aoi".to_string())),
                ("line2", PlistValue::String("サカナクション — sakanaction".to_string())),
                (
                    "descriptor",
                    PlistValue::dict([(
                        "identifiers",
                        PlistValue::dict([("storeAdamID", PlistValue::String("604748207".to_string()))]),
                    )]),
                ),
            ]),
        )]);
        dispatch_playback_event_plist(&settled_evt);
        {
            let snap = SHARED.read().unwrap();
            assert_eq!(snap.settled_play_epoch, epoch);
            assert_eq!(
                pending.evaluate(&snap, true, Some(0), now),
                PendingUserQueueNextAction::Wait,
                "Must wait while pending_queue_later still has tail runs"
            );
            assert_eq!(
                pending.evaluate(&snap, false, Some(0), now),
                PendingUserQueueNextAction::DispatchNext,
                "Must dispatch once primary is settled AND pending_queue_later is drained"
            );
        }

        // 3. Async store preflight guard between consecutive queueNext dispatches
        pending.awaiting_store_run_since = Some((now, 1));
        {
            let snap = SHARED.read().unwrap();
            assert_eq!(
                pending.evaluate(&snap, false, Some(1), now + Duration::from_millis(120)),
                PendingUserQueueNextAction::Wait
            );
            assert_eq!(
                pending.evaluate(&snap, false, Some(2), now + Duration::from_millis(120)),
                PendingUserQueueNextAction::DispatchNext
            );
            assert_eq!(
                pending.evaluate(
                    &snap,
                    false,
                    Some(1),
                    now + PENDING_QUEUE_LATER_STORE_STEP_WAIT + Duration::from_millis(10)
                ),
                PendingUserQueueNextAction::DispatchNext
            );
        }
        pending.awaiting_store_run_since = None;

        // 4. New `PlayTracks` epoch immediately discards stale `pending_user_queue_next`!
        {
            let mut snap = SHARED.write().unwrap();
            snap.cmd_epoch = epoch + 1;
            assert_eq!(
                pending.evaluate(&snap, false, Some(0), now),
                PendingUserQueueNextAction::Discard,
                "New PlayTracks epoch must immediately cancel stale pending_user_queue_next"
            );

            // Stopped / expired -> Discard
            snap.cmd_epoch = epoch;
            snap.status = "Stopped".to_string();
            assert_eq!(
                pending.evaluate(&snap, false, Some(0), now),
                PendingUserQueueNextAction::Discard
            );
            snap.status = "Playing".to_string();
            assert_eq!(
                pending.evaluate(
                    &snap,
                    false,
                    Some(0),
                    now + PENDING_USER_QUEUE_NEXT_MAX_AGE + Duration::from_secs(1)
                ),
                PendingUserQueueNextAction::Discard
            );

            // 5. Externally-started session (`cmd_epoch == 0`, `settled_play_epoch == 1`, Paused)
            snap.cmd_epoch = 0;
            snap.resolved_epoch = 1;
            snap.settled_play_epoch = 1;
            snap.active = true;
            snap.status = "Paused".to_string();
            snap.pending_play_tracks = false;
            snap.transition_from_pqi = None;
            snap.pqi_id = Some(33001);
            snap.title = "External Track".to_string();
            assert!(
                snap.is_playback_settled_for_queue_next(),
                "Paused externally-started settled session must accept queueNext"
            );
            let ext_pending = PendingUserQueueNext::new(0, track_a.clone(), now);
            assert_eq!(
                ext_pending.evaluate(&snap, false, Some(0), now),
                PendingUserQueueNextAction::DispatchNext
            );
        }

        clear_playback_mismatches();
        if let Ok(mut snap) = SHARED.write() {
            *snap = SharedSnapshot::default();
        }
    }

    #[test]
    fn rollback_undispatched_queue_next_removes_phantoms_preserves_current_and_handles_multiples() {
        let t0 = sample_track("100", Some("100"), "Prev Song", "Artist 0");
        let cur = sample_track("101", Some("101"), "Current Song", "Artist 1");
        let t2 = sample_track("102", Some("102"), "Original Next", "Artist 2");
        let q_a = sample_track("201", Some("201"), "Queued A", "Artist A");
        let q_b = sample_track("i.uploadB", None, "Queued B", "Artist B");

        // 1. Multiple undispatched deferred Play Next entries after cur_pos -> all removed cleanly
        //    (User clicked Play Next on A, then B -> queue became [t0, cur, q_b, q_a, t2];
        //     FIFO undispatched list is [q_a, q_b].)
        let mut queue = vec![t0.clone(), cur.clone(), t2.clone()];
        insert_track_after_current_in_queue(&mut queue, q_a.clone(), Some(1), None);
        insert_track_after_current_in_queue(&mut queue, q_b.clone(), Some(1), None);
        assert_eq!(
            queue.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(),
            vec!["100", "101", "i.uploadB", "201", "102"]
        );
        let removed =
            rollback_undispatched_queue_next_entries(&mut queue, Some(1), &[q_a.clone(), q_b.clone()]);
        assert_eq!(removed, 2);
        assert_eq!(
            queue.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(),
            vec!["100", "101", "102"]
        );

        // 2. Identical ID to currently playing track:
        //    - When optimistically queued after cur_pos, ONLY the queued copy after cur_pos is removed.
        //    - Calling rollback again with no remaining copy MUST preserve cur_pos itself!
        let mut dup_cur_queue = vec![t0.clone(), cur.clone(), t2.clone()];
        insert_track_after_current_in_queue(&mut dup_cur_queue, cur.clone(), Some(1), None);
        assert_eq!(
            dup_cur_queue.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(),
            vec!["100", "101", "101", "102"]
        );
        assert_eq!(
            rollback_undispatched_queue_next_entries(&mut dup_cur_queue, Some(1), &[cur.clone()]),
            1
        );
        assert_eq!(
            dup_cur_queue.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(),
            vec!["100", "101", "102"]
        );
        assert_eq!(
            rollback_undispatched_queue_next_entries(&mut dup_cur_queue, Some(1), &[cur.clone()]),
            0,
            "Rollback must NEVER remove the currently playing track at cur_pos"
        );
        assert_eq!(
            dup_cur_queue.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(),
            vec!["100", "101", "102"]
        );

        // 3. Original playlist already contains the track later on: rollback removes only one occurrence
        //    (the optimistically inserted copy right after cur_pos) and preserves the original entry.
        let mut orig_dup_queue = vec![cur.clone(), t2.clone()];
        insert_track_after_current_in_queue(&mut orig_dup_queue, t2.clone(), Some(0), None);
        assert_eq!(
            rollback_undispatched_queue_next_entries(&mut orig_dup_queue, Some(0), &[t2.clone()]),
            1
        );
        assert_eq!(
            orig_dup_queue.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(),
            vec!["101", "102"]
        );

        // 4. Fallback when cur_pos moved past the optimistically inserted entries:
        //    removes entries before cur_pos while tracking cur_pos shifts and NEVER removing cur_pos.
        let mut shifted_queue = vec![
            cur.clone(),
            q_a.clone(),
            q_b.clone(),
            cur.clone(), // cur_pos == Some(3)
            t2.clone(),
        ];
        let removed_shifted = rollback_undispatched_queue_next_entries(
            &mut shifted_queue,
            Some(3),
            &[q_a.clone(), q_b.clone(), cur.clone(), cur.clone()],
        );
        assert_eq!(
            removed_shifted, 3,
            "Should remove q_a, q_b, and earlier cur before cur_pos, while preserving cur_pos itself"
        );
        assert_eq!(
            shifted_queue.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(),
            vec!["101", "102"]
        );

        // 5. Partial dispatch failure: when library copy and catalog copy share effective_adam_id,
        //    exact match prefers removing the exact failed entry.
        let lib_copy = sample_track("i.lib100", Some("201"), "Queued A (Lib)", "Artist A");
        let mut mixed_dup_queue = vec![cur.clone(), q_a.clone(), lib_copy.clone(), t2.clone()];
        assert_eq!(
            rollback_undispatched_queue_next_entries(
                &mut mixed_dup_queue,
                Some(0),
                &[lib_copy.clone()],
            ),
            1
        );
        assert_eq!(
            mixed_dup_queue.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(),
            vec!["101", "201", "102"]
        );
    }

    #[test]
    fn rollback_queue_next_from_shared_snapshot_respects_epoch_and_partial_failure() {
        let t0 = sample_track("100", Some("100"), "First Song", "Artist One");
        let t1 = sample_track("101", Some("101"), "Current Song", "Artist Two");
        let t2 = sample_track("102", Some("102"), "Next Song", "Artist Three");
        let q_a = sample_track("201", Some("201"), "Deferred A", "Artist A");
        let q_b = sample_track("i.deferredB", None, "Deferred B", "Artist B");
        let empty_cache = HashMap::new();

        let epoch = 920u64;
        let now = Instant::now();
        let mut pending = PendingUserQueueNext::new(epoch, q_a.clone(), now);
        pending.enqueue(q_b.clone(), now + Duration::from_millis(10));

        let mut snap = SharedSnapshot::default();
        snap.active = true;
        snap.status = "Playing".to_string();
        snap.cmd_epoch = epoch;
        snap.adam_id = Some("101".to_string());
        snap.title = "Current Song".to_string();
        snap.artist = "Artist Two".to_string();
        snap.queue_tracks = vec![t0.clone(), t1.clone(), t2.clone()];

        let _ = apply_queue_next_to_shared_snapshot(&mut snap, q_a.clone(), &empty_cache, None);
        let _ = apply_queue_next_to_shared_snapshot(&mut snap, q_b.clone(), &empty_cache, None);
        assert_eq!(
            snap.queue_tracks
                .iter()
                .map(|t| t.id.as_str())
                .collect::<Vec<_>>(),
            vec!["100", "101", "i.deferredB", "201", "102"]
        );

        // 1. Mismatched cmd_epoch (e.g. a NEW PlayTracks replaced queue_tracks with a new playlist
        //    that happens to include Deferred A/B) MUST NOT rollback anything!
        let mut new_playlist_snap = snap.clone();
        new_playlist_snap.cmd_epoch = epoch + 1;
        let undispatched_all = pending.clone().into_undispatched_tracks();
        assert_eq!(
            rollback_queue_next_from_shared_snapshot(
                &mut new_playlist_snap,
                epoch,
                &undispatched_all,
                &empty_cache,
            ),
            0,
            "Rollback MUST NOT mutate a newer PlayTracks epoch's playlist"
        );
        assert_eq!(new_playlist_snap.queue_tracks.len(), 5);

        // 2. Partial IPC dispatch failure in same epoch: q_a fails, q_b succeeds -> only q_a removed!
        let mut partial_snap = snap.clone();
        let first_entry = pending.entries.pop_front().expect("q_a entry");
        assert_eq!(first_entry.cmd_epoch, epoch);
        assert_eq!(
            rollback_queue_next_from_shared_snapshot(
                &mut partial_snap,
                first_entry.cmd_epoch,
                std::slice::from_ref(&first_entry.track),
                &empty_cache,
            ),
            1
        );
        assert_eq!(
            partial_snap
                .queue_tracks
                .iter()
                .map(|t| t.id.as_str())
                .collect::<Vec<_>>(),
            vec!["100", "101", "i.deferredB", "102"]
        );

        // 3. Same-epoch Discard (timeout / Stopped) or SkipNext/SkipPrevious cancel removes all
        //    remaining undispatched tracks while preserving current and original playlist tracks.
        let mut cancel_snap = snap;
        cancel_snap.status = "Stopped".to_string();
        assert_eq!(
            rollback_queue_next_from_shared_snapshot(
                &mut cancel_snap,
                epoch,
                &undispatched_all,
                &empty_cache,
            ),
            2
        );
        assert_eq!(
            cancel_snap
                .queue_tracks
                .iter()
                .map(|t| t.id.as_str())
                .collect::<Vec<_>>(),
            vec!["100", "101", "102"]
        );
    }

    #[test]
    fn optimistic_pause_freezes_playhead_suppresses_stale_playing_and_clamps_backward_pause_events()
    {
        // 1. Seed active Playing snapshot advancing smoothly at ~42.5s
        {
            let mut snap = SHARED.write().expect("write shared");
            *snap = SharedSnapshot::default();
            snap.active = true;
            snap.status = "Playing".to_string();
            snap.pqi_id = Some(901);
            snap.adam_id = Some("1001".to_string());
            snap.title = "Pause Guard Song".to_string();
            snap.artist = "Test Artist".to_string();
            snap.duration_sec = 210.0;
            snap.anchor_pos_sec = 42.5;
            snap.anchor_instant = Some(Instant::now() - Duration::from_millis(80));
            snap.desired_playing = true;
            snap.play_btn_shows_pause = true;
            snap.can_be_positioned = true;
        }

        let seq_before = state_seq();
        notify_optimistic_pause();
        let seq_after = state_seq();
        assert!(
            seq_after > seq_before,
            "notify_optimistic_pause must bump AGENT_STATE_SEQ"
        );

        let frozen_pos = {
            let snap = SHARED.read().expect("read shared");
            assert_eq!(snap.status, "Paused");
            assert!(snap.anchor_instant.is_none());
            assert!(!snap.desired_playing);
            assert!(!snap.play_btn_shows_pause);
            assert!(
                snap.optimistic_pause_until.is_some(),
                "optimistic_pause_until guard window must be armed"
            );
            assert!(snap.anchor_pos_sec >= 42.55);
            snap.anchor_pos_sec
        };

        // 2. Stale in-flight COM callback claiming Playing (`playButtonState="pause"`) with earlier
        //    timestamp MUST be ignored during guard window (no Paused -> Playing -> Paused bounce!)
        let stale_playing_evt = PlistValue::dict([
            (
                "controls",
                PlistValue::dict([
                    ("playButtonState", PlistValue::String("pause".to_string())),
                    ("targetRate", PlistValue::Real(1.0)),
                ]),
            ),
            (
                "time",
                PlistValue::dict([
                    ("currentTime", PlistValue::Real(frozen_pos - 0.35)),
                    ("canBePositioned", PlistValue::Bool(true)),
                ]),
            ),
            (
                "nowplaying",
                PlistValue::dict([
                    ("pqiID", PlistValue::Int(901)),
                    ("duration", PlistValue::Real(210.0)),
                ]),
            ),
        ]);
        dispatch_playback_event_plist(&stale_playing_evt);
        {
            let snap = SHARED.read().expect("read shared");
            assert_eq!(
                snap.status, "Paused",
                "Stale Playing event during optimistic pause guard must NOT flip status back to Playing"
            );
            assert!(snap.anchor_instant.is_none());
            assert!(
                (snap.anchor_pos_sec - frozen_pos).abs() < 1e-6,
                "Stale Playing event must NOT snap frozen playhead backward"
            );
            assert!(snap.optimistic_pause_until.is_some());
        }

        // 3. Real incoming Paused event confirming pause clears optimistic_pause_until AND settles
        //    anchor_pos_sec cleanly to the authoritative backend timestamp (no 1.25s drift hold!)
        let paused_actual_t = frozen_pos - 0.90;
        let real_pause_lagged_evt = PlistValue::dict([
            (
                "controls",
                PlistValue::dict([
                    ("playButtonState", PlistValue::String("play".to_string())),
                    ("targetRate", PlistValue::Real(0.0)),
                ]),
            ),
            (
                "time",
                PlistValue::dict([
                    ("currentTime", PlistValue::Real(paused_actual_t)),
                    ("canBePositioned", PlistValue::Bool(true)),
                ]),
            ),
            (
                "nowplaying",
                PlistValue::dict([
                    ("pqiID", PlistValue::Int(901)),
                    ("duration", PlistValue::Real(210.0)),
                ]),
            ),
        ]);
        dispatch_playback_event_plist(&real_pause_lagged_evt);
        {
            let snap = SHARED.read().expect("read shared");
            assert_eq!(snap.status, "Paused");
            assert!(
                !is_optimistic_pause_active_atomic() && snap.optimistic_pause_until.is_none(),
                "Real Paused confirmation must clear optimistic_pause_until"
            );
            assert!(
                (snap.anchor_pos_sec - paused_actual_t).abs() < 1e-6,
                "Authoritative Paused callback must settle anchor_pos_sec to {paused_actual_t}, got {}",
                snap.anchor_pos_sec
            );
        }

        // 4. Subsequent authoritative Paused timestamp update (+0.15s) settles cleanly as well
        let paused_next_t = paused_actual_t + 0.15;
        let paused_tiny_fwd_evt = PlistValue::dict([
            (
                "controls",
                PlistValue::dict([("playButtonState", PlistValue::String("play".to_string()))]),
            ),
            (
                "time",
                PlistValue::dict([("currentTime", PlistValue::Real(paused_next_t))]),
            ),
        ]);
        dispatch_playback_event_plist(&paused_tiny_fwd_evt);
        {
            let snap = SHARED.read().expect("read shared");
            assert!(
                (snap.anchor_pos_sec - paused_next_t).abs() < 1e-6,
                "Authoritative Paused update must settle anchor_pos_sec to {paused_next_t}, got {}",
                snap.anchor_pos_sec
            );
        }

        // 5. Genuine external backward seek (> 1.25s) while paused IS accepted cleanly!
        let external_seek_target = frozen_pos - 3.5;
        let external_seek_evt = PlistValue::dict([
            (
                "controls",
                PlistValue::dict([("playButtonState", PlistValue::String("play".to_string()))]),
            ),
            (
                "time",
                PlistValue::dict([("currentTime", PlistValue::Real(external_seek_target))]),
            ),
        ]);
        dispatch_playback_event_plist(&external_seek_evt);
        {
            let snap = SHARED.read().expect("read shared");
            assert_eq!(snap.status, "Paused");
            assert!(
                (snap.anchor_pos_sec - external_seek_target).abs() < 1e-6,
                "Genuine external seek while paused must be accepted"
            );
        }

        // 6. Playing -> Paused direct transition settles cleanly to authoritative backend timestamp
        //    AND notify_optimistic_seek / clear_optimistic_pause clear atomic optimistic pause!
        {
            let mut snap = SHARED.write().expect("write shared");
            snap.status = "Playing".to_string();
            snap.anchor_pos_sec = 80.0;
            snap.anchor_instant = Some(Instant::now() - Duration::from_millis(20));
            snap.desired_playing = true;
            snap.play_btn_shows_pause = true;
            clear_optimistic_pause_atomic();
            snap.optimistic_pause_until = None;
        }
        let playing_to_paused_lag = PlistValue::dict([
            (
                "controls",
                PlistValue::dict([
                    ("playButtonState", PlistValue::String("play".to_string())),
                    ("targetRate", PlistValue::Real(0.0)),
                ]),
            ),
            (
                "time",
                PlistValue::dict([("currentTime", PlistValue::Real(79.0))]),
            ),
        ]);
        dispatch_playback_event_plist(&playing_to_paused_lag);
        {
            let snap = SHARED.read().expect("read shared");
            assert_eq!(snap.status, "Paused");
            assert!(
                (snap.anchor_pos_sec - 79.0).abs() < 1e-6,
                "Authoritative Playing -> Paused callback must settle cleanly to 79.0, got {}",
                snap.anchor_pos_sec
            );
            assert!(snap.anchor_instant.is_none());
        }

        // Verify notify_optimistic_seek clears an active optimistic pause guard
        {
            let mut snap = SHARED.write().expect("write shared");
            snap.status = "Playing".to_string();
            snap.anchor_instant = Some(Instant::now());
        }
        notify_optimistic_pause();
        assert!(is_optimistic_pause_active_atomic());
        notify_optimistic_seek(120.0);
        {
            let snap = SHARED.read().expect("read shared");
            assert!(!is_optimistic_pause_active_atomic());
            assert!(snap.optimistic_pause_until.is_none());
            assert!((snap.anchor_pos_sec - 120.0).abs() < 1e-6);
        }

        // Verify clear_optimistic_pause clears an active optimistic pause guard
        {
            let mut snap = SHARED.write().expect("write shared");
            snap.status = "Playing".to_string();
            snap.anchor_instant = Some(Instant::now());
        }
        notify_optimistic_pause();
        assert!(is_optimistic_pause_active_atomic());
        clear_optimistic_pause();
        assert!(!is_optimistic_pause_active_atomic());
        assert!(SHARED.read().expect("read").optimistic_pause_until.is_none());

        // Clean up shared snapshot for subsequent tests
        if let Ok(mut snap) = SHARED.write() {
            *snap = SharedSnapshot::default();
        }
    }

    #[test]
    fn idle_disconnected_control_noop_local_volume_and_nan_rejection() {
        {
            let mut snap = SHARED.write().expect("write shared");
            *snap = SharedSnapshot::default();
            snap.volume = 0.75;
        }

        // 1. Non-finite volume / seek values are always rejected without side effects.
        for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            assert!(
                control("volume", Some(bad)).is_err(),
                "non-finite volume {bad} must be rejected"
            );
            assert!(
                control("seek", Some(bad)).is_err(),
                "non-finite seek {bad} must be rejected"
            );
        }
        assert!((get_saved_volume() - 0.75).abs() < 1e-9);
        assert!(!is_agent_connected());

        // 2. Disconnected & inactive transport actions short-circuit without spawning AMPLibraryAgent.
        for action in ["pause", "stop", "seek", "next", "prev", "play", "toggle"] {
            let val = (action == "seek").then_some(15.0);
            let st = control(action, val)
                .unwrap_or_else(|e| panic!("disconnected idle control({action}) failed: {e}"));
            assert!(!st.active, "idle control({action}) must not set ghost active");
            assert!(
                !is_agent_connected(),
                "idle control({action}) must not connect to AMPLibraryAgent"
            );
        }
        {
            let snap = SHARED.read().expect("read shared");
            assert!(!snap.awaiting_audio_onset);
            assert!(!snap.scrubber_indeterminate);
            assert!(!snap.desired_playing);
            assert_ne!(snap.status, "Playing");
        }

        // 3. Disconnected volume updates SHARED.volume locally without connecting.
        let vol_state = control("volume", Some(0.42)).expect("local volume update must succeed");
        assert!(!is_agent_connected());
        assert!((vol_state.volume.unwrap_or(-1.0) - 0.42).abs() < 1e-6);
        assert!((get_saved_volume() - 0.42).abs() < 1e-6);

        let clamped_hi = control("volume", Some(2.5)).expect("volume clamp hi");
        assert!((clamped_hi.volume.unwrap_or(-1.0) - 1.0).abs() < 1e-6);
        let clamped_lo = control("volume", Some(-1.0)).expect("volume clamp lo");
        assert!(clamped_lo.volume.unwrap_or(-1.0).abs() < 1e-6);

        // 4. Pure decision matrix covers connected empty-queue idle no-op (no ghost Playing / 10s onset).
        for action in ["next", "prev", "play", "toggle"] {
            assert_eq!(
                decide_idle_control(action, true, false, false),
                IdleControlDecision::NoOpReturnState,
                "connected empty-queue inactive {action} must be NoOpReturnState"
            );
            assert_eq!(
                decide_idle_control(action, true, true, false),
                IdleControlDecision::Proceed,
                "connected active {action} must proceed"
            );
            assert_eq!(
                decide_idle_control(action, true, false, true),
                IdleControlDecision::Proceed,
                "connected queued {action} must proceed"
            );
        }
        assert_eq!(
            decide_idle_control("volume", false, false, false),
            IdleControlDecision::UpdateLocalVolumeOnly
        );
        assert_eq!(
            decide_idle_control("play", false, false, true),
            IdleControlDecision::Proceed
        );

        // 5. notify_optimistic_seek ignores non-finite values.
        {
            let mut snap = SHARED.write().expect("write shared");
            snap.active = true;
            snap.anchor_pos_sec = 33.0;
        }
        notify_optimistic_seek(f64::NAN);
        notify_optimistic_seek(f64::INFINITY);
        {
            let snap = SHARED.read().expect("read shared");
            assert!((snap.anchor_pos_sec - 33.0).abs() < 1e-9);
        }

        if let Ok(mut snap) = SHARED.write() {
            *snap = SharedSnapshot::default();
        }
    }

    #[test]
    fn ui_hot_reads_use_try_read_fallback_and_never_block_on_writer() {
        let track = sample_track("1440857781", Some("1440857781"), "Cached Song", "Cached Artist");
        {
            let mut snap = SHARED.write().expect("write shared");
            *snap = SharedSnapshot::default();
            snap.connected = true;
            snap.active = true;
            snap.status = "Paused".to_string();
            snap.title = "Cached Song".to_string();
            snap.adam_id = Some("1440857781".to_string());
            snap.anchor_pos_sec = 45.0;
            snap.duration_sec = 210.0;
            snap.resolved_epoch = 7;
            snap.volume = 0.65;
            snap.queue_tracks = vec![track.clone()];
        }

        // Warm thread-local UI read caches while uncontended.
        let warm_state = get_playback_state();
        assert!(warm_state.active);
        assert_eq!(warm_state.title, "Cached Song");
        let warm_ph = get_live_agent_playhead_ext().expect("playhead cached");
        assert_eq!(warm_ph.0.as_deref(), Some("1440857781"));
        assert_eq!(get_queue_tracks().len(), 1);
        assert!(is_agent_active());
        assert!(is_agent_connected());

        // Hold `SHARED.write()` on a background thread for 140ms and verify UI hot reads
        // return immediately (< 60ms) with cached fallback values!
        let (locked_tx, locked_rx) = mpsc::channel::<()>();
        let writer = std::thread::spawn(move || {
            let _guard = SHARED.write().expect("writer acquires SHARED.write");
            let _ = locked_tx.send(());
            std::thread::sleep(Duration::from_millis(140));
        });
        locked_rx.recv().expect("writer acquired write lock");

        let t0 = Instant::now();
        let fb_state = get_playback_state();
        let fb_ph = get_live_agent_playhead_ext();
        let fb_queue = get_queue_tracks();
        let fb_active = is_agent_active();
        let fb_connected = is_agent_connected();
        let fb_mismatches = take_pending_playback_mismatches();
        let elapsed = t0.elapsed();

        let _ = writer.join();

        assert!(
            elapsed < Duration::from_millis(60),
            "UI hot reads blocked on SHARED.write() for {elapsed:?}"
        );
        assert!(fb_state.active);
        assert_eq!(fb_state.title, "Cached Song");
        assert_eq!(fb_ph.as_ref().and_then(|p| p.0.as_deref()), Some("1440857781"));
        assert_eq!(fb_queue.len(), 1);
        assert!(fb_active);
        assert!(fb_connected);
        assert!(fb_mismatches.is_empty());

        if let Ok(mut snap) = SHARED.write() {
            *snap = SharedSnapshot::default();
        }
    }

    #[test]
    fn atomic_clear_optimistic_pause_succeeds_under_shared_write_contention() {
        {
            let mut snap = SHARED.write().expect("write shared");
            *snap = SharedSnapshot::default();
            snap.active = true;
            snap.status = "Playing".to_string();
            snap.pqi_id = Some(912);
            snap.duration_sec = 200.0;
            snap.anchor_pos_sec = 30.0;
            snap.anchor_instant = Some(Instant::now());
            snap.desired_playing = true;
            snap.play_btn_shows_pause = true;
            snap.can_be_positioned = true;
        }
        notify_optimistic_pause();
        assert!(
            is_optimistic_pause_active_atomic(),
            "optimistic pause atomic deadline must be armed"
        );

        // Hold SHARED.write() on a background thread so try_write() returns WouldBlock,
        // and verify clear_optimistic_pause() STILL clears the atomic deadline lock-free!
        let (locked_tx, locked_rx) = mpsc::channel::<()>();
        let (release_tx, release_rx) = mpsc::channel::<()>();
        let holder = std::thread::spawn(move || {
            let _guard = SHARED.write().expect("holder write lock");
            let _ = locked_tx.send(());
            let _ = release_rx.recv_timeout(Duration::from_secs(2));
        });
        locked_rx.recv_timeout(Duration::from_secs(2)).expect("locked");

        let t0 = Instant::now();
        clear_optimistic_pause();
        let elapsed = t0.elapsed();
        assert!(
            elapsed < Duration::from_millis(50),
            "clear_optimistic_pause must remain lock-free; took {elapsed:?}"
        );
        assert!(
            !is_optimistic_pause_active_atomic(),
            "atomic optimistic pause MUST be cleared even while SHARED.write() is held"
        );

        let _ = release_tx.send(());
        let _ = holder.join();

        // Subsequent Playing callback must NOT be suppressed after contended clear!
        let playing_evt = PlistValue::dict([
            (
                "controls",
                PlistValue::dict([
                    ("playButtonState", PlistValue::String("pause".to_string())),
                    ("targetRate", PlistValue::Real(1.0)),
                ]),
            ),
            (
                "time",
                PlistValue::dict([
                    ("currentTime", PlistValue::Real(30.5)),
                    ("canBePositioned", PlistValue::Bool(true)),
                ]),
            ),
            (
                "nowplaying",
                PlistValue::dict([("pqiID", PlistValue::Int(912))]),
            ),
        ]);
        dispatch_playback_event_plist(&playing_evt);
        {
            let snap = SHARED.read().expect("read shared");
            assert_eq!(snap.status, "Playing");
            assert!(snap.anchor_instant.is_some());
        }

        clear_optimistic_pause_atomic();
        if let Ok(mut snap) = SHARED.write() {
            *snap = SharedSnapshot::default();
        }
    }

    #[test]
    fn bidirectional_playing_pll_and_post_resume_zero_deadband_resync() {
        // 1. Pure PLL checks: asymmetric deadband (-95ms < err <= +45ms), bidirectional nudge, and snap
        assert_eq!(compute_playing_pll_position(50.0, 50.03, false), None);
        assert_eq!(compute_playing_pll_position(50.0, 50.044, false), None);
        assert_eq!(compute_playing_pll_position(0.0, 0.045, false), None);
        assert_eq!(compute_playing_pll_position(50.0, 49.97, false), None);
        // Delayed HLS callback jitter (-75ms, -90ms) stays inside steady-state negative deadband
        assert_eq!(compute_playing_pll_position(50.0, 49.925, false), None);
        assert_eq!(compute_playing_pll_position(50.0, 49.91, false), None);

        // Positive error (+50ms & +100ms): nudges forward by 25%
        let small_pos = compute_playing_pll_position(50.0, 50.05, false).expect("small pos nudge");
        assert!((small_pos - 50.0125).abs() < 1e-6);
        let pos_nudge = compute_playing_pll_position(50.0, 50.10, false).expect("positive nudge");
        assert!((pos_nudge - 50.025).abs() < 1e-6);

        // Negative error beyond -95ms (-96ms & -100ms, UI running too fast): pulls BACKWARD by 25%
        let neg_edge =
            compute_playing_pll_position(50.0, 49.904, false).expect("negative boundary nudge");
        assert!(
            (neg_edge - 49.976).abs() < 1e-6,
            "negative -96ms error must pull back to 49.976, got {neg_edge}"
        );
        let neg_nudge = compute_playing_pll_position(50.0, 49.90, false).expect("negative nudge");
        assert!(
            (neg_nudge - 49.975).abs() < 1e-6,
            "negative PLL error must smoothly pull back to 49.975, got {neg_nudge}"
        );

        // Large error (>=140ms): snaps directly
        let big_neg = compute_playing_pll_position(50.0, 49.80, false).expect("big neg snap");
        assert!((big_neg - 49.80).abs() < 1e-6);

        // Post-resume resync window: zero deadband snap even for small -25ms error!
        let resume_snap = compute_playing_pll_position(50.0, 49.975, true).expect("zero deadband");
        assert!((resume_snap - 49.975).abs() < 1e-6);

        // 2. End-to-end dispatch test: resuming with anchor_instant=None keeps position_is_calibrated=false
        //    and freezes extrapolation until Playing callback snaps with zero deadband!
        clear_optimistic_pause_atomic();
        {
            let mut snap = SHARED.write().expect("write shared");
            *snap = SharedSnapshot::default();
            snap.active = true;
            snap.status = "Playing".to_string();
            snap.pqi_id = Some(920);
            snap.duration_sec = 220.0;
            snap.anchor_pos_sec = 60.0;
            snap.anchor_instant = None; // waiting for agent Playing confirmation
            snap.desired_playing = true;
            snap.play_btn_shows_pause = true;
            snap.can_be_positioned = true;
            snap.post_resume_resync_until = Some(Instant::now() + POST_RESUME_RESYNC_WINDOW);
        }
        let pre_confirm = get_playback_state();
        assert!(
            !pre_confirm.position_is_calibrated,
            "Playing without anchor_instant must report position_is_calibrated=false"
        );
        assert!((pre_confirm.position_sec - 60.0).abs() < 1e-6);

        // First Playing callback at 59.96s (effective_t = 59.978s) snaps with zero deadband and calibrates!
        let resume_evt = PlistValue::dict([
            (
                "controls",
                PlistValue::dict([
                    ("playButtonState", PlistValue::String("pause".to_string())),
                    ("targetRate", PlistValue::Real(1.0)),
                ]),
            ),
            (
                "time",
                PlistValue::dict([
                    ("currentTime", PlistValue::Real(59.96)),
                    ("canBePositioned", PlistValue::Bool(true)),
                ]),
            ),
            (
                "nowplaying",
                PlistValue::dict([("pqiID", PlistValue::Int(920))]),
            ),
        ]);
        dispatch_playback_event_plist(&resume_evt);
        {
            let snap = SHARED.read().expect("read shared");
            assert!(snap.anchor_instant.is_some());
            assert!((snap.anchor_pos_sec - 59.978).abs() < 1e-6);
            assert!(snap.to_smtc_state().position_is_calibrated);
        }

        // Steady-state delayed HLS callback (-75ms behind monotonic clock) must stay untouched
        let hls_anchor_before = {
            let mut snap = SHARED.write().expect("write shared");
            snap.post_resume_resync_until = None;
            snap.anchor_pos_sec = 61.0;
            snap.anchor_instant = Some(Instant::now());
            snap.anchor_pos_sec
        };
        // currentTime = 60.907 -> effective_t = 60.925 -> err = -0.075s (within -95ms deadband)
        let delayed_hls_evt = PlistValue::dict([
            (
                "controls",
                PlistValue::dict([("playButtonState", PlistValue::String("pause".to_string()))]),
            ),
            (
                "time",
                PlistValue::dict([
                    ("currentTime", PlistValue::Real(60.907)),
                    ("canBePositioned", PlistValue::Bool(true)),
                ]),
            ),
            (
                "nowplaying",
                PlistValue::dict([("pqiID", PlistValue::Int(920))]),
            ),
        ]);
        dispatch_playback_event_plist(&delayed_hls_evt);
        {
            let snap = SHARED.read().expect("read shared");
            assert!(
                (snap.anchor_pos_sec - hls_anchor_before).abs() < 1e-6,
                "delayed -75ms HLS callback must not pull anchor backward: expected {hls_anchor_before}, got {}",
                snap.anchor_pos_sec
            );
        }

        // Steady-state negative PLL pullback via dispatch_playback_event_plist (post_resume expired)
        {
            let mut snap = SHARED.write().expect("write shared");
            snap.post_resume_resync_until = None;
            snap.anchor_pos_sec = 61.0;
            snap.anchor_instant = Some(Instant::now());
        }
        // currentTime = 60.882 -> effective_t = 60.900 -> err = -0.100s -> pulls back to ~60.975s
        let fast_ui_evt = PlistValue::dict([
            (
                "controls",
                PlistValue::dict([("playButtonState", PlistValue::String("pause".to_string()))]),
            ),
            (
                "time",
                PlistValue::dict([
                    ("currentTime", PlistValue::Real(60.882)),
                    ("canBePositioned", PlistValue::Bool(true)),
                ]),
            ),
            (
                "nowplaying",
                PlistValue::dict([("pqiID", PlistValue::Int(920))]),
            ),
        ]);
        dispatch_playback_event_plist(&fast_ui_evt);
        {
            let snap = SHARED.read().expect("read shared");
            assert!(
                snap.anchor_pos_sec < 60.995 && snap.anchor_pos_sec > 60.95,
                "fast UI must pull back toward 60.975 via bidirectional PLL, got {}",
                snap.anchor_pos_sec
            );
        }

        if let Ok(mut snap) = SHARED.write() {
            *snap = SharedSnapshot::default();
        }
    }

    #[test]
    fn next_prev_paused_play_followup_pending_queue_direct_next_and_reconnect_targets() {
        // 1. Next/Prev from Paused MUST send Play (5001)
        assert!(
            should_send_play_after_skip(true, false, false, false, true, "Paused", false, true),
            "SkipNext/SkipPrevious issued while paused must send Play (5001)"
        );
        // Agent callback settling at Paused on the new item also triggers Play (5001)
        assert!(
            should_send_play_after_skip(false, false, false, false, true, "Paused", false, false),
            "New item settling at Paused after skip must send Play (5001)"
        );
        // Normal Playing skip still buffering -> do not send redundant Play
        assert!(!should_send_play_after_skip(
            false, false, false, false, true, "Paused", false, true
        ));
        // Already played via StartOrQueuePlayback ("play") or fresh reconnect or user paused -> no extra Play
        assert!(!should_send_play_after_skip(
            true, true, false, false, true, "Paused", false, true
        ));
        assert!(!should_send_play_after_skip(
            true, false, true, false, true, "Paused", false, true
        ));
        assert!(!should_send_play_after_skip(
            true, false, false, true, true, "Paused", false, false
        ));

        // 2. Direct Next when `pending_queue_later` still holds upcoming tracks
        let t0 = sample_track("i.lib0", None, "Track 0", "Artist");
        let t1 = sample_track("1001", Some("1001"), "Track 1", "Artist");
        let t2 = sample_track("1002", Some("1002"), "Track 2", "Artist");
        let queue = vec![t0.clone(), t1.clone(), t2.clone()];
        let pending_lib = PendingQueueLater::new(
            7,
            vec![
                PlannedPlaybackSegment::Store {
                    tracks: vec![t1.clone()],
                    selected_index: 0,
                },
                PlannedPlaybackSegment::Store {
                    tracks: vec![t2.clone()],
                    selected_index: 0,
                },
            ],
            true, // started_via_library_params -> runs stored reversed for queueNext!
            Instant::now(),
        )
        .expect("pending queue later");
        let empty_cache = HashMap::new();

        // With `last_queue` present, resolves directly to `(queue, 1)` (`Track 1`)
        let direct = resolve_direct_next_from_pending_queue(
            Some(&pending_lib),
            &queue,
            0,
            &[],
            Some("i.lib0"),
            Some("i.lib0"),
            None,
            &empty_cache,
        )
        .expect("direct next from last_queue");
        assert_eq!(direct.1, 1);
        assert_eq!(direct.0[direct.1].id, "1001");

        // Even with empty `last_queue`, extracts `pending_queue_later` in chronological order (`t1`, then `t2`)!
        let direct_fallback = resolve_direct_next_from_pending_queue(
            Some(&pending_lib),
            &[],
            0,
            &[],
            None,
            None,
            None,
            &empty_cache,
        )
        .expect("direct next from pending fallback");
        assert_eq!(direct_fallback.1, 0);
        assert_eq!(
            direct_fallback
                .0
                .iter()
                .map(|t| t.id.as_str())
                .collect::<Vec<_>>(),
            vec!["1001", "1002"]
        );

        // When pending_queue_later is None, returns None (normal SkipNext proceeds)
        assert!(resolve_direct_next_from_pending_queue(
            None,
            &queue,
            0,
            &[],
            Some("i.lib0"),
            Some("i.lib0"),
            None,
            &empty_cache,
        )
        .is_none());

        // 3. COM reconnect target resolution for next / prev / play
        let next_tgt = resolve_reconnect_target_for_action(
            &queue,
            "next",
            Some("1001"),
            Some("1001"),
            None,
            45.0,
            &empty_cache,
        );
        assert_eq!(next_tgt.0.as_deref(), Some("1002"));
        assert_eq!(next_tgt.2, 0.0);

        let prev_track_tgt = resolve_reconnect_target_for_action(
            &queue,
            "prev",
            Some("1002"),
            Some("1002"),
            None,
            1.5,
            &empty_cache,
        );
        assert_eq!(prev_track_tgt.0.as_deref(), Some("1001"));
        assert_eq!(prev_track_tgt.2, 0.0);

        let prev_restart_tgt = resolve_reconnect_target_for_action(
            &queue,
            "prev",
            Some("1002"),
            Some("1002"),
            None,
            25.0,
            &empty_cache,
        );
        assert_eq!(prev_restart_tgt.0.as_deref(), Some("1002"));
        assert_eq!(prev_restart_tgt.2, 0.0);

        let play_tgt = resolve_reconnect_target_for_action(
            &queue,
            "play",
            Some("1001"),
            Some("1001"),
            None,
            45.0,
            &empty_cache,
        );
        assert_eq!(play_tgt.0.as_deref(), Some("1001"));
        assert!((play_tgt.2 - 45.0).abs() < 1e-6);

        // 4. Prev restart (`transition_from_pqi = None`) does NOT drop callbacks for the same pqi_id
        clear_optimistic_pause_atomic();
        {
            let mut snap = SHARED.write().expect("write shared");
            *snap = SharedSnapshot::default();
            snap.active = true;
            snap.status = "Paused".to_string();
            snap.pqi_id = Some(950);
            snap.transition_from_pqi = None; // prev restart (>3s) keeps transition_from_pqi = None!
            snap.cmd_in_flight = false;
            snap.desired_playing = true;
            snap.awaiting_audio_onset = true;
            snap.anchor_pos_sec = 0.0;
            snap.track_started_at = Some(Instant::now());
        }
        let restarted_evt = PlistValue::dict([
            (
                "controls",
                PlistValue::dict([
                    ("playButtonState", PlistValue::String("pause".to_string())),
                    ("targetRate", PlistValue::Real(1.0)),
                ]),
            ),
            (
                "time",
                PlistValue::dict([
                    ("currentTime", PlistValue::Real(0.8)),
                    ("canBePositioned", PlistValue::Bool(true)),
                ]),
            ),
            (
                "nowplaying",
                PlistValue::dict([("pqiID", PlistValue::Int(950))]),
            ),
        ]);
        dispatch_playback_event_plist(&restarted_evt);
        {
            let snap = SHARED.read().expect("read shared");
            assert_eq!(
                snap.status, "Playing",
                "Same-pqi callback after prev restart must NOT be dropped"
            );
            assert!(snap.anchor_pos_sec >= 0.8);
            assert!(snap.anchor_instant.is_some());
        }

        if let Ok(mut snap) = SHARED.write() {
            *snap = SharedSnapshot::default();
        }
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn awaiting_audio_onset_holds_zero_until_time_advances_and_prevents_startup_snapback() {
        let _guard = TEST_SHARED_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_optimistic_pause_atomic();
        {
            let mut snap = SHARED.write().expect("write shared");
            *snap = SharedSnapshot::default();
            snap.connected = true;
            snap.active = true;
            snap.status = "Paused".to_string();
            snap.pqi_id = Some(980);
            snap.duration_sec = 215.0;
            snap.desired_playing = true;
            snap.awaiting_audio_onset = true;
            snap.scrubber_indeterminate = true;
            snap.can_be_positioned = false;
            snap.anchor_pos_sec = 0.0;
            snap.anchor_instant = None;
            snap.track_started_at = Some(Instant::now() - Duration::from_secs(3));
            snap.onset_playing_confirmed_at = None;
            snap.audio_onset_watch_epoch = 0;
        }

        // 1. Premature Playing + canBePositioned=true + currentTime=0.0 before FairPlay/HLS
        //    actually starts rendering audio MUST NOT clear `awaiting_audio_onset` or arm
        //    `anchor_instant`, even when `track_started_at` is already >2.2s old!
        let premature_zero_evt = PlistValue::dict([
            ("isPlaying", PlistValue::Bool(true)),
            (
                "controls",
                PlistValue::dict([
                    ("playButtonState", PlistValue::String("pause".to_string())),
                    ("targetRate", PlistValue::Real(1.0)),
                ]),
            ),
            (
                "time",
                PlistValue::dict([
                    ("currentTime", PlistValue::Real(0.0)),
                    ("canBePositioned", PlistValue::Bool(true)),
                ]),
            ),
            (
                "nowplaying",
                PlistValue::dict([("pqiID", PlistValue::Int(980))]),
            ),
        ]);
        dispatch_playback_event_plist(&premature_zero_evt);

        // 2. A follow-up time-less controls packet and a sub-20ms `t=0.015` packet MUST STILL
        //    hold at 0.0 without extrapolating ahead to 0:01 and snapping back to 0:00.
        let controls_only_evt = PlistValue::dict([
            (
                "controls",
                PlistValue::dict([
                    ("playButtonState", PlistValue::String("pause".to_string())),
                    ("targetRate", PlistValue::Real(1.0)),
                ]),
            ),
            (
                "nowplaying",
                PlistValue::dict([("pqiID", PlistValue::Int(980))]),
            ),
        ]);
        dispatch_playback_event_plist(&controls_only_evt);

        let sub_threshold_evt = PlistValue::dict([
            (
                "time",
                PlistValue::dict([
                    ("currentTime", PlistValue::Real(0.015)),
                    ("canBePositioned", PlistValue::Bool(true)),
                ]),
            ),
            (
                "nowplaying",
                PlistValue::dict([("pqiID", PlistValue::Int(980))]),
            ),
        ]);
        dispatch_playback_event_plist(&sub_threshold_evt);

        std::thread::sleep(Duration::from_millis(40));
        {
            let snap = SHARED.read().expect("read shared");
            assert!(
                snap.awaiting_audio_onset,
                "t<=0.02 must keep awaiting_audio_onset=true"
            );
            assert!(
                snap.anchor_instant.is_none(),
                "t<=0.02 must NOT arm anchor_instant wall-clock extrapolation"
            );
            assert!(
                snap.current_position_sec() <= 0.02,
                "position must stay anchored <= 0.02s before onset, got {}",
                snap.current_position_sec()
            );
            let smtc = snap.to_smtc_state();
            assert!(
                !smtc.position_is_calibrated,
                "unconfirmed Playing at 0.0 must report position_is_calibrated=false"
            );
            assert_eq!(
                smtc.sampled_at, None,
                "unconfirmed Playing at 0.0 must emit sampled_at=None"
            );
        }

        // 3. Once real audio advances past 20ms (`t=0.06`), onset locks cleanly and calibrates!
        let real_onset_evt = PlistValue::dict([
            (
                "controls",
                PlistValue::dict([("playButtonState", PlistValue::String("pause".to_string()))]),
            ),
            (
                "time",
                PlistValue::dict([
                    ("currentTime", PlistValue::Real(0.06)),
                    ("canBePositioned", PlistValue::Bool(true)),
                ]),
            ),
            (
                "nowplaying",
                PlistValue::dict([("pqiID", PlistValue::Int(980))]),
            ),
        ]);
        dispatch_playback_event_plist(&real_onset_evt);
        {
            let snap = SHARED.read().expect("read shared");
            assert!(!snap.awaiting_audio_onset, "t=0.06 must confirm audio onset");
            assert!(snap.anchor_instant.is_some());
            assert!(snap.anchor_pos_sec >= 0.06 && snap.anchor_pos_sec < 0.10);
            let smtc = snap.to_smtc_state();
            assert!(smtc.position_is_calibrated);
            assert!(smtc.sampled_at.is_some());
            assert_eq!(smtc.position_sec.floor() as u64, 0);
        }

        // 4. Safe fallback timeout: muted/silent track confirmed Playing+canBePositioned for
        //    >= AUDIO_ONSET_FALLBACK_TIMEOUT unlocks cleanly rather than sticking at 0:00 forever.
        {
            let mut snap = SHARED.write().expect("write shared");
            snap.awaiting_audio_onset = true;
            snap.anchor_pos_sec = 0.0;
            snap.anchor_instant = None;
            snap.can_be_positioned = true;
            snap.scrubber_indeterminate = false;
            snap.onset_playing_confirmed_at =
                Some(Instant::now() - AUDIO_ONSET_FALLBACK_TIMEOUT - Duration::from_millis(50));
        }
        dispatch_playback_event_plist(&premature_zero_evt);
        {
            let snap = SHARED.read().expect("read shared");
            assert!(
                !snap.awaiting_audio_onset,
                "safe fallback timeout must unlock awaiting_audio_onset"
            );
            assert!(snap.anchor_instant.is_some());
            assert!(snap.to_smtc_state().position_is_calibrated);
        }

        if let Ok(mut snap) = SHARED.write() {
            *snap = SharedSnapshot::default();
        }
    }
}
