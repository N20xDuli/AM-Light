use crate::backends::RepeatMode;
use base64::{engine::general_purpose, Engine as _};
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SmtcState {
    pub active: bool,
    pub app_id: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub status: String,
    pub position_sec: f64,
    pub duration_sec: f64,
    pub thumbnail_base64: Option<String>,
    pub artwork_url: Option<String>,
    pub backend_mode: String,
    pub audio_quality: Option<String>,
    pub volume: Option<f64>,
    pub agent_pid: Option<u32>,
    pub adam_id: Option<String>,
    pub stream_specs: Option<crate::audio_viz::StreamAudioSpecs>,
    #[serde(skip)]
    pub sampled_at: Option<Instant>,
    #[serde(default)]
    pub timeline_updated_univ: i64,
    #[serde(default)]
    pub position_is_calibrated: bool,
}

impl PartialEq for SmtcState {
    fn eq(&self, other: &Self) -> bool {
        self.active == other.active
            && self.app_id == other.app_id
            && self.title == other.title
            && self.artist == other.artist
            && self.album == other.album
            && self.status == other.status
            && self.position_sec == other.position_sec
            && self.duration_sec == other.duration_sec
            && self.thumbnail_base64 == other.thumbnail_base64
            && self.artwork_url == other.artwork_url
            && self.backend_mode == other.backend_mode
            && self.audio_quality == other.audio_quality
            && self.volume == other.volume
            && self.agent_pid == other.agent_pid
            && self.adam_id == other.adam_id
            && self.stream_specs == other.stream_specs
            && self.timeline_updated_univ == other.timeline_updated_univ
            && self.position_is_calibrated == other.position_is_calibrated
    }
}

static SMTC_EVENT_SEQ: AtomicU64 = AtomicU64::new(0);
static SMTC_MEDIA_DIRTY: AtomicBool = AtomicBool::new(true);
static SMTC_PUB_ENABLED: AtomicBool = AtomicBool::new(false);

#[inline]
pub fn smtc_event_seq() -> u64 {
    SMTC_EVENT_SEQ.load(Ordering::Acquire)
}

#[inline]
pub fn is_publisher_enabled() -> bool {
    SMTC_PUB_ENABLED.load(Ordering::Acquire)
}

/// Incoming playback control command received from Windows System Media Transport Controls
/// (`Win + A` media card, Lock Screen, keyboard media keys, Bluetooth headsets, or Lyricify).
#[derive(Clone, Debug, PartialEq)]
pub enum SmtcPublishedCommand {
    Play,
    Pause,
    Stop,
    Next,
    Previous,
    SeekSec(f64),
    Shuffle(bool),
    Repeat(RepeatMode),
}

/// Snapshot of AM-Light's built-in playback state published out to Windows SMTC.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SmtcPublishPayload {
    pub title: String,
    pub artist: String,
    pub album: String,
    pub status: String,
    pub position_sec: f64,
    pub duration_sec: f64,
    pub track_key: String,
    pub shuffle: bool,
    pub repeat: RepeatMode,
}

/// Session selection policy for the SMTC consumer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SmtcSessionFilter {
    /// Passive fallback for `AppleMusicNative`: only bind official Apple Music / iTunes sessions.
    AppleMusicOnly,
    /// `ExternalSmtc` takeover mode: bind any external media player session (excluding AM-Light itself).
    AnyExternal,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SmtcSessionPlayState {
    Playing,
    Paused,
    ChangingOrOpened,
    Stopped,
    ClosedOrUnknown,
}

