//! Adaptive Performance Policy Core & 1 Hz Zero-Blocking Telemetry Monitor.
//!
//! - `PerfPolicyConfig` / `PerfPolicyMode`: 100% backwards-compatible `#[serde(default)]` settings.
//! - `PerfTelemetryMonitor`: 1 Hz background worker sampling RAM (`GlobalMemoryStatusEx`),
//!   CPU (`GetSystemTimes` 1s delta), and GPU (`pdh.dll` `\GPU Engine(*)\Utilization Percentage`
//!   loaded dynamically via `LoadLibraryExW`/`GetProcAddress`, falling back to frame-ratio GPU %
//!   if PDH is unavailable), plus lock-free atomic VRAM % reported by the DXGI renderer.
//! - `PerfPolicyEngine`: pure, deterministic, fast-degrade / slow-recover hysteresis state machine
//!   with 250 ms smooth `glass_refraction_alpha` transition.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

// ============================================================================
// Constants & Tuning Bounds (matching confirmed adaptive performance plan)
// ============================================================================

pub const DROP_WINDOW_MIN_SEC: f32 = 1.0;
pub const DROP_WINDOW_MAX_SEC: f32 = 5.0;
pub const DROP_WINDOW_DEFAULT_SEC: f32 = 2.0;

pub const HW_LOAD_THRESHOLD_MIN_PCT: u8 = 60;
pub const HW_LOAD_THRESHOLD_MAX_PCT: u8 = 90;
pub const HW_LOAD_THRESHOLD_DEFAULT_PCT: u8 = 80;
pub const HW_LOAD_THRESHOLD_PRESETS: [u8; 6] = [60, 70, 75, 80, 85, 90];

pub const MEM_PRESSURE_THRESHOLD_MIN_PCT: u8 = 65;
pub const MEM_PRESSURE_THRESHOLD_MAX_PCT: u8 = 92;
pub const MEM_PRESSURE_THRESHOLD_DEFAULT_PCT: u8 = 80;

pub const CPU_AMPLE_CEILING_MIN_PCT: u8 = 40;
pub const CPU_AMPLE_CEILING_MAX_PCT: u8 = 80;
pub const CPU_AMPLE_CEILING_DEFAULT_PCT: u8 = 60;

/// Frame time exceeds budget by > 20% (`frame_ms > budget_ms * 1.20`) counts as a frame drop.
pub const FRAME_DROP_BUDGET_RATIO: f32 = 1.20;
/// Hysteresis margin below trigger threshold required for recovery (`threshold - 12%`).
pub const RECOVERY_HYSTERESIS_PCT: u8 = 12;
/// Sustained clean period required before smoothly recovering from degradation.
pub const RECOVERY_HOLD_SEC: f32 = 15.0;
/// Sustained memory-tight + CPU-ample window required before triggering Rule B.
pub const RULE_B_HOLD_SEC: f32 = 2.0;
/// Smooth fade duration (seconds) for liquid-glass refraction alpha `1.0 <-> 0.0`.
pub const GLASS_FADE_SEC: f32 = 0.25;
/// Periodic interval between deferred heavy trim pulses while Rule B or PowerSaver is active
/// AND heavy trim is permitted (minimized, route switch, or sustained `>= 30s` idle).
pub const AGGRESSIVE_TRIM_INTERVAL_SEC: f32 = 15.0;
/// Minimum user idle duration (seconds) before deferred heavy working-set / DXGI trim is allowed.
pub const HEAVY_TRIM_IDLE_SEC: f32 = 30.0;
/// Concurrent Home motion-art slot cap when Rule A limits slots or PowerSaver is active.
pub const DEGRADED_HOME_MOTION_SLOT_CAP: usize = 8;

/// Sub-millisecond tolerance for floating-point accumulation (e.g., 200 * 0.01f32 == 2.0s).
const TIMER_EPS_SEC: f64 = 1.0e-4;

// ============================================================================
// Serde Configuration Structs (100% settings_v2.json Backwards-Compatible)
// ============================================================================

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum PerfPolicyMode {
    #[default]
    AutoBalanced,
    MaxVisuals,
    PowerSaver,
}

impl PerfPolicyMode {
    pub const fn all() -> [Self; 3] {
        [Self::AutoBalanced, Self::MaxVisuals, Self::PowerSaver]
    }
}

