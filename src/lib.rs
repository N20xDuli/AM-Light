#[cfg(feature = "full-app")]
pub mod am_agent;
#[cfg(feature = "full-app")]
pub mod am_api;
#[cfg(feature = "full-app")]
pub mod am_exclusive;
#[cfg(feature = "full-app")]
pub mod am_import;
#[cfg(feature = "full-app")]
pub mod amp_compat;
#[cfg(feature = "full-app")]
pub mod audio_tags;
pub mod audio_viz;
pub mod bpm_detector;
pub mod chorus_detector;
#[cfg(feature = "full-app")]
pub mod backends;
#[cfg(feature = "full-app")]
pub mod bilibili_api;
#[cfg(feature = "full-app")]
pub mod bili_danmaku;
#[cfg(feature = "full-app")]
pub mod bili_sponsorblock;
#[cfg(all(feature = "full-app", target_os = "windows"))]
pub mod bili_video;
#[cfg(feature = "full-app")]
pub mod dolby_binaural;
#[cfg(feature = "full-app")]
pub mod bplist;
#[cfg(feature = "full-app")]
pub mod comments;
#[cfg(feature = "full-app")]
pub mod custom_bg;
#[cfg(feature = "full-app")]
pub mod custom_sources;
#[cfg(feature = "full-app")]
pub mod downloads;
#[cfg(feature = "full-app")]
mod recycle_bin;
#[cfg(feature = "full-app")]
pub mod window_placement;
#[cfg(feature = "full-app")]
pub mod drm_fix;
#[cfg(feature = "full-app")]
mod furigana;
#[cfg(feature = "full-app")]
mod ruby_text;
#[cfg(feature = "full-app")]
mod lyrics_rows;
#[cfg(feature = "full-app")]
pub mod http_client;
pub mod i18n;
mod i18n_extra;
#[cfg(test)]
mod i18n_literal_audit;
#[cfg(feature = "full-app")]
pub mod kugou_api;
#[cfg(feature = "full-app")]
pub mod leno_downloader;
#[cfg(feature = "full-app")]
pub mod listen_together;
#[cfg(feature = "full-app")]
pub mod local_media;
pub mod logger;
#[cfg(feature = "full-app")]
pub mod lyrics;
#[cfg(feature = "full-app")]
pub mod lyrics_blossom;
#[cfg(target_os = "windows")]
pub(crate) mod lyrics_backdrop_gpu;
#[cfg(feature = "full-app")]
pub mod motion_art;
#[cfg(feature = "full-app")]
pub mod netease_api;
#[cfg(feature = "full-app")]
pub mod ogg_decoder;
#[cfg(feature = "full-app")]
pub mod wav_decoder;
pub mod pace;
pub mod paths;
pub mod perf_monitor;
pub mod perf_window;
#[cfg(feature = "full-app")]
pub mod perf_policy;
#[cfg(feature = "full-app")]
pub mod playlist_export;
pub mod plugins;
#[cfg(feature = "full-app")]
pub mod podcasts_api;
pub mod blossom_menu_morph;
pub mod popover_morph;
#[cfg(feature = "full-app")]
pub mod qq_api;
#[cfg(feature = "full-app")]
pub mod smtc;
#[cfg(feature = "full-app")]
pub mod spotify_api;
#[cfg(all(feature = "full-app", target_os = "windows"))]
pub(crate) mod tray_menu;
#[cfg(feature = "full-app")]
pub mod supporters;
#[cfg(feature = "full-app")]
pub mod sync_guard;
#[cfg(all(feature = "full-app", target_os = "windows"))]
pub mod taskbar_buttons;
#[cfg(all(feature = "full-app", target_os = "windows"))]
mod taskbar_preview;
pub mod theme;
#[cfg(feature = "full-app")]
pub mod updater;
pub mod viz_support;
pub mod viz_wmp;
#[cfg(feature = "full-app")]
pub mod watchdog;
pub mod win_compat;
pub mod window_transition;

#[cfg(all(feature = "full-app", target_os = "windows"))]
pub mod app_ui;
#[cfg(all(feature = "full-app", target_os = "windows"))]
pub mod desktop_lyrics;
#[cfg(target_os = "windows")]
pub mod d2d_renderer;
#[cfg(target_os = "windows")]
pub mod liquid_glass_gpu;
#[cfg(target_os = "windows")]
pub mod viz_shader_cache;
#[cfg(target_os = "windows")]
pub mod viz_shaders_gpu;
#[cfg(target_os = "windows")]
pub mod viz_audiolink_gpu;
#[cfg(all(feature = "full-app", target_os = "windows"))]
pub mod lyrics_view;
#[cfg(all(feature = "full-app", target_os = "windows"))]
pub mod native_player;
#[cfg(all(feature = "full-app", target_os = "windows"))]
pub mod spotify_player;
#[cfg(target_os = "windows")]
pub mod visualizers;
#[cfg(all(feature = "full-app", target_os = "windows"))]
pub mod am_native;
#[cfg(all(feature = "full-app", target_os = "windows"))]
pub mod web_am_player;

/// 3-tier visual rendering optimization profile (`Lossless` / `Balanced` / `Eco`).
#[cfg(target_os = "windows")]
pub use crate::d2d_renderer::{UiSurfaceStyle, VisualRenderTier};
/// Independent visual effect controls for tagged vs. auto-detected emphasized lyrics.
#[cfg(feature = "full-app")]
pub use crate::lyrics::LyricsEmphasisEffectConfig;

/// Windows 11 EcoQoS / background timer-resolution power throttling mode for the UI process.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EcoQosState {
    /// Restores OS default power throttling & timer coalescing (`ControlMask = 0, StateMask = 0`).
    OsDefault,
    /// Disables EcoQoS execution-speed throttling & background timer-resolution coalescing
    /// (`ControlMask = EXECUTION_SPEED | IGNORE_TIMER_RESOLUTION, StateMask = 0`).
    HighResponsiveness,
}

/// Pure decision function for EcoQoS / timer-resolution guard:
/// - Window visible (`!is_minimized`) AND animating -> `HighResponsiveness` (prevents Windows 11
///   background EcoQoS 15.6-32ms timer coalescing & small-core throttling while Lyrics/UI animates)
/// - Minimized OR idle -> `OsDefault` immediately to preserve battery/power saving!
#[inline]
pub fn desired_eco_qos_state(is_minimized: bool, is_animating: bool) -> EcoQosState {
    if !is_minimized && is_animating {
        EcoQosState::HighResponsiveness
    } else {
        EcoQosState::OsDefault
    }
}

/// Caches the last applied EcoQoS state so `SetProcessInformation(ProcessPowerThrottling)`
/// is invoked strictly on state transitions (zero per-frame syscall overhead).
#[derive(Clone, Copy, Debug, Default)]
pub struct EcoQosGuard {
    last_applied: Option<EcoQosState>,
    transition_count: u64,
}

impl EcoQosGuard {
    pub const fn new() -> Self {
        Self {
            last_applied: None,
            transition_count: 0,
        }
    }

    #[inline]
    pub fn last_applied(&self) -> Option<EcoQosState> {
        self.last_applied
    }

    #[inline]
    pub fn transition_count(&self) -> u64 {
        self.transition_count
    }

    /// Evaluates the next state; returns `Some(state)` ONLY when a transition occurs.
    pub fn check_transition(
        &mut self,
        is_minimized: bool,
        is_animating: bool,
    ) -> Option<EcoQosState> {
        let desired = desired_eco_qos_state(is_minimized, is_animating);
        if self.last_applied == Some(desired) {
            None
        } else {
            self.last_applied = Some(desired);
            self.transition_count = self.transition_count.saturating_add(1);
            Some(desired)
        }
    }

    #[cfg(target_os = "windows")]
    pub fn apply(&mut self, is_minimized: bool, is_animating: bool) -> bool {
        let Some(next) = self.check_transition(is_minimized, is_animating) else {
            return false;
        };
        apply_process_power_throttling(next);
        true
    }
}

#[cfg(target_os = "windows")]
fn apply_process_power_throttling(state: EcoQosState) {
    unsafe {
        let _ = crate::win_compat::set_process_power_throttling_compat(
            state == EcoQosState::HighResponsiveness,
        );
    }
}

/// Computes the remaining wait duration (in nanoseconds) against a single monotonic deadline grid
/// for `sync_interval = 0` software-paced frames (e.g. unfocused visible Lyrics page), eliminating
/// `Present(1, 0)` + `hr_timer` beat-frequency jitter and cumulative wakeup drift.
pub fn compute_monotonic_sw_wait_ns(
    now: std::time::Instant,
    frame_start: std::time::Instant,
    period_ns: u64,
    next_deadline: &mut Option<std::time::Instant>,
) -> u64 {
    let period = std::time::Duration::from_nanos(period_ns.max(1_000_000));
    let deadline = match *next_deadline {
        Some(prev) => {
            let candidate = prev + period;
            if candidate > now {
                // Re-anchor cleanly if target refresh rate increased sharply so we never over-sleep
                let max_future = frame_start + period + (period / 2);
                if candidate > max_future {
                    frame_start + period
                } else {
                    candidate
                }
            } else {
                // Frame overran its budget: advance cleanly from current frame without burst catch-up
                frame_start + period
            }
        }
        None => frame_start + period,
    };
    *next_deadline = Some(deadline);
    deadline.saturating_duration_since(now).as_nanos() as u64
}

/// Whether anyone can see this session's screen, from the messages Windows sends about it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SessionScreen {
    locked: bool,
    disconnected: bool,
    display_off: bool,
}

impl SessionScreen {
    const IN_SIGHT: Self = Self { locked: false, disconnected: false, display_off: false };

    /// `wParam` of `WM_WTSSESSION_CHANGE`.
    pub fn on_session_change(&mut self, event: usize) {
        match event {
            // WTS_CONSOLE_CONNECT, WTS_REMOTE_CONNECT
            1 | 3 => self.disconnected = false,
            // WTS_CONSOLE_DISCONNECT, WTS_REMOTE_DISCONNECT
            2 | 4 => self.disconnected = true,
            // WTS_SESSION_LOCK
            7 => self.locked = true,
            // WTS_SESSION_UNLOCK: someone is at the screen, whatever message was missed before.
            8 => *self = Self::IN_SIGHT,
            _ => {}
        }
    }

    /// Value of `GUID_SESSION_DISPLAY_STATUS`: 0 off, 1 on, 2 dimmed.
    pub fn on_display_status(&mut self, status: u32) {
        self.display_off = status == 0;
    }

    pub fn is_out_of_sight(self) -> bool {
        self.locked || self.disconnected || self.display_off
    }
}

/// Rest of one monitor refresh (in nanoseconds) for a frame that nothing but input asked for.
/// Mice report up to 8000 times a second, far more often than the screen can show.
pub fn min_frame_wait_ns(since_last_frame: std::time::Duration, monitor_hz: u32) -> u64 {
    let refresh_ns = 1_000_000_000u64 / monitor_hz.clamp(30, 240) as u64;
    refresh_ns.saturating_sub(since_last_frame.as_nanos().min(u64::MAX as u128) as u64)
}

/// The compositor's refresh clock in performance-counter ticks: one past vblank and the exact period.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VblankClock {
    pub vblank: i64,
    pub period: i64,
    pub ticks_per_sec: i64,
}

impl VblankClock {
    fn runs_at(&self, monitor_hz: u32) -> bool {
        self.period > 0
            && self.ticks_per_sec > 0
            // Windows reports 59.94 Hz as 59 or 60.
            && (self.ticks_per_sec as f64 / self.period as f64 - monitor_hz as f64).abs() < 1.5
    }
}

/// How long a VSync frame waits after a `Present` that did not block, which is the usual case
/// while the present queue has room.
///
/// Waiting for `1 / Hz` would let the timer's lateness and the rounded refresh rate add up until a
/// refresh goes by without a new frame, about once a second. The wait ends on a vblank instead.
/// Without a matching clock (another monitor's rate, no compositor) it stays a little short, so
/// the queue fills up and `Present` itself blocks until the vblank.
pub fn vsync_wait_ns(
    clock: Option<VblankClock>,
    now_ticks: i64,
    since_frame_start: std::time::Duration,
    sync_interval: u32,
    monitor_hz: u32,
) -> u64 {
    let refreshes = sync_interval.max(1) as i64;
    let elapsed_ns = since_frame_start.as_nanos().min(u64::MAX as u128) as u64;
    if let Some(c) = clock.filter(|c| c.runs_at(monitor_hz)) {
        let elapsed = (since_frame_start.as_secs_f64() * c.ticks_per_sec as f64) as i64;
        // The vblank nearest to `refreshes` periods after the one this frame began at.
        let earliest = now_ticks - elapsed + refreshes * c.period - c.period / 2;
        let n = (earliest - c.vblank).div_euclid(c.period) + 1;
        let ticks = (c.vblank + n * c.period - now_ticks).max(0);
        return (ticks as f64 * 1e9 / c.ticks_per_sec as f64) as u64;
    }
    let refresh_ns = 1_000_000_000u64 / monitor_hz.max(30) as u64;
    (refresh_ns * refreshes as u64 * 9 / 10).saturating_sub(elapsed_ns)
}

/// Frame pacer guarding hardware VSync against non-blocking `CreateSwapChainForComposition`
/// `Present(sync_interval, 0)` returns (e.g. Windows DWM/VRR/GPU drivers returning in 3–5 ms on
/// 144 Hz monitors, which previously exceeded the old 45% spin threshold and ran at 200+ FPS).
#[derive(Clone, Copy, Debug, Default)]
pub struct VsyncPacer {
    fast_streak: u32,
    slow_streak: u32,
    sw_fallback_active: bool,
    next_sw_deadline: Option<std::time::Instant>,
    last_key: (u32, u32),
}

impl VsyncPacer {
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    pub fn is_sw_fallback_active(&self) -> bool {
        self.sw_fallback_active
    }

    /// Computes nanoseconds to wait after `Present` completes for the current frame.
    pub fn compute_wait_ns(
        &mut self,
        pacing: (u32, u32, Option<u64>),
        now: std::time::Instant,
        frame_start: std::time::Instant,
        clock: Option<VblankClock>,
        now_ticks: i64,
        monitor_hz: u32,
    ) -> u64 {
        let (sync_interval, resolved_hz, sw_target_ns) = pacing;
        if sync_interval > 0 {
            let key = (sync_interval, resolved_hz);
            if self.last_key != key {
                self.fast_streak = 0;
                self.slow_streak = 0;
                self.sw_fallback_active = false;
                self.next_sw_deadline = None;
                self.last_key = key;
            }
            let target_ns = 1_000_000_000u64 / resolved_hz.clamp(30, 500) as u64;
            let elapsed = now.saturating_duration_since(frame_start);
            let elapsed_ns = elapsed.as_nanos().min(u64::MAX as u128) as u64;
            if !self.sw_fallback_active {
                if elapsed_ns < (target_ns * 85) / 100 {
                    self.fast_streak = self.fast_streak.saturating_add(1);
                    if self.fast_streak >= 4 {
                        self.sw_fallback_active = true;
                        self.slow_streak = 0;
                    }
                } else {
                    self.fast_streak = 0;
                }
                if !self.sw_fallback_active {
                    self.next_sw_deadline = None;
                    return 0;
                }
            }
            if elapsed_ns >= (target_ns * 95) / 100 {
                self.slow_streak = self.slow_streak.saturating_add(1);
                if self.slow_streak >= 2 {
                    self.sw_fallback_active = false;
                    self.fast_streak = 0;
                    self.slow_streak = 0;
                    self.next_sw_deadline = None;
                }
                return 0;
            }
            self.slow_streak = 0;
            if let Some(c) = clock.filter(|c| c.runs_at(monitor_hz)) {
                self.next_sw_deadline = None;
                vsync_wait_ns(Some(c), now_ticks, elapsed, sync_interval, monitor_hz)
            } else {
                compute_monotonic_sw_wait_ns(now, frame_start, target_ns, &mut self.next_sw_deadline)
            }
        } else if let Some(target_ns) = sw_target_ns {
            self.fast_streak = 0;
            self.slow_streak = 0;
            self.sw_fallback_active = false;
            self.last_key = (0, resolved_hz);
            compute_monotonic_sw_wait_ns(now, frame_start, target_ns, &mut self.next_sw_deadline)
        } else {
            self.reset();
            0
        }
    }
}

/// Formats the Windows notification-area tooltip for the current playing track.
#[cfg(feature = "full-app")]
pub fn format_tray_tooltip(track_title: &str) -> String {
    let trimmed = track_title.trim();
    if trimmed.is_empty() {
        "AM Light".to_string()
    } else {
        format!("AM Light - {trimmed}")
    }
}

/// Minimum interval between consecutive `Shell_NotifyIconW(NIM_MODIFY)` tooltip updates during
/// rapid track-change bursts so a slow `explorer.exe` cannot stall `WndProc`.
#[cfg(feature = "full-app")]
pub const TRAY_TOOLTIP_MIN_INTERVAL: std::time::Duration = std::time::Duration::from_millis(300);

/// Returns `true` when `next_tip` represents an empty or default/reset tray tooltip (`""` or `"AM Light"`).
#[cfg(feature = "full-app")]
#[inline]
pub fn is_tray_tooltip_reset(next_tip: &str) -> bool {
    let trimmed = next_tip.trim();
    trimmed.is_empty() || trimmed == "AM Light"
}

/// Decision returned by [`TrayTooltipGate::evaluate`].
#[cfg(feature = "full-app")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrayTooltipDecision {
    /// Identical to the last successfully applied tooltip — skip `Shell_NotifyIconW` RPC.
    SkipIdentical,
    /// Rapid burst within `TRAY_TOOLTIP_MIN_INTERVAL` — defer by the remaining duration.
    Throttle(std::time::Duration),
    /// Proceed with synchronous `Shell_NotifyIconW(NIM_MODIFY)` tooltip update.
    ApplyNow,
}

/// Deduplicates and rate-limits Windows tray tooltip updates while caching only the last
/// **successfully applied** tooltip string.
#[cfg(feature = "full-app")]
#[derive(Clone, Debug, Default)]
pub struct TrayTooltipGate {
    last_applied_tooltip: Option<String>,
    last_applied_at: Option<std::time::Instant>,
}

#[cfg(feature = "full-app")]
impl TrayTooltipGate {
    pub const fn new() -> Self {
        Self {
            last_applied_tooltip: None,
            last_applied_at: None,
        }
    }

    /// Initializes the cache with a tooltip already applied during startup `NIM_ADD` without
    /// imposing a burst throttle on the first subsequent track update.
    pub fn with_applied_unthrottled(tooltip: String) -> Self {
        Self {
            last_applied_tooltip: Some(tooltip),
            last_applied_at: None,
        }
    }

    /// Resets the cached tooltip string and throttle timestamp (e.g. on `TaskbarCreated`,
    /// tray icon recreate, or `NIM_MODIFY` failure).
    pub fn reset(&mut self) {
        self.last_applied_tooltip = None;
        self.last_applied_at = None;
    }

    /// Records a successfully applied tooltip string and timestamp.
    pub fn record_applied(&mut self, tooltip: String, now: std::time::Instant) {
        self.last_applied_tooltip = Some(tooltip);
        self.last_applied_at = Some(now);
    }

    #[inline]
    pub fn last_applied_tooltip(&self) -> Option<&str> {
        self.last_applied_tooltip.as_deref()
    }

    /// Evaluates whether a tooltip update for `next_tip` should be skipped, throttled, or applied.
    pub fn evaluate(&self, next_tip: &str, now: std::time::Instant) -> TrayTooltipDecision {
        if self.last_applied_tooltip.as_deref() == Some(next_tip) {
            return TrayTooltipDecision::SkipIdentical;
        }
        if !is_tray_tooltip_reset(next_tip) {
            if let Some(last_at) = self.last_applied_at {
                let elapsed = now.saturating_duration_since(last_at);
                if elapsed < TRAY_TOOLTIP_MIN_INTERVAL {
                    return TrayTooltipDecision::Throttle(TRAY_TOOLTIP_MIN_INTERVAL - elapsed);
                }
            }
        }
        TrayTooltipDecision::ApplyNow
    }
}

/// Result of ensuring the Windows system tray icon is registered with `explorer.exe`.
#[cfg(feature = "full-app")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrayRegistrationOutcome {
    /// Existing tray icon was updated cleanly via `NIM_MODIFY`.
    Refreshed,
    /// Stale entry was cleared (`NIM_DELETE`) and primary icon re-registered (`NIM_ADD`).
    ReaddedPrimary,
    /// Primary icon registered after a short backoff retry (transient Explorer RPC hiccup).
    ReaddedPrimaryAfterRetry,
    /// Primary icon handle was rejected, so the system fallback icon (`IDI_APPLICATION`) was added.
    ReaddedFallbackIcon,
    /// All registration attempts failed; caller must fall back to taskbar minimize (`SW_MINIMIZE`).
    Failed,
}

#[cfg(feature = "full-app")]
impl TrayRegistrationOutcome {
    #[inline]
    pub const fn is_ready(self) -> bool {
        !matches!(self, Self::Failed)
    }
}

/// Deterministic recovery sequence for ensuring a Windows tray icon exists before hiding the
/// main window (`SW_HIDE`) or after receiving `TaskbarCreated`.
#[cfg(feature = "full-app")]
pub fn recover_tray_icon_registration(
    mut try_refresh_primary: impl FnMut() -> bool,
    mut delete_stale: impl FnMut(),
    mut try_add_primary: impl FnMut() -> bool,
    mut try_add_fallback: impl FnMut() -> bool,
    mut on_before_retry: impl FnMut(),
) -> TrayRegistrationOutcome {
    if try_refresh_primary() {
        return TrayRegistrationOutcome::Refreshed;
    }
    delete_stale();
    if try_add_primary() {
        return TrayRegistrationOutcome::ReaddedPrimary;
    }
    on_before_retry();
    delete_stale();
    if try_add_primary() {
        return TrayRegistrationOutcome::ReaddedPrimaryAfterRetry;
    }
    delete_stale();
    if try_add_fallback() {
        return TrayRegistrationOutcome::ReaddedFallbackIcon;
    }
    TrayRegistrationOutcome::Failed
}

/// Maximum number of dropped items processed in a single `WM_DROPFILES` event.
#[cfg(feature = "full-app")]
pub const MAX_DROPPED_FILES_PER_EVENT: usize = 256;

/// Returns `true` when a dropped path is either a supported audio file or a directory
/// (`path.is_dir()`).
#[cfg(feature = "full-app")]
#[inline]
pub fn is_dropped_audio_or_dir(path: &std::path::Path) -> bool {
    if path.is_dir() {
        return true;
    }
    let is_local_extra_audio = path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| {
            matches!(
                ext.to_ascii_lowercase().as_str(),
                "aac" | "mp4" | "ogg" | "opus" | "wma" | "m4b"
            )
        });
    crate::am_import::is_supported_local_audio_path(path) || is_local_extra_audio
}

/// Classifies dropped `WM_DROPFILES` paths (capped at [`MAX_DROPPED_FILES_PER_EVENT`]) into
/// `(audio_and_dir_paths, first_lyrics_path)`.
#[cfg(feature = "full-app")]
pub fn classify_dropped_paths<I>(
    paths: I,
) -> (Vec<std::path::PathBuf>, Option<std::path::PathBuf>)
where
    I: IntoIterator<Item = std::path::PathBuf>,
{
    let mut audio_and_dir_paths: Vec<std::path::PathBuf> = Vec::new();
    let mut first_lyrics_path: Option<std::path::PathBuf> = None;
    for path in paths.into_iter().take(MAX_DROPPED_FILES_PER_EVENT) {
        if is_dropped_audio_or_dir(&path) {
            audio_and_dir_paths.push(path);
        } else if first_lyrics_path.is_none() {
            first_lyrics_path = Some(path);
        }
    }
    (audio_and_dir_paths, first_lyrics_path)
}

/// Encodes UTF-8 text into a fixed-size UTF-16 buffer `[u16; N]`, safely truncated to at most
/// `N - 1` UTF-16 code units without ever splitting a surrogate pair, and always NUL-terminated.
#[cfg(feature = "full-app")]
pub fn encode_utf16_fixed<const N: usize>(text: &str) -> [u16; N] {
    let mut buf = [0u16; N];
    if N == 0 {
        return buf;
    }
    let max_units = N - 1;
    let mut len = 0usize;
    let mut tmp = [0u16; 2];
    for ch in text.chars() {
        let units = ch.encode_utf16(&mut tmp);
        if len + units.len() > max_units {
            break;
        }
        for &u in units.iter() {
            buf[len] = u;
            len += 1;
        }
    }
    buf[len] = 0;
    buf
}

/// Encodes a tray tooltip into `NOTIFYICONDATAW.szTip` (`[u16; 128]`), safely truncated to at most
/// 127 UTF-16 code units without ever splitting a surrogate pair, and always NUL-terminated.
#[cfg(feature = "full-app")]
pub fn encode_tray_tip_utf16(text: &str) -> [u16; 128] {
    encode_utf16_fixed::<128>(text)
}

/// "Title - Artist" for the first row of the tray menu, or `None` when nothing is playing.
/// `&` is doubled because a menu would take it for an access-key mark.
#[cfg(feature = "full-app")]
pub fn tray_song_label(title: &str, artist: &str) -> Option<String> {
    const MAX_CHARS: usize = 42;
    let (title, artist) = (title.trim(), artist.trim());
    if title.is_empty() {
        return None;
    }
    let full = if artist.is_empty() {
        title.to_string()
    } else {
        format!("{title} - {artist}")
    };
    let mut label: String = full.chars().take(MAX_CHARS).collect();
    if label.len() < full.len() {
        label.truncate(label.trim_end().len());
        label.push('…');
    }
    Some(label.replace('&', "&&"))
}

/// Encodes a tray balloon title into `NOTIFYICONDATAW.szInfoTitle` (`[u16; 64]`), safely truncated
/// to at most 63 UTF-16 code units without splitting surrogate pairs, and always NUL-terminated.
#[cfg(feature = "full-app")]
pub fn encode_tray_info_title_utf16(text: &str) -> [u16; 64] {
    encode_utf16_fixed::<64>(text)
}

/// Encodes a tray balloon body into `NOTIFYICONDATAW.szInfo` (`[u16; 256]`), safely truncated
/// to at most 255 UTF-16 code units without splitting surrogate pairs, and always NUL-terminated.
#[cfg(feature = "full-app")]
pub fn encode_tray_info_body_utf16(text: &str) -> [u16; 256] {
    encode_utf16_fixed::<256>(text)
}

/// Extracts physical monitor pixel dimensions `(width, height)` from a Win32 `MONITORINFO.rcMonitor`
/// rectangle (which is unaffected by DPI scaling under Per-Monitor-V2 DPI awareness).
/// Falls back to `(1920, 1080)` if either dimension is non-positive.
#[inline]
pub fn physical_size_from_monitor_rect(left: i32, top: i32, right: i32, bottom: i32) -> (u32, u32) {
    let w = (right as i64) - (left as i64);
    let h = (bottom as i64) - (top as i64);
    if w > 0 && h > 0 && w <= u32::MAX as i64 && h <= u32::MAX as i64 {
        (w as u32, h as u32)
    } else {
        (1920, 1080)
    }
}

/// Returns `true` when a `WM_XBUTTONUP` `wParam` identifies mouse side-back button `XBUTTON1` (`1`).
#[cfg(feature = "full-app")]
#[inline]
pub fn is_xbutton1_wparam(wparam_val: usize) -> bool {
    ((wparam_val >> 16) & 0xFFFF) as u16 == 1
}

/// Returns `true` when a `WM_XBUTTONUP` `wParam` identifies mouse side-forward button `XBUTTON2` (`2`).
#[cfg(feature = "full-app")]
#[inline]
pub fn is_xbutton2_wparam(wparam_val: usize) -> bool {
    ((wparam_val >> 16) & 0xFFFF) as u16 == 2
}

/// Turns the four modifier keys into `(ctrl, alt)` as shortcuts should see them. Windows reports
/// AltGr as left Ctrl + right Alt; that pair types a character and is no shortcut modifier.
#[cfg(feature = "full-app")]
pub fn shortcut_modifiers(lctrl: bool, rctrl: bool, lalt: bool, ralt: bool) -> (bool, bool) {
    let alt_gr = lctrl && ralt;
    (rctrl || (lctrl && !alt_gr), lalt || (ralt && !alt_gr))
}

/// Whether a `WM_CHAR` unit is text to type rather than the by-product of a Ctrl shortcut.
#[cfg(feature = "full-app")]
pub fn is_typed_char(unit: u16, ctrl_down: bool, alt_down: bool) -> bool {
    !ctrl_down || unit == 13 || (alt_down && unit >= 0x20)
}

/// Whether a character sent again by a held key may act. Held Enter must not answer the question
/// that its first press opened, and held Space must not flip between play and pause.
#[cfg(feature = "full-app")]
pub fn repeat_may_type(ch: char, in_text_field: bool) -> bool {
    in_text_field && !matches!(ch, '\r' | '\n')
}

/// Returns `true` for the bare `Alt+Left` back-navigation shortcut (excluding `Ctrl`/`Shift` chords).
#[cfg(feature = "full-app")]
#[inline]
pub fn is_alt_left_back_shortcut(
    vk: u16,
    alt_down: bool,
    ctrl_down: bool,
    shift_down: bool,
) -> bool {
    #[cfg(target_os = "windows")]
    let vk_left = windows::Win32::UI::Input::KeyboardAndMouse::VK_LEFT.0;
    #[cfg(not(target_os = "windows"))]
    let vk_left: u16 = 0x25;
    vk == vk_left && alt_down && !ctrl_down && !shift_down
}

/// Returns `true` for the bare `F11` fullscreen toggle shortcut (excluding modifier chords).
#[cfg(feature = "full-app")]
#[inline]
pub fn is_f11_fullscreen_shortcut(
    vk: u16,
    alt_down: bool,
    ctrl_down: bool,
    shift_down: bool,
) -> bool {
    #[cfg(target_os = "windows")]
    let vk_f11 = windows::Win32::UI::Input::KeyboardAndMouse::VK_F11.0;
    #[cfg(not(target_os = "windows"))]
    let vk_f11: u16 = 0x7A;
    vk == vk_f11 && !alt_down && !ctrl_down && !shift_down
}