pub(crate) struct SmtcSessionCandidate<'a> {
    pub idx: usize,
    pub app_id_lower: &'a str,
    pub play_state: SmtcSessionPlayState,
    pub is_current: bool,
    pub is_bound: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct SmtcControlsSnapshot {
    pub is_play_enabled: bool,
    pub is_pause_enabled: bool,
    pub is_toggle_enabled: bool,
    pub is_next_enabled: bool,
    pub is_prev_enabled: bool,
    pub is_position_enabled: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SmtcWinRtStep {
    Play,
    Pause,
    TogglePlayPause,
    Next,
    Previous,
}

/// Plans ordered WinRT SMTC transport attempts respecting the session's reported `Controls`
/// capabilities and live `PlaybackStatus` so players that only implement `TogglePlayPause`
/// (or only `Play`/`Pause`) are controlled reliably without double-toggling.
pub(crate) fn plan_smtc_winrt_steps(
    action: &str,
    play_state: SmtcSessionPlayState,
    controls: Option<SmtcControlsSnapshot>,
) -> Vec<SmtcWinRtStep> {
    match action {
        "play" => {
            let can_toggle_to_play = play_state != SmtcSessionPlayState::Playing;
            match controls {
                Some(c) if !c.is_play_enabled && c.is_toggle_enabled && can_toggle_to_play => {
                    vec![SmtcWinRtStep::TogglePlayPause, SmtcWinRtStep::Play]
                }
                _ if can_toggle_to_play => {
                    vec![SmtcWinRtStep::Play, SmtcWinRtStep::TogglePlayPause]
                }
                _ => vec![SmtcWinRtStep::Play],
            }
        }
        "pause" => {
            let can_toggle_to_pause = play_state == SmtcSessionPlayState::Playing;
            match controls {
                Some(c) if !c.is_pause_enabled && c.is_toggle_enabled && can_toggle_to_pause => {
                    vec![SmtcWinRtStep::TogglePlayPause, SmtcWinRtStep::Pause]
                }
                _ if can_toggle_to_pause => {
                    vec![SmtcWinRtStep::Pause, SmtcWinRtStep::TogglePlayPause]
                }
                _ => vec![SmtcWinRtStep::Pause],
            }
        }
        "toggle" => {
            let explicit = if play_state == SmtcSessionPlayState::Playing {
                SmtcWinRtStep::Pause
            } else {
                SmtcWinRtStep::Play
            };
            match controls {
                Some(c) if !c.is_toggle_enabled => vec![explicit, SmtcWinRtStep::TogglePlayPause],
                _ => vec![SmtcWinRtStep::TogglePlayPause, explicit],
            }
        }
        "next" => vec![SmtcWinRtStep::Next],
        "prev" => vec![SmtcWinRtStep::Previous],
        _ => Vec::new(),
    }
}

/// Maps an external SMTC `SourceAppUserModelId` to a lowercase process executable hint
/// (e.g. `QQMusic.exe`, `cloudmusic.exe`, `Spotify.exe`) for targeted `WM_APPCOMMAND` delivery
/// when an external player's WinRT SMTC command handler returns `false` or ignores commands.
pub(crate) fn extract_exe_hint_from_aumid(aumid: &str) -> Option<String> {
    let low = aumid.trim().to_ascii_lowercase();
    if low.is_empty() || is_self_aumid(&low) {
        return None;
    }
    // Check explicit `.exe` path or filename first
    let tail = low.rsplit(['\\', '/', '!']).next().unwrap_or(&low);
    if tail.ends_with(".exe") && tail.len() > 4 {
        return Some(tail.to_string());
    }
    for &(needle, exe) in &[
        ("qqmusic", "qqmusic.exe"),
        ("cloudmusic", "cloudmusic.exe"),
        ("kugou", "kugou.exe"),
        ("kwmusic", "kwmusic.exe"),
        ("kuwo", "kwmusic.exe"),
        ("spotify", "spotify.exe"),
        ("foobar2000", "foobar2000.exe"),
        ("musicbee", "musicbee.exe"),
        ("yesplaymusic", "yesplaymusic.exe"),
        ("lx-music", "lx-music-desktop.exe"),
        ("potplayer", "potplayer"),
        ("vlc", "vlc.exe"),
        ("aimp", "aimp.exe"),
        ("itunes", "itunes.exe"),
        ("applemusic", "applemusic.exe"),
        ("apple.music", "applemusic.exe"),
    ] {
        if low.contains(needle) {
            return Some(exe.to_string());
        }
    }
    None
}

#[inline]
pub(crate) fn is_apple_music_aumid(app_id_lower: &str) -> bool {
    if is_self_aumid(app_id_lower) {
        return false;
    }
    app_id_lower.contains("applemusic")
        || app_id_lower.contains("apple.music")
        || app_id_lower.contains("music.ui")
        || app_id_lower.contains("itunes")
}

/// Pure session priority selector shared by `AppleMusicOnly` and `AnyExternal` SMTC modes.
/// Always excludes AM-Light's own published session (`is_self_aumid`), prioritizes actively
/// `Playing` sessions over `Paused`/`Stopped`, prefers Windows' current session on ties, and
/// preserves the already-bound paused session to prevent ping-ponging across idle players.
pub(crate) fn select_best_smtc_session_index(
    candidates: &[SmtcSessionCandidate<'_>],
    filter: SmtcSessionFilter,
) -> Option<usize> {
    let mut best: Option<(u32, usize)> = None;
    for cand in candidates {
        if is_self_aumid(cand.app_id_lower) {
            continue;
        }
        if filter == SmtcSessionFilter::AppleMusicOnly && !is_apple_music_aumid(cand.app_id_lower) {
            continue;
        }
        let score: u32 = match cand.play_state {
            SmtcSessionPlayState::Playing => {
                if cand.is_current {
                    100
                } else if cand.is_bound {
                    90
                } else {
                    80
                }
            }
            SmtcSessionPlayState::Paused | SmtcSessionPlayState::ChangingOrOpened => {
                if cand.is_current {
                    60
                } else if cand.is_bound {
                    55
                } else {
                    50
                }
            }
            SmtcSessionPlayState::Stopped => {
                if cand.is_current {
                    20
                } else if cand.is_bound {
                    15
                } else {
                    10
                }
            }
            SmtcSessionPlayState::ClosedOrUnknown => {
                if filter == SmtcSessionFilter::AppleMusicOnly {
                    if cand.is_current {
                        6
                    } else {
                        5
                    }
                } else if cand.is_current {
                    4
                } else {
                    continue;
                }
            }
        };
        if best.is_none_or(|(best_score, _)| score > best_score) {
            best = Some((score, cand.idx));
        }
    }
    best.map(|(_, idx)| idx)
}

/// Defense-in-depth AUMID check so AM-Light's SMTC consumer never binds to its own published session.
#[inline]
pub fn is_self_aumid(app_id_lower: &str) -> bool {
    if app_id_lower.contains("am-light")
        || app_id_lower.contains("amlight")
        || app_id_lower.contains("am_light")
    {
        return true;
    }
    #[cfg(not(test))]
    {
        static SELF_EXE_NAME: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
        if let Some(exe_lower) = SELF_EXE_NAME.get_or_init(|| {
            std::env::current_exe()
                .ok()
                .and_then(|p| p.file_name().map(|n| n.to_string_lossy().to_ascii_lowercase()))
                .filter(|n| !n.is_empty())
        }) {
            if app_id_lower == exe_lower
                || app_id_lower.ends_with(&format!("\\{exe_lower}"))
                || app_id_lower.ends_with(&format!("/{exe_lower}"))
            {
                return true;
            }
        }
    }
    false
}

const SMTC_STALE_THUMB_WINDOW_MS: u64 = 2_500;
/// Media properties are re-read this often while the cover of a new song is still on its way.
const SMTC_FRESH_THUMB_RETRY_MS: u64 = 250;
/// How long after a song change a missing cover is worth the fast retry. Players that publish no
/// cover at all (browser tabs, podcasts) fall back to the normal interval afterwards.
const SMTC_FRESH_THUMB_WAIT_MS: u64 = 8_000;
const SMTC_MEDIA_REFRESH_MS: u64 = 2_000;

#[inline]
fn smtc_thumb_fnv1a_64(s: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in s.as_bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

/// Computes the album-level artwork identity for SMTC cross-track stale-thumbnail detection.
/// Tracks sharing the same non-empty album legitimately share cover art (0ms instant display);
/// tracks on different albums (or lacking album metadata) must not inherit the outgoing track's
/// delayed SMTC thumbnail during the ~2.5s async flush window.
pub fn smtc_album_identity_key(title: &str, artist: &str, album: &str) -> String {
    let al = album.trim().to_lowercase();
    let ar = artist.trim().to_lowercase();
    if !al.is_empty() {
        format!("alb:{ar}\x1f{al}")
    } else {
        format!("trk:{}\x1f{ar}", title.trim().to_lowercase())
    }
}

/// Deterministic SMTC thumbnail cache + cross-track stale-bleed guard.
/// Prevents Apple Music / external SMTC's async two-phase `MediaPropertiesChanged`
/// (title/artist updates before `Thumbnail` finishes flushing) from permanently locking
/// the previous song's cover art onto the new song.
#[derive(Clone, Debug, Default)]
pub struct SmtcThumbCacheState {
    pub current_track_key: String,
    pub current_album_key: String,
    pub current_thumb_b64: Option<String>,
    pub current_thumb_hash: Option<u64>,
    pub prev_album_key: String,
    pub prev_thumb_hash: Option<u64>,
    pub track_switched_at_ms: u64,
    pub awaiting_fresh_thumb: bool,
}

impl SmtcThumbCacheState {
    pub fn should_read_thumbnail(&self, track_key: &str, media_dirty: bool) -> bool {
        media_dirty
            || self.current_track_key != track_key
            || self.current_thumb_b64.is_none()
            || self.awaiting_fresh_thumb
    }

    pub fn is_awaiting_fresh_thumb(&self) -> bool {
        self.awaiting_fresh_thumb
    }

    /// How old the cached media properties may get before they are read again.
    pub fn media_refresh_interval_ms(&self, now_ms: u64) -> u64 {
        if self.awaiting_fresh_thumb
            && now_ms.saturating_sub(self.track_switched_at_ms) < SMTC_FRESH_THUMB_WAIT_MS
        {
            SMTC_FRESH_THUMB_RETRY_MS
        } else {
            SMTC_MEDIA_REFRESH_MS
        }
    }

    pub fn cached_thumbnail(&self, track_key: &str) -> Option<String> {
        if self.current_track_key == track_key {
            self.current_thumb_b64.clone()
        } else {
            None
        }
    }

    pub fn commit_read_thumbnail(
        &mut self,
        track_key: &str,
        title: &str,
        artist: &str,
        album: &str,
        fresh_b64: Option<String>,
        now_ms: u64,
    ) -> Option<String> {
        let new_album_key = smtc_album_identity_key(title, artist, album);
        if self.current_track_key != track_key {
            if self.current_thumb_hash.is_some() && !self.current_album_key.is_empty() {
                self.prev_album_key = self.current_album_key.clone();
                self.prev_thumb_hash = self.current_thumb_hash;
            }
            self.current_track_key = track_key.to_string();
            self.current_album_key = new_album_key.clone();
            self.track_switched_at_ms = now_ms;
            self.current_thumb_b64 = None;
            self.current_thumb_hash = None;
            self.awaiting_fresh_thumb = false;
        }

        let fresh_hash = fresh_b64
            .as_deref()
            .filter(|s| !s.is_empty())
            .map(smtc_thumb_fnv1a_64);
        let different_album = !self.prev_album_key.is_empty()
            && !new_album_key.is_empty()
            && self.prev_album_key != new_album_key;
        let same_as_prev_bytes = fresh_hash.is_some() && fresh_hash == self.prev_thumb_hash;
        let within_bleed_window =
            now_ms.saturating_sub(self.track_switched_at_ms) < SMTC_STALE_THUMB_WINDOW_MS;

        if different_album && same_as_prev_bytes && within_bleed_window {
            self.current_thumb_b64 = None;
            self.current_thumb_hash = None;
            self.awaiting_fresh_thumb = true;
            return None;
        }

        if let Some(b64) = fresh_b64.filter(|s| !s.is_empty()) {
            self.current_thumb_b64 = Some(b64.clone());
            self.current_thumb_hash = fresh_hash;
            self.awaiting_fresh_thumb = false;
            Some(b64)
        } else {
            self.current_thumb_b64 = None;
            self.current_thumb_hash = None;
            self.awaiting_fresh_thumb = true;
            None
        }
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }
}

/// Pure deterministic timeline update policy for SMTC publishing:
/// immediately updates on track switch, play/pause toggle, seek, duration change,
/// playback drift >0.35s, paused seek >0.20s, or gentle 5s heartbeat while playing.
#[inline]
pub fn compute_timeline_should_update(
    force: bool,
    track_changed: bool,
    status_changed: bool,
    is_playing: bool,
    cur_pos: f64,
    cur_dur: f64,
    last_pos: f64,
    last_dur: f64,
    elapsed_sec: f64,
) -> bool {
    if force || track_changed || status_changed || (cur_dur - last_dur).abs() > 0.25 {
        return true;
    }
    if is_playing {
        let predicted = last_pos + elapsed_sec.max(0.0);
        (cur_pos - predicted).abs() > 0.35 || elapsed_sec >= 5.0
    } else {
        (cur_pos - last_pos).abs() > 0.20
    }
}

/// Computes and latches the frozen playhead position when transitioning `Playing -> Paused`.
/// Uses the calibrated playhead anchor when available and within `2.2s` of `raw_sec`, otherwise
/// falls back cleanly to `raw_sec`.
#[inline]
pub(crate) fn latch_smtc_pause_position(
    has_cal: bool,
    cal_base_sec: f64,
    cal_anchor_inst: Option<Instant>,
    raw_sec: f64,
    paused_pos_sec: &mut Option<f64>,
    cal_trusted: &mut bool,
    synthetic_timeline_id: &mut i64,
) -> f64 {
    let frozen = if has_cal {
        cal_anchor_inst
            .map(|t0| cal_base_sec + t0.elapsed().as_secs_f64())
            .filter(|&pred| (pred - raw_sec).abs() <= 2.2)
            .unwrap_or(raw_sec)
    } else {
        raw_sec
    };
    *paused_pos_sec = Some(frozen);
    *cal_trusted = false;
    *synthetic_timeline_id = synthetic_timeline_id.wrapping_add(1);
    frozen
}

/// Resolves the paused SMTC playhead position from a latched `paused_pos_sec` without gating on
/// `cal_trusted` (which is intentionally cleared upon pause). Preserves `paused_pos_sec` across
/// delayed paused timeline updates unless raw Windows SMTC ticks jump by `> 2.2s` (genuine
/// external seek in the official app), in which case `paused_pos_sec` is updated to `raw_sec`.
///
/// Returns `Some((resolved_pos_sec, synthetic_timeline_id, jumped))` when a paused latch applies.
#[inline]
pub(crate) fn resolve_paused_smtc_position(
    paused_pos_sec: &mut Option<f64>,
    has_cal: &mut bool,
    cal_trusted: &mut bool,
    cal_anchor_inst: &mut Option<Instant>,
    synthetic_timeline_id: &mut i64,
    raw_sec: f64,
) -> Option<(f64, i64, bool)> {
    let pp = (*paused_pos_sec)?;
    if (pp - raw_sec).abs() > 2.2 {
        *paused_pos_sec = Some(raw_sec);
        *has_cal = false;
        *cal_trusted = false;
        *cal_anchor_inst = None;
        *synthetic_timeline_id = synthetic_timeline_id.wrapping_add(1);
        Some((raw_sec, *synthetic_timeline_id, true))
    } else {
        Some((pp, *synthetic_timeline_id, false))
    }
}

/// Transitions SMTC calibration state from `Paused -> Playing` without dropping `cal_trusted`
/// while `TimelineProperties.LastUpdatedTime` (`current_tl_univ`) is still the pre-pause timestamp.
/// Records `resume_stale_tl_univ` and keeps `cal_trusted = true` anchored at `frozen` until a
/// genuinely fresh `TimelineProperties` arrives.
#[allow(clippy::too_many_arguments)]
#[inline]
pub(crate) fn resume_smtc_from_pause(
    paused_pos_sec: &mut Option<f64>,
    has_cal: &mut bool,
    cal_trusted: &mut bool,
    cal_base_sec: &mut f64,
    cal_anchor_inst: &mut Option<Instant>,
    resume_stale_tl_univ: &mut Option<i64>,
    synthetic_timeline_id: &mut i64,
    fallback_pos_sec: Option<f64>,
    current_tl_univ: i64,
    now_inst: Instant,
) {
    *resume_stale_tl_univ = (current_tl_univ > 0).then_some(current_tl_univ);
    if let Some(frozen) = paused_pos_sec.take().or(fallback_pos_sec) {
        *cal_base_sec = frozen;
        *cal_anchor_inst = Some(now_inst);
        *has_cal = true;
        *cal_trusted = true;
    }
    *synthetic_timeline_id = synthetic_timeline_id.wrapping_add(1);
}

/// Resolves the live `Playing` SMTC playhead position during `get_smtc_state()`.
///
/// Guarantees that a stale pre-pause `TimelineProperties.LastUpdatedTime` (`resume_stale_tl_univ`)
/// NEVER extrapolates `out_pos += (now_univ - tl_univ)` (which would jump forward by the entire
/// pause duration), and transitions cleanly once a genuinely new `TimelineProperties` arrives.
#[allow(clippy::too_many_arguments)]
pub(crate) fn resolve_playing_smtc_position(
    has_cal: &mut bool,
    cal_trusted: &mut bool,
    cal_base_sec: &mut f64,
    cal_anchor_inst: &mut Option<Instant>,
    paused_pos_sec: &mut Option<f64>,
    resume_stale_tl_univ: &mut Option<i64>,
    synthetic_timeline_id: &mut i64,
    was_playing: bool,
    prev_raw_ticks: i64,
    raw_ticks: i64,
    tl_univ: i64,
    now_inst: Instant,
    now_univ: i64,
) -> (f64, i64, bool) {
    const TICKS_PER_SEC_I: i64 = 10_000_000;
    const TICKS_PER_SEC_F: f64 = 10_000_000.0;

    let raw_sec = (raw_ticks as f64) / TICKS_PER_SEC_F;
    let is_whole_second = (raw_ticks % TICKS_PER_SEC_I) == 0;

    if !was_playing {
        resume_smtc_from_pause(
            paused_pos_sec,
            has_cal,
            cal_trusted,
            cal_base_sec,
            cal_anchor_inst,
            resume_stale_tl_univ,
            synthetic_timeline_id,
            Some(raw_sec),
            tl_univ,
            now_inst,
        );
    } else {
        *paused_pos_sec = None;
    }

    let stale_tl_active = match *resume_stale_tl_univ {
        Some(stale) => {
            let tl_changed = tl_univ > 0 && tl_univ != stale;
            let pos_changed = prev_raw_ticks >= 0 && raw_ticks != prev_raw_ticks;
            if tl_changed || pos_changed {
                *resume_stale_tl_univ = None;
                if tl_changed && !is_whole_second {
                    *has_cal = false;
                    *cal_trusted = false;
                    *cal_anchor_inst = None;
                }
                tl_univ == stale
            } else {
                true
            }
        }
        None => false,
    };

    let mut out_pos = raw_sec;
    let mut cal_fresh = *has_cal && *cal_trusted && cal_anchor_inst.is_some();
    if cal_fresh {
        let cand_cal = *cal_base_sec
            + cal_anchor_inst
                .map(|t0| now_inst.saturating_duration_since(t0).as_secs_f64())
                .unwrap_or(0.0);
        // Invalidate calibration only if a newly updated (non-stale) `tl_univ` diverges >2.2s.
        if !stale_tl_active
            && tl_univ != 0
            && prev_raw_ticks != raw_ticks
            && (cand_cal - raw_sec).abs() > 2.2
        {
            *has_cal = false;
            *cal_trusted = false;
            *cal_anchor_inst = None;
            cal_fresh = false;
        } else {
            out_pos = cand_cal;
        }
    }

    if cal_fresh {
        (out_pos, *synthetic_timeline_id, *cal_trusted)
    } else {
        if !stale_tl_active && tl_univ > 100_000_000_000_000_000 {
            let elapsed_sec = ((now_univ - tl_univ).max(0) as f64) / TICKS_PER_SEC_F;
            if elapsed_sec < 1800.0 {
                out_pos += elapsed_sec;
            }
        }
        (out_pos, tl_univ, !is_whole_second && !stale_tl_active)
    }
}

#[cfg(target_os = "windows")]
mod win {
    use super::*;
    use std::cell::RefCell;
    use std::collections::VecDeque;
    use std::future::Future;
    use std::pin::Pin;
    use std::sync::{mpsc, Arc, Mutex, MutexGuard, OnceLock, TryLockError};
    use std::task::{Context, Poll, Wake, Waker};
    use windows::core::{
        Error as WinError, IUnknown, Interface, BOOL, HRESULT, HSTRING, PCWSTR, PWSTR,
    };
    use windows::Foundation::{TimeSpan, TypedEventHandler};
    use windows::Media::Control::{
        CurrentSessionChangedEventArgs, GlobalSystemMediaTransportControlsSession,
        GlobalSystemMediaTransportControlsSessionManager,
        GlobalSystemMediaTransportControlsSessionPlaybackStatus, MediaPropertiesChangedEventArgs,
        PlaybackInfoChangedEventArgs, SessionsChangedEventArgs, TimelinePropertiesChangedEventArgs,
    };
    use windows::Media::{
        AutoRepeatModeChangeRequestedEventArgs, MediaPlaybackAutoRepeatMode, MediaPlaybackStatus,
        MediaPlaybackType, PlaybackPositionChangeRequestedEventArgs,
        ShuffleEnabledChangeRequestedEventArgs, SystemMediaTransportControls, SystemMediaTransportControlsButton,
        SystemMediaTransportControlsButtonPressedEventArgs,
        SystemMediaTransportControlsTimelineProperties,
    };
    use windows::Storage::Streams::{
        DataReader, DataWriter, InMemoryRandomAccessStream, RandomAccessStreamReference,
    };
    use windows::Win32::Foundation::{
        CloseHandle, HANDLE, HWND, LPARAM, WAIT_OBJECT_0, WAIT_TIMEOUT, WPARAM,
    };
    use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_MULTITHREADED};
    use windows::Win32::System::Threading::{
        CreateEventW, OpenProcess, QueryFullProcessImageNameW, SetEvent, WaitForSingleObject,
        PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
    };
    use windows::Win32::System::WinRT::ISystemMediaTransportControlsInterop;
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, VIRTUAL_KEY,
        VK_MEDIA_NEXT_TRACK, VK_MEDIA_PLAY_PAUSE, VK_MEDIA_PREV_TRACK,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetWindowThreadProcessId, IsIconic, IsWindowVisible, SendMessageTimeoutW,
        ShowWindow, SMTO_ABORTIFHUNG, SW_MINIMIZE, WM_APPCOMMAND,
    };

    const TICKS_PER_SEC: i64 = 10_000_000;
    /// Sub-second WinRT/SMTC event IPC lag compensation (`LyricsBlossom` `0x40210c`: `now - 295ms`).
    const ROLLOVER_IPC_COMP_SEC: f64 = 0.295;
    /// Bounded WinRT wait budget for metadata/session/thumbnail operations (ms).
    const SMTC_METADATA_TIMEOUT_MS: u32 = 2_500;
    /// Bounded WinRT wait budget for playback transport control operations (ms).
    const SMTC_CONTROL_TIMEOUT_MS: u32 = 4_000;
    /// `HRESULT_FROM_WIN32(ERROR_TIMEOUT)` (`0x800705B4`).
    const HRESULT_ERROR_TIMEOUT: HRESULT = HRESULT(0x8007_05B4u32 as i32);

    /// Ref-counted Win32 Event handle closed only when the final `Arc` drops.
    /// Sharing `Arc<OwnedWin32Event>` between the waiter and WinRT `CompletedHandler` waker
    /// guarantees zero handle-UAF even if WinRT fires a late completion callback after timeout.
    struct OwnedWin32Event(HANDLE);

    unsafe impl Send for OwnedWin32Event {}
    unsafe impl Sync for OwnedWin32Event {}

    impl OwnedWin32Event {
        fn new_auto_reset() -> windows::core::Result<Arc<Self>> {
            let handle = unsafe { CreateEventW(None, false, false, PCWSTR::null()) }?;
            Ok(Arc::new(Self(handle)))
        }

        #[inline]
        fn signal(&self) {
            if !self.0.is_invalid() && !self.0.0.is_null() {
                unsafe {
                    let _ = SetEvent(self.0);
                }
            }
        }

        #[inline]
        fn raw(&self) -> HANDLE {
            self.0
        }
    }

    impl Wake for OwnedWin32Event {
        fn wake(self: Arc<Self>) {
            self.signal();
        }

        fn wake_by_ref(self: &Arc<Self>) {
            self.signal();
        }
    }

    impl Drop for OwnedWin32Event {
        fn drop(&mut self) {
            if !self.0.is_invalid() && !self.0.0.is_null() {
                unsafe {
                    let _ = CloseHandle(self.0);
                }
            }
        }
    }

    /// Drives a WinRT async future (or test future) using a Win32 auto-reset event with a strict
    /// wall-clock timeout. Invokes `on_timeout` (e.g. `IAsyncInfo::Cancel()`) if the deadline expires.
    pub(super) fn await_future_with_win32_event<F, T>(
        mut fut: F,
        timeout: Duration,
        label: &'static str,
        on_timeout: impl FnOnce(),
    ) -> windows::core::Result<T>
    where
        F: Future<Output = windows::core::Result<T>> + Unpin,
    {
        let evt = OwnedWin32Event::new_auto_reset()?;
        let waker = Waker::from(Arc::clone(&evt));
        let mut cx = Context::from_waker(&waker);
        let deadline = Instant::now() + timeout;

        loop {
            if let Poll::Ready(res) = Pin::new(&mut fut).poll(&mut cx) {
                return res;
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                on_timeout();
                crate::logger::warn(
                    "smtc",
                    &format!(
                        "WinRT async op '{label}' timed out after {}ms; canceled",
                        timeout.as_millis()
                    ),
                );
                return Err(WinError::new(
                    HRESULT_ERROR_TIMEOUT,
                    format!(
                        "SMTC WinRT operation '{label}' timed out after {}ms",
                        timeout.as_millis()
                    ),
                ));
            }
            let wait_ms = (remaining.as_millis().min(u32::MAX as u128) as u32).max(1);
            let wait_rc = unsafe { WaitForSingleObject(evt.raw(), wait_ms) };
            if wait_rc == WAIT_OBJECT_0 {
                continue;
            }
            if wait_rc == WAIT_TIMEOUT {
                // One final non-blocking poll in case completion raced right at the timeout boundary.
                if let Poll::Ready(res) = Pin::new(&mut fut).poll(&mut cx) {
                    return res;
                }
                on_timeout();
                crate::logger::warn(
                    "smtc",
                    &format!(
                        "WinRT async op '{label}' timed out after {}ms; canceled",
                        timeout.as_millis()
                    ),
                );
                return Err(WinError::new(
                    HRESULT_ERROR_TIMEOUT,
                    format!(
                        "SMTC WinRT operation '{label}' timed out after {}ms",
                        timeout.as_millis()
                    ),
                ));
            }
            on_timeout();
            return Err(WinError::from_thread());
        }
    }

    /// Bounded WinRT `IAsyncOperation` waiter: fast-paths already-completed operations with zero
    /// kernel event allocation, and otherwise waits on a Win32 event up to `$timeout_ms` before
    /// calling `IAsyncInfo::Cancel()` and returning a timeout error.
    macro_rules! await_winrt_op_timeout {
        ($op:expr, $timeout_ms:expr, $label:expr) => {{
            let __op = $op;
            match __op.Status() {
                // `AsyncStatus::Started == 0`; any other status (Completed=1, Canceled=2, Error=3)
                // can retrieve its final result/error immediately without allocating a Win32 event.
                Ok(__st) if __st.0 != 0 => __op.GetResults(),
                Ok(_) => {
                    let __op_cancel = __op.clone();
                    await_future_with_win32_event(
                        ::std::future::IntoFuture::into_future(__op),
                        Duration::from_millis($timeout_ms as u64),
                        $label,
                        move || {
                            let _ = __op_cancel.Cancel();
                        },
                    )
                }
                Err(__e) => Err(__e),
            }
        }};
    }

    static SMTC_LOCK_POISON_REPORTED: AtomicBool = AtomicBool::new(false);

    fn report_smtc_poison_once(site: &'static str) {
        if !SMTC_LOCK_POISON_REPORTED.swap(true, Ordering::AcqRel) {
            let msg = crate::sync_guard::format_poison_recovered_banner("smtc::STATE", site);
            crate::logger::error("smtc", &msg);
            crate::sync_guard::push_lock_fault_banner(msg);
        }
    }

    struct SmtcComGuard {
        should_uninit: bool,
    }

    impl Drop for SmtcComGuard {
        fn drop(&mut self) {
            if self.should_uninit {
                unsafe {
                    CoUninitialize();
                }
            }
        }
    }

    thread_local! {
        static SMTC_COM_GUARD: RefCell<Option<SmtcComGuard>> = const { RefCell::new(None) };
    }

    fn ensure_com() {
        SMTC_COM_GUARD.with(|cell| {
            let mut slot = cell.borrow_mut();
            if slot.is_none() {
                unsafe {
                    // Initialize MTA COM once per thread and pair it with CoUninitialize on thread exit.
                    // Only store the guard if CoInitializeEx succeeded (S_OK / S_FALSE); on temporary
                    // RPC_E_CHANGED_MODE, allow future calls on this thread to retry once STA exits.
                    let hr = CoInitializeEx(None, COINIT_MULTITHREADED);
                    if hr.is_ok() {
                        *slot = Some(SmtcComGuard {
                            should_uninit: true,
                        });
                    }
                    let _ = crate::am_agent::init_process_com_security();
                }
            }
        });
    }

    #[inline]
    fn session_identity_ptr(sess: &GlobalSystemMediaTransportControlsSession) -> usize {
        sess.cast::<IUnknown>()
            .map(|u| u.as_raw() as usize)
            .unwrap_or_else(|_| sess.as_raw() as usize)
    }

    #[inline]
    fn classify_session_play_state(
        sess: &GlobalSystemMediaTransportControlsSession,
    ) -> SmtcSessionPlayState {
        match sess.GetPlaybackInfo().and_then(|info| info.PlaybackStatus()) {
            Ok(GlobalSystemMediaTransportControlsSessionPlaybackStatus::Playing) => {
                SmtcSessionPlayState::Playing
            }
            Ok(GlobalSystemMediaTransportControlsSessionPlaybackStatus::Paused) => {
                SmtcSessionPlayState::Paused
            }
            Ok(GlobalSystemMediaTransportControlsSessionPlaybackStatus::Changing)
            | Ok(GlobalSystemMediaTransportControlsSessionPlaybackStatus::Opened) => {
                SmtcSessionPlayState::ChangingOrOpened
            }
            Ok(GlobalSystemMediaTransportControlsSessionPlaybackStatus::Stopped) => {
                SmtcSessionPlayState::Stopped
            }
            _ => SmtcSessionPlayState::ClosedOrUnknown,
        }
    }

    struct SmtcTracker {
        manager: Option<GlobalSystemMediaTransportControlsSessionManager>,
        sessions_token: Option<i64>,
        current_session_token: Option<i64>,
        bound_session: Option<GlobalSystemMediaTransportControlsSession>,
        bound_raw_ptr: usize,
        bound_aumid_lower: String,
        tl_token: Option<i64>,
        pb_token: Option<i64>,
        mp_token: Option<i64>,
        consecutive_rpc_errors: u32,
        // Cached media metadata (refreshed on `MediaPropertiesChanged` + 2.0s watchdog)
        cached_title: String,
        cached_artist: String,
        cached_album: String,
        cached_thumb: Option<String>,
        last_media_fetch: Option<Instant>,
        // Sub-second whole-second rollover phase calibrator (`#7` `0x401f0f..0x402383`)
        track_key: String,
        prev_raw_ticks: i64,
        was_playing: bool,
        has_cal: bool,
        cal_trusted: bool,
        cal_base_sec: f64,
        cal_anchor_inst: Option<Instant>,
        paused_pos_sec: Option<f64>,
        resume_stale_tl_univ: Option<i64>,
        synthetic_timeline_id: i64,
        last_song_timeline_univ: i64,
        prev_song_timeline_univ: i64,
    }

    impl SmtcTracker {
        fn reset_session_state(&mut self) {
            self.cached_title.clear();
            self.cached_artist.clear();
            self.cached_album.clear();
            self.cached_thumb = None;
            self.last_media_fetch = None;
            self.track_key.clear();
            self.prev_raw_ticks = -1;
            self.was_playing = false;
            self.has_cal = false;
            self.cal_trusted = false;
            self.cal_base_sec = 0.0;
            self.cal_anchor_inst = None;
            self.paused_pos_sec = None;
            self.resume_stale_tl_univ = None;
            self.last_song_timeline_univ = 0;
            self.prev_song_timeline_univ = 0;
            self.consecutive_rpc_errors = 0;
            self.synthetic_timeline_id = self.synthetic_timeline_id.wrapping_add(1);
        }
    }

    impl Default for SmtcTracker {
        fn default() -> Self {
            Self {
                manager: None,
                sessions_token: None,
                current_session_token: None,
                bound_session: None,
                bound_raw_ptr: 0,
                bound_aumid_lower: String::new(),
                tl_token: None,
                pb_token: None,
                mp_token: None,
                consecutive_rpc_errors: 0,
                cached_title: String::new(),
                cached_artist: String::new(),
                cached_album: String::new(),
                cached_thumb: None,
                last_media_fetch: None,
                track_key: String::new(),
                prev_raw_ticks: -1,
                was_playing: false,
                has_cal: false,
                cal_trusted: false,
                cal_base_sec: 0.0,
                cal_anchor_inst: None,
                paused_pos_sec: None,
                resume_stale_tl_univ: None,
                synthetic_timeline_id: 1_000_000,
                last_song_timeline_univ: 0,
                prev_song_timeline_univ: 0,
            }
        }
    }

    static SMTC_TRACKER: OnceLock<Mutex<SmtcTracker>> = OnceLock::new();
    static SMTC_THUMB_CACHE: OnceLock<Mutex<SmtcThumbCacheState>> = OnceLock::new();
    static SMTC_EPOCH_START: OnceLock<Instant> = OnceLock::new();

    #[inline]
    fn smtc_now_ms() -> u64 {
        SMTC_EPOCH_START
            .get_or_init(Instant::now)
            .elapsed()
            .as_millis() as u64
    }

    fn thumb_cache_mtx() -> &'static Mutex<SmtcThumbCacheState> {
        SMTC_THUMB_CACHE.get_or_init(|| Mutex::new(SmtcThumbCacheState::default()))
    }

    fn tracker_mtx() -> &'static Mutex<SmtcTracker> {
        SMTC_TRACKER.get_or_init(|| Mutex::new(SmtcTracker::default()))
    }

    fn lock_tracker(site: &'static str) -> MutexGuard<'static, SmtcTracker> {
        tracker_mtx().lock().unwrap_or_else(|poisoned| {
            report_smtc_poison_once(site);
            poisoned.into_inner()
        })
    }

    fn lock_thumb_cache(site: &'static str) -> MutexGuard<'static, SmtcThumbCacheState> {
        thumb_cache_mtx().lock().unwrap_or_else(|poisoned| {
            report_smtc_poison_once(site);
            poisoned.into_inner()
        })
    }

    fn unsubscribe_session_events(
        sess: GlobalSystemMediaTransportControlsSession,
        tl_t: Option<i64>,
        pb_t: Option<i64>,
        mp_t: Option<i64>,
    ) {
        if let Some(t) = tl_t {
            let _ = sess.RemoveTimelinePropertiesChanged(t);
        }
        if let Some(t) = pb_t {
            let _ = sess.RemovePlaybackInfoChanged(t);
        }
        if let Some(t) = mp_t {
            let _ = sess.RemoveMediaPropertiesChanged(t);
        }
        drop(sess);
    }

    fn unsubscribe_manager_events(
        mgr: GlobalSystemMediaTransportControlsSessionManager,
        sessions_tok: Option<i64>,
        curr_tok: Option<i64>,
    ) {
        if let Some(t) = sessions_tok {
            let _ = mgr.RemoveSessionsChanged(t);
        }
        if let Some(t) = curr_tok {
            let _ = mgr.RemoveCurrentSessionChanged(t);
        }
        drop(mgr);
    }

    fn invalidate_bound_session_only() {
        let old_unbind = {
            let mut tr = lock_tracker("invalidate_bound_session_only");
            tr.bound_raw_ptr = 0;
            tr.bound_aumid_lower.clear();
            tr.reset_session_state();
            let old_s = tr.bound_session.take();
            let tl_t = tr.tl_token.take();
            let pb_t = tr.pb_token.take();
            let mp_t = tr.mp_token.take();
            old_s.map(|s| (s, tl_t, pb_t, mp_t))
        };
        lock_thumb_cache("invalidate_bound_session_only::clear_thumb").clear();
        if let Some((old_s, tl_t, pb_t, mp_t)) = old_unbind {
            unsubscribe_session_events(old_s, tl_t, pb_t, mp_t);
        }
    }

    fn invalidate_manager_and_session() {
        let (old_mgr, old_sess_tok, old_curr_tok, old_unbind) = {
            let mut tr = lock_tracker("invalidate_manager_and_session");
            let m = tr.manager.take();
            let st = tr.sessions_token.take();
            let ct = tr.current_session_token.take();
            let old_s = tr.bound_session.take();
            let tl_t = tr.tl_token.take();
            let pb_t = tr.pb_token.take();
            let mp_t = tr.mp_token.take();
            tr.bound_raw_ptr = 0;
            tr.bound_aumid_lower.clear();
            tr.reset_session_state();
            (m, st, ct, old_s.map(|s| (s, tl_t, pb_t, mp_t)))
        };
        lock_thumb_cache("invalidate_manager_and_session::clear_thumb").clear();
        if let Some((old_s, tl_t, pb_t, mp_t)) = old_unbind {
            unsubscribe_session_events(old_s, tl_t, pb_t, mp_t);
        }
        if let Some(m) = old_mgr {
            unsubscribe_manager_events(m, old_sess_tok, old_curr_tok);
        }
    }

    /// Resets the currently bound SMTC consumer session so backend switches start cleanly
    /// without lingering metadata or timeline latches from a previous player.
    pub fn reset_consumer_session() {
        invalidate_bound_session_only();
        SMTC_MEDIA_DIRTY.store(true, Ordering::Release);
        SMTC_EVENT_SEQ.fetch_add(1, Ordering::Release);
    }

    fn handle_timeline_event(sess: &GlobalSystemMediaTransportControlsSession) {
        let sender_ptr = session_identity_ptr(sess);
        let now_inst = Instant::now();
        let is_playing = sess
            .GetPlaybackInfo()
            .and_then(|info| info.PlaybackStatus())
            .map(|s| s == GlobalSystemMediaTransportControlsSessionPlaybackStatus::Playing)
            .unwrap_or(false);
        let Ok(tl) = sess.GetTimelineProperties() else {
            return;
        };
        let start = tl.StartTime().map(|d| d.Duration).unwrap_or(0);
        let pos = tl.Position().map(|d| d.Duration).unwrap_or(0);
        let tl_univ = tl.LastUpdatedTime().map(|dt| dt.UniversalTime).unwrap_or(0);
        let raw_ticks = (pos - start).max(0);
        let is_whole_second = (raw_ticks % TICKS_PER_SEC) == 0;

        {
            let mut tr_guard = lock_tracker("handle_timeline_event");
            let tr = &mut *tr_guard;
            if tr.bound_raw_ptr == 0 || tr.bound_raw_ptr != sender_ptr {
                return;
            }
            let mut handled_stale_resume = false;
            if !is_playing {
                tr.resume_stale_tl_univ = None;
            } else if let Some(stale_univ) = tr.resume_stale_tl_univ {
                let tl_changed = tl_univ > 0 && tl_univ != stale_univ;
                let pos_changed = tr.prev_raw_ticks >= 0 && raw_ticks != tr.prev_raw_ticks;
                if tl_changed || pos_changed {
                    tr.resume_stale_tl_univ = None;
                } else {
                    // Duplicate pre-pause TimelineProperties while resuming: preserve resume anchor.
                    tr.was_playing = true;
                    handled_stale_resume = true;
                }
            } else if !tr.was_playing
                && tl_univ > 0
                && tl_univ == tr.last_song_timeline_univ
                && (tr.prev_raw_ticks < 0 || raw_ticks == tr.prev_raw_ticks)
            {
                // TimelinePropertiesChanged fired on Paused -> Playing while tl_univ is still stale.
                let raw_sec = (raw_ticks as f64) / (TICKS_PER_SEC as f64);
                resume_smtc_from_pause(
                    &mut tr.paused_pos_sec,
                    &mut tr.has_cal,
                    &mut tr.cal_trusted,
                    &mut tr.cal_base_sec,
                    &mut tr.cal_anchor_inst,
                    &mut tr.resume_stale_tl_univ,
                    &mut tr.synthetic_timeline_id,
                    Some(raw_sec),
                    tl_univ,
                    now_inst,
                );
                tr.prev_raw_ticks = raw_ticks;
                tr.was_playing = true;
                handled_stale_resume = true;
            }

            if !handled_stale_resume {
                if is_whole_second {
                    if is_playing
                        && tr.was_playing
                        && tr.prev_raw_ticks >= 0
                        && (raw_ticks - tr.prev_raw_ticks) == TICKS_PER_SEC
                    {
                        let new_cal_sec = (raw_ticks as f64) / (TICKS_PER_SEC as f64) + ROLLOVER_IPC_COMP_SEC;
                        let drift_exceeds = if tr.has_cal && tr.cal_trusted {
                            tr.cal_anchor_inst
                                .map(|t0| {
                                    let pred = tr.cal_base_sec + t0.elapsed().as_secs_f64();
                                    (new_cal_sec - pred).abs() > 0.050
                                })
                                .unwrap_or(true)
                        } else {
                            true
                        };
                        tr.cal_base_sec = new_cal_sec;
                        tr.cal_anchor_inst = Some(now_inst);
                        tr.has_cal = true;
                        tr.cal_trusted = true;
                        tr.paused_pos_sec = None;
                        if drift_exceeds {
                            tr.synthetic_timeline_id = tr.synthetic_timeline_id.wrapping_add(1);
                        }
                    } else if is_playing
                        && (!tr.was_playing
                            || tr.prev_raw_ticks < 0
                            || (raw_ticks - tr.prev_raw_ticks).abs() >= TICKS_PER_SEC)
                    {
                        // Non-`+1s` jump or start/resume with fresh timeline: clear phase lock until next clean `+1.000s` rollover
                        tr.has_cal = false;
                        tr.cal_trusted = false;
                        tr.cal_anchor_inst = None;
                        tr.paused_pos_sec = None;
                        tr.synthetic_timeline_id = tr.synthetic_timeline_id.wrapping_add(1);
                    } else if !is_playing && tr.was_playing {
                        let raw_sec = (raw_ticks as f64) / (TICKS_PER_SEC as f64);
                        let _ = latch_smtc_pause_position(
                            tr.has_cal,
                            tr.cal_base_sec,
                            tr.cal_anchor_inst,
                            raw_sec,
                            &mut tr.paused_pos_sec,
                            &mut tr.cal_trusted,
                            &mut tr.synthetic_timeline_id,
                        );
                    } else if !is_playing {
                        let raw_sec = (raw_ticks as f64) / (TICKS_PER_SEC as f64);
                        let _ = resolve_paused_smtc_position(
                            &mut tr.paused_pos_sec,
                            &mut tr.has_cal,
                            &mut tr.cal_trusted,
                            &mut tr.cal_anchor_inst,
                            &mut tr.synthetic_timeline_id,
                            raw_sec,
                        );
                    }
                } else {
                    let raw_sec = (raw_ticks as f64) / (TICKS_PER_SEC as f64);
                    tr.has_cal = false;
                    tr.cal_trusted = false;
                    if is_playing {
                        tr.paused_pos_sec = None;
                    } else {
                        let _ = resolve_paused_smtc_position(
                            &mut tr.paused_pos_sec,
                            &mut tr.has_cal,
                            &mut tr.cal_trusted,
                            &mut tr.cal_anchor_inst,
                            &mut tr.synthetic_timeline_id,
                            raw_sec,
                        );
                    }
                }
                tr.prev_raw_ticks = raw_ticks;
                tr.was_playing = is_playing;
                if tl_univ > 0 {
                    tr.last_song_timeline_univ = tl_univ;
                }
            }
        }

        SMTC_EVENT_SEQ.fetch_add(1, Ordering::Release);
        crate::audio_viz::wake_registered_ui_window();
    }

    fn handle_playback_info_event(sess: &GlobalSystemMediaTransportControlsSession) {
        let sender_ptr = session_identity_ptr(sess);
        let now_inst = Instant::now();
        let is_playing = sess
            .GetPlaybackInfo()
            .and_then(|info| info.PlaybackStatus())
            .map(|s| s == GlobalSystemMediaTransportControlsSessionPlaybackStatus::Playing)
            .unwrap_or(false);
        let tl_snapshot = sess.GetTimelineProperties().ok().map(|tl| {
            let start = tl.StartTime().map(|d| d.Duration).unwrap_or(0);
            let pos = tl.Position().map(|d| d.Duration).unwrap_or(0);
            let tl_univ = tl.LastUpdatedTime().map(|dt| dt.UniversalTime).unwrap_or(0);
            let raw_sec = ((pos - start).max(0) as f64) / (TICKS_PER_SEC as f64);
            (raw_sec, tl_univ)
        });

        {
            let mut tr_guard = lock_tracker("handle_playback_info_event");
            let tr = &mut *tr_guard;
            if tr.bound_raw_ptr == 0 || tr.bound_raw_ptr != sender_ptr {
                return;
            }
            if !is_playing && tr.was_playing {
                if tr.has_cal {
                    if let Some(t0) = tr.cal_anchor_inst {
                        tr.paused_pos_sec = Some(tr.cal_base_sec + t0.elapsed().as_secs_f64());
                    }
                } else if let Some((raw_sec, tl_univ)) = tl_snapshot {
                    let elapsed = if tl_univ > 0 {
                        let unix_100ns = (std::time::SystemTime::now()
                            .duration_since(std::time::UNIX_EPOCH)
                            .unwrap_or_default()
                            .as_nanos()
                            / 100) as i64;
                        let now_univ = unix_100ns + 116_444_736_000_000_000i64;
                        (((now_univ - tl_univ).max(0) as f64) / (TICKS_PER_SEC as f64))
                            .clamp(0.0, 15.0)
                    } else {
                        0.0
                    };
                    tr.paused_pos_sec = Some(raw_sec + elapsed);
                }
                tr.cal_trusted = false;
                tr.resume_stale_tl_univ = None;
                tr.synthetic_timeline_id = tr.synthetic_timeline_id.wrapping_add(1);
            } else if is_playing && !tr.was_playing {
                let current_tl_univ = tl_snapshot
                    .map(|(_, u)| u)
                    .filter(|&u| u > 0)
                    .unwrap_or(tr.last_song_timeline_univ);
                if let (Some(frozen), Some((raw_sec, tl_u))) = (tr.paused_pos_sec, tl_snapshot) {
                    if tl_u > 0
                        && tl_u != tr.last_song_timeline_univ
                        && (raw_sec - frozen).abs() > 2.2
                    {
                        tr.paused_pos_sec = Some(raw_sec);
                    }
                }
                let fallback_pos = tl_snapshot.map(|(sec, _)| sec).or_else(|| {
                    (tr.prev_raw_ticks >= 0)
                        .then_some((tr.prev_raw_ticks as f64) / (TICKS_PER_SEC as f64))
                });
                resume_smtc_from_pause(
                    &mut tr.paused_pos_sec,
                    &mut tr.has_cal,
                    &mut tr.cal_trusted,
                    &mut tr.cal_base_sec,
                    &mut tr.cal_anchor_inst,
                    &mut tr.resume_stale_tl_univ,
                    &mut tr.synthetic_timeline_id,
                    fallback_pos,
                    current_tl_univ,
                    now_inst,
                );
            }
            tr.was_playing = is_playing;
        }

        SMTC_EVENT_SEQ.fetch_add(1, Ordering::Release);
        crate::audio_viz::wake_registered_ui_window();
    }

    fn acquire_session_manager() -> Option<GlobalSystemMediaTransportControlsSessionManager> {
        let existing = lock_tracker("acquire_session_manager::read_mgr")
            .manager
            .clone();
        if let Some(m) = existing {
            return Some(m);
        }
        let req_op = GlobalSystemMediaTransportControlsSessionManager::RequestAsync().ok()?;
        let fresh_mgr = await_winrt_op_timeout!(
            req_op,
            SMTC_METADATA_TIMEOUT_MS,
            "SessionManager::RequestAsync"
        )
        .ok()?;
        let sessions_tok = fresh_mgr
            .SessionsChanged(&TypedEventHandler::<
                GlobalSystemMediaTransportControlsSessionManager,
                SessionsChangedEventArgs,
            >::new(|_mgr, _args| {
                SMTC_MEDIA_DIRTY.store(true, Ordering::Release);
                SMTC_EVENT_SEQ.fetch_add(1, Ordering::Release);
                crate::audio_viz::wake_registered_ui_window();
                Ok(())
            }))
            .ok();
        let curr_tok = fresh_mgr
            .CurrentSessionChanged(&TypedEventHandler::<
                GlobalSystemMediaTransportControlsSessionManager,
                CurrentSessionChangedEventArgs,
            >::new(|_mgr, _args| {
                SMTC_MEDIA_DIRTY.store(true, Ordering::Release);
                SMTC_EVENT_SEQ.fetch_add(1, Ordering::Release);
                crate::audio_viz::wake_registered_ui_window();
                Ok(())
            }))
            .ok();
        let mut duplicate_mgr: Option<(
            GlobalSystemMediaTransportControlsSessionManager,
            Option<i64>,
            Option<i64>,
        )> = None;
        let chosen_mgr = {
            let mut tr = lock_tracker("acquire_session_manager::store_mgr");
            if let Some(existing) = tr.manager.clone() {
                duplicate_mgr = Some((fresh_mgr, sessions_tok, curr_tok));
                existing
            } else {
                tr.manager = Some(fresh_mgr.clone());
                tr.sessions_token = sessions_tok;
                tr.current_session_token = curr_tok;
                fresh_mgr
            }
        };
        if let Some((dup_mgr, dup_st, dup_ct)) = duplicate_mgr {
            unsubscribe_manager_events(dup_mgr, dup_st, dup_ct);
        }
        Some(chosen_mgr)
    }

    fn pick_smtc_session(
        manager: &GlobalSystemMediaTransportControlsSessionManager,
        filter: SmtcSessionFilter,
        bound_ptr: usize,
        bound_aumid_lower: &str,
    ) -> Result<Option<GlobalSystemMediaTransportControlsSession>, ()> {
        let sessions = manager.GetSessions().map_err(|_| ())?;
        let curr_opt = manager.GetCurrentSession().ok();
        let curr_ptr = curr_opt.as_ref().map(session_identity_ptr).unwrap_or(0);
        let curr_aumid = curr_opt
            .as_ref()
            .and_then(|s| s.SourceAppUserModelId().ok())
            .map(|h| h.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default();

        let mut list: Vec<(GlobalSystemMediaTransportControlsSession, String, SmtcSessionPlayState, bool, bool)> =
            Vec::new();
        let count = sessions.Size().unwrap_or(0);
        for i in 0..count {
            if let Ok(sess) = sessions.GetAt(i) {
                let app_id = sess
                    .SourceAppUserModelId()
                    .map(|h| h.to_string_lossy().to_ascii_lowercase())
                    .unwrap_or_default();
                let id_ptr = session_identity_ptr(&sess);
                let is_curr = (curr_ptr != 0 && id_ptr == curr_ptr)
                    || (!curr_aumid.is_empty() && app_id == curr_aumid && curr_ptr == 0);
                let is_bound = (bound_ptr != 0 && id_ptr == bound_ptr)
                    || (!bound_aumid_lower.is_empty() && app_id == bound_aumid_lower && bound_ptr == 0);
                let play_state = classify_session_play_state(&sess);
                list.push((sess, app_id, play_state, is_curr, is_bound));
            }
        }
        // Include `GetCurrentSession()` if it wasn't returned in `GetSessions()`.
        if let Some(curr) = curr_opt {
            let already = list
                .iter()
                .any(|(s, _, _, is_curr, _)| *is_curr || session_identity_ptr(s) == curr_ptr);
            if !already {
                let is_bound = bound_ptr != 0 && curr_ptr == bound_ptr;
                let play_state = classify_session_play_state(&curr);
                list.push((curr, curr_aumid, play_state, true, is_bound));
            }
        }

        let candidates: Vec<SmtcSessionCandidate<'_>> = list
            .iter()
            .enumerate()
            .map(|(idx, (_, app_id, play_state, is_curr, is_bound))| SmtcSessionCandidate {
                idx,
                app_id_lower: app_id.as_str(),
                play_state: *play_state,
                is_current: *is_curr,
                is_bound: *is_bound,
            })
            .collect();

        Ok(select_best_smtc_session_index(&candidates, filter).map(|i| list.swap_remove(i).0))
    }

    fn find_smtc_session(
        filter: SmtcSessionFilter,
    ) -> Option<GlobalSystemMediaTransportControlsSession> {
        ensure_com();

        let (bound_ptr, bound_aumid_lower) = {
            let tr = lock_tracker("find_smtc_session::read_bound");
            (tr.bound_raw_ptr, tr.bound_aumid_lower.clone())
        };

        // 1. Obtain cached SessionManager and pick best matching session (with 1-shot re-acquire
        //    if the cached SessionManager RPC became invalid, e.g. Explorer / NPSMSvc restart).
        let manager = acquire_session_manager()?;
        let sess_opt = match pick_smtc_session(&manager, filter, bound_ptr, &bound_aumid_lower) {
            Ok(s) => s,
            Err(()) => {
                invalidate_manager_and_session();
                let fresh = acquire_session_manager()?;
                pick_smtc_session(&fresh, filter, 0, "").ok()?
            }
        };

        let Some(sess) = sess_opt else {
            invalidate_bound_session_only();
            return None;
        };

        // 2. Subscribe WinRT timeline/playback/media listeners if COM session identity changed
        let raw_ptr = session_identity_ptr(&sess);
        let sess_aumid_lower = sess
            .SourceAppUserModelId()
            .map(|h| h.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default();
        let already_bound = {
            let tr = lock_tracker("find_smtc_session::check_bound");
            tr.bound_raw_ptr == raw_ptr && tr.bound_session.is_some()
        };

        if !already_bound {
            let old_unbind = {
                let mut tr = lock_tracker("find_smtc_session::take_old");
                if tr.bound_raw_ptr == raw_ptr && tr.bound_session.is_some() {
                    return Some(sess);
                }
                let old_s = tr.bound_session.take();
                let tl_t = tr.tl_token.take();
                let pb_t = tr.pb_token.take();
                let mp_t = tr.mp_token.take();
                tr.bound_raw_ptr = 0;
                tr.bound_aumid_lower.clear();
                old_s.map(|s| (s, tl_t, pb_t, mp_t))
            };
            if let Some((old_s, tl_t, pb_t, mp_t)) = old_unbind {
                unsubscribe_session_events(old_s, tl_t, pb_t, mp_t);
            }

            let tl_tok = sess
                .TimelinePropertiesChanged(&TypedEventHandler::<
                    GlobalSystemMediaTransportControlsSession,
                    TimelinePropertiesChangedEventArgs,
                >::new(|sender, _args| {
                    if let Some(s) = sender.as_ref() {
                        handle_timeline_event(s);
                    }
                    Ok(())
                }))
                .ok();
            let pb_tok = sess
                .PlaybackInfoChanged(&TypedEventHandler::<
                    GlobalSystemMediaTransportControlsSession,
                    PlaybackInfoChangedEventArgs,
                >::new(|sender, _args| {
                    if let Some(s) = sender.as_ref() {
                        handle_playback_info_event(s);
                    }
                    Ok(())
                }))
                .ok();
            let mp_tok = sess
                .MediaPropertiesChanged(&TypedEventHandler::<
                    GlobalSystemMediaTransportControlsSession,
                    MediaPropertiesChangedEventArgs,
                >::new(|sender, _args| {
                    if let Some(s) = sender.as_ref() {
                        let sp = session_identity_ptr(s);
                        let is_bound = {
                            let tr = lock_tracker("media_properties_changed::check");
                            tr.bound_raw_ptr != 0 && tr.bound_raw_ptr == sp
                        };
                        if !is_bound {
                            return Ok(());
                        }
                    }
                    SMTC_MEDIA_DIRTY.store(true, Ordering::Release);
                    SMTC_EVENT_SEQ.fetch_add(1, Ordering::Release);
                    crate::audio_viz::wake_registered_ui_window();
                    Ok(())
                }))
                .ok();

            let mut duplicate_tokens: Option<(Option<i64>, Option<i64>, Option<i64>)> = None;
            let mut displaced_unbind: Option<(
                GlobalSystemMediaTransportControlsSession,
                Option<i64>,
                Option<i64>,
                Option<i64>,
            )> = None;
            let mut installed = false;
            {
                let mut tr = lock_tracker("find_smtc_session::store_bound");
                if tr.bound_raw_ptr == raw_ptr && tr.bound_session.is_some() {
                    // Concurrent caller already bound this exact session: release our duplicate
                    // tokens cleanly outside the lock so we never leak event subscriptions.
                    duplicate_tokens = Some((tl_tok, pb_tok, mp_tok));
                } else {
                    let prev_s = tr.bound_session.replace(sess.clone());
                    let prev_tl = std::mem::replace(&mut tr.tl_token, tl_tok);
                    let prev_pb = std::mem::replace(&mut tr.pb_token, pb_tok);
                    let prev_mp = std::mem::replace(&mut tr.mp_token, mp_tok);
                    if let Some(ps) = prev_s {
                        displaced_unbind = Some((ps, prev_tl, prev_pb, prev_mp));
                    }
                    tr.bound_raw_ptr = raw_ptr;
                    tr.bound_aumid_lower = sess_aumid_lower;
                    tr.reset_session_state();
                    installed = true;
                }
            }
            if let Some((dup_tl, dup_pb, dup_mp)) = duplicate_tokens {
                unsubscribe_session_events(sess.clone(), dup_tl, dup_pb, dup_mp);
            }
            if let Some((old_s, old_tl, old_pb, old_mp)) = displaced_unbind {
                unsubscribe_session_events(old_s, old_tl, old_pb, old_mp);
            }
            if installed {
                SMTC_MEDIA_DIRTY.store(true, Ordering::Release);
                lock_thumb_cache("find_smtc_session::reset_thumb").clear();
            }
        }

        Some(sess)
    }

    fn read_thumbnail_b64(
        session_props: &windows::Media::Control::GlobalSystemMediaTransportControlsSessionMediaProperties,
    ) -> Option<String> {
        let thumb_ref = session_props.Thumbnail().ok()?;
        let open_op = thumb_ref.OpenReadAsync().ok()?;
        let stream = await_winrt_op_timeout!(
            open_op,
            SMTC_METADATA_TIMEOUT_MS,
            "Thumbnail::OpenReadAsync"
        )
        .ok()?;
        let size = stream.Size().ok()?;
        if size == 0 || size > 4 * 1024 * 1024 {
            return None;
        }
        let size_u32 = size as u32;
        let reader = DataReader::CreateDataReader(&stream).ok()?;
        let load_op = reader.LoadAsync(size_u32).ok()?;
        let loaded = await_winrt_op_timeout!(
            load_op,
            SMTC_METADATA_TIMEOUT_MS,
            "DataReader::LoadAsync"
        )
        .ok()?;
        if loaded == 0 {
            return None;
        }
        let mut buf = vec![0u8; loaded as usize];
        reader.ReadBytes(&mut buf).ok()?;
        Some(general_purpose::STANDARD.encode(buf))
    }

    pub fn get_smtc_state() -> SmtcState {
        get_smtc_state_for(SmtcSessionFilter::AppleMusicOnly)
    }

    pub fn get_smtc_state_for(filter: SmtcSessionFilter) -> SmtcState {
        let Some(session) = find_smtc_session(filter) else {
            return SmtcState {
                status: "Stopped".to_string(),
                sampled_at: Some(Instant::now()),
                ..SmtcState::default()
            };
        };

        let app_id = session
            .SourceAppUserModelId()
            .map(|s| s.to_string_lossy())
            .unwrap_or_default();

        let (status, pb_info_ok) = match session.GetPlaybackInfo() {
            Ok(info) => match info.PlaybackStatus() {
                Ok(GlobalSystemMediaTransportControlsSessionPlaybackStatus::Playing) => ("Playing", true),
                Ok(GlobalSystemMediaTransportControlsSessionPlaybackStatus::Paused) => ("Paused", true),
                Ok(GlobalSystemMediaTransportControlsSessionPlaybackStatus::Stopped) => ("Stopped", true),
                Ok(GlobalSystemMediaTransportControlsSessionPlaybackStatus::Changing)
                | Ok(GlobalSystemMediaTransportControlsSessionPlaybackStatus::Opened) => ("Paused", true),
                _ => ("Unknown", false),
            },
            Err(_) => ("Unknown", false),
        };
        let status = status.to_string();

        // Refresh MediaProperties immediately on `MediaPropertiesChanged`, empty cache,
        // 250ms retry while a new song's thumbnail is delayed, or 2.0s watchdog (`#7` `0x404ca5`).
        let media_dirty = SMTC_MEDIA_DIRTY.swap(false, Ordering::AcqRel);
        let watchdog_ms = lock_thumb_cache("get_smtc_state::refresh_interval")
            .media_refresh_interval_ms(smtc_now_ms());
        let need_media_fetch = media_dirty || {
            let tr = lock_tracker("get_smtc_state::need_media_fetch");
            tr.cached_title.is_empty()
                || tr
                    .last_media_fetch
                    .is_none_or(|t0| t0.elapsed() >= Duration::from_millis(watchdog_ms))
        };

        let (title, artist, album, thumbnail_base64) = if need_media_fetch {
            match session.TryGetMediaPropertiesAsync().ok().and_then(|op| {
                await_winrt_op_timeout!(
                    op,
                    SMTC_METADATA_TIMEOUT_MS,
                    "Session::TryGetMediaPropertiesAsync"
                )
                .ok()
            }) {
                Some(props) => {
                    let t = props.Title().map(|h| h.to_string_lossy()).unwrap_or_default();
                    let ar = props.Artist().map(|h| h.to_string_lossy()).unwrap_or_default();
                    let al = props
                        .AlbumTitle()
                        .map(|h| h.to_string_lossy())
                        .unwrap_or_default();
                    let thumb_key = format!("{t}\x1f{ar}\x1f{al}");
                    let thumb = if !t.is_empty() {
                        let should_read = lock_thumb_cache("get_smtc_state::should_read")
                            .should_read_thumbnail(&thumb_key, media_dirty);
                        if should_read {
                            let fresh = read_thumbnail_b64(&props);
                            let now_ms = smtc_now_ms();
                            lock_thumb_cache("get_smtc_state::commit_thumb")
                                .commit_read_thumbnail(&thumb_key, &t, &ar, &al, fresh, now_ms)
                        } else {
                            lock_thumb_cache("get_smtc_state::cached_thumb")
                                .cached_thumbnail(&thumb_key)
                        }
                    } else {
                        None
                    };
                    {
                        let mut tr = lock_tracker("get_smtc_state::cache_media");
                        tr.cached_title = t.clone();
                        tr.cached_artist = ar.clone();
                        tr.cached_album = al.clone();
                        tr.cached_thumb = thumb.clone();
                        tr.last_media_fetch = Some(Instant::now());
                    }
                    (t, ar, al, thumb)
                }
                None => {
                    let tr = lock_tracker("get_smtc_state::fallback_media");
                    (
                        tr.cached_title.clone(),
                        tr.cached_artist.clone(),
                        tr.cached_album.clone(),
                        tr.cached_thumb.clone(),
                    )
                }
            }
        } else {
            let tr = lock_tracker("get_smtc_state::cached_media");
            (
                tr.cached_title.clone(),
                tr.cached_artist.clone(),
                tr.cached_album.clone(),
                tr.cached_thumb.clone(),
            )
        };

        let sampled_now = Instant::now();
        let (position_sec, duration_sec, timeline_updated_univ, position_is_calibrated, tl_ok) =
            match session.GetTimelineProperties() {
                Ok(tl) => {
                    let start = tl.StartTime().map(|d| d.Duration).unwrap_or(0);
                    let end = tl.EndTime().map(|d| d.Duration).unwrap_or(0);
                    let pos = tl.Position().map(|d| d.Duration).unwrap_or(0);
                    let tl_univ = tl.LastUpdatedTime().map(|dt| dt.UniversalTime).unwrap_or(0);
                    let dur = ((end - start).max(0) as f64) / (TICKS_PER_SEC as f64);
                    let raw_ticks = (pos - start).max(0);
                    let is_whole_second = (raw_ticks % TICKS_PER_SEC) == 0;
                    let is_playing = status == "Playing";

                    let mut out_pos = (raw_ticks as f64) / (TICKS_PER_SEC as f64);
                    let out_univ;
                    let out_cal;

                    {
                        let mut tr_guard = lock_tracker("get_smtc_state::timeline");
                        let tr = &mut *tr_guard;
                        let new_tkey = format!("{title}\x1f{artist}\x1f{album}");
                        if !title.is_empty() && tr.track_key != new_tkey {
                            if !tr.track_key.is_empty() {
                                tr.prev_song_timeline_univ = tr.last_song_timeline_univ;
                            }
                            tr.track_key = new_tkey;
                            tr.prev_raw_ticks = raw_ticks;
                            tr.has_cal = false;
                            tr.cal_trusted = false;
                            tr.cal_anchor_inst = None;
                            tr.paused_pos_sec = None;
                            tr.resume_stale_tl_univ = None;
                            tr.synthetic_timeline_id = tr.synthetic_timeline_id.wrapping_add(1);
                        }

                        if tl_univ > 0 && tl_univ == tr.prev_song_timeline_univ {
                            // MediaProperties updated to Song B before TimelineProperties updated from Song A!
                            out_pos = 0.0;
                            out_univ = tl_univ;
                            out_cal = false;
                        } else {
                            if tl_univ > 0 {
                                tr.last_song_timeline_univ = tl_univ;
                                tr.prev_song_timeline_univ = 0;
                            }
                            let raw_sec = (raw_ticks as f64) / (TICKS_PER_SEC as f64);
                            if !is_playing {
                                tr.resume_stale_tl_univ = None;
                                if tr.paused_pos_sec.is_none() && tr.was_playing && tr.has_cal {
                                    let _ = latch_smtc_pause_position(
                                        tr.has_cal,
                                        tr.cal_base_sec,
                                        tr.cal_anchor_inst,
                                        raw_sec,
                                        &mut tr.paused_pos_sec,
                                        &mut tr.cal_trusted,
                                        &mut tr.synthetic_timeline_id,
                                    );
                                }
                                if let Some((paused_pos, synth_id, jumped)) =
                                    resolve_paused_smtc_position(
                                        &mut tr.paused_pos_sec,
                                        &mut tr.has_cal,
                                        &mut tr.cal_trusted,
                                        &mut tr.cal_anchor_inst,
                                        &mut tr.synthetic_timeline_id,
                                        raw_sec,
                                    )
                                {
                                    out_pos = paused_pos;
                                    out_univ = synth_id;
                                    out_cal = !jumped || !is_whole_second;
                                } else {
                                    out_univ = tl_univ;
                                    out_cal = !is_whole_second;
                                }
                            } else {
                                let unix_100ns = (std::time::SystemTime::now()
                                    .duration_since(std::time::UNIX_EPOCH)
                                    .unwrap_or_default()
                                    .as_nanos()
                                    / 100)
                                    as i64;
                                let now_univ = unix_100ns + 116_444_736_000_000_000i64;
                                let (p, u, c) = resolve_playing_smtc_position(
                                    &mut tr.has_cal,
                                    &mut tr.cal_trusted,
                                    &mut tr.cal_base_sec,
                                    &mut tr.cal_anchor_inst,
                                    &mut tr.paused_pos_sec,
                                    &mut tr.resume_stale_tl_univ,
                                    &mut tr.synthetic_timeline_id,
                                    tr.was_playing,
                                    tr.prev_raw_ticks,
                                    raw_ticks,
                                    tl_univ,
                                    sampled_now,
                                    now_univ,
                                );
                                out_pos = p;
                                out_univ = u;
                                out_cal = c;
                            }
                            tr.was_playing = is_playing;
                            tr.prev_raw_ticks = raw_ticks;
                        }
                    }

                    if dur > 0.0 && out_pos > dur {
                        out_pos = dur;
                    }
                    (out_pos.max(0.0), dur, out_univ, out_cal, true)
                }
                Err(_) => (0.0, 0.0, 0, false, false),
            };

        // Self-heal dead/zombie sessions (e.g. player crashed or NPSMSvc restarted) instead of
        // remaining permanently stuck on stale cached ghost metadata.
        if !pb_info_ok && !tl_ok {
            let errs = {
                let mut tr = lock_tracker("get_smtc_state::rpc_err");
                tr.consecutive_rpc_errors = tr.consecutive_rpc_errors.saturating_add(1);
                tr.consecutive_rpc_errors
            };
            if errs >= 4 {
                invalidate_manager_and_session();
            } else if errs >= 2 {
                invalidate_bound_session_only();
            }
            return SmtcState {
                status: "Stopped".to_string(),
                sampled_at: Some(sampled_now),
                ..SmtcState::default()
            };
        } else {
            let mut tr = lock_tracker("get_smtc_state::rpc_ok");
            tr.consecutive_rpc_errors = 0;
        }

        let active = !title.is_empty() || status == "Playing" || status == "Paused";

        SmtcState {
            active,
            app_id,
            title,
            artist,
            album,
            status,
            position_sec,
            duration_sec,
            thumbnail_base64,
            backend_mode: if active {
                "smtc".to_string()
            } else {
                String::new()
            },
            sampled_at: Some(sampled_now),
            timeline_updated_univ,
            position_is_calibrated,
            ..SmtcState::default()
        }
    }

    const APPCOMMAND_MEDIA_NEXTTRACK: usize = 11;
    const APPCOMMAND_MEDIA_PREVIOUSTRACK: usize = 12;
    const APPCOMMAND_MEDIA_PLAY_PAUSE: usize = 14;
    const APPCOMMAND_MEDIA_PLAY: usize = 46;
    const APPCOMMAND_MEDIA_PAUSE: usize = 47;

    fn read_session_controls(
        sess: &GlobalSystemMediaTransportControlsSession,
    ) -> Option<SmtcControlsSnapshot> {
        let info = sess.GetPlaybackInfo().ok()?;
        let c = info.Controls().ok()?;
        Some(SmtcControlsSnapshot {
            is_play_enabled: c.IsPlayEnabled().unwrap_or(false),
            is_pause_enabled: c.IsPauseEnabled().unwrap_or(false),
            is_toggle_enabled: c.IsPlayPauseToggleEnabled().unwrap_or(false),
            is_next_enabled: c.IsNextEnabled().unwrap_or(false),
            is_prev_enabled: c.IsPreviousEnabled().unwrap_or(false),
            is_position_enabled: c.IsPlaybackPositionEnabled().unwrap_or(false),
        })
    }

    fn execute_winrt_step(
        session: &GlobalSystemMediaTransportControlsSession,
        step: SmtcWinRtStep,
    ) -> Result<bool, String> {
        match step {
            SmtcWinRtStep::TogglePlayPause => {
                let op = session
                    .TryTogglePlayPauseAsync()
                    .map_err(|e| format!("切换播放失败: {e}"))?;
                await_winrt_op_timeout!(op, SMTC_CONTROL_TIMEOUT_MS, "TryTogglePlayPauseAsync")
                    .map_err(|e| format!("切换播放失败: {e}"))
            }
            SmtcWinRtStep::Play => {
                let op = session
                    .TryPlayAsync()
                    .map_err(|e| format!("播放失败: {e}"))?;
                await_winrt_op_timeout!(op, SMTC_CONTROL_TIMEOUT_MS, "TryPlayAsync")
                    .map_err(|e| format!("播放失败: {e}"))
            }
            SmtcWinRtStep::Pause => {
                let op = session
                    .TryPauseAsync()
                    .map_err(|e| format!("暂停失败: {e}"))?;
                await_winrt_op_timeout!(op, SMTC_CONTROL_TIMEOUT_MS, "TryPauseAsync")
                    .map_err(|e| format!("暂停失败: {e}"))
            }
            SmtcWinRtStep::Next => {
                SMTC_MEDIA_DIRTY.store(true, Ordering::Release);
                let op = session
                    .TrySkipNextAsync()
                    .map_err(|e| format!("下一曲失败: {e}"))?;
                await_winrt_op_timeout!(op, SMTC_CONTROL_TIMEOUT_MS, "TrySkipNextAsync")
                    .map_err(|e| format!("下一曲失败: {e}"))
            }
            SmtcWinRtStep::Previous => {
                SMTC_MEDIA_DIRTY.store(true, Ordering::Release);
                let op = session
                    .TrySkipPreviousAsync()
                    .map_err(|e| format!("上一曲失败: {e}"))?;
                await_winrt_op_timeout!(op, SMTC_CONTROL_TIMEOUT_MS, "TrySkipPreviousAsync")
                    .map_err(|e| format!("上一曲失败: {e}"))
            }
        }
    }

    fn play_state_matches_expected(
        action: &str,
        before: SmtcSessionPlayState,
        now: SmtcSessionPlayState,
    ) -> bool {
        match action {
            "play" => now == SmtcSessionPlayState::Playing,
            "pause" => now != SmtcSessionPlayState::Playing,
            "toggle" => (now == SmtcSessionPlayState::Playing) != (before == SmtcSessionPlayState::Playing),
            _ => true,
        }
    }

    fn wait_for_play_state_change(
        session: &GlobalSystemMediaTransportControlsSession,
        action: &str,
        before: SmtcSessionPlayState,
        max_wait_ms: u64,
    ) -> bool {
        let start = Instant::now();
        while start.elapsed().as_millis() < max_wait_ms as u128 {
            let cur = classify_session_play_state(session);
            if play_state_matches_expected(action, before, cur) {
                return true;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        play_state_matches_expected(action, before, classify_session_play_state(session))
    }

    struct TargetPlayerEnumCtx {
        exe_hint_lower: String,
        visible_hwnds: Vec<HWND>,
        hidden_hwnds: Vec<HWND>,
    }

    unsafe extern "system" fn enum_external_player_windows(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let ctx_ptr = lparam.0 as *mut TargetPlayerEnumCtx;
        if ctx_ptr.is_null() {
            return BOOL(0);
        }
        let mut pid: u32 = 0;
        unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
        if pid == 0 {
            return BOOL(1);
        }
        let Ok(proc_handle) =
            (unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) })
        else {
            return BOOL(1);
        };
        let mut buf = [0u16; 512];
        let mut len = buf.len() as u32;
        let ok = unsafe {
            QueryFullProcessImageNameW(
                proc_handle,
                PROCESS_NAME_WIN32,
                PWSTR(buf.as_mut_ptr()),
                &mut len,
            )
        };
        let _ = unsafe { CloseHandle(proc_handle) };
        if ok.is_ok() && len > 0 {
            let exe_path = String::from_utf16_lossy(&buf[..len as usize]);
            if let Some(fname) = Path::new(&exe_path)
                .file_name()
                .and_then(|n| n.to_str())
                .map(|s| s.to_ascii_lowercase())
            {
                let ctx = unsafe { &mut *ctx_ptr };
                let matched = if ctx.exe_hint_lower.ends_with(".exe") {
                    fname == ctx.exe_hint_lower
                } else {
                    fname.contains(&ctx.exe_hint_lower)
                };
                if matched {
                    if unsafe { IsWindowVisible(hwnd) }.as_bool() {
                        if ctx.visible_hwnds.len() < 8 {
                            ctx.visible_hwnds.push(hwnd);
                        }
                    } else if ctx.hidden_hwnds.len() < 12 {
                        ctx.hidden_hwnds.push(hwnd);
                    }
                }
            }
        }
        BOOL(1)
    }

    fn send_wm_appcommand_to_player(exe_hint_lower: &str, app_cmd: usize) -> bool {
        let mut ctx = TargetPlayerEnumCtx {
            exe_hint_lower: exe_hint_lower.to_string(),
            visible_hwnds: Vec::new(),
            hidden_hwnds: Vec::new(),
        };
        let ptr = (&mut ctx as *mut TargetPlayerEnumCtx) as isize;
        let _ = unsafe { EnumWindows(Some(enum_external_player_windows), LPARAM(ptr)) };
        let lparam = LPARAM((app_cmd << 16) as isize);
        for hwnd in ctx
            .visible_hwnds
            .into_iter()
            .chain(ctx.hidden_hwnds.into_iter())
        {
            let mut result: usize = 0;
            let sent = unsafe {
                SendMessageTimeoutW(
                    hwnd,
                    WM_APPCOMMAND,
                    WPARAM(hwnd.0 as usize),
                    lparam,
                    SMTO_ABORTIFHUNG,
                    250,
                    Some(&mut result),
                )
            };
            if sent.0 != 0 && result != 0 {
                return true;
            }
        }
        false
    }

    fn send_global_media_vk(vk: VIRTUAL_KEY) -> bool {
        if is_publisher_enabled() {
            return false;
        }
        let inputs = [
            INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 {
                    ki: KEYBDINPUT {
                        wVk: vk,
                        wScan: 0,
                        dwFlags: Default::default(),
                        time: 0,
                        dwExtraInfo: 0,
                    },
                },
            },
            INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 {
                    ki: KEYBDINPUT {
                        wVk: vk,
                        wScan: 0,
                        dwFlags: KEYEVENTF_KEYUP,
                        time: 0,
                        dwExtraInfo: 0,
                    },
                },
            },
        ];
        let sent = unsafe { SendInput(&inputs, std::mem::size_of::<INPUT>() as i32) };
        sent == 2
    }

    fn fallback_control_external_player(
        session: &GlobalSystemMediaTransportControlsSession,
        aumid_lower: &str,
        action: &str,
        before_state: SmtcSessionPlayState,
    ) -> bool {
        if is_self_aumid(aumid_lower) {
            return false;
        }
        let is_play_pause = matches!(action, "play" | "pause" | "toggle");
        if is_play_pause
            && play_state_matches_expected(action, before_state, classify_session_play_state(session))
        {
            return true;
        }

        // 1. Targeted `WM_APPCOMMAND` directly to the external player's top-level window
        //    (covers minimized-to-tray Win32 players like QQMusic.exe & cloudmusic.exe without stealing focus!)
        if let Some(exe_hint) = extract_exe_hint_from_aumid(aumid_lower) {
            let cmds: &[usize] = match action {
                "play" => &[APPCOMMAND_MEDIA_PLAY, APPCOMMAND_MEDIA_PLAY_PAUSE],
                "pause" => &[APPCOMMAND_MEDIA_PAUSE, APPCOMMAND_MEDIA_PLAY_PAUSE],
                "toggle" => &[APPCOMMAND_MEDIA_PLAY_PAUSE],
                "next" => &[APPCOMMAND_MEDIA_NEXTTRACK],
                "prev" => &[APPCOMMAND_MEDIA_PREVIOUSTRACK],
                _ => &[],
            };
            for &cmd in cmds {
                if send_wm_appcommand_to_player(&exe_hint, cmd) {
                    if !is_play_pause
                        || wait_for_play_state_change(session, action, before_state, 160)
                    {
                        crate::logger::info(
                            "smtc",
                            &format!(
                                "External SMTC fallback WM_APPCOMMAND({cmd}) succeeded for '{exe_hint}' ({action})"
                            ),
                        );
                        return true;
                    }
                }
            }
        }

        // 2. Last-resort global hardware media key (`VK_MEDIA_*`) when AM-Light's own SMTC publisher is off
        //    (routes cleanly through QQ Music / NetEase / KuGou global media key hooks even in tray!)
        if is_play_pause
            && play_state_matches_expected(action, before_state, classify_session_play_state(session))
        {
            return true;
        }
        let vk_opt = match action {
            "play" | "pause" | "toggle" => Some(VK_MEDIA_PLAY_PAUSE),
            "next" => Some(VK_MEDIA_NEXT_TRACK),
            "prev" => Some(VK_MEDIA_PREV_TRACK),
            _ => None,
        };
        if let Some(vk) = vk_opt {
            if send_global_media_vk(vk) {
                if is_play_pause {
                    let _ = wait_for_play_state_change(session, action, before_state, 120);
                } else {
                    std::thread::sleep(Duration::from_millis(60));
                }
                crate::logger::info(
                    "smtc",
                    &format!(
                        "External SMTC fallback SendInput(VK_MEDIA) dispatched for '{aumid_lower}' ({action})"
                    ),
                );
                return true;
            }
        }
        false
    }

    pub fn control_playback(action: &str, seek_sec: Option<f64>) -> Result<(), String> {
        control_playback_for(SmtcSessionFilter::AppleMusicOnly, action, seek_sec)
    }

    pub fn control_playback_for(
        filter: SmtcSessionFilter,
        action: &str,
        seek_sec: Option<f64>,
    ) -> Result<(), String> {
        if action == "seek" {
            if let Some(v) = seek_sec {
                if !v.is_finite() {
                    return Err(format!("无效的跳转进度值: {v}"));
                }
            }
        }
        let session = find_smtc_session(filter).ok_or_else(|| match filter {
            SmtcSessionFilter::AppleMusicOnly => {
                "未检测到正在播放的应用".to_string()
            }
            SmtcSessionFilter::AnyExternal => {
                "未检测到正在播放的应用".to_string()
            }
        })?;

        let aumid_lower = session
            .SourceAppUserModelId()
            .map(|h| h.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default();
        let before_state = classify_session_play_state(&session);
        let controls = read_session_controls(&session);

        match action {
            "toggle" | "play" | "pause" | "next" | "prev" => {
                let is_play_pause = matches!(action, "toggle" | "play" | "pause");
                let steps = plan_smtc_winrt_steps(action, before_state, controls);
                let mut last_err: Option<String> = None;
                let mut accepted_by_winrt = false;
                let mut verified_changed = false;

                for step in steps {
                    match execute_winrt_step(&session, step) {
                        Ok(true) => {
                            accepted_by_winrt = true;
                            if filter == SmtcSessionFilter::AnyExternal && is_play_pause {
                                if wait_for_play_state_change(&session, action, before_state, 180) {
                                    verified_changed = true;
                                    break;
                                }
                                // Some external players (e.g. QQ Music) return `Ok(true)` on `TryPause`/`TryPlay`
                                // while silently dropping it; continue to next WinRT step (e.g. `TryTogglePlayPause`).
                            } else {
                                verified_changed = true;
                                break;
                            }
                        }
                        Ok(false) => {}
                        Err(e) => {
                            last_err = Some(e);
                        }
                    }
                }

                if verified_changed {
                    return Ok(());
                }

                if filter == SmtcSessionFilter::AnyExternal {
                    if fallback_control_external_player(&session, &aumid_lower, action, before_state)
                    {
                        return Ok(());
                    }
                }

                if accepted_by_winrt {
                    return Ok(());
                }
                if let Some(err) = last_err {
                    return Err(err);
                }
                Err("播放器未响应，请确认其已开启系统媒体控制".to_string())
            }
            "seek" => {
                let secs = seek_sec.unwrap_or(0.0).max(0.0);
                let ticks = (secs * (TICKS_PER_SEC as f64)) as i64;
                if filter == SmtcSessionFilter::AnyExternal
                    && controls.is_some_and(|c| !c.is_position_enabled)
                {
                    return Err("此播放器不支持调整进度".to_string());
                }
                {
                    let mut tr = lock_tracker("control_playback::seek");
                    tr.cal_base_sec = secs;
                    tr.cal_anchor_inst = Some(Instant::now());
                    tr.has_cal = true;
                    tr.cal_trusted = false;
                    tr.paused_pos_sec = (!tr.was_playing).then_some(secs);
                    tr.resume_stale_tl_univ = None;
                    tr.synthetic_timeline_id = tr.synthetic_timeline_id.wrapping_add(1);
                }
                let op = session
                    .TryChangePlaybackPositionAsync(ticks)
                    .map_err(|e| format!("跳转进度失败: {e}"))?;
                let ok = await_winrt_op_timeout!(
                    op,
                    SMTC_CONTROL_TIMEOUT_MS,
                    "TryChangePlaybackPositionAsync"
                )
                .map_err(|e| format!("跳转进度失败: {e}"))?;
                if !ok && filter == SmtcSessionFilter::AnyExternal {
                    return Err("此播放器不支持调整进度".to_string());
                }
                Ok(())
            }
            other => Err(format!("未知播放控制指令: {other}")),
        }
    }

    unsafe extern "system" fn enum_minimize_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        if !unsafe { IsWindowVisible(hwnd) }.as_bool() || unsafe { IsIconic(hwnd) }.as_bool() {
            return BOOL(1);
        }

        let mut pid: u32 = 0;
        unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
        if pid == 0 {
            return BOOL(1);
        }

        let Ok(proc_handle) =
            (unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) })
        else {
            return BOOL(1);
        };

        let mut buf = [0u16; 512];
        let mut len = buf.len() as u32;
        let ok = unsafe {
            QueryFullProcessImageNameW(
                proc_handle,
                PROCESS_NAME_WIN32,
                PWSTR(buf.as_mut_ptr()),
                &mut len,
            )
        };
        let _ = unsafe { windows::Win32::Foundation::CloseHandle(proc_handle) };

        if ok.is_ok() && len > 0 {
            let exe_path = String::from_utf16_lossy(&buf[..len as usize]);
            let is_official_am = Path::new(&exe_path)
                .file_name()
                .and_then(|n| n.to_str())
                .map(|n| n.eq_ignore_ascii_case("AppleMusic.exe"))
                .unwrap_or(false);

            if is_official_am {
                let _ = unsafe { ShowWindow(hwnd, SW_MINIMIZE) };
                let count_ptr = lparam.0 as *mut u32;
                if !count_ptr.is_null() {
                    unsafe {
                        *count_ptr += 1;
                    }
                }
            }
        }

        BOOL(1)
    }

    pub fn minimize_official_am() -> Result<u32, String> {
        let mut count: u32 = 0;
        let ptr = (&mut count as *mut u32) as isize;
        unsafe { EnumWindows(Some(enum_minimize_proc), LPARAM(ptr)) }
            .map_err(|e| format!("枚举窗口失败: {e}"))?;
        Ok(count)
    }

    // ========================================================================
    // Windows SMTC Publisher (Provider) for Built-in Playback Backends
    // Publishes metadata, album art, sub-ms timeline & handles media keys/seek
    // via `ISystemMediaTransportControlsInterop::GetForWindow(hwnd)`.
    // ========================================================================

    struct SmtcPublisher {
        controls: SystemMediaTransportControls,
        btn_token: Option<i64>,
        pos_token: Option<i64>,
        shuffle_token: Option<i64>,
        repeat_token: Option<i64>,
        enabled: bool,
        last_modes: Option<(bool, RepeatMode)>,
        last_status: String,
        last_meta_key: String,
        last_track_key: String,
        last_thumb_key: String,
        pending_thumb_key: String,
        last_tl_pos: f64,
        last_tl_dur: f64,
        last_tl_at: Option<Instant>,
    }

    // Strictly thread-local on the STA UI thread that owns `hwnd` and `SystemMediaTransportControls`!
    // Never touch `SystemMediaTransportControls` or `DisplayUpdater` from Tokio MTA worker threads,
    // preventing cross-apartment WinRT crashes (`RPC_E_WRONG_THREAD` / AV) and lock deadlocks!
    thread_local! {
        static SMTC_PUBLISHER: RefCell<Option<SmtcPublisher>> = const { RefCell::new(None) };
    }
    static PUBLISHED_CMD_QUEUE: OnceLock<Mutex<VecDeque<SmtcPublishedCommand>>> = OnceLock::new();
    /// Background MTA thumbnail builder channel (bounded `sync_channel` so UI-thread
    /// `set_publisher_thumbnail_bytes` is 100% non-blocking and never runs `StoreAsync`/`FlushAsync`
    /// on the STA UI thread).
    static PUB_THUMB_TX: OnceLock<Mutex<Option<(u64, mpsc::SyncSender<(String, Vec<u8>)>)>>> =
        OnceLock::new();
    static PUB_THUMB_WORKER_GEN: AtomicU64 = AtomicU64::new(0);
    static READY_PUB_THUMB: OnceLock<Mutex<Option<(String, RandomAccessStreamReference)>>> =
        OnceLock::new();

    fn cmd_queue_mtx() -> &'static Mutex<VecDeque<SmtcPublishedCommand>> {
        PUBLISHED_CMD_QUEUE.get_or_init(|| Mutex::new(VecDeque::with_capacity(16)))
    }

    fn pub_thumb_tx_mtx() -> &'static Mutex<Option<(u64, mpsc::SyncSender<(String, Vec<u8>)>)>> {
        PUB_THUMB_TX.get_or_init(|| Mutex::new(None))
    }

    fn ready_pub_thumb_mtx() -> &'static Mutex<Option<(String, RandomAccessStreamReference)>> {
        READY_PUB_THUMB.get_or_init(|| Mutex::new(None))
    }

    struct PubThumbWorkerExitGuard {
        worker_gen: u64,
    }

    impl Drop for PubThumbWorkerExitGuard {
        fn drop(&mut self) {
            let mut slot = pub_thumb_tx_mtx()
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if slot.as_ref().is_some_and(|(g, _)| *g == self.worker_gen) {
                *slot = None;
            }
        }
    }

    fn build_thumbnail_stream_ref_mta(bytes: &[u8]) -> Option<RandomAccessStreamReference> {
        let stream = InMemoryRandomAccessStream::new().ok()?;
        let writer = DataWriter::CreateDataWriter(&stream).ok()?;
        if writer.WriteBytes(bytes).is_err() {
            let _ = writer.DetachStream();
            return None;
        }
        let store_ok = writer
            .StoreAsync()
            .ok()
            .and_then(|op| {
                await_winrt_op_timeout!(op, SMTC_METADATA_TIMEOUT_MS, "DataWriter::StoreAsync").ok()
            })
            .is_some();
        let flush_ok = if store_ok {
            writer
                .FlushAsync()
                .ok()
                .and_then(|op| {
                    await_winrt_op_timeout!(op, SMTC_METADATA_TIMEOUT_MS, "DataWriter::FlushAsync")
                        .ok()
                })
                .is_some()
        } else {
            false
        };
        // Detach before dropping `DataWriter` so `InMemoryRandomAccessStream` stays open for SMTC!
        let _ = writer.DetachStream();
        if !store_ok || !flush_ok || stream.Seek(0).is_err() {
            return None;
        }
        RandomAccessStreamReference::CreateFromStream(&stream).ok()
    }

    fn spawn_pub_thumb_worker() -> Option<(u64, mpsc::SyncSender<(String, Vec<u8>)>)> {
        let (tx, rx) = mpsc::sync_channel::<(String, Vec<u8>)>(4);
        let worker_gen = PUB_THUMB_WORKER_GEN.fetch_add(1, Ordering::AcqRel) + 1;
        let spawn_res = std::thread::Builder::new()
            .name("am-smtc-thumb".to_string())
            .stack_size(256 * 1024)
            .spawn(move || {
                let _exit_guard = PubThumbWorkerExitGuard { worker_gen };
                ensure_com();
                while let Ok(mut job) = rx.recv() {
                    // Coalesce rapid track switches so only the latest artwork is encoded.
                    while let Ok(newer) = rx.try_recv() {
                        job = newer;
                    }
                    let (track_key, bytes) = job;
                    if let Some(stream_ref) = build_thumbnail_stream_ref_mta(&bytes) {
                        let displaced = {
                            let mut slot = ready_pub_thumb_mtx().lock().unwrap_or_else(|p| {
                                report_smtc_poison_once("pub_thumb_worker::ready_store");
                                p.into_inner()
                            });
                            slot.replace((track_key, stream_ref))
                        };
                        drop(displaced);
                        crate::audio_viz::wake_registered_ui_window();
                    }
                }
            });
        match spawn_res {
            Ok(_) => Some((worker_gen, tx)),
            Err(e) => {
                crate::logger::warn("smtc", &format!("启动 SMTC 封面编码线程失败: {e}"));
                None
            }
        }
    }

    /// Non-blocking UI-thread enqueue onto the background MTA thumbnail builder.
    fn try_enqueue_pub_thumb_job(track_key: String, bytes: Vec<u8>) -> bool {
        let mut slot = match pub_thumb_tx_mtx().try_lock() {
            Ok(g) => g,
            Err(TryLockError::WouldBlock) => return false,
            Err(TryLockError::Poisoned(p)) => {
                report_smtc_poison_once("try_enqueue_pub_thumb_job");
                p.into_inner()
            }
        };
        if slot.is_none() {
            *slot = spawn_pub_thumb_worker();
        }
        let Some((cur_gen, tx)) = slot.as_ref().map(|(g, tx)| (*g, tx.clone())) else {
            return false;
        };
        match tx.try_send((track_key, bytes)) {
            Ok(()) => true,
            Err(mpsc::TrySendError::Full(_)) => false,
            Err(mpsc::TrySendError::Disconnected((tk, data))) => {
                if slot.as_ref().is_some_and(|(g, _)| *g == cur_gen) {
                    *slot = spawn_pub_thumb_worker();
                }
                if let Some((_, tx2)) = slot.as_ref() {
                    tx2.try_send((tk, data)).is_ok()
                } else {
                    false
                }
            }
        }
    }

    /// Applies any background-built `RandomAccessStreamReference` onto the STA UI `DisplayUpdater`
    /// without ever blocking (`try_lock` only).
    fn apply_ready_publisher_thumbnail_nonblocking(p: &mut SmtcPublisher) -> bool {
        let ready = match ready_pub_thumb_mtx().try_lock() {
            Ok(mut slot) => slot.take(),
            Err(TryLockError::WouldBlock) => return false,
            Err(TryLockError::Poisoned(pe)) => {
                report_smtc_poison_once("apply_ready_publisher_thumbnail");
                pe.into_inner().take()
            }
        };
        let Some((ready_key, stream_ref)) = ready else {
            return false;
        };
        let mut applied = false;
        if p.enabled && p.last_track_key == ready_key && p.last_thumb_key != ready_key {
            if let Ok(updater) = p.controls.DisplayUpdater() {
                let _ = updater.SetThumbnail(&stream_ref);
                let _ = updater.Update();
                p.last_thumb_key = ready_key;
                p.pending_thumb_key.clear();
                applied = true;
            }
        }
        drop(stream_ref);
        applied
    }

    fn repeat_mode_to_winrt(mode: RepeatMode) -> MediaPlaybackAutoRepeatMode {
        match mode {
            RepeatMode::Off => MediaPlaybackAutoRepeatMode::None,
            RepeatMode::One => MediaPlaybackAutoRepeatMode::Track,
            RepeatMode::All => MediaPlaybackAutoRepeatMode::List,
        }
    }

    pub(super) fn repeat_mode_from_winrt(mode: MediaPlaybackAutoRepeatMode) -> RepeatMode {
        match mode {
            MediaPlaybackAutoRepeatMode::Track => RepeatMode::One,
            MediaPlaybackAutoRepeatMode::List => RepeatMode::All,
            _ => RepeatMode::Off,
        }
    }

    pub fn enqueue_published_command(cmd: SmtcPublishedCommand) {
        {
            let mut q = cmd_queue_mtx().lock().unwrap_or_else(|poisoned| {
                report_smtc_poison_once("enqueue_published_command");
                poisoned.into_inner()
            });
            if q.len() >= 32 {
                q.pop_front();
            }
            q.push_back(cmd);
        }
        crate::audio_viz::wake_registered_ui_window();
    }

    pub fn drain_published_commands() -> Vec<SmtcPublishedCommand> {
        let mut q = match cmd_queue_mtx().try_lock() {
            Ok(g) => g,
            Err(TryLockError::WouldBlock) => return Vec::new(),
            Err(TryLockError::Poisoned(p)) => {
                report_smtc_poison_once("drain_published_commands");
                p.into_inner()
            }
        };
        q.drain(..).collect()
    }

    /// Initializes the WinRT SMTC provider bound to AM-Light's main `HWND`.
    /// Must be called on the STA UI thread immediately after window creation.
    pub fn init_publisher(hwnd_usize: usize) -> bool {
        if hwnd_usize == 0 {
            return false;
        }
        let already = SMTC_PUBLISHER.with(|cell| cell.borrow().is_some());
        if already {
            return true;
        }
        let interop = match windows::core::factory::<
            SystemMediaTransportControls,
            ISystemMediaTransportControlsInterop,
        >() {
            Ok(i) => i,
            Err(e) => {
                crate::logger::warn("smtc", &format!("ISystemMediaTransportControlsInterop factory failed: {e}"));
                return false;
            }
        };
        let hwnd = HWND(hwnd_usize as *mut std::ffi::c_void);
        let controls = match unsafe { interop.GetForWindow::<SystemMediaTransportControls>(hwnd) } {
            Ok(c) => c,
            Err(e) => {
                crate::logger::warn("smtc", &format!("GetForWindow failed: {e}"));
                return false;
            }
        };

        let _ = controls.SetIsPlayEnabled(true);
        let _ = controls.SetIsPauseEnabled(true);
        let _ = controls.SetIsStopEnabled(true);
        let _ = controls.SetIsNextEnabled(true);
        let _ = controls.SetIsPreviousEnabled(true);
        let _ = controls.SetIsFastForwardEnabled(false);
        let _ = controls.SetIsRewindEnabled(false);
        let _ = controls.SetIsEnabled(false);
        SMTC_PUB_ENABLED.store(false, Ordering::Release);

        let btn_token = controls
            .ButtonPressed(&TypedEventHandler::<
                SystemMediaTransportControls,
                SystemMediaTransportControlsButtonPressedEventArgs,
            >::new(|_sender, args| {
                if let Some(a) = args.as_ref() {
                    if let Ok(btn) = a.Button() {
                        let cmd = match btn {
                            SystemMediaTransportControlsButton::Play => {
                                Some(SmtcPublishedCommand::Play)
                            }
                            SystemMediaTransportControlsButton::Pause => {
                                Some(SmtcPublishedCommand::Pause)
                            }
                            SystemMediaTransportControlsButton::Stop => {
                                Some(SmtcPublishedCommand::Stop)
                            }
                            SystemMediaTransportControlsButton::Next => {
                                Some(SmtcPublishedCommand::Next)
                            }
                            SystemMediaTransportControlsButton::Previous => {
                                Some(SmtcPublishedCommand::Previous)
                            }
                            _ => None,
                        };
                        if let Some(c) = cmd {
                            enqueue_published_command(c);
                        }
                    }
                }
                Ok(())
            }))
            .ok();

        let pos_token = controls
            .PlaybackPositionChangeRequested(&TypedEventHandler::<
                SystemMediaTransportControls,
                PlaybackPositionChangeRequestedEventArgs,
            >::new(|_sender, args| {
                if let Some(a) = args.as_ref() {
                    if let Ok(ts) = a.RequestedPlaybackPosition() {
                        let secs = (ts.Duration.max(0) as f64) / (TICKS_PER_SEC as f64);
                        enqueue_published_command(SmtcPublishedCommand::SeekSec(secs));
                    }
                }
                Ok(())
            }))
            .ok();

        let shuffle_token = controls
            .ShuffleEnabledChangeRequested(&TypedEventHandler::<
                SystemMediaTransportControls,
                ShuffleEnabledChangeRequestedEventArgs,
            >::new(|_sender, args| {
                if let Some(on) = args.as_ref().and_then(|a| a.RequestedShuffleEnabled().ok()) {
                    enqueue_published_command(SmtcPublishedCommand::Shuffle(on));
                }
                Ok(())
            }))
            .ok();

        let repeat_token = controls
            .AutoRepeatModeChangeRequested(&TypedEventHandler::<
                SystemMediaTransportControls,
                AutoRepeatModeChangeRequestedEventArgs,
            >::new(|_sender, args| {
                if let Some(mode) = args.as_ref().and_then(|a| a.RequestedAutoRepeatMode().ok()) {
                    enqueue_published_command(SmtcPublishedCommand::Repeat(
                        repeat_mode_from_winrt(mode),
                    ));
                }
                Ok(())
            }))
            .ok();

        SMTC_PUBLISHER.with(|cell| {
            if let Ok(mut guard) = cell.try_borrow_mut() {
                *guard = Some(SmtcPublisher {
                    controls,
                    btn_token,
                    pos_token,
                    shuffle_token,
                    repeat_token,
                    enabled: false,
                    last_modes: None,
                    last_status: String::new(),
                    last_meta_key: String::new(),
                    last_track_key: String::new(),
                    last_thumb_key: String::new(),
                    pending_thumb_key: String::new(),
                    last_tl_pos: 0.0,
                    last_tl_dur: 0.0,
                    last_tl_at: None,
                });
            }
        });
        crate::logger::info("smtc", "Windows SMTC publisher initialized on UI STA thread");
        true
    }

    /// Publishes built-in playback status, music metadata, and sub-millisecond timeline to Windows SMTC.
    /// Must run on the STA UI thread. Returns `true` when the thumbnail for `payload.track_key` still needs upload.
    pub fn sync_publisher_state(payload: &SmtcPublishPayload, force_timeline: bool) -> bool {
        SMTC_PUBLISHER.with(|cell| {
            let Ok(mut guard) = cell.try_borrow_mut() else {
                return false;
            };
            let Some(p) = guard.as_mut() else {
                return false;
            };

            let just_enabled = !p.enabled;
            if just_enabled {
                let _ = p.controls.SetIsEnabled(true);
                p.enabled = true;
                SMTC_PUB_ENABLED.store(true, Ordering::Release);
            }

            let status_changed = just_enabled || p.last_status != payload.status;
            if status_changed {
                let pb = match payload.status.as_str() {
                    "Playing" => MediaPlaybackStatus::Playing,
                    "Paused" => MediaPlaybackStatus::Paused,
                    "Stopped" => MediaPlaybackStatus::Stopped,
                    _ => MediaPlaybackStatus::Closed,
                };
                let _ = p.controls.SetPlaybackStatus(pb);
                p.last_status = payload.status.clone();
            }

            let modes = (payload.shuffle, payload.repeat);
            if p.last_modes != Some(modes) {
                let _ = p.controls.SetShuffleEnabled(payload.shuffle);
                let _ = p.controls.SetAutoRepeatMode(repeat_mode_to_winrt(payload.repeat));
                p.last_modes = Some(modes);
            }

            let meta_key = format!("{}\x1f{}\x1f{}", payload.title, payload.artist, payload.album);
            let track_changed =
                just_enabled || p.last_meta_key != meta_key || p.last_track_key != payload.track_key;
            if track_changed {
                if let Ok(updater) = p.controls.DisplayUpdater() {
                    let _ = updater.ClearAll();
                    let _ = updater.SetType(MediaPlaybackType::Music);
                    if let Ok(mp) = updater.MusicProperties() {
                        let _ = mp.SetTitle(&HSTRING::from(&payload.title));
                        let _ = mp.SetArtist(&HSTRING::from(&payload.artist));
                        let _ = mp.SetAlbumTitle(&HSTRING::from(&payload.album));
                    }
                    let _ = updater.Update();
                }
                p.last_meta_key = meta_key;
                p.last_thumb_key.clear();
                p.pending_thumb_key.clear();
            }
            p.last_track_key = payload.track_key.clone();
            let _ = apply_ready_publisher_thumbnail_nonblocking(p);

            let dur_s = payload.duration_sec.max(0.0);
            let pos_s = if dur_s > 0.0 {
                payload.position_sec.clamp(0.0, dur_s)
            } else {
                payload.position_sec.max(0.0)
            };
            let is_playing = payload.status == "Playing";
            let elapsed_sec = p
                .last_tl_at
                .map(|t| t.elapsed().as_secs_f64())
                .unwrap_or(999.0);

            if compute_timeline_should_update(
                force_timeline || just_enabled,
                track_changed,
                status_changed,
                is_playing,
                pos_s,
                dur_s,
                p.last_tl_pos,
                p.last_tl_dur,
                elapsed_sec,
            ) {
                if let Ok(tl) = SystemMediaTransportControlsTimelineProperties::new() {
                    let zero = TimeSpan { Duration: 0 };
                    let end_ts = TimeSpan {
                        Duration: (dur_s * (TICKS_PER_SEC as f64)).round() as i64,
                    };
                    let pos_ts = TimeSpan {
                        Duration: (pos_s * (TICKS_PER_SEC as f64)).round() as i64,
                    };
                    let _ = tl.SetStartTime(zero);
                    let _ = tl.SetMinSeekTime(zero);
                    let _ = tl.SetEndTime(end_ts);
                    let _ = tl.SetMaxSeekTime(end_ts);
                    let _ = tl.SetPosition(pos_ts);
                    let _ = p.controls.UpdateTimelineProperties(&tl);
                    p.last_tl_pos = pos_s;
                    p.last_tl_dur = dur_s;
                    p.last_tl_at = Some(Instant::now());
                }
            }

            p.last_thumb_key != payload.track_key && p.pending_thumb_key != payload.track_key
        })
    }

    /// Uploads album artwork bytes into Windows SMTC without ever blocking the STA UI thread:
    /// offloads WinRT `InMemoryRandomAccessStream` + `DataWriter::{StoreAsync,FlushAsync}` onto a
    /// dedicated background MTA worker via a bounded non-blocking `try_send` channel, then applies
    /// the ready agile `RandomAccessStreamReference` on the STA UI thread.
    pub fn set_publisher_thumbnail_bytes(track_key: &str, bytes: &[u8]) -> bool {
        if bytes.len() < 16 || bytes.len() > 8 * 1024 * 1024 {
            return false;
        }
        let should_enqueue = SMTC_PUBLISHER.with(|cell| {
            let Ok(mut guard) = cell.try_borrow_mut() else {
                return false;
            };
            let Some(p) = guard.as_mut() else {
                return false;
            };
            let _ = apply_ready_publisher_thumbnail_nonblocking(p);
            if !p.enabled || p.last_track_key != track_key || p.last_thumb_key == track_key {
                return false;
            }
            p.pending_thumb_key != track_key
        });
        if !should_enqueue {
            return false;
        }
        let queued = try_enqueue_pub_thumb_job(track_key.to_string(), bytes.to_vec());
        if queued {
            SMTC_PUBLISHER.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(p) = guard.as_mut() {
                        if p.enabled && p.last_track_key == track_key {
                            p.pending_thumb_key = track_key.to_string();
                        }
                    }
                }
            });
        }
        queued
    }

    /// Disables AM-Light's SMTC provider and clears the Windows media card (e.g. ExternalSmtc or toggle OFF).
    pub fn disable_publisher() {
        SMTC_PUB_ENABLED.store(false, Ordering::Release);
        let stale_thumb = match ready_pub_thumb_mtx().try_lock() {
            Ok(mut slot) => slot.take(),
            Err(TryLockError::WouldBlock) => None,
            Err(TryLockError::Poisoned(p)) => {
                report_smtc_poison_once("disable_publisher::ready_thumb");
                p.into_inner().take()
            }
        };
        drop(stale_thumb);
        SMTC_PUBLISHER.with(|cell| {
            if let Ok(mut guard) = cell.try_borrow_mut() {
                if let Some(p) = guard.as_mut() {
                    if p.enabled {
                        let _ = p.controls.SetPlaybackStatus(MediaPlaybackStatus::Closed);
                        if let Ok(updater) = p.controls.DisplayUpdater() {
                            let _ = updater.ClearAll();
                            let _ = updater.Update();
                        }
                        let _ = p.controls.SetIsEnabled(false);
                    }
                    p.enabled = false;
                    p.last_modes = None;
                    p.last_status.clear();
                    p.last_meta_key.clear();
                    p.last_track_key.clear();
                    p.last_thumb_key.clear();
                    p.pending_thumb_key.clear();
                    p.last_tl_at = None;
                }
            }
        });
        if let Ok(mut q) = cmd_queue_mtx().try_lock() {
            q.clear();
        }
    }

    /// Tears down the SMTC provider and unregisters WinRT event handlers cleanly on app exit.
    pub fn shutdown_publisher() {
        disable_publisher();
        let taken = SMTC_PUBLISHER.with(|cell| cell.try_borrow_mut().ok().and_then(|mut g| g.take()));
        if let Some(p) = taken {
            if let Some(tok) = p.btn_token {
                let _ = p.controls.RemoveButtonPressed(tok);
            }
            if let Some(tok) = p.pos_token {
                let _ = p.controls.RemovePlaybackPositionChangeRequested(tok);
            }
            if let Some(tok) = p.shuffle_token {
                let _ = p.controls.RemoveShuffleEnabledChangeRequested(tok);
            }
            if let Some(tok) = p.repeat_token {
                let _ = p.controls.RemoveAutoRepeatModeChangeRequested(tok);
            }
        }
        if let Ok(mut tx_slot) = pub_thumb_tx_mtx().try_lock() {
            *tx_slot = None;
        }
    }
}

