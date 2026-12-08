//! Authentic Windows XP Windows Media Player 9/10 pixel-buffer visualizers.
//!
//! Renders top-down premultiplied BGRA buffers (`[B, G, R, 255]`) ready for
//! `D2DRenderer::draw_bgra_surface`, using only `std`:
//! - [`WmpBarsWavesEngine`]: WMP 9/10 "Bars and Waves" (Ocean Mist, Fire Storm,
//!   Bars WMP10, Bars WMP9, Scope WMP10).
//! - [`WmpAlchemyEngine`]: WMP 9/10 "Alchemy" feedback warp + blur + beam synth
//!   (Random, SwirlSilk, Kaleidoscope, CombRibbon).

use std::f32::consts::{FRAC_PI_2, PI, TAU};

/// Fixed WMP TimedLevel simulation cadence (30 Hz) so bar falloff, 16-frame
/// trails, warp speed, and beam rotation match across 60/120/144 Hz monitors.
const WMP_TICK_DT: f32 = 1.0 / 30.0;

/// Maximum dt accepted per `step()` call to avoid burst stalls after sleep.
const MAX_STEP_DT: f32 = 0.25;

/// Default WMP Bars and Waves internal pixel surface size.
const DEFAULT_BARS_W: u32 = 480;
const DEFAULT_BARS_H: u32 = 300;
const MIN_BARS_W: u32 = 160;
const MAX_BARS_W: u32 = 640;
const MIN_BARS_H: u32 = 120;
const MAX_BARS_H: u32 = 400;

/// Fixed WMP Alchemy internal pixel surface size (110,592 pixels).
const ALCHEMY_W: u32 = 384;
const ALCHEMY_H: u32 = 288;
const ALCHEMY_PIXELS: usize = (ALCHEMY_W as usize) * (ALCHEMY_H as usize);

const BG_BLACK: u32 = 0x0000_0000;
const RB_MASK: u32 = 0x00FF_00FF;
const G_MASK: u32 = 0x0000_FF00;

// -----------------------------------------------------------------------------
// Shared deterministic PRNG and pixel helpers
// -----------------------------------------------------------------------------

/// Lightweight deterministic SplitMix64/xorshift PRNG with zero external deps.
#[derive(Clone, Copy, Debug)]
struct WmpRng {
    state: u64,
}

impl WmpRng {
    const fn new(seed: u64) -> Self {
        Self {
            state: if seed == 0 { 0x9E37_79B9_7F4A_7C15 } else { seed },
        }
    }

    #[inline]
    fn next_u32(&mut self) -> u32 {
        let mut x = self.state;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.state = x;
        (x >> 16) as u32
    }

    /// Uniform integer in `[lo, hi]` (inclusive).
    #[inline]
    fn range_i32(&mut self, lo: i32, hi: i32) -> i32 {
        if hi <= lo {
            return lo;
        }
        let span = (hi as i64 - lo as i64 + 1) as u32;
        lo + (self.next_u32() % span) as i32
    }

    /// Uniform `f32` in `[0.0, 1.0)`.
    #[inline]
    fn next_f32(&mut self) -> f32 {
        (self.next_u32() >> 8) as f32 * (1.0 / 16_777_216.0)
    }

    /// Uniform `f32` in `[lo, hi]`.
    #[inline]
    fn range_f32(&mut self, lo: f32, hi: f32) -> f32 {
        lo + self.next_f32() * (hi - lo)
    }

    #[inline]
    fn chance(&mut self, num: u32, den: u32) -> bool {
        den > 0 && (self.next_u32() % den) < num
    }

    /// Generates a bright, saturated RGB color (0x00RRGGBB) avoiding dark mud.
    fn vivid_rgb(&mut self) -> u32 {
        let h = self.next_f32() * 6.0;
        let s = self.range_f32(0.80, 1.0);
        let v = self.range_f32(0.88, 1.0);
        hsv_to_rgb(h, s, v)
    }
}

#[inline]
fn hsv_to_rgb(h6: f32, s: f32, v: f32) -> u32 {
    let sector = (h6.floor() as i32).rem_euclid(6);
    let f = h6 - h6.floor();
    let p = v * (1.0 - s);
    let q = v * (1.0 - f * s);
    let t = v * (1.0 - (1.0 - f) * s);
    let (r, g, b) = match sector {
        0 => (v, t, p),
        1 => (q, v, p),
        2 => (p, v, t),
        3 => (p, q, v),
        4 => (t, p, v),
        _ => (v, p, q),
    };
    let rb = (r.clamp(0.0, 1.0) * 255.0 + 0.5) as u32;
    let gb = (g.clamp(0.0, 1.0) * 255.0 + 0.5) as u32;
    let bb = (b.clamp(0.0, 1.0) * 255.0 + 0.5) as u32;
    (rb << 16) | (gb << 8) | bb
}

#[inline]
fn sanitize_dt(dt: f32) -> f32 {
    if dt.is_finite() && dt > 0.0 {
        dt.min(MAX_STEP_DT)
    } else {
        0.0
    }
}

#[inline]
fn sanitize_unit(v: f32) -> f32 {
    if v.is_finite() {
        v.clamp(0.0, 1.0)
    } else {
        0.0
    }
}

#[inline]
fn sanitize_wave(v: f32) -> f32 {
    if v.is_finite() {
        v.clamp(-1.0, 1.0)
    } else {
        0.0
    }
}

/// WMP `StepToward`: moves each 8-bit RGB channel toward `target` by `rate`
/// without overshoot.
#[inline]
fn step_toward_rgb(color: u32, target: u32, rate: u32) -> u32 {
    let step_ch = |shift: u32| -> u32 {
        let v = (color >> shift) & 0xFF;
        let t = (target >> shift) & 0xFF;
        let next = if v < t {
            (v + rate).min(t)
        } else {
            v.saturating_sub(rate).max(t)
        };
        next << shift
    };
    step_ch(16) | step_ch(8) | step_ch(0)
}

/// Per-channel linear interpolation: `t = 0.0` returns `c0`, `t = 1.0` returns `c1`.
#[inline]
fn lerp_rgb(c0: u32, c1: u32, t: f32) -> u32 {
    let t = t.clamp(0.0, 1.0);
    let r0 = ((c0 >> 16) & 0xFF) as f32;
    let g0 = ((c0 >> 8) & 0xFF) as f32;
    let b0 = (c0 & 0xFF) as f32;
    let r1 = ((c1 >> 16) & 0xFF) as f32;
    let g1 = ((c1 >> 8) & 0xFF) as f32;
    let b1 = (c1 & 0xFF) as f32;
    let r = (r0 + (r1 - r0) * t + 0.5) as u32;
    let g = (g0 + (g1 - g0) * t + 0.5) as u32;
    let b = (b0 + (b1 - b0) * t + 0.5) as u32;
    (r.min(255) << 16) | (g.min(255) << 8) | b.min(255)
}

#[inline]
fn max_blend_rgb(dst: u32, src: u32) -> u32 {
    let r = ((dst >> 16) & 0xFF).max((src >> 16) & 0xFF);
    let g = ((dst >> 8) & 0xFF).max((src >> 8) & 0xFF);
    let b = (dst & 0xFF).max(src & 0xFF);
    (r << 16) | (g << 8) | b
}

#[inline]
fn fade_rgb_sub(color: u32, sub: u32) -> u32 {
    let r = ((color >> 16) & 0xFF).saturating_sub(sub);
    let g = ((color >> 8) & 0xFF).saturating_sub(sub);
    let b = (color & 0xFF).saturating_sub(sub);
    (r << 16) | (g << 8) | b
}

/// Packs `0x00RRGGBB` pixels into top-down premultiplied BGRA bytes (`[B, G, R, 255]`).
fn pack_rgb_to_bgra(rgb: &[u32], bgra_out: &mut [u8]) {
    for (&px, chunk) in rgb.iter().zip(bgra_out.chunks_exact_mut(4)) {
        chunk[0] = (px & 0xFF) as u8;
        chunk[1] = ((px >> 8) & 0xFF) as u8;
        chunk[2] = ((px >> 16) & 0xFF) as u8;
        chunk[3] = 255;
    }
}

/// Fills a premultiplied BGRA buffer with opaque pitch-black `[0, 0, 0, 255]`.
fn clear_bgra_black(bgra_out: &mut [u8]) {
    for chunk in bgra_out.chunks_exact_mut(4) {
        chunk[0] = 0;
        chunk[1] = 0;
        chunk[2] = 0;
        chunk[3] = 255;
    }
}

/// Samples a slice of `f32` audio values at normalized position `u` in `[0.0, 1.0]`.
#[inline]
fn sample_wave_interp(wave: &[f32], u: f32) -> f32 {
    let len = wave.len();
    if len == 0 {
        return 0.0;
    }
    if len == 1 {
        return sanitize_wave(wave[0]);
    }
    let pos = u.clamp(0.0, 1.0) * (len - 1) as f32;
    let i0 = (pos as usize).min(len - 1);
    let i1 = (i0 + 1).min(len - 1);
    let frac = pos - i0 as f32;
    let a = sanitize_wave(wave[i0]);
    let b = sanitize_wave(wave[i1]);
    a + (b - a) * frac
}

/// Samples a 64-band spectrum at normalized position `u` in `[0.0, 1.0]` with
/// smooth Catmull-Rom / cubic interpolation clamped to `[0.0, 1.0]`.
#[inline]
fn sample_spec64_smooth(spec: &[f32; 64], u: f32) -> f32 {
    let pos = u.clamp(0.0, 1.0) * 63.0;
    let i1 = (pos as usize).min(63);
    let i0 = i1.saturating_sub(1);
    let i2 = (i1 + 1).min(63);
    let i3 = (i1 + 2).min(63);
    let t = pos - i1 as f32;

    let y0 = sanitize_unit(spec[i0]);
    let y1 = sanitize_unit(spec[i1]);
    let y2 = sanitize_unit(spec[i2]);
    let y3 = sanitize_unit(spec[i3]);

    let t2 = t * t;
    let t3 = t2 * t;
    let v = 0.5
        * ((2.0 * y1)
            + (-y0 + y2) * t
            + (2.0 * y0 - 5.0 * y1 + 4.0 * y2 - y3) * t2
            + (-y0 + 3.0 * y1 - 3.0 * y2 + y3) * t3);
    v.clamp(0.0, 1.0)
}

// =============================================================================
// 1. Authentic WMP 9/10 "Bars and Waves"
// =============================================================================

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WmpBarsPreset {
    /// WMP XP Ocean Mist: #0000FF bars + #FFFFFF peaks, 1px dense columns,
    /// fadeMode=4 fadeRate=20 16-frame stationary mist trail.
    OceanMist,
    /// WMP XP Fire Storm: #FFA500 bars + #FF0000 peaks, 1px dense columns,
    /// fadeMode=1 fadeRate=15 upward-shifting 16-frame flame trail.
    FireStorm,
    /// WMP 10 Bars: #A4EB0C chartreuse bars (width 5, gap 1) + #366AB3 peak caps
    /// with peakHangTime=4 and gravity drop.
    BarsWmp10,
    /// WMP 9 Bars: #89E116 vivid green bars + #6071BF blue-violet peak caps.
    BarsWmp9,
    /// WMP 10 Scope: #A4EB0C glowing crisp oscilloscope polyline on black.
    ScopeWmp10,
}

impl WmpBarsPreset {
    pub const ALL: [Self; 5] = [
        Self::OceanMist,
        Self::FireStorm,
        Self::BarsWmp10,
        Self::BarsWmp9,
        Self::ScopeWmp10,
    ];

    pub fn next(self) -> Self {
        match self {
            Self::OceanMist => Self::FireStorm,
            Self::FireStorm => Self::BarsWmp10,
            Self::BarsWmp10 => Self::BarsWmp9,
            Self::BarsWmp9 => Self::ScopeWmp10,
            Self::ScopeWmp10 => Self::OceanMist,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::OceanMist => "海洋薄雾",
            Self::FireStorm => "火焰风暴",
            Self::BarsWmp10 => "经典绿条 (WMP10)",
            Self::BarsWmp9 => "经典绿条 (WMP9)",
            Self::ScopeWmp10 => "复古示波",
        }
    }