/// Returns `true` for the bare `Alt+Enter` fullscreen toggle shortcut (excluding `Ctrl`/`Shift` chords).
#[cfg(feature = "full-app")]
#[inline]
pub fn is_alt_enter_fullscreen_shortcut(
    vk: u16,
    alt_down: bool,
    ctrl_down: bool,
    shift_down: bool,
) -> bool {
    #[cfg(target_os = "windows")]
    let vk_ret = windows::Win32::UI::Input::KeyboardAndMouse::VK_RETURN.0;
    #[cfg(not(target_os = "windows"))]
    let vk_ret: u16 = 0x0D;
    vk == vk_ret && alt_down && !ctrl_down && !shift_down
}

/// Saved desktop window style & normal placement captured right before entering borderless fullscreen.
#[cfg(feature = "full-app")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SavedFullscreenWindow {
    pub style: isize,
    pub ex_style: isize,
    pub was_maximized: bool,
    pub normal_left: i32,
    pub normal_top: i32,
    pub normal_width: i32,
    pub normal_height: i32,
}

/// Resolved window style & placement plan executed when exiting borderless fullscreen.
#[cfg(feature = "full-app")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FullscreenRestorePlan {
    pub style: Option<isize>,
    pub ex_style: Option<isize>,
    pub left: i32,
    pub top: i32,
    pub width: i32,
    pub height: i32,
    pub show_maximized: bool,
}

/// Strips sizing frame & maximize box flags (`WS_THICKFRAME | WS_MAXIMIZEBOX | WS_MAXIMIZE`)
/// so DWM recognizes our `WS_POPUP` monitor-sized window as borderless fullscreen and auto-hides
/// the Windows taskbar without requiring `HWND_TOPMOST`.
#[cfg(feature = "full-app")]
#[inline]
pub fn fullscreen_borderless_style(saved_style: isize) -> isize {
    const WS_THICKFRAME_BITS: isize = 0x0004_0000;
    const WS_MAXIMIZEBOX_BITS: isize = 0x0001_0000;
    const WS_MAXIMIZE_BITS: isize = 0x0100_0000;
    saved_style & !(WS_THICKFRAME_BITS | WS_MAXIMIZEBOX_BITS | WS_MAXIMIZE_BITS)
}

/// Computes the exact window style, normal desktop rect, and maximize-restore flag when exiting fullscreen.
#[cfg(feature = "full-app")]
pub fn compute_fullscreen_restore_plan(
    saved: Option<SavedFullscreenWindow>,
    monitor_work: Option<(i32, i32, i32, i32)>,
    dpi_scale: f32,
) -> FullscreenRestorePlan {
    const WS_MAXIMIZE_BITS: isize = 0x0100_0000;
    let scale = if dpi_scale.is_finite() && dpi_scale > 0.25 {
        dpi_scale
    } else {
        1.0
    };
    let min_w = (crate::theme::Theme::WINDOW_MIN_WIDTH * scale).round() as i32;
    let min_h = (crate::theme::Theme::WINDOW_MIN_HEIGHT * scale).round() as i32;
    if let Some(s) = saved {
        FullscreenRestorePlan {
            style: Some(s.style & !WS_MAXIMIZE_BITS),
            ex_style: Some(s.ex_style),
            left: s.normal_left,
            top: s.normal_top,
            width: s.normal_width.max(min_w),
            height: s.normal_height.max(min_h),
            show_maximized: s.was_maximized,
        }
    } else {
        let dw = (1240.0 * scale).round() as i32;
        let dh = (800.0 * scale).round() as i32;
        let (x, y) = if let Some((wl, wt, wr, wb)) = monitor_work {
            (
                wl + ((wr - wl - dw) / 2).max(20),
                wt + ((wb - wt - dh) / 2).max(20),
            )
        } else {
            (80, 60)
        };
        FullscreenRestorePlan {
            style: None,
            ex_style: None,
            left: x,
            top: y,
            width: dw.max(min_w),
            height: dh.max(min_h),
            show_maximized: false,
        }
    }
}

#[cfg(all(feature = "full-app", target_os = "windows"))]
mod win_app {
    mod settings;
    mod touch;
    use crate::am_agent;
    use crate::app_ui::{
        AppThemeMode, AppUi, CloseWindowAction, GlobalHotkeyBinding, GlobalHotkeySlot, PageRoute,
        UiAction, WM_APP_GLOBAL_HOTKEY_FALLBACK, WM_APP_SYNC_FULLSCREEN_WINDOW,
        WM_APP_SYNC_GLOBAL_HOTKEYS, WM_APP_SYNC_MINIMAL_WINDOW, WM_APP_SYNC_WINDOW_THEME,
        WM_APP_TRAY_FORCE_EXIT, WM_APP_TRAY_HIDE_WINDOW, WM_APP_TRAY_POPUP_ACTION,
        WM_APP_TRAY_POPUP_CLOSED, WM_APP_TRAY_RESTORE_WINDOW, WM_APP_TRAY_TOGGLE_WINDOW,
        WM_APP_TRAY_UPDATE_TOOLTIP,
    };
    use crate::theme::Theme;
    use crate::audio_viz::{self, WM_APP_AUDIO_WAKE};
    use crate::d2d_renderer::D2DRenderer;
    use crate::desktop_lyrics::{DesktopLyricsCommand, WM_APP_DESKTOP_LYRICS_CMD};
    use crate::watchdog::{self, UiStage};
    use crate::win_compat::{
        self, HotkeyRepeatDebouncer, HotkeySlotSpec, HotkeySlotStatus, LoadedTrayIcon,
        LowLevelHotkeyFallback, TrayActiveProfile, TrayCallbackEvent, TrayContextMenuGuard,
        TrayProtocolMode, TrayRetryScheduler, TrayStructMode,
    };

    use std::cell::RefCell;
    use std::ffi::c_void;
    use std::time::{Duration, Instant};

    use windows::core::{PCWSTR, w};
    use windows::Win32::Foundation::{GetLastError, HANDLE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
    use windows::Win32::Graphics::Gdi::{
        EnumDisplaySettingsW, GetMonitorInfoW, InvalidateRect, MonitorFromRect, MonitorFromWindow, ScreenToClient,
        ValidateRect, DEVMODEW, ENUM_CURRENT_SETTINGS, MONITORINFO, MONITORINFOEXW,
        MONITOR_DEFAULTTONEAREST,
    };
    use windows::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::System::Threading::{SetWaitableTimer, WaitForSingleObject};
    use windows::Win32::UI::Input::Ime::{
        ImmAssociateContextEx, ImmGetContext, ImmReleaseContext, ImmSetCompositionWindow, CFS_POINT,
        COMPOSITIONFORM, HIMC, IACE_DEFAULT,
    };
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        GetKeyState, RegisterHotKey, ReleaseCapture, SetCapture, TrackMouseEvent, UnregisterHotKey,
        HOT_KEY_MODIFIERS, TME_LEAVE, TME_NONCLIENT, TRACKMOUSEEVENT, VK_CONTROL, VK_ESCAPE, VK_F10, VK_F5,
        VIRTUAL_KEY, VK_LCONTROL, VK_LMENU, VK_LWIN, VK_MENU, VK_OEM_COMMA, VK_RCONTROL,
        VK_RETURN, VK_RMENU, VK_RWIN, VK_SHIFT,
    };
    use crate::window_placement::{onto_a_monitor, WindowPlacement};
    use windows::Win32::UI::WindowsAndMessaging::{
        AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DestroyWindow,
        DispatchMessageW, GetClientRect, GetCursorPos, GetForegroundWindow, GetMessageW,
        GetSystemMetrics, GetWindowLongPtrW, GetWindowPlacement, GetWindowRect, IsIconic,
        IsWindowVisible, IsZoomed, KillTimer, LoadCursorW, LoadIconW,
        MsgWaitForMultipleObjectsEx, PeekMessageW, PostMessageW, PostQuitMessage, RegisterClassExW,
        RegisterWindowMessageW, SetCursor, SetForegroundWindow, SetMenuDefaultItem, SetTimer,
        SetWindowLongPtrW, SetWindowPos, ShowWindow, TrackPopupMenu, TranslateMessage,
        WindowFromPoint, GWL_EXSTYLE,
        GWL_STYLE, HCURSOR, HICON,
        HTBOTTOM, HTBOTTOMLEFT, HTBOTTOMRIGHT, HTCAPTION, HTCLIENT, HTLEFT, HTMAXBUTTON, HTRIGHT,
        HTTOP, HTTOPLEFT, HTTOPRIGHT, HWND_TOP, IDC_ARROW, IDC_HAND, IDC_IBEAM, IDI_APPLICATION,
        MF_CHECKED, MF_GRAYED, MF_SEPARATOR, MF_STRING, MF_UNCHECKED, MINMAXINFO, MSG,
        MWMO_INPUTAVAILABLE, NCCALCSIZE_PARAMS, PM_REMOVE, QS_ALLINPUT, SC_KEYMENU,
        SIZE_MINIMIZED, SM_CXSCREEN, SM_CYSCREEN,
        SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOOWNERZORDER, SWP_NOSIZE, SWP_NOZORDER,
        SW_HIDE, SW_MAXIMIZE, SW_MINIMIZE, SW_RESTORE, SW_SHOW, SW_SHOWNORMAL, TPM_BOTTOMALIGN,
        TPM_LEFTALIGN, TPM_NONOTIFY, TPM_RETURNCMD, TPM_RIGHTBUTTON, WINDOWPLACEMENT,
        WINDOW_EX_STYLE, WM_ACTIVATE, WM_APP, WM_CANCELMODE, WM_CAPTURECHANGED, WM_CHAR, WM_CLOSE,
        WM_COMMAND, WM_DESTROY, WM_ENDSESSION,
        WM_DISPLAYCHANGE, WM_DPICHANGED, WM_ENTERMENULOOP, WM_ENTERSIZEMOVE, WM_ERASEBKGND,
        WM_EXITMENULOOP, WM_EXITSIZEMOVE, WM_GETMINMAXINFO, WM_HOTKEY, WM_IME_STARTCOMPOSITION,
        WM_KEYDOWN, WM_KEYUP, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEHWHEEL, WM_MOUSEMOVE,
        WM_MOUSEWHEEL, WM_NCCALCSIZE, WM_NCHITTEST, WM_NCLBUTTONDBLCLK, WM_NCLBUTTONDOWN,
        WM_NCMOUSELEAVE, WM_NCMOUSEMOVE, WM_NULL, WM_PAINT,
        WM_RBUTTONDOWN, WM_RBUTTONUP, WM_SETCURSOR, WM_SETTINGCHANGE, WM_SHOWWINDOW, WM_SIZE, WM_SIZING, WM_SYSCHAR,
        WM_SYSCOMMAND, WM_SYSKEYDOWN, WM_SYSKEYUP, WM_TIMER, WM_WINDOWPOSCHANGED, WM_XBUTTONUP, WNDCLASSEXW,
        WS_EX_NOREDIRECTIONBITMAP, WS_MAXIMIZE, WS_MAXIMIZEBOX, WS_MINIMIZEBOX, WS_POPUP,
        WS_SYSMENU, WS_THICKFRAME,
    };
    const WM_MOUSELEAVE_MSG: u32 = 0x02A3;
    const WM_TRAYICON: u32 = WM_APP + 42;
    const TRAY_ICON_UID: u32 = 1;
    const IDM_TRAY_SHOW: usize = 40001;
    const IDM_TRAY_PLAY_PAUSE: usize = 40002;
    const IDM_TRAY_PREV: usize = 40003;
    const IDM_TRAY_NEXT: usize = 40004;
    const IDM_TRAY_EXIT: usize = 40005;
    const IDM_TRAY_DESKTOP_LYRICS: usize = 40006;
    const IDM_TRAY_DESKTOP_LYRICS_LOCK: usize = 40007;
    const IDM_TRAY_DESKTOP_LYRICS_ABOVE_TASKBAR: usize = 40008;

    const SIZEMOVE_TIMER_ID: usize = 0xA117;
    const IDLE_WAKE_TIMER_ID: usize = 0xA118;
    const TRAY_TOOLTIP_FLUSH_TIMER_ID: usize = 0xA119;
    const TRAY_REGISTER_RETRY_TIMER_ID: usize = 0xA11A;
    const CLOAK_POLL_TIMER_ID: usize = 0xA11B;
    const WM_POWERBROADCAST: u32 = 0x0218;
    const WM_DEVICECHANGE: u32 = 0x0219;
    const WM_WTSSESSION_CHANGE: u32 = 0x02B1;

    struct WindowContext {
        renderer: D2DRenderer,
        ui: AppUi,
        dirty: bool,
        /// On another virtual desktop.
        cloaked: bool,
        last_cloak_check: Instant,
        /// Shown, but out of sight: locked, display off or cloaked. Frames stop as if minimised.
        concealed: bool,
        in_sizemove: bool,
        last_modal_render: Instant,
        high_surrogate: Option<u16>,
        /// Whether the input method is attached to the window, which it is only for text boxes.
        ime_attached: bool,
        /// Height of the panning finger on the last step, in DIP.
        pan_y: Option<f32>,
        cached_hmon: isize,
        monitor_hz: u32,
        monitor_phys_size: (u32, u32),
        force_mon_refresh: bool,
        mouse_leave_tracked: bool,
        nc_mouse_leave_tracked: bool,
        cursor_arrow: HCURSOR,
        cursor_hand: HCURSOR,
        cursor_ibeam: HCURSOR,
        /// Saved normal desktop window rect `(left, top, width, height, was_maximized)` before entering Minimal Mode.
        saved_normal_window: Option<(i32, i32, i32, i32, bool)>,
        /// Saved pre-fullscreen window style & desktop placement before entering borderless fullscreen.
        saved_fullscreen_window: Option<crate::SavedFullscreenWindow>,
        /// Last settled visible window rect in DIPs (anchors DirectComposition Maximize/Unmaximize transforms).
        last_window_rect_dip: Option<crate::window_transition::WindowRectDip>,
        /// Internal re-entry bypass flag so deferred `ShowWindow(SW_MINIMIZE)` never loops.
        bypass_minimize_intercept: bool,
        /// Suppresses spurious maximize/unmaximize transitions while switching borderless fullscreen or minimal mode.
        suppress_maximize_transition: bool,
        /// Set true when exiting via Tray menu "退出 AM Light" or confirmed close exit.
        force_exit: bool,
        tray_added: bool,
        tray_profile: TrayActiveProfile,
        tray_icon: LoadedTrayIcon,
        tray_retry: TrayRetryScheduler,
        tray_menu_guard: TrayContextMenuGuard,
        taskbar_created_msg: u32,
        tray_tooltip_gate: crate::TrayTooltipGate,
        tray_tooltip_timer_armed: bool,
        tray_hint_shown: bool,
        tray_menu: Option<crate::tray_menu::TrayMenuWindow>,
        hotkey_statuses: [HotkeySlotStatus; win_compat::GLOBAL_HOTKEY_SLOT_COUNT],
        hotkey_debouncer: HotkeyRepeatDebouncer,
        hotkey_ll_fallback: LowLevelHotkeyFallback,
    }

    thread_local! {
        static WIN_CTX: RefCell<Option<WindowContext>> = const { RefCell::new(None) };
        /// Kept apart from `WIN_CTX`, which may be in use when one of these messages comes in.
        static SCREEN: std::cell::Cell<crate::SessionScreen> =
            const { std::cell::Cell::new(crate::SessionScreen::IN_SIGHT) };
    }

    fn is_ctx_fullscreen() -> bool {
        WIN_CTX.with(|cell| {
            cell.try_borrow()
                .ok()
                .and_then(|b| b.as_ref().map(|ctx| ctx.ui.is_window_fullscreen))
                .unwrap_or(false)
        })
    }

    fn encode_wide_nul(text: &str) -> Vec<u16> {
        let mut wide: Vec<u16> = text.encode_utf16().collect();
        wide.push(0);
        wide
    }

    /// `(ctrl, alt)` for shortcuts, with AltGr left out.
    unsafe fn pressed_shortcut_modifiers() -> (bool, bool) {
        let down = |vk: VIRTUAL_KEY| GetKeyState(vk.0 as i32) < 0;
        crate::shortcut_modifiers(
            down(VK_LCONTROL),
            down(VK_RCONTROL),
            down(VK_LMENU),
            down(VK_RMENU),
        )
    }

    /// Puts the IME composition text at a client position given in pixels.
    unsafe fn set_ime_position(hwnd: HWND, x: f32, y: f32) {
        let himc = ImmGetContext(hwnd);
        if himc.is_invalid() {
            return;
        }
        let cf = COMPOSITIONFORM {
            dwStyle: CFS_POINT,
            ptCurrentPos: windows::Win32::Foundation::POINT {
                x: x as i32,
                y: y as i32,
            },
            rcArea: RECT::default(),
        };
        let _ = ImmSetCompositionWindow(himc, &cf);
        let _ = ImmReleaseContext(hwnd, himc);
    }

    /// Lets the input method take keys only while a text box has the focus. Otherwise it would
    /// swallow shortcuts such as `L` and open its own window for them.
    unsafe fn sync_ime(hwnd: HWND) {
        let change = WIN_CTX.with(|cell| {
            let mut borrow = cell.try_borrow_mut().ok()?;
            let ctx = borrow.as_mut()?;
            let want = ctx.ui.text_input_active();
            (std::mem::replace(&mut ctx.ime_attached, want) != want).then_some(want)
        });
        if let Some(attach) = change {
            let flags = if attach { IACE_DEFAULT } else { 0 };
            let _ = ImmAssociateContextEx(hwnd, HIMC::default(), flags);
        }
    }

    /// Client position in DIP of a screen point packed into a message.
    unsafe fn screen_lparam_to_dip(hwnd: HWND, lparam: LPARAM) -> (f32, f32) {
        let (x, y) = (lparam.0 as i16, (lparam.0 >> 16) as i16);
        screen_to_dip(hwnd, i32::from(x), i32::from(y))
    }

    unsafe fn screen_to_dip(hwnd: HWND, x: i32, y: i32) -> (f32, f32) {
        let mut pt = POINT { x, y };
        let _ = ScreenToClient(hwnd, &mut pt);
        let scale = dpi_scale_for_hwnd(hwnd);
        (pt.x as f32 / scale, pt.y as f32 / scale)
    }

    /// Moves the window to `rect`. Crossing to a monitor with another DPI makes `WM_DPICHANGED`
    /// rescale it, so the size is applied again there.
    unsafe fn place_window(hwnd: HWND, rect: (i32, i32, i32, i32)) {
        let (x, y, w, h) = rect;
        for _ in 0..2 {
            let _ = SetWindowPos(hwnd, None, x, y, w, h, SWP_NOZORDER | SWP_FRAMECHANGED);
            let mut now = RECT::default();
            if GetWindowRect(hwnd, &mut now).is_ok()
                && (now.right - now.left, now.bottom - now.top) == (w, h)
            {
                break;
            }
        }
    }

    /// Restores the saved size, position and maximised state before the window is first shown.
    unsafe fn restore_saved_placement(hwnd: HWND, saved: WindowPlacement) {
        let (x, y, w, h) = onto_a_monitor((saved.x, saved.y, saved.w, saved.h));
        place_window(hwnd, (x, y, w, h));
        let (w, h) = saved.size_at(dpi_scale_for_hwnd(hwnd));
        let mut mi = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let hmon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        let (w, h) = if GetMonitorInfoW(hmon, &mut mi).as_bool() {
            let work = mi.rcWork;
            (w.min(work.right - work.left), h.min(work.bottom - work.top))
        } else {
            (w, h)
        };
        place_window(hwnd, onto_a_monitor((x, y, w, h)));
    }

    /// The placement of a maximised window whose normal rectangle was `p`. If it has been moved to
    /// another monitor since, the rectangle follows it there.
    unsafe fn maximized_placement(hwnd: HWND, p: WindowPlacement) -> WindowPlacement {
        let hmon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        let normal = RECT {
            left: p.x,
            top: p.y,
            right: p.x + p.w,
            bottom: p.y + p.h,
        };
        let mut mi = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if hmon == MonitorFromRect(&normal, MONITOR_DEFAULTTONEAREST)
            || !GetMonitorInfoW(hmon, &mut mi).as_bool()
        {
            return WindowPlacement { maximized: true, ..p };
        }
        let work = mi.rcWork;
        p.centred_in(
            (work.left, work.top, work.right, work.bottom),
            dpi_scale_for_hwnd(hwnd),
        )
    }

    /// Stores the normal desktop placement in settings when it changed. Minimised, hidden,
    /// fullscreen and mini-mode windows are skipped, since those rectangles are temporary.
    unsafe fn remember_window_placement(hwnd: HWND, ctx: &mut WindowContext) {
        if ctx.in_sizemove
            || ctx.suppress_maximize_transition
            || ctx.saved_normal_window.is_some()
            || ctx.saved_fullscreen_window.is_some()
            || ctx.ui.minimal_mode
            || ctx.ui.is_window_fullscreen
            || IsIconic(hwnd).as_bool()
            || !IsWindowVisible(hwnd).as_bool()
        {
            return;
        }
        let previous = ctx.ui.settings.window_placement;
        let maximized = IsZoomed(hwnd).as_bool();
        let next = match previous {
            Some(p) if maximized => maximized_placement(hwnd, p),
            _ => {
                let mut rc = RECT::default();
                if maximized {
                    let mut wp = WINDOWPLACEMENT {
                        length: std::mem::size_of::<WINDOWPLACEMENT>() as u32,
                        ..Default::default()
                    };
                    if GetWindowPlacement(hwnd, &mut wp).is_err() {
                        return;
                    }
                    rc = wp.rcNormalPosition;
                } else if GetWindowRect(hwnd, &mut rc).is_err() {
                    return;
                }
                WindowPlacement {
                    x: rc.left,
                    y: rc.top,
                    w: rc.right - rc.left,
                    h: rc.bottom - rc.top,
                    maximized,
                    scale: dpi_scale_for_hwnd(hwnd),
                }
            }
        };
        if next.is_sane() && previous != Some(next) {
            ctx.ui.settings.window_placement = Some(next);
            ctx.ui.save_settings();
        }
    }

    fn set_maximize_transition_suppressed(suppressed: bool) {
        WIN_CTX.with(|cell| {
            if let Ok(mut borrow) = cell.try_borrow_mut() {
                if let Some(ctx) = borrow.as_mut() {
                    ctx.suppress_maximize_transition = suppressed;
                }
            }
        });
    }

    /// Ends any drag when the mouse capture is taken away before the button is released.
    fn release_pointer_capture() {
        WIN_CTX.with(|cell| {
            if let Ok(mut borrow) = cell.try_borrow_mut() {
                if let Some(ctx) = borrow.as_mut() {
                    if ctx.ui.cancel_pointer_drag() {
                        ctx.dirty = true;
                    }
                }
            }
        });
    }

    unsafe fn apply_dwm_window_theme(hwnd: HWND, is_light: bool) {
        win_compat::apply_dwm_window_attributes_compat(hwnd, is_light, false);
    }

    unsafe fn unregister_all_global_hotkeys(hwnd: HWND) {
        for slot in GlobalHotkeySlot::ALL {
            let _ = UnregisterHotKey(Some(hwnd), slot.win32_id());
        }
    }

    /// Synchronizes Win32 system-wide `RegisterHotKey` registrations with `AppSettings`,
    /// applying the full Win7/Win10/Win11 compatibility ladder:
    /// 1. `RegisterHotKey` with `MOD_NOREPEAT`
    /// 2. Retry `RegisterHotKey` without `MOD_NOREPEAT` (software repeat debounce >= 220ms)
    /// 3. Opt-in-on-fallback `WH_KEYBOARD_LL` thread ONLY for bound slots that failed native registration
    /// 4. Mark `conflict = true` ONLY when both native and LL fallback fail.
    unsafe fn sync_global_hotkeys_for_hwnd(hwnd: HWND) {
        let mut snapshot: Option<(
            bool,
            bool,
            [GlobalHotkeyBinding; GlobalHotkeySlot::COUNT],
            LowLevelHotkeyFallback,
        )> = None;
        WIN_CTX.with(|cell| {
            if let Ok(mut borrow) = cell.try_borrow_mut() {
                if let Some(ctx) = borrow.as_mut() {
                    let ll = std::mem::take(&mut ctx.hotkey_ll_fallback);
                    snapshot = Some((
                        ctx.ui.settings.global_hotkeys_enabled,
                        ctx.ui.recording_global_hotkey.is_some(),
                        ctx.ui.settings.effective_global_hotkeys(),
                        ll,
                    ));
                }
            }
        });
        let Some((enabled, recording_active, bindings, mut ll_fallback)) = snapshot else {
            return;
        };

        let mut specs = [HotkeySlotSpec::default(); win_compat::GLOBAL_HOTKEY_SLOT_COUNT];
        for slot in GlobalHotkeySlot::ALL {
            let idx = slot.index();
            specs[idx] = HotkeySlotSpec::new(slot.win32_id(), bindings[idx].modifiers, bindings[idx].vk);
        }

        let outcome = win_compat::sync_hotkeys_with_fallback(
            enabled,
            recording_active,
            specs,
            || unregister_all_global_hotkeys(hwnd),
            |spec, mods, vk| {
                if RegisterHotKey(Some(hwnd), spec.win32_id, HOT_KEY_MODIFIERS(mods), vk as u32)
                    .is_ok()
                {
                    Ok(())
                } else {
                    let gle = GetLastError().0;
                    Err(if gle != 0 { gle } else { 1 })
                }
            },
            |ll_targets| {
                let res = ll_fallback.sync(hwnd, WM_APP_GLOBAL_HOTKEY_FALLBACK, ll_targets);
                if let Err(gle) = res {
                    crate::logger::warn(
                        "hotkey",
                        &format!("WH_KEYBOARD_LL fallback hook install failed (gle=0x{gle:08X})"),
                    );
                }
                res
            },
        );

        for slot in GlobalHotkeySlot::ALL {
            let idx = slot.index();
            match outcome.statuses[idx] {
                HotkeySlotStatus::NativeLegacyDebounced => {
                    crate::logger::info(
                        "hotkey",
                        &format!(
                            "RegisterHotKey fell back to legacy mode without MOD_NOREPEAT for {:?} ({})",
                            slot,
                            bindings[idx].display_label()
                        ),
                    );
                }
                HotkeySlotStatus::LowLevelHookFallback => {
                    crate::logger::info(
                        "hotkey",
                        &format!(
                            "RegisterHotKey occupied/rejected for {:?} ({}); WH_KEYBOARD_LL compatibility mode active",
                            slot,
                            bindings[idx].display_label()
                        ),
                    );
                }
                HotkeySlotStatus::Conflict => {
                    crate::logger::warn(
                        "hotkey",
                        &format!(
                            "Both RegisterHotKey and WH_KEYBOARD_LL fallback failed for {:?} ({})",
                            slot,
                            bindings[idx].display_label()
                        ),
                    );
                }
                HotkeySlotStatus::Inactive | HotkeySlotStatus::NativeNoRepeat => {}
            }
        }

        let conflicts = outcome.conflicts();
        let fallbacks = outcome.fallback_active();
        WIN_CTX.with(|cell| {
            if let Ok(mut borrow) = cell.try_borrow_mut() {
                if let Some(ctx) = borrow.as_mut() {
                    ctx.hotkey_ll_fallback = ll_fallback;
                    ctx.hotkey_statuses = outcome.statuses;
                    ctx.hotkey_debouncer.reset();
                    if ctx.ui.global_hotkey_conflicts != conflicts
                        || ctx.ui.global_hotkey_fallback_active != fallbacks
                    {
                        ctx.ui.global_hotkey_conflicts = conflicts;
                        ctx.ui.global_hotkey_fallback_active = fallbacks;
                        ctx.dirty = true;
                    }
                }
            }
        });
    }

    unsafe fn lparam_is_immersive_color_set(lparam: LPARAM) -> bool {
        if lparam.0 == 0 {
            return true;
        }
        let ptr = lparam.0 as *const u16;
        let mut len = 0usize;
        while len < 64 && *ptr.add(len) != 0 {
            len += 1;
        }
        let s = String::from_utf16_lossy(std::slice::from_raw_parts(ptr, len));
        s.eq_ignore_ascii_case("ImmersiveColorSet")
    }

    unsafe fn add_tray_icon(
        hwnd: HWND,
        icon: LoadedTrayIcon,
        tooltip: &str,
    ) -> Option<TrayActiveProfile> {
        match win_compat::add_tray_icon_compat(
            hwnd,
            TRAY_ICON_UID,
            WM_TRAYICON,
            icon.handle,
            tooltip,
        ) {
            Ok(profile) => {
                crate::logger::info(
                    "tray",
                    &format!(
                        "NIM_ADD succeeded (hicon_valid={}, icon_src={}, uid={}, struct={:?}, proto={:?})",
                        icon.is_valid(),
                        icon.source,
                        TRAY_ICON_UID,
                        profile.struct_mode,
                        profile.protocol
                    ),
                );
                Some(profile)
            }
            Err(err) => {
                let shell_tray = win_compat::is_shell_tray_window_present();
                let elevated = win_compat::is_current_process_elevated();
                crate::logger::warn(
                    "tray",
                    &format!(
                        "NIM_ADD failed across standard+V3 (hicon_valid={}, icon_src={}, uid={}, shell_tray={}, elevated={:?}, std_gle=0x{:08X}, v3_gle=0x{:08X})",
                        icon.is_valid(),
                        icon.source,
                        TRAY_ICON_UID,
                        shell_tray,
                        elevated,
                        err.standard_gle,
                        err.legacy_v3_gle
                    ),
                );
                None
            }
        }
    }

    unsafe fn refresh_tray_icon(
        hwnd: HWND,
        hicon: HICON,
        tooltip: &str,
        mode: TrayStructMode,
    ) -> bool {
        match win_compat::refresh_tray_icon_compat(
            hwnd,
            TRAY_ICON_UID,
            WM_TRAYICON,
            hicon,
            tooltip,
            mode,
        ) {
            Ok(()) => true,
            Err(err) => {
                crate::logger::warn(
                    "tray",
                    &format!(
                        "NIM_MODIFY refresh failed (hicon_valid={}, uid={}, struct={:?}, gle=0x{:08X})",
                        !hicon.is_invalid(),
                        TRAY_ICON_UID,
                        mode,
                        err
                    ),
                );
                false
            }
        }
    }

