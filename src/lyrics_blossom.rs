//! LyricsBlossom-derived closed-form analytic damped-spring lyric motion & highlight math.
//!
//! Ported from our reverse-engineered specification and verified standalone Canvas demo:
//! - Analytic 2nd-order damped spring (critically damped & underdamped, velocity-preserving retarget)
//! - Exact normal-word lift spring (`m = 1.0, k = 14.0, c = 7.0`, `zeta ~= 0.9354`)
//! - Script-aware classification (`EMPH`, `CJ_WAVE`, `LONG_ASCII`, `NORMAL`, `BG`)
//! - Per-character 3-spring wave (`grow`, `lift`, `settle`), horizontal center-spread, `v0`/`v1` lift
//! - 80-slot circular ring buffer for delayed motion echo (Hangul / short strong emphasis words)
//! - Smooth 0.25s linear exit decay on line change

use serde::{Deserialize, Serialize};
use std::f64::consts::TAU;

#[cfg(target_os = "windows")]
use windows_numerics::Matrix3x2;
use crate::lyrics::LyricCharUnit;
use crate::theme::RectF;

/// Native LyricsBlossom circular motion-echo buffer length.
pub const RING_SIZE: usize = 80;
/// Native LyricsBlossom line-wide sweep feather width (in DIPs).
pub const BLOSSOM_FEATHER_DIP: f32 = 30.0;
/// Native LyricsBlossom exit decay duration (seconds).
pub const BLOSSOM_EXIT_SEC: f64 = 0.25;
/// Maximum lift level (`0..=4` => `2.0..=6.0 dp`).
pub const BLOSSOM_LIFT_LEVEL_MAX: u8 = 4;
/// Default lift level (`2` => `4.0 dp`, clearly visible silky float).
pub const BLOSSOM_LIFT_LEVEL_DEFAULT: u8 = 2;
/// Glow / HDR+ overdrive range and default.
pub const BLOSSOM_GLOW_BOOST_MIN: f32 = 0.0;
pub const BLOSSOM_GLOW_BOOST_MAX: f32 = 2.5;
pub const BLOSSOM_GLOW_BOOST_DEFAULT: f32 = 1.6;

/// Native LyricsBlossom TrackInfo marquee speed (DIP/s, linear).
pub const BLOSSOM_MARQUEE_SPEED_DIP_S: f32 = 60.0;
/// Native LyricsBlossom gap between duplicated scrolling copies (DIP).
pub const BLOSSOM_MARQUEE_GAP_DIP: f32 = 40.0;
/// Native LyricsBlossom pause duration at rest before each scroll cycle (seconds).
pub const BLOSSOM_MARQUEE_PAUSE_SEC: f64 = 2.0;
/// Native LyricsBlossom left/right edge fade gutter width (DIP, scaled by `ctrl_scale`).
pub const BLOSSOM_MARQUEE_FADE_BASE_DIP: f32 = 15.0;
/// Native LyricsBlossom progress bar hover/drag spring damping ratio (critically damped).
pub const BLOSSOM_PROGRESS_SPRING_DAMPING: f64 = 1.0;
/// Native LyricsBlossom progress bar hover/drag spring response (seconds).
pub const BLOSSOM_PROGRESS_SPRING_RESPONSE_SEC: f64 = 0.4;

#[inline]
pub fn clamp_glow_boost(v: f32) -> f32 {
    if v.is_finite() {
        v.clamp(BLOSSOM_GLOW_BOOST_MIN, BLOSSOM_GLOW_BOOST_MAX)
    } else {
        BLOSSOM_GLOW_BOOST_DEFAULT
    }
}

#[inline]
fn remap_clamp(v: f64, in_min: f64, in_max: f64, out_min: f64, out_max: f64) -> f64 {
    if in_max <= in_min {
        return out_max;
    }
    let t = ((v - in_min) / (in_max - in_min)).clamp(0.0, 1.0);
    out_min + (out_max - out_min) * t
}

/// Emphasis word vertical lift mode (`emphasis_word_animation_version`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum BlossomEmphasisVersion {
    /// Only base per-character lift (`lift_spring * lift_dp`).
    V0,
    /// Base lift plus climax wave lift (`clamp(dur - 1, 0, 1) * envelope * lift_dp * 1.5`).
    #[default]
    V1,
}

impl BlossomEmphasisVersion {
    #[inline]
    pub const fn as_u8(self) -> u8 {
        match self {
            Self::V0 => 0,
            Self::V1 => 1,
        }
    }
}

/// 80-frame ring-buffer motion echo behavior.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum BlossomEchoMode {
    /// Native LyricsBlossom rule (short strong emphasis / Hangul).
    #[default]
    Auto,
    /// Enable echo on all `EMPH` words.
    Force,
    /// Disable motion echo completely.
    Off,
}

impl BlossomEchoMode {
    #[inline]
    pub const fn as_u8(self) -> u8 {
        match self {
            Self::Auto => 0,
            Self::Force => 1,
            Self::Off => 2,
        }
    }
}

/// Runtime config mirrored from `AppSettings` into `LyricsAnimator` and `LyricsViewState`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BlossomMotionConfig {
    pub enabled: bool,
    pub lift_level: u8,
    pub emphasis_version: BlossomEmphasisVersion,
    pub glow_boost: f32,
    pub base_glow: bool,
    pub echo_mode: BlossomEchoMode,
}

impl Default for BlossomMotionConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            lift_level: BLOSSOM_LIFT_LEVEL_DEFAULT,
            emphasis_version: BlossomEmphasisVersion::V1,
            glow_boost: BLOSSOM_GLOW_BOOST_DEFAULT,
            base_glow: false,
            echo_mode: BlossomEchoMode::Auto,
        }
    }
}

impl BlossomMotionConfig {
    /// Unscaled lift distance in dp (`0..=4` => `2.0..=6.0 dp`).
    #[inline]
    pub fn lift_dp(self) -> f32 {
        (self.lift_level.min(BLOSSOM_LIFT_LEVEL_MAX) as f32) + 2.0
    }

    /// Packs config fields into compact bits for glow-slot cache invalidation.
    #[inline]
    pub fn cache_bits(self) -> u32 {
        let gq = (clamp_glow_boost(self.glow_boost) * 10.0).round() as u32; // 0..=25 (5 bits)
        (self.enabled as u32)
            | ((self.lift_level.min(BLOSSOM_LIFT_LEVEL_MAX) as u32) << 1)
            | ((self.emphasis_version.as_u8() as u32) << 4)
            | ((self.echo_mode.as_u8() as u32) << 5)
            | ((gq & 0x3F) << 7)
            | ((self.base_glow as u32) << 13)
    }
}

// ============================================================================
// Closed-Form Analytic 2nd-Order Damped Spring
// ============================================================================

#[derive(Clone, Copy, Debug, PartialEq)]
enum SpringMode {
    Idle,
    Critical,
    Underdamped,
}

#[derive(Clone, Copy, Debug)]
pub struct AnalyticSpring {
    mass: f64,
    stiffness: f64,
    damping: f64,
    value: f64,
    target: f64,
    elapsed: f64,
    mode: SpringMode,
    sol_target: f64,
    coeff_a: f64,
    coeff_b: f64,
    rate1: f64,
    gamma: f64,
    settle_eps: f64,
}

impl AnalyticSpring {
    pub fn new(damping_ratio: f64, response: f64, initial: f64) -> Self {
        let dr = damping_ratio.clamp(0.0, 2.0);
        let resp = response.max(0.001);
        let omega0 = TAU / resp;
        let stiffness = omega0 * omega0;
        let damping = 2.0 * dr * omega0;
        Self {
            mass: 1.0,
            stiffness,
            damping,
            value: initial,
            target: initial,
            elapsed: 0.0,
            mode: SpringMode::Idle,
            sol_target: initial,
            coeff_a: 0.0,
            coeff_b: 0.0,
            rate1: 0.0,
            gamma: 0.0,
            settle_eps: 0.01,
        }
    }

    /// Constructs a spring directly from physical `(stiffness, damping)` with `mass = 1.0`.
    /// Matches LyricsBlossom.exe's normal-word lift spring (`k = 14.0, c = 7.0`).
    pub fn from_physics(stiffness: f64, damping: f64, initial: f64) -> Self {
        let k = stiffness.max(1e-6);
        let c = damping.max(0.0);
        Self {
            mass: 1.0,
            stiffness: k,
            damping: c,
            value: initial,
            target: initial,
            elapsed: 0.0,
            mode: SpringMode::Idle,
            sol_target: initial,
            coeff_a: 0.0,
            coeff_b: 0.0,
            rate1: 0.0,
            gamma: 0.0,
            settle_eps: 0.01,
        }
    }