    const fn spec(self) -> BarsPresetSpec {
        match self {
            Self::OceanMist => BarsPresetSpec {
                mode: BarsDisplayMode::DenseTrail,
                level_color: 0x0000_00FF,
                peak_color: 0x00FF_FFFF,
                fade_rate: 20,
                trail_shift: 0,
                level_fallback_speed: 4.0,
                peak_hang_time: 2,
                peak_fallback_speed: 1.0,
                peak_fallback_accel: 0.2,
            },
            Self::FireStorm => BarsPresetSpec {
                mode: BarsDisplayMode::DenseTrail,
                level_color: 0x00FF_A500,
                peak_color: 0x00FF_0000,
                fade_rate: 15,
                trail_shift: 1,
                level_fallback_speed: 4.0,
                peak_hang_time: 2,
                peak_fallback_speed: 1.0,
                peak_fallback_accel: 0.2,
            },
            Self::BarsWmp10 => BarsPresetSpec {
                mode: BarsDisplayMode::DiscreteBars,
                level_color: 0x00A4_EB0C,
                peak_color: 0x0036_6AB3,
                fade_rate: 0,
                trail_shift: 0,
                level_fallback_speed: 4.0,
                peak_hang_time: 4,
                peak_fallback_speed: 1.0,
                peak_fallback_accel: 0.2,
            },
            Self::BarsWmp9 => BarsPresetSpec {
                mode: BarsDisplayMode::DiscreteBars,
                level_color: 0x0089_E116,
                peak_color: 0x0060_71BF,
                fade_rate: 0,
                trail_shift: 0,
                level_fallback_speed: 4.0,
                peak_hang_time: 4,
                peak_fallback_speed: 1.0,
                peak_fallback_accel: 0.2,
            },
            Self::ScopeWmp10 => BarsPresetSpec {
                mode: BarsDisplayMode::Scope,
                level_color: 0x00A4_EB0C,
                peak_color: 0x0036_6AB3,
                fade_rate: 72,
                trail_shift: 0,
                level_fallback_speed: 4.0,
                peak_hang_time: 4,
                peak_fallback_speed: 1.0,
                peak_fallback_accel: 0.2,
            },
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BarsDisplayMode {
    DenseTrail,
    DiscreteBars,
    Scope,
}

#[derive(Clone, Copy, Debug)]
struct BarsPresetSpec {
    mode: BarsDisplayMode,
    level_color: u32,
    peak_color: u32,
    fade_rate: u32,
    /// Height shift applied to older trail entries per 30 Hz tick (`+1` rises upward).
    trail_shift: i32,
    level_fallback_speed: f32,
    peak_hang_time: i32,
    peak_fallback_speed: f32,
    peak_fallback_accel: f32,
}

pub struct WmpBarsWavesEngine {
    preset: WmpBarsPreset,
    width: u32,
    height: u32,
    pixels_rgb: Vec<u32>,
    bgra_out: Vec<u8>,

    // Per-column WMP Bars state machine (up to MAX_BARS_W = 640 columns)
    level_val: [i32; MAX_BARS_W as usize],
    level_speed: [f32; MAX_BARS_W as usize],
    peak_val: [i32; MAX_BARS_W as usize],
    peak_speed: [f32; MAX_BARS_W as usize],
    peak_hang: [i32; MAX_BARS_W as usize],

    // 16-frame ring history: (columns * 2) rows x 16 slots, -1 = empty
    history: Vec<i32>,
    trail_head: usize,
    trail_rows: usize,
    level_trail: [u32; 16],
    peak_trail: [u32; 16],

    accum_dt: f32,
    rng: WmpRng,
}

impl WmpBarsWavesEngine {
    pub fn new(preset: WmpBarsPreset) -> Self {
        let width = DEFAULT_BARS_W;
        let height = DEFAULT_BARS_H;
        let px_count = (width as usize) * (height as usize);
        let mut bgra_out = vec![0u8; px_count * 4];
        clear_bgra_black(&mut bgra_out);

        let mut engine = Self {
            preset,
            width,
            height,
            pixels_rgb: vec![BG_BLACK; px_count],
            bgra_out,
            level_val: [0; MAX_BARS_W as usize],
            level_speed: [0.0; MAX_BARS_W as usize],
            peak_val: [0; MAX_BARS_W as usize],
            peak_speed: [0.0; MAX_BARS_W as usize],
            peak_hang: [0; MAX_BARS_W as usize],
            history: vec![-1; (width as usize) * 2 * 16],
            trail_head: 0,
            trail_rows: 0,
            level_trail: [BG_BLACK; 16],
            peak_trail: [BG_BLACK; 16],
            accum_dt: WMP_TICK_DT * 0.55,
            rng: WmpRng::new(0x574D_5042_4152_5331),
        };
        engine.rebuild_trail_palette();
        engine
    }

    pub fn preset(&self) -> WmpBarsPreset {
        self.preset
    }

    pub fn set_preset(&mut self, preset: WmpBarsPreset) {
        if self.preset == preset {
            return;
        }
        self.preset = preset;
        self.reset();
    }

    pub fn cycle_preset(&mut self) -> WmpBarsPreset {
        let next = self.preset.next();
        self.set_preset(next);
        next
    }

    pub fn ensure_size(&mut self, width: u32, height: u32) {
        let w = width.clamp(MIN_BARS_W, MAX_BARS_W);
        let h = height.clamp(MIN_BARS_H, MAX_BARS_H);
        if self.width == w && self.height == h {
            return;
        }
        self.width = w;
        self.height = h;
        let px_count = (w as usize) * (h as usize);
        self.pixels_rgb.resize(px_count, BG_BLACK);
        self.bgra_out.resize(px_count * 4, 0);
        self.history.resize((w as usize) * 2 * 16, -1);
        self.reset();
    }

    pub fn reset(&mut self) {
        self.pixels_rgb.fill(BG_BLACK);
        clear_bgra_black(&mut self.bgra_out);
        self.level_val.fill(0);
        self.level_speed.fill(0.0);
        self.peak_val.fill(0);
        self.peak_speed.fill(0.0);
        self.peak_hang.fill(0);
        self.history.fill(-1);
        self.trail_head = 0;
        self.trail_rows = 0;
        self.accum_dt = WMP_TICK_DT * 0.55;
        self.rebuild_trail_palette();
    }

    pub fn step(
        &mut self,
        dt: f32,
        active: bool,
        spec_l_64: &[f32; 64],
        spec_r_64: &[f32; 64],
        wave_l: &[f32],
    ) {
        let dt = sanitize_dt(dt);
        if dt <= 0.0 {
            return;
        }
        self.accum_dt += dt;
        let mut ticked = false;
        while self.accum_dt >= WMP_TICK_DT {
            self.accum_dt -= WMP_TICK_DT;
            self.tick_once(active, spec_l_64, spec_r_64, wave_l);
            ticked = true;
        }
        if ticked {
            pack_rgb_to_bgra(&self.pixels_rgb, &mut self.bgra_out);
        }
    }

    pub fn surface_bgra(&self) -> (u32, u32, &[u8]) {
        (self.width, self.height, &self.bgra_out)
    }

    fn rebuild_trail_palette(&mut self) {
        let spec = self.preset.spec();
        let mut lc = spec.level_color;
        let mut pc = spec.peak_color;
        for k in 0..16 {
            self.level_trail[k] = lc;
            self.peak_trail[k] = pc;
            if spec.fade_rate > 0 {
                lc = step_toward_rgb(lc, BG_BLACK, spec.fade_rate);
                pc = step_toward_rgb(pc, BG_BLACK, spec.fade_rate);
            }
        }
    }

    fn tick_once(
        &mut self,
        active: bool,
        spec_l_64: &[f32; 64],
        spec_r_64: &[f32; 64],
        wave_l: &[f32],
    ) {
        let spec = self.preset.spec();
        match spec.mode {
            BarsDisplayMode::DenseTrail => {
                self.step_dense_trail(spec, active, spec_l_64, spec_r_64);
            }
            BarsDisplayMode::DiscreteBars => {
                self.step_discrete_bars(spec, active, spec_l_64, spec_r_64);
            }
            BarsDisplayMode::Scope => {
                self.step_scope(spec, active, wave_l);
            }
        }
    }

    #[inline]
    fn level_fall(&mut self, new_value: i32, i: usize, spec: BarsPresetSpec) -> i32 {
        let cur = self.level_val[i];
        if new_value > cur {
            self.level_val[i] = new_value;
            self.level_speed[i] = spec.level_fallback_speed;
            return new_value;
        }
        let s = self.level_speed[i];
        self.level_val[i] = (cur - (s as i32)).max(0);
        cur.max(0)
    }

    #[inline]
    fn peak_update(&mut self, level: i32, i: usize, spec: BarsPresetSpec) -> i32 {
        let cur = self.peak_val[i];
        if cur < level {
            self.peak_val[i] = level;
            if level >= 1 {
                self.peak_speed[i] = spec.peak_fallback_speed;
                self.peak_hang[i] = 0;
            } else {
                self.peak_speed[i] = 0.0;
            }
            return level;
        }
        if self.peak_hang[i] > spec.peak_hang_time {
            let s = self.peak_speed[i];
            self.peak_val[i] = (cur - (s as i32)).max(0);
            self.peak_speed[i] = (s + spec.peak_fallback_accel).min(64.0);
            return cur.max(0);
        }
        self.peak_hang[i] += 1;
        cur.max(0)
    }

    fn step_dense_trail(
        &mut self,
        spec: BarsPresetSpec,
        active: bool,
        spec_l_64: &[f32; 64],
        spec_r_64: &[f32; 64],
    ) {
        let w = self.width as usize;
        let h = self.height as i32;

        // Advance 16-frame ring buffer backward (exact WMP FadeStep cadence).
        if spec.trail_shift != 0 {
            let active_entries = (self.trail_rows * 16).min(self.history.len());
            for v in &mut self.history[..active_entries] {
                if *v > 0 && *v < h {
                    let shifted = *v + spec.trail_shift;
                    *v = if shifted > 0 && shifted < h {
                        shifted
                    } else {
                        -1
                    };
                }
            }
        }
        self.trail_head = self.trail_head.wrapping_sub(1) & 0xF;
        self.pixels_rgb.fill(BG_BLACK);
        self.trail_rows = w * 2;

        let jitter_amp = ((6.0 * h as f32) / 300.0).round().max(1.0) as i32;
        let denom = w.saturating_sub(1).max(1) as f32;
        let h_scale = (h - 2).max(1) as f32 * 0.92;

        for x in 0..w {
            let (raw_l, raw_r) = if active {
                let u = x as f32 / denom;
                let sl = sample_spec64_smooth(spec_l_64, u);
                let sr = sample_spec64_smooth(spec_r_64, u);
                let mut h0 = (sl * h_scale) as i32;
                let mut h1 = (sr * h_scale) as i32;
                if h0 > 0 {
                    h0 = (h0 + self.rng.range_i32(-jitter_amp, jitter_amp)).max(0);
                }
                if h1 > 0 {
                    h1 = (h1 + self.rng.range_i32(-jitter_amp, jitter_amp)).max(0);
                }
                (h0, h1)
            } else {
                (0, 0)
            };

            // WMP louder-channel-wins rule
            let target_h = raw_l.max(raw_r).min(h - 2);
            let lv = self.level_fall(target_h, x, spec);
            let pk = self.peak_update(lv, x, spec);

            let drawn_top = self.draw_level_column_trail(2 * x, x, lv);
            self.draw_peak_column_trail(2 * x + 1, x, pk, drawn_top);
        }
    }

    fn draw_level_column_trail(&mut self, row: usize, x: usize, level: i32) -> i32 {
        let w = self.width as usize;
        let h = self.height as i32;
        let base = row * 16;
        let top = if level > 0 {
            level.min(h - 2)
        } else {
            -1
        };
        self.history[base + self.trail_head] = top;

        let mut drawn_to = 0i32;
        let mut pos = self.trail_head;
        for k in 0..16 {
            let color = self.level_trail[k];
            if color == BG_BLACK {
                break;
            }
            let v = self.history[base + pos];
            if v > 0 && v >= drawn_to {
                let y1 = (h - v).clamp(0, h - 1) as usize;
                let y2 = (h - drawn_to.max(1)).clamp(0, h - 1) as usize;
                if y1 <= y2 {
                    for y in y1..=y2 {
                        self.pixels_rgb[y * w + x] = color;
                    }
                }
                drawn_to = v + 1;
            }
            pos = (pos + 1) & 0xF;
            if pos == self.trail_head {
                break;
            }
        }
        (drawn_to - 1).max(0)
    }

    fn draw_peak_column_trail(&mut self, row: usize, x: usize, peak: i32, drawn: i32) {
        let w = self.width as usize;
        let h = self.height as i32;
        let floor = drawn.max(1);
        let v = if peak > 0 && peak < h { peak } else { -1 };
        let base = row * 16;
        self.history[base + self.trail_head] = v;

        for k in (0..16).rev() {
            let pos = (self.trail_head + k) & 0xF;
            let hv = self.history[base + pos];
            if hv >= h {
                self.history[base + pos] = -1;
                continue;
            }
            let color = self.peak_trail[k];
            if color != BG_BLACK && hv >= floor {
                let y = (h - hv).clamp(0, h - 1) as usize;
                self.pixels_rgb[y * w + x] = color;
            }
        }
    }

    fn step_discrete_bars(
        &mut self,
        spec: BarsPresetSpec,
        active: bool,
        spec_l_64: &[f32; 64],
        spec_r_64: &[f32; 64],
    ) {
        self.pixels_rgb.fill(BG_BLACK);
        let w = self.width as i32;
        let h = self.height as i32;
        let bar_w = 5i32;
        let spacing = 1i32;
        let pitch = bar_w + spacing;
        let max_fit = ((w + spacing) / pitch).clamp(1, 64) as usize;
        let n_bars = max_fit.min(64);
        let total_w = (n_bars as i32) * pitch - spacing;
        let xoff = ((w - total_w) / 2).max(0);
        let h_scale = (h - 6).max(1) as f32 * 0.94;
        let denom = n_bars.saturating_sub(1).max(1) as f32;

        for i in 0..n_bars {
            let target_h = if active {
                let u = i as f32 / denom;
                let sl = sample_spec64_smooth(spec_l_64, u);
                let sr = sample_spec64_smooth(spec_r_64, u);
                let val = sl.max(sr);
                (val * h_scale).round() as i32
            } else {
                0
            };

            let lv = self.level_fall(target_h.min(h - 4), i, spec);
            let pk = self.peak_update(lv, i, spec);

            let x1 = xoff + (i as i32) * pitch;
            let x2 = (x1 + bar_w - 1).min(w - 1);

            let bar_top = lv.clamp(0, h - 3);
            if bar_top > 0 {
                let y1 = (h - bar_top).clamp(0, h - 1);
                self.fill_rect(x1, y1, x2, h - 1, spec.level_color);
            }

            if pk > 0 {
                // Crisp 2px peak cap strictly above the bar top.
                let cap_h = pk.max(bar_top).clamp(1, h - 2);
                let y_bot = (h - cap_h - 1).clamp(1, h - 1);
                let y_top = (y_bot - 1).max(0);
                self.fill_rect(x1, y_top, x2, y_bot, spec.peak_color);
            }
        }
    }

    fn step_scope(&mut self, spec: BarsPresetSpec, active: bool, wave_l: &[f32]) {
        // Subtle CRT phosphor fade toward black on every 30 Hz step.
        for px in &mut self.pixels_rgb {
            if *px != BG_BLACK {
                *px = step_toward_rgb(*px, BG_BLACK, spec.fade_rate);
            }
        }

        if !active {
            return;
        }

        let w = self.width as usize;
        let h = self.height as usize;
        let yc_i = (h / 2) as i32;

        // Subtle faint horizontal center baseline during active playback.
        let baseline_col = 0x0012_2604;
        let row_off = (yc_i as usize) * w;
        for x in 0..w {
            self.pixels_rgb[row_off + x] = max_blend_rgb(self.pixels_rgb[row_off + x], baseline_col);
        }

        let yc = (h as f32) * 0.5;
        let amp = (h as f32) * 0.42;
        let glow_col = 0x003B_5C05;
        let core_col = spec.level_color;
        let denom = w.saturating_sub(1).max(1) as f32;

        let mut y_prev = (yc - sample_wave_interp(wave_l, 0.0) * amp)
            .round()
            .clamp(1.0, (h - 2) as f32) as i32;

        for x in 1..w {
            let u = x as f32 / denom;
            let s = sample_wave_interp(wave_l, u);
            let y = (yc - s * amp).round().clamp(1.0, (h - 2) as f32) as i32;
            self.draw_scope_segment((x - 1) as i32, y_prev, x as i32, y, core_col, glow_col);
            y_prev = y;
        }
    }

    fn draw_scope_segment(
        &mut self,
        x0: i32,
        y0: i32,
        x1: i32,
        y1: i32,
        core_col: u32,
        glow_col: u32,
    ) {
        let w = self.width as i32;
        let h = self.height as i32;
        let dx = (x1 - x0).abs();
        let dy = (y1 - y0).abs();
        let sx = if x0 < x1 { 1 } else { -1 };
        let sy = if y0 < y1 { 1 } else { -1 };
        let mut err = dx - dy;
        let mut x = x0;
        let mut y = y0;

        loop {
            if x >= 0 && x < w && y >= 0 && y < h {
                let idx = (y as usize) * (w as usize) + (x as usize);
                self.pixels_rgb[idx] = core_col;
                if y > 0 {
                    let up = idx - (w as usize);
                    self.pixels_rgb[up] = max_blend_rgb(self.pixels_rgb[up], glow_col);
                }
                if y + 1 < h {
                    let dn = idx + (w as usize);
                    self.pixels_rgb[dn] = max_blend_rgb(self.pixels_rgb[dn], glow_col);
                }
            }
            if x == x1 && y == y1 {
                break;
            }
            let e2 = err * 2;
            if e2 > -dy {
                err -= dy;
                x += sx;
            }
            if e2 < dx {
                err += dx;
                y += sy;
            }
        }
    }

    #[inline]
    fn fill_rect(&mut self, mut x1: i32, mut y1: i32, mut x2: i32, mut y2: i32, color: u32) {
        let w = self.width as i32;
        let h = self.height as i32;
        if x1 > x2 {
            std::mem::swap(&mut x1, &mut x2);
        }
        if y1 > y2 {
            std::mem::swap(&mut y1, &mut y2);
        }
        x1 = x1.clamp(0, w - 1);
        x2 = x2.clamp(0, w - 1);
        y1 = y1.clamp(0, h - 1);
        y2 = y2.clamp(0, h - 1);
        let wu = w as usize;
        for y in y1..=y2 {
            let row = (y as usize) * wu;
            self.pixels_rgb[row + (x1 as usize)..=row + (x2 as usize)].fill(color);
        }
    }
}

// =============================================================================
// 2. Authentic WMP 9/10 "Alchemy"
// =============================================================================

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WmpAlchemyPreset {
    /// Auto-cycles warp kernels + beams smoothly every ~10-14 seconds like WMP Alchemy "Random".
    Random,
    /// StretchShift spiral tunnel + WonderWave & AtomBalls silky trails.
    SwirlSilk,
    /// ShiftOScope 4-way mirror/polar reflection + SuperStar & WonderWave.
    Kaleidoscope,
    /// CombShear alternating shear ribbons + WonderWave & AtomBalls.
    CombRibbon,
}

impl WmpAlchemyPreset {
    pub const ALL: [Self; 4] = [
        Self::Random,
        Self::SwirlSilk,
        Self::Kaleidoscope,
        Self::CombRibbon,
    ];

    pub fn next(self) -> Self {
        match self {
            Self::Random => Self::SwirlSilk,
            Self::SwirlSilk => Self::Kaleidoscope,
            Self::Kaleidoscope => Self::CombRibbon,
            Self::CombRibbon => Self::Random,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Random => "随机炼金",
            Self::SwirlSilk => "漩涡流丝",
            Self::Kaleidoscope => "万花镜影",
            Self::CombRibbon => "织带星芒",
        }
    }

    const fn seed(self) -> u64 {
        match self {
            Self::Random => 0x414C_4348_5241_4E44,
            Self::SwirlSilk => 0x414C_4348_5357_4952,
            Self::Kaleidoscope => 0x414C_4348_4B41_4C45,
            Self::CombRibbon => 0x414C_4348_434F_4D42,
        }
    }
}

// ---- WMP ColorFader (quarter-sine ease between vivid saturated colors) ----

#[derive(Clone, Copy, Debug)]
struct ColorFader {
    max_period: u32,
    tick: u32,
    period: u32,
    segments: u32,
    ramping: bool,
    from: u32,
    to: u32,
    cur: u32,
}

impl ColorFader {
    fn new(rng: &mut WmpRng) -> Self {
        let from = rng.vivid_rgb();
        let to = rng.vivid_rgb();
        let period = rng.range_i32(30, 90) as u32;
        Self {
            max_period: 95,
            tick: 0,
            period,
            segments: 1,
            ramping: false,
            from,
            to,
            cur: from,
        }
    }

    fn reset(&mut self, from: u32, to: u32, period: u32, segments: u32, rng: &mut WmpRng) {
        self.tick = 0;
        let seg = segments.max(1);
        let p = if period < 1 {
            (rng.next_u32() % self.max_period.max(1)) + 1
        } else {
            period
        };
        self.segments = seg;
        self.ramping = seg > 1;
        self.period = (p / seg).max(1);
        self.from = from;
        self.to = to;
        self.cur = from;
    }

    fn set_total_steps(&mut self, total_steps: u32) {
        self.period = (total_steps / self.segments.max(1)).max(1);
    }

    fn step(&mut self, rng: &mut WmpRng) {
        self.tick += 1;
        if self.tick <= self.period {
            let phase = (self.tick as f32 / self.period as f32) * FRAC_PI_2;
            self.cur = lerp_rgb(self.from, self.to, phase.sin());
        } else if self.ramping {
            let total = self.segments.saturating_mul(self.period).max(1);
            self.reset(self.to, self.from, total, self.segments, rng);
        } else {
            let next_period = (rng.next_u32() % self.max_period.max(1)) + 20;
            let next_col = rng.vivid_rgb();
            self.reset(self.cur, next_col, next_period, 1, rng);
        }
    }
}

// ---- WMP Shift Warp Kernels (exact destination -> source coordinate maps) ----

#[derive(Clone, Copy, Debug)]
struct StretchParams {
    cx: i32,
    cy: i32,
    amp: f64,
    max_radius: f64,
    rotation: f64,
    sin_shake: bool,
    sin_loops: i32,
}

impl StretchParams {
    fn randomize(w: i32, h: i32, rng: &mut WmpRng) -> Self {
        let sin_shake = rng.chance(1, 2);
        let sin_loops = rng.range_i32(2, 9);
        let rotation = if sin_shake {
            let mag = rng.range_f32(0.06, 0.20) as f64;
            if rng.chance(1, 2) { mag } else { -mag }
        } else {
            let mag = rng.range_f32(0.03, 0.095) as f64;
            if rng.chance(1, 2) { mag } else { -mag }
        };
        let move_pct = rng.range_f32(0.06, 0.22) as f64;
        let flow_point = rng.chance(1, 2);
        let pct_x = rng.range_f32(0.25, 0.75) as f64;
        let pct_y = rng.range_f32(0.25, 0.75) as f64;
        let pole_x = (w as f64 * pct_x) as i32;
        let pole_y = (h as f64 * pct_y) as i32;
        let cx = if flow_point { pole_x } else { w / 2 };
        let cy = if flow_point { pole_y } else { h / 2 };
        let amp = (h as f64 * move_pct).max(4.0);
        let max_radius = max_corner_dist(w, h, cx, cy).max(1.0);
        Self {
            cx,
            cy,
            amp,
            max_radius,
            rotation,
            sin_shake,
            sin_loops,
        }
    }

    #[inline]
    fn map(&self, x: i32, y: i32) -> (i32, i32) {
        let dx = (x - self.cx) as f64;
        let dy = (y - self.cy) as f64;
        let r = (dx * dx + dy * dy).sqrt();
        if r < 1e-6 {
            return (x, y);
        }
        let a0 = dy.atan2(dx);
        let t = r / self.max_radius;
        let r_src = r - self.amp * t * t * t;
        let w_rot = if self.sin_shake {
            (self.sin_loops as f64 * t * std::f64::consts::PI).sin()
        } else {
            t
        };
        let a_src = a0 + w_rot * self.rotation;
        let (s, c) = a_src.sin_cos();
        ((c * r_src) as i32 + self.cx, (s * r_src) as i32 + self.cy)
    }
}

#[derive(Clone, Copy, Debug)]
struct CombParams {
    width: i32,
    speed: i32,
    vertical: bool,
}

impl CombParams {
    fn randomize(rng: &mut WmpRng) -> Self {
        Self {
            width: rng.range_i32(8, 24),
            speed: rng.range_i32(1, 3),
            vertical: rng.chance(1, 3),
        }
    }

    #[inline]
    fn map(&self, x: i32, y: i32, w: i32) -> (i32, i32) {
        let b = self.width.max(1);
        let s = self.speed;
        let p = 2 * b;
        let rx = x.rem_euclid(p);
        let ry = y.rem_euclid(p);
        if self.vertical {
            (x, if rx <= b { y - s } else { y + s })
        } else if ry > b {
            if w - x >= b || rx <= ry - b {
                (x + s, y)
            } else {
                (x, y + s)
            }
        } else if x >= b || rx <= ry {
            (x - s, y)
        } else {
            (x, y + s)
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct LinearParams {
    x_shift: i32,
    y_shift: i32,
    falloff: bool,
    sx: f64,
    sy: f64,
    fall_dir: u8,
    sin_shake: u8,
    sin_loops: i32,
}

impl LinearParams {
    fn randomize(rng: &mut WmpRng) -> Self {
        let mut x_shift = 0;
        let mut y_shift = 0;
        while x_shift == 0 && y_shift == 0 {
            x_shift = rng.range_i32(-3, 3);
            y_shift = rng.range_i32(-3, 3);
        }
        let falloff = rng.chance(2, 3);
        let fall_pct_x = rng.range_f32(0.015, 0.085) as f64;
        let fall_pct_y = rng.range_f32(0.015, 0.085) as f64;
        Self {
            x_shift,
            y_shift,
            falloff,
            sx: 1.0 + fall_pct_x,
            sy: 1.0 + fall_pct_y,
            fall_dir: rng.range_i32(0, 7) as u8,
            sin_shake: rng.range_i32(0, 2) as u8,
            sin_loops: rng.range_i32(2, 12),
        }
    }

    #[inline]
    fn map(&self, mut x: i32, mut y: i32, w: i32, h: i32) -> (i32, i32) {
        if !self.falloff {
            x += self.x_shift;
            y += self.y_shift;
        } else {
            match self.fall_dir {
                0 => x = (self.sx * x as f64) as i32,
                1 => y = (self.sy * y as f64) as i32,
                2 => {
                    let d = (w - x - 1) as f64;
                    x -= (self.sx * d - d) as i32;
                }
                3 => {
                    let d = (h - y - 1) as f64;
                    y -= (self.sy * d - d) as i32;
                }
                4 => {
                    x = (self.sx * x as f64) as i32;
                    y = (self.sy * y as f64) as i32;
                }
                5 => {
                    let dx = (w - x - 1) as f64;
                    let dy = (h - y - 1) as f64;
                    x -= (self.sx * dx - dx) as i32;
                    y -= (self.sy * dy - dy) as i32;
                }
                6 => {
                    x = (self.sx * x as f64) as i32;
                    let dy = (h - y - 1) as f64;
                    y -= (self.sy * dy - dy) as i32;
                }
                _ => {
                    let dx = (w - x - 1) as f64;
                    x -= (self.sx * dx - dx) as i32;
                    y = (self.sy * y as f64) as i32;
                }
            }
        }
        if self.sin_shake == 1 {
            let phase = (y as f64 / h as f64) * self.sin_loops as f64 * std::f64::consts::PI;
            x += (phase.sin() * (3 * self.y_shift) as f64).round() as i32;
        } else if self.sin_shake == 2 {
            let phase = (x as f64 / w as f64) * self.sin_loops as f64 * std::f64::consts::PI;
            y += (phase.sin() * (3 * self.x_shift) as f64).round() as i32;
        }
        (x, y)
    }
}

#[derive(Clone, Copy, Debug)]
enum ScopeSubwarp {
    Stretch(StretchParams),
    Linear(LinearParams),
    Comb(CombParams),
    Spin(f64),
}

#[derive(Clone, Copy, Debug)]
struct ScopeParams {
    reflection_mode: u8,
    subwarp: ScopeSubwarp,
    half_half: f64,
    half_int: i32,
}

impl ScopeParams {
    fn randomize(w: i32, h: i32, rng: &mut WmpRng) -> Self {
        let reflection_mode = rng.range_i32(0, 2) as u8;
        let subwarp = match rng.range_i32(0, 3) {
            0 => ScopeSubwarp::Stretch(StretchParams::randomize(w, h, rng)),
            1 => ScopeSubwarp::Linear(LinearParams::randomize(rng)),
            2 => ScopeSubwarp::Comb(CombParams::randomize(rng)),
            _ => {
                let mag = rng.range_f32(0.04, 0.16) as f64;
                ScopeSubwarp::Spin(if rng.chance(1, 2) { mag } else { -mag })
            }
        };
        let half_diag = ((w * w + h * h) as f64).sqrt() * 0.5;
        let half_half = half_diag * 0.5;
        Self {
            reflection_mode,
            subwarp,
            half_half,
            half_int: half_half as i32,
        }
    }

    #[inline]
    fn apply_subwarp(&self, x: i32, y: i32, w: i32, h: i32) -> (i32, i32) {
        match self.subwarp {
            ScopeSubwarp::Stretch(s) => s.map(x, y),
            ScopeSubwarp::Linear(l) => l.map(x, y, w, h),
            ScopeSubwarp::Comb(c) => c.map(x, y, w),
            ScopeSubwarp::Spin(spin) => {
                let cx0 = w / 2;
                let cy0 = h / 2;
                let dx = (cx0 - x) as f64;
                let dy = (cy0 - y) as f64;
                let r = (dx * dx + dy * dy).sqrt();
                let a = dy.atan2(dx) + spin;
                let (sa, ca) = a.sin_cos();
                ((w - cx0) - (ca * r) as i32, (h - cy0) - (sa * r) as i32)
            }
        }
    }

    #[inline]
    fn map(&self, x: i32, y: i32, w: i32, h: i32) -> (i32, i32) {
        let mx = w / 2;
        let my = h / 2;
        match self.reflection_mode {
            0 => {
                let in_left = x <= mx;
                let rx = if in_left { x } else { w - x };
                if y > my {
                    return (rx, h - y);
                }
                if !in_left {
                    return (rx, y);
                }
                self.apply_subwarp(rx, y, w, h)
            }
            1 => {
                let av = w * y;
                let bv = h * x;
                let cv = (w - x) * h;
                if av < bv {
                    if av < cv {
                        if x < mx {
                            self.apply_subwarp(x, y, w, h)
                        } else {
                            (2 * mx - x, y)
                        }
                    } else {
                        ((w - x) + mx, (y - my).abs())
                    }
                } else if av < cv {
                    (mx - x, (y - my).abs())
                } else {
                    (if x <= mx { x } else { 2 * mx - x }, h - y)
                }
            }
            _ => {
                let dx = (x - mx) as f64;
                let dy = (y - my) as f64;
                let r = (dx * dx + dy * dy).sqrt();
                if (r as i32) >= self.half_int {
                    let a = dy.atan2(dx);
                    let r_src = 2.0 * self.half_half - r;
                    let (sa, ca) = a.sin_cos();
                    return ((ca * r_src) as i32 + mx, (sa * r_src) as i32 + my);
                }
                let in_left = x <= mx;
                let rx = if in_left { x } else { w - x };
                if y > my {
                    return (rx, h - y);
                }
                if !in_left {
                    return (rx, y);
                }
                self.apply_subwarp(rx, y, w, h)
            }
        }
    }
}

#[derive(Clone, Copy, Debug)]
enum WarpKernel {
    Stretch(StretchParams),
    Scope(ScopeParams),
    Comb(CombParams),
    Linear(LinearParams),
}

impl WarpKernel {
    #[inline]
    fn identity_fallback(self) -> bool {
        matches!(self, Self::Stretch(_) | Self::Comb(_))
    }

    #[inline]
    fn map_clamped(self, x: i32, y: i32, w: i32, h: i32) -> (i32, i32) {
        let (mut sx, mut sy) = match self {
            Self::Stretch(p) => p.map(x, y),
            Self::Scope(p) => p.map(x, y, w, h),
            Self::Comb(p) => p.map(x, y, w),
            Self::Linear(p) => p.map(x, y, w, h),
        };
        if sx < 0 || sx >= w {
            sx = if self.identity_fallback() { x } else { 0 };
        }
        if sy < 0 || sy >= h {
            sy = if self.identity_fallback() { y } else { 0 };
        }
        (sx, sy)
    }
}

fn max_corner_dist(w: i32, h: i32, cx: i32, cy: i32) -> f64 {
    let corners = [(0, 0), (w, 0), (w, h), (0, h)];
    let mut best = 1.0f64;
    for (kx, ky) in corners {
        let dx = (kx - cx) as f64;
        let dy = (ky - cy) as f64;
        best = best.max((dx * dx + dy * dy).sqrt());
    }
    best
}

fn build_warp_table(table: &mut [u32], primary: WarpKernel, secondary: Option<WarpKernel>) {
    let w = ALCHEMY_W as i32;
    let h = ALCHEMY_H as i32;
    let wu = ALCHEMY_W as usize;
    for y in 0..h {
        let row = (y as usize) * wu;
        for x in 0..w {
            let (mut sx, mut sy) = primary.map_clamped(x, y, w, h);
            if let Some(f2) = secondary {
                let (bx, by) = f2.map_clamped(sx, sy, w, h);
                sx = (bx + x) >> 1;
                sy = (by + y) >> 1;
            }
            let cx = sx.clamp(0, w - 1) as usize;
            let cy = sy.clamp(0, h - 1) as usize;
            table[row + (x as usize)] = (cy * wu + cx) as u32;
        }
    }
}

/// WMP `ShiftMoveBits`: table gather into `dst`, then 5-tap blur
/// `m = avg(U, D, L, R); out = (3*m + center) / 4` back into `src` with gentle
/// tail decay so trails stay luminous without saturating white.
fn shift_move_bits(surf_a: &mut [u32], surf_b: &mut [u32], table: &[u32], decay: u32) {
    let w = ALCHEMY_W as usize;
    let h = ALCHEMY_H as usize;

    // 1. O(N) warp table gather
    for (dst_px, &src_idx) in surf_b.iter_mut().zip(table.iter()) {
        *dst_px = surf_a[src_idx as usize];
    }

    // 2. WMP exact packed RB/G 4-neighbor blur + gentle fade-to-black tail decay
    for y in 1..(h - 1) {
        let row = y * w;
        surf_a[row] = BG_BLACK;
        surf_a[row + w - 1] = BG_BLACK;
        for x in 1..(w - 1) {
            let i = row + x;
            let u = surf_b[i - w];
            let d = surf_b[i + w];
            let l = surf_b[i - 1];
            let r = surf_b[i + 1];
            let c = surf_b[i];

            let m_rb = (((u & RB_MASK) + (d & RB_MASK) + (l & RB_MASK) + (r & RB_MASK)) >> 2) & RB_MASK;
            let m_g = (((u & G_MASK) + (d & G_MASK) + (l & G_MASK) + (r & G_MASK)) >> 2) & G_MASK;
            let out_rb = ((m_rb * 3 + (c & RB_MASK)) >> 2) & RB_MASK;
            let out_g = ((m_g * 3 + (c & G_MASK)) >> 2) & G_MASK;
            let blurred = out_rb | out_g;

            surf_a[i] = if decay > 0 && blurred != BG_BLACK {
                fade_rgb_sub(blurred, decay)
            } else {
                blurred
            };
        }
    }

    // Border rows stay pitch black (matches WMP Shift border fill).
    surf_a[..w].fill(BG_BLACK);
    surf_a[(h - 1) * w..].fill(BG_BLACK);
}

// ---- Shared WMP Alchemy Pen (Jagged polyline + glowing brush + 5-tap blur) ----

#[derive(Clone, Copy, Debug)]
struct PenConfig {
    brush_mode: u8,
    blend_amt: f32,
    max_steps: usize,
    amplitude: f32,
    envelope: u8,
    loops: u32,
    fold: bool,
    mirrored: bool,
}

#[inline]
fn blur5_in_place(surf: &mut [u32], p: usize, w: usize) {
    let a = surf[p - w];
    let b = surf[p + w];
    let c = surf[p - 1];
    let d = surf[p + 1];
    let e = surf[p];
    let r = (((a >> 16) & 0xFF)
        + ((b >> 16) & 0xFF)
        + ((c >> 16) & 0xFF)
        + ((d >> 16) & 0xFF)
        + ((e >> 16) & 0xFF))
        / 5;
    let g = (((a >> 8) & 0xFF)
        + ((b >> 8) & 0xFF)
        + ((c >> 8) & 0xFF)
        + ((d >> 8) & 0xFF)
        + ((e >> 8) & 0xFF))
        / 5;
    let bl = ((a & 0xFF) + (b & 0xFF) + (c & 0xFF) + (d & 0xFF) + (e & 0xFF)) / 5;
    surf[p] = (r << 16) | (g << 8) | bl;
}

#[inline]
fn deposit_brush(surf: &mut [u32], x: i32, y: i32, col: u32, brush_mode: u8, blend_amt: f32) {
    let w = ALCHEMY_W as i32;
    let h = ALCHEMY_H as i32;
    if x < 2 || y < 2 || x >= w - 2 || y >= h - 2 {
        return;
    }
    let wu = w as usize;
    let p = (y as usize) * wu + (x as usize);
    match brush_mode {
        1 => {
            // Hard core + 70% glowing plus halo (2-3px silky beam)
            surf[p] = col;
            surf[p + 1] = lerp_rgb(col, surf[p + 1], 0.30);
            surf[p - 1] = lerp_rgb(col, surf[p - 1], 0.30);
            surf[p + wu] = lerp_rgb(col, surf[p + wu], 0.30);
            surf[p - wu] = lerp_rgb(col, surf[p - wu], 0.30);
        }
        _ => {
            // Core + tunable halo + 3x3 soft blur (WMP brush mode 2/3)
            surf[p] = col;
            surf[p + 1] = lerp_rgb(col, surf[p + 1], blend_amt);
            surf[p - 1] = lerp_rgb(col, surf[p - 1], blend_amt);
            surf[p + wu] = lerp_rgb(col, surf[p + wu], blend_amt);
            surf[p - wu] = lerp_rgb(col, surf[p - wu], blend_amt);
            for dy in -1isize..=1 {
                let row_p = (p as isize + dy * wu as isize) as usize;
                blur5_in_place(surf, row_p - 1, wu);
                blur5_in_place(surf, row_p, wu);
                blur5_in_place(surf, row_p + 1, wu);
            }
        }
    }
}

fn draw_dda_segment(
    surf: &mut [u32],
    x0: i32,
    y0: i32,
    x1: i32,
    y1: i32,
    col: u32,
    brush_mode: u8,
    blend_amt: f32,
) {
    let dx = x1 - x0;
    let dy = y1 - y0;
    let adx = dx.abs();
    let ady = dy.abs();
    if adx == 0 && ady == 0 {
        deposit_brush(surf, x0, y0, col, brush_mode, blend_amt);
        return;
    }
    let sx = dx.signum();
    let sy = dy.signum();
    let mut x = x0;
    let mut y = y0;
    let mut err = 0;

    if ady < adx {
        for _ in 0..adx {
            deposit_brush(surf, x, y, col, brush_mode, blend_amt);
            err += ady;
            if err > adx {
                y += sy;
                err -= adx;
            }
            x += sx;
        }
    } else {
        for _ in 0..ady {
            deposit_brush(surf, x, y, col, brush_mode, blend_amt);
            err += adx;
            if err > ady {
                x += sx;
                err -= ady;
            }
            y += sy;
        }
    }
}

fn clip_and_draw_segment(
    surf: &mut [u32],
    mut x0: i32,
    mut y0: i32,
    mut x1: i32,
    mut y1: i32,
    col: u32,
    brush_mode: u8,
    blend_amt: f32,
) {
    let lo = 2i32;
    let hx = ALCHEMY_W as i32 - 3;
    let hy = ALCHEMY_H as i32 - 3;

    // Cohen-Sutherland style clipping into [lo, hx] x [lo, hy]
    let outcode = |x: i32, y: i32| -> u8 {
        let mut c = 0u8;
        if x < lo {
            c |= 1;
        } else if x > hx {
            c |= 2;
        }
        if y < lo {
            c |= 4;
        } else if y > hy {
            c |= 8;
        }
        c
    };

    let mut c0 = outcode(x0, y0);
    let mut c1 = outcode(x1, y1);
    for _ in 0..8 {
        if (c0 | c1) == 0 {
            draw_dda_segment(surf, x0, y0, x1, y1, col, brush_mode, blend_amt);
            return;
        }
        if (c0 & c1) != 0 {
            return;
        }
        let c_out = if c0 != 0 { c0 } else { c1 };
        let (nx, ny) = if (c_out & 8) != 0 {
            let t = (hy - y0) as f32 / (y1 - y0) as f32;
            (x0 + ((x1 - x0) as f32 * t).round() as i32, hy)
        } else if (c_out & 4) != 0 {
            let t = (lo - y0) as f32 / (y1 - y0) as f32;
            (x0 + ((x1 - x0) as f32 * t).round() as i32, lo)
        } else if (c_out & 2) != 0 {
            let t = (hx - x0) as f32 / (x1 - x0) as f32;
            (hx, y0 + ((y1 - y0) as f32 * t).round() as i32)
        } else {
            let t = (lo - x0) as f32 / (x1 - x0) as f32;
            (lo, y0 + ((y1 - y0) as f32 * t).round() as i32)
        };
        if c_out == c0 {
            x0 = nx;
            y0 = ny;
            c0 = outcode(x0, y0);
        } else {
            x1 = nx;
            y1 = ny;
            c1 = outcode(x1, y1);
        }
    }
}

#[inline]
fn wiggle_offset(
    i: usize,
    steps: usize,
    cfg: PenConfig,
    wave_l: &[f32],
    wave_r: &[f32],
) -> f32 {
    let j = if cfg.fold {
        let hf = steps / 2;
        if i > hf {
            (2 * hf).saturating_sub(i)
        } else {
            i
        }
    } else {
        i
    };
    let u = j as f32 / steps.max(1) as f32;
    let sample = match (wave_l.is_empty(), wave_r.is_empty()) {
        (false, false) => 0.5 * (sample_wave_interp(wave_l, u) + sample_wave_interp(wave_r, u)),
        (false, true) => sample_wave_interp(wave_l, u),
        (true, false) => sample_wave_interp(wave_r, u),
        (true, true) => 0.0,
    };
    let env = match cfg.envelope {
        0 => ((cfg.loops as f32) * (i as f32 / steps.max(1) as f32) * PI).sin().abs(),
        1 => {
            let hf = (steps / 2).max(1);
            let dist = if i < hf { i } else { (2 * hf).saturating_sub(i) };
            (dist as f32 / hf as f32).clamp(0.0, 1.0)
        }
        _ => 1.0,
    };
    sample * cfg.amplitude * env
}

fn draw_jagged_line(
    surf: &mut [u32],
    x0: i32,
    y0: i32,
    x1: i32,
    y1: i32,
    cfg: PenConfig,
    ramp: &mut ColorFader,
    wave_l: &[f32],
    wave_r: &[f32],
    rng: &mut WmpRng,
) {
    let dx = (x1 - x0) as f32;
    let dy = (y1 - y0) as f32;
    let major = dx.abs().max(dy.abs()) as usize;
    let n_seg = cfg.max_steps.min(major + 1).max(2);

    let theta = dy.atan2(dx) + FRAC_PI_2;
    let (s, c) = theta.sin_cos();

    let o0 = wiggle_offset(0, n_seg, cfg, wave_l, wave_r);
    let mut ax = (x0 as f32 + o0 * c).round() as i32;
    let mut ay = (y0 as f32 + o0 * s).round() as i32;
    let mut bx = (x0 as f32 - o0 * c).round() as i32;
    let mut by = (y0 as f32 - o0 * s).round() as i32;

    ramp.set_total_steps(n_seg as u32);
    let mut col = ramp.cur;
    ramp.step(rng);

    for i in 1..=n_seg {
        let o = wiggle_offset(i.min(n_seg - 1), n_seg, cfg, wave_l, wave_r);
        let t = i as f32 / n_seg as f32;
        let cx = x0 as f32 + dx * t;
        let cy = y0 as f32 + dy * t;
        let qx = (cx + o * c).round() as i32;
        let qy = (cy + o * s).round() as i32;
        clip_and_draw_segment(surf, ax, ay, qx, qy, col, cfg.brush_mode, cfg.blend_amt);
        ax = qx;
        ay = qy;

        if cfg.mirrored {
            let rx = (cx - o * c).round() as i32;
            let ry = (cy - o * s).round() as i32;
            clip_and_draw_segment(surf, bx, by, rx, ry, col, cfg.brush_mode, cfg.blend_amt);
            bx = rx;
            by = ry;
        }

        col = ramp.cur;
        ramp.step(rng);
    }
}

fn draw_diameter(
    surf: &mut [u32],
    cx: i32,
    cy: i32,
    angle: f32,
    len: f32,
    cfg: PenConfig,
    ramp: &mut ColorFader,
    wave_l: &[f32],
    wave_r: &[f32],
    rng: &mut WmpRng,
) {
    let half = len * 0.5;
    let (sa, ca) = angle.sin_cos();
    let x0 = cx + (ca * half).round() as i32;
    let y0 = cy + (sa * half).round() as i32;
    let x1 = cx - (ca * half).round() as i32;
    let y1 = cy - (sa * half).round() as i32;
    draw_jagged_line(surf, x0, y0, x1, y1, cfg, ramp, wave_l, wave_r, rng);
}

// ---- Beam Effect 1: WonderWave ----

struct WonderWaveState {
    brush_mode: u8,
    points: usize,
    scale_mode: u8,
    sin_loops: u32,
    scale_pct: f32,
    spin: f32,
    spin_mode: u8,
    bass_flex: bool,
    mirrored: bool,
    cross_line: bool,
    cross_mode: u8,
    rotation: f32,
    cross_rotation: f32,
    color_a: ColorFader,
    color_b: ColorFader,
    ramp: ColorFader,
}

impl WonderWaveState {
    fn new(rng: &mut WmpRng) -> Self {
        let mut s = Self {
            brush_mode: 1,
            points: 180,
            scale_mode: 0,
            sin_loops: 2,
            scale_pct: 0.28,
            spin: 0.04,
            spin_mode: 1,
            bass_flex: false,
            mirrored: true,
            cross_line: true,
            cross_mode: 0,
            rotation: 0.0,
            cross_rotation: FRAC_PI_2,
            color_a: ColorFader::new(rng),
            color_b: ColorFader::new(rng),
            ramp: ColorFader::new(rng),
        };
        s.randomize(rng);
        s
    }

    fn randomize(&mut self, rng: &mut WmpRng) {
        self.brush_mode = if rng.chance(2, 3) { 1 } else { 2 };
        self.points = rng.range_i32(110, 240) as usize;
        self.scale_mode = if rng.chance(3, 4) { 0 } else { 1 };
        self.sin_loops = rng.range_i32(1, 4) as u32;
        self.scale_pct = rng.range_f32(0.18, 0.38);
        let spin_mag = rng.range_f32(0.02, 0.09);
        self.spin = if rng.chance(1, 2) { spin_mag } else { -spin_mag };
        self.spin_mode = rng.range_i32(0, 2) as u8;
        self.bass_flex = rng.chance(1, 3);
        self.mirrored = rng.chance(2, 3);
        self.cross_line = rng.chance(1, 2);
        self.cross_mode = rng.range_i32(0, 2) as u8;
        self.cross_rotation = rng.range_f32(-FRAC_PI_2, FRAC_PI_2);
    }

    fn render(
        &mut self,
        surf: &mut [u32],
        wave_l: &[f32],
        wave_r: &[f32],
        bass: f32,
        rng: &mut WmpRng,
    ) {
        self.color_a.step(rng);
        self.color_b.step(rng);
        self.ramp.reset(
            self.color_b.cur,
            self.color_a.cur,
            self.points as u32,
            self.sin_loops * 2,
            rng,
        );

        let cfg = PenConfig {
            brush_mode: self.brush_mode,
            blend_amt: 0.20,
            max_steps: self.points,
            amplitude: self.scale_pct * ALCHEMY_H as f32,
            envelope: self.scale_mode,
            loops: self.sin_loops,
            fold: true,
            mirrored: self.mirrored,
        };

        let cx = (ALCHEMY_W / 2) as i32;
        let cy = (ALCHEMY_H / 2) as i32;
        let diag = ((ALCHEMY_W * ALCHEMY_W + ALCHEMY_H * ALCHEMY_H) as f32).sqrt();
        let len = if self.bass_flex {
            diag * (0.60 + 0.40 * bass.clamp(0.0, 1.0))
        } else {
            diag
        };

        draw_diameter(
            surf,
            cx,
            cy,
            self.rotation + FRAC_PI_2,
            len,
            cfg,
            &mut self.ramp,
            wave_l,
            wave_r,
            rng,
        );

        if self.cross_line {
            let a2 = match self.cross_mode {
                0 => {
                    self.cross_rotation -= self.spin * (0.4 + bass) * 0.5;
                    self.cross_rotation + self.rotation
                }
                1 => self.cross_rotation + self.rotation,
                _ => self.rotation,
            };
            self.ramp.reset(
                self.color_a.cur,
                self.color_b.cur,
                self.points as u32,
                self.sin_loops * 2,
                rng,
            );
            draw_diameter(
                surf,
                cx,
                cy,
                a2,
                len,
                cfg,
                &mut self.ramp,
                wave_l,
                wave_r,
                rng,
            );
        }

        let b = (0.35 + bass).min(1.5);
        match self.spin_mode {
            0 => self.rotation += b * b * self.spin,
            1 => self.rotation += b * self.spin,
            _ => self.rotation += self.spin,
        }
        if self.rotation > TAU {
            self.rotation -= TAU;
        } else if self.rotation < -TAU {
            self.rotation += TAU;
        }
    }
}

// ---- Beam Effect 2: SuperStar ----

struct SuperStarState {
    scale: f32,
    max_spin: f32,
    divisions: usize,
    angle: f32,
    color_a: ColorFader,
    color_b: ColorFader,
    ramp: ColorFader,
}

impl SuperStarState {
    fn new(rng: &mut WmpRng) -> Self {
        let mut s = Self {
            scale: 0.72,
            max_spin: 0.08,
            divisions: 7,
            angle: 0.0,
            color_a: ColorFader::new(rng),
            color_b: ColorFader::new(rng),
            ramp: ColorFader::new(rng),
        };
        s.randomize(rng);
        s
    }

    fn randomize(&mut self, rng: &mut WmpRng) {
        self.scale = rng.range_f32(0.55, 0.95);
        self.divisions = rng.range_i32(6, 12) as usize;
        let mag = rng.range_f32(0.03, 0.14);
        self.max_spin = if rng.chance(1, 2) { mag } else { -mag };
    }

    fn render(
        &mut self,
        surf: &mut [u32],
        spec_64: &[f32; 64],
        wave_l: &[f32],
        wave_r: &[f32],
        bass: f32,
        rng: &mut WmpRng,
    ) {
        self.color_a.step(rng);
        self.color_b.step(rng);

        let mid = spec_64[16..40]
            .iter()
            .map(|&v| sanitize_unit(v))
            .sum::<f32>()
            / 24.0;
        self.angle += (0.20 + mid * 1.4) * self.max_spin;
        if self.angle > TAU {
            self.angle -= TAU;
        } else if self.angle < -TAU {
            self.angle += TAU;
        }

        let n = self.divisions.clamp(6, 12);
        let mut step_k = (n / 2) + 1;
        if n == 10 || n == 12 {
            step_k = 5;
        }
        let step_angle = (TAU / n as f32) * step_k as f32;
        let cx = (ALCHEMY_W / 2) as i32;
        let cy = (ALCHEMY_H / 2) as i32;
        let base_r = ((ALCHEMY_H as f32 * 0.5) * self.scale) * (0.45 + 0.55 * bass.clamp(0.0, 1.0));

        let cfg = PenConfig {
            brush_mode: 2,
            blend_amt: 0.45,
            max_steps: 48,
            amplitude: 34.0,
            envelope: 0,
            loops: 2,
            fold: true,
            mirrored: false,
        };

        // 1. Radial starburst rays modulated by spec_64
        let ray_step = TAU / n as f32;
        for i in 0..n {
            let band = sanitize_unit(spec_64[(i * 64 / n).min(63)]);
            let r = (base_r * (0.65 + 0.65 * band)).min(ALCHEMY_W as f32 * 0.48);
            let th = self.angle + i as f32 * ray_step;
            let (st, ct) = th.sin_cos();
            let tx = cx + (ct * r) as i32;
            let ty = cy + (st * r) as i32;
            self.ramp
                .reset(self.color_a.cur, self.color_b.cur, 48, 2, rng);
            draw_jagged_line(surf, cx, cy, tx, ty, cfg, &mut self.ramp, wave_l, wave_r, rng);
        }

        // 2. Authentic WMP SuperStar polygon chords connecting starburst tips
        let mut th = self.angle;
        let first_band = sanitize_unit(spec_64[0]);
        let r0 = (base_r * (0.75 + 0.45 * first_band)).min(ALCHEMY_W as f32 * 0.46);
        let mut px = cx + (th.cos() * r0) as i32;
        let mut py = cy + (th.sin() * r0) as i32;
        for i in 1..=n {
            th += step_angle;
            let band = sanitize_unit(spec_64[(i * 64 / n) % 64]);
            let r = (base_r * (0.75 + 0.45 * band)).min(ALCHEMY_W as f32 * 0.46);
            let qx = cx + (th.cos() * r) as i32;
            let qy = cy + (th.sin() * r) as i32;
            self.ramp
                .reset(self.color_a.cur, self.color_b.cur, 48, 3, rng);
            draw_jagged_line(surf, px, py, qx, qy, cfg, &mut self.ramp, wave_l, wave_r, rng);
            px = qx;
            py = qy;
        }
    }
}

// ---- Beam Effect 3: AtomBalls ----

struct AtomBallsState {
    x: f32,
    y: f32,
    vx: f32,
    vy: f32,
    friction: f32,
    base_radius: f32,
    radius: f32,
    spring_v: f32,
    damping: f32,
    invert_colors: bool,
    flash_frames: u32,
    color_a: ColorFader,
    color_b: ColorFader,
    ramp: ColorFader,
}

impl AtomBallsState {
    fn new(rng: &mut WmpRng) -> Self {
        let mut s = Self {
            x: ALCHEMY_W as f32 * 0.30,
            y: ALCHEMY_H as f32 * 0.35,
            vx: 2.0,
            vy: -1.5,
            friction: 0.84,
            base_radius: 18.0,
            radius: 18.0,
            spring_v: 0.0,
            damping: 0.68,
            invert_colors: false,
            flash_frames: 0,
            color_a: ColorFader::new(rng),
            color_b: ColorFader::new(rng),
            ramp: ColorFader::new(rng),
        };
        s.randomize(rng);
        s
    }

    fn randomize(&mut self, rng: &mut WmpRng) {
        self.x = rng.range_f32(ALCHEMY_W as f32 * 0.15, ALCHEMY_W as f32 * 0.85);
        self.y = rng.range_f32(ALCHEMY_H as f32 * 0.15, ALCHEMY_H as f32 * 0.85);
        self.vx = rng.range_f32(-3.5, 3.5);
        self.vy = rng.range_f32(-3.5, 3.5);
        self.base_radius = rng.range_f32(13.0, 26.0);
        self.radius = self.base_radius;
        self.spring_v = 0.0;
        self.damping = rng.range_f32(0.55, 0.85);
        let p_a = rng.range_i32(15, 55) as u32;
        let from_a = rng.vivid_rgb();
        let to_a = rng.vivid_rgb();
        self.color_a.reset(from_a, to_a, p_a, 1, rng);
        let p_b = rng.range_i32(15, 55) as u32;
        let from_b = rng.vivid_rgb();
        let to_b = rng.vivid_rgb();
        self.color_b.reset(from_b, to_b, p_b, 1, rng);
    }

    fn draw_ball(&self, surf: &mut [u32], cx: i32, cy: i32, r: i32, alpha: f32) {
        if r < 2 {
            return;
        }
        let w = ALCHEMY_W as i32;
        let h = ALCHEMY_H as i32;
        let wu = ALCHEMY_W as usize;
        let body_col = if self.invert_colors {
            0x00FF_FFFF ^ self.color_a.cur
        } else {
            self.color_a.cur
        };
        let halo_col = self.color_b.cur;
        let r_f = r as f32;
        let r2 = r * r;
        let margin = r + 4;

        let x_min = (cx - margin).max(1);
        let x_max = (cx + margin).min(w - 2);
        let y_min = (cy - margin).max(1);
        let y_max = (cy + margin).min(h - 2);

        for y in y_min..=y_max {
            let dy = y - cy;
            let dy2 = dy * dy;
            let row = (y as usize) * wu;
            for x in x_min..=x_max {
                let dx = x - cx;
                let q = dx * dx + dy2;
                let d = (r2 - q) as f32 / r_f;
                if d <= -3.14 {
                    continue;
                }
                let idx = row + (x as usize);
                let mut v = surf[idx];
                if d >= 1.0 {
                    let t = (d / r_f).clamp(0.0, 1.0);
                    let f = (t * t * FRAC_PI_2).cos();
                    v = lerp_rgb(body_col, v, (f * alpha).clamp(0.0, 1.0));
                    surf[idx] = v;
                }
                if d > -3.14 && d < 3.14 {
                    let g = (d.abs().cos() + 1.0) * 0.5;
                    surf[idx] = lerp_rgb(v, halo_col, g);
                }
            }
        }
    }

    fn render(
        &mut self,
        surf: &mut [u32],
        wave_l: &[f32],
        wave_r: &[f32],
        bass: f32,
        beat_triggered: bool,
        rng: &mut WmpRng,
    ) {
        let w = ALCHEMY_W as f32;
        let h = ALCHEMY_H as f32;

        // BouncePoint step + wall reflections
        self.x += self.vx;
        self.y += self.vy;
        let mut bounced = false;
        if self.x < 12.0 || self.x > w - 12.0 {
            self.x = self.x.clamp(12.0, w - 12.0);
            self.vx = -self.vx;
            bounced = true;
        } else {
            self.vx *= self.friction;
        }
        if self.y < 12.0 || self.y > h - 12.0 {
            self.y = self.y.clamp(12.0, h - 12.0);
            self.vy = -self.vy;
            bounced = true;
        } else {
            self.vy *= self.friction;
        }

        let amp = (0.35 + bass * 0.95).clamp(0.25, 1.5);
        if !bounced {
            let kick = 0.8 + bass * 3.8;
            let sx = if rng.chance(1, 2) { 1.0 } else { -1.0 };
            let sy = if rng.chance(1, 2) { 1.0 } else { -1.0 };
            // Gentle orbital tendency around center keeps the pair flowing smoothly
            let dx_c = self.x - w * 0.5;
            let dy_c = self.y - h * 0.5;
            self.vx += sx * kick - dy_c * 0.012;
            self.vy += sy * kick + dx_c * 0.012;
        }

        // Spring-physics radius driven by bass
        self.spring_v += self.base_radius - self.radius;
        self.spring_v = (0.8 * amp + self.spring_v) * self.damping;
        self.radius = (self.radius + self.spring_v).clamp(8.0, 34.0);

        let bx = self.x.round() as i32;
        let by = self.y.round() as i32;
        let mx = (ALCHEMY_W as i32) - bx;
        let my = (ALCHEMY_H as i32) - by;

        let mut r = (self.radius * (0.60 + 0.55 * bass.clamp(0.0, 1.0))).clamp(8.0, 32.0) as i32;
        let mut alpha = (0.45 + 0.40 * bass.clamp(0.0, 1.0)).clamp(0.35, 0.90);
        let r1: i32;
        if beat_triggered {
            self.flash_frames = 5;
            self.invert_colors = !self.invert_colors;
            alpha = 0.40;
            r = (r * 2).min(42);
            r1 = r;
        } else if self.flash_frames > 0 {
            let scale = (self.flash_frames as f32) * 0.4;
            r1 = ((r as f32) * scale).round().clamp(6.0, 42.0) as i32;
        } else {
            r1 = r;
        }

        if self.flash_frames > 0 {
            // Jagged electric bolt between the dual point-reflected orbs
            let segs = rng.range_i32(1, 6) as u32;
            self.ramp
                .reset(self.color_a.cur, self.color_b.cur, 120, segs, rng);
            let cfg = PenConfig {
                brush_mode: 1,
                blend_amt: 0.30,
                max_steps: 120,
                amplitude: 34.0,
                envelope: 0,
                loops: 2,
                fold: true,
                mirrored: false,
            };
            draw_jagged_line(surf, bx, by, mx, my, cfg, &mut self.ramp, wave_l, wave_r, rng);
            self.flash_frames -= 1;
        }

        self.draw_ball(surf, bx, by, r1, alpha);
        self.draw_ball(surf, mx, my, r, alpha);
        self.color_a.step(rng);
        self.color_b.step(rng);
    }
}

// ---- BassBounce (subtle beat-triggered zoom crop/punch with 1-pole IIR) ----

#[derive(Clone, Copy, Debug)]
struct BassBounceState {
    zoom: f32,
    frame_count: u32,
    bounce_frame: u32,
    hover: f32,
}

impl BassBounceState {
    fn new() -> Self {
        Self {
            zoom: 1.0,
            frame_count: 0,
            bounce_frame: 40,
            hover: 0.025,
        }
    }

    fn reset(&mut self) {
        self.zoom = 1.0;
        self.frame_count = 0;
    }

    fn tick(&mut self, active: bool, bass: f32, beat_triggered: bool) {
        if active && beat_triggered {
            self.frame_count = 0;
            // Subtle beat zoom punch inward (10%-14% zoom crop)
            self.zoom = (0.90 - 0.04 * bass.clamp(0.0, 1.0)).clamp(0.84, 0.94);
        }
        let target = if active {
            let phase = (self.frame_count % self.bounce_frame) as f32 / self.bounce_frame as f32;
            (1.0 - self.hover) + self.hover * (phase * TAU).sin()
        } else {
            1.0
        };
        // Exact WMP 1/16 one-pole IIR relaxation back to 1.0
        self.zoom = ((target + 15.0 * self.zoom) * 0.0625).clamp(0.82, 1.0);
        if !active && (1.0 - self.zoom) < 0.002 {
            self.zoom = 1.0;
        }
        self.frame_count = self.frame_count.wrapping_add(1);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BeamPair {
    WaveAndBalls,
    StarAndWave,
    StarAndBalls,
}

pub struct WmpAlchemyEngine {
    preset: WmpAlchemyPreset,
    surf_a: Vec<u32>,
    surf_b: Vec<u32>,
    bgra_out: Vec<u8>,
    warp_table: Vec<u32>,

    beams: BeamPair,
    cycle_frames_left: u32,
    random_kernel_idx: usize,

    wonder_wave: WonderWaveState,
    super_star: SuperStarState,
    atom_balls: AtomBallsState,
    bass_bounce: BassBounceState,

    accum_dt: f32,
    rng: WmpRng,
}

impl WmpAlchemyEngine {
    pub fn new(preset: WmpAlchemyPreset) -> Self {
        let mut rng = WmpRng::new(preset.seed());
        let wonder_wave = WonderWaveState::new(&mut rng);
        let super_star = SuperStarState::new(&mut rng);
        let atom_balls = AtomBallsState::new(&mut rng);
        let mut bgra_out = vec![0u8; ALCHEMY_PIXELS * 4];
        clear_bgra_black(&mut bgra_out);

        let mut engine = Self {
            preset,
            surf_a: vec![BG_BLACK; ALCHEMY_PIXELS],
            surf_b: vec![BG_BLACK; ALCHEMY_PIXELS],
            bgra_out,
            warp_table: vec![0u32; ALCHEMY_PIXELS],
            beams: BeamPair::WaveAndBalls,
            cycle_frames_left: 0,
            random_kernel_idx: 0,
            wonder_wave,
            super_star,
            atom_balls,
            bass_bounce: BassBounceState::new(),
            accum_dt: WMP_TICK_DT * 0.55,
            rng,
        };
        engine.configure_stage();
        engine
    }

    pub fn preset(&self) -> WmpAlchemyPreset {
        self.preset
    }

    pub fn set_preset(&mut self, preset: WmpAlchemyPreset) {
        if self.preset == preset {
            return;
        }
        self.preset = preset;
        self.reset();
    }

    pub fn cycle_preset(&mut self) -> WmpAlchemyPreset {
        let next = self.preset.next();
        self.set_preset(next);
        next
    }

    pub fn reset(&mut self) {
        self.surf_a.fill(BG_BLACK);
        self.surf_b.fill(BG_BLACK);
        clear_bgra_black(&mut self.bgra_out);
        self.rng = WmpRng::new(self.preset.seed());
        self.random_kernel_idx = 0;
        self.wonder_wave = WonderWaveState::new(&mut self.rng);
        self.super_star = SuperStarState::new(&mut self.rng);
        self.atom_balls = AtomBallsState::new(&mut self.rng);
        self.bass_bounce.reset();
        self.accum_dt = WMP_TICK_DT * 0.55;
        self.configure_stage();
    }

    pub fn step(
        &mut self,
        dt: f32,
        active: bool,
        spec_64: &[f32; 64],
        wave_l: &[f32],
        wave_r: &[f32],
        bass: f32,
        beat_triggered: bool,
    ) {
        let dt = sanitize_dt(dt);
        if dt <= 0.0 {
            return;
        }
        let bass_clean = if bass.is_finite() {
            bass.clamp(0.0, 2.0)
        } else {
            0.0
        };
        self.accum_dt += dt;
        let mut pending_beat = beat_triggered;
        let mut ticked = false;
        while self.accum_dt >= WMP_TICK_DT {
            self.accum_dt -= WMP_TICK_DT;
            self.tick_once(active, spec_64, wave_l, wave_r, bass_clean, pending_beat);
            pending_beat = false;
            ticked = true;
        }
        if ticked {
            self.present_to_bgra();
        }
    }

    pub fn surface_bgra(&self) -> (u32, u32, &[u8]) {
        (ALCHEMY_W, ALCHEMY_H, &self.bgra_out)
    }

    fn configure_stage(&mut self) {
        let w = ALCHEMY_W as i32;
        let h = ALCHEMY_H as i32;
        self.cycle_frames_left = self.rng.range_i32(300, 420) as u32;

        let (primary, secondary, beams) = match self.preset {
            WmpAlchemyPreset::Random => {
                let idx = self.random_kernel_idx % 4;
                self.random_kernel_idx = self.random_kernel_idx.wrapping_add(1);
                match idx {
                    0 => (
                        WarpKernel::Stretch(StretchParams::randomize(w, h, &mut self.rng)),
                        None,
                        BeamPair::WaveAndBalls,
                    ),
                    1 => (
                        WarpKernel::Scope(ScopeParams::randomize(w, h, &mut self.rng)),
                        None,
                        BeamPair::StarAndWave,
                    ),
                    2 => (
                        WarpKernel::Comb(CombParams::randomize(&mut self.rng)),
                        Some(WarpKernel::Stretch(StretchParams::randomize(
                            w,
                            h,
                            &mut self.rng,
                        ))),
                        BeamPair::WaveAndBalls,
                    ),
                    _ => (
                        WarpKernel::Linear(LinearParams::randomize(&mut self.rng)),
                        None,
                        BeamPair::StarAndBalls,
                    ),
                }
            }
            WmpAlchemyPreset::SwirlSilk => (
                WarpKernel::Stretch(StretchParams::randomize(w, h, &mut self.rng)),
                None,
                BeamPair::WaveAndBalls,
            ),
            WmpAlchemyPreset::Kaleidoscope => (
                WarpKernel::Scope(ScopeParams::randomize(w, h, &mut self.rng)),
                None,
                BeamPair::StarAndWave,
            ),
            WmpAlchemyPreset::CombRibbon => (
                WarpKernel::Comb(CombParams::randomize(&mut self.rng)),
                None,
                BeamPair::WaveAndBalls,
            ),
        };

        self.beams = beams;
        self.wonder_wave.randomize(&mut self.rng);
        self.super_star.randomize(&mut self.rng);
        self.atom_balls.randomize(&mut self.rng);
        build_warp_table(&mut self.warp_table, primary, secondary);
    }

    fn tick_once(
        &mut self,
        active: bool,
        spec_64: &[f32; 64],
        wave_l: &[f32],
        wave_r: &[f32],
        bass: f32,
        beat_triggered: bool,
    ) {
        if active {
            if self.cycle_frames_left == 0 {
                self.configure_stage();
            } else {
                self.cycle_frames_left -= 1;
            }
        }

        // 1. Warp + 5-tap blur feedback pass. Stronger decay on silence so trails settle cleanly.
        let decay = if active { 1 } else { 4 };
        shift_move_bits(&mut self.surf_a, &mut self.surf_b, &self.warp_table, decay);

        // 2. Category-4 audio beam synthesis when active
        if active {
            match self.beams {
                BeamPair::WaveAndBalls => {
                    self.wonder_wave
                        .render(&mut self.surf_a, wave_l, wave_r, bass, &mut self.rng);
                    self.atom_balls.render(
                        &mut self.surf_a,
                        wave_l,
                        wave_r,
                        bass,
                        beat_triggered,
                        &mut self.rng,
                    );
                }
                BeamPair::StarAndWave => {
                    self.super_star.render(
                        &mut self.surf_a,
                        spec_64,
                        wave_l,
                        wave_r,
                        bass,
                        &mut self.rng,
                    );
                    self.wonder_wave
                        .render(&mut self.surf_a, wave_l, wave_r, bass, &mut self.rng);
                }
                BeamPair::StarAndBalls => {
                    self.super_star.render(
                        &mut self.surf_a,
                        spec_64,
                        wave_l,
                        wave_r,
                        bass,
                        &mut self.rng,
                    );
                    self.atom_balls.render(
                        &mut self.surf_a,
                        wave_l,
                        wave_r,
                        bass,
                        beat_triggered,
                        &mut self.rng,
                    );
                }
            }
        }

        // 3. BassBounce zoom envelope
        self.bass_bounce.tick(active, bass, beat_triggered);
    }

    fn present_to_bgra(&mut self) {
        let zoom = self.bass_bounce.zoom;
        if zoom >= 0.998 {
            pack_rgb_to_bgra(&self.surf_a, &mut self.bgra_out);
            return;
        }

        let w = ALCHEMY_W as usize;
        let h = ALCHEMY_H as usize;
        let sw = (w as f32 * zoom).clamp(16.0, w as f32);
        let sh = (h as f32 * zoom).clamp(16.0, h as f32);
        let left = (w as f32 - sw) * 0.5;
        let top = (h as f32 - sh) * 0.5;
        let scale_x = sw / w as f32;
        let scale_y = sh / h as f32;

        for y in 0..h {
            let sy = (top + y as f32 * scale_y).clamp(0.0, (h - 1) as f32);
            let y0 = sy as usize;
            let y1 = (y0 + 1).min(h - 1);
            let fy = sy - y0 as f32;
            let row0 = y0 * w;
            let row1 = y1 * w;
            let dst_row = y * w * 4;

            for x in 0..w {
                let sx = (left + x as f32 * scale_x).clamp(0.0, (w - 1) as f32);
                let x0 = sx as usize;
                let x1 = (x0 + 1).min(w - 1);
                let fx = sx - x0 as f32;

                let p00 = self.surf_a[row0 + x0];
                let p10 = self.surf_a[row0 + x1];
                let p01 = self.surf_a[row1 + x0];
                let p11 = self.surf_a[row1 + x1];

                let top_rgb = lerp_rgb(p00, p10, fx);
                let bot_rgb = lerp_rgb(p01, p11, fx);
                let px = lerp_rgb(top_rgb, bot_rgb, fy);

                let o = dst_row + x * 4;
                self.bgra_out[o] = (px & 0xFF) as u8;
                self.bgra_out[o + 1] = ((px >> 8) & 0xFF) as u8;
                self.bgra_out[o + 2] = ((px >> 16) & 0xFF) as u8;
                self.bgra_out[o + 3] = 255;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn synthetic_spectrum(phase: f32) -> ([f32; 64], [f32; 64]) {
        let mut l = [0.0f32; 64];
        let mut r = [0.0f32; 64];
        for i in 0..64 {
            let f = i as f32 / 64.0;
            l[i] = (0.35 + 0.55 * (phase * 1.7 + f * 9.0).sin().abs() * (1.0 - 0.35 * f))
                .clamp(0.0, 1.0);
            r[i] = (0.30 + 0.55 * (phase * 1.3 + f * 7.5 + 0.8).cos().abs() * (1.0 - 0.30 * f))
                .clamp(0.0, 1.0);
        }
        (l, r)
    }

    fn synthetic_waveform(phase: f32) -> (Vec<f32>, Vec<f32>) {
        let mut wl = Vec::with_capacity(192);
        let mut wr = Vec::with_capacity(192);
        for i in 0..192 {
            let u = i as f32 / 192.0;
            let a = (u * TAU * 3.0 + phase).sin() * 0.72 + (u * TAU * 7.0 - phase * 1.5).cos() * 0.25;
            let b = (u * TAU * 2.5 - phase * 0.9).cos() * 0.68 + (u * TAU * 5.0 + phase).sin() * 0.28;
            wl.push(a.clamp(-1.0, 1.0));
            wr.push(b.clamp(-1.0, 1.0));
        }
        (wl, wr)
    }

    fn count_non_black_and_verify_opaque(w: u32, h: u32, bgra: &[u8]) -> (usize, u64) {
        assert_eq!(bgra.len(), (w as usize) * (h as usize) * 4);
        let mut non_black = 0usize;
        let mut luma_sum = 0u64;
        for px in bgra.chunks_exact(4) {
            assert_eq!(px[3], 255, "alpha channel must remain opaque 255");
            let sum = px[0] as u64 + px[1] as u64 + px[2] as u64;
            if sum > 0 {
                non_black += 1;
                luma_sum += sum;
            }
        }
        (non_black, luma_sum)
    }

    #[test]
    fn bars_all_presets_render_valid_bgra_and_fade_on_silence() {
        let zero_spec = [0.0f32; 64];
        let zero_wave = vec![0.0f32; 192];

        for preset in WmpBarsPreset::ALL {
            assert!(!preset.label().is_empty());
            let mut engine = WmpBarsWavesEngine::new(preset);
            assert_eq!(engine.preset(), preset);

            for frame in 0..15 {
                let phase = frame as f32 * 0.35;
                let (sl, sr) = synthetic_spectrum(phase);
                let (wl, _) = synthetic_waveform(phase);
                engine.step(1.0 / 30.0, true, &sl, &sr, &wl);
            }

            let (w, h, bgra) = engine.surface_bgra();
            let (non_black_live, luma_live) = count_non_black_and_verify_opaque(w, h, bgra);
            assert!(
                non_black_live > 200,
                "preset {preset:?} rendered too few live pixels: {non_black_live}"
            );

            // Feed silence long enough for bars, peaks, and 16-frame trails to settle to black.
            for _ in 0..140 {
                engine.step(1.0 / 30.0, false, &zero_spec, &zero_spec, &zero_wave);
            }
            let (w2, h2, bgra_silent) = engine.surface_bgra();
            let (non_black_silent, luma_silent) =
                count_non_black_and_verify_opaque(w2, h2, bgra_silent);
            assert!(
                luma_silent < luma_live / 20 && non_black_silent == 0,
                "preset {preset:?} did not fade cleanly to black on silence: non_black={non_black_silent}, luma={luma_silent}"
            );
        }
    }

    #[test]
    fn bars_presets_match_authentic_wmp_color_signatures() {
        let (sl, sr) = synthetic_spectrum(0.9);
        let (wl, _) = synthetic_waveform(0.9);
        let low_spec = [0.05f32; 64];

        // 1. OceanMist: rich blue (#0000FF, B > R) + white peaks (#FFFFFF)
        let mut ocean = WmpBarsWavesEngine::new(WmpBarsPreset::OceanMist);
        for f in 0..10 {
            let (a, b) = synthetic_spectrum(f as f32 * 0.25);
            ocean.step(1.0 / 30.0, true, &a, &b, &wl);
        }
        // Drop level slightly so white peak trail becomes prominent above blue bars
        ocean.step(1.0 / 30.0, true, &low_spec, &low_spec, &wl);
        let (_, _, ocean_bgra) = ocean.surface_bgra();
        let mut blue_px = 0usize;
        let mut white_peak_px = 0usize;
        for px in ocean_bgra.chunks_exact(4) {
            let (b, g, r) = (px[0], px[1], px[2]);
            if b > 40 && b > r && g == 0 {
                blue_px += 1;
            }
            if r >= 180 && g >= 180 && b >= 180 {
                white_peak_px += 1;
            }
        }
        assert!(blue_px > 5000, "OceanMist expected rich blue bars, got {blue_px}");
        assert!(
            white_peak_px > 50,
            "OceanMist expected white peak pixels, got {white_peak_px}"
        );

        // 2. FireStorm: warm orange/red (#FFA500 / #FF0000, R > B, B == 0) flame trails
        let mut fire = WmpBarsWavesEngine::new(WmpBarsPreset::FireStorm);
        for f in 0..12 {
            let (a, b) = synthetic_spectrum(f as f32 * 0.3);
            fire.step(1.0 / 30.0, true, &a, &b, &wl);
        }
        let (_, _, fire_bgra) = fire.surface_bgra();
        let mut warm_orange_px = 0usize;
        let mut crimson_flame_px = 0usize;
        for px in fire_bgra.chunks_exact(4) {
            let (b, g, r) = (px[0], px[1], px[2]);
            if r > 60 && b == 0 && r > b {
                if g > 40 {
                    warm_orange_px += 1;
                } else {
                    crimson_flame_px += 1;
                }
            }
        }
        assert!(
            warm_orange_px > 4000,
            "FireStorm expected warm orange bar pixels, got {warm_orange_px}"
        );
        assert!(
            crimson_flame_px > 200,
            "FireStorm expected rising red flame/peak trail pixels, got {crimson_flame_px}"
        );

        // 3. BarsWmp10: chartreuse bars (#A4EB0C, G > R > B) + blue peak caps (#366AB3)
        let mut bars10 = WmpBarsWavesEngine::new(WmpBarsPreset::BarsWmp10);
        for _ in 0..8 {
            bars10.step(1.0 / 30.0, true, &sl, &sr, &wl);
        }
        let (_, _, bars10_bgra) = bars10.surface_bgra();
        let mut chartreuse_px = 0usize;
        let mut cap_blue_px = 0usize;
        for px in bars10_bgra.chunks_exact(4) {
            let (b, g, r) = (px[0], px[1], px[2]);
            if g > 200 && g > b && r > 120 {
                chartreuse_px += 1;
            }
            if b > 140 && b > r && g > 80 {
                cap_blue_px += 1;
            }
        }
        assert!(
            chartreuse_px > 3000,
            "BarsWmp10 expected chartreuse bars, got {chartreuse_px}"
        );
        assert!(
            cap_blue_px > 100,
            "BarsWmp10 expected WMP10 blue peak caps, got {cap_blue_px}"
        );

        // 4. BarsWmp9: vivid green (#89E116) + blue-violet caps (#6071BF)
        let mut bars9 = WmpBarsWavesEngine::new(WmpBarsPreset::BarsWmp9);
        for _ in 0..8 {
            bars9.step(1.0 / 30.0, true, &sl, &sr, &wl);
        }
        let (_, _, bars9_bgra) = bars9.surface_bgra();
        let bars9_green = bars9_bgra
            .chunks_exact(4)
            .filter(|px| px[2] == 0x89 && px[1] == 0xE1 && px[0] == 0x16)
            .count();
        let bars9_cap = bars9_bgra
            .chunks_exact(4)
            .filter(|px| px[2] == 0x60 && px[1] == 0x71 && px[0] == 0xBF)
            .count();
        assert!(bars9_green > 3000, "BarsWmp9 expected vivid green bars, got {bars9_green}");
        assert!(bars9_cap > 100, "BarsWmp9 expected blue-violet caps, got {bars9_cap}");

        // 5. ScopeWmp10: chartreuse neon oscilloscope core (#A4EB0C)
        let mut scope = WmpBarsWavesEngine::new(WmpBarsPreset::ScopeWmp10);
        for f in 0..4 {
            let (w_sig, _) = synthetic_waveform(f as f32 * 0.4);
            scope.step(1.0 / 30.0, true, &sl, &sr, &w_sig);
        }
        let (_, _, scope_bgra) = scope.surface_bgra();
        let scope_core = scope_bgra
            .chunks_exact(4)
            .filter(|px| px[2] == 0xA4 && px[1] == 0xEB && px[0] == 0x0C)
            .count();
        assert!(scope_core > 300, "ScopeWmp10 expected chartreuse core pixels, got {scope_core}");
    }

    #[test]
    fn bars_peak_hang_and_frame_rate_independence() {
        let loud = [0.85f32; 64];
        let zero = [0.0f32; 64];
        let wave = vec![0.0f32; 192];

        // Frame-rate independence: 0.4s at 30 Hz vs 60 Hz vs 120 Hz yields identical BGRA bytes.
        let mut e30 = WmpBarsWavesEngine::new(WmpBarsPreset::OceanMist);
        let mut e60 = WmpBarsWavesEngine::new(WmpBarsPreset::OceanMist);
        let mut e120 = WmpBarsWavesEngine::new(WmpBarsPreset::OceanMist);
        for _ in 0..12 {
            e30.step(1.0 / 30.0, true, &loud, &loud, &wave);
        }
        for _ in 0..24 {
            e60.step(1.0 / 60.0, true, &loud, &loud, &wave);
        }
        for _ in 0..48 {
            e120.step(1.0 / 120.0, true, &loud, &loud, &wave);
        }
        assert_eq!(e30.surface_bgra().2, e60.surface_bgra().2);
        assert_eq!(e30.surface_bgra().2, e120.surface_bgra().2);

        // Peak hang: after a spike, silence for 3 ticks drops bars while peak caps stay hung above them.
        let mut bars = WmpBarsWavesEngine::new(WmpBarsPreset::BarsWmp10);
        bars.step(1.0 / 30.0, true, &loud, &loud, &wave);
        let top_cap_y = |bgra: &[u8], w: u32, h: u32| -> Option<u32> {
            for y in 0..h {
                for x in 0..w {
                    let o = ((y * w + x) * 4) as usize;
                    if bgra[o + 2] == 0x36 && bgra[o + 1] == 0x6A && bgra[o] == 0xB3 {
                        return Some(y);
                    }
                }
            }
            None
        };
        let top_bar_y = |bgra: &[u8], w: u32, h: u32| -> Option<u32> {
            for y in 0..h {
                for x in 0..w {
                    let o = ((y * w + x) * 4) as usize;
                    if bgra[o + 2] == 0xA4 && bgra[o + 1] == 0xEB && bgra[o] == 0x0C {
                        return Some(y);
                    }
                }
            }
            None
        };
        let (w, h, b0) = bars.surface_bgra();
        let cap_y0 = top_cap_y(b0, w, h).expect("initial cap missing");
        let bar_y0 = top_bar_y(b0, w, h).expect("initial bar missing");
        assert!(cap_y0 < bar_y0, "peak cap must render strictly above bar");

        for _ in 0..3 {
            bars.step(1.0 / 30.0, false, &zero, &zero, &wave);
        }
        let (w, h, b3) = bars.surface_bgra();
        let cap_y3 = top_cap_y(b3, w, h).expect("hung cap missing");
        let bar_y3 = top_bar_y(b3, w, h).expect("falling bar missing");
        assert_eq!(cap_y3, cap_y0, "peak cap should hang during peak_hang_time");
        assert!(bar_y3 > bar_y0, "bar should fall while peak cap hangs");
    }

    #[test]
    fn alchemy_frame_rate_independence_and_bass_bounce_zoom() {
        let (spec, _) = synthetic_spectrum(0.5);
        let (wl, wr) = synthetic_waveform(0.5);

        // 0.3s at 30 Hz vs 60 Hz produces identical BGRA frame bytes.
        let mut a30 = WmpAlchemyEngine::new(WmpAlchemyPreset::SwirlSilk);
        let mut a60 = WmpAlchemyEngine::new(WmpAlchemyPreset::SwirlSilk);
        for _ in 0..9 {
            a30.step(1.0 / 30.0, true, &spec, &wl, &wr, 0.7, false);
        }
        for _ in 0..18 {
            a60.step(1.0 / 60.0, true, &spec, &wl, &wr, 0.7, false);
        }
        assert_eq!(a30.surface_bgra().2, a60.surface_bgra().2);

        // Beat trigger visibly alters rendered output (BassBounce zoom crop + AtomBalls bolt)
        // while keeping valid opaque BGRA pixels.
        let mut no_beat = WmpAlchemyEngine::new(WmpAlchemyPreset::Kaleidoscope);
        let mut with_beat = WmpAlchemyEngine::new(WmpAlchemyPreset::Kaleidoscope);
        for f in 0..5 {
            let (s, _) = synthetic_spectrum(f as f32 * 0.2);
            let (l, r) = synthetic_waveform(f as f32 * 0.2);
            no_beat.step(1.0 / 30.0, true, &s, &l, &r, 0.85, false);
            with_beat.step(1.0 / 30.0, true, &s, &l, &r, 0.85, f == 4);
        }
        let (bw, bh, beat_bgra) = with_beat.surface_bgra();
        let (non_black_beat, _) = count_non_black_and_verify_opaque(bw, bh, beat_bgra);
        assert!(non_black_beat > 1000);
        assert_ne!(
            no_beat.surface_bgra().2,
            beat_bgra,
            "beat_triggered should produce an observable BassBounce zoom crop in BGRA output"
        );
    }

    #[test]
    fn alchemy_all_presets_render_luminous_coverage_and_decay_cleanly() {
        let zero_spec = [0.0f32; 64];
        let zero_wave = vec![0.0f32; 192];

        for preset in WmpAlchemyPreset::ALL {
            assert!(!preset.label().is_empty());
            let mut engine = WmpAlchemyEngine::new(preset);
            assert_eq!(engine.preset(), preset);

            for frame in 0..20 {
                let phase = frame as f32 * 0.35;
                let (spec, _) = synthetic_spectrum(phase);
                let (wl, wr) = synthetic_waveform(phase);
                let beat = frame % 7 == 0;
                engine.step(1.0 / 30.0, true, &spec, &wl, &wr, 0.78, beat);
            }

            let (w, h, bgra) = engine.surface_bgra();
            let total_px = (w as usize) * (h as usize);
            let (non_black_live, luma_live) = count_non_black_and_verify_opaque(w, h, bgra);
            let coverage = non_black_live as f32 / total_px as f32;
            assert!(
                coverage > 0.05,
                "Alchemy preset {preset:?} coverage {:.2}% <= 5%",
                coverage * 100.0
            );

            // Smooth decay on silence
            for _ in 0..80 {
                engine.step(1.0 / 30.0, false, &zero_spec, &zero_wave, &zero_wave, 0.0, false);
            }
            let (w2, h2, bgra_silent) = engine.surface_bgra();
            let (_, luma_silent) = count_non_black_and_verify_opaque(w2, h2, bgra_silent);
            assert!(
                luma_silent < luma_live / 10,
                "Alchemy preset {preset:?} did not decay smoothly on silence: live={luma_live}, silent={luma_silent}"
            );
        }
    }

    #[test]
    fn engines_handle_edge_inputs_preset_cycling_and_resize() {
        let nan_spec = [f32::NAN; 64];
        let mut bars = WmpBarsWavesEngine::new(WmpBarsPreset::OceanMist);
        bars.ensure_size(50, 9999);
        let (w, h, bgra) = bars.surface_bgra();
        assert_eq!((w, h), (MIN_BARS_W, MAX_BARS_H));
        assert_eq!(bgra.len(), (w as usize) * (h as usize) * 4);
        bars.step(f32::NAN, true, &nan_spec, &nan_spec, &[]);
        bars.step(1.0, true, &nan_spec, &nan_spec, &[]);
        let next = bars.cycle_preset();
        assert_eq!(next, WmpBarsPreset::FireStorm);

        let mut alchemy = WmpAlchemyEngine::new(WmpAlchemyPreset::Random);
        alchemy.step(f32::INFINITY, true, &nan_spec, &[], &[], f32::NAN, true);
        alchemy.step(0.1, true, &nan_spec, &[], &[], -5.0, true);
        let (aw, ah, abgra) = alchemy.surface_bgra();
        count_non_black_and_verify_opaque(aw, ah, abgra);
        assert_eq!(alchemy.cycle_preset(), WmpAlchemyPreset::SwirlSilk);
    }
}