    unsafe fn ensure_tray_icon_registered(
        hwnd: HWND,
        primary_icon: LoadedTrayIcon,
        tooltip: &str,
        current_profile: TrayActiveProfile,
    ) -> (crate::TrayRegistrationOutcome, LoadedTrayIcon, TrayActiveProfile) {
        if !win_compat::is_shell_tray_window_present() {
            crate::logger::warn(
                "tray",
                "Shell_TrayWnd not present yet; skipping tray registration attempt",
            );
            return (
                crate::TrayRegistrationOutcome::Failed,
                primary_icon,
                current_profile,
            );
        }
        let mut fallback_icon = LoadedTrayIcon::invalid();
        let active_profile = std::cell::Cell::new(current_profile);
        let outcome = crate::recover_tray_icon_registration(
            || {
                refresh_tray_icon(
                    hwnd,
                    primary_icon.handle,
                    tooltip,
                    active_profile.get().struct_mode,
                )
            },
            || remove_tray_icon(hwnd, active_profile.get().struct_mode),
            || {
                if let Some(p) = add_tray_icon(hwnd, primary_icon, tooltip) {
                    active_profile.set(p);
                    true
                } else {
                    false
                }
            },
            || {
                fallback_icon = win_compat::load_system_fallback_icon();
                if fallback_icon.is_valid() {
                    if let Some(p) = add_tray_icon(hwnd, fallback_icon, tooltip) {
                        active_profile.set(p);
                        return true;
                    }
                }
                false
            },
            || {
                std::thread::sleep(Duration::from_millis(40));
            },
        );
        let active_icon = if outcome == crate::TrayRegistrationOutcome::ReaddedFallbackIcon
            && fallback_icon.is_valid()
        {
            fallback_icon
        } else {
            primary_icon
        };
        (outcome, active_icon, active_profile.get())
    }

    unsafe fn update_tray_tooltip(hwnd: HWND, tooltip: &str, mode: TrayStructMode) -> bool {
        match win_compat::update_tray_tooltip_compat(hwnd, TRAY_ICON_UID, tooltip, mode) {
            Ok(()) => true,
            Err(gle) => {
                crate::logger::warn(
                    "tray",
                    &format!(
                        "NIM_MODIFY tooltip failed (struct={:?}, gle=0x{:08X})",
                        mode, gle
                    ),
                );
                false
            }
        }
    }

    unsafe fn show_tray_minimized_balloon(hwnd: HWND, mode: TrayStructMode) -> bool {
        let title = crate::i18n::translate_ui_text("AM Light 已最小化到托盘");
        let body = crate::i18n::translate_ui_text(
            "点击托盘图标可恢复窗口",
        );
        win_compat::show_tray_balloon_compat(hwnd, TRAY_ICON_UID, &title, &body, mode)
    }

    unsafe fn remove_tray_icon(hwnd: HWND, mode: TrayStructMode) {
        win_compat::remove_tray_icon_compat(hwnd, TRAY_ICON_UID, mode);
    }

    unsafe fn schedule_tray_register_retry(hwnd: HWND) {
        let mut next_delay: Option<(u32, usize)> = None;
        WIN_CTX.with(|cell| {
            if let Ok(mut borrow) = cell.try_borrow_mut() {
                if let Some(ctx) = borrow.as_mut() {
                    if !ctx.tray_added && !ctx.tray_retry.is_timer_armed() {
                        if let Some(delay) = ctx.tray_retry.schedule_next() {
                            next_delay = Some((delay, ctx.tray_retry.attempts_scheduled()));
                        }
                    }
                }
            }
        });
        if let Some((delay_ms, attempt)) = next_delay {
            if SetTimer(Some(hwnd), TRAY_REGISTER_RETRY_TIMER_ID, delay_ms, None) == 0 {
                let gle = GetLastError().0;
                crate::logger::warn(
                    "tray",
                    &format!("Failed to arm tray retry timer #{attempt} (gle=0x{gle:08X})"),
                );
                WIN_CTX.with(|cell| {
                    if let Ok(mut borrow) = cell.try_borrow_mut() {
                        if let Some(ctx) = borrow.as_mut() {
                            ctx.tray_retry.mark_timer_fired();
                        }
                    }
                });
            } else {
                crate::logger::info(
                    "tray",
                    &format!("Scheduled non-blocking tray registration retry #{attempt} in {delay_ms}ms"),
                );
            }
        }
    }

    unsafe fn apply_tray_tooltip_update(hwnd: HWND) {
        enum Action {
            None { cancel_timer: bool },
            Defer { delay_ms: u32, arm_timer: bool },
            Apply { tip: String, cancel_timer: bool, struct_mode: TrayStructMode },
        }

        let mut action = Action::None {
            cancel_timer: false,
        };
        let now = Instant::now();
        WIN_CTX.with(|cell| {
            if let Ok(mut borrow) = cell.try_borrow_mut() {
                if let Some(ctx) = borrow.as_mut() {
                    if !ctx.tray_added {
                        let cancel_timer = ctx.tray_tooltip_timer_armed;
                        ctx.tray_tooltip_timer_armed = false;
                        action = Action::None { cancel_timer };
                        return;
                    }
                    let next_tip = crate::format_tray_tooltip(&ctx.ui.smtc.title);
                    match ctx.tray_tooltip_gate.evaluate(&next_tip, now) {
                        crate::TrayTooltipDecision::SkipIdentical => {
                            let cancel_timer = ctx.tray_tooltip_timer_armed;
                            ctx.tray_tooltip_timer_armed = false;
                            action = Action::None { cancel_timer };
                        }
                        crate::TrayTooltipDecision::Throttle(remaining) => {
                            let arm_timer = !ctx.tray_tooltip_timer_armed;
                            if arm_timer {
                                ctx.tray_tooltip_timer_armed = true;
                            }
                            let delay_ms = (remaining.as_millis() as u32)
                                .saturating_add(16)
                                .clamp(32, 1000);
                            action = Action::Defer {
                                delay_ms,
                                arm_timer,
                            };
                        }
                        crate::TrayTooltipDecision::ApplyNow => {
                            let cancel_timer = ctx.tray_tooltip_timer_armed;
                            ctx.tray_tooltip_timer_armed = false;
                            action = Action::Apply {
                                tip: next_tip,
                                cancel_timer,
                                struct_mode: ctx.tray_profile.struct_mode,
                            };
                        }
                    }
                }
            }
        });

        match action {
            Action::None { cancel_timer } => {
                if cancel_timer {
                    let _ = KillTimer(Some(hwnd), TRAY_TOOLTIP_FLUSH_TIMER_ID);
                }
            }
            Action::Defer {
                delay_ms,
                arm_timer,
            } => {
                if arm_timer
                    && SetTimer(Some(hwnd), TRAY_TOOLTIP_FLUSH_TIMER_ID, delay_ms, None) == 0
                {
                    WIN_CTX.with(|cell| {
                        if let Ok(mut borrow) = cell.try_borrow_mut() {
                            if let Some(ctx) = borrow.as_mut() {
                                ctx.tray_tooltip_timer_armed = false;
                            }
                        }
                    });
                }
            }
            Action::Apply {
                tip,
                cancel_timer,
                struct_mode,
            } => {
                if cancel_timer {
                    let _ = KillTimer(Some(hwnd), TRAY_TOOLTIP_FLUSH_TIMER_ID);
                }
                if update_tray_tooltip(hwnd, &tip, struct_mode) {
                    let applied_at = Instant::now();
                    WIN_CTX.with(|cell| {
                        if let Ok(mut borrow) = cell.try_borrow_mut() {
                            if let Some(ctx) = borrow.as_mut() {
                                if ctx.tray_added {
                                    ctx.tray_tooltip_gate.record_applied(tip, applied_at);
                                }
                            }
                        }
                    });
                } else {
                    crate::logger::warn(
                        "tray",
                        "NIM_MODIFY tooltip failed; marking tray_added=false and scheduling tray retry",
                    );
                    WIN_CTX.with(|cell| {
                        if let Ok(mut borrow) = cell.try_borrow_mut() {
                            if let Some(ctx) = borrow.as_mut() {
                                ctx.tray_added = false;
                                ctx.tray_tooltip_gate.reset();
                                ctx.tray_retry.reset();
                            }
                        }
                    });
                    schedule_tray_register_retry(hwnd);
                }
            }
        }
    }

    unsafe fn query_window_rect_dip(
        hwnd: HWND,
        scale: f32,
    ) -> Option<crate::window_transition::WindowRectDip> {
        let mut wr = RECT::default();
        if GetWindowRect(hwnd, &mut wr).is_ok() {
            crate::window_transition::WindowRectDip::from_ltrb_px(
                wr.left, wr.top, wr.right, wr.bottom, scale,
            )
        } else {
            None
        }
    }

    /// Notes what Windows says about the screen, and asks for a new picture once it can be seen again.
    /// These messages are sent, not posted, so by themselves they do not wake the main loop.
    pub(crate) unsafe fn update_screen(hwnd: HWND, change: impl FnOnce(&mut crate::SessionScreen)) {
        let mut screen = SCREEN.get();
        let was_hidden = screen.is_out_of_sight();
        change(&mut screen);
        SCREEN.set(screen);
        if was_hidden && !screen.is_out_of_sight() {
            let _ = InvalidateRect(Some(hwnd), None, false);
        }
    }

    /// Concealing pauses the page the way minimising does, but has no restore animation.
    fn was_minimized(ctx: &WindowContext) -> bool {
        ctx.ui.is_window_minimized && !ctx.concealed
    }

    unsafe fn update_concealed(hwnd: HWND, ctx: &mut WindowContext, was_animating: bool) {
        // Switching virtual desktops sends no message, so it is looked up while frames are drawn
        // and polled until the window is back.
        if ctx.concealed
            || (was_animating && ctx.last_cloak_check.elapsed() >= Duration::from_millis(500))
        {
            ctx.last_cloak_check = Instant::now();
            ctx.cloaked = win_compat::is_window_cloaked(hwnd);
        }
        let concealed = ctx.cloaked || SCREEN.get().is_out_of_sight();
        if ctx.concealed && !concealed {
            ctx.dirty = true;
        }
        ctx.concealed = concealed;
    }

    fn cancel_pending_minimize_in_ctx(ctx: &mut WindowContext) -> bool {
        if ctx.ui.cancel_pending_minimize_transition() {
            let _ = ctx.ui.window_transition.take_needs_dcomp_reset();
            ctx.renderer.clear_window_transition_dcomp();
            ctx.dirty = true;
            true
        } else {
            false
        }
    }

    fn arm_restore_from_minimize_in_ctx(ctx: &mut WindowContext) {
        let sample = ctx.ui.arm_restore_from_minimize_transition();
        if sample.done {
            let _ = ctx.ui.window_transition.take_needs_dcomp_reset();
            ctx.renderer.clear_window_transition_dcomp();
        } else {
            ctx.renderer.apply_window_transition_dcomp(sample, true);
        }
        ctx.dirty = true;
    }

    /// Commits a deferred OS `ShowWindow(hwnd, SW_MINIMIZE)` outside `WIN_CTX` once the ~155ms
    /// DirectComposition glide-out completes (`opacity == 0.0`), guarded by `bypass_minimize_intercept`
    /// so `WM_SYSCOMMAND` can never re-enter or loop. Returns `true` if `SW_MINIMIZE` was issued.
    unsafe fn flush_pending_os_minimize_if_needed(hwnd: HWND) -> bool {
        let mut should_minimize = false;
        WIN_CTX.with(|cell| {
            if let Ok(mut borrow) = cell.try_borrow_mut() {
                if let Some(ctx) = borrow.as_mut() {
                    if ctx.ui.take_pending_os_minimize() {
                        ctx.bypass_minimize_intercept = true;
                        should_minimize = true;
                    }
                }
            }
        });
        if !should_minimize {
            return false;
        }
        let _ = ShowWindow(hwnd, SW_MINIMIZE);
        WIN_CTX.with(|cell| {
            if let Ok(mut borrow) = cell.try_borrow_mut() {
                if let Some(ctx) = borrow.as_mut() {
                    ctx.bypass_minimize_intercept = false;
                    ctx.ui.finish_os_minimize_commit();
                    if ctx.ui.window_transition.take_needs_dcomp_reset() {
                        ctx.renderer.clear_window_transition_dcomp();
                    }
                }
            }
        });
        true
    }

    unsafe fn hide_window_to_tray(hwnd: HWND) {
        let mut snapshot: Option<(bool, LoadedTrayIcon, TrayActiveProfile, String, bool, bool)> =
            None;
        WIN_CTX.with(|cell| {
            if let Ok(mut borrow) = cell.try_borrow_mut() {
                if let Some(ctx) = borrow.as_mut() {
                    let _ = ctx.ui.cancel_window_transition();
                    let _ = ctx.ui.window_transition.take_needs_dcomp_reset();
                    ctx.renderer.clear_window_transition_dcomp();
                    ctx.ui.close_prompt_open = false;
                    ctx.ui.close_prompt_open_spring.snap(0.0);
                    let tip = crate::format_tray_tooltip(&ctx.ui.smtc.title);
                    let cancel_timer = ctx.tray_tooltip_timer_armed;
                    ctx.tray_tooltip_timer_armed = false;
                    snapshot = Some((
                        ctx.tray_added,
                        ctx.tray_icon,
                        ctx.tray_profile,
                        tip,
                        ctx.tray_hint_shown,
                        cancel_timer,
                    ));
                }
            }
        });
        let Some((was_added, hicon, current_profile, tooltip, hint_shown, cancel_timer)) = snapshot
        else {
            crate::logger::warn(
                "tray",
                "WIN_CTX unavailable during hide_window_to_tray; minimizing instead",
            );
            let _ = ShowWindow(hwnd, SW_MINIMIZE);
            return;
        };
        if cancel_timer {
            let _ = KillTimer(Some(hwnd), TRAY_TOOLTIP_FLUSH_TIMER_ID);
        }

        let (outcome, active_icon, active_profile) =
            ensure_tray_icon_registered(hwnd, hicon, &tooltip, current_profile);
        let tray_ok = outcome.is_ready();
        if outcome != crate::TrayRegistrationOutcome::Refreshed {
            crate::logger::info(
                "tray",
                &format!(
                    "Tray recovery before hide finished (was_added={was_added}, outcome={outcome:?}, profile={active_profile:?})"
                ),
            );
        }
        let applied_at = Instant::now();
        WIN_CTX.with(|cell| {
            if let Ok(mut borrow) = cell.try_borrow_mut() {
                if let Some(ctx) = borrow.as_mut() {
                    if ctx.tray_icon.handle.0 != active_icon.handle.0 {
                        ctx.tray_icon.destroy_if_owned();
                    }
                    ctx.tray_added = tray_ok;
                    ctx.tray_icon = active_icon;
                    ctx.tray_profile = active_profile;
                    if tray_ok {
                        ctx.tray_retry.reset();
                        ctx.tray_tooltip_gate.record_applied(tooltip, applied_at);
                    } else {
                        ctx.tray_tooltip_gate.reset();
                    }
                }
            }
        });

        if tray_ok {
            let _ = KillTimer(Some(hwnd), TRAY_REGISTER_RETRY_TIMER_ID);
            crate::logger::info("tray", "Hiding main window to system tray (SW_HIDE)");
            settings::hide_if_visible();
            WIN_CTX.with(|cell| {
                if let Ok(mut borrow) = cell.try_borrow_mut() {
                    if let Some(ctx) = borrow.as_mut() {
                        ctx.ui.pause_motion_art_for_minimize();
                    }
                }
            });
            let _ = ShowWindow(hwnd, SW_HIDE);
            if !hint_shown {
                let balloon_ok = show_tray_minimized_balloon(hwnd, active_profile.struct_mode);
                crate::logger::info(
                    "tray",
                    &format!("One-time minimize-to-tray balloon posted (ok={balloon_ok})"),
                );
                WIN_CTX.with(|cell| {
                    if let Ok(mut borrow) = cell.try_borrow_mut() {
                        if let Some(ctx) = borrow.as_mut() {
                            ctx.tray_hint_shown = true;
                        }
                    }
                });
            }
        } else {
            crate::logger::warn(
                "tray",
                "Tray icon registration failed; falling back to SW_MINIMIZE instead of SW_HIDE",
            );
            let _ = ShowWindow(hwnd, SW_MINIMIZE);
            WIN_CTX.with(|cell| {
                if let Ok(mut borrow) = cell.try_borrow_mut() {
                    if let Some(ctx) = borrow.as_mut() {
                        ctx.tray_retry.reset();
                        ctx.ui.set_banner(
                            "托盘图标不可用，已最小化到任务栏".to_string(),
                            true,
                        );
                        ctx.dirty = true;
                    }
                }
            });
            schedule_tray_register_retry(hwnd);
        }
    }

    unsafe fn restore_and_focus_window(hwnd: HWND) {
        let restoring_from_hidden_or_iconic =
            IsIconic(hwnd).as_bool() || !IsWindowVisible(hwnd).as_bool();
        WIN_CTX.with(|cell| {
            if let Ok(mut borrow) = cell.try_borrow_mut() {
                if let Some(ctx) = borrow.as_mut() {
                    if !cancel_pending_minimize_in_ctx(ctx)
                        && (restoring_from_hidden_or_iconic || was_minimized(ctx))
                    {
                        // Pre-arm RestoreFromMinimize BEFORE ShowWindow so frame 0 starts at
                        // opacity 0.0 / scale 0.90 / +28 DIP with ZERO 1-frame full-opacity flash!
                        arm_restore_from_minimize_in_ctx(ctx);
                    }
                }
            }
        });
        let _ = ShowWindow(hwnd, SW_SHOW);
        if IsIconic(hwnd).as_bool() {
            let _ = ShowWindow(hwnd, SW_RESTORE);
        }
        let _ = SetForegroundWindow(hwnd);
        WIN_CTX.with(|cell| {
            if let Ok(mut borrow) = cell.try_borrow_mut() {
                if let Some(ctx) = borrow.as_mut() {
                    ctx.ui.resume_from_minimize();
                    let _ = sync_window_geometry_if_needed(hwnd, ctx, true);
                    ctx.dirty = true;
                }
            }
        });
        let _ = InvalidateRect(Some(hwnd), None, false);
    }

    fn build_tray_menu_state(ctx: &WindowContext) -> crate::tray_menu::TrayMenuState {
        crate::tray_menu::TrayMenuState {
            title: ctx.ui.smtc.title.clone(),
            artist: ctx.ui.smtc.artist.clone(),
            artwork_key: ctx.ui.smtc.artwork_url.clone(),
            is_playing: ctx.ui.smtc.status == "Playing",
            is_liked: ctx.ui.is_current_track_liked(),
            can_like: ctx.ui.can_like_current_track(),
            desktop_lyrics_enabled: ctx.ui.settings.desktop_lyrics_enabled,
            desktop_lyrics_locked: ctx.ui.settings.desktop_lyrics_locked,
            minimal_mode: ctx.ui.minimal_mode,
            is_light: crate::theme::Theme::is_light(),
            accent: crate::theme::Theme::accent(),
        }
    }

    unsafe fn refresh_tray_menu_if_open(ctx: &mut WindowContext) {
        let state = build_tray_menu_state(ctx);
        let needs_refresh = ctx
            .tray_menu
            .as_ref()
            .is_some_and(|tm| tm.is_visible() && *tm.last_state() != state);
        if !needs_refresh {
            return;
        }
        let cover_bmp = state
            .artwork_key
            .as_deref()
            .and_then(|k| ctx.renderer.get_cached_artwork_bitmap(k));
        if let Some(ref mut tm) = ctx.tray_menu {
            let _ = tm.refresh(&ctx.renderer.dwrite, state, cover_bmp.as_ref());
        }
    }

    /// Shows the custom frosted Direct2D/DirectComposition tray popup menu, falling back to
    /// native Win32 `TrackPopupMenu` only when DirectComposition is unavailable (Win7) or fails.
    /// Returns `true` if a synchronous native fallback menu already ran and closed.
    unsafe fn show_tray_context_menu(hwnd: HWND) -> bool {
        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);