#[cfg(not(target_os = "windows"))]
mod win {
    use super::*;

    pub fn get_smtc_state() -> SmtcState {
        get_smtc_state_for(SmtcSessionFilter::AppleMusicOnly)
    }

    pub fn get_smtc_state_for(_filter: SmtcSessionFilter) -> SmtcState {
        SmtcState {
            status: "Stopped".to_string(),
            sampled_at: Some(Instant::now()),
            ..SmtcState::default()
        }
    }

    pub fn control_playback(_action: &str, _seek_sec: Option<f64>) -> Result<(), String> {
        Err("仅支持 Windows 平台".to_string())
    }

    pub fn control_playback_for(
        _filter: SmtcSessionFilter,
        _action: &str,
        _seek_sec: Option<f64>,
    ) -> Result<(), String> {
        Err("仅支持 Windows 平台".to_string())
    }

    pub fn reset_consumer_session() {}

    pub fn minimize_official_am() -> Result<u32, String> {
        Ok(0)
    }

    pub fn enqueue_published_command(_cmd: SmtcPublishedCommand) {}
    pub fn drain_published_commands() -> Vec<SmtcPublishedCommand> {
        Vec::new()
    }
    pub fn init_publisher(_hwnd_usize: usize) -> bool {
        false
    }
    pub fn sync_publisher_state(_payload: &SmtcPublishPayload, _force_timeline: bool) -> bool {
        false
    }
    pub fn set_publisher_thumbnail_bytes(_track_key: &str, _bytes: &[u8]) -> bool {
        false
    }
    pub fn disable_publisher() {
        SMTC_PUB_ENABLED.store(false, Ordering::Release);
    }
    pub fn shutdown_publisher() {
        SMTC_PUB_ENABLED.store(false, Ordering::Release);
    }
}