    #[inline]
    pub fn value(&self) -> f32 {
        self.value as f32
    }

    #[inline]
    pub fn value_f64(&self) -> f64 {
        self.value
    }

    #[inline]
    pub fn target_f64(&self) -> f64 {
        self.target
    }

    #[inline]
    pub fn is_settled(&self) -> bool {
        self.mode == SpringMode::Idle
    }

    #[inline]
    pub fn set_settle_eps(&mut self, eps: f64) {
        if eps.is_finite() && eps > 0.0 {
            self.settle_eps = eps;
        }
    }

    fn eval_position(&self, t: f64) -> f64 {
        match self.mode {
            SpringMode::Critical => {
                self.sol_target - (self.coeff_a + self.coeff_b * t) * (self.rate1 * t).exp()
            }
            SpringMode::Underdamped => {
                self.sol_target
                    - (self.gamma * t).exp()
                        * (self.coeff_a * (self.rate1 * t).cos()
                            + self.coeff_b * (self.rate1 * t).sin())
            }
            SpringMode::Idle => self.sol_target,
        }
    }

    fn eval_velocity(&self, t: f64) -> f64 {
        match self.mode {
            SpringMode::Critical => {
                let e = (self.rate1 * t).exp();
                -e * (self.coeff_b + self.rate1 * (self.coeff_a + self.coeff_b * t))
            }
            SpringMode::Underdamped => {
                let e = (self.gamma * t).exp();
                let (s, c) = (self.rate1 * t).sin_cos();
                let p = self.coeff_a * c + self.coeff_b * s;
                let dp = self.rate1 * (-self.coeff_a * s + self.coeff_b * c);
                -e * (self.gamma * p + dp)
            }
            SpringMode::Idle => 0.0,
        }
    }

    fn eval_accel(&self, t: f64) -> f64 {
        match self.mode {
            SpringMode::Critical => {
                let e = (self.rate1 * t).exp();
                -e * (2.0 * self.rate1 * self.coeff_b
                    + self.rate1 * self.rate1 * (self.coeff_a + self.coeff_b * t))
            }
            SpringMode::Underdamped => {
                let e = (self.gamma * t).exp();
                let (s, c) = (self.rate1 * t).sin_cos();
                let p = self.coeff_a * c + self.coeff_b * s;
                let dp = self.rate1 * (-self.coeff_a * s + self.coeff_b * c);
                let d2p = -(self.rate1 * self.rate1) * p;
                -e * (self.gamma * self.gamma * p + 2.0 * self.gamma * dp + d2p)
            }
            SpringMode::Idle => 0.0,
        }
    }

    fn recompute(&mut self, current_pos: f64, current_vel: f64) {
        let k = self.stiffness;
        let c = self.damping;
        let m = self.mass;
        let a = self.target - current_pos;
        let crit = 2.0 * (k * m).sqrt();

        self.sol_target = self.target;
        self.elapsed = 0.0;

        if c >= crit {
            let lam = -(k / m).sqrt();
            self.mode = SpringMode::Critical;
            self.coeff_a = a;
            self.coeff_b = -lam * a - current_vel;
            self.rate1 = lam;
            self.gamma = 0.0;
        } else {
            let disc = (4.0 * m * k - c * c).max(0.0).sqrt().max(1e-9);
            self.mode = SpringMode::Underdamped;
            self.coeff_a = a;
            self.coeff_b = (c * a - 2.0 * m * current_vel) / disc;
            self.rate1 = 0.5 * disc / m;
            self.gamma = -0.5 * c / m;
        }
    }

    pub fn set_target(&mut self, new_target: f64, extra_vel: f64) {
        if (new_target - self.target).abs() <= f64::EPSILON
            && extra_vel == 0.0
            && self.mode != SpringMode::Idle
        {
            return;
        }
        let cur_vel = self.eval_velocity(self.elapsed) + extra_vel;
        self.target = new_target;
        self.recompute(self.value, cur_vel);
    }

    pub fn snap(&mut self, val: f64) {
        self.value = val;
        self.target = val;
        self.sol_target = val;
        self.elapsed = 0.0;
        self.mode = SpringMode::Idle;
        self.coeff_a = 0.0;
        self.coeff_b = 0.0;
    }

    pub fn step(&mut self, dt: f64) -> f64 {
        if self.mode == SpringMode::Idle {
            return self.value;
        }
        if dt > 0.0 && dt.is_finite() {
            self.elapsed += dt;
        }
        self.value = self.eval_position(self.elapsed);
        if (self.target - self.value).abs() < self.settle_eps
            && self.eval_velocity(self.elapsed).abs() < self.settle_eps
            && self.eval_accel(self.elapsed).abs() < self.settle_eps
        {
            self.snap(self.target);
        }
        self.value
    }
}

// ============================================================================
// Script Detection & Word Classification
// ============================================================================

/// Matches CJK Hanzi & Japanese Kana while deliberately excluding Hangul (`U+AC00..=D7AF`).
#[inline]
pub fn contains_cj_without_hangul(s: &str) -> bool {
    s.chars().any(|ch| {
        let cp = ch as u32;
        (0x4E00..=0x9FFF).contains(&cp)
            || (0x3400..=0x4DBF).contains(&cp)
            || (0x3040..=0x30FF).contains(&cp)
    })
}

/// Matches CJK Hanzi, Japanese Kana, and Korean Hangul.
#[inline]
pub fn contains_cjk_or_hangul(s: &str) -> bool {
    s.chars().any(|ch| {
        let cp = ch as u32;
        (0x4E00..=0x9FFF).contains(&cp)
            || (0x3400..=0x4DBF).contains(&cp)
            || (0x3040..=0x30FF).contains(&cp)
            || (0xAC00..=0xD7AF).contains(&cp)
    })
}