        let opened_custom = WIN_CTX.with(|cell| {
            let Ok(mut borrow) = cell.try_borrow_mut() else {
                return false;
            };
            let Some(ctx) = borrow.as_mut() else {
                return false;
            };
            let Some(dcomp) = ctx.renderer.dcomp_device.clone() else {
                return false;
            };
            let rebuild = ctx
                .tray_menu
                .as_ref()
                .is_none_or(|tm| !tm.matches_device(&dcomp_guard_device(&ctx.renderer)));
            if rebuild {
                ctx.tray_menu = None;
                match crate::tray_menu::TrayMenuWindow::create(
                    hwnd,
                    &ctx.renderer.d2d_device,
                    &ctx.renderer.dxgi_device,
                    &dcomp,
                ) {
                    Ok(w) => ctx.tray_menu = Some(w),
                    Err(err) => {
                        crate::logger::warn(
                            "tray",
                            &format!("Custom tray popup creation failed ({err}); using native fallback"),
                        );
                        return false;
                    }
                }
            }
            let state = build_tray_menu_state(ctx);
            let cover_bmp = state
                .artwork_key
                .as_deref()
                .and_then(|k| ctx.renderer.get_cached_artwork_bitmap(k));
            if let Some(ref mut tm) = ctx.tray_menu {
                match tm.show_at_cursor((pt.x, pt.y), &ctx.renderer.dwrite, state, cover_bmp.as_ref()) {
                    Ok(()) => return true,
                    Err(err) => {
                        crate::logger::warn(
                            "tray",
                            &format!("Custom tray popup show failed ({err}); using native fallback"),
                        );
                    }
                }
            }
            false
        });
        if opened_custom {
            return false;
        }
        show_tray_context_menu_native_fallback(hwnd);
        true
    }

    #[inline]
    fn dcomp_guard_device(r: &D2DRenderer) -> &windows::Win32::Graphics::Direct2D::ID2D1Device {
        &r.d2d_device
    }

    unsafe fn show_tray_context_menu_native_fallback(hwnd: HWND) {
        let Ok(hmenu) = CreatePopupMenu() else {
            return;
        };
        let (dl_enabled, dl_locked, dl_above_taskbar, playing, song) = WIN_CTX.with(|cell| {
            cell.try_borrow()
                .ok()
                .and_then(|b| {
                    b.as_ref().map(|ctx| {
                        (
                            ctx.ui.settings.desktop_lyrics_enabled,
                            ctx.ui.settings.desktop_lyrics_locked,
                            ctx.ui.settings.desktop_lyrics_above_taskbar,
                            ctx.ui.smtc.status == "Playing",
                            crate::tray_song_label(&ctx.ui.smtc.title, &ctx.ui.smtc.artist),
                        )
                    })
                })
                .unwrap_or((false, false, false, false, None))
        });
        let lbl_show = encode_wide_nul(&crate::i18n::translate_ui_text("显示主窗口"));
        let lbl_play =
            encode_wide_nul(&crate::i18n::translate_ui_text(if playing { "暂停" } else { "播放" }));
        let lbl_prev = encode_wide_nul(&crate::i18n::translate_ui_text("上一首"));
        let lbl_next = encode_wide_nul(&crate::i18n::translate_ui_text("下一首"));
        let lbl_dl = encode_wide_nul(&crate::i18n::translate_ui_text("桌面悬浮歌词"));
        let lbl_dl_lock = encode_wide_nul(&crate::i18n::translate_ui_text("锁定桌面歌词"));
        let lbl_dl_above = encode_wide_nul(&crate::i18n::translate_ui_text("置于任务栏上方"));
        let lbl_exit = encode_wide_nul(&crate::i18n::translate_ui_text("退出 AM Light"));

        if let Some(song) = &song {
            let lbl_song = encode_wide_nul(song);
            let _ = AppendMenuW(hmenu, MF_STRING | MF_GRAYED, 0, PCWSTR(lbl_song.as_ptr()));
        }
        let _ = AppendMenuW(hmenu, MF_STRING, IDM_TRAY_SHOW, PCWSTR(lbl_show.as_ptr()));
        // Bold, because clicking the tray icon does the same.
        let _ = SetMenuDefaultItem(hmenu, IDM_TRAY_SHOW as u32, 0);
        let _ = AppendMenuW(hmenu, MF_SEPARATOR, 0, PCWSTR::null());
        let _ = AppendMenuW(hmenu, MF_STRING, IDM_TRAY_PLAY_PAUSE, PCWSTR(lbl_play.as_ptr()));
        let _ = AppendMenuW(hmenu, MF_STRING, IDM_TRAY_PREV, PCWSTR(lbl_prev.as_ptr()));
        let _ = AppendMenuW(hmenu, MF_STRING, IDM_TRAY_NEXT, PCWSTR(lbl_next.as_ptr()));
        let _ = AppendMenuW(hmenu, MF_SEPARATOR, 0, PCWSTR::null());
        let dl_flags = MF_STRING | if dl_enabled { MF_CHECKED } else { MF_UNCHECKED };
        let _ = AppendMenuW(
            hmenu,
            dl_flags,
            IDM_TRAY_DESKTOP_LYRICS,
            PCWSTR(lbl_dl.as_ptr()),
        );
        if dl_enabled {
            let lock_flags = MF_STRING | if dl_locked { MF_CHECKED } else { MF_UNCHECKED };
            let _ = AppendMenuW(
                hmenu,
                lock_flags,
                IDM_TRAY_DESKTOP_LYRICS_LOCK,
                PCWSTR(lbl_dl_lock.as_ptr()),
            );
            let above_flags = MF_STRING | if dl_above_taskbar { MF_CHECKED } else { MF_UNCHECKED };
            let _ = AppendMenuW(
                hmenu,
                above_flags,
                IDM_TRAY_DESKTOP_LYRICS_ABOVE_TASKBAR,
                PCWSTR(lbl_dl_above.as_ptr()),
            );
        }
        let _ = AppendMenuW(hmenu, MF_SEPARATOR, 0, PCWSTR::null());
        let _ = AppendMenuW(hmenu, MF_STRING, IDM_TRAY_EXIT, PCWSTR(lbl_exit.as_ptr()));

        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        let _ = SetForegroundWindow(hwnd);
        win_compat::set_native_menu_theme(Some(!crate::theme::Theme::is_light()));
        let chosen = {
            let _modal = watchdog::enter_modal_pause();
            TrackPopupMenu(
                hmenu,
                TPM_RIGHTBUTTON | TPM_BOTTOMALIGN | TPM_LEFTALIGN | TPM_RETURNCMD | TPM_NONOTIFY,
                pt.x,
                pt.y,
                Some(0),
                hwnd,
                None,
            )
            .0 as usize
        };
        win_compat::set_native_menu_theme(None);
        let _ = PostMessageW(Some(hwnd), WM_NULL, WPARAM(0), LPARAM(0));
        let _ = DestroyMenu(hmenu);

        match chosen {
            IDM_TRAY_SHOW => restore_and_focus_window(hwnd),
            IDM_TRAY_PLAY_PAUSE => {
                WIN_CTX.with(|cell| {
                    if let Ok(mut borrow) = cell.try_borrow_mut() {
                        if let Some(ctx) = borrow.as_mut() {
                            ctx.ui.execute_action(UiAction::TogglePlayPause);
                            ctx.dirty = true;
                        }
                    }
                });
            }
            IDM_TRAY_PREV => {
                WIN_CTX.with(|cell| {
                    if let Ok(mut borrow) = cell.try_borrow_mut() {
                        if let Some(ctx) = borrow.as_mut() {
                            ctx.ui.execute_action(UiAction::PrevTrack);
                            ctx.dirty = true;
                        }
                    }
                });
            }
            IDM_TRAY_NEXT => {
                WIN_CTX.with(|cell| {
                    if let Ok(mut borrow) = cell.try_borrow_mut() {
                        if let Some(ctx) = borrow.as_mut() {
                            ctx.ui.execute_action(UiAction::NextTrack);
                            ctx.dirty = true;
                        }
                    }
                });
            }
            IDM_TRAY_DESKTOP_LYRICS => {
                WIN_CTX.with(|cell| {
                    if let Ok(mut borrow) = cell.try_borrow_mut() {
                        if let Some(ctx) = borrow.as_mut() {
                            ctx.ui.execute_action(UiAction::ToggleDesktopLyrics);
                            ctx.dirty = true;
                        }
                    }
                });
            }
            IDM_TRAY_DESKTOP_LYRICS_LOCK => {
                WIN_CTX.with(|cell| {
                    if let Ok(mut borrow) = cell.try_borrow_mut() {
                        if let Some(ctx) = borrow.as_mut() {
                            ctx.ui.execute_action(UiAction::SetDesktopLyricsLocked(!dl_locked));
                            ctx.dirty = true;
                        }
                    }
                });
            }
            IDM_TRAY_DESKTOP_LYRICS_ABOVE_TASKBAR => {
                WIN_CTX.with(|cell| {
                    if let Ok(mut borrow) = cell.try_borrow_mut() {
                        if let Some(ctx) = borrow.as_mut() {
                            ctx.ui.execute_action(UiAction::ToggleDesktopLyricsAboveTaskbar);
                            ctx.dirty = true;
                        }
                    }
                });
            }
            IDM_TRAY_EXIT => {
                WIN_CTX.with(|cell| {
                    if let Ok(mut borrow) = cell.try_borrow_mut() {
                        if let Some(ctx) = borrow.as_mut() {
                            ctx.force_exit = true;
                        }
                    }
                });
                let _ = DestroyWindow(hwnd);
            }
            _ => {}
        }
    }

    fn dpi_scale_for_hwnd(hwnd: HWND) -> f32 {
        unsafe {
            let dpi = win_compat::get_dpi_for_window(hwnd);
            if dpi > 0 {
                (dpi as f32) / 96.0
            } else {
                1.0
            }
        }
    }

    unsafe fn query_window_monitor_hz(
        hwnd: HWND,
        cached_mon: &mut isize,
        cur_hz: &mut u32,
        cur_phys_size: &mut (u32, u32),
        force: bool,
    ) {
        let hmon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        let hmon_val = hmon.0 as isize;
        if !force && hmon_val == *cached_mon {
            return;
        }
        *cached_mon = hmon_val;
        let mut mi_ex = MONITORINFOEXW::default();
        mi_ex.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
        if GetMonitorInfoW(hmon, &mut mi_ex as *mut MONITORINFOEXW as *mut MONITORINFO).as_bool() {
            let rc = mi_ex.monitorInfo.rcMonitor;
            *cur_phys_size =
                crate::physical_size_from_monitor_rect(rc.left, rc.top, rc.right, rc.bottom);
            let mut dm = DEVMODEW {
                dmSize: std::mem::size_of::<DEVMODEW>() as u16,
                ..Default::default()
            };
            if EnumDisplaySettingsW(
                PCWSTR(mi_ex.szDevice.as_ptr()),
                ENUM_CURRENT_SETTINGS,
                &mut dm,
            )
            .as_bool()
                && (30..=500).contains(&dm.dmDisplayFrequency)
            {
                *cur_hz = dm.dmDisplayFrequency;
            }
        }
    }

    unsafe fn refresh_window_monitor_metrics(hwnd: HWND, ctx: &mut WindowContext, force: bool) {
        query_window_monitor_hz(
            hwnd,
            &mut ctx.cached_hmon,
            &mut ctx.monitor_hz,
            &mut ctx.monitor_phys_size,
            force,
        );
        ctx.ui.current_monitor_hz = ctx.monitor_hz;
        ctx.ui.current_monitor_phys_size = ctx.monitor_phys_size;
    }

    unsafe fn sync_window_geometry_if_needed(
        hwnd: HWND,
        ctx: &mut WindowContext,
        suppress_max_anim: bool,
    ) -> bool {
        if IsIconic(hwnd).as_bool() {
            return false;
        }
        let mut rc = RECT::default();
        if GetClientRect(hwnd, &mut rc).is_err() {
            return false;
        }
        let w_px = (rc.right - rc.left).max(0) as u32;
        let h_px = (rc.bottom - rc.top).max(0) as u32;
        if w_px == 0 || h_px == 0 {
            return false;
        }
        let maximized = IsZoomed(hwnd).as_bool();
        let scale = dpi_scale_for_hwnd(hwnd);
        let cur_rect_dip = query_window_rect_dip(hwnd, scale);
        let prev_max = ctx.ui.is_window_maximized;
        let max_changed = maximized != prev_max;
        let changed = w_px != ctx.renderer.width_px
            || h_px != ctx.renderer.height_px
            || (scale - ctx.renderer.dpi_scale).abs() > 0.005
            || max_changed;
        if changed {
            ctx.ui.is_window_maximized = maximized;
            if max_changed
                && !suppress_max_anim
                && !ctx.suppress_maximize_transition
                && !ctx.ui.is_window_fullscreen
                && !ctx.ui.window_transition.is_kind(
                    crate::window_transition::WindowTransitionKind::RestoreFromMinimize,
                )
            {
                ctx.ui.on_window_maximize_toggled_with_rects(
                    maximized,
                    ctx.last_window_rect_dip,
                    cur_rect_dip,
                );
            }
            ctx.renderer.resize(w_px, h_px, scale);
            ctx.ui.lyrics_view.on_viewport_changed();
            ctx.dirty = true;
        }
        if !ctx.suppress_maximize_transition {
            if let Some(r_dip) = cur_rect_dip {
                ctx.last_window_rect_dip = Some(r_dip);
            }
        }
        changed
    }

    unsafe extern "system" fn wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        match msg {
            windows::Win32::UI::WindowsAndMessaging::WM_DWMSENDICONICTHUMBNAIL => {
                if crate::taskbar_preview::show(hwnd, lparam).is_some() {
                    LRESULT(0)
                } else {
                    DefWindowProcW(hwnd, msg, wparam, lparam)
                }
            }
            windows::Win32::UI::WindowsAndMessaging::WM_DWMSENDICONICLIVEPREVIEWBITMAP => {
                if crate::taskbar_preview::show_live_preview(hwnd).is_some() {
                    LRESULT(0)
                } else {
                    DefWindowProcW(hwnd, msg, wparam, lparam)
                }
            }
            WM_ERASEBKGND => LRESULT(1),

            // Remove OS titlebar & non-client frame completely for custom rounded Liquid Glass window!
            WM_NCCALCSIZE => {
                if wparam.0 != 0 {
                    if IsZoomed(hwnd).as_bool() && !is_ctx_fullscreen() {
                        let params = &mut *(lparam.0 as *mut NCCALCSIZE_PARAMS);
                        let hmon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
                        let mut mi = MONITORINFO {
                            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                            ..Default::default()
                        };
                        if GetMonitorInfoW(hmon, &mut mi).as_bool() {
                            params.rgrc[0] = mi.rcWork;
                        }
                    }
                    return LRESULT(0);
                }
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }

            // The maximise button belongs to the frame only so that Windows shows its snap layouts;
            // from here on the press is an ordinary one.
            WM_NCLBUTTONDOWN | WM_NCLBUTTONDBLCLK if wparam.0 == HTMAXBUTTON as usize => {
                let _ = SetCapture(hwnd);
                let (lx, ly) = screen_lparam_to_dip(hwnd, lparam);
                WIN_CTX.with(|cell| {
                    if let Ok(mut borrow) = cell.try_borrow_mut() {
                        if let Some(ctx) = borrow.as_mut() {
                            ctx.ui.on_mouse_down(lx, ly);
                            ctx.dirty = true;
                        }
                    }
                });
                LRESULT(0)
            }

            // Disable OS caption double-click maximize toggle while borderless fullscreen is active.
            WM_NCLBUTTONDBLCLK => {
                if is_ctx_fullscreen() {
                    return LRESULT(0);
                }
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }

            // Custom frameless resize borders + Immersive Top Drag Bar (`HTCAPTION` outside buttons!)
            WM_NCHITTEST => {
                if is_ctx_fullscreen() {
                    return LRESULT(HTCLIENT as isize);
                }
                let sx = (lparam.0 as i16) as i32;
                let sy = ((lparam.0 >> 16) as i16) as i32;
                let mut pt = POINT { x: sx, y: sy };
                let _ = ScreenToClient(hwnd, &mut pt);
                let mut rc = RECT::default();
                let _ = GetClientRect(hwnd, &mut rc);
                let w_px = (rc.right - rc.left).max(1);
                let h_px = (rc.bottom - rc.top).max(1);
                if pt.x < 0 || pt.y < 0 || pt.x >= w_px || pt.y >= h_px {
                    return DefWindowProcW(hwnd, msg, wparam, lparam);
                }

                let scale = dpi_scale_for_hwnd(hwnd);
                let lx = (pt.x as f32) / scale;
                let ly = (pt.y as f32) / scale;
                let win_w = (w_px as f32) / scale;
                let win_h = (h_px as f32) / scale;

                if !IsZoomed(hwnd).as_bool() {
                    let edge = 6.0f32;
                    let corner = 12.0f32;
                    let on_l = lx < edge;
                    let on_r = lx >= win_w - edge;
                    let on_t = ly < edge;
                    let on_b = ly >= win_h - edge;

                    if (on_t && lx < corner) || (on_l && ly < corner) {
                        return LRESULT(HTTOPLEFT as isize);
                    }
                    if (on_t && lx >= win_w - corner) || (on_r && ly < corner) {
                        return LRESULT(HTTOPRIGHT as isize);
                    }
                    if (on_b && lx < corner) || (on_l && ly >= win_h - corner) {
                        return LRESULT(HTBOTTOMLEFT as isize);
                    }
                    if (on_b && lx >= win_w - corner) || (on_r && ly >= win_h - corner) {
                        return LRESULT(HTBOTTOMRIGHT as isize);
                    }
                    if on_l {
                        return LRESULT(HTLEFT as isize);
                    }
                    if on_r {
                        return LRESULT(HTRIGHT as isize);
                    }
                    if on_t {
                        return LRESULT(HTTOP as isize);
                    }
                    if on_b {
                        return LRESULT(HTBOTTOM as isize);
                    }
                }

                let mut interactive = false;
                let mut in_minimal = false;
                let mut maximize_button = false;
                WIN_CTX.with(|cell| {
                    if let Ok(borrow) = cell.try_borrow() {
                        if let Some(ctx) = borrow.as_ref() {
                            interactive = ctx.ui.is_interactive_at(lx, ly);
                            in_minimal = ctx.ui.minimal_mode;
                            maximize_button = ctx.ui.is_maximize_button_at(lx, ly);
                        }
                    }
                });

                if maximize_button {
                    return LRESULT(HTMAXBUTTON as isize);
                }
                if interactive {
                    return LRESULT(HTCLIENT as isize);
                }
                let drag_h = if in_minimal {
                    42.0
                } else {
                    crate::app_ui::TOP_BAR_GUARD_H
                };
                if ly < drag_h {
                    return LRESULT(HTCAPTION as isize);
                }
                LRESULT(HTCLIENT as isize)
            }

            WM_NCMOUSEMOVE => {
                let sx = (lparam.0 as i16) as i32;
                let sy = ((lparam.0 >> 16) as i16) as i32;
                let mut pt = POINT { x: sx, y: sy };
                let _ = ScreenToClient(hwnd, &mut pt);
                let scale = dpi_scale_for_hwnd(hwnd);
                let lx = (pt.x as f32) / scale;
                let ly = (pt.y as f32) / scale;
                let mut arm_nc_leave = false;
                WIN_CTX.with(|cell| {
                    if let Ok(mut borrow) = cell.try_borrow_mut() {
                        if let Some(ctx) = borrow.as_mut() {
                            if !ctx.nc_mouse_leave_tracked {
                                ctx.nc_mouse_leave_tracked = true;
                                arm_nc_leave = true;
                            }
                            if ((ctx.ui.mouse_pos.0 - lx).abs() > 0.5
                                || (ctx.ui.mouse_pos.1 - ly).abs() > 0.5)
                                && ctx.ui.on_mouse_move(lx, ly)
                            {
                                ctx.dirty = true;
                            }
                        }
                    }
                });
                if arm_nc_leave {
                    let mut tme = TRACKMOUSEEVENT {
                        cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE | TME_NONCLIENT,
                        hwndTrack: hwnd,
                        dwHoverTime: 0,
                    };
                    let _ = TrackMouseEvent(&mut tme);
                }
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }

            WM_MOUSELEAVE_MSG | WM_NCMOUSELEAVE => {
                let mut screen_pt = POINT::default();
                let mut rc = RECT::default();
                let still_inside = GetCursorPos(&mut screen_pt).is_ok()
                    && WindowFromPoint(screen_pt) == hwnd
                    && {
                        let mut client_pt = screen_pt;
                        ScreenToClient(hwnd, &mut client_pt).as_bool()
                            && GetClientRect(hwnd, &mut rc).is_ok()
                            && client_pt.x >= rc.left
                            && client_pt.x < rc.right
                            && client_pt.y >= rc.top
                            && client_pt.y < rc.bottom
                    };
                WIN_CTX.with(|cell| {
                    if let Ok(mut borrow) = cell.try_borrow_mut() {
                        if let Some(ctx) = borrow.as_mut() {
                            if msg == WM_MOUSELEAVE_MSG {
                                ctx.mouse_leave_tracked = false;
                            } else {
                                ctx.nc_mouse_leave_tracked = false;
                            }
                            if !still_inside && ctx.ui.on_mouse_leave() {
                                ctx.dirty = true;
                            }
                        }
                    }
                });
                LRESULT(0)
            }

            WM_SETCURSOR => {
                let hit = (lparam.0 & 0xFFFF) as u32;
                if hit == HTCLIENT {
                    let mut hide_cursor = false;
                    let mut chosen_cursor: Option<HCURSOR> = None;
                    WIN_CTX.with(|cell| {
                        if let Ok(borrow) = cell.try_borrow() {
                            if let Some(ctx) = borrow.as_ref() {
                                hide_cursor = ctx.ui.should_hide_idle_cursor();
                                if !hide_cursor {
                                    let (lx, ly) = ctx.ui.mouse_pos;
                                    let over_text = ctx.ui.is_text_cursor_at(lx, ly);
                                    let over_btn = !over_text && ctx.ui.wants_hand_cursor_at(lx, ly);
                                    let cur = if over_text {
                                        ctx.cursor_ibeam
                                    } else if over_btn {
                                        ctx.cursor_hand
                                    } else {
                                        ctx.cursor_arrow
                                    };
                                    if !cur.is_invalid() {
                                        chosen_cursor = Some(cur);
                                    }
                                }
                            }
                        }
                    });
                    if hide_cursor {
                        let _ = SetCursor(None);
                        return LRESULT(1);
                    }
                    if let Some(cur) = chosen_cursor {
                        let _ = SetCursor(Some(cur));
                        return LRESULT(1);
                    }
                }
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }

            WM_GETMINMAXINFO => {
                let mmi = &mut *(lparam.0 as *mut MINMAXINFO);
                let scale = dpi_scale_for_hwnd(hwnd);
                let mut in_minimal = false;
                WIN_CTX.with(|cell| {
                    if let Ok(borrow) = cell.try_borrow() {
                        if let Some(ctx) = borrow.as_ref() {
                            in_minimal = ctx.ui.minimal_mode;
                        }
                    }
                });
                if in_minimal {
                    let sq = (crate::theme::Theme::MINIMAL_MODE_SIZE * scale).round() as i32;
                    mmi.ptMinTrackSize.x = sq;
                    mmi.ptMinTrackSize.y = sq;
                } else {
                    mmi.ptMinTrackSize.x = (Theme::WINDOW_MIN_WIDTH * scale).round() as i32;
                    mmi.ptMinTrackSize.y = (Theme::WINDOW_MIN_HEIGHT * scale).round() as i32;
                }
                let hmon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
                let mut mi = MONITORINFO {
                    cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                    ..Default::default()
                };
                if GetMonitorInfoW(hmon, &mut mi).as_bool() {
                    if is_ctx_fullscreen() {
                        mmi.ptMaxPosition.x = 0;
                        mmi.ptMaxPosition.y = 0;
                        mmi.ptMaxSize.x =
                            (mi.rcMonitor.right - mi.rcMonitor.left).max(mmi.ptMinTrackSize.x);
                        mmi.ptMaxSize.y =
                            (mi.rcMonitor.bottom - mi.rcMonitor.top).max(mmi.ptMinTrackSize.y);
                    } else {
                        mmi.ptMaxPosition.x = mi.rcWork.left - mi.rcMonitor.left;
                        mmi.ptMaxPosition.y = mi.rcWork.top - mi.rcMonitor.top;
                        mmi.ptMaxSize.x =
                            (mi.rcWork.right - mi.rcWork.left).max(mmi.ptMinTrackSize.x);
                        mmi.ptMaxSize.y =
                            (mi.rcWork.bottom - mi.rcWork.top).max(mmi.ptMinTrackSize.y);
                    }
                }
                LRESULT(0)
            }

            WM_ENTERSIZEMOVE => {
                watchdog::set_modal_sizemove(true);
                WIN_CTX.with(|cell| {
                    if let Ok(mut borrow) = cell.try_borrow_mut() {
                        if let Some(ctx) = borrow.as_mut() {
                            let _ = cancel_pending_minimize_in_ctx(ctx);
                            ctx.in_sizemove = true;
                            ctx.last_modal_render = Instant::now();
                        }
                    }
                });
                let _ = SetTimer(Some(hwnd), SIZEMOVE_TIMER_ID, 15, None);
                LRESULT(0)
            }

            WM_EXITSIZEMOVE => {
                watchdog::set_modal_sizemove(false);
                let _ = KillTimer(Some(hwnd), SIZEMOVE_TIMER_ID);
                WIN_CTX.with(|cell| {
                    if let Ok(mut borrow) = cell.try_borrow_mut() {
                        if let Some(ctx) = borrow.as_mut() {
                            ctx.in_sizemove = false;
                            ctx.force_mon_refresh = true;
                            refresh_window_monitor_metrics(hwnd, ctx, true);
                            let _ = sync_window_geometry_if_needed(hwnd, ctx, false);
                            remember_window_placement(hwnd, ctx);
                            ctx.dirty = true;
                        }
                    }
                });
                let _ = InvalidateRect(Some(hwnd), None, false);
                LRESULT(0)
            }

            WM_ENTERMENULOOP => {
                watchdog::set_modal_menu(true);
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }

            WM_EXITMENULOOP => {
                watchdog::set_modal_menu(false);
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }

            WM_CAPTURECHANGED => {
                release_pointer_capture();
                LRESULT(0)
            }

            WM_CANCELMODE => {
                watchdog::clear_stuck_modal_flags_on_cancel_mode();
                release_pointer_capture();
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }

            WM_SIZING => {
                let _ = InvalidateRect(Some(hwnd), None, false);
                LRESULT(1)
            }

            WM_TIMER => {
                if wparam.0 == IDLE_WAKE_TIMER_ID {
                    let _ = KillTimer(Some(hwnd), IDLE_WAKE_TIMER_ID);
                    WIN_CTX.with(|cell| {
                        if let Ok(mut borrow) = cell.try_borrow_mut() {
                            if let Some(ctx) = borrow.as_mut() {
                                ctx.dirty = true;
                            }
                        }
                    });
                } else if wparam.0 == TRAY_TOOLTIP_FLUSH_TIMER_ID {
                    let _ = KillTimer(Some(hwnd), TRAY_TOOLTIP_FLUSH_TIMER_ID);
                    WIN_CTX.with(|cell| {
                        if let Ok(mut borrow) = cell.try_borrow_mut() {
                            if let Some(ctx) = borrow.as_mut() {
                                ctx.tray_tooltip_timer_armed = false;
                            }
                        }
                    });
                    apply_tray_tooltip_update(hwnd);
                } else if wparam.0 == TRAY_REGISTER_RETRY_TIMER_ID {
                    let _ = KillTimer(Some(hwnd), TRAY_REGISTER_RETRY_TIMER_ID);
                    let mut retry_info: Option<(LoadedTrayIcon, TrayActiveProfile, String)> = None;
                    WIN_CTX.with(|cell| {
                        if let Ok(mut borrow) = cell.try_borrow_mut() {
                            if let Some(ctx) = borrow.as_mut() {
                                ctx.tray_retry.mark_timer_fired();
                                if !ctx.tray_added {
                                    let tip = crate::format_tray_tooltip(&ctx.ui.smtc.title);
                                    retry_info = Some((ctx.tray_icon, ctx.tray_profile, tip));
                                }
                            }
                        }
                    });
                    if let Some((icon, current_profile, tip)) = retry_info {
                        let (outcome, active_icon, active_profile) =
                            ensure_tray_icon_registered(hwnd, icon, &tip, current_profile);
                        let ok = outcome.is_ready();
                        let applied_at = Instant::now();
                        WIN_CTX.with(|cell| {
                            if let Ok(mut borrow) = cell.try_borrow_mut() {
                                if let Some(ctx) = borrow.as_mut() {
                                    if ctx.tray_icon.handle.0 != active_icon.handle.0 {
                                        ctx.tray_icon.destroy_if_owned();
                                    }
                                    ctx.tray_icon = active_icon;
                                    ctx.tray_profile = active_profile;
                                    ctx.tray_added = ok;
                                    if ok {
                                        ctx.tray_retry.reset();
                                        ctx.tray_tooltip_gate.record_applied(tip, applied_at);
                                    }
                                }
                            }
                        });
                        if !ok {
                            schedule_tray_register_retry(hwnd);
                        }
                    }
                } else if wparam.0 == SIZEMOVE_TIMER_ID
                    && !IsIconic(hwnd).as_bool()
                    && IsWindowVisible(hwnd).as_bool()
                {
                    WIN_CTX.with(|cell| {
                        if let Ok(mut borrow) = cell.try_borrow_mut() {
                            if let Some(ctx) = borrow.as_mut() {
                                if ctx.in_sizemove {
                                    let _ = sync_window_geometry_if_needed(hwnd, ctx, false);
                                    {
                                        let _busy = watchdog::begin_ui_busy(UiStage::Drain, msg);
                                        if ctx.ui.drain_messages(&mut ctx.renderer) { settings::refresh(); }
                                    }
                                    if (ctx.dirty || ctx.ui.needs_continuous_animation())
                                        && ctx.last_modal_render.elapsed()
                                            >= std::time::Duration::from_millis(12)
                                    {
                                        let dt = ctx
                                            .last_modal_render
                                            .elapsed()
                                            .as_secs_f32()
                                            .clamp(0.002, 0.05);
                                        ctx.last_modal_render = Instant::now();
                                        {
                                            let _busy =
                                                watchdog::begin_ui_busy(UiStage::Render, msg);
                                            ctx.ui.step_and_render_ex(&mut ctx.renderer, dt, true);
                                        }
                                        ctx.dirty = false;
                                    }
                                }
                            }
                        }
                    });
                }
                LRESULT(0)
            }

            WM_SYSCOMMAND => {
                let cmd = crate::window_transition::syscommand_code(wparam.0);
                // There is no menu bar: Alt or F10 alone would only eat the next key press, and
                // Alt with a letter beep. Alt+Space still opens the window menu.
                if cmd == SC_KEYMENU as usize && lparam.0 != b' ' as isize {
                    return LRESULT(0);
                }
                if cmd == crate::window_transition::SC_MINIMIZE_CMD {
                    let mut intercept_for_anim = false;
                    WIN_CTX.with(|cell| {
                        if let Ok(mut borrow) = cell.try_borrow_mut() {
                            if let Some(ctx) = borrow.as_mut() {
                                let already_iconic = IsIconic(hwnd).as_bool()
                                    || !IsWindowVisible(hwnd).as_bool();
                                let decision = ctx.ui.handle_syscommand_minimize(
                                    ctx.bypass_minimize_intercept,
                                    already_iconic,
                                    ctx.renderer.supports_dcomp_window_transitions(),
                                );
                                match decision {
                                    crate::window_transition::MinimizeCommandDecision::AnimateDeferred => {
                                        if let Some(sample) = ctx.ui.window_transition.current_sample() {
                                            ctx.renderer.apply_window_transition_dcomp(sample, true);
                                        }
                                        ctx.dirty = true;
                                        intercept_for_anim = true;
                                    }
                                    crate::window_transition::MinimizeCommandDecision::SwallowDuplicate => {
                                        intercept_for_anim = true;
                                    }
                                    crate::window_transition::MinimizeCommandDecision::CommitOsImmediately => {
                                        if ctx.ui.window_transition.take_needs_dcomp_reset() {
                                            ctx.renderer.clear_window_transition_dcomp();
                                        }
                                    }
                                }
                            }
                        }
                    });
                    if intercept_for_anim {
                        return LRESULT(0);
                    }
                    return DefWindowProcW(hwnd, msg, wparam, lparam);
                } else if cmd == crate::window_transition::SC_RESTORE_CMD {
                    WIN_CTX.with(|cell| {
                        if let Ok(mut borrow) = cell.try_borrow_mut() {
                            if let Some(ctx) = borrow.as_mut() {
                                if !cancel_pending_minimize_in_ctx(ctx)
                                    && (IsIconic(hwnd).as_bool() || was_minimized(ctx))
                                {
                                    // Pre-arm RestoreFromMinimize BEFORE DefWindowProcW unhides the HWND
                                    // so frame 0 is already at opacity 0.0 (zero 1-frame full-opacity flash).
                                    arm_restore_from_minimize_in_ctx(ctx);
                                }
                            }
                        }
                    });
                    return DefWindowProcW(hwnd, msg, wparam, lparam);
                } else if cmd == crate::window_transition::SC_MAXIMIZE_CMD
                    || cmd == crate::window_transition::SC_CLOSE_CMD
                {
                    WIN_CTX.with(|cell| {
                        if let Ok(mut borrow) = cell.try_borrow_mut() {
                            if let Some(ctx) = borrow.as_mut() {
                                let _ = cancel_pending_minimize_in_ctx(ctx);
                            }
                        }
                    });
                    return DefWindowProcW(hwnd, msg, wparam, lparam);
                }
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }

            WM_SHOWWINDOW => {
                if wparam.0 != 0 {
                    WIN_CTX.with(|cell| {
                        if let Ok(mut borrow) = cell.try_borrow_mut() {
                            if let Some(ctx) = borrow.as_mut() {
                                if !cancel_pending_minimize_in_ctx(ctx)
                                    && was_minimized(ctx)
                                    && !ctx.ui.window_transition.is_kind(
                                        crate::window_transition::WindowTransitionKind::RestoreFromMinimize,
                                    )
                                {
                                    arm_restore_from_minimize_in_ctx(ctx);
                                }
                            }
                        }
                    });
                }
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }

            WM_SIZE => {
                let w_px = (lparam.0 as u32) & 0xFFFF;
                let h_px = ((lparam.0 as u32) >> 16) & 0xFFFF;
                let iconic =
                    wparam.0 == (SIZE_MINIMIZED as usize) || IsIconic(hwnd).as_bool();
                if iconic {
                    WIN_CTX.with(|cell| {
                        if let Ok(mut borrow) = cell.try_borrow_mut() {
                            if let Some(ctx) = borrow.as_mut() {
                                let was_min = ctx.ui.is_window_minimized;
                                ctx.ui.finish_os_minimize_commit();
                                if ctx.ui.window_transition.take_needs_dcomp_reset() {
                                    ctx.renderer.clear_window_transition_dcomp();
                                }
                                ctx.ui.pause_motion_art_for_minimize();
                                if !was_min
                                    && (ctx.ui.is_aggressive_memory_trim_enabled()
                                        || ctx.ui.has_pending_heavy_mem_trim())
                                {
                                    ctx.ui.run_heavy_memory_trim_on_minimize(&mut ctx.renderer);
                                }
                                ctx.dirty = true;
                            }
                        }
                    });
                } else if w_px > 0 && h_px > 0 {
                    WIN_CTX.with(|cell| {
                        if let Ok(mut borrow) = cell.try_borrow_mut() {
                            if let Some(ctx) = borrow.as_mut() {
                                let was_min = was_minimized(ctx);
                                ctx.ui.resume_from_minimize();
                                if was_min
                                    && !ctx.ui.window_transition.is_kind(
                                        crate::window_transition::WindowTransitionKind::RestoreFromMinimize,
                                    )
                                {
                                    arm_restore_from_minimize_in_ctx(ctx);
                                }
                                let _ = sync_window_geometry_if_needed(hwnd, ctx, was_min);
                                // Real-time live layout + non-blocking D2D/DComp present during resize/restore!
                                let dt = ctx
                                    .last_modal_render
                                    .elapsed()
                                    .as_secs_f32()
                                    .clamp(0.001, 0.033);
                                ctx.last_modal_render = Instant::now();
                                {
                                    let _busy = watchdog::begin_ui_busy(UiStage::Drain, msg);
                                    if ctx.ui.drain_messages(&mut ctx.renderer) { settings::refresh(); }
                                }
                                {
                                    let _busy = watchdog::begin_ui_busy(UiStage::Render, msg);
                                    ctx.ui.step_and_render_ex(&mut ctx.renderer, dt, true);
                                }
                                ctx.dirty = false;
                            }
                        }
                    });
                }
                LRESULT(0)
            }

            WM_WINDOWPOSCHANGED => {
                let res = DefWindowProcW(hwnd, msg, wparam, lparam);
                if !IsIconic(hwnd).as_bool() && IsWindowVisible(hwnd).as_bool() {
                    WIN_CTX.with(|cell| {
                        if let Ok(mut borrow) = cell.try_borrow_mut() {
                            if let Some(ctx) = borrow.as_mut() {
                                if sync_window_geometry_if_needed(hwnd, ctx, false) {
                                    ctx.dirty = true;
                                }
                                remember_window_placement(hwnd, ctx);
                            }
                        }
                    });
                }
                res
            }

            WM_WTSSESSION_CHANGE => {
                update_screen(hwnd, |screen| screen.on_session_change(wparam.0));
                LRESULT(0)
            }

            WM_POWERBROADCAST => {
                if let Some(status) = win_compat::session_display_status(wparam, lparam) {
                    update_screen(hwnd, |screen| screen.on_display_status(status));
                }
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }

            WM_DEVICECHANGE => {
                if let Some(change) = win_compat::drive_change(wparam, lparam) {
                    if change == win_compat::DriveChange::Leaving {
                        crate::local_media::stop_watcher();
                    }
                    WIN_CTX.with(|cell| {
                        if let Ok(mut borrow) = cell.try_borrow_mut() {
                            match (borrow.as_mut(), change) {
                                (Some(ctx), win_compat::DriveChange::Leaving) => ctx.ui.release_drive(),
                                (Some(ctx), win_compat::DriveChange::Added(mask)) => {
                                    ctx.ui.on_drives_added(mask);
                                }
                                (None, _) => {}
                            }
                        }
                    });
                }
                LRESULT(1)
            }

            WM_DISPLAYCHANGE => {
                let in_fs = is_ctx_fullscreen();
                if in_fs || IsZoomed(hwnd).as_bool() {
                    let hmon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
                    let mut mi = MONITORINFO {
                        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                        ..Default::default()
                    };
                    if GetMonitorInfoW(hmon, &mut mi).as_bool() {
                        let rc = if in_fs { mi.rcMonitor } else { mi.rcWork };
                        let _ = SetWindowPos(
                            hwnd,
                            if in_fs { Some(HWND_TOP) } else { None },
                            rc.left,
                            rc.top,
                            rc.right - rc.left,
                            rc.bottom - rc.top,
                            if in_fs {
                                SWP_NOACTIVATE | SWP_NOOWNERZORDER | SWP_FRAMECHANGED
                            } else {
                                SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED
                            },
                        );
                    }
                }
                WIN_CTX.with(|cell| {
                    if let Ok(mut borrow) = cell.try_borrow_mut() {
                        if let Some(ctx) = borrow.as_mut() {
                            ctx.force_mon_refresh = true;
                            refresh_window_monitor_metrics(hwnd, ctx, true);
                            let _ = sync_window_geometry_if_needed(hwnd, ctx, false);
                            ctx.ui.lyrics_view.on_viewport_changed();
                            ctx.dirty = true;
                        }
                    }
                });
                let _ = InvalidateRect(Some(hwnd), None, false);
                LRESULT(0)
            }

            WM_ACTIVATE => {
                let deactivated = (wparam.0 & 0xFFFF) == 0;
                WIN_CTX.with(|cell| {
                    if let Ok(mut borrow) = cell.try_borrow_mut() {
                        if let Some(ctx) = borrow.as_mut() {
                            ctx.ui.is_window_focused = !deactivated;
                            if !deactivated {
                                // Only a window in sight is activated, should the unlock message get lost.
                                update_screen(hwnd, |screen| *screen = crate::SessionScreen::default());
                                // Cancel-on-activate safety: abort any in-flight deferred minimize
                                // glide-out immediately so the window stays visible & responsive!
                                let _ = cancel_pending_minimize_in_ctx(ctx);
                            } else {
                                ctx.ui.on_window_focus_lost();
                                // P1-6: Restrict heavy SetProcessWorkingSetSize / IDXGIDevice3::Trim()
                                // to minimized state; visible unfocused windows (e.g. second-monitor
                                // Lyrics) only run zero-stall lightweight cache shrink!
                                if IsIconic(hwnd).as_bool() {
                                    if ctx.ui.is_aggressive_memory_trim_enabled()
                                        || ctx.ui.has_pending_heavy_mem_trim()
                                    {
                                        ctx.ui.run_heavy_memory_trim_on_minimize(&mut ctx.renderer);
                                    }
                                } else if ctx.ui.is_aggressive_memory_trim_enabled() {
                                    ctx.ui.run_lightweight_memory_trim(&mut ctx.renderer);
                                }
                            }
                            ctx.dirty = true;
                        }
                    }
                });
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }

            WM_DPICHANGED => {
                let in_fs = is_ctx_fullscreen();
                if in_fs || IsZoomed(hwnd).as_bool() {
                    let hmon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
                    let mut mi = MONITORINFO {
                        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                        ..Default::default()
                    };
                    if GetMonitorInfoW(hmon, &mut mi).as_bool() {
                        let rc = if in_fs { mi.rcMonitor } else { mi.rcWork };
                        let _ = SetWindowPos(
                            hwnd,
                            if in_fs { Some(HWND_TOP) } else { None },
                            rc.left,
                            rc.top,
                            rc.right - rc.left,
                            rc.bottom - rc.top,
                            if in_fs {
                                SWP_NOACTIVATE | SWP_NOOWNERZORDER | SWP_FRAMECHANGED
                            } else {
                                SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED
                            },
                        );
                    }
                } else {
                    let suggested = &*(lparam.0 as *const RECT);
                    let _ = windows::Win32::UI::WindowsAndMessaging::SetWindowPos(
                        hwnd,
                        None,
                        suggested.left,
                        suggested.top,
                        suggested.right - suggested.left,
                        suggested.bottom - suggested.top,
                        windows::Win32::UI::WindowsAndMessaging::SWP_NOZORDER
                            | windows::Win32::UI::WindowsAndMessaging::SWP_NOACTIVATE,
                    );
                }
                WIN_CTX.with(|cell| {
                    if let Ok(mut borrow) = cell.try_borrow_mut() {
                        if let Some(ctx) = borrow.as_mut() {
                            ctx.force_mon_refresh = true;
                            refresh_window_monitor_metrics(hwnd, ctx, true);
                            let _ = sync_window_geometry_if_needed(hwnd, ctx, false);
                            ctx.ui.lyrics_view.on_viewport_changed();
                            ctx.dirty = true;
                        }
                    }
                });
                LRESULT(0)
            }

            WM_PAINT => {
                let _ = ValidateRect(Some(hwnd), None);
                if !IsIconic(hwnd).as_bool() && IsWindowVisible(hwnd).as_bool() {
                    WIN_CTX.with(|cell| {
                        if let Ok(mut borrow) = cell.try_borrow_mut() {
                            if let Some(ctx) = borrow.as_mut() {
                                let _ = sync_window_geometry_if_needed(hwnd, ctx, false);
                                // WM_SIZE has already drawn the new size, and the timer keeps animations going.
                                if ctx.in_sizemove && ctx.dirty {
                                    let dt = ctx
                                        .last_modal_render
                                        .elapsed()
                                        .as_secs_f32()
                                        .clamp(0.001, 0.033);
                                    ctx.last_modal_render = Instant::now();
                                    {
                                        let _busy = watchdog::begin_ui_busy(UiStage::Drain, msg);
                                        if ctx.ui.drain_messages(&mut ctx.renderer) { settings::refresh(); }
                                    }
                                    {
                                        let _busy = watchdog::begin_ui_busy(UiStage::Render, msg);
                                        ctx.ui.step_and_render_ex(&mut ctx.renderer, dt, true);
                                    }
                                    ctx.dirty = false;
                                } else if !ctx.in_sizemove {
                                    ctx.dirty = true;
                                }
                            }
                        }
                    });
                }
                LRESULT(0)
            }

            WM_MOUSEMOVE => {
                let px = (lparam.0 as i16) as f32;
                let py = ((lparam.0 >> 16) as i16) as f32;
                let scale = dpi_scale_for_hwnd(hwnd);
                let lx = px / scale;
                let ly = py / scale;
                let mut arm_leave = false;
                WIN_CTX.with(|cell| {
                    if let Ok(mut borrow) = cell.try_borrow_mut() {
                        if let Some(ctx) = borrow.as_mut() {
                            if !ctx.mouse_leave_tracked {
                                ctx.mouse_leave_tracked = true;
                                arm_leave = true;
                            }
                            let move_eps = if ctx.ui.active_drag.is_some() {
                                0.05
                            } else {
                                0.5
                            };
                            if (ctx.ui.mouse_pos.0 - lx).abs() > move_eps
                                || (ctx.ui.mouse_pos.1 - ly).abs() > move_eps
                            {
                                if ctx.ui.on_mouse_move(lx, ly) {
                                    ctx.dirty = true;
                                }
                            }
                        }
                    }
                });
                if arm_leave {
                    let mut tme = TRACKMOUSEEVENT {
                        cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE,
                        hwndTrack: hwnd,
                        dwHoverTime: 0,
                    };
                    let _ = TrackMouseEvent(&mut tme);
                }
                LRESULT(0)
            }

            WM_LBUTTONDOWN => {
                let _ = SetCapture(hwnd);
                let px = (lparam.0 as i16) as f32;
                let py = ((lparam.0 >> 16) as i16) as f32;
                let scale = dpi_scale_for_hwnd(hwnd);
                WIN_CTX.with(|cell| {
                    if let Ok(mut borrow) = cell.try_borrow_mut() {
                        if let Some(ctx) = borrow.as_mut() {
                            let _ = cancel_pending_minimize_in_ctx(ctx);
                            ctx.ui.on_mouse_down(px / scale, py / scale);
                            ctx.dirty = true;
                        }
                    }
                });
                sync_ime(hwnd);
                LRESULT(0)
            }

            WM_LBUTTONUP => {
                let px = (lparam.0 as i16) as f32;
                let py = ((lparam.0 >> 16) as i16) as f32;
                let scale = dpi_scale_for_hwnd(hwnd);
                WIN_CTX.with(|cell| {
                    if let Ok(mut borrow) = cell.try_borrow_mut() {
                        if let Some(ctx) = borrow.as_mut() {
                            // A press that began elsewhere, or was cancelled, is no click.
                            if ctx.ui.mouse_down {
                                ctx.ui.on_mouse_up(px / scale, py / scale);
                                ctx.dirty = true;
                            }
                        }
                    }
                });
                // After `on_mouse_up`: releasing sends WM_CAPTURECHANGED, which drops the drag.
                let _ = ReleaseCapture();
                sync_ime(hwnd);
                LRESULT(0)
            }

            // As on the Mac, the menu does not wait until the button is let go.
            WM_RBUTTONUP => LRESULT(0),
            WM_RBUTTONDOWN => {
                let px = (lparam.0 as i16) as f32;
                let py = ((lparam.0 >> 16) as i16) as f32;
                let scale = dpi_scale_for_hwnd(hwnd);
                WIN_CTX.with(|cell| {
                    if let Ok(mut borrow) = cell.try_borrow_mut() {
                        if let Some(ctx) = borrow.as_mut() {
                            if ctx.ui.on_right_click(px / scale, py / scale) {
                                ctx.dirty = true;
                            }
                        }
                    }
                });
                LRESULT(0)
            }

            WM_XBUTTONUP => {
                let back = crate::is_xbutton1_wparam(wparam.0);
                if back || crate::is_xbutton2_wparam(wparam.0) {
                    WIN_CTX.with(|cell| {
                        if let Ok(mut borrow) = cell.try_borrow_mut() {
                            if let Some(ctx) = borrow.as_mut() {
                                let went = if back {
                                    ctx.ui.trigger_back_navigation()
                                } else {
                                    ctx.ui.trigger_forward_navigation()
                                };
                                if went {
                                    ctx.ui.note_user_interaction();
                                    ctx.dirty = true;
                                }
                            }
                        }
                    });
                    return LRESULT(1);
                }
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }

            WM_MOUSEWHEEL | WM_MOUSEHWHEEL => {
                const MK_SHIFT: usize = 0x04;
                const MK_CONTROL: usize = 0x08;
                let delta = f32::from((wparam.0 >> 16) as i16) / 120.0;
                if wparam.0 & MK_CONTROL != 0 {
                    // Ctrl+wheel and touchpad pinches mean zoom, not scrolling.
                    return LRESULT(0);
                }
                let sideways = msg == WM_MOUSEHWHEEL;
                let (lx, ly) = screen_lparam_to_dip(hwnd, lparam);
                WIN_CTX.with(|cell| {
                    if let Ok(mut borrow) = cell.try_borrow_mut() {
                        if let Some(ctx) = borrow.as_mut() {
                            if ctx.ui.mouse_pos.0 < -9000.0 {
                                // The window has just come up under a resting pointer.
                                ctx.ui.on_mouse_move(lx, ly);
                            }
                            let mut used = false;
                            if sideways {
                                used = ctx.ui.on_wheel_h(delta, lx, ly);
                            } else if wparam.0 & MK_SHIFT != 0 {
                                used = ctx.ui.on_wheel_h(-delta, lx, ly);
                            }
                            if !used && !sideways {
                                ctx.ui.on_wheel(delta);
                                used = true;
                            }
                            ctx.dirty |= used;
                        }
                    }
                });
                LRESULT(0)
            }

            touch::WM_GESTURE => {
                let Some(pan) = touch::read_pan(lparam) else {
                    return DefWindowProcW(hwnd, msg, wparam, lparam);
                };
                let (x, y) = screen_to_dip(hwnd, pan.x, pan.y);
                WIN_CTX.with(|cell| {
                    if let Ok(mut borrow) = cell.try_borrow_mut() {
                        if let Some(ctx) = borrow.as_mut() {
                            let last = ctx.pan_y.take().filter(|_| !pan.begins);
                            if let Some(last) = last {
                                ctx.ui.on_pan(y - last, x, y);
                                ctx.dirty = true;
                            }
                            ctx.pan_y = (!pan.ends).then_some(y);
                        }
                    }
                });
                LRESULT(0)
            }

            WM_IME_STARTCOMPOSITION => {
                let scale = dpi_scale_for_hwnd(hwnd);
                let mut ime_pt = None;
                WIN_CTX.with(|cell| {
                    if let Ok(borrow) = cell.try_borrow() {
                        if let Some(ctx) = borrow.as_ref() {
                            ime_pt = ctx
                                .ui
                                .local_playlist_ime_anchor()
                                .or_else(|| Some(ctx.ui.ime_caret_point()));
                        }
                    }
                });
                if let Some((ix, iy)) = ime_pt {
                    set_ime_position(hwnd, ix * scale, iy * scale);
                }
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }

            WM_SYSKEYDOWN => {
                let vk = wparam.0 as u16;
                let alt_down = (lparam.0 & (1 << 29)) != 0;
                let is_repeat = (lparam.0 & (1 << 30)) != 0;
                let ctrl = (GetKeyState(VK_CONTROL.0 as i32) as u16 & 0x8000) != 0;
                let shift = (GetKeyState(VK_SHIFT.0 as i32) as u16 & 0x8000) != 0;
                let win_down = ((GetKeyState(VK_LWIN.0 as i32) | GetKeyState(VK_RWIN.0 as i32))
                    as u16
                    & 0x8000)
                    != 0;
                let mut recorded_hotkey = false;
                WIN_CTX.with(|cell| {
                    if let Ok(mut borrow) = cell.try_borrow_mut() {
                        if let Some(ctx) = borrow.as_mut() {
                            let _ = cancel_pending_minimize_in_ctx(ctx);
                            if ctx.ui.recording_global_hotkey.is_some() {
                                if !is_repeat {
                                    ctx.ui.handle_global_hotkey_record_key(
                                        vk, ctrl, alt_down, shift, win_down,
                                    );
                                    ctx.ui.note_user_interaction();
                                    ctx.dirty = true;
                                }
                                recorded_hotkey = true;
                            }
                        }
                    }
                });
                if recorded_hotkey {
                    return LRESULT(0);
                }
                if crate::is_alt_enter_fullscreen_shortcut(vk, alt_down, ctrl, shift) {
                    if !is_repeat {
                        WIN_CTX.with(|cell| {
                            if let Ok(mut borrow) = cell.try_borrow_mut() {
                                if let Some(ctx) = borrow.as_mut() {
                                    if ctx.ui.toggle_fullscreen_from_shortcut() {
                                        ctx.ui.note_user_interaction();
                                        ctx.dirty = true;
                                    }
                                }
                            }
                        });
                    }
                    // Swallow Alt+Enter unconditionally so Windows does NOT beep.
                    return LRESULT(0);
                }
                if crate::is_alt_left_back_shortcut(vk, alt_down, ctrl, shift) {
                    WIN_CTX.with(|cell| {
                        if let Ok(mut borrow) = cell.try_borrow_mut() {
                            if let Some(ctx) = borrow.as_mut() {
                                if ctx.ui.trigger_back_navigation() {
                                    ctx.ui.note_user_interaction();
                                    ctx.dirty = true;
                                }
                            }
                        }
                    });
                    return LRESULT(0);
                }
                let mut handled = false;
                WIN_CTX.with(|cell| {
                    if let Ok(mut borrow) = cell.try_borrow_mut() {
                        if let Some(ctx) = borrow.as_mut() {
                            // Shift+F10, the other menu key, arrives here too.
                            handled = if vk == VK_F10.0 {
                                ctx.ui.on_focus_key(vk, ctrl, alt_down, shift, is_repeat)
                            } else {
                                ctx.ui.on_app_shortcut(vk, ctrl, alt_down, shift, is_repeat)
                            };
                            if handled {
                                ctx.ui.note_user_interaction();
                                ctx.dirty = true;
                            }
                        }
                    }
                });
                if handled {
                    return LRESULT(0);
                }
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }

            WM_SYSCHAR => {
                let cu = wparam.0 as u16;
                let alt_down = (lparam.0 & (1 << 29)) != 0;
                if cu == VK_RETURN.0 && alt_down {
                    // Suppress DefWindowProcW's default menu beep on Alt+Enter!
                    return LRESULT(0);
                }
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }

            WM_KEYDOWN => {
                let vk = wparam.0 as u16;
                let is_repeat = (lparam.0 & (1 << 30)) != 0;
                let ctrl = (GetKeyState(VK_CONTROL.0 as i32) as u16 & 0x8000) != 0;
                let shift = (GetKeyState(VK_SHIFT.0 as i32) as u16 & 0x8000) != 0;
                let alt = (GetKeyState(VK_MENU.0 as i32) as u16 & 0x8000) != 0
                    || (lparam.0 & (1 << 29)) != 0;
                let win_down = ((GetKeyState(VK_LWIN.0 as i32) | GetKeyState(VK_RWIN.0 as i32))
                    as u16
                    & 0x8000)
                    != 0;
                // A recorded hotkey keeps the raw state; shortcuts must not react to AltGr.
                let (raw_ctrl, raw_alt) = (ctrl, alt);
                let (ctrl, alt) = pressed_shortcut_modifiers();
                let mut handled = false;
                let mut suppress_default = false;
                let mut clip_to_write: Option<String> = None;

                WIN_CTX.with(|cell| {
                    if let Ok(mut borrow) = cell.try_borrow_mut() {
                        if let Some(ctx) = borrow.as_mut() {
                            let _ = cancel_pending_minimize_in_ctx(ctx);
                            if ctx.ui.recording_global_hotkey.is_some() {
                                suppress_default = true;
                                if !is_repeat {
                                    handled = ctx.ui.handle_global_hotkey_record_key(
                                        vk, raw_ctrl, raw_alt, shift, win_down,
                                    );
                                }
                            } else if vk == VK_ESCAPE.0 {
                                handled = ctx.ui.handle_escape_key();
                            } else if !ctrl && !alt && ctx.ui.on_menu_key_down(vk) {
                                handled = true;
                            } else if ctx.ui.local_playlist_dialog.is_some()
                                && !(ctrl && vk == b'V' as u16)
                            {
                                // Text reaches the dialog through WM_CHAR; only editing keys
                                // work here, app shortcuts stay off.
                                (handled, clip_to_write) = ctx.ui.on_text_key_down(vk, ctrl, shift);
                            } else if crate::is_f11_fullscreen_shortcut(vk, alt, ctrl, shift)
                                || crate::is_alt_enter_fullscreen_shortcut(vk, alt, ctrl, shift)
                            {
                                suppress_default = true;
                                if !is_repeat && ctx.ui.toggle_fullscreen_from_shortcut() {
                                    handled = true;
                                }
                            } else if crate::is_alt_left_back_shortcut(vk, alt, ctrl, shift) {
                                suppress_default = true;
                                if ctx.ui.trigger_back_navigation() {
                                    handled = true;
                                }
                            } else if ctrl && vk == b'M' as u16 {
                                ctx.ui.execute_action(UiAction::ToggleMinimalMode);
                                handled = true;
                            } else if ctx.ui.on_bili_video_key_down(vk, ctrl, alt, shift, is_repeat) {
                                suppress_default = true;
                                handled = true;
                            } else if ctx.ui.on_playback_shortcut(vk, ctrl, alt, shift, is_repeat)
                                || ctx.ui.on_app_shortcut(vk, ctrl, alt, shift, is_repeat)
                            {
                                handled = true;
                            } else if ctx.ui.on_local_music_key(vk, ctrl, alt, shift) {
                                handled = true;
                            } else if !ctx.ui.search_focused
                                && !ctx.ui.key_focus_visible()
                                && !ctx.ui.show_settings_overlay
                                && !ctx.ui.show_lyrics_overlay
                                && ((ctx.ui.route == PageRoute::LibAlbums
                                    && ctx.ui.albums_cover_flow)
                                    || (ctx.ui.route == PageRoute::LibPlaylists
                                        && ctx.ui.playlists_cover_flow))
                                && (vk == 0x25 || vk == 0x27 || vk == 0x0D)
                            {
                                // Left (0x25), Right (0x27), Enter (0x0D) navigation in Cover Flow Easter Egg!
                                handled = ctx.ui.on_cover_flow_key(vk);
                            } else if ctrl && !shift && vk == b'F' as u16 {
                                ctx.ui.search_from_shortcut();
                                handled = true;
                            } else if ctrl && vk == VK_OEM_COMMA.0 {
                                ctx.ui.settings_from_shortcut();
                                handled = true;
                            } else if ctrl && vk == b'V' as u16 {
                                if let Some(txt) = read_clip_quick() {
                                    if ctx.ui.on_paste_text(&txt) {
                                        handled = true;
                                    }
                                }
                            } else if vk == VK_F5.0 && !ctrl && !alt && !shift {
                                if !is_repeat {
                                    handled = ctx.ui.on_key_down(vk);
                                }
                            } else {
                                let (k_ok, clip_opt) = ctx.ui.on_text_key_down(vk, ctrl, shift);
                                if k_ok {
                                    handled = true;
                                    clip_to_write = clip_opt;
                                } else {
                                    handled =
                                        ctx.ui.on_focus_key(vk, ctrl, alt, shift, is_repeat);
                                }
                            }
                            if handled {
                                ctx.ui.note_user_interaction();
                                ctx.dirty = true;
                            }
                        }
                    }
                });

                if let Some(txt) = clip_to_write {
                    write_clip_quick(&txt);
                }
                sync_ime(hwnd);

                if handled || suppress_default {
                    LRESULT(0)
                } else {
                    DefWindowProcW(hwnd, msg, wparam, lparam)
                }
            }

            WM_KEYUP | WM_SYSKEYUP => {
                let vk = wparam.0 as u16;
                let mut handled = false;
                WIN_CTX.with(|cell| {
                    if let Ok(mut borrow) = cell.try_borrow_mut() {
                        if let Some(ctx) = borrow.as_mut() {
                            if ctx.ui.on_key_up(vk) {
                                ctx.ui.note_user_interaction();
                                ctx.dirty = true;
                                handled = true;
                            }
                        }
                    }
                });
                if handled {
                    LRESULT(0)
                } else {
                    DefWindowProcW(hwnd, msg, wparam, lparam)
                }
            }

            WM_CHAR => {
                let cu = wparam.0 as u16;
                let is_repeat = (lparam.0 & (1 << 30)) != 0;
                let ctrl = GetKeyState(VK_CONTROL.0 as i32) < 0;
                let alt = GetKeyState(VK_MENU.0 as i32) < 0;
                if !crate::is_typed_char(cu, ctrl, alt) {
                    return LRESULT(0);
                }
                WIN_CTX.with(|cell| {
                    if let Ok(mut borrow) = cell.try_borrow_mut() {
                        if let Some(ctx) = borrow.as_mut() {
                            if (0xD800..=0xDBFF).contains(&cu) {
                                ctx.high_surrogate = Some(cu);
                                return;
                            }
                            let decoded_char = if let Some(hi) = ctx.high_surrogate.take() {
                                char::decode_utf16([hi, cu]).next().and_then(|r| r.ok())
                            } else {
                                char::from_u32(cu as u32)
                            };
                            if let Some(ch) = decoded_char {
                                if is_repeat
                                    && !crate::repeat_may_type(ch, ctx.ui.text_input_active())
                                {
                                    return;
                                }
                                if ctx.ui.on_char_input(ch) {
                                    ctx.dirty = true;
                                }
                            }
                        }
                    }
                });
                sync_ime(hwnd);
                LRESULT(0)
            }

            // The main loop drains the queue after any message and redraws if that changed something.
            WM_APP_AUDIO_WAKE if wparam.0 == audio_viz::WAKE_DRAIN_ONLY => LRESULT(0),

            WM_APP_AUDIO_WAKE => {
                WIN_CTX.with(|cell| {
                    if let Ok(mut borrow) = cell.try_borrow_mut() {
                        if let Some(ctx) = borrow.as_mut() {
                            ctx.dirty = true;
                        }
                    }
                });
                LRESULT(0)
            }

            WM_APP_SYNC_MINIMAL_WINDOW => {
                let mut action: Option<(bool, Option<(i32, i32, i32, i32, bool)>)> = None;
                WIN_CTX.with(|cell| {
                    if let Ok(mut borrow) = cell.try_borrow_mut() {
                        if let Some(ctx) = borrow.as_mut() {
                            let _ = cancel_pending_minimize_in_ctx(ctx);
                            ctx.suppress_maximize_transition = true;
                            let enter = ctx.ui.minimal_mode;
                            if enter {
                                if ctx.saved_normal_window.is_none() {
                                    let was_max = IsZoomed(hwnd).as_bool();
                                    let mut wp = WINDOWPLACEMENT {
                                        length: std::mem::size_of::<WINDOWPLACEMENT>() as u32,
                                        ..Default::default()
                                    };
                                    let rc = if GetWindowPlacement(hwnd, &mut wp).is_ok() {
                                        wp.rcNormalPosition
                                    } else {
                                        let mut wr = RECT::default();
                                        let _ = GetWindowRect(hwnd, &mut wr);
                                        wr
                                    };
                                    let scale = dpi_scale_for_hwnd(hwnd);
                                    let rw = (rc.right - rc.left).max((Theme::WINDOW_MIN_WIDTH * scale).round() as i32);
                                    let rh = (rc.bottom - rc.top).max((Theme::WINDOW_MIN_HEIGHT * scale).round() as i32);
                                    ctx.saved_normal_window =
                                        Some((rc.left, rc.top, rw, rh, was_max));
                                }
                                action = Some((true, None));
                            } else {
                                action = Some((false, ctx.saved_normal_window.take()));
                            }
                        }
                    }
                });

                if let Some((enter, saved)) = action {
                    let scale = dpi_scale_for_hwnd(hwnd);
                    let hmon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
                    let mut mi = MONITORINFO {
                        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                        ..Default::default()
                    };
                    let has_mon = GetMonitorInfoW(hmon, &mut mi).as_bool();
                    if enter {
                        if IsZoomed(hwnd).as_bool() {
                            let _ = ShowWindow(hwnd, SW_RESTORE);
                        }
                        let mut cur_rc = RECT::default();
                        let _ = GetWindowRect(hwnd, &mut cur_rc);
                        let sq = (crate::theme::Theme::MINIMAL_MODE_SIZE * scale).round() as i32;
                        let (nx, ny) = if has_mon {
                            let max_x = (mi.rcWork.right - sq).max(mi.rcWork.left);
                            let max_y = (mi.rcWork.bottom - sq).max(mi.rcWork.top);
                            (
                                cur_rc.left.clamp(mi.rcWork.left, max_x),
                                cur_rc.top.clamp(mi.rcWork.top, max_y),
                            )
                        } else {
                            (cur_rc.left, cur_rc.top)
                        };
                        let _ = SetWindowPos(
                            hwnd,
                            None,
                            nx,
                            ny,
                            sq,
                            sq,
                            SWP_NOZORDER | SWP_FRAMECHANGED,
                        );
                    } else {
                        let (rx, ry, rw, rh, was_max) = saved.unwrap_or_else(|| {
                            let dw = (1240.0 * scale).round() as i32;
                            let dh = (800.0 * scale).round() as i32;
                            if has_mon {
                                let x = mi.rcWork.left + ((mi.rcWork.right - mi.rcWork.left - dw) / 2).max(20);
                                let y = mi.rcWork.top + ((mi.rcWork.bottom - mi.rcWork.top - dh) / 2).max(20);
                                (x, y, dw, dh, false)
                            } else {
                                (80, 60, dw, dh, false)
                            }
                        });
                        // The monitor it was on may have been unplugged in the meantime.
                        place_window(hwnd, onto_a_monitor((rx, ry, rw, rh)));
                        if was_max {
                            let _ = ShowWindow(hwnd, SW_MAXIMIZE);
                        }
                    }
                    WIN_CTX.with(|cell| {
                        if let Ok(mut borrow) = cell.try_borrow_mut() {
                            if let Some(ctx) = borrow.as_mut() {
                                let _ = sync_window_geometry_if_needed(hwnd, ctx, true);
                                ctx.suppress_maximize_transition = false;
                                let scale_after = dpi_scale_for_hwnd(hwnd);
                                if let Some(r_dip) = query_window_rect_dip(hwnd, scale_after) {
                                    ctx.last_window_rect_dip = Some(r_dip);
                                }
                                ctx.dirty = true;
                            }
                        }
                    });
                    let _ = InvalidateRect(Some(hwnd), None, false);
                } else {
                    WIN_CTX.with(|cell| {
                        if let Ok(mut borrow) = cell.try_borrow_mut() {
                            if let Some(ctx) = borrow.as_mut() {
                                ctx.suppress_maximize_transition = false;
                            }
                        }
                    });
                }
                LRESULT(0)
            }

            WM_APP_SYNC_FULLSCREEN_WINDOW => {
                enum FsSyncAction {
                    Enter { already_saved: bool },
                    Exit(Option<crate::SavedFullscreenWindow>),
                }

                let mut action: Option<FsSyncAction> = None;
                WIN_CTX.with(|cell| {
                    if let Ok(mut borrow) = cell.try_borrow_mut() {
                        if let Some(ctx) = borrow.as_mut() {
                            let _ = cancel_pending_minimize_in_ctx(ctx);
                            ctx.suppress_maximize_transition = true;
                            if ctx.ui.is_window_fullscreen {
                                action = Some(FsSyncAction::Enter {
                                    already_saved: ctx.saved_fullscreen_window.is_some(),
                                });
                            } else {
                                action = Some(FsSyncAction::Exit(
                                    ctx.saved_fullscreen_window.take(),
                                ));
                            }
                        }
                    }
                });

                // WIN_CTX borrow is dropped BEFORE any Win32 window-mutation call so synchronous
                // WM_SIZE / WM_WINDOWPOSCHANGED / WM_NCCALCSIZE callbacks never hit RefCell panic!
                if let Some(act) = action {
                    let scale = dpi_scale_for_hwnd(hwnd);
                    let hmon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
                    let mut mi = MONITORINFO {
                        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                        ..Default::default()
                    };
                    let has_mon = GetMonitorInfoW(hmon, &mut mi).as_bool();

                    match act {
                        FsSyncAction::Enter { already_saved } => {
                            if !already_saved {
                                let was_maximized = IsZoomed(hwnd).as_bool();
                                let mut wp = WINDOWPLACEMENT {
                                    length: std::mem::size_of::<WINDOWPLACEMENT>() as u32,
                                    ..Default::default()
                                };
                                let has_wp = GetWindowPlacement(hwnd, &mut wp).is_ok();
                                if was_maximized {
                                    // Restore BEFORE stripping WS_THICKFRAME so normal placement stays valid
                                    // and `saved_style` carries the clean non-maximized window style bits.
                                    let _ = ShowWindow(hwnd, SW_RESTORE);
                                }
                                let raw_style = GetWindowLongPtrW(hwnd, GWL_STYLE);
                                let saved_style = raw_style & !(WS_MAXIMIZE.0 as isize);
                                let saved_ex_style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
                                let mut wr = RECT::default();
                                let normal_rc = if GetWindowRect(hwnd, &mut wr).is_ok()
                                    && (wr.right - wr.left) >= 400
                                    && (wr.bottom - wr.top) >= 300
                                {
                                    wr
                                } else if has_wp {
                                    wp.rcNormalPosition
                                } else {
                                    wr
                                };
                                let saved = crate::SavedFullscreenWindow {
                                    style: saved_style,
                                    ex_style: saved_ex_style,
                                    was_maximized,
                                    normal_left: normal_rc.left,
                                    normal_top: normal_rc.top,
                                    normal_width: normal_rc.right - normal_rc.left,
                                    normal_height: normal_rc.bottom - normal_rc.top,
                                };
                                WIN_CTX.with(|cell| {
                                    if let Ok(mut borrow) = cell.try_borrow_mut() {
                                        if let Some(ctx) = borrow.as_mut() {
                                            ctx.saved_fullscreen_window = Some(saved);
                                        }
                                    }
                                });
                                let borderless_style =
                                    crate::fullscreen_borderless_style(saved_style);
                                let _ = SetWindowLongPtrW(hwnd, GWL_STYLE, borderless_style);
                            }

                            if has_mon {
                                let rc = mi.rcMonitor;
                                let _ = SetWindowPos(
                                    hwnd,
                                    Some(HWND_TOP),
                                    rc.left,
                                    rc.top,
                                    rc.right - rc.left,
                                    rc.bottom - rc.top,
                                    SWP_FRAMECHANGED | SWP_NOOWNERZORDER,
                                );
                            }
                        }
                        FsSyncAction::Exit(saved_opt) => {
                            if saved_opt.is_some() {
                                let mon_work = has_mon.then_some((
                                    mi.rcWork.left,
                                    mi.rcWork.top,
                                    mi.rcWork.right,
                                    mi.rcWork.bottom,
                                ));
                                let plan = crate::compute_fullscreen_restore_plan(
                                    saved_opt,
                                    mon_work,
                                    scale,
                                );
                                if let Some(st) = plan.style {
                                    let _ = SetWindowLongPtrW(hwnd, GWL_STYLE, st);
                                }
                                if let Some(ex) = plan.ex_style {
                                    let _ = SetWindowLongPtrW(hwnd, GWL_EXSTYLE, ex);
                                }
                                let _ = SetWindowPos(
                                    hwnd,
                                    None,
                                    plan.left,
                                    plan.top,
                                    plan.width,
                                    plan.height,
                                    SWP_NOZORDER | SWP_NOOWNERZORDER | SWP_FRAMECHANGED,
                                );
                                if plan.show_maximized {
                                    let _ = ShowWindow(hwnd, SW_MAXIMIZE);
                                }
                            }
                        }
                    }

                    WIN_CTX.with(|cell| {
                        if let Ok(mut borrow) = cell.try_borrow_mut() {
                            if let Some(ctx) = borrow.as_mut() {
                                ctx.force_mon_refresh = true;
                                refresh_window_monitor_metrics(hwnd, ctx, true);
                                let _ = sync_window_geometry_if_needed(hwnd, ctx, true);
                                ctx.suppress_maximize_transition = false;
                                let scale_after = dpi_scale_for_hwnd(hwnd);
                                if let Some(r_dip) = query_window_rect_dip(hwnd, scale_after) {
                                    ctx.last_window_rect_dip = Some(r_dip);
                                }
                                ctx.ui.lyrics_view.on_viewport_changed();
                                ctx.dirty = true;
                            }
                        }
                    });
                    let _ = InvalidateRect(Some(hwnd), None, false);
                } else {
                    WIN_CTX.with(|cell| {
                        if let Ok(mut borrow) = cell.try_borrow_mut() {
                            if let Some(ctx) = borrow.as_mut() {
                                ctx.suppress_maximize_transition = false;
                            }
                        }
                    });
                }
                LRESULT(0)
            }

            WM_APP_SYNC_WINDOW_THEME => {
                let mut is_light = Theme::is_light();
                WIN_CTX.with(|cell| {
                    if let Ok(mut borrow) = cell.try_borrow_mut() {
                        if let Some(ctx) = borrow.as_mut() {
                            is_light = ctx.ui.effective_light_theme();
                            Theme::set_light_mode(is_light);
                            ctx.dirty = true;
                        }
                    }
                });
                apply_dwm_window_theme(hwnd, is_light);
                let _ = InvalidateRect(Some(hwnd), None, false);
                LRESULT(0)
            }

            crate::app_ui::WM_APP_SETTINGS_WINDOW => {
                settings::open(hwnd);
                LRESULT(0)
            }
            crate::app_ui::WM_APP_PERF_MONITOR_CMD => {
                if let Some(crate::perf_window::PerfWindowCmd::Close) =
                    crate::perf_window::PerfWindowCmd::from_wparam(wparam.0)
                {
                    WIN_CTX.with(|cell| {
                        if let Ok(mut borrow) = cell.try_borrow_mut() {
                            if let Some(ctx) = borrow.as_mut() {
                                ctx.ui.settings.perf_monitor_overlay_enabled = false;
                                ctx.ui.sync_perf_monitor_window();
                                ctx.ui.save_settings();
                                ctx.dirty = true;
                            }
                        }
                    });
                    settings::refresh();
                }
                LRESULT(0)
            }
            WM_APP_SYNC_GLOBAL_HOTKEYS => {
                sync_global_hotkeys_for_hwnd(hwnd);
                LRESULT(0)
            }

            WM_APP_DESKTOP_LYRICS_CMD => {
                if let Some(cmd) = DesktopLyricsCommand::from_wparam(wparam.0) {
                    WIN_CTX.with(|cell| {
                        if let Ok(mut borrow) = cell.try_borrow_mut() {
                            if let Some(ctx) = borrow.as_mut() {
                                ctx.ui.handle_desktop_lyrics_command(cmd, lparam.0);
                                ctx.dirty = true;
                            }
                        }
                    });
                }
                LRESULT(0)
            }

            WM_HOTKEY => {
                let id = wparam.0 as i32;
                if let Some(slot) = GlobalHotkeySlot::from_win32_id(id) {
                    let now_ms = win_compat::monotonic_ms();
                    WIN_CTX.with(|cell| {
                        if let Ok(mut borrow) = cell.try_borrow_mut() {
                            if let Some(ctx) = borrow.as_mut() {
                                let allow = if ctx.hotkey_statuses[slot.index()]
                                    .needs_software_repeat_debounce()
                                {
                                    ctx.hotkey_debouncer.allow_fire(slot.index(), now_ms)
                                } else {
                                    true
                                };
                                if allow && ctx.ui.handle_global_hotkey(slot) {
                                    ctx.dirty = true;
                                }
                            }
                        }
                    });
                }
                LRESULT(0)
            }

            WM_APP_GLOBAL_HOTKEY_FALLBACK => {
                let id = wparam.0 as i32;
                if let Some(slot) = GlobalHotkeySlot::from_win32_id(id) {
                    WIN_CTX.with(|cell| {
                        if let Ok(mut borrow) = cell.try_borrow_mut() {
                            if let Some(ctx) = borrow.as_mut() {
                                if ctx.ui.handle_global_hotkey(slot) {
                                    ctx.dirty = true;
                                }
                            }
                        }
                    });
                }
                LRESULT(0)
            }

            WM_SETTINGCHANGE => {
                crate::taskbar_buttons::on_colors_changed();
                let contrast_changed = WIN_CTX.with(|cell| {
                    let Ok(mut borrow) = cell.try_borrow_mut() else {
                        return false;
                    };
                    let Some(ctx) = borrow.as_mut() else {
                        return false;
                    };
                    let changed = ctx.ui.refresh_system_contrast();
                    ctx.dirty |= changed;
                    changed
                });
                if contrast_changed {
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
                WIN_CTX.with(|cell| {
                    if let Ok(mut borrow) = cell.try_borrow_mut() {
                        if let Some(ctx) = borrow.as_mut() {
                            ctx.dirty |= ctx.ui.refresh_windows_motion_settings();
                        }
                    }
                });
                if lparam_is_immersive_color_set(lparam) {
                    let mut changed_light: Option<bool> = None;
                    WIN_CTX.with(|cell| {
                        if let Ok(mut borrow) = cell.try_borrow_mut() {
                            if let Some(ctx) = borrow.as_mut() {
                                if ctx.ui.settings.theme_mode == AppThemeMode::System {
                                    let changed = ctx.ui.refresh_system_theme();
                                    let now_light = Theme::is_light();
                                    if changed {
                                        ctx.dirty = true;
                                        changed_light = Some(now_light);
                                    }
                                }
                            }
                        }
                    });
                    if let Some(is_light) = changed_light {
                        apply_dwm_window_theme(hwnd, is_light);
                        let _ = InvalidateRect(Some(hwnd), None, false);
                    }
                }
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }

            windows::Win32::UI::WindowsAndMessaging::WM_DROPFILES => {
                use windows::Win32::UI::Shell::{DragFinish, DragQueryFileW, HDROP};
                let hdrop = HDROP(wparam.0 as *mut c_void);
                let count = DragQueryFileW(hdrop, 0xFFFF_FFFF, None);
                let limit = (count as usize).min(crate::MAX_DROPPED_FILES_PER_EVENT);
                let mut dropped: Vec<std::path::PathBuf> = Vec::with_capacity(limit);
                let mut path_buf = [0u16; 520];
                for i in 0..limit {
                    let len = DragQueryFileW(hdrop, i as u32, Some(&mut path_buf));
                    if len > 0 {
                        let used = (len as usize).min(path_buf.len());
                        let path_str = String::from_utf16_lossy(&path_buf[..used]);
                        dropped.push(std::path::PathBuf::from(path_str));
                    }
                }
                let (audio_paths, first_lyrics_path) = crate::classify_dropped_paths(dropped);
                if !audio_paths.is_empty() || first_lyrics_path.is_some() {
                    WIN_CTX.with(|cell| {
                        if let Ok(mut borrow) = cell.try_borrow_mut() {
                            if let Some(ctx) = borrow.as_mut() {
                                if !audio_paths.is_empty() {
                                    ctx.ui.handle_dropped_audio_files(audio_paths);
                                    ctx.dirty = true;
                                } else if let Some(ref lyr_p) = first_lyrics_path {
                                    if ctx.ui.import_lyrics_from_path(lyr_p) {
                                        ctx.dirty = true;
                                    }
                                }
                            }
                        }
                    });
                }
                DragFinish(hdrop);
                LRESULT(0)
            }

            WM_TRAYICON => {
                let protocol = WIN_CTX.with(|cell| {
                    cell.try_borrow()
                        .ok()
                        .and_then(|b| b.as_ref().map(|ctx| ctx.tray_profile.protocol))
                        .unwrap_or(TrayProtocolMode::LegacyV3)
                });
                match win_compat::decode_tray_callback(lparam.0, protocol, TRAY_ICON_UID) {
                    TrayCallbackEvent::RestoreWindow => {
                        restore_and_focus_window(hwnd);
                    }
                    TrayCallbackEvent::OpenContextMenu { from_rbutton_up } => {
                        let now = Instant::now();
                        let should_open = WIN_CTX.with(|cell| {
                            cell.try_borrow()
                                .ok()
                                .and_then(|b| {
                                    b.as_ref()
                                        .map(|ctx| ctx.tray_menu_guard.should_open(from_rbutton_up, now))
                                })
                                .unwrap_or(true)
                        });
                        if should_open {
                            let closed_sync = show_tray_context_menu(hwnd);
                            if closed_sync {
                                let closed_at = Instant::now();
                                WIN_CTX.with(|cell| {
                                    if let Ok(mut borrow) = cell.try_borrow_mut() {
                                        if let Some(ctx) = borrow.as_mut() {
                                            ctx.tray_menu_guard
                                                .record_menu_closed(from_rbutton_up, closed_at);
                                        }
                                    }
                                });
                            }
                        }
                    }
                    TrayCallbackEvent::Ignore => {}
                }
                LRESULT(0)
            }

            WM_APP_TRAY_HIDE_WINDOW => {
                hide_window_to_tray(hwnd);
                LRESULT(0)
            }

            WM_APP_TRAY_RESTORE_WINDOW => {
                crate::logger::info("tray", "Restoring main window via WM_APP_TRAY_RESTORE_WINDOW");
                restore_and_focus_window(hwnd);
                LRESULT(0)
            }

            WM_APP_TRAY_TOGGLE_WINDOW => {
                let is_shown = IsWindowVisible(hwnd).as_bool()
                    && !IsIconic(hwnd).as_bool()
                    && !win_compat::is_window_cloaked(hwnd);
                if is_shown {
                    hide_window_to_tray(hwnd);
                } else {
                    restore_and_focus_window(hwnd);
                }
                LRESULT(0)
            }

            WM_APP_TRAY_POPUP_CLOSED => {
                let closed_at = Instant::now();
                WIN_CTX.with(|cell| {
                    if let Ok(mut borrow) = cell.try_borrow_mut() {
                        if let Some(ctx) = borrow.as_mut() {
                            ctx.tray_menu_guard.record_menu_closed(true, closed_at);
                        }
                    }
                });
                LRESULT(0)
            }

            WM_APP_TRAY_POPUP_ACTION => {
                if lparam.0 == 1 {
                    // Hover repaint only.
                    WIN_CTX.with(|cell| {
                        if let Ok(mut borrow) = cell.try_borrow_mut() {
                            if let Some(ctx) = borrow.as_mut() {
                                let state = build_tray_menu_state(ctx);
                                let cover_bmp = state
                                    .artwork_key
                                    .as_deref()
                                    .and_then(|k| ctx.renderer.get_cached_artwork_bitmap(k));
                                if let Some(ref mut tm) = ctx.tray_menu {
                                    let _ = tm.refresh(&ctx.renderer.dwrite, state, cover_bmp.as_ref());
                                }
                            }
                        }
                    });
                    return LRESULT(0);
                }
                let Some(item) = crate::tray_menu::TrayMenuItemId::from_cmd_id(wparam.0) else {
                    return LRESULT(0);
                };
                if !item.keeps_popup_open() {
                    WIN_CTX.with(|cell| {
                        if let Ok(mut borrow) = cell.try_borrow_mut() {
                            if let Some(ctx) = borrow.as_mut() {
                                if let Some(ref mut tm) = ctx.tray_menu {
                                    tm.hide();
                                }
                                ctx.tray_menu_guard.record_menu_closed(true, Instant::now());
                            }
                        }
                    });
                }
                match item {
                    crate::tray_menu::TrayMenuItemId::OpenApp => restore_and_focus_window(hwnd),
                    crate::tray_menu::TrayMenuItemId::OpenSettings => {
                        restore_and_focus_window(hwnd);
                        settings::open(hwnd);
                    }
                    crate::tray_menu::TrayMenuItemId::CheckUpdates => {
                        restore_and_focus_window(hwnd);
                        WIN_CTX.with(|cell| {
                            if let Ok(mut borrow) = cell.try_borrow_mut() {
                                if let Some(ctx) = borrow.as_mut() {
                                    ctx.ui.execute_action(UiAction::CheckForUpdates);
                                    ctx.dirty = true;
                                }
                            }
                        });
                    }
                    crate::tray_menu::TrayMenuItemId::ToggleMinimalMode => {
                        restore_and_focus_window(hwnd);
                        WIN_CTX.with(|cell| {
                            if let Ok(mut borrow) = cell.try_borrow_mut() {
                                if let Some(ctx) = borrow.as_mut() {
                                    ctx.ui.execute_action(UiAction::ToggleMinimalMode);
                                    ctx.dirty = true;
                                }
                            }
                        });
                    }
                    crate::tray_menu::TrayMenuItemId::ExitApp => {
                        WIN_CTX.with(|cell| {
                            if let Ok(mut borrow) = cell.try_borrow_mut() {
                                if let Some(ctx) = borrow.as_mut() {
                                    ctx.force_exit = true;
                                }
                            }
                        });
                        let _ = DestroyWindow(hwnd);
                    }
                    _ => {
                        WIN_CTX.with(|cell| {
                            if let Ok(mut borrow) = cell.try_borrow_mut() {
                                if let Some(ctx) = borrow.as_mut() {
                                    match item {
                                        crate::tray_menu::TrayMenuItemId::LikeTrack => {
                                            ctx.ui.execute_action(UiAction::LikeCurrentTrack);
                                        }
                                        crate::tray_menu::TrayMenuItemId::PrevTrack => {
                                            ctx.ui.execute_action(UiAction::PrevTrack);
                                        }
                                        crate::tray_menu::TrayMenuItemId::PlayPause => {
                                            ctx.ui.execute_action(UiAction::TogglePlayPause);
                                        }
                                        crate::tray_menu::TrayMenuItemId::NextTrack => {
                                            ctx.ui.execute_action(UiAction::NextTrack);
                                        }
                                        crate::tray_menu::TrayMenuItemId::ToggleDesktopLyrics => {
                                            ctx.ui.execute_action(UiAction::ToggleDesktopLyrics);
                                        }
                                        crate::tray_menu::TrayMenuItemId::ToggleDesktopLyricsLock => {
                                            ctx.ui.execute_action(UiAction::ToggleDesktopLyricsLocked);
                                        }
                                        _ => {}
                                    }
                                    ctx.dirty = true;
                                    if item.keeps_popup_open() {
                                        refresh_tray_menu_if_open(ctx);
                                    }
                                }
                            }
                        });
                    }
                }
                LRESULT(0)
            }

            WM_APP_TRAY_FORCE_EXIT => {
                WIN_CTX.with(|cell| {
                    if let Ok(mut borrow) = cell.try_borrow_mut() {
                        if let Some(ctx) = borrow.as_mut() {
                            ctx.force_exit = true;
                        }
                    }
                });
                let _ = DestroyWindow(hwnd);
                LRESULT(0)
            }

            WM_COMMAND => {
                use crate::taskbar_buttons::TaskbarButton;
                let Some(button) = TaskbarButton::from_command(wparam.0) else {
                    return DefWindowProcW(hwnd, msg, wparam, lparam);
                };
                let action = match button {
                    TaskbarButton::Prev => UiAction::PrevTrack,
                    TaskbarButton::PlayPause => UiAction::TogglePlayPause,
                    TaskbarButton::Next => UiAction::NextTrack,
                };
                WIN_CTX.with(|cell| {
                    if let Ok(mut borrow) = cell.try_borrow_mut() {
                        if let Some(ctx) = borrow.as_mut() {
                            ctx.ui.execute_action(action);
                            ctx.dirty = true;
                        }
                    }
                });
                LRESULT(0)
            }

            WM_APP_TRAY_UPDATE_TOOLTIP => {
                apply_tray_tooltip_update(hwnd);
                LRESULT(0)
            }

            WM_CLOSE => {
                let mut decision: Option<CloseWindowAction> = None;
                let mut already_forced = false;
                WIN_CTX.with(|cell| {
                    if let Ok(mut borrow) = cell.try_borrow_mut() {
                        if let Some(ctx) = borrow.as_mut() {
                            let _ = cancel_pending_minimize_in_ctx(ctx);
                            if ctx.force_exit {
                                already_forced = true;
                            } else {
                                let d = ctx.ui.request_close_window_from_wm_close();
                                if d == CloseWindowAction::Exit {
                                    ctx.force_exit = true;
                                } else if d == CloseWindowAction::Ask {
                                    ctx.dirty = true;
                                }
                                decision = Some(d);
                            }
                        }
                    }
                });
                if already_forced {
                    let _ = DestroyWindow(hwnd);
                    return LRESULT(0);
                }
                match decision {
                    Some(CloseWindowAction::Ask) => {
                        if !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
                            restore_and_focus_window(hwnd);
                        } else {
                            let _ = InvalidateRect(Some(hwnd), None, false);
                        }
                    }
                    Some(CloseWindowAction::MinimizeToTray) => {
                        hide_window_to_tray(hwnd);
                    }
                    Some(CloseWindowAction::Exit) | None => {
                        let _ = DestroyWindow(hwnd);
                    }
                }
                LRESULT(0)
            }

            WM_ENDSESSION if wparam.0 != 0 => {
                // Windows is shutting down and ends the process right after this.
                WIN_CTX.with(|cell| {
                    if let Ok(mut borrow) = cell.try_borrow_mut() {
                        if let Some(ctx) = borrow.as_mut() {
                            ctx.ui.flush_pending_disk_writes_sync();
                            ctx.ui.report_last_play();
                        }
                    }
                });
                LRESULT(0)
            }

            WM_DESTROY => {
                settings::close();
                crate::taskbar_preview::shutdown();
                crate::logger::info("window", "WM_DESTROY received, shutting down");
                watchdog::stop_ui_watchdog();
                unregister_all_global_hotkeys(hwnd);
                let _ = KillTimer(Some(hwnd), TRAY_TOOLTIP_FLUSH_TIMER_ID);
                let _ = KillTimer(Some(hwnd), TRAY_REGISTER_RETRY_TIMER_ID);
                let _ = ShowWindow(hwnd, SW_HIDE);
                let mut tray_cleanup: Option<(bool, TrayStructMode)> = None;
                let mut ll_to_stop: Option<LowLevelHotkeyFallback> = None;
                WIN_CTX.with(|cell| {
                    if let Ok(mut borrow) = cell.try_borrow_mut() {
                        if let Some(ctx) = borrow.as_mut() {
                            tray_cleanup = Some((ctx.tray_added, ctx.tray_profile.struct_mode));
                            ctx.tray_added = false;
                            ctx.tray_tooltip_timer_armed = false;
                            ctx.tray_tooltip_gate.reset();
                            ctx.tray_retry.reset();
                            ctx.tray_icon.destroy_if_owned();
                            ctx.tray_menu = None;
                            ll_to_stop = Some(std::mem::take(&mut ctx.hotkey_ll_fallback));
                            ctx.ui.abort_background_tasks_on_exit();
                            ctx.ui.flush_pending_disk_writes_sync();
                        }
                    }
                });
                if let Some(mut ll) = ll_to_stop {
                    ll.stop();
                }
                if let Some((true, struct_mode)) = tray_cleanup {
                    remove_tray_icon(hwnd, struct_mode);
                }
                crate::smtc::shutdown_publisher();
                let (done_tx, done_rx) = std::sync::mpsc::channel::<()>();
                let _ = std::thread::Builder::new()
                    .name("am-shutdown-cleanup".to_string())
                    .spawn(move || {
                        if let Err(fault) = crate::native_player::stop_and_clear_timed(
                            Duration::from_millis(400),
                        ) {
                            crate::logger::warn(
                                "exit",
                                &format!("native_player shutdown timed out: {fault}"),
                            );
                        }
                        crate::am_exclusive::shutdown();
                        crate::web_am_player::shutdown();
                        crate::spotify_player::shutdown();
                        let _ = done_tx.send(());
                    });
                if done_rx.recv_timeout(Duration::from_millis(1500)).is_err() {
                    crate::logger::warn(
                        "exit",
                        "Backend shutdown exceeded 1.5s budget; proceeding with PostQuitMessage",
                    );
                }
                PostQuitMessage(0);
                LRESULT(0)
            }

            _ => {
                if crate::taskbar_buttons::is_created_message(msg) {
                    crate::taskbar_buttons::on_created();
                    crate::taskbar_preview::on_taskbar_created(hwnd);
                    return LRESULT(0);
                }
                let is_taskbar_created = WIN_CTX.with(|cell| {
                    cell.try_borrow()
                        .ok()
                        .and_then(|b| {
                            b.as_ref().map(|ctx| {
                                ctx.taskbar_created_msg != 0 && msg == ctx.taskbar_created_msg
                            })
                        })
                        .unwrap_or(false)
                });
                if is_taskbar_created {
                    let mut readd_info: Option<(LoadedTrayIcon, TrayActiveProfile, String, bool)> =
                        None;
                    WIN_CTX.with(|cell| {
                        if let Ok(mut borrow) = cell.try_borrow_mut() {
                            if let Some(ctx) = borrow.as_mut() {
                                let cancel_timer = ctx.tray_tooltip_timer_armed;
                                ctx.tray_added = false;
                                ctx.tray_tooltip_timer_armed = false;
                                ctx.tray_tooltip_gate.reset();
                                ctx.tray_retry.reset();
                                let tip = crate::format_tray_tooltip(&ctx.ui.smtc.title);
                                readd_info =
                                    Some((ctx.tray_icon, ctx.tray_profile, tip, cancel_timer));
                            }
                        }
                    });
                    if let Some((hicon, current_profile, tip, cancel_timer)) = readd_info {
                        if cancel_timer {
                            let _ = KillTimer(Some(hwnd), TRAY_TOOLTIP_FLUSH_TIMER_ID);
                        }
                        let _ = KillTimer(Some(hwnd), TRAY_REGISTER_RETRY_TIMER_ID);
                        crate::logger::info(
                            "tray",
                            "TaskbarCreated received; verifying/re-adding tray icon",
                        );
                        let (outcome, active_icon, active_profile) =
                            ensure_tray_icon_registered(hwnd, hicon, &tip, current_profile);
                        let ok = outcome.is_ready();
                        crate::logger::info(
                            "tray",
                            &format!(
                                "TaskbarCreated tray recovery finished (outcome={outcome:?}, profile={active_profile:?})"
                            ),
                        );
                        let applied_at = Instant::now();
                        WIN_CTX.with(|cell| {
                            if let Ok(mut borrow) = cell.try_borrow_mut() {
                                if let Some(ctx) = borrow.as_mut() {
                                    if ctx.tray_icon.handle.0 != active_icon.handle.0 {
                                        ctx.tray_icon.destroy_if_owned();
                                    }
                                    ctx.tray_added = ok;
                                    ctx.tray_icon = active_icon;
                                    ctx.tray_profile = active_profile;
                                    if ok {
                                        ctx.tray_retry.reset();
                                        ctx.tray_tooltip_gate.record_applied(tip, applied_at);
                                    } else {
                                        ctx.tray_tooltip_gate.reset();
                                    }
                                }
                            }
                        });
                        if !ok {
                            schedule_tray_register_retry(hwnd);
                        }
                        return LRESULT(0);
                    }
                }
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }
        }
    }

    fn read_clip_quick() -> Option<String> {
        unsafe {
            use windows::Win32::System::DataExchange::{
                CloseClipboard, GetClipboardData, OpenClipboard,
            };
            use windows::Win32::System::Memory::{GlobalLock, GlobalUnlock};
            use windows::Win32::System::Ole::CF_UNICODETEXT;

            let mut opened = false;
            for _ in 0..6 {
                if OpenClipboard(None).is_ok() {
                    opened = true;
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(8));
            }
            if !opened {
                return None;
            }
            let mut out = None;
            if let Ok(h) = GetClipboardData(CF_UNICODETEXT.0 as u32) {
                let hg = windows::Win32::Foundation::HGLOBAL(h.0);
                let ptr = GlobalLock(hg) as *const u16;
                if !ptr.is_null() {
                    let mut len = 0usize;
                    while *ptr.add(len) != 0 && len < 65_536 {
                        len += 1;
                    }
                    out = Some(String::from_utf16_lossy(std::slice::from_raw_parts(ptr, len)));
                    let _ = GlobalUnlock(hg);
                }
            } else if let Ok(h) = GetClipboardData(1 /* CF_TEXT */) {
                let hg = windows::Win32::Foundation::HGLOBAL(h.0);
                let ptr = GlobalLock(hg) as *const u8;
                if !ptr.is_null() {
                    let mut len = 0usize;
                    while *ptr.add(len) != 0 && len < 65_536 {
                        len += 1;
                    }
                    out = Some(String::from_utf8_lossy(std::slice::from_raw_parts(ptr, len)).into_owned());
                    let _ = GlobalUnlock(hg);
                }
            }
            let _ = CloseClipboard();
            out
        }
    }

    fn write_clip_quick(text: &str) {
        unsafe {
            use windows::Win32::Foundation::GlobalFree;
            use windows::Win32::System::DataExchange::{
                CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
            };
            use windows::Win32::System::Memory::{
                GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE,
            };
            use windows::Win32::System::Ole::CF_UNICODETEXT;

            let mut wide: Vec<u16> = text.encode_utf16().collect();
            wide.push(0);
            let byte_len = wide.len() * std::mem::size_of::<u16>();

            let mut opened = false;
            for _ in 0..6 {
                if OpenClipboard(None).is_ok() {
                    opened = true;
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(8));
            }
            if !opened {
                return;
            }
            let _ = EmptyClipboard();
            if let Ok(hmem) = GlobalAlloc(GMEM_MOVEABLE, byte_len) {
                let ptr = GlobalLock(hmem) as *mut u16;
                if !ptr.is_null() {
                    std::ptr::copy_nonoverlapping(wide.as_ptr(), ptr, wide.len());
                    let _ = GlobalUnlock(hmem);
                    if SetClipboardData(CF_UNICODETEXT.0 as u32, Some(HANDLE(hmem.0))).is_err() {
                        let _ = GlobalFree(Some(hmem));
                    }
                } else {
                    let _ = GlobalFree(Some(hmem));
                }
            }
            let _ = CloseClipboard();
        }
    }

    pub fn run_native_app() {
        crate::logger::init();
        if !am_agent::ensure_single_ui_instance_or_focus() {
            crate::logger::info("boot", "Another AM-Light instance is active; focused existing window");
            return;
        }
        if crate::updater::try_launch_pending_silent_update_on_startup(env!("CARGO_PKG_VERSION")) {
            return;
        }
        if !crate::paths::is_test_sandbox() {
            let cli_safe_mode = crate::plugins::BootCrashGuard::parse_safe_mode_flag(
                std::env::args().skip(1),
            );
            let policy = crate::plugins::init_boot_crash_guard(cli_safe_mode);
            if policy.active {
                crate::logger::warn(
                    "boot",
                    &format!("AM-Light starting in Safe Mode: {:?}", policy.reason),
                );
            }
        }

        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            // Must run immediately after the first CoInitializeEx in the process and BEFORE any
            // CoCreateInstance (WICImagingFactory, MMDeviceEnumerator, PolicyConfig, SMTC) so
            // CoInitializeSecurity succeeds with S_OK instead of RPC_E_TOO_LATE (0x80010119).
            let _ = am_agent::init_process_com_security();
            win_compat::set_process_dpi_awareness_compat();
            crate::dolby_binaural::restore_legacy_routing_on_startup();
            let hinstance = GetModuleHandleW(None).unwrap_or_default();
            let class_name = w!("AMLightNativeWindowClass");

            let tray_icon = win_compat::load_reliable_tray_icon(hinstance.into());
            let large_icon = LoadIconW(Some(hinstance.into()), PCWSTR(1 as *const u16))
                .ok()
                .filter(|h| !h.is_invalid())
                .or_else(|| tray_icon.is_valid().then_some(tray_icon.handle))
                .or_else(|| LoadIconW(None, IDI_APPLICATION).ok().filter(|h| !h.is_invalid()))
                .unwrap_or_default();
            let cursor = LoadCursorW(None, IDC_ARROW).unwrap_or_default();
            let cursor_hand = LoadCursorW(None, IDC_HAND).unwrap_or(cursor);
            let cursor_ibeam = LoadCursorW(None, IDC_IBEAM).unwrap_or(cursor);

            let wc = WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(wnd_proc),
                hInstance: hinstance.into(),
                hIcon: large_icon,
                hIconSm: tray_icon.handle,
                hCursor: cursor,
                lpszClassName: class_name,
                ..Default::default()
            };
            RegisterClassExW(&wc);

            let screen_w = GetSystemMetrics(SM_CXSCREEN);
            let screen_h = GetSystemMetrics(SM_CYSCREEN);
            let sys_dpi = win_compat::get_dpi_for_system();
            let sys_scale = if sys_dpi > 0 {
                (sys_dpi as f32 / 96.0).max(1.0)
            } else {
                1.0
            };
            let screen_dip_w = (screen_w as f32) / sys_scale;
            let screen_dip_h = (screen_h as f32) / sys_scale;
            let target_dip_w = (screen_dip_w * 0.82)
                .clamp(980.0, 1380.0)
                .min((screen_dip_w - 28.0).max(800.0));
            let target_dip_h = (screen_dip_h * 0.84)
                .clamp(650.0, 900.0)
                .min((screen_dip_h - 48.0).max(560.0));
            let init_w = ((target_dip_w * sys_scale).round() as i32).min((screen_w - 24).max(640));
            let init_h = ((target_dip_h * sys_scale).round() as i32).min((screen_h - 40).max(480));
            let pos_x = ((screen_w - init_w) / 2).max(12);
            let pos_y = ((screen_h - init_h) / 2).max(12);

            let init_ex_style = if win_compat::supports_direct_composition() {
                WS_EX_NOREDIRECTIONBITMAP
            } else {
                WINDOW_EX_STYLE(0)
            };
            let win_title_w: Vec<u16> = crate::updater::current_window_title()
                .encode_utf16()
                .chain(std::iter::once(0))
                .collect();
            let win_title_pcw = windows::core::PCWSTR(win_title_w.as_ptr());
            let hwnd = match CreateWindowExW(
                init_ex_style,
                class_name,
                win_title_pcw,
                WS_POPUP | WS_THICKFRAME | WS_MINIMIZEBOX | WS_MAXIMIZEBOX | WS_SYSMENU,
                pos_x,
                pos_y,
                init_w,
                init_h,
                None,
                None,
                Some(hinstance.into()),
                None,
            )
            .or_else(|_| {
                CreateWindowExW(
                    WINDOW_EX_STYLE(0),
                    class_name,
                    win_title_pcw,
                    WS_POPUP | WS_THICKFRAME | WS_MINIMIZEBOX | WS_MAXIMIZEBOX | WS_SYSMENU,
                    pos_x,
                    pos_y,
                    init_w,
                    init_h,
                    None,
                    None,
                    Some(hinstance.into()),
                    None,
                )
            }) {
                Ok(h) => h,
                Err(e) => {
                    let _modal = watchdog::enter_modal_pause();
                    am_agent::show_fatal_error_dialog(&crate::i18n::translate_ui_text(&format!("创建窗口失败: {e}")));
                    crate::plugins::mark_clean_shutdown();
                    return;
                }
            };

            // Disable OS window rounding & OS rectangular border on Win11 while staying graceful on Win7/8/10.
            win_compat::apply_dwm_window_attributes_compat(hwnd, false, true);
            windows::Win32::UI::Shell::DragAcceptFiles(hwnd, true);

            let mut rc = RECT::default();
            let _ = GetClientRect(hwnd, &mut rc);
            let w_px = (rc.right - rc.left).max(64) as u32;
            let h_px = (rc.bottom - rc.top).max(64) as u32;
            let scale = dpi_scale_for_hwnd(hwnd);

            let renderer = match D2DRenderer::new(hwnd, w_px, h_px, scale) {
                Ok(r) => r,
                Err(e) => {
                    let _modal = watchdog::enter_modal_pause();
                    am_agent::show_fatal_error_dialog(&crate::i18n::translate_ui_text(&format!("初始化 Direct2D 渲染器失败: {e}")));
                    crate::plugins::mark_clean_shutdown();
                    return;
                }
            };

            // Safety fallback: if DirectComposition wasn't available and we fell back to CreateSwapChainForHwnd,
            // strip WS_EX_NOREDIRECTIONBITMAP so the HWND flip swapchain renders visibly!
            if !renderer.premultiplied_swapchain {
                let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
                let _ = SetWindowLongPtrW(
                    hwnd,
                    GWL_EXSTYLE,
                    ex & !(WS_EX_NOREDIRECTIONBITMAP.0 as isize),
                );
                let _ = SetWindowPos(
                    hwnd,
                    None,
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
                );
            }
            let _ = SetWindowPos(
                hwnd,
                None,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
            );

            let hwnd_usize = hwnd.0 as usize;
            audio_viz::register_wake_hwnd(hwnd_usize);
            crate::am_exclusive::register_wake_hwnd(hwnd_usize);
            let smtc_ok = crate::smtc::init_publisher(hwnd_usize);
            let mut ui = AppUi::new(hwnd_usize);
            let _ = ui.refresh_windows_motion_settings();
            let saved_placement = ui.settings.window_placement.filter(|p| p.is_sane());
            apply_dwm_window_theme(hwnd, ui.effective_light_theme());
            ui.attach_dxgi_device_manager(
                renderer.mf_dxgi_device_manager(),
                renderer.d3d_device(),
            );
            crate::logger::info(
                "boot",
                &format!(
                    "Window ready ({}x{} @ {:.2}x DPI, smtc_pub={}, backend={:?})",
                    w_px, h_px, scale, smtc_ok, ui.settings.playback_backend
                ),
            );
            let mut init_mon_hz = 60u32;
            let mut init_mon_phys = (1920u32, 1080u32);
            let mut init_hmon = 0isize;
            query_window_monitor_hz(
                hwnd,
                &mut init_hmon,
                &mut init_mon_hz,
                &mut init_mon_phys,
                true,
            );
            ui.current_monitor_hz = init_mon_hz;
            ui.current_monitor_phys_size = init_mon_phys;
            ui.is_window_focused = GetForegroundWindow() == hwnd;
            ui.is_window_minimized = IsIconic(hwnd).as_bool();
            ui.start_startup_tasks();

            let taskbar_created_msg = RegisterWindowMessageW(w!("TaskbarCreated"));
            if taskbar_created_msg != 0 {
                // Allow TaskbarCreated across UIPI/UAC boundaries via dynamic GetProcAddress.
                let _ = win_compat::allow_window_message_uipi(hwnd, taskbar_created_msg);
            }
            // Allow single-instance activation and Explorer tray callbacks across UIPI/UAC boundaries.
            let _ = win_compat::allow_window_message_uipi(hwnd, WM_APP_TRAY_RESTORE_WINDOW);
            let _ = win_compat::allow_window_message_uipi(hwnd, WM_TRAYICON);
            let init_tray_tip = crate::format_tray_tooltip("");
            let init_tray_profile = if win_compat::is_shell_tray_window_present() {
                add_tray_icon(hwnd, tray_icon, &init_tray_tip)
            } else {
                crate::logger::info(
                    "tray",
                    "Shell_TrayWnd not present at startup; deferring tray registration",
                );
                None
            };
            let tray_added = init_tray_profile.is_some();
            let tray_profile = init_tray_profile.unwrap_or(TrayActiveProfile {
                struct_mode: TrayStructMode::StandardNoGuid,
                protocol: TrayProtocolMode::LegacyV3,
            });
            let tray_tooltip_gate = if tray_added {
                crate::TrayTooltipGate::with_applied_unthrottled(init_tray_tip)
            } else {
                crate::TrayTooltipGate::new()
            };

            WIN_CTX.with(|cell| {
                *cell.borrow_mut() = Some(WindowContext {
                    renderer,
                    ui,
                    dirty: true,
                    cloaked: false,
                    last_cloak_check: Instant::now(),
                    concealed: false,
                    in_sizemove: false,
                    last_modal_render: Instant::now(),
                    high_surrogate: None,
                    ime_attached: true,
                    pan_y: None,
                    cached_hmon: init_hmon,
                    monitor_hz: init_mon_hz,
                    monitor_phys_size: init_mon_phys,
                    force_mon_refresh: false,
                    mouse_leave_tracked: false,
                    nc_mouse_leave_tracked: false,
                    cursor_arrow: cursor,
                    cursor_hand,
                    cursor_ibeam,
                    saved_normal_window: None,
                    saved_fullscreen_window: None,
                    last_window_rect_dip: query_window_rect_dip(hwnd, scale),
                    bypass_minimize_intercept: false,
                    suppress_maximize_transition: false,
                    force_exit: false,
                    tray_added,
                    tray_profile,
                    tray_icon,
                    tray_retry: TrayRetryScheduler::new(),
                    tray_menu_guard: TrayContextMenuGuard::new(),
                    taskbar_created_msg,
                    tray_tooltip_gate,
                    tray_tooltip_timer_armed: false,
                    tray_hint_shown: false,
                    tray_menu: None,
                    hotkey_statuses: [HotkeySlotStatus::Inactive; win_compat::GLOBAL_HOTKEY_SLOT_COUNT],
                    hotkey_debouncer: HotkeyRepeatDebouncer::default(),
                    hotkey_ll_fallback: LowLevelHotkeyFallback::new(),
                });
            });

            if !tray_added {
                schedule_tray_register_retry(hwnd);
            }

            let show_maximized = saved_placement.is_some_and(|p| p.maximized);
            if let Some(saved) = saved_placement {
                restore_saved_placement(hwnd, saved);
            }
            // Coming back maximised is a restore, not a click on the button: no zoom animation.
            set_maximize_transition_suppressed(show_maximized);
            let _ = ShowWindow(hwnd, if show_maximized { SW_MAXIMIZE } else { SW_SHOWNORMAL });
            set_maximize_transition_suppressed(false);
            let _ = InvalidateRect(Some(hwnd), None, false);
            sync_global_hotkeys_for_hwnd(hwnd);
            sync_ime(hwnd);

            win_compat::watch_session_screen(hwnd);

            // High-resolution kernel timer on Win10 1803+, falling back to standard waitable timer on Win7/8
            let hr_timer: Option<HANDLE> = win_compat::create_waitable_timer_compat();

            let mut last_frame = Instant::now();
            let mut vsync_pacer = crate::VsyncPacer::default();
            let mut eco_qos_guard = crate::EcoQosGuard::new();
            let mut msg = MSG::default();
            let mut running = true;

            // Start the UI watchdog only after cold startup & ShowWindow finish, right before
            // entering the Win32 main message loop so startup init never triggers a false hang.
            if hwnd.0 as isize != 0 {
                watchdog::start_ui_watchdog(hwnd.0 as isize, crate::sync_guard::current_tid());
            }

            let mut was_animating = false;
            while running {
                let is_hidden = IsIconic(hwnd).as_bool() || !IsWindowVisible(hwnd).as_bool();
                let mut is_minimized = is_hidden;
                let mut cloaked = false;
                let mut animating = false;
                let mut playback = None;

                WIN_CTX.with(|cell| {
                    if let Ok(mut borrow) = cell.try_borrow_mut() {
                        if let Some(ctx) = borrow.as_mut() {
                            if is_hidden {
                                ctx.concealed = false;
                            } else {
                                let _ = sync_window_geometry_if_needed(hwnd, ctx, false);
                                update_concealed(hwnd, ctx, was_animating);
                                is_minimized = ctx.concealed;
                                cloaked = ctx.concealed && ctx.cloaked;
                            }
                            let force_mon = ctx.force_mon_refresh;
                            ctx.force_mon_refresh = false;
                            refresh_window_monitor_metrics(hwnd, ctx, force_mon);
                            ctx.ui.is_window_focused = GetForegroundWindow() == hwnd;
                            if is_minimized {
                                let was_min = ctx.ui.is_window_minimized;
                                ctx.ui.pause_motion_art_for_minimize();
                                if is_hidden
                                    && !was_min
                                    && (ctx.ui.is_aggressive_memory_trim_enabled()
                                        || ctx.ui.has_pending_heavy_mem_trim())
                                {
                                    ctx.ui.run_heavy_memory_trim_on_minimize(&mut ctx.renderer);
                                }
                            } else if ctx.ui.is_window_minimized {
                                ctx.ui.resume_from_minimize();
                            }
                            let drained = {
                                let _busy = watchdog::begin_ui_busy(UiStage::Drain, 0);
                                ctx.ui.drain_messages(&mut ctx.renderer)
                            };
                            if drained {
                                settings::refresh();
                                ctx.dirty = true;
                            }
                            animating = !is_minimized && ctx.ui.needs_continuous_animation();
                            let has_song = !ctx.ui.smtc.title.is_empty();
                            let playing_now = ctx.ui.smtc.status == "Playing";
                            let taskbar_art_enabled = ctx.ui.settings.taskbar_album_art_preview;
                            let art_url = ctx.ui.smtc.artwork_url.clone().filter(|u| !u.is_empty());
                            if taskbar_art_enabled && has_song && is_minimized {
                                if let Some(ref url) = art_url {
                                    if !ctx.renderer.has_artwork(url, false) {
                                        ctx.ui.request_artwork_sized(&ctx.renderer, url, false, 384);
                                    }
                                }
                            }
                            let cover = if taskbar_art_enabled && has_song {
                                ctx.renderer.resolve_active_preview_thumb(art_url.as_deref())
                            } else {
                                None
                            };
                            playback = Some((playing_now, has_song, taskbar_art_enabled, cover));
                        }
                    } else {
                        crate::logger::warn("ui", "Skipped re-entrant WIN_CTX borrow in main loop tick");
                    }
                });

                was_animating = animating;

                // Only transition EcoQoS / timer-resolution guard on visible-animating <-> idle/minimized changes!
                eco_qos_guard.apply(is_minimized, animating);
                if let Some((playing, has_song, taskbar_art_enabled, cover)) = playback {
                    crate::taskbar_preview::sync(hwnd, taskbar_art_enabled, cover);
                    crate::taskbar_buttons::sync(hwnd, playing, has_song);
                }

                if animating {
                    let frame_start = Instant::now();
                    let mut dispatched_any_msg = false;
                    while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                        dispatched_any_msg = true;
                        if msg.message == windows::Win32::UI::WindowsAndMessaging::WM_QUIT {
                            running = false;
                            break;
                        }
                        let _ = TranslateMessage(&msg);
                        {
                            let _busy = watchdog::begin_ui_busy(UiStage::WndProc, msg.message);
                            DispatchMessageW(&msg);
                        }
                    }
                    if !running {
                        break;
                    }
                    if IsIconic(hwnd).as_bool() || !IsWindowVisible(hwnd).as_bool() {
                        vsync_pacer.reset();
                        continue;
                    }

                    let dt = last_frame.elapsed().as_secs_f32().clamp(0.001, 2.0);
                    last_frame = Instant::now();

                    let mut pacing = (1u32, 60u32, None::<u64>);
                    let mut monitor_hz = 60u32;
                    WIN_CTX.with(|cell| {
                        if let Ok(mut borrow) = cell.try_borrow_mut() {
                            if let Some(ctx) = borrow.as_mut() {
                                if dispatched_any_msg {
                                    ctx.ui.is_window_focused = GetForegroundWindow() == hwnd;
                                    let _busy = watchdog::begin_ui_busy(UiStage::Drain, 0);
                                    if ctx.ui.drain_messages(&mut ctx.renderer) {
                                        settings::refresh();
                                        ctx.dirty = true;
                                    }
                                    refresh_tray_menu_if_open(ctx);
                                }
                                {
                                    let _busy = watchdog::begin_ui_busy(UiStage::Render, 0);
                                    ctx.ui.hint_live_tick(!ctx.dirty);
                                    ctx.ui.step_and_render_ex(&mut ctx.renderer, dt, false);
                                }
                                watchdog::mark_ui_first_frame_ready();
                                ctx.dirty = false;
                                pacing = ctx.ui.effective_frame_pacing();
                                monitor_hz = ctx.monitor_hz;
                                if ctx.ui.should_hide_idle_cursor() {
                                    let _ = SetCursor(None);
                                }
                            }
                        } else {
                            crate::logger::warn("ui", "Skipped re-entrant WIN_CTX borrow in animating render");
                        }
                    });
                    // Drawing can move the focus into a text box.
                    sync_ime(hwnd);

                    // Commit deferred OS minimize outside WIN_CTX borrow right after the final
                    // opacity-0.0 frame presented, skipping frame wait so idle sleep engages immediately!
                    if flush_pending_os_minimize_if_needed(hwnd) {
                        vsync_pacer.reset();
                        continue;
                    }

                    // Single-source pacing:
                    // - Focused hardware VSync (`sync_interval > 0`): delegates to `VsyncPacer`, which lets
                    //   blocking hardware VSync drive freely, but falls back cleanly to the compositor vblank
                    //   or monotonic deadline grid after 4 consecutive sub-85% non-blocking `Present` returns
                    //   (preventing 200+ FPS spin on 144 Hz monitors when composition `Present` doesn't block).
                    // - Unfocused visible Lyrics & software-paced paths (`sync_interval == 0`): driven SOLELY
                    //   by the monotonic high-res waitable timer (`CREATE_WAITABLE_TIMER_HIGH_RESOLUTION`).
                    let resolved_hz = pacing.1;
                    let wait_ns = vsync_pacer.compute_wait_ns(
                        pacing,
                        Instant::now(),
                        frame_start,
                        win_compat::compositor_vblank_clock(),
                        crate::plugins::clock_shm::query_qpc(),
                        monitor_hz,
                    );

                    if wait_ns >= 250_000 {
                        if let Some(th) = hr_timer {
                            let due_100ns = -((wait_ns / 100) as i64);
                            if SetWaitableTimer(th, &due_100ns, 0, None, None, false).is_ok() {
                                // Mouse, keyboard, hotkeys and sent messages are handled at once (<0.1ms), so
                                // Win32 input never stalls. What they changed is drawn on the next regular
                                // frame; a slow playback tick (125-250 ms) is instead cut short to one
                                // monitor refresh. A frame per mouse report would be up to 8000 a second.
                                let handles = [th];
                                let input_came = windows::Win32::Foundation::WAIT_EVENT(1);
                                let wait_ms = ((wait_ns / 1_000_000) as u32)
                                    .saturating_add(16)
                                    .clamp(20, 500);
                                while MsgWaitForMultipleObjectsEx(
                                    Some(&handles),
                                    wait_ms,
                                    QS_ALLINPUT,
                                    MWMO_INPUTAVAILABLE,
                                ) == input_came
                                {
                                    while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                                        if msg.message == windows::Win32::UI::WindowsAndMessaging::WM_QUIT {
                                            running = false;
                                            break;
                                        }
                                        let _ = TranslateMessage(&msg);
                                        {
                                            let _busy =
                                                watchdog::begin_ui_busy(UiStage::WndProc, msg.message);
                                            DispatchMessageW(&msg);
                                        }
                                    }
                                    if !running {
                                        break;
                                    }
                                    if resolved_hz <= 35 {
                                        let rest_ns =
                                            crate::min_frame_wait_ns(frame_start.elapsed(), monitor_hz);
                                        let due_100ns = -((rest_ns / 100) as i64);
                                        if rest_ns >= 250_000
                                            && SetWaitableTimer(th, &due_100ns, 0, None, None, false)
                                                .is_ok()
                                        {
                                            let _ = WaitForSingleObject(th, 50);
                                        }
                                        break;
                                    }
                                }
                            }
                        } else {
                            std::thread::sleep(std::time::Duration::from_nanos(wait_ns));
                        }
                    }
                } else {
                    vsync_pacer.reset();
                    // === IDLE / SILENT STATE: Monitor-paced non-blocking present if dirty (prevents 300-1000Hz
                    //     paused mouse-move Present(0, 0) GPU storms!), then block in kernel `GetMessageW` (0.00% CPU/GPU!) ===
                    let (should_draw, idle_mon_hz) = if is_minimized {
                        (false, 60u32)
                    } else {
                        WIN_CTX.with(|cell| {
                            cell.try_borrow()
                                .ok()
                                .and_then(|b| {
                                    b.as_ref().map(|c| (c.dirty, c.monitor_hz.clamp(30, 240)))
                                })
                                .unwrap_or((false, 60))
                        })
                    };

                    if should_draw {
                        let wait_ns = crate::min_frame_wait_ns(last_frame.elapsed(), idle_mon_hz);
                        if wait_ns > 0 {
                            if let Some(th) = hr_timer {
                                let due_100ns = -((wait_ns / 100).max(1) as i64);
                                if SetWaitableTimer(th, &due_100ns, 0, None, None, false).is_ok() {
                                    let _ = WaitForSingleObject(th, 25);
                                }
                            }
                            // Drain any extra mouse/input messages that coalesced during the brief pacing wait
                            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                                if msg.message == windows::Win32::UI::WindowsAndMessaging::WM_QUIT {
                                    running = false;
                                    break;
                                }
                                let _ = TranslateMessage(&msg);
                                {
                                    let _busy =
                                        watchdog::begin_ui_busy(UiStage::WndProc, msg.message);
                                    DispatchMessageW(&msg);
                                }
                            }
                            if !running {
                                break;
                            }
                        }
                        if IsIconic(hwnd).as_bool() || !IsWindowVisible(hwnd).as_bool() {
                            continue;
                        }
                        let dt = last_frame.elapsed().as_secs_f32().clamp(0.004, 2.0);
                        last_frame = Instant::now();
                        WIN_CTX.with(|cell| {
                            if let Ok(mut borrow) = cell.try_borrow_mut() {
                                if let Some(ctx) = borrow.as_mut() {
                                    let _ = sync_window_geometry_if_needed(hwnd, ctx, false);
                                    ctx.ui.current_monitor_hz = ctx.monitor_hz;
                                    ctx.ui.current_monitor_phys_size = ctx.monitor_phys_size;
                                    ctx.ui.is_window_focused = GetForegroundWindow() == hwnd;
                                    {
                                        let _busy = watchdog::begin_ui_busy(UiStage::Drain, 0);
                                        if ctx.ui.drain_messages(&mut ctx.renderer) { settings::refresh(); }
                                    }
                                    {
                                        let _busy = watchdog::begin_ui_busy(UiStage::Render, 0);
                                        ctx.ui.step_and_render_ex(&mut ctx.renderer, dt, true);
                                    }
                                    watchdog::mark_ui_first_frame_ready();
                                    ctx.dirty = false;
                                }
                            } else {
                                crate::logger::warn("ui", "Skipped re-entrant WIN_CTX borrow in idle draw");
                            }
                        });
                        sync_ime(hwnd);
                        if flush_pending_os_minimize_if_needed(hwnd) {
                            continue;
                        }
                        // Re-check if that state change started an animation before sleeping!
                        let started_anim = WIN_CTX.with(|cell| {
                            cell.try_borrow()
                                .ok()
                                .and_then(|b| b.as_ref().map(|c| c.ui.needs_continuous_animation()))
                                .unwrap_or(false)
                        });
                        if started_anim && !is_minimized {
                            continue;
                        }
                    }

                    let mut idle_wake_ms: Option<u32> = None;
                    WIN_CTX.with(|cell| {
                        if let Ok(mut borrow) = cell.try_borrow_mut() {
                            if let Some(ctx) = borrow.as_mut() {
                                if is_minimized {
                                    ctx.ui.pause_motion_art_for_minimize();
                                    ctx.ui.lyrics_view.release_gpu_caches(&mut ctx.renderer);
                                    ctx.ui.viz_state.release_all_resources();
                                    ctx.renderer.release_visualizer_gpu_resources();
                                    ctx.renderer.release_row_fx_surfaces();
                                    ctx.renderer.trim_gpu_staging_if_dirty();
                                    idle_wake_ms = ctx.ui.hidden_video_wake_ms();
                                } else {
                                    idle_wake_ms = ctx.ui.next_idle_wake_ms();
                                }
                            }
                        }
                    });
                    if let Some(ms) = idle_wake_ms {
                        let _ = SetTimer(Some(hwnd), IDLE_WAKE_TIMER_ID, ms, None);
                    } else {
                        let _ = KillTimer(Some(hwnd), IDLE_WAKE_TIMER_ID);
                    }
                    if cloaked {
                        let _ = SetTimer(Some(hwnd), CLOAK_POLL_TIMER_ID, 100, None);
                    } else {
                        let _ = KillTimer(Some(hwnd), CLOAK_POLL_TIMER_ID);
                    }

                    // Restore OS default power throttling before blocking in GetMessageW!
                    eco_qos_guard.apply(is_minimized, false);
                    // Kernel-blocking wait: zero CPU, zero GPU until next OS input or async wakeup message!
                    let ret = GetMessageW(&mut msg, None, 0, 0);
                    if ret.0 <= 0 {
                        break;
                    }
                    let _ = TranslateMessage(&msg);
                    {
                        let _busy = watchdog::begin_ui_busy(UiStage::WndProc, msg.message);
                        DispatchMessageW(&msg);
                    }

                    // Drain any coalesced messages in the queue before rendering
                    while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                        if msg.message == windows::Win32::UI::WindowsAndMessaging::WM_QUIT {
                            running = false;
                            break;
                        }
                        let _ = TranslateMessage(&msg);
                        {
                            let _busy = watchdog::begin_ui_busy(UiStage::WndProc, msg.message);
                            DispatchMessageW(&msg);
                        }
                    }
                    // Time spent asleep is no frame time, but a frame drawn just now still counts for pacing.
                    last_frame = last_frame.max(Instant::now() - Duration::from_millis(16));
                }
            }

            watchdog::stop_ui_watchdog();
            eco_qos_guard.apply(true, false);
            if let Some(th) = hr_timer {
                let _ = windows::Win32::Foundation::CloseHandle(th);
            }

            // Drop UI & Direct2D resources cleanly before disconnecting audio/COM sessions
            crate::logger::info("exit", "Main loop exited; releasing UI and audio resources");
            WIN_CTX.with(|cell| {
                if let Ok(mut borrow) = cell.try_borrow_mut() {
                    if let Some(ctx) = borrow.as_mut() {
                        ctx.ui.report_last_play();
                    }
                    *borrow = None;
                }
            });
            audio_viz::set_viz_subscribed(false);
            crate::dolby_binaural::shutdown_legacy_routing_cleanly();
            let _ = am_agent::disconnect_agent();
            crate::plugins::mark_clean_shutdown();
            crate::logger::info("exit", "AM Light clean shutdown complete");
        }
    }
}