pub use win::{
    control_playback, control_playback_for, disable_publisher, drain_published_commands,
    enqueue_published_command, get_smtc_state, get_smtc_state_for, init_publisher,
    minimize_official_am, reset_consumer_session, set_publisher_thumbnail_bytes,
    shutdown_publisher, sync_publisher_state,
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn smtc_pause_latch_preserves_paused_pos_without_cal_trusted_and_accepts_external_seek() {
        let mut paused_pos_sec: Option<f64> = None;
        let mut has_cal = true;
        let mut cal_trusted = true;
        let mut cal_anchor_inst = Some(Instant::now() - Duration::from_millis(620));
        let cal_base_sec = 42.15;
        let mut synth_id: i64 = 1_000_000;

        // 1. Playing -> Paused latches calibrated position (~42.77s) and clears cal_trusted
        let frozen = latch_smtc_pause_position(
            has_cal,
            cal_base_sec,
            cal_anchor_inst,
            42.0,
            &mut paused_pos_sec,
            &mut cal_trusted,
            &mut synth_id,
        );
        assert!(!cal_trusted, "pause intentionally clears cal_trusted");
        assert!(frozen >= 42.70 && frozen <= 43.20, "frozen={frozen}");
        assert_eq!(paused_pos_sec, Some(frozen));
        assert_eq!(synth_id, 1_000_001);

        // 2. Subsequent paused read with cal_trusted == false and floor-truncated raw 42.0s
        //    MUST preserve frozen paused_pos_sec instead of snapping backward to 42.0s!
        let (pos1, id1, jumped1) = resolve_paused_smtc_position(
            &mut paused_pos_sec,
            &mut has_cal,
            &mut cal_trusted,
            &mut cal_anchor_inst,
            &mut synth_id,
            42.0,
        )
        .expect("paused latch must remain active");
        assert!((pos1 - frozen).abs() < 1e-9);
        assert_eq!(id1, 1_000_001);
        assert!(!jumped1);

        // 3. Delayed paused timeline tick within <= 2.2s (e.g. 41.0s) still holds frozen position
        let (pos2, id2, jumped2) = resolve_paused_smtc_position(
            &mut paused_pos_sec,
            &mut has_cal,
            &mut cal_trusted,
            &mut cal_anchor_inst,
            &mut synth_id,
            41.0,
        )
        .expect("paused latch must survive <= 2.2s tick lag");
        assert!((pos2 - frozen).abs() < 1e-9);
        assert_eq!(id2, 1_000_001);
        assert!(!jumped2);

        // 4. Genuine external seek (> 2.2s jump to 90.0s) updates paused_pos_sec and bumps synth_id
        let (pos3, id3, jumped3) = resolve_paused_smtc_position(
            &mut paused_pos_sec,
            &mut has_cal,
            &mut cal_trusted,
            &mut cal_anchor_inst,
            &mut synth_id,
            90.0,
        )
        .expect("external seek updates paused latch");
        assert!((pos3 - 90.0).abs() < 1e-9);
        assert_eq!(paused_pos_sec, Some(90.0));
        assert_eq!(id3, 1_000_002);
        assert!(jumped3);
        assert!(!has_cal);
        assert!(cal_anchor_inst.is_none());
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn bounded_winrt_waiter_completes_and_times_out_with_cancel() {
        use std::future::Future;
        use std::pin::Pin;
        use std::sync::{
            atomic::{AtomicBool, Ordering},
            Arc, Mutex,
        };
        use std::task::{Context, Poll, Waker};

        struct ReadyFut(Option<windows::core::Result<u32>>);
        impl Future for ReadyFut {
            type Output = windows::core::Result<u32>;
            fn poll(mut self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<Self::Output> {
                Poll::Ready(self.0.take().expect("polled once"))
            }
        }

        // 1. Immediate completion never cancels and returns immediately.
        let canceled1 = Arc::new(AtomicBool::new(false));
        let c1 = Arc::clone(&canceled1);
        let t0 = Instant::now();
        let r1 = win::await_future_with_win32_event(
            ReadyFut(Some(Ok(42))),
            Duration::from_millis(200),
            "test_ready",
            move || c1.store(true, Ordering::Release),
        )
        .expect("ready future must succeed");
        assert_eq!(r1, 42);
        assert!(!canceled1.load(Ordering::Acquire));
        assert!(t0.elapsed() < Duration::from_millis(150));

        // 2. Async completion from a background thread wakes via Win32 event.
        struct DelayedFut {
            state: Arc<Mutex<(Option<windows::core::Result<u32>>, Option<Waker>)>>,
        }
        impl Future for DelayedFut {
            type Output = windows::core::Result<u32>;
            fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
                let mut g = self.state.lock().unwrap();
                if let Some(res) = g.0.take() {
                    return Poll::Ready(res);
                }
                g.1 = Some(cx.waker().clone());
                Poll::Pending
            }
        }

        let shared_ok = Arc::new(Mutex::new((None, None::<Waker>)));
        let shared_ok_bg = Arc::clone(&shared_ok);
        let jh_ok = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(25));
            let waker = {
                let mut g = shared_ok_bg.lock().unwrap();
                g.0 = Some(Ok(99));
                g.1.take()
            };
            if let Some(w) = waker {
                w.wake();
            }
        });
        let canceled2 = Arc::new(AtomicBool::new(false));
        let c2 = Arc::clone(&canceled2);
        let r2 = win::await_future_with_win32_event(
            DelayedFut { state: shared_ok },
            Duration::from_millis(500),
            "test_delayed_ok",
            move || c2.store(true, Ordering::Release),
        )
        .expect("delayed future must complete before timeout");
        let _ = jh_ok.join();
        assert_eq!(r2, 99);
        assert!(!canceled2.load(Ordering::Acquire));

        // 3. Stalled future times out within budget, invokes Cancel callback, and safely survives
        //    a late completion wake AFTER timeout (verifying ref-counted Win32 Event lifetime).
        let stalled_state = Arc::new(Mutex::new((None::<windows::core::Result<u32>>, None::<Waker>)));
        let stalled_bg = Arc::clone(&stalled_state);
        let canceled3 = Arc::new(AtomicBool::new(false));
        let c3 = Arc::clone(&canceled3);
        let t_timeout = Instant::now();
        let r3 = win::await_future_with_win32_event(
            DelayedFut {
                state: stalled_state,
            },
            Duration::from_millis(60),
            "test_timeout_cancel",
            move || c3.store(true, Ordering::Release),
        );
        let elapsed = t_timeout.elapsed();
        assert!(r3.is_err(), "stalled future must return timeout Err");
        assert!(
            canceled3.load(Ordering::Acquire),
            "timeout must invoke cancellation callback"
        );
        assert!(
            elapsed >= Duration::from_millis(45) && elapsed < Duration::from_millis(1000),
            "timeout elapsed unexpectedly: {elapsed:?}"
        );
        // Simulate a late WinRT callback firing AFTER timeout & waiter return.
        let late_waker = stalled_bg.lock().unwrap().1.take();
        if let Some(w) = late_waker {
            w.wake();
        }
    }

    #[test]
    fn smtc_control_rejects_non_finite_seek_and_publisher_guards_nonblocking() {
        assert!(control_playback("seek", Some(f64::NAN)).is_err());
        assert!(control_playback("seek", Some(f64::INFINITY)).is_err());
        assert!(control_playback("seek", Some(f64::NEG_INFINITY)).is_err());

        // Publisher thumbnail upload rejects invalid sizes and returns non-blocking when disabled.
        disable_publisher();
        assert!(!set_publisher_thumbnail_bytes("trk-1", &[0u8; 4]));
        assert!(!set_publisher_thumbnail_bytes("trk-1", &[1u8; 64]));

        // Command queue round-trip works and never blocks UI drain.
        let _ = drain_published_commands();
        enqueue_published_command(SmtcPublishedCommand::Next);
        let drained = drain_published_commands();
        assert!(drained.contains(&SmtcPublishedCommand::Next));
    }

    #[test]
    fn smtc_resume_after_30s_pause_with_stale_timeline_never_jumps_and_recalibrates_on_fresh_update() {
        const TICKS: i64 = 10_000_000;
        let pre_pause_univ: i64 = 133_800_000_000_000_000;
        let pause_dur_ticks: i64 = 30 * TICKS;

        let mut has_cal = true;
        let mut cal_trusted = true;
        let mut cal_base_sec = 42.15;
        let mut cal_anchor_inst = Some(Instant::now() - Duration::from_millis(350));
        let mut paused_pos_sec: Option<f64> = None;
        let mut resume_stale_tl_univ: Option<i64> = None;
        let mut synth_id: i64 = 1_000_000;

        // 1. Pause at ~42.5s (with pre-pause timeline timestamp `pre_pause_univ` at raw 42s).
        let frozen = latch_smtc_pause_position(
            has_cal,
            cal_base_sec,
            cal_anchor_inst,
            42.0,
            &mut paused_pos_sec,
            &mut cal_trusted,
            &mut synth_id,
        );
        assert!((frozen - 42.5).abs() < 0.35, "frozen={frozen}");
        assert!(!cal_trusted);

        // 2. Resume after a 30-second pause while Windows SMTC still holds stale `pre_pause_univ`.
        let t_resume = Instant::now();
        resume_smtc_from_pause(
            &mut paused_pos_sec,
            &mut has_cal,
            &mut cal_trusted,
            &mut cal_base_sec,
            &mut cal_anchor_inst,
            &mut resume_stale_tl_univ,
            &mut synth_id,
            Some(42.0),
            pre_pause_univ,
            t_resume,
        );
        assert!(has_cal);
        assert!(cal_trusted, "resume must keep cal_trusted=true while tl_univ is stale");
        assert_eq!(resume_stale_tl_univ, Some(pre_pause_univ));

        // 3. Poll 200ms after resume with stale `tl_univ == pre_pause_univ` (30.2s old!).
        //    MUST anchor at `frozen + 0.2s` (~42.7s), NEVER jumping +30s to ~72.2s!
        let t_poll_stale = t_resume + Duration::from_millis(200);
        let now_univ_stale = pre_pause_univ + pause_dur_ticks + 2_000_000;
        let (pos1, univ1, cal1) = resolve_playing_smtc_position(
            &mut has_cal,
            &mut cal_trusted,
            &mut cal_base_sec,
            &mut cal_anchor_inst,
            &mut paused_pos_sec,
            &mut resume_stale_tl_univ,
            &mut synth_id,
            true,
            42 * TICKS,
            42 * TICKS,
            pre_pause_univ,
            t_poll_stale,
            now_univ_stale,
        );
        assert!(
            (pos1 - (frozen + 0.2)).abs() < 0.02,
            "stale post-pause poll must stay at frozen+0.2s (~{:.2}s), got {pos1:.2}s",
            frozen + 0.2
        );
        assert_eq!(univ1, synth_id);
        assert!(cal1);
        assert_eq!(resume_stale_tl_univ, Some(pre_pause_univ));

        // 4. Even if calibration were absent (`has_cal = false`), stale `resume_stale_tl_univ`
        //    MUST STILL block `out_pos += (now_univ - tl_univ)` extrapolation!
        let mut no_cal = false;
        let mut no_trust = false;
        let mut no_base = 0.0;
        let mut no_anchor = None;
        let mut no_paused = None;
        let mut stale_guard = Some(pre_pause_univ);
        let mut synth2 = 2_000_000;
        let (pos_fallback, _, _) = resolve_playing_smtc_position(
            &mut no_cal,
            &mut no_trust,
            &mut no_base,
            &mut no_anchor,
            &mut no_paused,
            &mut stale_guard,
            &mut synth2,
            true,
            42 * TICKS,
            42 * TICKS,
            pre_pause_univ,
            t_poll_stale,
            now_univ_stale,
        );
        assert!(
            (pos_fallback - 42.0).abs() < 1e-6,
            "stale tl_univ must NEVER add 30s pause elapsed even without cal_trusted, got {pos_fallback:.2}s"
        );

        // 5. Once a genuinely FRESH TimelineProperties arrives (`fresh_univ != pre_pause_univ`),
        //    `resume_stale_tl_univ` clears and playback recalibrates cleanly.
        let fresh_univ = pre_pause_univ + pause_dur_ticks + 6_000_000; // +30.6s
        let t_poll_fresh = t_resume + Duration::from_millis(700);
        let now_univ_fresh = fresh_univ + 1_000_000; // 0.1s after fresh_univ
        let fresh_raw_ticks = 43 * TICKS + 3_500_000; // 43.35s sub-second timeline
        let (pos2, univ2, cal2) = resolve_playing_smtc_position(
            &mut has_cal,
            &mut cal_trusted,
            &mut cal_base_sec,
            &mut cal_anchor_inst,
            &mut paused_pos_sec,
            &mut resume_stale_tl_univ,
            &mut synth_id,
            true,
            42 * TICKS,
            fresh_raw_ticks,
            fresh_univ,
            t_poll_fresh,
            now_univ_fresh,
        );
        assert!(resume_stale_tl_univ.is_none(), "fresh tl_univ must clear stale guard");
        assert!(
            (pos2 - 43.45).abs() < 0.02,
            "fresh sub-second timeline must recalibrate cleanly to ~43.45s, got {pos2:.2}s"
        );
        assert_eq!(univ2, fresh_univ);
        assert!(cal2);
    }

    #[test]
    fn missing_cover_is_retried_fast_only_right_after_a_song_change() {
        let mut cache = SmtcThumbCacheState::default();
        assert_eq!(cache.media_refresh_interval_ms(0), 2_000);
        // A player that never publishes a cover.
        assert_eq!(cache.commit_read_thumbnail("a", "A", "X", "", None, 10_000), None);
        assert_eq!(cache.media_refresh_interval_ms(10_300), 250);
        assert_eq!(cache.media_refresh_interval_ms(17_999), 250);
        assert_eq!(cache.commit_read_thumbnail("a", "A", "X", "", None, 18_000), None);
        assert_eq!(cache.media_refresh_interval_ms(18_000), 2_000);
        // The next song gets its own fast window, which ends as soon as the cover arrives.
        assert_eq!(cache.commit_read_thumbnail("b", "B", "X", "", None, 60_000), None);
        assert_eq!(cache.media_refresh_interval_ms(60_250), 250);
        let got = cache.commit_read_thumbnail("b", "B", "X", "", Some("cover".into()), 60_500);
        assert_eq!(got.as_deref(), Some("cover"));
        assert_eq!(cache.media_refresh_interval_ms(60_500), 2_000);
    }

    #[test]
    fn external_smtc_session_ranking_picks_playing_non_self_and_respects_filter() {
        assert!(is_self_aumid("am-light.exe"));
        assert!(is_self_aumid("amlight"));
        assert!(is_self_aumid("am_light_custom"));
        assert!(!is_self_aumid("spotify.exe"));

        // Scenario 1: AM-Light self Playing (current), paused Chrome at index 0, Playing Spotify at index 2.
        let cands = vec![
            SmtcSessionCandidate {
                idx: 0,
                app_id_lower: "chrome.exe",
                play_state: SmtcSessionPlayState::Paused,
                is_current: false,
                is_bound: true,
            },
            SmtcSessionCandidate {
                idx: 1,
                app_id_lower: "am-light.exe",
                play_state: SmtcSessionPlayState::Playing,
                is_current: true,
                is_bound: false,
            },
            SmtcSessionCandidate {
                idx: 2,
                app_id_lower: "spotify.exe",
                play_state: SmtcSessionPlayState::Playing,
                is_current: false,
                is_bound: false,
            },
        ];
        assert_eq!(
            select_best_smtc_session_index(&cands, SmtcSessionFilter::AnyExternal),
            Some(2),
            "AnyExternal must ignore self and pick actively Playing Spotify over paused Chrome"
        );
        assert_eq!(
            select_best_smtc_session_index(&cands, SmtcSessionFilter::AppleMusicOnly),
            None,
            "AppleMusicOnly must ignore Chrome and Spotify"
        );

        // Scenario 2: Multiple paused external players — keep already-bound session to avoid ping-pong.
        let paused_cands = vec![
            SmtcSessionCandidate {
                idx: 0,
                app_id_lower: "cloudmusic.exe",
                play_state: SmtcSessionPlayState::Paused,
                is_current: false,
                is_bound: false,
            },
            SmtcSessionCandidate {
                idx: 1,
                app_id_lower: "qqmusic.exe",
                play_state: SmtcSessionPlayState::Paused,
                is_current: false,
                is_bound: true,
            },
        ];
        assert_eq!(
            select_best_smtc_session_index(&paused_cands, SmtcSessionFilter::AnyExternal),
            Some(1),
            "AnyExternal must stay on already-bound paused player when none is current or playing"
        );

        // Scenario 3: Paused Apple Music vs Playing foobar2000 — AnyExternal picks foobar2000, AppleMusicOnly picks Apple Music.
        let mixed = vec![
            SmtcSessionCandidate {
                idx: 0,
                app_id_lower: "appleinc.applemusicwin_nzyj5cx40ttqa!app",
                play_state: SmtcSessionPlayState::Paused,
                is_current: true,
                is_bound: false,
            },
            SmtcSessionCandidate {
                idx: 1,
                app_id_lower: "foobar2000.exe",
                play_state: SmtcSessionPlayState::Playing,
                is_current: false,
                is_bound: false,
            },
        ];
        assert_eq!(
            select_best_smtc_session_index(&mixed, SmtcSessionFilter::AnyExternal),
            Some(1)
        );
        assert_eq!(
            select_best_smtc_session_index(&mixed, SmtcSessionFilter::AppleMusicOnly),
            Some(0)
        );
    }

    #[test]
    fn test_plan_smtc_winrt_steps_and_aumid_exe_extraction() {
        // 1. Toggle-only external player (e.g. QQ Music / Electron exposing IsPlaybackToggleEnabled only)
        let toggle_only = SmtcControlsSnapshot {
            is_play_enabled: false,
            is_pause_enabled: false,
            is_toggle_enabled: true,
            is_next_enabled: true,
            is_prev_enabled: true,
            is_position_enabled: false,
        };
        let steps_pause =
            plan_smtc_winrt_steps("pause", SmtcSessionPlayState::Playing, Some(toggle_only));
        assert_eq!(
            steps_pause.first().copied(),
            Some(SmtcWinRtStep::TogglePlayPause),
            "toggle-only Playing session must try TogglePlayPause first on pause"
        );
        let steps_play =
            plan_smtc_winrt_steps("play", SmtcSessionPlayState::Paused, Some(toggle_only));
        assert_eq!(
            steps_play.first().copied(),
            Some(SmtcWinRtStep::TogglePlayPause),
            "toggle-only Paused session must try TogglePlayPause first on play"
        );
        // When already Paused, "pause" must NOT blindly toggle it back to Playing!
        let steps_already_paused =
            plan_smtc_winrt_steps("pause", SmtcSessionPlayState::Paused, Some(toggle_only));
        assert!(
            !steps_already_paused.contains(&SmtcWinRtStep::TogglePlayPause),
            "already-paused session must not emit TogglePlayPause for pause"
        );

        // 2. Explicit Play/Pause controls (toggle disabled)
        let explicit_only = SmtcControlsSnapshot {
            is_play_enabled: true,
            is_pause_enabled: true,
            is_toggle_enabled: false,
            is_next_enabled: false,
            is_prev_enabled: true,
            is_position_enabled: true,
        };
        assert_eq!(
            plan_smtc_winrt_steps("pause", SmtcSessionPlayState::Playing, Some(explicit_only))
                .first()
                .copied(),
            Some(SmtcWinRtStep::Pause)
        );
        assert_eq!(
            plan_smtc_winrt_steps("next", SmtcSessionPlayState::Playing, Some(explicit_only)),
            vec![SmtcWinRtStep::Next]
        );
        assert_eq!(
            plan_smtc_winrt_steps("prev", SmtcSessionPlayState::Playing, Some(explicit_only)),
            vec![SmtcWinRtStep::Previous]
        );

        // 3. AUMID -> executable filename extraction (QQMusic, NetEase, Spotify, self rejection)
        assert_eq!(
            extract_exe_hint_from_aumid("QQMusic.exe").as_deref(),
            Some("qqmusic.exe")
        );
        assert_eq!(
            extract_exe_hint_from_aumid("C:\\Program Files (x86)\\Tencent\\QQMusic\\QQMusic.exe")
                .as_deref(),
            Some("qqmusic.exe")
        );
        assert_eq!(
            extract_exe_hint_from_aumid("Tencent.QQMusic_12345!App").as_deref(),
            Some("qqmusic.exe")
        );
        assert_eq!(
            extract_exe_hint_from_aumid("cloudmusic.exe").as_deref(),
            Some("cloudmusic.exe")
        );
        assert_eq!(
            extract_exe_hint_from_aumid("AM-Light.exe"),
            None,
            "self AUMID must never be targeted by external SMTC fallback"
        );
    }
}