/// Printable ASCII word with `duration >= 1.0s` and `char_count > 7`.
#[inline]
pub fn is_long_ascii_skip_emphasis(s: &str, duration: f64) -> bool {
    let all_ascii = s.bytes().all(|b| {
        (0x20..=0x7E).contains(&b) || b == b'\t' || b == b'\n' || b == b'\r'
    });
    all_ascii && duration >= 1.0 && s.chars().count() > 7
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlossomWordCategory {
    Emph,
    CjWave,
    LongAscii,
    Normal,
    Bg,
}

#[derive(Clone, Copy, Debug)]
pub struct BlossomWordMeta {
    pub char_count: usize,
    pub byte_len: usize,
    pub has_cj: bool,
    pub has_cjk_or_hangul: bool,
    pub is_emphasis: bool,
    pub is_cj_wave: bool,
    pub is_long_ascii: bool,
    pub is_animated: bool,
    pub category: BlossomWordCategory,
    pub max_scale: f32,
    pub max_glow: f32,
    pub native_echo: bool,
}

pub fn classify_word(
    text: &str,
    duration: f64,
    is_bg: bool,
    explicit_emphasis: bool,
) -> BlossomWordMeta {
    let trimmed = text.trim();
    let char_count = trimmed.chars().count();
    let byte_len = trimmed.len();
    let has_cj = contains_cj_without_hangul(trimmed);
    let has_cjk_or_hangul = contains_cjk_or_hangul(trimmed);

    let eff_dur = if explicit_emphasis && !is_bg && !has_cj && char_count <= 7 {
        duration.max(1.35)
    } else {
        duration
    };

    let is_emphasis =
        eff_dur >= 1.0 && char_count <= 7 && char_count > 0 && !has_cj && !is_bg;
    let is_cj_wave = !is_emphasis && has_cj && char_count > 1;
    let is_long_ascii = !is_emphasis
        && !is_cj_wave
        && !is_bg
        && is_long_ascii_skip_emphasis(trimmed, duration);

    let category = if is_bg {
        BlossomWordCategory::Bg
    } else if is_emphasis {
        BlossomWordCategory::Emph
    } else if is_cj_wave {
        BlossomWordCategory::CjWave
    } else if is_long_ascii {
        BlossomWordCategory::LongAscii
    } else {
        BlossomWordCategory::Normal
    };

    let max_scale = if has_cj {
        1.0
    } else {
        remap_clamp(eff_dur, 1.0, 2.0, 1.0, 1.14) as f32
    };
    let max_glow = if has_cj {
        0.0
    } else {
        remap_clamp(eff_dur, 1.0, 1.5, 0.0, 0.35) as f32
    };
    let native_echo = is_emphasis
        && max_scale >= 1.13
        && eff_dur > 1.2
        && ((eff_dur / (byte_len.max(1) as f64)) * 0.4 < 0.1)
        && char_count < 5
        && !has_cj;

    BlossomWordMeta {
        char_count,
        byte_len,
        has_cj,
        has_cjk_or_hangul,
        is_emphasis,
        is_cj_wave,
        is_long_ascii,
        is_animated: is_emphasis || is_cj_wave,
        category,
        max_scale,
        max_glow,
        native_echo,
    }
}

// ============================================================================
// Per-Character 3-Spring State + 80-Slot Ring Buffer
// ============================================================================

#[derive(Clone, Copy, Debug, Default)]
pub struct BlossomEchoSample {
    pub scale: f32,
    pub x_spread_norm: f32,
    pub lift_dp: f32,
}

#[derive(Clone, Debug)]
pub struct BlossomCharState {
    grow_spring: AnalyticSpring,
    lift_spring: AnalyticSpring,
    settle_spring: AnalyticSpring,
    rise_triggered: bool,
    fall_triggered: bool,
    pub scale: f32,
    pub x_spread_norm: f32,
    pub lift_dp: f32,
    ring: Box<[BlossomEchoSample; RING_SIZE]>,
    ring_head: usize,
    ring_count: usize,
}

impl BlossomCharState {
    fn new(clamped_dur: f64) -> Self {
        Self {
            grow_spring: AnalyticSpring::new(1.0, clamped_dur, 0.0),
            lift_spring: AnalyticSpring::new(1.0, clamped_dur, 0.0),
            settle_spring: AnalyticSpring::new(1.0, clamped_dur, 0.0),
            rise_triggered: false,
            fall_triggered: false,
            scale: 1.0,
            x_spread_norm: 0.0,
            lift_dp: 0.0,
            ring: Box::new(
                [BlossomEchoSample {
                    scale: 1.0,
                    x_spread_norm: 0.0,
                    lift_dp: 0.0,
                }; RING_SIZE],
            ),
            ring_head: 0,
            ring_count: 0,
        }
    }

    fn reset(&mut self, clamped_dur: f64, initial_lift_dp: f32) {
        self.grow_spring = AnalyticSpring::new(1.0, clamped_dur, 0.0);
        self.lift_spring = AnalyticSpring::new(1.0, clamped_dur, 0.0);
        self.settle_spring = AnalyticSpring::new(1.0, clamped_dur, 0.0);
        self.rise_triggered = false;
        self.fall_triggered = false;
        self.scale = 1.0;
        self.x_spread_norm = 0.0;
        self.lift_dp = initial_lift_dp;
        self.clear_ring();
    }

    fn snap_completed(&mut self, lift_dp: f32) {
        self.rise_triggered = true;
        self.fall_triggered = true;
        self.grow_spring.snap(1.0);
        self.lift_spring.snap(1.0);
        self.settle_spring.snap(1.0);
        self.scale = 1.0;
        self.x_spread_norm = 0.0;
        self.lift_dp = lift_dp;
        self.clear_ring();
    }

    #[inline]
    fn clear_ring(&mut self) {
        self.ring_head = 0;
        self.ring_count = 0;
    }

    #[inline]
    fn push_ring(&mut self, scale: f32, x_spread_norm: f32, lift_dp: f32) {
        self.ring[self.ring_head] = BlossomEchoSample {
            scale,
            x_spread_norm,
            lift_dp,
        };
        self.ring_head = (self.ring_head + 1) % RING_SIZE;
        if self.ring_count < RING_SIZE {
            self.ring_count += 1;
        }
    }

    #[inline]
    pub fn sample_echo(&self, delay_frames: f64) -> Option<BlossomEchoSample> {
        if self.ring_count <= 1 {
            return None;
        }
        let max_back = self.ring_count - 1;
        let back = (delay_frames.floor() as isize).clamp(1, max_back as isize) as usize;
        let idx = (self.ring_head + RING_SIZE * 2 - back - 1) % RING_SIZE;
        Some(self.ring[idx])
    }
}

// ============================================================================
// Word & Line State
// ============================================================================

#[derive(Clone, Debug)]
pub struct BlossomWordState {
    pub meta: BlossomWordMeta,
    pub start_sec: f64,
    pub end_sec: f64,
    pub unit_dur: f64,
    pub dur: f64,
    pub clamped_dur: f64,
    pub char_spring_resp: f64,
    pub char_step: f64,
    pub hold_duration: f64,
    pub total_wave_time: f64,
    pub char_delay_sec: f64,
    /// Relative UTF-16 start offset of each trimmed scalar char inside the owning unit's UTF-16 span.
    char_u16_starts: Vec<u32>,

    normal_lift_spring: AnalyticSpring,
    word_lift1_spring: AnalyticSpring,
    word_lift2_spring: AnalyticSpring,
    glow_spring: AnalyticSpring,
    pub chars: Vec<BlossomCharState>,

    activated: bool,
    normal_lift_triggered: bool,
    word_lift1_triggered: bool,
    word_lift2_triggered: bool,
    glow_rise_triggered: bool,
    pub exiting: bool,
    exit_timer: f64,
    completed_line: bool,

    pub normal_lift_dp: f32,
    pub word_lift1_dp: f32,
    pub word_lift2_dp: f32,
    pub glow_intensity: f32,
    smooth_dt: f64,
}

impl BlossomWordState {
    pub fn from_unit(unit: &LyricCharUnit, is_bg: bool) -> Self {
        let unit_dur = (unit.end_sec - unit.start_sec).max(0.05);
        let mut meta = classify_word(&unit.ch_str, unit_dur, is_bg, unit.is_explicit_emphasis);
        let mut eff_dur = unit_dur;
        // AM-Light's hybrid unit builder splits multi-syllable Hangul words into single chars while
        // storing the enclosing word span duration in `unit.word_dur_sec`.
        let split_hangul = !is_bg
            && !meta.has_cj
            && meta.has_cjk_or_hangul
            && meta.char_count == 1
            && unit.word_dur_sec >= 1.0;
        if split_hangul {
            eff_dur = unit.word_dur_sec.max(unit_dur);
            let est_chars = (eff_dur / unit_dur).round().clamp(1.0, 7.0) as usize;
            let est_bytes = est_chars * 3;
            meta.is_emphasis = true;
            meta.is_animated = true;
            meta.category = BlossomWordCategory::Emph;
            meta.max_scale = remap_clamp(eff_dur, 1.0, 2.0, 1.0, 1.14) as f32;
            meta.max_glow = remap_clamp(eff_dur, 1.0, 1.5, 0.0, 0.35) as f32;
            meta.native_echo = meta.max_scale >= 1.13
                && eff_dur > 1.2
                && ((eff_dur / (est_bytes as f64)) * 0.4 < 0.1)
                && est_chars < 5;
        }
        let c_dur = eff_dur.min(3.0);
        let (char_step, hold_duration, char_spring_resp, glow_resp) = if split_hangul {
            (
                0.0,
                (unit_dur * 1.15).max(0.45),
                (unit_dur * 1.45).clamp(0.55, 1.15),
                (unit_dur * 0.85).clamp(0.28, 0.65),
            )
        } else if meta.is_cj_wave {
            let n = meta.char_count.max(1) as f64;
            let per_char = (eff_dur / n).max(0.15);
            (
                ((0.8 * eff_dur) / n).min(0.45),
                ((2.0 * eff_dur) / n).max(0.40),
                (per_char * 2.1).clamp(0.75, 1.50),
                c_dur.clamp(0.40, 1.10),
            )
        } else {
            let n = meta.char_count.max(1) as f64;
            (
                ((0.4 * eff_dur) / n).min(0.40),
                ((2.0 * eff_dur) / n).max(0.45),
                c_dur,
                (c_dur * 0.65).clamp(0.40, 1.15),
            )
        };
        let total_wave_time =
            char_step * (meta.char_count.saturating_sub(1) as f64) + hold_duration;
        let char_delay_sec = if char_step > 0.001 {
            char_step * 1.5
        } else {
            (unit_dur * 0.14).clamp(0.05, 0.11)
        };

        let normal_lift_spring = AnalyticSpring::from_physics(14.0, 7.0, 0.0);
        let word_lift_resp = c_dur * 1.25;

        let mut char_u16_starts = Vec::new();
        let mut chars = Vec::new();
        if meta.is_animated {
            let lead_u16: u32 = unit
                .ch_str
                .chars()
                .take_while(|c| c.is_whitespace())
                .map(|c| c.len_utf16() as u32)
                .sum();
            let trimmed = unit.ch_str.trim();
            char_u16_starts.reserve(meta.char_count);
            chars.reserve(meta.char_count);
            let mut off = lead_u16;
            for ch in trimmed.chars() {
                char_u16_starts.push(off);
                chars.push(BlossomCharState::new(char_spring_resp));
                off = off.saturating_add(ch.len_utf16() as u32);
            }
        }

        Self {
            meta,
            start_sec: unit.start_sec,
            end_sec: unit.end_sec,
            unit_dur,
            dur: eff_dur,
            clamped_dur: c_dur,
            char_spring_resp,
            char_step,
            hold_duration,
            total_wave_time,
            char_delay_sec,
            char_u16_starts,
            normal_lift_spring,
            word_lift1_spring: AnalyticSpring::new(1.0, word_lift_resp, 0.0),
            word_lift2_spring: AnalyticSpring::new(1.0, word_lift_resp, 0.0),
            glow_spring: AnalyticSpring::new(1.0, glow_resp, 0.0),
            chars,
            activated: false,
            normal_lift_triggered: false,
            word_lift1_triggered: false,
            word_lift2_triggered: false,
            glow_rise_triggered: false,
            exiting: false,
            exit_timer: 0.0,
            completed_line: false,
            normal_lift_dp: 0.0,
            word_lift1_dp: 0.0,
            word_lift2_dp: 0.0,
            glow_intensity: 0.0,
            smooth_dt: 1.0 / 60.0,
        }
    }

    /// Resolves the character index inside `self.chars` for a UTF-16 offset relative to `unit.utf16_start`.
    #[inline]
    pub fn char_idx_for_rel_u16(&self, rel_u16: u32) -> usize {
        if self.chars.is_empty() || self.char_u16_starts.is_empty() {
            return 0;
        }
        let pos = self.char_u16_starts.partition_point(|&s| s <= rel_u16);
        pos.saturating_sub(1).min(self.chars.len() - 1)
    }

    #[inline]
    pub fn allow_echo(&self, mode: BlossomEchoMode) -> bool {
        match mode {
            BlossomEchoMode::Auto => self.meta.native_echo,
            BlossomEchoMode::Force => self.meta.is_emphasis,
            BlossomEchoMode::Off => false,
        }
    }

    #[inline]
    pub fn sample_char_echo(&self, char_idx: usize) -> Option<BlossomEchoSample> {
        let ch = self.chars.get(char_idx)?;
        let delay_frames = self.char_delay_sec / self.smooth_dt.max(0.004);
        ch.sample_echo(delay_frames)
    }

    #[inline]
    pub fn long_ascii_lift_dp(&self) -> f32 {
        self.word_lift1_dp * 0.55 + self.word_lift2_dp * 0.45
    }

    #[inline]
    pub fn display_lift_dp(&self) -> f32 {
        if self.meta.is_animated && !self.chars.is_empty() {
            let sum: f32 = self.chars.iter().map(|c| c.lift_dp).sum();
            sum / (self.chars.len() as f32)
        } else if self.meta.is_long_ascii {
            self.long_ascii_lift_dp()
        } else {
            self.normal_lift_dp
        }
    }

    #[inline]
    pub fn is_animating(&self) -> bool {
        if self.exiting {
            return true;
        }
        if self.completed_line {
            return !self.normal_lift_spring.is_settled();
        }
        if !self.activated {
            return false;
        }
        !self.normal_lift_spring.is_settled()
            || !self.word_lift1_spring.is_settled()
            || !self.word_lift2_spring.is_settled()
            || !self.glow_spring.is_settled()
            || self.chars.iter().any(|c| {
                !c.grow_spring.is_settled()
                    || !c.lift_spring.is_settled()
                    || !c.settle_spring.is_settled()
            })
    }

    pub fn reset_for_upcoming(&mut self) {
        self.activated = false;
        self.exiting = false;
        self.exit_timer = 0.0;
        self.completed_line = false;
        self.normal_lift_triggered = false;
        self.word_lift1_triggered = false;
        self.word_lift2_triggered = false;
        self.glow_rise_triggered = false;
        self.normal_lift_spring.snap(0.0);
        self.word_lift1_spring.snap(0.0);
        self.word_lift2_spring.snap(0.0);
        self.glow_spring.snap(0.0);
        self.normal_lift_dp = 0.0;
        self.word_lift1_dp = 0.0;
        self.word_lift2_dp = 0.0;
        self.glow_intensity = 0.0;
        for ch in &mut self.chars {
            ch.reset(self.char_spring_resp, 0.0);
        }
    }

    pub fn snap_as_completed(&mut self, lift_dp: f32) {
        self.activated = true;
        self.exiting = false;
        self.exit_timer = 0.0;
        self.completed_line = true;
        self.normal_lift_triggered = true;
        self.word_lift1_triggered = true;
        self.word_lift2_triggered = true;
        self.glow_rise_triggered = true;
        self.normal_lift_spring.snap(1.0);
        self.word_lift1_spring.snap(1.0);
        self.word_lift2_spring.snap(1.0);
        self.glow_spring.snap(0.0);
        self.normal_lift_dp = lift_dp;
        self.word_lift1_dp = lift_dp;
        self.word_lift2_dp = lift_dp;
        self.glow_intensity = 0.0;
        for ch in &mut self.chars {
            ch.snap_completed(lift_dp);
        }
    }

    pub fn start_exit(&mut self) {
        if self.exiting || !self.activated {
            return;
        }
        self.exiting = true;
        self.completed_line = true;
        self.exit_timer = BLOSSOM_EXIT_SEC;
        self.normal_lift_spring.set_target(0.0, 0.0);
    }

    pub fn update(&mut self, now_sec: f64, dt: f64, line_is_active: bool, cfg: BlossomMotionConfig) {
        let lift_dp = cfg.lift_dp();
        let safe_dt = if dt.is_finite() { dt.clamp(0.0, 0.05) } else { 0.0 };
        if safe_dt > 0.0005 {
            self.smooth_dt = self.smooth_dt * 0.85 + safe_dt * 0.15;
        }

        if self.exiting {
            let prev_normal = self.normal_lift_dp;
            self.normal_lift_spring.step(safe_dt);
            self.normal_lift_dp = self.normal_lift_spring.value() * lift_dp;

            if self.exit_timer > 0.0 {
                let next_timer = (self.exit_timer - safe_dt).max(0.0);
                let ratio = (next_timer / self.exit_timer) as f32;
                self.word_lift1_dp *= ratio;
                self.word_lift2_dp *= ratio;
                self.glow_intensity *= ratio;
                for ch in &mut self.chars {
                    ch.scale = 1.0 + (ch.scale - 1.0) * ratio;
                    ch.x_spread_norm *= ratio;
                    ch.lift_dp = (ch.lift_dp - prev_normal) * ratio + self.normal_lift_dp;
                }
                self.exit_timer = next_timer;
                if next_timer <= 0.0 {
                    self.exiting = false;
                    self.glow_intensity = 0.0;
                    self.word_lift1_dp = 0.0;
                    self.word_lift2_dp = 0.0;
                    for ch in &mut self.chars {
                        ch.lift_dp = self.normal_lift_dp;
                        ch.scale = 1.0;
                        ch.x_spread_norm = 0.0;
                        ch.clear_ring();
                    }
                }
            }
            return;
        }

        if !line_is_active {
            if self.completed_line {
                if !self.normal_lift_spring.is_settled() && safe_dt > 0.0 {
                    self.normal_lift_spring.step(safe_dt);
                }
                self.normal_lift_dp = self.normal_lift_spring.value() * lift_dp;
                self.word_lift1_dp = 0.0;
                self.word_lift2_dp = 0.0;
                self.glow_intensity = 0.0;
                if self.meta.is_animated {
                    for ch in &mut self.chars {
                        ch.lift_dp = self.normal_lift_dp;
                    }
                }
            }
            return;
        }

        let elapsed = now_sec - self.start_sec;
        if elapsed < 0.0 {
            if self.activated {
                self.reset_for_upcoming();
            }
            return;
        }

        if !self.activated {
            self.activated = true;
            self.completed_line = false;
            self.normal_lift_triggered = false;
            self.word_lift1_triggered = false;
            self.word_lift2_triggered = false;
            self.glow_rise_triggered = false;
        }

        if !self.normal_lift_triggered {
            self.normal_lift_triggered = true;
            self.normal_lift_spring.set_target(1.0, 0.0);
        }
        self.normal_lift_spring.step(safe_dt);
        self.normal_lift_dp = self.normal_lift_spring.value() * lift_dp;

        if elapsed >= 0.0 && !self.word_lift1_triggered {
            self.word_lift1_triggered = true;
            self.word_lift1_spring.set_target(1.0, 0.0);
        }
        let phase2_trigger = ((self.meta.char_count + 1) as f64) * self.char_step * 1.5;
        if elapsed >= phase2_trigger && !self.word_lift2_triggered {
            self.word_lift2_triggered = true;
            self.word_lift2_spring.set_target(1.0, 0.0);
        }
        self.word_lift1_spring.step(safe_dt);
        self.word_lift2_spring.step(safe_dt);
        self.word_lift1_dp = self.word_lift1_spring.value() * lift_dp;
        self.word_lift2_dp = self.word_lift2_spring.value() * lift_dp;

        if self.meta.is_emphasis {
            if elapsed >= 0.0 && !self.glow_rise_triggered {
                self.glow_rise_triggered = true;
                self.glow_spring.set_target(1.0, 0.0);
            }
            let glow_hold_end = self.total_wave_time.max(self.unit_dur);
            if elapsed >= glow_hold_end && self.glow_spring.target_f64() != 0.0 {
                self.glow_spring.set_target(0.0, 0.0);
            }
            self.glow_spring.step(safe_dt);
            self.glow_intensity = self.meta.max_glow * self.glow_spring.value();
        } else {
            self.glow_intensity = 0.0;
        }

        if self.meta.is_animated {
            let n = self.chars.len();
            let extra_lift_factor = if cfg.emphasis_version == BlossomEmphasisVersion::V1
                && !self.meta.has_cj
                && self.meta.is_emphasis
            {
                ((self.dur - 1.0).clamp(0.0, 1.0) * 1.5) as f32
            } else {
                0.0
            };

            for (i, ch) in self.chars.iter_mut().enumerate() {
                let t_rise = (i as f64) * self.char_step;
                let t_fall = t_rise + self.hold_duration;

                if elapsed >= t_rise && !ch.rise_triggered {
                    ch.rise_triggered = true;
                    ch.grow_spring.set_target(1.0, 0.0);
                    ch.lift_spring.set_target(1.0, 0.0);
                }
                if elapsed >= t_fall && !ch.fall_triggered {
                    ch.fall_triggered = true;
                    ch.settle_spring.set_target(1.0, 0.0);
                }

                ch.grow_spring.step(safe_dt);
                ch.lift_spring.step(safe_dt);
                ch.settle_spring.step(safe_dt);

                let envelope = ch.grow_spring.value() * (1.0 - ch.settle_spring.value());
                ch.scale = 1.0 + (self.meta.max_scale - 1.0) * envelope;
                ch.x_spread_norm =
                    ((i as f32) - ((n as f32) - 1.0) * 0.5) * 0.5 * envelope * (self.meta.max_scale - 1.0);

                let mut lift_y = ch.lift_spring.value() * lift_dp;
                if extra_lift_factor > 0.0 {
                    lift_y += extra_lift_factor * envelope * lift_dp;
                }
                ch.lift_dp = lift_y;
                ch.push_ring(ch.scale, ch.x_spread_norm, ch.lift_dp);
            }
        }
    }

    /// Simulates smoothly from word start to `now_sec` so seeks match live playback and fill the
    /// 80-slot echo ring buffer immediately.
    pub fn fast_forward_to(&mut self, now_sec: f64, cfg: BlossomMotionConfig) {
        self.reset_for_upcoming();
        let elapsed = now_sec - self.start_sec;
        if elapsed < 0.0 {
            return;
        }
        let steps = ((elapsed * 60.0).ceil() as usize).clamp(30, 180);
        let dt = elapsed / (steps as f64);
        for s in 1..=steps {
            self.update(self.start_sec + dt * (s as f64), dt, true, cfg);
        }
    }
}

/// Manages Blossom word states for both main and background vocal units of one lyric line.
#[derive(Clone, Debug, Default)]
pub struct BlossomLineState {
    pub words: Vec<BlossomWordState>,
    pub bg_words: Vec<BlossomWordState>,
    by_word: bool,
    was_active: bool,
    initialized: bool,
}

impl BlossomLineState {
    pub fn ensure_synced(
        &mut self,
        main_units: &[LyricCharUnit],
        bg_units: &[LyricCharUnit],
        by_word: bool,
    ) {
        if self.initialized
            && self.by_word == by_word
            && self.words.len() == main_units.len()
            && self.bg_words.len() == bg_units.len()
        {
            return;
        }
        self.words = main_units
            .iter()
            .map(|u| BlossomWordState::from_unit(u, false))
            .collect();
        self.bg_words = bg_units
            .iter()
            .map(|u| BlossomWordState::from_unit(u, true))
            .collect();
        self.by_word = by_word;
        self.was_active = false;
        self.initialized = true;
    }

    pub fn clear(&mut self) {
        self.words.clear();
        self.bg_words.clear();
        self.was_active = false;
        self.initialized = false;
    }

    pub fn sync_for_seek(
        &mut self,
        target_time: f64,
        is_active: bool,
        is_past: bool,
        cfg: BlossomMotionConfig,
    ) {
        let lift_dp = cfg.lift_dp();
        self.was_active = is_active;
        for w in self.words.iter_mut().chain(self.bg_words.iter_mut()) {
            if is_past || (is_active && target_time > w.end_sec + 0.5) {
                w.snap_as_completed(lift_dp);
            } else if is_active && target_time >= w.start_sec {
                w.fast_forward_to(target_time, cfg);
            } else {
                w.reset_for_upcoming();
            }
        }
    }

    pub fn update(
        &mut self,
        now_sec: f64,
        dt: f64,
        is_active: bool,
        cfg: BlossomMotionConfig,
    ) {
        if self.was_active && !is_active {
            for w in self.words.iter_mut().chain(self.bg_words.iter_mut()) {
                w.start_exit();
            }
        }
        self.was_active = is_active;

        for w in self.words.iter_mut().chain(self.bg_words.iter_mut()) {
            w.update(now_sec, dt, is_active, cfg);
        }
    }

    #[inline]
    pub fn is_animating(&self) -> bool {
        self.words.iter().any(BlossomWordState::is_animating)
            || self.bg_words.iter().any(BlossomWordState::is_animating)
    }

    #[inline]
    pub fn peak_glow(&self) -> f32 {
        self.words
            .iter()
            .fold(0.0f32, |acc, w| acc.max(w.glow_intensity))
    }
}

// ============================================================================
// Exact Direct2D Transform Helper
// ============================================================================

/// Combines line-level scaling `combined_scale` around `(pivot_x, pivot_y)` with per-glyph
/// displacement `(draw_dx, draw_dy)` and symmetric glyph scaling `glyph_scale` around
/// `(cx + draw_dx, base_y + draw_dy)` (Direct2D row-vector convention).
#[cfg(target_os = "windows")]
#[inline]
pub fn eval_blossom_glyph_matrix(
    pivot_x: f32,
    pivot_y: f32,
    combined_scale: f32,
    cx: f32,
    base_y: f32,
    draw_dx: f32,
    draw_dy: f32,
    glyph_scale: f32,
) -> Matrix3x2 {
    let c = combined_scale;
    let s = glyph_scale;
    Matrix3x2 {
        M11: c * s,
        M12: 0.0,
        M21: 0.0,
        M22: c * s,
        M31: pivot_x * (1.0 - c) + c * (draw_dx + cx * (1.0 - s)),
        M32: pivot_y * (1.0 - c) + c * (draw_dy + base_y * (1.0 - s)),
    }
}

/// Maps line-space gradient endpoints `(line_x0, line_x1)` back into a glyph's pre-transform
/// local coordinate space so the 30 DIP sweep edge remains razor-aligned across lifted/scaled chars.
#[inline]
pub fn inverse_map_sweep_x(line_x: f32, cx: f32, draw_dx: f32, glyph_scale: f32) -> f32 {
    let inv = 1.0 / glyph_scale.max(0.05);
    cx + (line_x - (cx + draw_dx)) * inv
}

// ============================================================================
// LyricsBlossom TrackInfo Marquee + Left-Edge Fade Gutter + ProgressBar Visual
// ============================================================================

/// Exact LyricsBlossom `TrackInfo` marquee box with a left-edge fade gutter (`+left_fade`).
/// Stationary text sits at local X = `+left_fade`, keeping screen X flush with `col_rect.x`
/// while providing an invisible left fade-out runway once scrolling begins.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BlossomMarqueeGeometry {
    pub container_rect: RectF,
    pub left_fade: f32,
    pub right_fade: f32,
    pub rest_local_x: f32,
    pub avail_width: f32,
}