#[cfg(feature = "full-app")]
pub fn run() {
    #[cfg(target_os = "windows")]
    win_app::run_native_app();
}

#[cfg(all(test, feature = "full-app"))]
mod tray_tests {
    use super::{
        encode_tray_info_body_utf16, encode_tray_info_title_utf16, encode_tray_tip_utf16,
        format_tray_tooltip,
    };

    #[test]
    fn tray_song_label_is_short_and_safe_in_a_menu() {
        assert_eq!(super::tray_song_label("  ", "Artist"), None);
        assert_eq!(super::tray_song_label("Song", ""), Some("Song".to_string()));
        assert_eq!(
            super::tray_song_label("Rock & Roll", "A&B"),
            Some("Rock && Roll - A&&B".to_string())
        );
        let long = super::tray_song_label(&"长".repeat(60), "某人").unwrap();
        assert_eq!(long.chars().count(), 43);
        assert!(long.ends_with('…'));
    }

    #[test]
    fn tray_tooltip_formatting_and_utf16_truncation_safety() {
        assert_eq!(format_tray_tooltip(""), "AM Light");
        assert_eq!(format_tray_tooltip("   "), "AM Light");
        assert_eq!(format_tray_tooltip("晴天"), "AM Light - 晴天");

        // 126 ASCII chars + 1 supplementary emoji (2 UTF-16 units) must stop at 126, never splitting the surrogate!
        let boundary = format!("{}🎵", "a".repeat(126));
        let encoded = encode_tray_tip_utf16(&boundary);
        let nul_pos = encoded.iter().position(|&u| u == 0).expect("NUL terminator");
        assert_eq!(nul_pos, 126);
        assert_eq!(
            String::from_utf16(&encoded[..nul_pos]).expect("valid UTF-16"),
            "a".repeat(126)
        );

        // Long CJK title truncates cleanly at 127 UTF-16 code units + NUL
        let long_cjk = format_tray_tooltip(&"星".repeat(200));
        let encoded_cjk = encode_tray_tip_utf16(&long_cjk);
        let nul_cjk = encoded_cjk.iter().position(|&u| u == 0).expect("NUL terminator");
        assert_eq!(nul_cjk, 127);
        assert!(String::from_utf16(&encoded_cjk[..nul_cjk]).is_ok());
    }