const fn default_watch_ram() -> bool {
    false
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PerfPolicyConfig {
    pub mode: PerfPolicyMode,

    // Rule Group A: High Load Frame-Drop Protection
    pub high_load_guard_enabled: bool,
    pub drop_window_sec: f32,
    pub hw_load_threshold_pct: u8,
    pub watch_gpu: bool,
    pub watch_cpu: bool,
    pub watch_vram: bool,
    #[serde(default = "default_watch_ram")]
    pub watch_ram: bool,
    pub degrade_disable_glass: bool,
    pub degrade_lyrics_blur_downsample: bool,
    pub degrade_limit_home_motion_slots: bool,

    // Rule Group B: Memory Tight + CPU Ample Targeted Release
    pub mem_pressure_guard_enabled: bool,
    pub mem_pressure_threshold_pct: u8,
    pub cpu_ample_ceiling_pct: u8,
    pub mem_enable_aggressive_trim: bool,
    pub mem_disable_home_motion: bool,
    pub mem_disable_lyrics_motion: bool,
}

impl Default for PerfPolicyConfig {
    fn default() -> Self {
        Self {
            mode: PerfPolicyMode::AutoBalanced,
            high_load_guard_enabled: true,
            drop_window_sec: DROP_WINDOW_DEFAULT_SEC,
            hw_load_threshold_pct: HW_LOAD_THRESHOLD_DEFAULT_PCT,
            watch_gpu: true,
            watch_cpu: true,
            watch_vram: true,
            watch_ram: default_watch_ram(),
            degrade_disable_glass: true,
            degrade_lyrics_blur_downsample: true,
            degrade_limit_home_motion_slots: true,
            mem_pressure_guard_enabled: true,
            mem_pressure_threshold_pct: MEM_PRESSURE_THRESHOLD_DEFAULT_PCT,
            cpu_ample_ceiling_pct: CPU_AMPLE_CEILING_DEFAULT_PCT,
            mem_enable_aggressive_trim: true,
            mem_disable_home_motion: true,
            mem_disable_lyrics_motion: false,
        }
    }
}

impl PerfPolicyConfig {
    pub fn sanitized(&self) -> Self {
        let mut out = self.clone();
        out.sanitize();
        out
    }

    pub fn sanitize(&mut self) {
        self.drop_window_sec = if self.drop_window_sec.is_finite() {
            self.drop_window_sec
                .clamp(DROP_WINDOW_MIN_SEC, DROP_WINDOW_MAX_SEC)
        } else {
            DROP_WINDOW_DEFAULT_SEC
        };
        self.hw_load_threshold_pct = self
            .hw_load_threshold_pct
            .clamp(HW_LOAD_THRESHOLD_MIN_PCT, HW_LOAD_THRESHOLD_MAX_PCT);
        self.mem_pressure_threshold_pct = self.mem_pressure_threshold_pct.clamp(
            MEM_PRESSURE_THRESHOLD_MIN_PCT,
            MEM_PRESSURE_THRESHOLD_MAX_PCT,
        );
        self.cpu_ample_ceiling_pct = self
            .cpu_ample_ceiling_pct
            .clamp(CPU_AMPLE_CEILING_MIN_PCT, CPU_AMPLE_CEILING_MAX_PCT);
    }
}

// ============================================================================
// Lock-Free Telemetry Snapshot & Atomic Bus
// ============================================================================

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PerfTelemetrySnapshot {
    pub cpu_pct: u8,
    pub ram_pct: u8,
    pub gpu_pct: u8,
    pub vram_pct: u8,
    /// `true` when `gpu_pct` comes from PDH `\GPU Engine(*)\Utilization Percentage`;
    /// `false` when falling back to frame-time ratio (`gpu_frame_ratio_pct`).
    pub gpu_from_pdh: bool,
}

static TELEM_CPU_PCT: AtomicU8 = AtomicU8::new(0);
static TELEM_RAM_PCT: AtomicU8 = AtomicU8::new(0);
static TELEM_GPU_PDH_PCT: AtomicU8 = AtomicU8::new(0);
static TELEM_GPU_PDH_VALID: AtomicBool = AtomicBool::new(false);
static TELEM_GPU_FRAME_RATIO_PCT: AtomicU8 = AtomicU8::new(0);
static TELEM_VRAM_PCT: AtomicU8 = AtomicU8::new(0);

/// Atomically updates VRAM utilization percentage (typically queried once per second from
/// `IDXGIAdapter3::QueryVideoMemoryInfo` on the renderer thread).
pub fn report_vram_usage_pct(pct: u8) {
    TELEM_VRAM_PCT.store(pct.min(100), Ordering::Relaxed);
}

/// Atomically updates the fallback GPU utilization estimate (0..=100%) derived from frame
/// render time vs frame budget. Used automatically when PDH GPU counters are unavailable.
pub fn report_gpu_frame_ratio_pct(pct: u8) {
    TELEM_GPU_FRAME_RATIO_PCT.store(pct.min(100), Ordering::Relaxed);
}

/// Convenience helper computing fallback GPU utilization % from `(frame_ms, budget_ms)`.
pub fn report_frame_render_ratio(frame_ms: f32, budget_ms: f32) {
    if !frame_ms.is_finite() || !budget_ms.is_finite() || budget_ms <= 0.0 {
        return;
    }
    let ratio = ((frame_ms.max(0.0) / budget_ms) * 100.0)
        .round()
        .clamp(0.0, 100.0) as u8;
    report_gpu_frame_ratio_pct(ratio);
}

/// Lock-free (`0.00 ms` UI blocking) read of the latest system telemetry snapshot.
pub fn latest_telemetry_snapshot() -> PerfTelemetrySnapshot {
    let gpu_from_pdh = TELEM_GPU_PDH_VALID.load(Ordering::Relaxed);
    let gpu_pct = if gpu_from_pdh {
        TELEM_GPU_PDH_PCT.load(Ordering::Relaxed)
    } else {
        TELEM_GPU_FRAME_RATIO_PCT.load(Ordering::Relaxed)
    };
    PerfTelemetrySnapshot {
        cpu_pct: TELEM_CPU_PCT.load(Ordering::Relaxed).min(100),
        ram_pct: TELEM_RAM_PCT.load(Ordering::Relaxed).min(100),
        gpu_pct: gpu_pct.min(100),
        vram_pct: TELEM_VRAM_PCT.load(Ordering::Relaxed).min(100),
        gpu_from_pdh,
    }
}

/// Pure helper computing CPU utilization percentage from Win32 `GetSystemTimes` 100ns deltas.
/// Note: on Windows, `kernel_delta` already includes `idle_delta`.
pub fn compute_cpu_pct_from_deltas(
    idle_delta: u64,
    kernel_delta: u64,
    user_delta: u64,
) -> Option<u8> {
    let total = kernel_delta.saturating_add(user_delta);
    if total == 0 {
        return None;
    }
    let busy = total.saturating_sub(idle_delta);
    let pct = ((busy as f64 / total as f64) * 100.0)
        .round()
        .clamp(0.0, 100.0) as u8;
    Some(pct)
}

/// Pure helper aggregating PDH `\GPU Engine(*)\Utilization Percentage` instance values
/// (summing per physical engine across PIDs and taking max across engines, clamped `0..=100%`).
pub fn aggregate_pdh_gpu_engine_samples<'a, I>(samples: I) -> Option<u8>
where
    I: IntoIterator<Item = (&'a str, f64)>,
{
    let mut per_engine: HashMap<&'a str, f64> = HashMap::new();
    let mut saw_any = false;
    for (name, val) in samples {
        if !val.is_finite() || val < 0.0 {
            continue;
        }
        saw_any = true;
        let key = match name.find("luid_") {
            Some(pos) => &name[pos..],
            None => name,
        };
        let entry = per_engine.entry(key).or_insert(0.0);
        *entry += val.clamp(0.0, 100.0);
    }
    if !saw_any {
        return None;
    }
    let max_engine = per_engine
        .values()
        .copied()
        .fold(0.0f64, f64::max)
        .clamp(0.0, 100.0);
    Some(max_engine.round() as u8)
}

// ============================================================================
// Effective Directives & Hysteresis State Machine (Pure & Unit-Testable)
// ============================================================================

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EffectivePerfDirectives {
    pub glass_refraction_alpha: f32,
    pub force_lyrics_blur_downsample: bool,
    pub home_motion_slot_cap: Option<usize>,
    pub disable_home_motion: bool,
    pub disable_lyrics_motion: bool,
    /// Fires ONCE on the rising edge when Rule B (or PowerSaver) enters active trim mode:
    /// triggers a zero-stall lightweight GPU/LRU cache shrink without `SetProcessWorkingSetSize`
    /// or `IDXGIDevice3::Trim()`.
    pub request_lightweight_trim: bool,
    /// Fires ONLY when heavy trim (`SetProcessWorkingSetSize` + `IDXGIDevice3::Trim()`) is both
    /// active and explicitly allowed (`heavy_trim_allowed = true`: minimized, route switch, or
    /// sustained `>= 30s` idle). Always `false` during active foreground rendering/scrolling.
    pub request_aggressive_trim: bool,
    pub rule_a_active: bool,
    pub rule_b_active: bool,
}

impl Default for EffectivePerfDirectives {
    fn default() -> Self {
        Self {
            glass_refraction_alpha: 1.0,
            force_lyrics_blur_downsample: false,
            home_motion_slot_cap: None,
            disable_home_motion: false,
            disable_lyrics_motion: false,
            request_lightweight_trim: false,
            request_aggressive_trim: false,
            rule_a_active: false,
            rule_b_active: false,
        }
    }
}

impl EffectivePerfDirectives {
    pub fn is_any_rule_active(&self) -> bool {
        self.rule_a_active || self.rule_b_active
    }

    pub fn is_degrading(&self) -> bool {
        self.rule_a_active
            || self.rule_b_active
            || self.glass_refraction_alpha < 0.99
            || self.force_lyrics_blur_downsample
            || self.home_motion_slot_cap.is_some()
            || self.disable_home_motion
            || self.disable_lyrics_motion
    }
}

#[derive(Clone, Debug)]
pub struct PerfPolicyEngine {
    rule_a_active: bool,
    rule_a_trigger_sec: f64,
    rule_a_recover_sec: f64,

    rule_b_active: bool,
    rule_b_trigger_sec: f64,
    rule_b_recover_sec: f64,

    glass_refraction_alpha: f32,

    trim_active: bool,
    heavy_trim_pending: bool,
    trim_elapsed_sec: f64,

    last_directives: EffectivePerfDirectives,
}

impl Default for PerfPolicyEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl PerfPolicyEngine {
    pub fn new() -> Self {
        Self {
            rule_a_active: false,
            rule_a_trigger_sec: 0.0,
            rule_a_recover_sec: 0.0,
            rule_b_active: false,
            rule_b_trigger_sec: 0.0,
            rule_b_recover_sec: 0.0,
            glass_refraction_alpha: 1.0,
            trim_active: false,
            heavy_trim_pending: false,
            trim_elapsed_sec: 0.0,
            last_directives: EffectivePerfDirectives::default(),
        }
    }

    pub fn reset(&mut self) {
        *self = Self::new();
    }

    pub fn glass_refraction_alpha(&self) -> f32 {
        self.glass_refraction_alpha
    }

    pub fn is_rule_a_active(&self) -> bool {
        self.rule_a_active
    }

    pub fn is_rule_b_active(&self) -> bool {
        self.rule_b_active
    }

    pub fn last_directives(&self) -> EffectivePerfDirectives {
        self.last_directives
    }

    /// Returns `true` when a deferred heavy working-set / DXGI trim is queued for the next
    /// safe window (minimize, route switch, or sustained `>= 30s` idle).
    pub fn is_heavy_trim_pending(&self) -> bool {
        self.trim_active && self.heavy_trim_pending
    }

    /// Consumes a deferred heavy trim pulse ONLY when `heavy_trim_allowed` is `true`
    /// (window minimized, route switch, or user idle `>= 30s`).
    /// Always returns `false` while foreground rendering/scrolling is active.
    pub fn poll_heavy_trim_due(&mut self, heavy_trim_allowed: bool) -> bool {
        if !heavy_trim_allowed || !self.trim_active || !self.heavy_trim_pending {
            return false;
        }
        self.heavy_trim_pending = false;
        self.trim_elapsed_sec = 0.0;
        true
    }

    fn step_glass_alpha(&mut self, target: f32, fade_dt_sec: f64) {
        if fade_dt_sec <= 0.0 {
            return;
        }
        let step = (fade_dt_sec / (GLASS_FADE_SEC as f64)) as f32;
        if self.glass_refraction_alpha < target {
            self.glass_refraction_alpha = (self.glass_refraction_alpha + step).min(target);
        } else if self.glass_refraction_alpha > target {
            self.glass_refraction_alpha = (self.glass_refraction_alpha - step).max(target);
        }
        self.glass_refraction_alpha = self.glass_refraction_alpha.clamp(0.0, 1.0);
    }

    /// P1-6 split trim state machine:
    /// - `request_lightweight_trim`: fires **ONCE** on rising edge (`false -> true`) for zero-stall
    ///   GPU/LRU cache eviction.
    /// - `request_aggressive_trim`: fires **ONLY** when `heavy_trim_allowed == true` (minimize,
    ///   route switch, or `>= 30s` idle), never pulsing every 15s during active rendering.
    fn update_trim_directives(
        &mut self,
        wanted: bool,
        dt_sec: f64,
        heavy_trim_allowed: bool,
    ) -> (bool, bool) {
        if !wanted {
            self.trim_active = false;
            self.heavy_trim_pending = false;
            self.trim_elapsed_sec = 0.0;
            return (false, false);
        }
        let mut request_lightweight = false;
        if !self.trim_active {
            self.trim_active = true;
            self.heavy_trim_pending = true;
            self.trim_elapsed_sec = 0.0;
            request_lightweight = true;
        } else {
            self.trim_elapsed_sec += dt_sec;
            if self.trim_elapsed_sec + TIMER_EPS_SEC >= AGGRESSIVE_TRIM_INTERVAL_SEC as f64 {
                self.heavy_trim_pending = true;
            }
        }
        let request_heavy = self.poll_heavy_trim_due(heavy_trim_allowed);
        (request_lightweight, request_heavy)
    }

    /// Pure deterministic policy step for active foreground rendering (`heavy_trim_allowed = false`):
    /// emits ONE `request_lightweight_trim` on Rule B / PowerSaver entry and NEVER emits
    /// `request_aggressive_trim` during active playback/scrolling.
    /// Call `tick_with_heavy_trim_gate(..., heavy_trim_allowed)` or `poll_heavy_trim_due(...)`
    /// when minimized, switching routes, or idle `>= 30s`.
    pub fn tick(
        &mut self,
        dt_sec: f32,
        frame_ms: f32,
        budget_ms: f32,
        telemetry: PerfTelemetrySnapshot,
        cfg: &PerfPolicyConfig,
    ) -> EffectivePerfDirectives {
        self.tick_with_heavy_trim_gate(dt_sec, frame_ms, budget_ms, telemetry, cfg, false)
    }

    /// Pure deterministic policy step with explicit P1-6 heavy-trim gate
    /// (`heavy_trim_allowed`: true ONLY when minimized, switching route, or idle `>= 30s`).
    pub fn tick_with_heavy_trim_gate(
        &mut self,
        dt_sec: f32,
        frame_ms: f32,
        budget_ms: f32,
        telemetry: PerfTelemetrySnapshot,
        cfg: &PerfPolicyConfig,
        heavy_trim_allowed: bool,
    ) -> EffectivePerfDirectives {
        let dt = if dt_sec.is_finite() && dt_sec > 0.0 {
            dt_sec as f64
        } else {
            0.0
        };

        let directives = match cfg.mode {
            PerfPolicyMode::MaxVisuals => {
                self.rule_a_active = false;
                self.rule_a_trigger_sec = 0.0;
                self.rule_a_recover_sec = 0.0;
                self.rule_b_active = false;
                self.rule_b_trigger_sec = 0.0;
                self.rule_b_recover_sec = 0.0;
                let _ = self.update_trim_directives(false, dt, false);
                self.step_glass_alpha(1.0, dt);
                EffectivePerfDirectives {
                    glass_refraction_alpha: self.glass_refraction_alpha,
                    force_lyrics_blur_downsample: false,
                    home_motion_slot_cap: None,
                    disable_home_motion: false,
                    disable_lyrics_motion: false,
                    request_lightweight_trim: false,
                    request_aggressive_trim: false,
                    rule_a_active: false,
                    rule_b_active: false,
                }
            }

            PerfPolicyMode::PowerSaver => {
                self.rule_a_active = false;
                self.rule_a_trigger_sec = 0.0;
                self.rule_a_recover_sec = 0.0;
                self.rule_b_active = false;
                self.rule_b_trigger_sec = 0.0;
                self.rule_b_recover_sec = 0.0;
                let (request_lightweight_trim, request_aggressive_trim) =
                    self.update_trim_directives(true, dt, heavy_trim_allowed);
                self.step_glass_alpha(0.0, dt);
                EffectivePerfDirectives {
                    glass_refraction_alpha: self.glass_refraction_alpha,
                    force_lyrics_blur_downsample: true,
                    home_motion_slot_cap: Some(DEGRADED_HOME_MOTION_SLOT_CAP),
                    disable_home_motion: false,
                    disable_lyrics_motion: false,
                    request_lightweight_trim,
                    request_aggressive_trim,
                    rule_a_active: false,
                    rule_b_active: false,
                }
            }

            PerfPolicyMode::AutoBalanced => {
                let drop_window = if cfg.drop_window_sec.is_finite() {
                    cfg.drop_window_sec
                        .clamp(DROP_WINDOW_MIN_SEC, DROP_WINDOW_MAX_SEC) as f64
                } else {
                    DROP_WINDOW_DEFAULT_SEC as f64
                };
                let hw_thresh = cfg
                    .hw_load_threshold_pct
                    .clamp(HW_LOAD_THRESHOLD_MIN_PCT, HW_LOAD_THRESHOLD_MAX_PCT);
                let hw_recover = hw_thresh.saturating_sub(RECOVERY_HYSTERESIS_PCT);

                let mem_thresh = cfg.mem_pressure_threshold_pct.clamp(
                    MEM_PRESSURE_THRESHOLD_MIN_PCT,
                    MEM_PRESSURE_THRESHOLD_MAX_PCT,
                );
                let mem_recover = mem_thresh.saturating_sub(RECOVERY_HYSTERESIS_PCT);
                let cpu_ceil = cfg
                    .cpu_ample_ceiling_pct
                    .clamp(CPU_AMPLE_CEILING_MIN_PCT, CPU_AMPLE_CEILING_MAX_PCT);

                let frame_dropped = budget_ms.is_finite()
                    && budget_ms > 0.0
                    && frame_ms.is_finite()
                    && frame_ms > budget_ms * FRAME_DROP_BUDGET_RATIO;

                // Track how much of `dt` remains after a Rule A state transition so the
                // 250ms glass alpha transition never jumps instantaneously on coarse ticks.
                let mut glass_fade_dt = dt;

                // ---- Rule Group A: High Load Frame-Drop Protection ----
                if !cfg.high_load_guard_enabled {
                    self.rule_a_active = false;
                    self.rule_a_trigger_sec = 0.0;
                    self.rule_a_recover_sec = 0.0;
                } else {
                    let mut watched_hw_max: Option<u8> = None;
                    let mut push_metric = |val: u8| {
                        let clamped = val.min(100);
                        watched_hw_max =
                            Some(watched_hw_max.map_or(clamped, |prev| prev.max(clamped)));
                    };
                    if cfg.watch_gpu {
                        push_metric(telemetry.gpu_pct);
                    }
                    if cfg.watch_cpu {
                        push_metric(telemetry.cpu_pct);
                    }
                    if cfg.watch_vram {
                        push_metric(telemetry.vram_pct);
                    }
                    if cfg.watch_ram {
                        push_metric(telemetry.ram_pct);
                    }

                    let hw_high = watched_hw_max.is_some_and(|v| v >= hw_thresh);
                    let hw_below_recover = watched_hw_max.is_none_or(|v| v < hw_recover);

                    if !self.rule_a_active {
                        if frame_dropped && hw_high {
                            let prev = self.rule_a_trigger_sec;
                            self.rule_a_trigger_sec += dt;
                            if self.rule_a_trigger_sec + TIMER_EPS_SEC >= drop_window {
                                let needed = (drop_window - prev).max(0.0);
                                glass_fade_dt = (dt - needed).max(0.0);
                                self.rule_a_active = true;
                                self.rule_a_trigger_sec = 0.0;
                                self.rule_a_recover_sec = 0.0;
                            }
                        } else {
                            self.rule_a_trigger_sec = 0.0;
                        }
                    } else if !frame_dropped && hw_below_recover {
                        let prev = self.rule_a_recover_sec;
                        self.rule_a_recover_sec += dt;
                        let hold = RECOVERY_HOLD_SEC as f64;
                        if self.rule_a_recover_sec + TIMER_EPS_SEC >= hold {
                            let needed = (hold - prev).max(0.0);
                            glass_fade_dt = (dt - needed).max(0.0);
                            self.rule_a_active = false;
                            self.rule_a_recover_sec = 0.0;
                            self.rule_a_trigger_sec = 0.0;
                        }
                    } else {
                        self.rule_a_recover_sec = 0.0;
                    }
                }

                // ---- Rule Group B: Memory Tight + CPU Ample Targeted Release ----
                if !cfg.mem_pressure_guard_enabled {
                    self.rule_b_active = false;
                    self.rule_b_trigger_sec = 0.0;
                    self.rule_b_recover_sec = 0.0;
                } else {
                    let mem_max = telemetry.ram_pct.min(100).max(telemetry.vram_pct.min(100));
                    let mem_high = mem_max >= mem_thresh;
                    let mem_below_recover = mem_max < mem_recover;
                    let cpu_ample = telemetry.cpu_pct.min(100) < cpu_ceil;

                    if !self.rule_b_active {
                        if mem_high && cpu_ample {
                            self.rule_b_trigger_sec += dt;
                            if self.rule_b_trigger_sec + TIMER_EPS_SEC >= RULE_B_HOLD_SEC as f64 {
                                self.rule_b_active = true;
                                self.rule_b_trigger_sec = 0.0;
                                self.rule_b_recover_sec = 0.0;
                            }
                        } else {
                            self.rule_b_trigger_sec = 0.0;
                        }
                    } else if !frame_dropped && mem_below_recover {
                        self.rule_b_recover_sec += dt;
                        if self.rule_b_recover_sec + TIMER_EPS_SEC >= RECOVERY_HOLD_SEC as f64 {
                            self.rule_b_active = false;
                            self.rule_b_recover_sec = 0.0;
                            self.rule_b_trigger_sec = 0.0;
                        }
                    } else {
                        self.rule_b_recover_sec = 0.0;
                    }
                }

                // ---- Combine Effective Directives ----
                let want_disable_glass = self.rule_a_active && cfg.degrade_disable_glass;
                let target_glass_alpha = if want_disable_glass { 0.0 } else { 1.0 };
                self.step_glass_alpha(target_glass_alpha, glass_fade_dt);

                let trim_wanted = self.rule_b_active && cfg.mem_enable_aggressive_trim;
                let (request_lightweight_trim, request_aggressive_trim) =
                    self.update_trim_directives(trim_wanted, dt, heavy_trim_allowed);

                EffectivePerfDirectives {
                    glass_refraction_alpha: self.glass_refraction_alpha,
                    force_lyrics_blur_downsample: self.rule_a_active
                        && cfg.degrade_lyrics_blur_downsample,
                    home_motion_slot_cap: if self.rule_a_active
                        && cfg.degrade_limit_home_motion_slots
                    {
                        Some(DEGRADED_HOME_MOTION_SLOT_CAP)
                    } else {
                        None
                    },
                    disable_home_motion: self.rule_b_active && cfg.mem_disable_home_motion,
                    disable_lyrics_motion: self.rule_b_active && cfg.mem_disable_lyrics_motion,
                    request_lightweight_trim,
                    request_aggressive_trim,
                    rule_a_active: self.rule_a_active,
                    rule_b_active: self.rule_b_active,
                }
            }
        };

        self.last_directives = directives;
        directives
    }
}

// ============================================================================
// 1 Hz Background Telemetry Worker (Zero UI Blocking, Clean Drop Shutdown)
// ============================================================================

pub struct PerfTelemetryMonitor {
    stop_flag: Arc<AtomicBool>,
    stop_signal: Arc<(Mutex<bool>, Condvar)>,
    join_handle: Option<JoinHandle<()>>,
}

impl PerfTelemetryMonitor {
    /// Spawns the 1 Hz background system telemetry thread.
    /// Does not block the UI thread; stops immediately when dropped.
    pub fn start() -> Self {
        let stop_flag = Arc::new(AtomicBool::new(false));
        let stop_signal = Arc::new((Mutex::new(false), Condvar::new()));

        let flag_bg = Arc::clone(&stop_flag);
        let sig_bg = Arc::clone(&stop_signal);

        let join_handle = thread::Builder::new()
            .name("am-perf-telemetry".to_string())
            .spawn(move || {
                telemetry_worker_loop(flag_bg, sig_bg);
            })
            .ok();

        Self {
            stop_flag,
            stop_signal,
            join_handle,
        }
    }

    /// Lock-free read of the latest system telemetry snapshot.
    pub fn snapshot(&self) -> PerfTelemetrySnapshot {
        latest_telemetry_snapshot()
    }

    /// Atomically forwards DXGI VRAM usage % to the telemetry bus.
    pub fn report_vram_usage_pct(&self, pct: u8) {
        report_vram_usage_pct(pct);
    }

    /// Atomically forwards fallback frame-time GPU % to the telemetry bus.
    pub fn report_gpu_frame_ratio_pct(&self, pct: u8) {
        report_gpu_frame_ratio_pct(pct);
    }

    /// Signals the background 1 Hz telemetry thread to stop and joins it cleanly.
    pub fn stop(&mut self) {
        self.stop_flag.store(true, Ordering::Release);
        {
            let (lock, cv) = &*self.stop_signal;
            if let Ok(mut stopped) = lock.lock() {
                *stopped = true;
                cv.notify_all();
            }
        }
        if let Some(handle) = self.join_handle.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for PerfTelemetryMonitor {
    fn drop(&mut self) {
        self.stop();
    }
}

fn wait_stop_or_timeout(
    stop_flag: &AtomicBool,
    stop_signal: &(Mutex<bool>, Condvar),
    dur: Duration,
) -> bool {
    if stop_flag.load(Ordering::Acquire) {
        return true;
    }
    let (lock, cv) = stop_signal;
    if let Ok(guard) = lock.lock() {
        if *guard || stop_flag.load(Ordering::Acquire) {
            return true;
        }
        let (guard_after, _) = match cv.wait_timeout(guard, dur) {
            Ok(res) => res,
            Err(poisoned) => poisoned.into_inner(),
        };
        return *guard_after || stop_flag.load(Ordering::Acquire);
    }
    stop_flag.load(Ordering::Acquire)
}

#[cfg(target_os = "windows")]
fn telemetry_worker_loop(
    stop_flag: Arc<AtomicBool>,
    stop_signal: Arc<(Mutex<bool>, Condvar)>,
) {
    // Initial sample for RAM + CPU baseline + PDH GPU counter baseline.
    if let Some(ram) = win32_telemetry::sample_ram_pct() {
        TELEM_RAM_PCT.store(ram, Ordering::Relaxed);
    }
    let mut prev_cpu = win32_telemetry::sample_system_times();
    let mut pdh = win32_telemetry::PdhGpuSampler::open();
    let mut pdh_fail_streak: u32 = 0;
    let mut pdh_retry_countdown: u32 = 0;

    while !wait_stop_or_timeout(&stop_flag, &stop_signal, Duration::from_secs(1)) {
        if let Some(ram) = win32_telemetry::sample_ram_pct() {
            TELEM_RAM_PCT.store(ram, Ordering::Relaxed);
        }

        if let Some(now_cpu) = win32_telemetry::sample_system_times() {
            if let Some(prev) = prev_cpu {
                if let Some(cpu_pct) = compute_cpu_pct_from_deltas(
                    now_cpu.0.saturating_sub(prev.0),
                    now_cpu.1.saturating_sub(prev.1),
                    now_cpu.2.saturating_sub(prev.2),
                ) {
                    TELEM_CPU_PCT.store(cpu_pct, Ordering::Relaxed);
                }
            }
            prev_cpu = Some(now_cpu);
        }

        if pdh.is_none() {
            if pdh_retry_countdown == 0 {
                pdh = win32_telemetry::PdhGpuSampler::open();
                pdh_retry_countdown = 30;
            } else {
                pdh_retry_countdown -= 1;
            }
        }

        if let Some(ref mut sampler) = pdh {
            match sampler.sample_gpu_pct() {
                Some(gpu_pct) => {
                    TELEM_GPU_PDH_PCT.store(gpu_pct, Ordering::Relaxed);
                    TELEM_GPU_PDH_VALID.store(true, Ordering::Relaxed);
                    pdh_fail_streak = 0;
                }
                None => {
                    pdh_fail_streak = pdh_fail_streak.saturating_add(1);
                    if pdh_fail_streak >= 3 {
                        TELEM_GPU_PDH_VALID.store(false, Ordering::Relaxed);
                        // Re-open on next backoff cycle (e.g., after GPU driver reset).
                        pdh = None;
                        pdh_fail_streak = 0;
                        pdh_retry_countdown = 30;
                    }
                }
            }
        } else {
            TELEM_GPU_PDH_VALID.store(false, Ordering::Relaxed);
        }
    }
}

#[cfg(not(target_os = "windows"))]
fn telemetry_worker_loop(
    stop_flag: Arc<AtomicBool>,
    stop_signal: Arc<(Mutex<bool>, Condvar)>,
) {
    while !wait_stop_or_timeout(&stop_flag, &stop_signal, Duration::from_secs(1)) {}
}

// ============================================================================
// Win32 Native Telemetry Backend (Zero Extra Cargo Dependencies)
// ============================================================================

#[cfg(target_os = "windows")]
mod win32_telemetry {
    use super::aggregate_pdh_gpu_engine_samples;
    use std::ffi::c_void;
    use std::mem::{size_of, transmute};
    use std::ptr::{null, null_mut};

    const LOAD_LIBRARY_SEARCH_SYSTEM32: u32 = 0x0000_0800;
    const PDH_FMT_DOUBLE: u32 = 0x0000_0200;
    const PDH_MORE_DATA: u32 = 0x8000_07D2;
    const PDH_CSTATUS_VALID_DATA: u32 = 0x0000_0000;
    const PDH_CSTATUS_NEW_DATA: u32 = 0x0000_0001;
    const MAX_PDH_BUF_BYTES: u32 = 4 * 1024 * 1024;

    #[repr(C)]
    #[allow(dead_code)]
    struct MemoryStatusEx {
        dw_length: u32,
        dw_memory_load: u32,
        ull_total_phys: u64,
        ull_avail_phys: u64,
        ull_total_page_file: u64,
        ull_avail_page_file: u64,
        ull_total_virtual: u64,
        ull_avail_virtual: u64,
        ull_avail_extended_virtual: u64,
    }

    #[repr(C)]
    #[derive(Default, Clone, Copy)]
    struct FileTime {
        dw_low_date_time: u32,
        dw_high_date_time: u32,
    }

    impl FileTime {
        fn as_u64(self) -> u64 {
            ((self.dw_high_date_time as u64) << 32) | (self.dw_low_date_time as u64)
        }
    }

    #[repr(C)]
    struct PdhFmtCounterValue {
        c_status: u32,
        double_value: f64,
    }

    #[repr(C)]
    struct PdhFmtCounterValueItemW {
        sz_name: *mut u16,
        fmt_value: PdhFmtCounterValue,
    }

    type PdhOpenQueryWFn =
        unsafe extern "system" fn(*const u16, usize, *mut *mut c_void) -> u32;
    type PdhAddCounterWFn =
        unsafe extern "system" fn(*mut c_void, *const u16, usize, *mut *mut c_void) -> u32;
    type PdhCollectQueryDataFn = unsafe extern "system" fn(*mut c_void) -> u32;
    type PdhGetFormattedCounterArrayWFn = unsafe extern "system" fn(
        *mut c_void,
        u32,
        *mut u32,
        *mut u32,
        *mut PdhFmtCounterValueItemW,
    ) -> u32;
    type PdhCloseQueryFn = unsafe extern "system" fn(*mut c_void) -> u32;

    #[link(name = "kernel32")]
    extern "system" {
        fn GlobalMemoryStatusEx(lp_buffer: *mut MemoryStatusEx) -> i32;
        fn GetSystemTimes(
            lp_idle_time: *mut FileTime,
            lp_kernel_time: *mut FileTime,
            lp_user_time: *mut FileTime,
        ) -> i32;
        fn LoadLibraryExW(
            lp_lib_file_name: *const u16,
            h_file: *mut c_void,
            dw_flags: u32,
        ) -> *mut c_void;
        fn LoadLibraryW(lp_lib_file_name: *const u16) -> *mut c_void;
        fn GetProcAddress(h_module: *mut c_void, lp_proc_name: *const u8) -> *const c_void;
        fn FreeLibrary(h_lib_module: *mut c_void) -> i32;
    }

    fn to_w(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    pub fn sample_ram_pct() -> Option<u8> {
        let mut ms = MemoryStatusEx {
            dw_length: size_of::<MemoryStatusEx>() as u32,
            dw_memory_load: 0,
            ull_total_phys: 0,
            ull_avail_phys: 0,
            ull_total_page_file: 0,
            ull_avail_page_file: 0,
            ull_total_virtual: 0,
            ull_avail_virtual: 0,
            ull_avail_extended_virtual: 0,
        };
        let ok = unsafe { GlobalMemoryStatusEx(&mut ms) };
        if ok != 0 {
            Some(ms.dw_memory_load.min(100) as u8)
        } else {
            None
        }
    }

    /// Returns `(idle, kernel_including_idle, user)` in 100ns ticks.
    pub fn sample_system_times() -> Option<(u64, u64, u64)> {
        let mut idle = FileTime::default();
        let mut kernel = FileTime::default();
        let mut user = FileTime::default();
        let ok = unsafe { GetSystemTimes(&mut idle, &mut kernel, &mut user) };
        if ok != 0 {
            Some((idle.as_u64(), kernel.as_u64(), user.as_u64()))
        } else {
            None
        }
    }

    pub struct PdhGpuSampler {
        module: *mut c_void,
        query: *mut c_void,
        counter: *mut c_void,
        collect_query_data: PdhCollectQueryDataFn,
        get_formatted_counter_array_w: PdhGetFormattedCounterArrayWFn,
        close_query: PdhCloseQueryFn,
    }

    impl PdhGpuSampler {
        pub fn open() -> Option<Self> {
            unsafe {
                let dll_w = to_w("pdh.dll");
                let mut module = LoadLibraryExW(
                    dll_w.as_ptr(),
                    null_mut(),
                    LOAD_LIBRARY_SEARCH_SYSTEM32,
                );
                if module.is_null() {
                    module = LoadLibraryW(dll_w.as_ptr());
                }
                if module.is_null() {
                    return None;
                }

                let p_open = GetProcAddress(module, b"PdhOpenQueryW\0".as_ptr());
                // Prefer PdhAddEnglishCounterW so non-English Windows locales resolve English paths.
                let mut p_add = GetProcAddress(module, b"PdhAddEnglishCounterW\0".as_ptr());
                if p_add.is_null() {
                    p_add = GetProcAddress(module, b"PdhAddCounterW\0".as_ptr());
                }
                let p_collect = GetProcAddress(module, b"PdhCollectQueryData\0".as_ptr());
                let p_array =
                    GetProcAddress(module, b"PdhGetFormattedCounterArrayW\0".as_ptr());
                let p_close = GetProcAddress(module, b"PdhCloseQuery\0".as_ptr());

                if p_open.is_null()
                    || p_add.is_null()
                    || p_collect.is_null()
                    || p_array.is_null()
                    || p_close.is_null()
                {
                    let _ = FreeLibrary(module);
                    return None;
                }

                let open_query: PdhOpenQueryWFn = transmute(p_open);
                let add_counter: PdhAddCounterWFn = transmute(p_add);
                let collect_query_data: PdhCollectQueryDataFn = transmute(p_collect);
                let get_formatted_counter_array_w: PdhGetFormattedCounterArrayWFn =
                    transmute(p_array);
                let close_query: PdhCloseQueryFn = transmute(p_close);

                let mut query: *mut c_void = null_mut();
                if open_query(null(), 0, &mut query) != 0 || query.is_null() {
                    let _ = FreeLibrary(module);
                    return None;
                }

                let path_w = to_w(r"\GPU Engine(*)\Utilization Percentage");
                let mut counter: *mut c_void = null_mut();
                if add_counter(query, path_w.as_ptr(), 0, &mut counter) != 0 || counter.is_null() {
                    let _ = close_query(query);
                    let _ = FreeLibrary(module);
                    return None;
                }

                // Baseline sample (rate counters require two collections).
                let _ = collect_query_data(query);

                Some(Self {
                    module,
                    query,
                    counter,
                    collect_query_data,
                    get_formatted_counter_array_w,
                    close_query,
                })
            }
        }

        pub fn sample_gpu_pct(&mut self) -> Option<u8> {
            unsafe {
                if (self.collect_query_data)(self.query) != 0 {
                    return None;
                }

                let mut buf_size: u32 = 0;
                let mut item_count: u32 = 0;
                let st1 = (self.get_formatted_counter_array_w)(
                    self.counter,
                    PDH_FMT_DOUBLE,
                    &mut buf_size,
                    &mut item_count,
                    null_mut(),
                );
                if st1 != PDH_MORE_DATA || buf_size == 0 || buf_size > MAX_PDH_BUF_BYTES {
                    return None;
                }

                // Add headroom so newly spawned GPU processes between calls rarely need a retry.
                let mut alloc_bytes = buf_size
                    .saturating_add(4096)
                    .min(MAX_PDH_BUF_BYTES);
                let mut storage: Vec<u64>;
                let mut st2;
                let mut tries = 0u8;
                loop {
                    let words = (alloc_bytes as usize).div_ceil(size_of::<u64>());
                    storage = vec![0u64; words];
                    let mut out_bytes = (words * size_of::<u64>()) as u32;
                    item_count = 0;
                    st2 = (self.get_formatted_counter_array_w)(
                        self.counter,
                        PDH_FMT_DOUBLE,
                        &mut out_bytes,
                        &mut item_count,
                        storage.as_mut_ptr() as *mut PdhFmtCounterValueItemW,
                    );
                    if st2 == PDH_MORE_DATA
                        && tries == 0
                        && out_bytes > alloc_bytes
                        && out_bytes <= MAX_PDH_BUF_BYTES
                    {
                        alloc_bytes = out_bytes.saturating_add(4096).min(MAX_PDH_BUF_BYTES);
                        tries += 1;
                        continue;
                    }
                    break;
                }

                if st2 != 0 || item_count == 0 {
                    return None;
                }

                let total_bytes = storage.len() * size_of::<u64>();
                let max_items = total_bytes / size_of::<PdhFmtCounterValueItemW>();
                let count = (item_count as usize).min(max_items);
                if count == 0 {
                    return None;
                }

                let buf_start = storage.as_ptr() as usize;
                let buf_end = buf_start + total_bytes;
                let items = std::slice::from_raw_parts(
                    storage.as_ptr() as *const PdhFmtCounterValueItemW,
                    count,
                );

                let mut owned_samples: Vec<(String, f64)> = Vec::with_capacity(count);
                for item in items {
                    let cs = item.fmt_value.c_status;
                    if cs != PDH_CSTATUS_VALID_DATA && cs != PDH_CSTATUS_NEW_DATA {
                        continue;
                    }
                    let val = item.fmt_value.double_value;
                    if !val.is_finite() || val < 0.0 {
                        continue;
                    }
                    let name_ptr = item.sz_name as usize;
                    let name = if name_ptr >= buf_start && name_ptr < buf_end {
                        let max_u16 = (buf_end - name_ptr) / size_of::<u16>();
                        let slice = std::slice::from_raw_parts(item.sz_name, max_u16);
                        let end = slice.iter().position(|&c| c == 0).unwrap_or(slice.len());
                        String::from_utf16_lossy(&slice[..end])
                    } else {
                        String::new()
                    };
                    owned_samples.push((name, val));
                }

                aggregate_pdh_gpu_engine_samples(
                    owned_samples.iter().map(|(n, v)| (n.as_str(), *v)),
                )
            }
        }
    }

    impl Drop for PdhGpuSampler {
        fn drop(&mut self) {
            unsafe {
                if !self.query.is_null() {
                    let _ = (self.close_query)(self.query);
                    self.query = null_mut();
                }
                if !self.module.is_null() {
                    let _ = FreeLibrary(self.module);
                    self.module = null_mut();
                }
            }
        }
    }
}