impl BlossomMarqueeGeometry {
    pub fn from_column(col_rect: RectF, ctrl_scale: f32) -> Self {
        let s = if ctrl_scale.is_finite() {
            ctrl_scale.max(0.5)
        } else {
            1.0
        };
        let raw_fade = (BLOSSOM_MARQUEE_FADE_BASE_DIP * s).clamp(10.0, 24.0);
        let max_side = (col_rect.w.max(0.0) * 0.25).max(0.0);
        let left_fade = raw_fade.min(col_rect.x.max(0.0)).min(max_side);
        let right_fade = raw_fade.min(max_side);
        let container_rect = RectF::new(
            col_rect.x - left_fade,
            col_rect.y,
            (col_rect.w + left_fade).max(0.0),
            col_rect.h.max(0.0),
        );
        let avail_width = (container_rect.w - left_fade - right_fade).max(0.0);
        Self {
            container_rect,
            left_fade,
            right_fade,
            rest_local_x: left_fade,
            avail_width,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum BlossomMarqueePhase {
    Idle,
    Waiting {
        wait_until: f64,
    },
    SyncBarrier,
    Scrolling {
        start_sec: f64,
        duration_sec: f64,
        dist_dip: f32,
    },
}

#[derive(Clone, Debug)]
struct BlossomMarqueeSlot {
    text_key: String,
    text_w: f32,
    avail_w: f32,
    phase: BlossomMarqueePhase,
    offset_dip: f32,
}

impl Default for BlossomMarqueeSlot {
    fn default() -> Self {
        Self {
            text_key: String::new(),
            text_w: 0.0,
            avail_w: 0.0,
            phase: BlossomMarqueePhase::Idle,
            offset_dip: 0.0,
        }
    }
}

impl BlossomMarqueeSlot {
    #[inline]
    fn is_overflowing(&self) -> bool {
        self.text_w.is_finite()
            && self.avail_w.is_finite()
            && self.avail_w > 0.0
            && self.text_w > self.avail_w + 0.5
    }
}

/// 2-slot synchronized marquee group mirroring LyricsBlossom's `MarqueeSyncGroup` (`0x140164430`).
/// When both Title and Artist overflow, whichever finishes its cycle and 2.0s pause first holds
/// at `SyncBarrier` until the sibling also finishes resting, launching both on the same frame.
#[derive(Clone, Debug)]
pub struct BlossomMarqueeSyncGroup {
    slots: [BlossomMarqueeSlot; 2],
}

impl Default for BlossomMarqueeSyncGroup {
    fn default() -> Self {
        Self::new()
    }
}

impl BlossomMarqueeSyncGroup {
    pub const TITLE: usize = 0;
    pub const ARTIST: usize = 1;

    pub fn new() -> Self {
        Self {
            slots: [BlossomMarqueeSlot::default(), BlossomMarqueeSlot::default()],
        }
    }

    pub fn reset(&mut self) {
        self.slots[0] = BlossomMarqueeSlot::default();
        self.slots[1] = BlossomMarqueeSlot::default();
    }

    pub fn sync_slot(
        &mut self,
        slot_idx: usize,
        text: &str,
        text_w: f32,
        avail_w: f32,
        now_sec: f64,
        reduce_motion: bool,
    ) {
        let Some(slot) = self.slots.get_mut(slot_idx) else {
            return;
        };
        let tw = if text_w.is_finite() {
            text_w.max(0.0)
        } else {
            0.0
        };
        let aw = if avail_w.is_finite() {
            avail_w.max(0.0)
        } else {
            0.0
        };
        let changed = slot.text_key != text
            || (slot.avail_w - aw).abs() > 1.5
            || (slot.text_w - tw).abs() > 1.5;
        if changed {
            slot.text_key.clear();
            slot.text_key.push_str(text);
            slot.text_w = tw;
            slot.avail_w = aw;
            slot.offset_dip = 0.0;
            slot.phase = if !reduce_motion && slot.is_overflowing() {
                BlossomMarqueePhase::Waiting {
                    wait_until: now_sec + BLOSSOM_MARQUEE_PAUSE_SEC,
                }
            } else {
                BlossomMarqueePhase::Idle
            };
        } else if reduce_motion || !slot.is_overflowing() {
            slot.offset_dip = 0.0;
            slot.phase = BlossomMarqueePhase::Idle;
        } else if slot.phase == BlossomMarqueePhase::Idle {
            slot.offset_dip = 0.0;
            slot.phase = BlossomMarqueePhase::Waiting {
                wait_until: now_sec + BLOSSOM_MARQUEE_PAUSE_SEC,
            };
        }
    }

    pub fn step(&mut self, now_sec: f64, reduce_motion: bool) {
        if reduce_motion {
            for slot in &mut self.slots {
                slot.offset_dip = 0.0;
                slot.phase = BlossomMarqueePhase::Idle;
            }
            return;
        }
        for slot in &mut self.slots {
            if !slot.is_overflowing() {
                slot.offset_dip = 0.0;
                slot.phase = BlossomMarqueePhase::Idle;
                continue;
            }
            match slot.phase {
                BlossomMarqueePhase::Idle => {
                    slot.offset_dip = 0.0;
                    slot.phase = BlossomMarqueePhase::Waiting {
                        wait_until: now_sec + BLOSSOM_MARQUEE_PAUSE_SEC,
                    };
                }
                BlossomMarqueePhase::Waiting { wait_until } => {
                    slot.offset_dip = 0.0;
                    if now_sec >= wait_until {
                        slot.phase = BlossomMarqueePhase::SyncBarrier;
                    }
                }
                BlossomMarqueePhase::SyncBarrier => {
                    slot.offset_dip = 0.0;
                }
                BlossomMarqueePhase::Scrolling {
                    start_sec,
                    duration_sec,
                    dist_dip,
                } => {
                    let t = ((now_sec - start_sec) / duration_sec.max(1e-6)).clamp(0.0, 1.0);
                    if t >= 1.0 {
                        // Instant seamless snap back to rest (`cb_continuous` @ 0x140165280)
                        slot.offset_dip = 0.0;
                        slot.phase = BlossomMarqueePhase::Waiting {
                            wait_until: now_sec + BLOSSOM_MARQUEE_PAUSE_SEC,
                        };
                    } else {
                        slot.offset_dip = (t as f32) * dist_dip;
                    }
                }
            }
        }

        let mut any_overflow = false;
        let mut all_ready = true;
        for slot in &self.slots {
            if slot.is_overflowing() {
                any_overflow = true;
                if slot.phase != BlossomMarqueePhase::SyncBarrier {
                    all_ready = false;
                    break;
                }
            }
        }
        if any_overflow && all_ready {
            for slot in &mut self.slots {
                if slot.is_overflowing() {
                    let dist_dip = slot.text_w + BLOSSOM_MARQUEE_GAP_DIP;
                    let duration_sec =
                        ((dist_dip as f64) / (BLOSSOM_MARQUEE_SPEED_DIP_S as f64)).max(1e-6);
                    slot.offset_dip = 0.0;
                    slot.phase = BlossomMarqueePhase::Scrolling {
                        start_sec: now_sec,
                        duration_sec,
                        dist_dip,
                    };
                }
            }
        }
    }

    #[inline]
    pub fn slot_state(&self, slot_idx: usize) -> (f32, bool) {
        self.slots
            .get(slot_idx)
            .map(|s| (s.offset_dip, s.is_overflowing()))
            .unwrap_or((0.0, false))
    }

    #[inline]
    pub fn is_scrolling(&self) -> bool {
        self.slots
            .iter()
            .any(|s| matches!(s.phase, BlossomMarqueePhase::Scrolling { .. }))
    }

    pub fn next_wake_sec(&self, now_sec: f64) -> Option<f32> {
        let mut best: Option<f32> = None;
        for slot in &self.slots {
            if !slot.is_overflowing() {
                continue;
            }
            let cand = match slot.phase {
                BlossomMarqueePhase::Scrolling { .. } | BlossomMarqueePhase::SyncBarrier => {
                    Some(0.0)
                }
                BlossomMarqueePhase::Waiting { wait_until } => {
                    Some((wait_until - now_sec).max(0.0) as f32)
                }
                BlossomMarqueePhase::Idle => Some(BLOSSOM_MARQUEE_PAUSE_SEC as f32),
            };
            if let Some(c) = cand {
                best = Some(match best {
                    Some(prev) => prev.min(c),
                    None => c,
                });
            }
        }
        best
    }
}

/// Exact LyricsBlossom dual-pass capsule `ProgressBar` visual parameters (`0x140167ea0..0x140168134`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BlossomProgressVisual {
    pub height: f32,
    pub track_alpha: f32,
    pub fill_alpha: f32,
}

#[inline]
pub fn eval_blossom_progress_visual(
    base_h: f32,
    spring_scale: f32,
    opacity: f32,
) -> BlossomProgressVisual {
    let s = if spring_scale.is_finite() {
        spring_scale.clamp(1.0, 2.0)
    } else {
        1.0
    };
    let hover_t = (s - 1.0).clamp(0.0, 1.0);
    let op = if opacity.is_finite() {
        opacity.clamp(0.0, 1.0)
    } else {
        0.0
    };
    BlossomProgressVisual {
        height: base_h.max(1.0) * s,
        track_alpha: ((50.0 + 50.0 * hover_t) / 255.0) * op,
        fill_alpha: ((100.0 + 155.0 * hover_t) / 255.0) * op,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unit(text: &str, start: f64, end: f64, explicit: bool) -> LyricCharUnit {
        LyricCharUnit {
            ch_str: text.to_string(),
            start_sec: start,
            end_sec: end,
            word_dur_sec: end - start,
            utf16_start: 0,
            utf16_len: text.encode_utf16().count() as u32,
            is_sustained: end - start >= 1.0,
            is_explicit_emphasis: explicit,
            ..Default::default()
        }
    }

    #[test]
    fn analytic_spring_converges_and_preserves_velocity() {
        let mut crit = AnalyticSpring::new(1.0, 0.5, 0.0);
        crit.set_target(1.0, 0.0);
        for _ in 0..90 {
            crit.step(1.0 / 60.0);
        }
        assert!(crit.is_settled());
        assert!((crit.value() - 1.0).abs() < 0.015);

        // Normal-word lift spring: m=1, k=14, c=7 => zeta ~= 0.9354 (slightly underdamped)
        let mut norm = AnalyticSpring::from_physics(14.0, 7.0, 0.0);
        norm.set_target(1.0, 0.0);
        let mut peak = 0.0f32;
        for _ in 0..180 {
            norm.step(1.0 / 60.0);
            peak = peak.max(norm.value());
        }
        assert!(peak > 0.99 && peak < 1.02, "peak={peak}");
        assert!(norm.is_settled());

        // Mid-flight retarget preserves velocity without jump
        let mut rt = AnalyticSpring::new(0.8, 0.4, 0.0);
        rt.set_target(1.0, 0.0);
        for _ in 0..6 {
            rt.step(1.0 / 60.0);
        }
        let before = rt.value();
        rt.set_target(0.2, 0.0);
        let after = rt.value();
        assert!((after - before).abs() < 1e-6);
    }

    #[test]
    fn word_classification_matches_lyrics_blossom_rules() {
        let en = classify_word("Glow", 2.2, false, false);
        assert_eq!(en.category, BlossomWordCategory::Emph);
        assert!((en.max_scale - 1.14).abs() < 1e-4);
        assert!((en.max_glow - 0.35).abs() < 1e-4);
        assert!(en.is_animated);

        let cjk = classify_word("整片海面", 1.8, false, false);
        assert_eq!(cjk.category, BlossomWordCategory::CjWave);
        assert_eq!(cjk.max_scale, 1.0);
        assert_eq!(cjk.max_glow, 0.0);
        assert!(cjk.is_animated);

        let single_cjk = classify_word("微", 0.4, false, false);
        assert_eq!(single_cjk.category, BlossomWordCategory::Normal);
        assert!(!single_cjk.is_animated);

        let long_ascii = classify_word("Unstoppable", 1.75, false, false);
        assert_eq!(long_ascii.category, BlossomWordCategory::LongAscii);
        assert!(!long_ascii.is_animated);

        let bg = classify_word("(light)", 1.5, true, false);
        assert_eq!(bg.category, BlossomWordCategory::Bg);
        assert!(!bg.is_animated);

        let ko = classify_word("영원히", 2.05, false, false);
        assert_eq!(ko.category, BlossomWordCategory::Emph);
        assert!(ko.native_echo, "3-syllable Hangul (9 UTF-8 bytes) triggers native echo");
    }

    #[test]
    fn wave_lift_v1_extra_echo_and_exit_decay() {
        let cfg_v0 = BlossomMotionConfig {
            lift_level: 2, // 4.0 dp
            emphasis_version: BlossomEmphasisVersion::V0,
            ..Default::default()
        };
        let cfg_v1 = BlossomMotionConfig {
            emphasis_version: BlossomEmphasisVersion::V1,
            ..cfg_v0
        };
        let u = unit("Glow", 10.0, 12.2, false);
        let mut w0 = BlossomWordState::from_unit(&u, false);
        let mut w1 = BlossomWordState::from_unit(&u, false);
        w0.fast_forward_to(11.15, cfg_v0);
        w1.fast_forward_to(11.15, cfg_v1);
        assert!(w1.chars[0].lift_dp > w0.chars[0].lift_dp + 1.0);
        assert!(w1.chars[0].scale > 1.05);
        assert!(w1.glow_intensity > 0.20);
        assert!(w1.sample_char_echo(0).is_some());

        // Smooth 0.25s exit decay reduces scale/glow toward baseline
        let glow_before = w1.glow_intensity;
        w1.start_exit();
        w1.update(11.20, 0.05, false, cfg_v1);
        assert!(w1.glow_intensity < glow_before && w1.glow_intensity > 0.0);
        for _ in 0..20 {
            w1.update(11.50, 0.02, false, cfg_v1);
        }
        assert!(!w1.exiting);
        assert_eq!(w1.glow_intensity, 0.0);

        // Split single-char Hangul syllable with enclosing `word_dur_sec = 2.05` triggers echo & settles cleanly
        let mut ko_u = unit("원", 34.85, 35.53, false);
        ko_u.word_dur_sec = 2.05;
        let mut ko_w = BlossomWordState::from_unit(&ko_u, false);
        assert_eq!(ko_w.meta.category, BlossomWordCategory::Emph);
        assert!(ko_w.meta.native_echo);
        ko_w.fast_forward_to(35.15, cfg_v1);
        assert!(ko_w.sample_char_echo(0).is_some());
        for _ in 0..300 {
            ko_w.update(35.15, 1.0 / 60.0, true, cfg_v1);
        }
        assert!(!ko_w.is_animating(), "springs must settle when paused at fixed playhead");
    }

    #[test]
    fn transform_matrix_maps_pivot_and_lift_accurately() {
        let m = eval_blossom_glyph_matrix(100.0, 200.0, 1.0, 50.0, 80.0, 3.0, -7.5, 1.14);
        let px = 50.0 * m.M11 + 80.0 * m.M21 + m.M31;
        let py = 50.0 * m.M12 + 80.0 * m.M22 + m.M32;
        assert!((px - 53.0).abs() < 1e-4, "px={px}");
        assert!((py - 72.5).abs() < 1e-4, "py={py}");

        let m_unit = eval_blossom_glyph_matrix(100.0, 200.0, 1.0, 50.0, 80.0, 0.0, -5.0, 1.0);
        let py_unit = 80.0 * m_unit.M22 + m_unit.M32;
        assert!((py_unit - 75.0).abs() < 1e-4, "py_unit={py_unit}");
    }

    #[test]
    fn base_glow_default_off_and_cache_bits_change() {
        let def = BlossomMotionConfig::default();
        assert!(!def.base_glow);
        let on = BlossomMotionConfig {
            base_glow: true,
            ..def
        };
        assert_ne!(def.cache_bits(), on.cache_bits());
    }

    #[test]
    fn silky_blossom_wave_immediate_char0_and_emphasis_glow_hold() {
        let cfg = BlossomMotionConfig::default();
        let lift_dp = cfg.lift_dp();

        // Exact LyricsBlossom normal_lift_spring (m=1, k=14, c=7) yields a silky graduated wave:
        // gentle takeoff at 0.15s, mid-flight rise at 0.45s, smooth cushion settle at 1.10s.
        let cj_u = unit("微", 10.0, 10.35, false);
        let mut cj_early = BlossomWordState::from_unit(&cj_u, false);
        cj_early.fast_forward_to(10.15, cfg);
        assert!(
            cj_early.display_lift_dp() > 0.25 && cj_early.display_lift_dp() < lift_dp * 0.35,
            "cjk early lift={}",
            cj_early.display_lift_dp()
        );
        let mut cj_mid = BlossomWordState::from_unit(&cj_u, false);
        cj_mid.fast_forward_to(10.45, cfg);
        assert!(
            cj_mid.display_lift_dp() > lift_dp * 0.50
                && cj_mid.display_lift_dp() < lift_dp * 0.85,
            "cjk mid lift={}",
            cj_mid.display_lift_dp()
        );
        let mut cj_settle = BlossomWordState::from_unit(&cj_u, false);
        cj_settle.fast_forward_to(11.10, cfg);
        assert!(
            cj_settle.display_lift_dp() > lift_dp * 0.92,
            "cjk settle lift={}",
            cj_settle.display_lift_dp()
        );

        // Multi-char EMPH starts lifting char 0 immediately with zero dead delay.
        let glow_u = unit("Glow", 10.0, 12.2, false);
        let mut glow_w = BlossomWordState::from_unit(&glow_u, false);
        glow_w.fast_forward_to(10.10, cfg);
        assert!(
            glow_w.chars[0].lift_dp > 0.2,
            "char0 lift={}",
            glow_w.chars[0].lift_dp
        );

        // 7-letter emphasis word holds strong glow all the way to end_sec.
        let seven_u = unit("Forever", 20.0, 21.6, false);
        let mut seven_w = BlossomWordState::from_unit(&seven_u, false);
        seven_w.fast_forward_to(21.6, cfg);
        assert!(
            seven_w.glow_intensity > 0.30,
            "seven glow={}",
            seven_w.glow_intensity
        );

        // Split Hangul final syllable reaches >85% of max_glow by end_sec and produces echo.
        let mut ko_u = unit("히", 35.54, 36.22, false);
        ko_u.word_dur_sec = 2.05;
        let mut ko_w = BlossomWordState::from_unit(&ko_u, false);
        ko_w.fast_forward_to(36.22, cfg);
        assert!(
            ko_w.glow_intensity > ko_w.meta.max_glow * 0.85,
            "ko glow={} max={}",
            ko_w.glow_intensity,
            ko_w.meta.max_glow
        );
        assert!(ko_w.sample_char_echo(0).is_some());
    }

    #[test]
    fn blossom_marquee_geometry_aligns_rest_char_to_column_left() {
        let col = RectF::new(76.0, 380.0, 280.0, 34.0);
        let geom = BlossomMarqueeGeometry::from_column(col, 1.0);
        assert!((geom.left_fade - 15.0).abs() < 1e-4);
        assert!((geom.right_fade - 15.0).abs() < 1e-4);
        assert!((geom.container_rect.x - 61.0).abs() < 1e-4);
        assert!((geom.container_rect.w - 295.0).abs() < 1e-4);
        assert!((geom.container_rect.x + geom.rest_local_x - col.x).abs() < 1e-4);
        assert!((geom.avail_width - (col.w - geom.right_fade)).abs() < 1e-4);

        // Near left screen edge, `left_fade` clamps safely without going negative.
        let edge_col = RectF::new(6.0, 100.0, 200.0, 30.0);
        let edge = BlossomMarqueeGeometry::from_column(edge_col, 1.0);
        assert!((edge.left_fade - 6.0).abs() < 1e-4);
        assert!(edge.container_rect.x >= 0.0);
        assert!((edge.container_rect.x + edge.rest_local_x - edge_col.x).abs() < 1e-4);
    }

    #[test]
    fn blossom_marquee_sync_group_waits_for_both_overflowing_lines() {
        let mut group = BlossomMarqueeSyncGroup::new();
        // Title overflows by 60 DIP (loop span = 300 -> 5.0s scroll)
        // Artist overflows by 180 DIP (loop span = 420 -> 7.0s scroll)
        group.sync_slot(BlossomMarqueeSyncGroup::TITLE, "Long Title", 260.0, 200.0, 0.0, false);
        group.sync_slot(BlossomMarqueeSyncGroup::ARTIST, "Longer Artist", 380.0, 200.0, 0.0, false);
        group.step(0.0, false);
        assert_eq!(group.slot_state(0), (0.0, true));
        assert_eq!(group.slot_state(1), (0.0, true));
        assert!(!group.is_scrolling());
        assert!((group.next_wake_sec(0.5).unwrap() - 1.5).abs() < 1e-4);

        // Both launch simultaneously once the 2.0s initial pause expires.
        group.step(2.0, false);
        assert!(group.is_scrolling());
        group.step(3.0, false);
        assert!((group.slot_state(0).0 - 60.0).abs() < 1e-3);
        assert!((group.slot_state(1).0 - 60.0).abs() < 1e-3);

        // Title completes at 2.0 + 5.0 = 7.0s, enters 2.0s pause -> ready at 9.0s.
        group.step(7.05, false);
        assert_eq!(group.slot_state(0).0, 0.0);
        assert!(group.slot_state(1).0 > 300.0);

        // Artist finishes at 2.0 + 7.0 = 9.0s and starts its 2.0s pause -> ready at 11.0s.
        // At 9.5s Title MUST wait in SyncBarrier instead of restarting ahead of Artist!
        group.step(9.0, false);
        group.step(9.5, false);
        assert_eq!(group.slot_state(0).0, 0.0, "title must hold at SyncBarrier");
        assert_eq!(group.slot_state(1).0, 0.0, "artist must still be resting");

        // At 11.05s both finish pausing and launch in lockstep on the exact same frame!
        group.step(11.05, false);
        assert!(group.is_scrolling());
        assert_eq!(group.slot_state(0).0, 0.0);
        assert_eq!(group.slot_state(1).0, 0.0);
        group.step(11.55, false);
        assert!((group.slot_state(0).0 - 30.0).abs() < 1e-2);
        assert!((group.slot_state(1).0 - 30.0).abs() < 1e-2);

        // `reduce_motion` snaps both cleanly to rest.
        group.step(12.0, true);
        assert!(!group.is_scrolling());
        assert_eq!(group.slot_state(0).0, 0.0);
        assert_eq!(group.slot_state(1).0, 0.0);
    }

    #[test]
    fn blossom_progress_visual_matches_idle_and_hover_alphas() {
        let idle = eval_blossom_progress_visual(7.5, 1.0, 1.0);
        assert!((idle.height - 7.5).abs() < 1e-4);
        assert!((idle.track_alpha - (50.0 / 255.0)).abs() < 1e-4);
        assert!((idle.fill_alpha - (100.0 / 255.0)).abs() < 1e-4);

        let hov = eval_blossom_progress_visual(7.5, 2.0, 1.0);
        assert!((hov.height - 15.0).abs() < 1e-4);
        assert!((hov.track_alpha - (100.0 / 255.0)).abs() < 1e-4);
        assert!((hov.fill_alpha - 1.0).abs() < 1e-4);

        let half = eval_blossom_progress_visual(6.0, 1.5, 0.5);
        assert!((half.height - 9.0).abs() < 1e-4);
        assert!((half.track_alpha - (75.0 / 255.0) * 0.5).abs() < 1e-4);
        assert!((half.fill_alpha - (177.5 / 255.0) * 0.5).abs() < 1e-4);
    }
}