    #[test]
    fn tray_balloon_utf16_encoding_and_surrogate_truncation_safety() {
        let title = "AM Light 已最小化到托盘";
        let body = "点击托盘图标可恢复窗口";

        let enc_title = encode_tray_info_title_utf16(title);
        let title_nul = enc_title
            .iter()
            .position(|&u| u == 0)
            .expect("title NUL terminator");
        assert_eq!(
            String::from_utf16(&enc_title[..title_nul]).expect("valid UTF-16 title"),
            title
        );

        let enc_body = encode_tray_info_body_utf16(body);
        let body_nul = enc_body
            .iter()
            .position(|&u| u == 0)
            .expect("body NUL terminator");
        assert_eq!(
            String::from_utf16(&enc_body[..body_nul]).expect("valid UTF-16 body"),
            body
        );

        // Surrogate-pair boundary for szInfoTitle ([u16; 64] -> max 63 units): 62 ASCII + 2-unit emoji stops at 62
        let title_boundary = format!("{}🎵", "x".repeat(62));
        let enc_tb = encode_tray_info_title_utf16(&title_boundary);
        let tb_nul = enc_tb.iter().position(|&u| u == 0).expect("NUL");
        assert_eq!(tb_nul, 62);
        assert_eq!(
            String::from_utf16(&enc_tb[..tb_nul]).expect("valid UTF-16"),
            "x".repeat(62)
        );

        // Surrogate-pair boundary for szInfo ([u16; 256] -> max 255 units): 254 ASCII + 2-unit emoji stops at 254
        let body_boundary = format!("{}🎵", "y".repeat(254));
        let enc_bb = encode_tray_info_body_utf16(&body_boundary);
        let bb_nul = enc_bb.iter().position(|&u| u == 0).expect("NUL");
        assert_eq!(bb_nul, 254);
        assert_eq!(
            String::from_utf16(&enc_bb[..bb_nul]).expect("valid UTF-16"),
            "y".repeat(254)
        );

        // Oversized CJK strings truncate cleanly at 63 and 255 with NUL termination
        let long_title = encode_tray_info_title_utf16(&"托".repeat(100));
        assert_eq!(long_title.iter().position(|&u| u == 0), Some(63));
        assert!(String::from_utf16(&long_title[..63]).is_ok());

        let long_body = encode_tray_info_body_utf16(&"盘".repeat(400));
        assert_eq!(long_body.iter().position(|&u| u == 0), Some(255));
        assert!(String::from_utf16(&long_body[..255]).is_ok());
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn wm_app_tray_restore_window_is_unique_among_all_wm_app_messages() {
        use crate::app_ui::{
            WM_APP_GLOBAL_HOTKEY_FALLBACK, WM_APP_SYNC_FULLSCREEN_WINDOW,
            WM_APP_SYNC_GLOBAL_HOTKEYS, WM_APP_SYNC_MINIMAL_WINDOW, WM_APP_SYNC_WINDOW_THEME,
            WM_APP_TRAY_FORCE_EXIT, WM_APP_TRAY_HIDE_WINDOW, WM_APP_TRAY_POPUP_ACTION,
            WM_APP_TRAY_POPUP_CLOSED, WM_APP_TRAY_RESTORE_WINDOW, WM_APP_TRAY_TOGGLE_WINDOW,
            WM_APP_TRAY_UPDATE_TOOLTIP,
        };
        use crate::audio_viz::WM_APP_AUDIO_WAKE;
        use crate::desktop_lyrics::WM_APP_DESKTOP_LYRICS_CMD;
        use std::collections::HashSet;

        const WM_TRAYICON_VAL: u32 = 0x8000 + 42;
        let ids = [
            WM_APP_SYNC_MINIMAL_WINDOW,
            WM_APP_TRAY_HIDE_WINDOW,
            WM_APP_TRAY_FORCE_EXIT,
            WM_APP_TRAY_UPDATE_TOOLTIP,
            WM_APP_TRAY_RESTORE_WINDOW,
            WM_APP_TRAY_TOGGLE_WINDOW,
            WM_APP_TRAY_POPUP_ACTION,
            WM_APP_TRAY_POPUP_CLOSED,
            WM_APP_SYNC_FULLSCREEN_WINDOW,
            WM_APP_SYNC_WINDOW_THEME,
            WM_APP_SYNC_GLOBAL_HOTKEYS,
            crate::app_ui::WM_APP_SETTINGS_WINDOW,
            crate::app_ui::WM_APP_PERF_MONITOR_CMD,
            WM_APP_GLOBAL_HOTKEY_FALLBACK,
            WM_APP_DESKTOP_LYRICS_CMD,
            WM_APP_AUDIO_WAKE,
            WM_TRAYICON_VAL,
        ];
        let unique: HashSet<u32> = ids.iter().copied().collect();
        assert_eq!(unique.len(), ids.len(), "duplicate WM_APP_* message IDs detected");
        for id in ids {
            assert!(
                (0x8000..0xC000).contains(&id),
                "message ID 0x{id:04X} outside WM_APP range"
            );
        }
        assert_eq!(WM_APP_TRAY_RESTORE_WINDOW, 0x801F);
        assert_eq!(WM_APP_SYNC_FULLSCREEN_WINDOW, 0x8020);
    }

    #[test]
    fn physical_size_from_monitor_rect_handles_standard_multi_monitor_and_fallbacks() {
        use crate::physical_size_from_monitor_rect;

        // Standard primary monitors (1080p, 2K/1440p, 4K, Ultrawide)
        assert_eq!(physical_size_from_monitor_rect(0, 0, 1920, 1080), (1920, 1080));
        assert_eq!(physical_size_from_monitor_rect(0, 0, 2560, 1440), (2560, 1440));
        assert_eq!(physical_size_from_monitor_rect(0, 0, 3840, 2160), (3840, 2160));
        assert_eq!(physical_size_from_monitor_rect(0, 0, 3440, 1440), (3440, 1440));

        // Secondary monitors at negative or positive virtual-desktop offsets
        assert_eq!(physical_size_from_monitor_rect(-3840, 0, 0, 2160), (3840, 2160));
        assert_eq!(physical_size_from_monitor_rect(1920, -360, 5760, 1800), (3840, 2160));
        assert_eq!(physical_size_from_monitor_rect(-1440, -2560, 0, 0), (1440, 2560));

        // Degenerate / empty / inverted rectangles fall back safely to (1920, 1080)
        assert_eq!(physical_size_from_monitor_rect(0, 0, 0, 0), (1920, 1080));
        assert_eq!(physical_size_from_monitor_rect(100, 100, 100, 1080), (1920, 1080));
        assert_eq!(physical_size_from_monitor_rect(100, 100, 1920, 100), (1920, 1080));
        assert_eq!(physical_size_from_monitor_rect(500, 100, 100, 500), (1920, 1080));
        assert_eq!(physical_size_from_monitor_rect(0, 500, 1920, 100), (1920, 1080));
    }

    #[test]
    fn xbutton1_wparam_matches_only_side_back_button() {
        use crate::is_xbutton1_wparam;

        // XBUTTON1 (HIWORD == 1), with or without low-word modifier flags (MK_SHIFT, MK_CONTROL, etc.)
        assert!(is_xbutton1_wparam(1usize << 16));
        assert!(is_xbutton1_wparam((1usize << 16) | 0x002C));
        assert!(is_xbutton1_wparam((1usize << 16) | 0xFFFF));

        // XBUTTON2 (HIWORD == 2) and other values must NOT match XBUTTON1
        assert!(!is_xbutton1_wparam(2usize << 16));
        assert!(!is_xbutton1_wparam((2usize << 16) | 0x0040));
        assert!(!is_xbutton1_wparam(0));
        assert!(!is_xbutton1_wparam(1));
        assert!(!is_xbutton1_wparam(3usize << 16));
    }

    #[test]
    fn alt_left_back_shortcut_matches_only_bare_alt_left() {
        use crate::is_alt_left_back_shortcut;

        const VK_LEFT_CODE: u16 = 0x25;
        const VK_RIGHT_CODE: u16 = 0x27;
        const VK_F4_CODE: u16 = 0x73;
        const VK_SPACE_CODE: u16 = 0x20;
        const VK_TAB_CODE: u16 = 0x09;

        #[cfg(target_os = "windows")]
        assert_eq!(
            windows::Win32::UI::Input::KeyboardAndMouse::VK_LEFT.0,
            VK_LEFT_CODE
        );

        // Exact match: Alt + Left without Ctrl or Shift
        assert!(is_alt_left_back_shortcut(VK_LEFT_CODE, true, false, false));

        // Reject missing Alt or extra modifiers
        assert!(!is_alt_left_back_shortcut(VK_LEFT_CODE, false, false, false));
        assert!(!is_alt_left_back_shortcut(VK_LEFT_CODE, true, true, false));
        assert!(!is_alt_left_back_shortcut(VK_LEFT_CODE, true, false, true));
        assert!(!is_alt_left_back_shortcut(VK_LEFT_CODE, true, true, true));

        // Reject other system shortcuts so Alt+F4 / Alt+Space / Alt+Tab / Alt+Right pass to OS
        assert!(!is_alt_left_back_shortcut(VK_RIGHT_CODE, true, false, false));
        assert!(!is_alt_left_back_shortcut(VK_F4_CODE, true, false, false));
        assert!(!is_alt_left_back_shortcut(VK_SPACE_CODE, true, false, false));
        assert!(!is_alt_left_back_shortcut(VK_TAB_CODE, true, false, false));
    }

    #[test]
    fn fullscreen_shortcuts_match_only_bare_f11_and_alt_enter() {
        use crate::{is_alt_enter_fullscreen_shortcut, is_f11_fullscreen_shortcut};

        const VK_F11_CODE: u16 = 0x7A;
        const VK_RETURN_CODE: u16 = 0x0D;
        const VK_F12_CODE: u16 = 0x7B;

        #[cfg(target_os = "windows")]
        {
            assert_eq!(
                windows::Win32::UI::Input::KeyboardAndMouse::VK_F11.0,
                VK_F11_CODE
            );
            assert_eq!(
                windows::Win32::UI::Input::KeyboardAndMouse::VK_RETURN.0,
                VK_RETURN_CODE
            );
        }

        // Exact F11 match (no modifiers)
        assert!(is_f11_fullscreen_shortcut(VK_F11_CODE, false, false, false));
        assert!(!is_f11_fullscreen_shortcut(VK_F11_CODE, true, false, false));
        assert!(!is_f11_fullscreen_shortcut(VK_F11_CODE, false, true, false));
        assert!(!is_f11_fullscreen_shortcut(VK_F11_CODE, false, false, true));
        assert!(!is_f11_fullscreen_shortcut(VK_F12_CODE, false, false, false));

        // Exact Alt+Enter match (Alt only, no Ctrl/Shift)
        assert!(is_alt_enter_fullscreen_shortcut(VK_RETURN_CODE, true, false, false));
        assert!(!is_alt_enter_fullscreen_shortcut(VK_RETURN_CODE, false, false, false));
        assert!(!is_alt_enter_fullscreen_shortcut(VK_RETURN_CODE, true, true, false));
        assert!(!is_alt_enter_fullscreen_shortcut(VK_RETURN_CODE, true, false, true));
        assert!(!is_alt_enter_fullscreen_shortcut(VK_F11_CODE, true, false, false));
    }

    #[test]
    fn fullscreen_borderless_style_and_placement_restore_normal_and_maximized() {
        use crate::{
            compute_fullscreen_restore_plan, fullscreen_borderless_style, SavedFullscreenWindow,
        };

        const WS_POPUP_BITS: isize = 0x8000_0000u32 as i32 as isize;
        const WS_THICKFRAME_BITS: isize = 0x0004_0000;
        const WS_MINIMIZEBOX_BITS: isize = 0x0002_0000;
        const WS_MAXIMIZEBOX_BITS: isize = 0x0001_0000;
        const WS_SYSMENU_BITS: isize = 0x0008_0000;
        const WS_MAXIMIZE_BITS: isize = 0x0100_0000;

        let base_style =
            WS_POPUP_BITS | WS_THICKFRAME_BITS | WS_MINIMIZEBOX_BITS | WS_MAXIMIZEBOX_BITS | WS_SYSMENU_BITS;
        let stripped = fullscreen_borderless_style(base_style | WS_MAXIMIZE_BITS);
        assert_eq!(stripped & WS_THICKFRAME_BITS, 0, "WS_THICKFRAME must be stripped");
        assert_eq!(stripped & WS_MAXIMIZEBOX_BITS, 0, "WS_MAXIMIZEBOX must be stripped");
        assert_eq!(stripped & WS_MAXIMIZE_BITS, 0, "WS_MAXIMIZE must be stripped");
        assert_ne!(stripped & WS_POPUP_BITS, 0, "WS_POPUP must remain set");
        assert_ne!(stripped & WS_MINIMIZEBOX_BITS, 0, "WS_MINIMIZEBOX must remain set");
        assert_ne!(stripped & WS_SYSMENU_BITS, 0, "WS_SYSMENU must remain set");

        // Normal (non-maximized) saved placement restores exact rect & style with show_maximized=false
        let saved_normal = SavedFullscreenWindow {
            style: base_style,
            ex_style: 0x0020_0000,
            was_maximized: false,
            normal_left: 140,
            normal_top: 90,
            normal_width: 1280,
            normal_height: 820,
        };
        let plan_normal = compute_fullscreen_restore_plan(Some(saved_normal), Some((0, 0, 1920, 1040)), 1.0);
        assert_eq!(plan_normal.style, Some(base_style));
        assert_eq!(plan_normal.ex_style, Some(0x0020_0000));
        assert_eq!((plan_normal.left, plan_normal.top, plan_normal.width, plan_normal.height), (140, 90, 1280, 820));
        assert!(!plan_normal.show_maximized);

        let compact = SavedFullscreenWindow {
            normal_width: 420,
            normal_height: 600,
            ..saved_normal
        };
        let restored = compute_fullscreen_restore_plan(Some(compact), None, 1.0);
        assert_eq!((restored.width, restored.height), (420, 600));
        let scaled = compute_fullscreen_restore_plan(Some(compact), None, 1.75);
        assert_eq!((scaled.width, scaled.height), (735, 1050));

        // Previously-maximized saved placement restores clean non-maximized style + normal rect + show_maximized=true
        let saved_max = SavedFullscreenWindow {
            style: base_style | WS_MAXIMIZE_BITS,
            ex_style: 0x0020_0000,
            was_maximized: true,
            normal_left: 200,
            normal_top: 120,
            normal_width: 1180,
            normal_height: 760,
        };
        let plan_max = compute_fullscreen_restore_plan(Some(saved_max), Some((0, 0, 2560, 1400)), 1.25);
        assert_eq!(plan_max.style, Some(base_style), "WS_MAXIMIZE bit must be cleared before SW_MAXIMIZE");
        assert_eq!((plan_max.left, plan_max.top, plan_max.width, plan_max.height), (200, 120, 1180, 760));
        assert!(plan_max.show_maximized);

        // Fallback when saved is None centers safely inside monitor work area
        let fallback = compute_fullscreen_restore_plan(None, Some((0, 0, 1920, 1040)), 1.0);
        assert_eq!(fallback.style, None);
        assert!(!fallback.show_maximized);
        assert_eq!((fallback.width, fallback.height), (1240, 800));
        assert_eq!((fallback.left, fallback.top), (340, 120));
    }

    #[test]
    fn tray_tooltip_gate_deduplicates_throttles_bypasses_reset_and_resets_cleanly() {
        use crate::{TrayTooltipDecision, TrayTooltipGate, TRAY_TOOLTIP_MIN_INTERVAL};
        use std::time::{Duration, Instant};

        let t0 = Instant::now();
        // Initial unthrottled startup state deduplicates default tooltip but applies first track immediately.
        let mut gate = TrayTooltipGate::with_applied_unthrottled(format_tray_tooltip(""));
        assert_eq!(gate.evaluate("AM Light", t0), TrayTooltipDecision::SkipIdentical);
        assert_eq!(gate.evaluate("AM Light - Track A", t0), TrayTooltipDecision::ApplyNow);

        // If the RPC failed (record_applied NOT called), cache stays untouched and next attempt still applies.
        assert_eq!(gate.last_applied_tooltip(), Some("AM Light"));
        assert_eq!(gate.evaluate("AM Light - Track A", t0), TrayTooltipDecision::ApplyNow);

        // Once applied, identical updates skip RPC completely.
        gate.record_applied("AM Light - Track A".to_string(), t0);
        assert_eq!(
            gate.evaluate("AM Light - Track A", t0 + Duration::from_millis(50)),
            TrayTooltipDecision::SkipIdentical
        );

        // Rapid burst within 300ms is throttled with remaining duration.
        assert_eq!(
            gate.evaluate("AM Light - Track B", t0 + Duration::from_millis(120)),
            TrayTooltipDecision::Throttle(Duration::from_millis(180))
        );

        // Empty / default reset tooltip bypasses the 300ms burst throttle immediately.
        assert_eq!(
            gate.evaluate("AM Light", t0 + Duration::from_millis(120)),
            TrayTooltipDecision::ApplyNow
        );
        assert_eq!(
            gate.evaluate("", t0 + Duration::from_millis(120)),
            TrayTooltipDecision::ApplyNow
        );

        // After >= 300ms cooldown, track update proceeds normally.
        let t1 = t0 + TRAY_TOOLTIP_MIN_INTERVAL;
        assert_eq!(gate.evaluate("AM Light - Track B", t1), TrayTooltipDecision::ApplyNow);
        gate.record_applied("AM Light - Track B".to_string(), t1);

        // Reset (e.g. TaskbarCreated / tray icon recreate) clears both cache and throttle window.
        gate.reset();
        assert_eq!(gate.last_applied_tooltip(), None);
        assert_eq!(
            gate.evaluate("AM Light - Track B", t1 + Duration::from_millis(10)),
            TrayTooltipDecision::ApplyNow
        );
    }

    #[test]
    fn classify_dropped_paths_includes_directories_audio_and_lyrics_with_cap() {
        use crate::{classify_dropped_paths, MAX_DROPPED_FILES_PER_EVENT};
        use std::path::PathBuf;

        let unique = format!(
            "am_light_drop_test_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        );
        let temp_dir = std::env::temp_dir().join(unique);
        std::fs::create_dir_all(&temp_dir).expect("create temp test dir");

        let audio_flac = temp_dir.join("track.flac");
        let audio_opus = temp_dir.join("track.opus");
        let lyrics_lrc = temp_dir.join("track.lrc");
        let lyrics_ttml = temp_dir.join("track.ttml");

        // Directory alone routes to media/dir list (not first_lyrics_path)
        let (media_only_dir, lyr_only_dir) = classify_dropped_paths(vec![temp_dir.clone()]);
        assert_eq!(media_only_dir, vec![temp_dir.clone()]);
        assert_eq!(lyr_only_dir, None);

        // Mix of directory, supported audio, and lyrics keeps dir + audio together and captures first lyrics
        let (mixed_media, mixed_lyr) = classify_dropped_paths(vec![
            temp_dir.clone(),
            audio_flac.clone(),
            lyrics_lrc.clone(),
            audio_opus.clone(),
            lyrics_ttml.clone(),
        ]);
        assert_eq!(mixed_media, vec![temp_dir.clone(), audio_flac.clone(), audio_opus.clone()]);
        assert_eq!(mixed_lyr, Some(lyrics_lrc.clone()));

        // Lyrics-only drop preserves existing lyrics import fallback
        let (lyr_media, lyr_only) = classify_dropped_paths(vec![lyrics_lrc.clone()]);
        assert!(lyr_media.is_empty());
        assert_eq!(lyr_only, Some(lyrics_lrc));

        // Safety cap enforces MAX_DROPPED_FILES_PER_EVENT (256)
        let flood: Vec<PathBuf> = (0..(MAX_DROPPED_FILES_PER_EVENT + 40))
            .map(|i| temp_dir.join(format!("song_{i}.mp3")))
            .collect();
        let (capped, _) = classify_dropped_paths(flood);
        assert_eq!(capped.len(), MAX_DROPPED_FILES_PER_EVENT);

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn recover_tray_icon_registration_covers_refresh_readd_retry_fallback_and_failure() {
        use crate::{recover_tray_icon_registration, TrayRegistrationOutcome};

        // 1. Direct NIM_MODIFY refresh succeeds without deleting or re-adding
        let mut deleted = 0usize;
        let mut added_primary = 0usize;
        let mut added_fallback = 0usize;
        let mut retries = 0usize;
        let out = recover_tray_icon_registration(
            || true,
            || deleted += 1,
            || {
                added_primary += 1;
                true
            },
            || {
                added_fallback += 1;
                true
            },
            || retries += 1,
        );
        assert_eq!(out, TrayRegistrationOutcome::Refreshed);
        assert!(out.is_ready());
        assert_eq!((deleted, added_primary, added_fallback, retries), (0, 0, 0, 0));

        // 2. Refresh fails -> deletes stale icon and re-adds primary icon immediately
        let ops = std::cell::RefCell::new(Vec::new());
        let out = recover_tray_icon_registration(
            || {
                ops.borrow_mut().push("refresh");
                false
            },
            || ops.borrow_mut().push("delete"),
            || {
                ops.borrow_mut().push("add_primary");
                true
            },
            || {
                ops.borrow_mut().push("add_fallback");
                true
            },
            || ops.borrow_mut().push("retry_wait"),
        );
        assert_eq!(out, TrayRegistrationOutcome::ReaddedPrimary);
        assert!(out.is_ready());
        assert_eq!(*ops.borrow(), vec!["refresh", "delete", "add_primary"]);

        // 3. First primary add fails transiently -> waits, deletes stale, succeeds on retry
        let mut primary_attempts = 0usize;
        let ops = std::cell::RefCell::new(Vec::new());
        let out = recover_tray_icon_registration(
            || {
                ops.borrow_mut().push("refresh");
                false
            },
            || ops.borrow_mut().push("delete"),
            || {
                ops.borrow_mut().push("add_primary");
                primary_attempts += 1;
                primary_attempts == 2
            },
            || {
                ops.borrow_mut().push("add_fallback");
                true
            },
            || ops.borrow_mut().push("retry_wait"),
        );
        assert_eq!(out, TrayRegistrationOutcome::ReaddedPrimaryAfterRetry);
        assert!(out.is_ready());
        assert_eq!(
            *ops.borrow(),
            vec!["refresh", "delete", "add_primary", "retry_wait", "delete", "add_primary"]
        );

        // 4. Primary icon rejected -> falls back to system icon handle
        let ops = std::cell::RefCell::new(Vec::new());
        let out = recover_tray_icon_registration(
            || {
                ops.borrow_mut().push("refresh");
                false
            },
            || ops.borrow_mut().push("delete"),
            || {
                ops.borrow_mut().push("add_primary");
                false
            },
            || {
                ops.borrow_mut().push("add_fallback");
                true
            },
            || ops.borrow_mut().push("retry_wait"),
        );
        assert_eq!(out, TrayRegistrationOutcome::ReaddedFallbackIcon);
        assert!(out.is_ready());
        assert_eq!(
            *ops.borrow(),
            vec![
                "refresh",
                "delete",
                "add_primary",
                "retry_wait",
                "delete",
                "add_primary",
                "delete",
                "add_fallback"
            ]
        );

        // 5. All registration attempts fail -> returns Failed so caller falls back to SW_MINIMIZE
        let out = recover_tray_icon_registration(|| false, || {}, || false, || false, || {});
        assert_eq!(out, TrayRegistrationOutcome::Failed);
        assert!(!out.is_ready());
    }
}

#[cfg(test)]
mod frame_pacing_tests {
    use super::{min_frame_wait_ns, vsync_wait_ns, SessionScreen, VblankClock};
    use std::time::Duration;

    #[test]
    fn a_locked_disconnected_or_dark_screen_is_out_of_sight() {
        let mut s = SessionScreen::default();
        assert!(!s.is_out_of_sight());
        // Fast user switching locks as well; both have to end.
        s.on_session_change(7);
        s.on_session_change(2);
        s.on_session_change(1);
        assert!(s.is_out_of_sight());
        s.on_session_change(8);
        assert!(!s.is_out_of_sight());
        s.on_display_status(2);
        assert!(!s.is_out_of_sight(), "dimmed is still readable");
        s.on_display_status(0);
        assert!(s.is_out_of_sight());
        s.on_display_status(1);
        s.on_session_change(5);
        assert_eq!(s, SessionScreen::default());
        // Whoever unlocks sees the screen, even if the end of the other two was never reported.
        for event in [2, 7, 8] {
            s.on_display_status(0);
            s.on_session_change(event);
        }
        assert!(!s.is_out_of_sight());
    }

    /// The messages are sent into a sleeping main loop, which only a posted one wakes.
    #[test]
    #[cfg(all(target_os = "windows", feature = "full-app"))]
    fn a_window_that_comes_back_into_sight_asks_for_a_new_picture() {
        use super::win_app::update_screen;
        use windows::core::w;
        use windows::Win32::Graphics::Gdi::{GetUpdateRect, ValidateRect};
        use windows::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_POPUP, WS_VISIBLE,
        };
        unsafe {
            let hwnd = CreateWindowExW(
                WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
                w!("STATIC"),
                w!(""),
                WS_POPUP | WS_VISIBLE,
                -4000,
                -4000,
                40,
                40,
                None,
                None,
                None,
                None,
            )
            .unwrap();
            let _ = ValidateRect(Some(hwnd), None);
            let asked = || GetUpdateRect(hwnd, None, false).as_bool();
            update_screen(hwnd, |s| s.on_display_status(0));
            update_screen(hwnd, |s| s.on_session_change(7));
            update_screen(hwnd, |s| s.on_display_status(1));
            assert!(!asked(), "still locked");
            update_screen(hwnd, |s| s.on_session_change(8));
            assert!(asked());
            let _ = ValidateRect(Some(hwnd), None);
            update_screen(hwnd, |s| s.on_display_status(2));
            assert!(!asked(), "it was never gone");
            let _ = DestroyWindow(hwnd);
        }
    }

    #[test]
    fn vsync_wait_lands_on_vblanks_without_drifting() {
        const FREQ: i64 = 10_000_000;
        for (mon, true_hz) in [
            (59u32, 59.94f64),
            (60, 59.94),
            (60, 60.0),
            (120, 119.88),
            (143, 143.98),
            (165, 164.8),
            (240, 239.76),
        ] {
            let period = (FREQ as f64 / true_hz).round() as i64;
            let clock = VblankClock { vblank: 7_777, period, ticks_per_sec: FREQ };
            for k in 1..=2i64 {
                // Every frame renders for 2 ms and the timer fires 0.4 ms late.
                let mut start = clock.vblank + 50 * period + 4_000;
                for frame in 1..=2_000i64 {
                    let now = start + 20_000;
                    let wait = vsync_wait_ns(
                        Some(clock),
                        now,
                        Duration::from_nanos(20_000 * 100),
                        k as u32,
                        mon,
                    );
                    start = now + wait as i64 / 100 + 4_000;
                    let refreshes = (start - clock.vblank) / period - 50;
                    assert_eq!(refreshes, frame * k, "{mon} Hz, every {k} refreshes");
                }
            }
        }
    }

    #[test]
    fn vsync_wait_leaves_room_for_present_without_a_matching_clock() {
        let elapsed = Duration::from_millis(3);
        let other_monitor = VblankClock { vblank: 1, period: 69_444, ticks_per_sec: 10_000_000 };
        for clock in [None, Some(other_monitor)] {
            let wait = vsync_wait_ns(clock, 1_000_000, elapsed, 1, 60);
            assert!((11_500_000..12_500_000).contains(&wait), "{wait}");
            assert_eq!(vsync_wait_ns(clock, 1_000_000, Duration::from_millis(17), 1, 60), 0);
        }
    }

    #[test]
    fn input_driven_frames_stay_within_the_refresh_rate() {
        assert_eq!(min_frame_wait_ns(Duration::from_millis(2), 100), 8_000_000);
        assert_eq!(min_frame_wait_ns(Duration::from_millis(16), 144), 0);
        assert_eq!(min_frame_wait_ns(Duration::from_secs(3600), 60), 0);
    }

    #[test]
    fn vsync_pacer_caps_nonblocking_144hz_and_avoids_false_triggers() {
        use super::VsyncPacer;
        let t0 = std::time::Instant::now();
        let period_144 = 10_000_000 / 144;
        let clock_144 = VblankClock {
            vblank: 1_000_000,
            period: period_144,
            ticks_per_sec: 10_000_000,
        };

        // 1. Non-blocking Present(1, 0) returning in 4.2 ms (previously bypassed 45% check -> 238 FPS!)
        let mut p = VsyncPacer::default();
        let mut waits = Vec::new();
        for i in 0..8 {
            let fs = t0 + Duration::from_millis(i * 10);
            let now = fs + Duration::from_micros(4_200);
            waits.push(p.compute_wait_ns((1, 144, None), now, fs, Some(clock_144), 1_000_000 + 42_000, 144));
        }
        assert_eq!(&waits[..3], &[0, 0, 0], "waits for 4 consecutive fast frames");
        assert!(p.is_sw_fallback_active(), "4th 4.2ms frame at 144Hz must engage fallback");
        assert!(waits[3] > 1_500_000 && waits[3] < 7_500_000, "wait_ns={}", waits[3]);

        // Mismatched / VRR clock falls back to monotonic deadline grid (~2.74 ms remaining).
        let mut p_vrr = VsyncPacer::default();
        let mut last_wait = 0;
        for i in 0..5 {
            let fs = t0 + Duration::from_micros(i * 6_944);
            let now = fs + Duration::from_micros(4_200);
            last_wait = p_vrr.compute_wait_ns((1, 144, None), now, fs, None, 0, 144);
        }
        assert!(p_vrr.is_sw_fallback_active());
        assert!(
            (2_400_000..=3_100_000).contains(&last_wait),
            "expected ~2.74ms wait at 144Hz after 4.2ms render, got {last_wait}"
        );

        // 2. Genuine blocking hardware VSync (~6.94 ms with occasional 5.5 ms catch-up) never triggers.
        let mut p_hw = VsyncPacer::default();
        for d_us in [6_944u64, 7_050, 5_500, 5_500, 6_944, 6_944, 5_500, 6_944] {
            let now = t0 + Duration::from_micros(d_us);
            assert_eq!(p_hw.compute_wait_ns((1, 144, None), now, t0, Some(clock_144), 1_000_000, 144), 0);
        }
        assert!(!p_hw.is_sw_fallback_active());

        // 3. Adaptive 60/72 on 144 Hz (sync=2, hz=72) with non-blocking 6.94 ms Present engages & paces to 72 Hz.
        let mut p_72 = VsyncPacer::default();
        let mut w72 = 0;
        for i in 0..5 {
            let fs = t0 + Duration::from_micros(i * 13_888);
            let now = fs + Duration::from_micros(6_944);
            w72 = p_72.compute_wait_ns((2, 72, Some(13_888_888)), now, fs, None, 0, 144);
        }
        assert!(p_72.is_sw_fallback_active());
        assert!((6_500_000..=7_300_000).contains(&w72), "expected ~6.94ms wait at 72Hz, got {w72}");

        // 4. Disengages cleanly after 2 consecutive blocking (>=95%) frames.
        for _ in 0..2 {
            let now = t0 + Duration::from_micros(13_600);
            assert_eq!(p_72.compute_wait_ns((2, 72, Some(13_888_888)), now, t0, None, 0, 144), 0);
        }
        assert!(!p_72.is_sw_fallback_active());
    }
}
