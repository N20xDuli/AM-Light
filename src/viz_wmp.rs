//! Authentic Windows XP Windows Media Player 9/10 pixel-buffer visualizers.
//!
//! Renders top-down premultiplied BGRA buffers (`[B, G, R, 255]`) ready for
//! `D2DRenderer::draw_bgra_surface`, using only `std`:
//! - [`WmpBarsWavesEngine`]: High-resolution crisp WMP 9/10 "Bars and Waves"
//!   (Ocean Mist, Fire Storm, Bars WMP10, Bars WMP9, Scope WMP10).
//! - [`WmpAlchemyEngine`]: Crisp 720x450 WMP 9/10 "Alchemy" feedback warp +
//!   sharpen-preserving silk trails + 1px anti-aliased harmonic beams
//!   (Random, SwirlSilk, Kaleidoscope, CombRibbon).

use std::f32::consts::{FRAC_PI_2, PI, TAU};

/// Fixed WMP TimedLevel simulation cadence (30 Hz) so bar falloff, 16-frame
/// trails, warp speed, and beam rotation match across 60/120/144 Hz monitors.
const WMP_TICK_DT: f32 = 1.0 / 30.0;

/// Maximum dt accepted per `step()` call to avoid burst stalls after sleep.
const MAX_STEP_DT: f32 = 0.25;

/// Default WMP Bars and Waves internal pixel surface size (crisp 16:9 HD).
const DEFAULT_BARS_W: u32 = 960;
const DEFAULT_BARS_H: u32 = 540;
const MIN_BARS_W: u32 = 320;
const MAX_BARS_W: u32 = 1280;
const MIN_BARS_H: u32 = 180;
const MAX_BARS_H: u32 = 720;

/// Fixed WMP Alchemy internal pixel surface size (324,000 crisp pixels).
const ALCHEMY_W: u32 = 720;
const ALCHEMY_H: u32 = 450;
const ALCHEMY_PIXELS: usize = (ALCHEMY_W as usize) * (ALCHEMY_H as usize);

const BG_BLACK: u32 = 0x0000_0000;

/// Curated analogous WMP XP Alchemy harmonies (`primary`, `secondary`, `highlight`).
/// Keeps every beam and trail cohesive and refined without clashing neon hues.
#[derive(Clone, Copy, Debug)]
struct AlchemyHarmony {
    primary: u32,
    secondary: u32,
    highlight: u32,
}

impl AlchemyHarmony {
    #[inline]
    fn sample_primary_side(&self, rng: &mut WmpRng) -> u32 {
        let t = rng.range_f32(0.0, 0.42);
        lerp_rgb(self.primary, self.secondary, t)
    }

    #[inline]
    fn sample_secondary_side(&self, rng: &mut WmpRng) -> u32 {
        if rng.chance(1, 3) {
            let t = rng.range_f32(0.15, 0.70);
            lerp_rgb(self.secondary, self.highlight, t)
        } else {
            let t = rng.range_f32(0.58, 1.0);
            lerp_rgb(self.primary, self.secondary, t)
        }
    }

    #[inline]
    fn sample_any(&self, rng: &mut WmpRng) -> u32 {
        match rng.range_i32(0, 4) {
            0 | 1 => self.sample_primary_side(rng),
            2 | 3 => self.sample_secondary_side(rng),
            _ => lerp_rgb(self.secondary, self.highlight, rng.range_f32(0.35, 0.85)),
        }
    }
}

const ALCHEMY_HARMONIES: [AlchemyHarmony; 6] = [
    // 1. Midnight Sapphire & Ice Cyan
    AlchemyHarmony {
        primary: 0x001B_5CFF,
        secondary: 0x0000_C8FF,
        highlight: 0x00C6_F0FF,
    },
    // 2. Twilight Violet & Silver Rose
    AlchemyHarmony {
        primary: 0x007B_3FE4,
        secondary: 0x00D1_54B8,
        highlight: 0x00F2_D6FF,
    },
    // 3. Deep Emerald & Aqua Mist
    AlchemyHarmony {
        primary: 0x000E_A874,
        secondary: 0x0026_D8E8,
        highlight: 0x00CC_FFF6,
    },
    // 4. Cobalt Indigo & Warm Gold
    AlchemyHarmony {
        primary: 0x003A_5BFF,
        secondary: 0x00F0_9C2B,
        highlight: 0x00FF_E8B3,
    },
    // 5. Arctic Blue & Soft Periwinkle
    AlchemyHarmony {
        primary: 0x002B_86FF,
        secondary: 0x007E_9BFF,
        highlight: 0x00E4_EEFF,
    },
    // 6. Deep Crimson & Amber Silk
    AlchemyHarmony {
        primary: 0x00C4_2858,
        secondary: 0x00F0_783C,
        highlight: 0x00FF_D8C2,
    },
];

// -----------------------------------------------------------------------------
// Shared deterministic PRNG and pixel helpers
// -----------------------------------------------------------------------------

/// Lightweight deterministic xorshift64* PRNG with zero external deps.
#[derive(Clone, Copy, Debug)]
struct WmpRng {
    state: u64,
}

impl WmpRng {
    const fn new(seed: u64) -> Self {
        Self {
            state: if seed == 0 {
                0x9E37_79B9_7F4A_7C15
            } else {
                seed
            },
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

/// Fast Q8 integer channel interpolation (`t_q8` in `0..=256`).
#[inline]
fn lerp_rgb_q8(c0: u32, c1: u32, t_q8: u32) -> u32 {
    let t = t_q8.min(256);
    let inv = 256 - t;
    let r = (((c0 >> 16) & 0xFF) * inv + ((c1 >> 16) & 0xFF) * t + 128) >> 8;
    let g = (((c0 >> 8) & 0xFF) * inv + ((c1 >> 8) & 0xFF) * t + 128) >> 8;
    let b = ((c0 & 0xFF) * inv + (c1 & 0xFF) * t + 128) >> 8;
    (r.min(255) << 16) | (g.min(255) << 8) | b.min(255)
}

#[inline]
fn scale_rgb(color: u32, scale: f32) -> u32 {
    let s = scale.clamp(0.0, 1.0);
    let r = (((color >> 16) & 0xFF) as f32 * s + 0.5) as u32;
    let g = (((color >> 8) & 0xFF) as f32 * s + 0.5) as u32;
    let b = ((color & 0xFF) as f32 * s + 0.5) as u32;
    (r.min(255) << 16) | (g.min(255) << 8) | b.min(255)
}

#[inline]
fn max_blend_rgb(dst: u32, src: u32) -> u32 {
    let r = ((dst >> 16) & 0xFF).max((src >> 16) & 0xFF);
    let g = ((dst >> 8) & 0xFF).max((src >> 8) & 0xFF);
    let b = (dst & 0xFF).max(src & 0xFF);
    (r << 16) | (g << 8) | b
}

/// Multiplicative phosphor decay by `factor_q8 / 256` (strictly reaches 0).
#[inline]
fn fade_rgb_mul_q8(color: u32, factor_q8: u32) -> u32 {
    let r = (((color >> 16) & 0xFF) * factor_q8) >> 8;
    let g = (((color >> 8) & 0xFF) * factor_q8) >> 8;
    let b = ((color & 0xFF) * factor_q8) >> 8;
    (r << 16) | (g << 8) | b
}

/// Packs `0x00RRGGBB` pixels into top-down premultiplied BGRA bytes (`[B, G, R, 255]`).
fn pack_rgb_to_bgra(rgb: &[u32], bgra_out: &mut [u8]) {
    for (&px, chunk) in rgb.iter().zip(bgra_out.chunks_exact_mut(4)) {
        chunk.copy_from_slice(&(px | 0xFF00_0000).to_le_bytes());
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

/// Samples a slice of `f32` audio values at normalized position `u` in `[0.0, 1.0]`
/// using smooth Catmull-Rom cubic interpolation to keep 960px waveforms kink-free.
#[inline]
fn sample_wave_smooth(wave: &[f32], u: f32) -> f32 {
    let len = wave.len();
    if len == 0 {
        return 0.0;
    }
    if len == 1 {
        return sanitize_wave(wave[0]);
    }
    let pos = u.clamp(0.0, 1.0) * (len - 1) as f32;
    let i1 = (pos as usize).min(len - 1);
    let i0 = i1.saturating_sub(1);
    let i2 = (i1 + 1).min(len - 1);
    let i3 = (i1 + 2).min(len - 1);
    let t = pos - i1 as f32;

    let y0 = sanitize_wave(wave[i0]);
    let y1 = sanitize_wave(wave[i1]);
    let y2 = sanitize_wave(wave[i2]);
    let y3 = sanitize_wave(wave[i3]);

    let t2 = t * t;
    let t3 = t2 * t;
    let v = 0.5
        * ((2.0 * y1)
            + (-y0 + y2) * t
            + (2.0 * y0 - 5.0 * y1 + 4.0 * y2 - y3) * t2
            + (-y0 + 3.0 * y1 - 3.0 * y2 + y3) * t3);
    v.clamp(-1.0, 1.0)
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

/// Clips a floating-point segment against `[lo_x, hi_x] x [lo_y, hi_y]` via
/// Cohen-Sutherland so Xiaolin Wu line rasterization stays in-bounds.
fn clip_segment_f32(
    mut x0: f32,
    mut y0: f32,
    mut x1: f32,
    mut y1: f32,
    lo_x: f32,
    lo_y: f32,
    hi_x: f32,
    hi_y: f32,
) -> Option<(f32, f32, f32, f32)> {
    let outcode = |x: f32, y: f32| -> u8 {
        let mut c = 0u8;
        if x < lo_x {
            c |= 1;
        } else if x > hi_x {
            c |= 2;
        }
        if y < lo_y {
            c |= 4;
        } else if y > hi_y {
            c |= 8;
        }
        c
    };

    let mut c0 = outcode(x0, y0);
    let mut c1 = outcode(x1, y1);
    for _ in 0..8 {
        if (c0 | c1) == 0 {
            return Some((x0, y0, x1, y1));
        }
        if (c0 & c1) != 0 {
            return None;
        }
        let c_out = if c0 != 0 { c0 } else { c1 };
        let dx = x1 - x0;
        let dy = y1 - y0;
        let (nx, ny) = if (c_out & 8) != 0 {
            if dy.abs() < 1e-6 {
                return None;
            }
            (x0 + dx * ((hi_y - y0) / dy), hi_y)
        } else if (c_out & 4) != 0 {
            if dy.abs() < 1e-6 {
                return None;
            }
            (x0 + dx * ((lo_y - y0) / dy), lo_y)
        } else if (c_out & 2) != 0 {
            if dx.abs() < 1e-6 {
                return None;
            }
            (hi_x, y0 + dy * ((hi_x - x0) / dx))
        } else {
            if dx.abs() < 1e-6 {
                return None;
            }
            (lo_x, y0 + dy * ((lo_x - x0) / dx))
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
    None
}

/// Razor-thin 1px Xiaolin Wu anti-aliased line rasterizer with alpha blending
/// (`lerp_rgb`) for cohesive multi-hue Alchemy filaments.
fn draw_aa_line_blend(
    surf: &mut [u32],
    w: usize,
    h: usize,
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
    col: u32,
    alpha: f32,
) {
    let Some((mut x0, mut y0, mut x1, mut y1)) =
        clip_segment_f32(x0, y0, x1, y1, 1.0, 1.0, (w - 2) as f32, (h - 2) as f32)
    else {
        return;
    };

    let alpha = alpha.clamp(0.0, 1.0);
    if alpha <= 0.001 {
        return;
    }

    let plot = |buf: &mut [u32], px: i32, py: i32, cov: f32| {
        if px >= 1 && py >= 1 && (px as usize) < w - 1 && (py as usize) < h - 1 {
            let a = (cov.clamp(0.0, 1.0) * alpha).clamp(0.0, 1.0);
            let q = (a * 256.0 + 0.5) as u32;
            if q > 0 {
                let idx = (py as usize) * w + (px as usize);
                buf[idx] = lerp_rgb_q8(buf[idx], col, q);
            }
        }
    };

    let steep = (y1 - y0).abs() > (x1 - x0).abs();
    if steep {
        std::mem::swap(&mut x0, &mut y0);
        std::mem::swap(&mut x1, &mut y1);
    }
    if x0 > x1 {
        std::mem::swap(&mut x0, &mut x1);
        std::mem::swap(&mut y0, &mut y1);
    }

    let dx = x1 - x0;
    let dy = y1 - y0;
    let grad = if dx.abs() < 1e-5 { 0.0 } else { dy / dx };

    let x_start = x0.round() as i32;
    let x_end = x1.round() as i32;
    let mut intery = y0 + grad * (x_start as f32 - x0);

    for x in x_start..=x_end {
        let iy = intery.floor() as i32;
        let f = (intery - iy as f32).clamp(0.0, 1.0);
        // sRGB-lifted coverage avoids dimmed beading on shallow/diagonal 1px lines.
        let c0 = (1.0 - f).powf(0.68);
        let c1 = f.powf(0.68);
        if steep {
            plot(surf, iy, x, c0);
            plot(surf, iy + 1, x, c1);
        } else {
            plot(surf, x, iy, c0);
            plot(surf, x, iy + 1, c1);
        }
        intery += grad;
    }
}

/// Razor-thin 1px Xiaolin Wu anti-aliased CRT beam with subtle 1px outer glow
/// using `max_blend_rgb` so phosphor persistence and outer glow never dim the core.
fn draw_aa_scope_segment(
    surf: &mut [u32],
    w: usize,
    h: usize,
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
    core_col: u32,
    glow_col: u32,
) {
    let Some((mut x0, mut y0, mut x1, mut y1)) =
        clip_segment_f32(x0, y0, x1, y1, 0.0, 1.0, (w - 1) as f32, (h - 2) as f32)
    else {
        return;
    };

    let plot_max = |buf: &mut [u32], px: i32, py: i32, c: u32| {
        if px >= 0 && py >= 0 && (px as usize) < w && (py as usize) < h {
            let idx = (py as usize) * w + (px as usize);
            buf[idx] = max_blend_rgb(buf[idx], c);
        }
    };

    let steep = (y1 - y0).abs() > (x1 - x0).abs();
    if steep {
        std::mem::swap(&mut x0, &mut y0);
        std::mem::swap(&mut x1, &mut y1);
    }
    if x0 > x1 {
        std::mem::swap(&mut x0, &mut x1);
        std::mem::swap(&mut y0, &mut y1);
    }

    let dx = x1 - x0;
    let dy = y1 - y0;
    let grad = if dx.abs() < 1e-5 { 0.0 } else { dy / dx };

    let x_start = x0.round() as i32;
    let x_end = x1.round() as i32;
    let mut intery = y0 + grad * (x_start as f32 - x0);

    for x in x_start..=x_end {
        let iy = intery.floor() as i32;
        let f = (intery - iy as f32).clamp(0.0, 1.0);
        let c0 = scale_rgb(core_col, (1.0 - f).powf(0.58));
        let c1 = scale_rgb(core_col, f.powf(0.58));
        let g0 = scale_rgb(glow_col, (1.0 - f * 0.5).clamp(0.35, 1.0));
        let g1 = scale_rgb(glow_col, (0.5 + f * 0.5).clamp(0.35, 1.0));
        if steep {
            plot_max(surf, iy - 1, x, g0);
            plot_max(surf, iy + 2, x, g1);
            plot_max(surf, iy, x, c0);
            plot_max(surf, iy + 1, x, c1);
        } else {
            plot_max(surf, x, iy - 1, g0);
            plot_max(surf, x, iy + 2, g1);
            plot_max(surf, x, iy, c0);
            plot_max(surf, x, iy + 1, c1);
        }
        intery += grad;
    }
}

// =============================================================================
// 1. Authentic WMP 9/10 "Bars and Waves"
// =============================================================================

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WmpBarsPreset {
    /// WMP XP Ocean Mist: 1px dense hairline columns with deep navy -> cobalt ->
    /// cyan mist vertical gradient, delicate #E8F7FF 1px peaks, and 16-frame mist trail.
    OceanMist,
    /// WMP XP Fire Storm: 1px dense hairline columns with crimson-ember -> scarlet ->
    /// amber -> pale-gold tips and upward-drifting 16-frame flame trail.
    FireStorm,
    /// WMP 10 Bars: sleek slender emerald-to-chartreuse bars (#4E8F06 -> #A4EB0C)
    /// + crisp 2px #6BA2E8 peak caps with 4-frame hang and gravity drop.
    BarsWmp10,
    /// WMP 9 Bars: sleek slender emerald-to-vivid-green bars (#3E7E08 -> #89E116)
    /// + crisp 2px #7C92DF peak caps with 4-frame hang and gravity drop.
    BarsWmp9,
    /// WMP 10 Scope: razor-thin 1px Xiaolin Wu anti-aliased #A4EB0C waveform
    /// with 1px #265808 outer glow and fast CRT phosphor fade on black.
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
                mode: BarsDisplayMode::DenseTrail(DensePaletteKind::OceanMist),
                level_base_color: 0x0004_1448,
                level_color: 0x0038_B6FF,
                peak_color: 0x00E8_F7FF,
                fade_rate: 22,
                trail_shift_base: 0,
                level_fallback_speed: 4.2,
                peak_hang_time: 3,
                peak_fallback_speed: 1.0,
                peak_fallback_accel: 0.22,
            },
            Self::FireStorm => BarsPresetSpec {
                mode: BarsDisplayMode::DenseTrail(DensePaletteKind::FireStorm),
                level_base_color: 0x003D_0800,
                level_color: 0x00FF_A81A,
                peak_color: 0x00FF_E48C,
                fade_rate: 18,
                trail_shift_base: 2,
                level_fallback_speed: 4.2,
                peak_hang_time: 3,
                peak_fallback_speed: 1.0,
                peak_fallback_accel: 0.22,
            },
            Self::BarsWmp10 => BarsPresetSpec {
                mode: BarsDisplayMode::DiscreteBars,
                level_base_color: 0x004E_8F06,
                level_color: 0x00A4_EB0C,
                peak_color: 0x006B_A2E8,
                fade_rate: 0,
                trail_shift_base: 0,
                level_fallback_speed: 4.0,
                peak_hang_time: 4,
                peak_fallback_speed: 1.0,
                peak_fallback_accel: 0.2,
            },
            Self::BarsWmp9 => BarsPresetSpec {
                mode: BarsDisplayMode::DiscreteBars,
                level_base_color: 0x003E_7E08,
                level_color: 0x0089_E116,
                peak_color: 0x007C_92DF,
                fade_rate: 0,
                trail_shift_base: 0,
                level_fallback_speed: 4.0,
                peak_hang_time: 4,
                peak_fallback_speed: 1.0,
                peak_fallback_accel: 0.2,
            },
            Self::ScopeWmp10 => BarsPresetSpec {
                mode: BarsDisplayMode::Scope,
                level_base_color: 0x0026_5808,
                level_color: 0x00A4_EB0C,
                peak_color: 0x000C_180A,
                fade_rate: 159, // Q8 multiplier ~ 0.62 per 30 Hz step
                trail_shift_base: 0,
                level_fallback_speed: 4.0,
                peak_hang_time: 4,
                peak_fallback_speed: 1.0,
                peak_fallback_accel: 0.2,
            },
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DensePaletteKind {
    OceanMist,
    FireStorm,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BarsDisplayMode {
    DenseTrail(DensePaletteKind),
    DiscreteBars,
    Scope,
}

#[derive(Clone, Copy, Debug)]
struct BarsPresetSpec {
    mode: BarsDisplayMode,
    level_base_color: u32,
    level_color: u32,
    peak_color: u32,
    fade_rate: u32,
    /// Upward height shift (at 540p) applied to older trail entries per 30 Hz tick.
    trail_shift_base: i32,
    /// Base falloff speed normalized to 300px height (auto-scaled with viewport height).
    level_fallback_speed: f32,
    peak_hang_time: i32,
    peak_fallback_speed: f32,
    peak_fallback_accel: f32,
}

/// Evaluates the live 1px vertical gradient for dense-trail presets (`t` in `[0.0, 1.0]`
/// from bottom of column to crest).
#[inline]
fn eval_dense_live_gradient(kind: DensePaletteKind, t: f32) -> u32 {
    let t = t.clamp(0.0, 1.0);
    match kind {
        DensePaletteKind::OceanMist => {
            // Deep velvet navy (#041448) -> electric cobalt (#0C4BF0) -> translucent cyan mist (#38B6FF)
            if t < 0.56 {
                lerp_rgb(0x0004_1448, 0x000C_4BF0, t / 0.56)
            } else {
                lerp_rgb(0x000C_4BF0, 0x0038_B6FF, (t - 0.56) / 0.44)
            }
        }
        DensePaletteKind::FireStorm => {
            // Deep crimson-ember (#3D0800) -> fiery scarlet-orange (#E84C0C) -> bright amber (#FFA81A) -> pale-gold tip (#FFE48C)
            if t < 0.42 {
                lerp_rgb(0x003D_0800, 0x00C8_2A04, t / 0.42)
            } else if t < 0.78 {
                lerp_rgb(0x00C8_2A04, 0x00E8_4C0C, (t - 0.42) / 0.36)
            } else if t < 0.96 {
                lerp_rgb(0x00E8_4C0C, 0x00FF_A81A, (t - 0.78) / 0.18)
            } else {
                lerp_rgb(0x00FF_A81A, 0x00FF_E48C, (t - 0.96) / 0.04)
            }
        }
    }
}

pub struct WmpBarsWavesEngine {
    preset: WmpBarsPreset,
    width: u32,
    height: u32,
    pixels_rgb: Vec<u32>,
    bgra_out: Vec<u8>,

    // Per-column WMP Bars state machine (sized to `width`, zero step() allocations)
    level_val: Vec<i32>,
    level_speed: Vec<f32>,
    peak_val: Vec<i32>,
    peak_speed: Vec<f32>,
    peak_hang: Vec<i32>,

    // 16-frame ring history: (width * 2) rows x 16 slots, -1 = empty
    history: Vec<i32>,
    trail_head: usize,
    trail_rows: usize,
    // Precomputed 16-step fade palettes & 256-entry vertical live gradient LUT
    live_grad_lut: [u32; 256],
    level_trail: [u32; 16],
    peak_trail: [u32; 16],

    accum_dt: f32,
    rng: WmpRng,
}

impl WmpBarsWavesEngine {
    pub fn new(preset: WmpBarsPreset) -> Self {
        let width = DEFAULT_BARS_W;
        let height = DEFAULT_BARS_H;
        let wu = width as usize;
        let px_count = wu * (height as usize);
        let mut bgra_out = vec![0u8; px_count * 4];
        clear_bgra_black(&mut bgra_out);

        let mut engine = Self {
            preset,
            width,
            height,
            pixels_rgb: vec![BG_BLACK; px_count],
            bgra_out,
            level_val: vec![0; wu],
            level_speed: vec![0.0; wu],
            peak_val: vec![0; wu],
            peak_speed: vec![0.0; wu],
            peak_hang: vec![0; wu],
            history: vec![-1; wu * 2 * 16],
            trail_head: 0,
            trail_rows: 0,
            live_grad_lut: [BG_BLACK; 256],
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
        let wu = w as usize;
        let px_count = wu * (h as usize);
        self.pixels_rgb.resize(px_count, BG_BLACK);
        self.bgra_out.resize(px_count * 4, 0);
        self.level_val.resize(wu, 0);
        self.level_speed.resize(wu, 0.0);
        self.peak_val.resize(wu, 0);
        self.peak_speed.resize(wu, 0.0);
        self.peak_hang.resize(wu, 0);
        self.history.resize(wu * 2 * 16, -1);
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
        match spec.mode {
            BarsDisplayMode::DenseTrail(kind) => {
                for i in 0..256 {
                    let t = i as f32 / 255.0;
                    self.live_grad_lut[i] = eval_dense_live_gradient(kind, t);
                }
                match kind {
                    DensePaletteKind::OceanMist => {
                        // Crest mist (#38B6FF) and 1px ice-white peak (#E8F7FF) stepping cleanly
                        // down by fade_rate = 22 per tick into velvet cobalt -> midnight -> black.
                        let mut lc = 0x0038_B6FF;
                        let mut pc = spec.peak_color;
                        for k in 0..16 {
                            self.level_trail[k] = lc;
                            self.peak_trail[k] = pc;
                            lc = step_toward_rgb(lc, BG_BLACK, spec.fade_rate);
                            pc = step_toward_rgb(pc, BG_BLACK, spec.fade_rate);
                        }
                    }
                    DensePaletteKind::FireStorm => {
                        // Rising flame wisps cool smoothly: amber -> scarlet -> deep crimson -> black.
                        for k in 0..16 {
                            let step = k as u32;
                            let cool = (k as f32 / 9.0).clamp(0.0, 1.0);
                            let base_trail = lerp_rgb(0x00FF_A81A, 0x00C8_2A04, cool);
                            self.level_trail[k] =
                                step_toward_rgb(base_trail, BG_BLACK, step * spec.fade_rate);

                            let peak_cool = (k as f32 / 8.0).clamp(0.0, 1.0);
                            let base_peak = if k == 0 {
                                0x00FF_E48C
                            } else if k <= 3 {
                                lerp_rgb(0x00FF_E48C, 0x00FF_9616, k as f32 / 3.0)
                            } else {
                                lerp_rgb(0x00FF_8412, 0x00B8_1C00, peak_cool)
                            };
                            self.peak_trail[k] =
                                step_toward_rgb(base_peak, BG_BLACK, step * spec.fade_rate);
                        }
                    }
                }
            }
            BarsDisplayMode::DiscreteBars => {
                for i in 0..256 {
                    let t = i as f32 / 255.0;
                    self.live_grad_lut[i] = lerp_rgb(spec.level_base_color, spec.level_color, t);
                }
                self.level_trail.fill(spec.level_color);
                self.peak_trail.fill(spec.peak_color);
            }
            BarsDisplayMode::Scope => {
                self.live_grad_lut.fill(spec.level_color);
                self.level_trail.fill(spec.level_color);
                self.peak_trail.fill(spec.peak_color);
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
            BarsDisplayMode::DenseTrail(_) => {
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
    fn height_scale_ratio(&self) -> f32 {
        (self.height as f32 / 300.0).max(0.5)
    }

    #[inline]
    fn level_fall(&mut self, new_value: i32, i: usize, spec: BarsPresetSpec) -> i32 {
        let cur = self.level_val[i];
        let speed_base = (spec.level_fallback_speed * self.height_scale_ratio()).max(1.0);
        if new_value > cur {
            self.level_val[i] = new_value;
            self.level_speed[i] = speed_base;
            return new_value;
        }
        let s = self.level_speed[i].max(speed_base);
        self.level_val[i] = (cur - (s.round() as i32).max(1)).max(0);
        cur.max(0)
    }

    #[inline]
    fn peak_update(&mut self, level: i32, i: usize, spec: BarsPresetSpec) -> i32 {
        let cur = self.peak_val[i];
        let h_ratio = self.height_scale_ratio();
        if cur < level {
            self.peak_val[i] = level;
            if level >= 1 {
                self.peak_speed[i] = (spec.peak_fallback_speed * h_ratio).max(1.0);
                self.peak_hang[i] = 0;
            } else {
                self.peak_speed[i] = 0.0;
            }
            return level;
        }
        if self.peak_hang[i] > spec.peak_hang_time {
            let s = self.peak_speed[i];
            self.peak_val[i] = (cur - (s.round() as i32).max(1)).max(0);
            self.peak_speed[i] = (s + spec.peak_fallback_accel * h_ratio).min(96.0);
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

        // Scale upward flame drift proportionally: 2px at 540p, 1px at smaller heights.
        let trail_shift = if spec.trail_shift_base > 0 {
            ((spec.trail_shift_base as f32 * h as f32) / 540.0)
                .round()
                .clamp(1.0, 2.0) as i32
        } else {
            0
        };

        // Advance 16-frame ring buffer backward (exact WMP FadeStep cadence).
        if trail_shift != 0 {
            let active_entries = (self.trail_rows * 16).min(self.history.len());
            for v in &mut self.history[..active_entries] {
                if *v > 0 && *v < h {
                    let shifted = *v + trail_shift;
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

        // Subtle ±2..3 px micro-shimmer keeps curves silky smooth rather than noisy static.
        let jitter_amp = ((2.0 * h as f32) / 540.0).round().clamp(1.0, 3.0) as i32;
        let denom = w.saturating_sub(1).max(1) as f32;
        // Cap live bar height at ~76% so generous clean black headroom remains above.
        let h_cap = ((h - 2).max(1) as f32 * 0.76).max(1.0);
        let h_cap_i = (h_cap.round() as i32).min(h - 2);

        for x in 0..w {
            let (raw_l, raw_r) = if active {
                let u = x as f32 / denom;
                let sl = sample_spec64_smooth(spec_l_64, u);
                let sr = sample_spec64_smooth(spec_r_64, u);
                let mut h0 = (sl * h_cap).round() as i32;
                let mut h1 = (sr * h_cap).round() as i32;
                if h0 > 4 {
                    h0 = (h0 + self.rng.range_i32(-jitter_amp, jitter_amp)).max(0);
                }
                if h1 > 4 {
                    h1 = (h1 + self.rng.range_i32(-jitter_amp, jitter_amp)).max(0);
                }
                (h0, h1)
            } else {
                (0, 0)
            };

            // WMP louder-channel-wins rule
            let target_h = raw_l.max(raw_r).min(h_cap_i);
            let lv = self.level_fall(target_h, x, spec);
            let pk = self.peak_update(lv, x, spec);

            let drawn_top = self.draw_level_column_trail(2 * x, x, lv, h_cap);
            self.draw_peak_column_trail(2 * x + 1, x, pk, drawn_top);
        }
    }

    fn draw_level_column_trail(&mut self, row: usize, x: usize, level: i32, h_cap: f32) -> i32 {
        let w = self.width as usize;
        let h = self.height as i32;
        let base = row * 16;
        let top = if level > 0 { level.min(h - 2) } else { -1 };
        self.history[base + self.trail_head] = top;

        let mut drawn_to = 0i32;
        let mut pos = self.trail_head;
        for k in 0..16 {
            let trail_col = self.level_trail[k];
            if trail_col == BG_BLACK {
                break;
            }
            let v = self.history[base + pos];
            if v > 0 && v >= drawn_to {
                let y1 = (h - v).clamp(0, h - 1) as usize;
                let y2 = (h - drawn_to.max(1)).clamp(0, h - 1) as usize;
                if y1 <= y2 {
                    if k == 0 {
                        // Crisp vertical aquatic/flame gradient along the live 1px column.
                        let inv_v = 1.0 / (v.max(1) as f32);
                        let inv_cap = 1.0 / h_cap.max(1.0);
                        let is_fire = matches!(
                            self.preset,
                            WmpBarsPreset::FireStorm
                        );
                        for y in y1..=y2 {
                            if is_fire && y == y1 && v >= 8 {
                                // Crisp 1px pale-gold tip (#FFE48C) crowning each flame column.
                                self.pixels_rgb[y * w + x] = 0x00FF_E48C;
                                continue;
                            }
                            let h_px = (h - y as i32) as f32;
                            let t_local = (h_px * inv_v).clamp(0.0, 1.0);
                            let t_global = (h_px * inv_cap).clamp(0.0, 1.0);
                            let t = (t_local * 0.78 + t_global * 0.22).clamp(0.0, 1.0);
                            let lut_i = (t * 255.0 + 0.5) as usize;
                            self.pixels_rgb[y * w + x] = self.live_grad_lut[lut_i.min(255)];
                        }
                    } else {
                        // Older receding/rising 16-frame mist or flame trail slices.
                        for y in y1..=y2 {
                            self.pixels_rgb[y * w + x] = trail_col;
                        }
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

        // Clean 56-64 slender bars: at 960px -> 64 bars of 11px width with 3px black gaps.
        let margin = (w / 40).clamp(4, 24);
        let usable = (w - 2 * margin).max(64);
        let spacing = if w >= 640 {
            3i32
        } else if w >= 420 {
            2i32
        } else {
            1i32
        };
        let target_bars = 64i32;
        let raw_pitch = (usable + spacing) / target_bars;
        let (n_bars, bar_w) = if raw_pitch >= spacing + 3 {
            let bw = (raw_pitch - spacing).clamp(3, 14);
            (target_bars as usize, bw)
        } else {
            let bw = 3i32;
            let pitch = bw + spacing;
            let fit = ((usable + spacing) / pitch).clamp(16, 64) as usize;
            (fit, bw)
        };
        let pitch = bar_w + spacing;
        let total_w = (n_bars as i32) * pitch - spacing;
        let xoff = ((w - total_w) / 2).max(0);
        let h_scale = (h - 14).max(1) as f32 * 0.80;
        let denom = n_bars.saturating_sub(1).max(1) as f32;

        for i in 0..n_bars {
            let target_h = if active {
                let u = i as f32 / denom;
                let sl = sample_spec64_smooth(spec_l_64, u);
                let sr = sample_spec64_smooth(spec_r_64, u);
                (sl.max(sr) * h_scale).round() as i32
            } else {
                0
            };

            let lv = self.level_fall(target_h.min(h - 8), i, spec);
            let pk = self.peak_update(lv, i, spec);

            let x1 = xoff + (i as i32) * pitch;
            let x2 = (x1 + bar_w - 1).min(w - 1);

            let bar_top = lv.clamp(0, h - 6);
            if bar_top > 0 {
                let y1 = (h - bar_top).clamp(0, h - 1);
                self.fill_rect_vertical_lut(x1, y1, x2, h - 1);
            }

            if pk > 0 {
                // Crisp 2px peak cap strictly above the bar top (with 1px clean black separation).
                let cap_h = pk.max(bar_top).clamp(1, h - 5);
                let y_bot = (h - cap_h - 2).clamp(1, h - 1);
                let y_top = (y_bot - 1).max(0);
                self.fill_rect(x1, y_top, x2, y_bot, spec.peak_color);
            }
        }
    }

    fn step_scope(&mut self, spec: BarsPresetSpec, active: bool, wave_l: &[f32]) {
        // Fast vintage CRT phosphor fade (* 0.62 per 30 Hz step -> clean zero convergence).
        let fade_q8 = spec.fade_rate;
        for px in &mut self.pixels_rgb {
            if *px != BG_BLACK {
                *px = fade_rgb_mul_q8(*px, fade_q8);
            }
        }

        if !active {
            return;
        }

        let w = self.width as usize;
        let h = self.height as usize;
        let yc_row = h / 2;

        // Ultra-faint center hairline (#0C180A) during active playback.
        let baseline_col = spec.peak_color;
        let row_off = yc_row * w;
        for x in 0..w {
            self.pixels_rgb[row_off + x] =
                max_blend_rgb(self.pixels_rgb[row_off + x], baseline_col);
        }

        let yc = (h as f32) * 0.5;
        let amp = (h as f32) * 0.38;
        let glow_col = spec.level_base_color;
        let core_col = spec.level_color;
        let denom = w.saturating_sub(1).max(1) as f32;

        let mut y_prev = (yc - sample_wave_smooth(wave_l, 0.0) * amp).clamp(2.0, (h - 3) as f32);

        for x in 1..w {
            let u = x as f32 / denom;
            let s = sample_wave_smooth(wave_l, u);
            let y = (yc - s * amp).clamp(2.0, (h - 3) as f32);
            draw_aa_scope_segment(
                &mut self.pixels_rgb,
                w,
                h,
                (x - 1) as f32,
                y_prev,
                x as f32,
                y,
                core_col,
                glow_col,
            );
            y_prev = y;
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

    /// Fills a vertical bar with subtle emerald-to-chartreuse brightness using `live_grad_lut`.
    #[inline]
    fn fill_rect_vertical_lut(&mut self, x1: i32, y1: i32, x2: i32, y2: i32) {
        let w = self.width as i32;
        let h = self.height as i32;
        let x1 = x1.clamp(0, w - 1) as usize;
        let x2 = x2.clamp(0, w - 1) as usize;
        let y1 = y1.clamp(0, h - 1);
        let y2 = y2.clamp(0, h - 1);
        if x1 > x2 || y1 > y2 {
            return;
        }
        let wu = w as usize;
        let span = (y2 - y1).max(1) as f32;
        for y in y1..=y2 {
            // `t = 0.0` at bottom (`y2`), `t = 1.0` at top (`y1`).
            let t = ((y2 - y) as f32 / span).clamp(0.0, 1.0);
            let lut_i = (t * 255.0 + 0.5) as usize;
            let color = self.live_grad_lut[lut_i.min(255)];
            let row = (y as usize) * wu;
            self.pixels_rgb[row + x1..=row + x2].fill(color);
        }
    }
}

// =============================================================================
// 2. Authentic WMP 9/10 "Alchemy"
// =============================================================================

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WmpAlchemyPreset {
    /// Auto-cycles warp kernels + beams + harmonies smoothly every ~10-14 seconds.
    Random,
    /// StretchShift spiral tunnel + 1px WonderWave & delicate spark-orb silk trails.
    SwirlSilk,
    /// ShiftOScope 4-way mirror/polar reflection + 1px crystalline SuperStar & WonderWave.
    Kaleidoscope,
    /// CombShear alternating shear ribbons + 1px WonderWave & delicate spark-orb trails.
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

    const fn initial_harmony_idx(self) -> usize {
        match self {
            Self::Random => 0,
            Self::SwirlSilk => 0,
            Self::Kaleidoscope => 1,
            Self::CombRibbon => 3,
        }
    }
}

// ---- Harmonious WMP ColorFader (quarter-sine ease strictly within active harmony) ----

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
    fn new(harmony: &AlchemyHarmony, rng: &mut WmpRng) -> Self {
        let from = harmony.sample_any(rng);
        let to = harmony.sample_any(rng);
        let period = rng.range_i32(45, 110) as u32;
        Self {
            max_period: 110,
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

    /// Gracefully transitions from the current color into a new harmony target
    /// when stages rotate so palettes never pop abruptly.
    fn transition_to(&mut self, target: u32, rng: &mut WmpRng) {
        let period = rng.range_i32(45, 75) as u32;
        self.reset(self.cur, target, period, 1, rng);
    }

    fn set_total_steps(&mut self, total_steps: u32) {
        self.period = (total_steps / self.segments.max(1)).max(1);
    }

    fn step_in_harmony(&mut self, harmony: &AlchemyHarmony, rng: &mut WmpRng) {
        self.tick += 1;
        if self.tick <= self.period {
            let phase = (self.tick as f32 / self.period as f32) * FRAC_PI_2;
            self.cur = lerp_rgb(self.from, self.to, phase.sin());
        } else if self.ramping {
            let total = self.segments.saturating_mul(self.period).max(1);
            self.reset(self.to, self.from, total, self.segments, rng);
        } else {
            let next_period = (rng.next_u32() % self.max_period.max(1)) + 35;
            let next_col = harmony.sample_any(rng);
            self.reset(self.cur, next_col, next_period, 1, rng);
        }
    }
}

// ---- WMP Shift Warp Kernels (tuned for silky continuous flow at 720x450) ----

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
        let sin_shake = rng.chance(1, 3);
        let sin_loops = rng.range_i32(2, 6);
        let rotation = if sin_shake {
            let mag = rng.range_f32(0.022, 0.052) as f64;
            if rng.chance(1, 2) { mag } else { -mag }
        } else {
            let mag = rng.range_f32(0.014, 0.036) as f64;
            if rng.chance(1, 2) { mag } else { -mag }
        };
        let move_pct = rng.range_f32(0.035, 0.095) as f64;
        let flow_point = rng.chance(1, 3);
        let pct_x = rng.range_f32(0.34, 0.66) as f64;
        let pct_y = rng.range_f32(0.34, 0.66) as f64;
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
        ((c * r_src).round() as i32 + self.cx, (s * r_src).round() as i32 + self.cy)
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
            width: rng.range_i32(14, 34),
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
        let fall_pct_x = rng.range_f32(0.008, 0.026) as f64;
        let fall_pct_y = rng.range_f32(0.008, 0.026) as f64;
        Self {
            x_shift,
            y_shift,
            falloff,
            sx: 1.0 + fall_pct_x,
            sy: 1.0 + fall_pct_y,
            fall_dir: rng.range_i32(0, 7) as u8,
            sin_shake: rng.range_i32(0, 2) as u8,
            sin_loops: rng.range_i32(2, 8),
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
            x += (phase.sin() * (2 * self.y_shift) as f64).round() as i32;
        } else if self.sin_shake == 2 {
            let phase = (x as f64 / w as f64) * self.sin_loops as f64 * std::f64::consts::PI;
            y += (phase.sin() * (2 * self.x_shift) as f64).round() as i32;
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
                let mag = rng.range_f32(0.015, 0.042) as f64;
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

/// A warp table under construction. Computing it whole takes longer than a frame, so while the
/// engine runs it grows by `ROWS_PER_TICK` rows a tick and the old warp stays in use until then.
struct WarpBuild {
    primary: WarpKernel,
    secondary: Option<WarpKernel>,
    table: Vec<u32>,
}

impl WarpBuild {
    const ROWS_PER_TICK: usize = 30;

    fn new(primary: WarpKernel, secondary: Option<WarpKernel>) -> Self {
        Self {
            primary,
            secondary,
            table: Vec::with_capacity(ALCHEMY_PIXELS),
        }
    }

    /// Computes up to `rows` more rows; `true` once the table is complete.
    fn advance(&mut self, rows: usize) -> bool {
        let w = ALCHEMY_W as i32;
        let h = ALCHEMY_H as i32;
        let first = (self.table.len() / ALCHEMY_W as usize) as i32;
        for y in first..(first + rows as i32).min(h) {
            for x in 0..w {
                let (mut sx, mut sy) = self.primary.map_clamped(x, y, w, h);
                if let Some(f2) = self.secondary {
                    let (bx, by) = f2.map_clamped(sx, sy, w, h);
                    sx = (bx + x) >> 1;
                    sy = (by + y) >> 1;
                }
                self.table.push((sy.clamp(0, h - 1) * w + sx.clamp(0, w - 1)) as u32);
            }
        }
        self.table.len() == ALCHEMY_PIXELS
    }
}

/// Precomputes a gentle elliptical edge vignette decay map (`0..=14` extra per-tick
/// channel subtraction near edges/corners) so trails dissolve into velvet black at
/// the frame borders while keeping the central stage luminous and unattenuated.
fn build_vignette_decay() -> Vec<u8> {
    let w = ALCHEMY_W as usize;
    let h = ALCHEMY_H as usize;
    let mut map = vec![0u8; ALCHEMY_PIXELS];
    let inv_rx = 1.0 / (ALCHEMY_W as f32 * 0.5);
    let inv_ry = 1.0 / (ALCHEMY_H as f32 * 0.5);
    let cx = ALCHEMY_W as f32 * 0.5;
    let cy = ALCHEMY_H as f32 * 0.5;

    for y in 0..h {
        let ny = (y as f32 - cy) * inv_ry;
        let ny2 = ny * ny;
        let row = y * w;
        for x in 0..w {
            let nx = (x as f32 - cx) * inv_rx;
            let r = (nx * nx + ny2).sqrt();
            let extra = if r <= 0.72 {
                0u8
            } else {
                let t = ((r - 0.72) / 0.45).clamp(0.0, 1.0);
                (t * t * 12.0).round() as u8
            };
            map[row + x] = extra;
        }
    }
    map
}

/// Crisp Alchemy feedback step: O(N) warp table gather into `surf_b`, then
/// sharpen-preserving 4-neighbor blend `(avg4 + 2 * center) / 3` with clean
/// `sub_sat` tail fade and gentle radial edge vignette back into `surf_a`.
/// Returns whether anything is still lit.
fn shift_move_bits(
    surf_a: &mut [u32],
    surf_b: &mut [u32],
    table: &[u32],
    vignette_decay: &[u8],
    base_decay: u8,
) -> bool {
    let w = ALCHEMY_W as usize;
    let h = ALCHEMY_H as usize;

    // 1. O(N) warp table gather
    for (dst_px, &src_idx) in surf_b.iter_mut().zip(table.iter()) {
        *dst_px = surf_a[src_idx as usize];
    }

    // 2. Crisp sharpen-preserving blend `(avg4 + 2 * center) / 3` + clean tail decay
    let mut lit = 0u32;
    for y in 1..(h - 1) {
        let row = y * w;
        let out = &mut surf_a[row..row + w];
        out[0] = BG_BLACK;
        out[w - 1] = BG_BLACK;
        lit |= blend_warped_row(
            &surf_b[row - w..row],
            &surf_b[row..row + w],
            &surf_b[row + w..row + 2 * w],
            &vignette_decay[row..row + w],
            base_decay,
            out,
        );
    }

    // Border rows stay pitch black.
    surf_a[..w].fill(BG_BLACK);
    surf_a[(h - 1) * w..].fill(BG_BLACK);
    lit != BG_BLACK
}

/// Blends pixels `from..w - 1` of one row, one after the other.
fn blend_warped_pixels(
    up: &[u32],
    mid: &[u32],
    down: &[u32],
    vignette: &[u8],
    base_decay: u8,
    out: &mut [u32],
    from: usize,
) -> u32 {
    let mut lit = 0u32;
    for x in from..out.len() - 1 {
        let (u, d, l, r, c) = (up[x], down[x], mid[x - 1], mid[x + 1], mid[x]);
        // Fast-path clean velvet-black negative space (~60%+ of pixels).
        if (u | d | l | r | c) == BG_BLACK {
            out[x] = BG_BLACK;
            continue;
        }
        let sub = u32::from(base_decay) + u32::from(vignette[x]);
        let channel = |shift: u32| {
            let at = |px: u32| (px >> shift) & 0xFF;
            let avg = (at(u) + at(d) + at(l) + at(r)) >> 2;
            ((avg + (at(c) << 1)) / 3).saturating_sub(sub) << shift
        };
        out[x] = channel(16) | channel(8) | channel(0);
        lit |= out[x];
    }
    lit
}

#[cfg(not(target_arch = "x86_64"))]
fn blend_warped_row(
    up: &[u32],
    mid: &[u32],
    down: &[u32],
    vignette: &[u8],
    base_decay: u8,
    out: &mut [u32],
) -> u32 {
    blend_warped_pixels(up, mid, down, vignette, base_decay, out, 1)
}

/// The same as [`blend_warped_pixels`], four pixels at a time.
#[cfg(target_arch = "x86_64")]
fn blend_warped_row(
    up: &[u32],
    mid: &[u32],
    down: &[u32],
    vignette: &[u8],
    base_decay: u8,
    out: &mut [u32],
) -> u32 {
    use std::arch::x86_64::*;
    let w = out.len();
    assert!(up.len() == w && mid.len() == w && down.len() == w && vignette.len() == w);
    let mut lanes = [0u32; 4];
    let mut x = 1usize;
    // SAFETY: SSE2 is part of the x86_64 baseline, and `x + 5 <= w` for all slices, which have
    // the same length.
    unsafe {
        let load = |s: &[u32], at: usize| _mm_loadu_si128(s.as_ptr().add(at).cast());
        let zero = _mm_setzero_si128();
        let third = _mm_set1_epi16(0x5556);
        let base = _mm_set1_epi8(base_decay as i8);
        let mut lit = zero;
        while x + 5 <= w {
            let (u, d, c) = (load(up, x), load(down, x), load(mid, x));
            let (l, r) = (load(mid, x - 1), load(mid, x + 1));
            let any = _mm_or_si128(_mm_or_si128(_mm_or_si128(u, d), _mm_or_si128(l, r)), c);
            let dst: *mut __m128i = out.as_mut_ptr().add(x).cast();
            if _mm_movemask_epi8(_mm_cmpeq_epi32(any, zero)) == 0xFFFF {
                _mm_storeu_si128(dst, zero);
                x += 4;
                continue;
            }
            // Every channel is at most 3 * 255 before the division, where `* 0x5556 >> 16` is
            // exactly `/ 3`.
            let blend = |u, d, l, r, c| {
                let avg = _mm_srli_epi16(_mm_add_epi16(_mm_add_epi16(u, d), _mm_add_epi16(l, r)), 2);
                _mm_mulhi_epu16(_mm_add_epi16(avg, _mm_slli_epi16(c, 1)), third)
            };
            let lo = |v| _mm_unpacklo_epi8(v, zero);
            let hi = |v| _mm_unpackhi_epi8(v, zero);
            let mixed = _mm_packus_epi16(
                blend(lo(u), lo(d), lo(l), lo(r), lo(c)),
                blend(hi(u), hi(d), hi(l), hi(r), hi(c)),
            );
            let edge = _mm_cvtsi32_si128(vignette.as_ptr().add(x).cast::<i32>().read_unaligned());
            let edge = _mm_unpacklo_epi8(edge, edge);
            let sub = _mm_adds_epu8(_mm_unpacklo_epi16(edge, edge), base);
            let px = _mm_subs_epu8(mixed, sub);
            _mm_storeu_si128(dst, px);
            lit = _mm_or_si128(lit, px);
            x += 4;
        }
        _mm_storeu_si128(lanes.as_mut_ptr().cast(), lit);
    }
    let lit = lanes[0] | lanes[1] | lanes[2] | lanes[3];
    lit | blend_warped_pixels(up, mid, down, vignette, base_decay, out, x)
}

// ---- Shared WMP Alchemy 1px Anti-Aliased Filament Pen ----

#[derive(Clone, Copy, Debug)]
struct PenConfig {
    alpha: f32,
    max_steps: usize,
    amplitude: f32,
    envelope: u8,
    loops: u32,
    fold: bool,
    mirrored: bool,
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
        (false, false) => 0.5 * (sample_wave_smooth(wave_l, u) + sample_wave_smooth(wave_r, u)),
        (false, true) => sample_wave_smooth(wave_l, u),
        (true, false) => sample_wave_smooth(wave_r, u),
        (true, true) => 0.0,
    };
    let env = match cfg.envelope {
        0 => ((cfg.loops as f32) * (i as f32 / steps.max(1) as f32) * PI)
            .sin()
            .abs(),
        1 => {
            let hf = (steps / 2).max(1);
            let dist = if i < hf { i } else { (2 * hf).saturating_sub(i) };
            (dist as f32 / hf as f32).clamp(0.0, 1.0)
        }
        _ => 1.0,
    };
    sample * cfg.amplitude * env
}

fn draw_jagged_filament(
    surf: &mut [u32],
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
    cfg: PenConfig,
    ramp: &mut ColorFader,
    harmony: &AlchemyHarmony,
    wave_l: &[f32],
    wave_r: &[f32],
    rng: &mut WmpRng,
) {
    let dx = x1 - x0;
    let dy = y1 - y0;
    let major = dx.abs().max(dy.abs()) as usize;
    let n_seg = cfg.max_steps.min(major + 1).max(2);

    let theta = dy.atan2(dx) + FRAC_PI_2;
    let (s, c) = theta.sin_cos();

    let o0 = wiggle_offset(0, n_seg, cfg, wave_l, wave_r);
    let mut ax = x0 + o0 * c;
    let mut ay = y0 + o0 * s;
    let mut bx = x0 - o0 * c;
    let mut by = y0 - o0 * s;

    let wu = ALCHEMY_W as usize;
    let hu = ALCHEMY_H as usize;

    ramp.set_total_steps(n_seg as u32);
    let mut col = ramp.cur;
    ramp.step_in_harmony(harmony, rng);

    for i in 1..=n_seg {
        let o = wiggle_offset(i.min(n_seg - 1), n_seg, cfg, wave_l, wave_r);
        let t = i as f32 / n_seg as f32;
        let cx = x0 + dx * t;
        let cy = y0 + dy * t;
        let qx = cx + o * c;
        let qy = cy + o * s;
        draw_aa_line_blend(surf, wu, hu, ax, ay, qx, qy, col, cfg.alpha);
        ax = qx;
        ay = qy;

        if cfg.mirrored {
            let rx = cx - o * c;
            let ry = cy - o * s;
            draw_aa_line_blend(surf, wu, hu, bx, by, rx, ry, col, cfg.alpha * 0.88);
            bx = rx;
            by = ry;
        }

        col = ramp.cur;
        ramp.step_in_harmony(harmony, rng);
    }
}

fn draw_diameter_filament(
    surf: &mut [u32],
    cx: f32,
    cy: f32,
    angle: f32,
    len: f32,
    cfg: PenConfig,
    ramp: &mut ColorFader,
    harmony: &AlchemyHarmony,
    wave_l: &[f32],
    wave_r: &[f32],
    rng: &mut WmpRng,
) {
    let half = len * 0.5;
    let (sa, ca) = angle.sin_cos();
    let x0 = cx + ca * half;
    let y0 = cy + sa * half;
    let x1 = cx - ca * half;
    let y1 = cy - sa * half;
    draw_jagged_filament(
        surf, x0, y0, x1, y1, cfg, ramp, harmony, wave_l, wave_r, rng,
    );
}

// ---- Beam Effect 1: WonderWave (crisp 1px silk wave filaments) ----

struct WonderWaveState {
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
    fn new(harmony: &AlchemyHarmony, rng: &mut WmpRng) -> Self {
        let mut s = Self {
            points: 180,
            scale_mode: 0,
            sin_loops: 2,
            scale_pct: 0.18,
            spin: 0.028,
            spin_mode: 1,
            bass_flex: false,
            mirrored: true,
            cross_line: true,
            cross_mode: 0,
            rotation: 0.0,
            cross_rotation: FRAC_PI_2,
            color_a: ColorFader::new(harmony, rng),
            color_b: ColorFader::new(harmony, rng),
            ramp: ColorFader::new(harmony, rng),
        };
        s.randomize(harmony, rng);
        s
    }

    fn randomize(&mut self, harmony: &AlchemyHarmony, rng: &mut WmpRng) {
        self.points = rng.range_i32(140, 240) as usize;
        self.scale_mode = if rng.chance(3, 4) { 0 } else { 1 };
        self.sin_loops = rng.range_i32(1, 3) as u32;
        self.scale_pct = rng.range_f32(0.13, 0.23);
        let spin_mag = rng.range_f32(0.014, 0.046);
        self.spin = if rng.chance(1, 2) { spin_mag } else { -spin_mag };
        self.spin_mode = rng.range_i32(0, 2) as u8;
        self.bass_flex = rng.chance(1, 3);
        self.mirrored = rng.chance(1, 2);
        self.cross_line = rng.chance(1, 2);
        self.cross_mode = rng.range_i32(0, 2) as u8;
        self.cross_rotation = rng.range_f32(-FRAC_PI_2, FRAC_PI_2);
        self.color_a
            .transition_to(harmony.sample_primary_side(rng), rng);
        self.color_b
            .transition_to(harmony.sample_secondary_side(rng), rng);
    }

    fn render(
        &mut self,
        surf: &mut [u32],
        harmony: &AlchemyHarmony,
        wave_l: &[f32],
        wave_r: &[f32],
        bass: f32,
        rng: &mut WmpRng,
    ) {
        self.color_a.step_in_harmony(harmony, rng);
        self.color_b.step_in_harmony(harmony, rng);
        self.ramp.reset(
            self.color_a.cur,
            self.color_b.cur,
            self.points as u32,
            self.sin_loops * 2,
            rng,
        );

        let cfg = PenConfig {
            alpha: 0.78,
            max_steps: self.points,
            amplitude: self.scale_pct * ALCHEMY_H as f32,
            envelope: self.scale_mode,
            loops: self.sin_loops,
            fold: true,
            mirrored: self.mirrored,
        };

        let cx = ALCHEMY_W as f32 * 0.5;
        let cy = ALCHEMY_H as f32 * 0.5;
        // Keep filaments gracefully framed inside the velvet-black vignette stage.
        let base_span = (ALCHEMY_W as f32).min(ALCHEMY_H as f32) * 1.18;
        let len = if self.bass_flex {
            base_span * (0.68 + 0.30 * bass.clamp(0.0, 1.0))
        } else {
            base_span * 0.90
        };

        draw_diameter_filament(
            surf,
            cx,
            cy,
            self.rotation + FRAC_PI_2,
            len,
            cfg,
            &mut self.ramp,
            harmony,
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
            let cross_cfg = PenConfig {
                alpha: 0.66,
                mirrored: false,
                ..cfg
            };
            self.ramp.reset(
                self.color_b.cur,
                lerp_rgb(self.color_b.cur, harmony.highlight, 0.35),
                self.points as u32,
                self.sin_loops * 2,
                rng,
            );
            draw_diameter_filament(
                surf,
                cx,
                cy,
                a2,
                len * 0.88,
                cross_cfg,
                &mut self.ramp,
                harmony,
                wave_l,
                wave_r,
                rng,
            );
        }

        let b = (0.35 + bass).min(1.4);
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

// ---- Beam Effect 2: SuperStar (crystalline 1px anti-aliased star geometry) ----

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
    fn new(harmony: &AlchemyHarmony, rng: &mut WmpRng) -> Self {
        let mut s = Self {
            scale: 0.60,
            max_spin: 0.04,
            divisions: 7,
            angle: 0.0,
            color_a: ColorFader::new(harmony, rng),
            color_b: ColorFader::new(harmony, rng),
            ramp: ColorFader::new(harmony, rng),
        };
        s.randomize(harmony, rng);
        s
    }

    fn randomize(&mut self, harmony: &AlchemyHarmony, rng: &mut WmpRng) {
        self.scale = rng.range_f32(0.46, 0.68);
        self.divisions = rng.range_i32(5, 8) as usize;
        let mag = rng.range_f32(0.018, 0.055);
        self.max_spin = if rng.chance(1, 2) { mag } else { -mag };
        self.color_a
            .transition_to(harmony.sample_primary_side(rng), rng);
        self.color_b
            .transition_to(harmony.sample_secondary_side(rng), rng);
    }

    fn render(
        &mut self,
        surf: &mut [u32],
        harmony: &AlchemyHarmony,
        spec_64: &[f32; 64],
        wave_l: &[f32],
        wave_r: &[f32],
        bass: f32,
        rng: &mut WmpRng,
    ) {
        self.color_a.step_in_harmony(harmony, rng);
        self.color_b.step_in_harmony(harmony, rng);

        let mid = spec_64[16..40]
            .iter()
            .map(|&v| sanitize_unit(v))
            .sum::<f32>()
            / 24.0;
        self.angle += (0.20 + mid * 1.1) * self.max_spin;
        if self.angle > TAU {
            self.angle -= TAU;
        } else if self.angle < -TAU {
            self.angle += TAU;
        }

        let n = self.divisions.clamp(5, 8);
        let step_k = match n {
            5 | 6 => 2,
            7 => 3,
            _ => 3,
        };
        let step_angle = (TAU / n as f32) * step_k as f32;
        let cx = ALCHEMY_W as f32 * 0.5;
        let cy = ALCHEMY_H as f32 * 0.5;
        let max_r = ALCHEMY_H as f32 * 0.44;
        let base_r = (ALCHEMY_H as f32 * 0.5 * self.scale) * (0.50 + 0.48 * bass.clamp(0.0, 1.0));

        let ray_cfg = PenConfig {
            alpha: 0.65,
            max_steps: 44,
            amplitude: 16.0,
            envelope: 0,
            loops: 1,
            fold: true,
            mirrored: false,
        };

        // 1. Delicate radial starburst filaments modulated by spec_64
        let ray_step = TAU / n as f32;
        for i in 0..n {
            let band = sanitize_unit(spec_64[(i * 64 / n).min(63)]);
            let r = (base_r * (0.62 + 0.52 * band)).min(max_r);
            let th = self.angle + i as f32 * ray_step;
            let (st, ct) = th.sin_cos();
            let tx = cx + ct * r;
            let ty = cy + st * r;
            self.ramp
                .reset(self.color_a.cur, harmony.highlight, 44, 1, rng);
            draw_jagged_filament(
                surf, cx, cy, tx, ty, ray_cfg, &mut self.ramp, harmony, wave_l, wave_r, rng,
            );
        }

        // 2. Crisp star-polygon chords connecting outer starburst vertices
        let chord_cfg = PenConfig {
            alpha: 0.78,
            max_steps: 56,
            amplitude: 20.0,
            envelope: 0,
            loops: 2,
            fold: true,
            mirrored: false,
        };
        let mut th = self.angle;
        let first_band = sanitize_unit(spec_64[0]);
        let r0 = (base_r * (0.72 + 0.38 * first_band)).min(max_r);
        let mut px = cx + th.cos() * r0;
        let mut py = cy + th.sin() * r0;
        for i in 1..=n {
            th += step_angle;
            let band = sanitize_unit(spec_64[(i * 64 / n) % 64]);
            let r = (base_r * (0.72 + 0.38 * band)).min(max_r);
            let qx = cx + th.cos() * r;
            let qy = cy + th.sin() * r;
            self.ramp
                .reset(self.color_a.cur, self.color_b.cur, 56, 2, rng);
            draw_jagged_filament(
                surf, px, py, qx, qy, chord_cfg, &mut self.ramp, harmony, wave_l, wave_r, rng,
            );
            px = qx;
            py = qy;
        }
    }
}

// ---- Beam Effect 3: AtomBalls (delicate 3-5px luminous spark orbs + silk arc) ----

struct AtomBallsState {
    x: f32,
    y: f32,
    prev_x: f32,
    prev_y: f32,
    has_prev: bool,
    vx: f32,
    vy: f32,
    orbit_angle: f32,
    prev_ox: f32,
    prev_oy: f32,
    friction: f32,
    base_radius: f32,
    radius: f32,
    spring_v: f32,
    damping: f32,
    flash_frames: u32,
    color_a: ColorFader,
    color_b: ColorFader,
    ramp: ColorFader,
}

impl AtomBallsState {
    fn new(harmony: &AlchemyHarmony, rng: &mut WmpRng) -> Self {
        let init_x = ALCHEMY_W as f32 * 0.34;
        let init_y = ALCHEMY_H as f32 * 0.36;
        let mut s = Self {
            x: init_x,
            y: init_y,
            prev_x: init_x,
            prev_y: init_y,
            has_prev: false,
            vx: 2.8,
            vy: -2.2,
            orbit_angle: 0.0,
            prev_ox: ALCHEMY_W as f32 * 0.65,
            prev_oy: ALCHEMY_H as f32 * 0.50,
            friction: 0.88,
            base_radius: 4.0,
            radius: 4.0,
            spring_v: 0.0,
            damping: 0.65,
            flash_frames: 0,
            color_a: ColorFader::new(harmony, rng),
            color_b: ColorFader::new(harmony, rng),
            ramp: ColorFader::new(harmony, rng),
        };
        s.randomize(harmony, rng);
        s
    }

    fn randomize(&mut self, harmony: &AlchemyHarmony, rng: &mut WmpRng) {
        self.x = rng.range_f32(ALCHEMY_W as f32 * 0.24, ALCHEMY_W as f32 * 0.76);
        self.y = rng.range_f32(ALCHEMY_H as f32 * 0.24, ALCHEMY_H as f32 * 0.76);
        self.prev_x = self.x;
        self.prev_y = self.y;
        self.has_prev = false;
        self.vx = rng.range_f32(-4.5, 4.5);
        self.vy = rng.range_f32(-4.5, 4.5);
        self.base_radius = rng.range_f32(3.4, 4.8);
        self.radius = self.base_radius;
        self.spring_v = 0.0;
        self.damping = rng.range_f32(0.58, 0.78);
        self.color_a
            .transition_to(harmony.sample_primary_side(rng), rng);
        self.color_b
            .transition_to(harmony.sample_secondary_side(rng), rng);
    }

    /// Draws a delicate 3-5px luminous spark orb with smooth radial falloff and
    /// pinpoint highlight core so warped trails become gossamer silk threads.
    fn draw_spark_orb(
        surf: &mut [u32],
        cx: f32,
        cy: f32,
        radius: f32,
        alpha: f32,
        halo_col: u32,
        core_col: u32,
    ) {
        let r = radius.clamp(2.5, 5.5);
        let r_outer = r + 1.5;
        let w = ALCHEMY_W as i32;
        let h = ALCHEMY_H as i32;
        let wu = ALCHEMY_W as usize;

        let x_min = (cx - r_outer).floor().max(1.0) as i32;
        let x_max = (cx + r_outer).ceil().min((w - 2) as f32) as i32;
        let y_min = (cy - r_outer).floor().max(1.0) as i32;
        let y_max = (cy + r_outer).ceil().min((h - 2) as f32) as i32;
        let inv_r = 1.0 / r_outer;

        for y in y_min..=y_max {
            let dy = y as f32 - cy;
            let dy2 = dy * dy;
            let row = (y as usize) * wu;
            for x in x_min..=x_max {
                let dx = x as f32 - cx;
                let dist = (dx * dx + dy2).sqrt();
                if dist >= r_outer {
                    continue;
                }
                let u = (1.0 - dist * inv_r).clamp(0.0, 1.0);
                // Smooth quadratic halo + bright pinpoint core within 1.4px.
                let falloff = u * u * alpha;
                let core_mix = (1.0 - (dist / 1.8).min(1.0)).powf(1.6);
                let px_col = lerp_rgb(halo_col, core_col, core_mix);
                let q = (falloff.clamp(0.0, 1.0) * 256.0 + 0.5) as u32;
                if q > 0 {
                    let idx = row + (x as usize);
                    surf[idx] = lerp_rgb_q8(surf[idx], px_col, q);
                }
            }
        }
    }

    fn render(
        &mut self,
        surf: &mut [u32],
        harmony: &AlchemyHarmony,
        wave_l: &[f32],
        wave_r: &[f32],
        bass: f32,
        beat_triggered: bool,
        rng: &mut WmpRng,
    ) {
        let w = ALCHEMY_W as f32;
        let h = ALCHEMY_H as f32;
        let margin_x = w * 0.14;
        let margin_y = h * 0.14;

        // Smooth orbital bounce kept well inside the central velvet vignette.
        self.x += self.vx;
        self.y += self.vy;
        let mut bounced = false;
        if self.x < margin_x || self.x > w - margin_x {
            self.x = self.x.clamp(margin_x, w - margin_x);
            self.vx = -self.vx * 0.85;
            bounced = true;
        } else {
            self.vx *= self.friction;
        }
        if self.y < margin_y || self.y > h - margin_y {
            self.y = self.y.clamp(margin_y, h - margin_y);
            self.vy = -self.vy * 0.85;
            bounced = true;
        } else {
            self.vy *= self.friction;
        }

        let amp = (0.35 + bass * 0.85).clamp(0.25, 1.35);
        if !bounced {
            let kick = 0.65 + bass * 2.2;
            let sx = if rng.chance(1, 2) { 1.0 } else { -1.0 };
            let sy = if rng.chance(1, 2) { 1.0 } else { -1.0 };
            let dx_c = self.x - w * 0.5;
            let dy_c = self.y - h * 0.5;
            // Gentle centripetal pull + tangential swirl keeps smooth figure-eight orbits.
            self.vx += sx * kick - dy_c * 0.015 - dx_c * 0.005;
            self.vy += sy * kick + dx_c * 0.015 - dy_c * 0.005;
            self.vx = self.vx.clamp(-8.5, 8.5);
            self.vy = self.vy.clamp(-8.5, 8.5);
        }

        self.spring_v += self.base_radius - self.radius;
        self.spring_v = (0.35 * amp + self.spring_v) * self.damping;
        self.radius = (self.radius + self.spring_v).clamp(3.0, 5.2);

        let r = (self.radius * (0.85 + 0.25 * bass.clamp(0.0, 1.0))).clamp(3.0, 5.4);
        let alpha = (0.72 + 0.18 * bass.clamp(0.0, 1.0)).clamp(0.65, 0.90);
        if beat_triggered {
            self.flash_frames = 3;
        }

        let bx = self.x;
        let by = self.y;
        let mx = w - bx;
        let my = h - by;

        // Subtle beat-triggered 1px AA spark filament bridging the twin spark orbs.
        if self.flash_frames > 0 {
            self.ramp
                .reset(self.color_b.cur, harmony.highlight, 96, 2, rng);
            let cfg = PenConfig {
                alpha: 0.76,
                max_steps: 96,
                amplitude: 22.0,
                envelope: 0,
                loops: 2,
                fold: true,
                mirrored: false,
            };
            draw_jagged_filament(
                surf, bx, by, mx, my, cfg, &mut self.ramp, harmony, wave_l, wave_r, rng,
            );
            self.flash_frames -= 1;
        }

        // Connect previous -> current orb positions with 1px AA silk threads so fast
        // orbiting spark orbs weave continuous ribbons instead of spaced dots.
        let wu = ALCHEMY_W as usize;
        let hu = ALCHEMY_H as usize;
        if self.has_prev {
            draw_aa_line_blend(
                surf,
                wu,
                hu,
                self.prev_x,
                self.prev_y,
                bx,
                by,
                self.color_a.cur,
                0.70,
            );
            draw_aa_line_blend(
                surf,
                wu,
                hu,
                w - self.prev_x,
                h - self.prev_y,
                mx,
                my,
                self.color_b.cur,
                0.70,
            );
        }

        // Primary twin spark orbs (point-reflected across center)
        Self::draw_spark_orb(surf, bx, by, r, alpha, self.color_a.cur, harmony.highlight);
        Self::draw_spark_orb(surf, mx, my, r, alpha, self.color_b.cur, harmony.highlight);

        // Secondary delicate companion spark pair orbiting softly out of phase
        self.orbit_angle = (self.orbit_angle + 0.032 + 0.025 * bass.clamp(0.0, 1.0)) % TAU;
        let (so, co) = self.orbit_angle.sin_cos();
        let ox = w * 0.5 + co * (w * 0.21) * (0.76 + 0.24 * (self.orbit_angle * 2.0).sin());
        let oy = h * 0.5 + so * (h * 0.26) * (0.76 + 0.24 * (self.orbit_angle * 1.5).cos());
        if self.has_prev {
            draw_aa_line_blend(
                surf,
                wu,
                hu,
                self.prev_ox,
                self.prev_oy,
                ox,
                oy,
                self.color_b.cur,
                0.66,
            );
            draw_aa_line_blend(
                surf,
                wu,
                hu,
                w - self.prev_ox,
                h - self.prev_oy,
                w - ox,
                h - oy,
                self.color_a.cur,
                0.66,
            );
        }
        let r_sub = (r * 0.78).clamp(2.8, 4.2);
        Self::draw_spark_orb(
            surf,
            ox,
            oy,
            r_sub,
            alpha * 0.85,
            self.color_b.cur,
            harmony.highlight,
        );
        Self::draw_spark_orb(
            surf,
            w - ox,
            h - oy,
            r_sub,
            alpha * 0.85,
            self.color_a.cur,
            harmony.highlight,
        );

        self.prev_x = bx;
        self.prev_y = by;
        self.prev_ox = ox;
        self.prev_oy = oy;
        self.has_prev = true;

        self.color_a.step_in_harmony(harmony, rng);
        self.color_b.step_in_harmony(harmony, rng);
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
            bounce_frame: 44,
            hover: 0.012,
        }
    }

    fn reset(&mut self) {
        self.zoom = 1.0;
        self.frame_count = 0;
    }

    fn tick(&mut self, active: bool, bass: f32, beat_triggered: bool) {
        if active && beat_triggered {
            self.frame_count = 0;
            // Subtle beat zoom punch inward (5%-9% zoom crop, never jarring)
            self.zoom = (0.94 - 0.035 * bass.clamp(0.0, 1.0)).clamp(0.90, 0.96);
        }
        let target = if active {
            let phase = (self.frame_count % self.bounce_frame) as f32 / self.bounce_frame as f32;
            (1.0 - self.hover) + self.hover * (phase * TAU).sin()
        } else {
            1.0
        };
        // Exact WMP 1/16 one-pole IIR relaxation back to 1.0
        self.zoom = ((target + 15.0 * self.zoom) * 0.0625).clamp(0.89, 1.0);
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
    next_warp: Option<WarpBuild>,
    vignette_decay: Vec<u8>,

    harmony_idx: usize,
    beams: BeamPair,
    cycle_frames_left: u32,
    random_kernel_idx: usize,

    wonder_wave: WonderWaveState,
    super_star: SuperStarState,
    atom_balls: AtomBallsState,
    bass_bounce: BassBounceState,

    accum_dt: f32,
    /// A beat that came since the last tick; most frames of a fast display have no tick.
    pending_beat: bool,
    /// Every trail has faded and the picture shows it.
    dark: bool,
    /// The picture changed since [`Self::take_picture_changed`].
    picture_changed: bool,
    rng: WmpRng,
}

impl WmpAlchemyEngine {
    pub fn new(preset: WmpAlchemyPreset) -> Self {
        let mut rng = WmpRng::new(preset.seed());
        let harmony_idx = preset.initial_harmony_idx();
        let harmony = ALCHEMY_HARMONIES[harmony_idx];
        let wonder_wave = WonderWaveState::new(&harmony, &mut rng);
        let super_star = SuperStarState::new(&harmony, &mut rng);
        let atom_balls = AtomBallsState::new(&harmony, &mut rng);
        let mut bgra_out = vec![0u8; ALCHEMY_PIXELS * 4];
        clear_bgra_black(&mut bgra_out);

        let mut engine = Self {
            preset,
            surf_a: vec![BG_BLACK; ALCHEMY_PIXELS],
            surf_b: vec![BG_BLACK; ALCHEMY_PIXELS],
            bgra_out,
            warp_table: Vec::new(),
            next_warp: None,
            vignette_decay: build_vignette_decay(),
            harmony_idx,
            beams: BeamPair::WaveAndBalls,
            cycle_frames_left: 0,
            random_kernel_idx: 0,
            wonder_wave,
            super_star,
            atom_balls,
            bass_bounce: BassBounceState::new(),
            accum_dt: WMP_TICK_DT * 0.55,
            pending_beat: false,
            dark: true,
            picture_changed: true,
            rng,
        };
        engine.configure_stage(false);
        engine.finish_warp();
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
        self.harmony_idx = self.preset.initial_harmony_idx();
        let harmony = ALCHEMY_HARMONIES[self.harmony_idx];
        self.wonder_wave = WonderWaveState::new(&harmony, &mut self.rng);
        self.super_star = SuperStarState::new(&harmony, &mut self.rng);
        self.atom_balls = AtomBallsState::new(&harmony, &mut self.rng);
        self.bass_bounce.reset();
        self.accum_dt = WMP_TICK_DT * 0.55;
        self.pending_beat = false;
        self.dark = true;
        self.picture_changed = true;
        self.configure_stage(false);
        self.finish_warp();
    }

    fn finish_warp(&mut self) {
        self.advance_warp(ALCHEMY_H as usize);
    }

    fn advance_warp(&mut self, rows: usize) {
        if let Some(mut build) = self.next_warp.take() {
            if build.advance(rows) {
                self.warp_table = build.table;
            } else {
                self.next_warp = Some(build);
            }
        }
    }

    /// Whether the picture changed since the last call, so an unchanged one is not sent to the GPU
    /// again on every frame.
    pub fn take_picture_changed(&mut self) -> bool {
        std::mem::take(&mut self.picture_changed)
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
        self.pending_beat = active && (self.pending_beat || beat_triggered);
        let mut changed = false;
        while self.accum_dt >= WMP_TICK_DT {
            self.accum_dt -= WMP_TICK_DT;
            let beat = std::mem::take(&mut self.pending_beat);
            if self.dark && !active {
                self.bass_bounce.tick(active, bass_clean, beat);
                continue;
            }
            self.tick_once(active, spec_64, wave_l, wave_r, bass_clean, beat);
            changed = true;
        }
        if changed {
            self.present_to_bgra();
            self.picture_changed = true;
        }
    }

    pub fn surface_bgra(&self) -> (u32, u32, &[u8]) {
        (ALCHEMY_W, ALCHEMY_H, &self.bgra_out)
    }

    fn configure_stage(&mut self, advance_harmony: bool) {
        let w = ALCHEMY_W as i32;
        let h = ALCHEMY_H as i32;
        // Cycle warp kernels + harmonies smoothly every ~10-14 seconds (300..420 ticks).
        self.cycle_frames_left = self.rng.range_i32(300, 420) as u32;
        if advance_harmony {
            self.harmony_idx = (self.harmony_idx + 1) % ALCHEMY_HARMONIES.len();
        }
        let harmony = ALCHEMY_HARMONIES[self.harmony_idx];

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
        self.wonder_wave.randomize(&harmony, &mut self.rng);
        self.super_star.randomize(&harmony, &mut self.rng);
        self.atom_balls.randomize(&harmony, &mut self.rng);
        self.next_warp = Some(WarpBuild::new(primary, secondary));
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
                self.configure_stage(true);
            } else {
                self.cycle_frames_left -= 1;
            }
        }
        self.advance_warp(WarpBuild::ROWS_PER_TICK);

        // 1. Warp + crisp sharpen-preserving blend + clean sub_sat decay + edge vignette.
        let base_decay = if active { 5u8 } else { 11 };
        let lit = shift_move_bits(
            &mut self.surf_a,
            &mut self.surf_b,
            &self.warp_table,
            &self.vignette_decay,
            base_decay,
        );
        self.dark = !lit && !active;

        // 2. Crisp 1px anti-aliased harmonic beam synthesis when active
        if active {
            let harmony = ALCHEMY_HARMONIES[self.harmony_idx];
            match self.beams {
                BeamPair::WaveAndBalls => {
                    self.wonder_wave.render(
                        &mut self.surf_a,
                        &harmony,
                        wave_l,
                        wave_r,
                        bass,
                        &mut self.rng,
                    );
                    self.atom_balls.render(
                        &mut self.surf_a,
                        &harmony,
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
                        &harmony,
                        spec_64,
                        wave_l,
                        wave_r,
                        bass,
                        &mut self.rng,
                    );
                    self.wonder_wave.render(
                        &mut self.surf_a,
                        &harmony,
                        wave_l,
                        wave_r,
                        bass,
                        &mut self.rng,
                    );
                }
                BeamPair::StarAndBalls => {
                    self.super_star.render(
                        &mut self.surf_a,
                        &harmony,
                        spec_64,
                        wave_l,
                        wave_r,
                        bass,
                        &mut self.rng,
                    );
                    self.atom_balls.render(
                        &mut self.surf_a,
                        &harmony,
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

        let mut columns = [ZoomColumn::default(); ALCHEMY_W as usize];
        for (x, col) in columns.iter_mut().enumerate() {
            let sx = (left + x as f32 * scale_x).clamp(0.0, (w - 1) as f32);
            col.x0 = sx as u16;
            col.x1 = (col.x0 + 1).min(w as u16 - 1);
            col.weight = ((sx - col.x0 as f32) * 256.0 + 0.5) as u16;
        }
        for (y, out) in self.bgra_out.chunks_exact_mut(w * 4).enumerate() {
            let sy = (top + y as f32 * scale_y).clamp(0.0, (h - 1) as f32);
            let y0 = sy as usize;
            let y1 = (y0 + 1).min(h - 1);
            let weight = ((sy - y0 as f32) * 256.0 + 0.5) as u32;
            let row0 = &self.surf_a[y0 * w..(y0 + 1) * w];
            let row1 = &self.surf_a[y1 * w..(y1 + 1) * w];
            zoom_row(row0, row1, &columns, weight, out);
        }
    }
}

/// Where an output column of the zoomed picture reads: two source columns and the Q8 weight of the
/// second.
#[derive(Clone, Copy, Default)]
struct ZoomColumn {
    x0: u16,
    x1: u16,
    weight: u16,
}

#[cfg(any(test, not(target_arch = "x86_64")))]
fn zoom_row_scalar(row0: &[u32], row1: &[u32], cols: &[ZoomColumn], weight: u32, out: &mut [u8]) {
    for (col, px) in cols.iter().zip(out.chunks_exact_mut(4)) {
        let (x0, x1, fx) = (col.x0 as usize, col.x1 as usize, u32::from(col.weight));
        let top = lerp_rgb_q8(row0[x0], row0[x1], fx);
        let bottom = lerp_rgb_q8(row1[x0], row1[x1], fx);
        px.copy_from_slice(&(lerp_rgb_q8(top, bottom, weight) | 0xFF00_0000).to_le_bytes());
    }
}

#[cfg(not(target_arch = "x86_64"))]
fn zoom_row(row0: &[u32], row1: &[u32], cols: &[ZoomColumn], weight: u32, out: &mut [u8]) {
    zoom_row_scalar(row0, row1, cols, weight, out);
}

/// The same as `zoom_row_scalar` with both source rows of a pixel in one register.
#[cfg(target_arch = "x86_64")]
fn zoom_row(row0: &[u32], row1: &[u32], cols: &[ZoomColumn], weight: u32, out: &mut [u8]) {
    use std::arch::x86_64::*;
    for (col, px) in cols.iter().zip(out.chunks_exact_mut(4)) {
        let (x0, x1) = (col.x0 as usize, col.x1 as usize);
        let (p00, p10, p01, p11) = (row0[x0], row0[x1], row1[x0], row1[x1]);
        let mut rgb = BG_BLACK;
        if (p00 | p10 | p01 | p11) != BG_BLACK {
            // SAFETY: SSE2 is part of the x86_64 baseline. A channel times 256 plus the rounding
            // half fits 16 bits.
            #[allow(unused_unsafe)]
            unsafe {
                let zero = _mm_setzero_si128();
                let half = _mm_set1_epi16(128);
                let pair = |a: u32, b: u32| {
                    let both = _mm_unpacklo_epi32(
                        _mm_cvtsi32_si128(a as i32),
                        _mm_cvtsi32_si128(b as i32),
                    );
                    _mm_unpacklo_epi8(both, zero)
                };
                let mix = |a, b, t: u32| {
                    let a = _mm_mullo_epi16(a, _mm_set1_epi16((256 - t) as i16));
                    let b = _mm_mullo_epi16(b, _mm_set1_epi16(t as i16));
                    _mm_srli_epi16(_mm_add_epi16(_mm_add_epi16(a, b), half), 8)
                };
                let rows = mix(pair(p00, p01), pair(p10, p11), u32::from(col.weight));
                let done = mix(rows, _mm_unpackhi_epi64(rows, rows), weight);
                rgb = _mm_cvtsi128_si32(_mm_packus_epi16(done, done)) as u32;
            }
        }
        px.copy_from_slice(&(rgb | 0xFF00_0000).to_le_bytes());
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
            let a =
                (u * TAU * 3.0 + phase).sin() * 0.72 + (u * TAU * 7.0 - phase * 1.5).cos() * 0.25;
            let b =
                (u * TAU * 2.5 - phase * 0.9).cos() * 0.68 + (u * TAU * 5.0 + phase).sin() * 0.28;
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
            assert_eq!((w, h), (DEFAULT_BARS_W, DEFAULT_BARS_H));
            let (non_black_live, luma_live) = count_non_black_and_verify_opaque(w, h, bgra);
            assert!(
                non_black_live > 500,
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

        // 1. OceanMist: aquatic navy -> cobalt -> cyan gradient + ice-white 1px peaks + black headroom
        let mut ocean = WmpBarsWavesEngine::new(WmpBarsPreset::OceanMist);
        for f in 0..12 {
            let (a, b) = synthetic_spectrum(f as f32 * 0.25);
            ocean.step(1.0 / 30.0, true, &a, &b, &wl);
        }
        ocean.step(1.0 / 30.0, true, &low_spec, &low_spec, &wl);
        let (ow, oh, ocean_bgra) = ocean.surface_bgra();
        let mut aquatic_px = 0usize;
        let mut cyan_crest_px = 0usize;
        let mut white_peak_px = 0usize;
        for px in ocean_bgra.chunks_exact(4) {
            let (b, g, r) = (px[0], px[1], px[2]);
            if b > 60 && b > r.saturating_add(40) {
                aquatic_px += 1;
                if g > 110 && b > 180 {
                    cyan_crest_px += 1;
                }
            }
            if r >= 180 && g >= 195 && b >= 210 {
                white_peak_px += 1;
            }
        }
        // Top 15% of viewport must remain clean dark headroom
        let top_band_end = ((oh as usize) * 15 / 100) * (ow as usize) * 4;
        let top_non_black = ocean_bgra[..top_band_end]
            .chunks_exact(4)
            .filter(|px| px[0] > 0 || px[1] > 0 || px[2] > 0)
            .count();
        assert!(aquatic_px > 20_000, "OceanMist expected rich aquatic gradient bars, got {aquatic_px}");
        assert!(cyan_crest_px > 2_000, "OceanMist expected cyan mist crest pixels, got {cyan_crest_px}");
        assert!(white_peak_px > 200, "OceanMist expected ice-white peak ticks, got {white_peak_px}");
        assert_eq!(top_non_black, 0, "OceanMist expected clean black headroom in top 15%");

        // 2. FireStorm: crimson-ember -> scarlet-orange -> amber -> pale-gold tips + rising wisps
        let mut fire = WmpBarsWavesEngine::new(WmpBarsPreset::FireStorm);
        for f in 0..14 {
            let (a, b) = synthetic_spectrum(f as f32 * 0.3);
            fire.step(1.0 / 30.0, true, &a, &b, &wl);
        }
        let (_, _, fire_bgra) = fire.surface_bgra();
        let mut ember_crimson_px = 0usize;
        let mut fiery_orange_px = 0usize;
        let mut gold_tip_px = 0usize;
        for px in fire_bgra.chunks_exact(4) {
            let (b, g, r) = (px[0], px[1], px[2]);
            if r > 50 && r > b.saturating_add(30) {
                if g < 60 && b < 20 {
                    ember_crimson_px += 1;
                } else if g >= 60 && g < 200 {
                    fiery_orange_px += 1;
                } else if r >= 230 && g >= 195 && b >= 80 {
                    gold_tip_px += 1;
                }
            }
        }
        assert!(
            ember_crimson_px > 10_000,
            "FireStorm expected deep crimson-ember base & wisps, got {ember_crimson_px}"
        );
        assert!(
            fiery_orange_px > 15_000,
            "FireStorm expected fiery scarlet-orange/amber body, got {fiery_orange_px}"
        );
        assert!(
            gold_tip_px > 400,
            "FireStorm expected pale-gold flame tips, got {gold_tip_px}"
        );

        // 3. BarsWmp10: emerald-to-chartreuse vertical gradient + crisp #6BA2E8 2px caps
        let mut bars10 = WmpBarsWavesEngine::new(WmpBarsPreset::BarsWmp10);
        for _ in 0..8 {
            bars10.step(1.0 / 30.0, true, &sl, &sr, &wl);
        }
        let (_, _, bars10_bgra) = bars10.surface_bgra();
        let mut emerald_px = 0usize;
        let mut chartreuse_px = 0usize;
        let mut cap_blue_px = 0usize;
        for px in bars10_bgra.chunks_exact(4) {
            let (b, g, r) = (px[0], px[1], px[2]);
            if g > 130 && g > b.saturating_add(100) && r < 115 {
                emerald_px += 1;
            }
            if g > 200 && r > 130 && b < 30 {
                chartreuse_px += 1;
            }
            if r == 0x6B && g == 0xA2 && b == 0xE8 {
                cap_blue_px += 1;
            }
        }
        assert!(emerald_px > 5_000, "BarsWmp10 expected emerald base shading, got {emerald_px}");
        assert!(chartreuse_px > 5_000, "BarsWmp10 expected chartreuse upper bars, got {chartreuse_px}");
        assert!(cap_blue_px > 500, "BarsWmp10 expected #6BA2E8 peak caps, got {cap_blue_px}");

        // 4. BarsWmp9: emerald-to-vivid-green gradient + crisp #7C92DF 2px caps
        let mut bars9 = WmpBarsWavesEngine::new(WmpBarsPreset::BarsWmp9);
        for _ in 0..8 {
            bars9.step(1.0 / 30.0, true, &sl, &sr, &wl);
        }
        let (_, _, bars9_bgra) = bars9.surface_bgra();
        let bars9_green = bars9_bgra
            .chunks_exact(4)
            .filter(|px| px[1] > 120 && px[1] > px[2] && px[0] < 40)
            .count();
        let bars9_cap = bars9_bgra
            .chunks_exact(4)
            .filter(|px| px[2] == 0x7C && px[1] == 0x92 && px[0] == 0xDF)
            .count();
        assert!(bars9_green > 20_000, "BarsWmp9 expected emerald-green bars, got {bars9_green}");
        assert!(bars9_cap > 500, "BarsWmp9 expected #7C92DF peak caps, got {bars9_cap}");

        // 5. ScopeWmp10: razor-thin 1px anti-aliased #A4EB0C core + subtle dark-emerald glow
        let mut scope = WmpBarsWavesEngine::new(WmpBarsPreset::ScopeWmp10);
        for f in 0..4 {
            let (w_sig, _) = synthetic_waveform(f as f32 * 0.4);
            scope.step(1.0 / 30.0, true, &sl, &sr, &w_sig);
        }
        let (sw, sh, scope_bgra) = scope.surface_bgra();
        let scope_core = scope_bgra
            .chunks_exact(4)
            .filter(|px| px[1] >= 170 && px[2] >= 100 && px[0] <= 24)
            .count();
        let scope_glow = scope_bgra
            .chunks_exact(4)
            .filter(|px| px[1] >= 28 && px[1] <= 110 && px[2] <= 65 && px[0] <= 20)
            .count();
        let scope_non_black = scope_bgra
            .chunks_exact(4)
            .filter(|px| px[0] > 0 || px[1] > 0 || px[2] > 0)
            .count();
        assert!(scope_core > 700, "ScopeWmp10 expected crisp chartreuse AA core, got {scope_core}");
        assert!(scope_glow > 700, "ScopeWmp10 expected subtle dark-emerald outer glow, got {scope_glow}");
        assert!(
            (scope_non_black as f32) < (sw as f32 * sh as f32 * 0.12),
            "ScopeWmp10 trace should stay razor-thin (<12% non-black), got {scope_non_black}"
        );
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
                    if bgra[o + 2] == 0x6B && bgra[o + 1] == 0xA2 && bgra[o] == 0xE8 {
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
                    if bgra[o + 1] > 180 && bgra[o + 2] > 110 && bgra[o] < 30 {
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

        // Beat trigger visibly alters rendered output (BassBounce zoom crop + spark arc)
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
        assert_eq!((bw, bh), (ALCHEMY_W, ALCHEMY_H));
        let (non_black_beat, _) = count_non_black_and_verify_opaque(bw, bh, beat_bgra);
        assert!(non_black_beat > 1_000);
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

            // Run 45 frames (1.5s) to reach steady-state feedback equilibrium.
            for frame in 0..45 {
                let phase = frame as f32 * 0.35;
                let (spec, _) = synthetic_spectrum(phase);
                let (wl, wr) = synthetic_waveform(phase);
                let beat = frame % 7 == 0;
                engine.step(1.0 / 30.0, true, &spec, &wl, &wr, 0.78, beat);
            }

            let (w, h, bgra) = engine.surface_bgra();
            assert_eq!((w, h), (ALCHEMY_W, ALCHEMY_H));
            let total_px = (w as usize) * (h as usize);
            let (non_black_live, luma_live) = count_non_black_and_verify_opaque(w, h, bgra);
            let coverage = non_black_live as f32 / total_px as f32;
            assert!(
                coverage > 0.04,
                "Alchemy preset {preset:?} coverage {:.2}% <= 4%",
                coverage * 100.0
            );

            // Healthy dark negative space: never blow out >85% of the frame into bright neon,
            // and keep majority of pixels dark velvet (sum < 48 across RGB).
            let dark_negative_px = bgra
                .chunks_exact(4)
                .filter(|px| (px[0] as u32 + px[1] as u32 + px[2] as u32) < 48)
                .count();
            let dark_ratio = dark_negative_px as f32 / total_px as f32;
            let bright_neon_px = bgra
                .chunks_exact(4)
                .filter(|px| (px[0] as u32 + px[1] as u32 + px[2] as u32) >= 120)
                .count();
            let bright_ratio = bright_neon_px as f32 / total_px as f32;
            assert!(
                dark_ratio >= 0.45 && bright_ratio <= 0.45,
                "Alchemy preset {preset:?} lost dark negative space: dark={:.1}%, bright={:.1}%",
                dark_ratio * 100.0,
                bright_ratio * 100.0
            );

            // Crisp fine structure check: measure sharp local horizontal luminance gradients
            // among illuminated pixels so trails are sharp silk threads, not uniform blurry soup.
            let wu = w as usize;
            let hu = h as usize;
            let mut sharp_edge_px = 0usize;
            for y in 1..(hu - 1) {
                let row = y * wu;
                for x in 1..(wu - 1) {
                    let o = (row + x) * 4;
                    let c = bgra[o] as i32 + bgra[o + 1] as i32 + bgra[o + 2] as i32;
                    if c < 48 {
                        continue;
                    }
                    let ol = (row + x - 1) * 4;
                    let or = (row + x + 1) * 4;
                    let ou = ((y - 1) * wu + x) * 4;
                    let od = ((y + 1) * wu + x) * 4;
                    let l = bgra[ol] as i32 + bgra[ol + 1] as i32 + bgra[ol + 2] as i32;
                    let r = bgra[or] as i32 + bgra[or + 1] as i32 + bgra[or + 2] as i32;
                    let u = bgra[ou] as i32 + bgra[ou + 1] as i32 + bgra[ou + 2] as i32;
                    let d = bgra[od] as i32 + bgra[od + 1] as i32 + bgra[od + 2] as i32;
                    let grad = (c - l).abs().max((c - r).abs()).max((c - u).abs()).max((c - d).abs());
                    if grad >= 36 {
                        sharp_edge_px += 1;
                    }
                }
            }
            assert!(
                sharp_edge_px > 1_500,
                "Alchemy preset {preset:?} lacked crisp fine filament edges (sharp_edge_px={sharp_edge_px})"
            );

            // Smooth decay on silence
            for _ in 0..80 {
                engine.step(
                    1.0 / 30.0,
                    false,
                    &zero_spec,
                    &zero_wave,
                    &zero_wave,
                    0.0,
                    false,
                );
            }
            let (w2, h2, bgra_silent) = engine.surface_bgra();
            let (_, luma_silent) = count_non_black_and_verify_opaque(w2, h2, bgra_silent);
            assert!(
                luma_silent < luma_live / 10,
                "Alchemy preset {preset:?} did not decay smoothly on silence: live={luma_live}, silent={luma_silent}"
            );
        }
    }

    /// Pixels with bright, faint and black stretches.
    fn noise_pixels(seed: u64, n: usize) -> Vec<u32> {
        let mut rng = WmpRng::new(seed);
        (0..n)
            .map(|i| match (i / 23) % 3 {
                0 => rng.next_u32() & 0x00FF_FFFF,
                1 => rng.next_u32() & 0x000F_0F0F,
                _ => BG_BLACK,
            })
            .collect()
    }

    #[test]
    fn four_pixels_at_a_time_blend_like_one_at_a_time() {
        for w in [3usize, 6, 7, 8, 9, 720] {
            let rows: Vec<Vec<u32>> = (1..4).map(|s| noise_pixels(s, w)).collect();
            let vignette: Vec<u8> = (0..w).map(|x| (x % 13) as u8).collect();
            for decay in [5u8, 11] {
                let (mut one, mut four) = (vec![7u32; w], vec![7u32; w]);
                let lit_one =
                    blend_warped_pixels(&rows[0], &rows[1], &rows[2], &vignette, decay, &mut one, 1);
                let lit_four =
                    blend_warped_row(&rows[0], &rows[1], &rows[2], &vignette, decay, &mut four);
                assert_eq!(one, four, "width {w}");
                assert_eq!(lit_one, lit_four, "width {w}");
            }
        }
        let (row0, row1) = (noise_pixels(4, 720), noise_pixels(5, 720));
        let cols: Vec<ZoomColumn> = (0..720u16)
            .map(|x| ZoomColumn { x0: x, x1: (x + 1).min(719), weight: x * 5 % 257 })
            .collect();
        for weight in [0u32, 1, 128, 255, 256] {
            let (mut a, mut b) = (vec![0u8; 2880], vec![0u8; 2880]);
            zoom_row_scalar(&row0, &row1, &cols, weight, &mut a);
            zoom_row(&row0, &row1, &cols, weight, &mut b);
            assert!(a == b, "vertical weight {weight}");
        }
    }

    #[test]
    fn alchemy_hears_a_beat_between_two_ticks() {
        let (spec, _) = synthetic_spectrum(0.5);
        let (wl, wr) = synthetic_waveform(0.5);
        for beat_frame in 0..5 {
            let mut engine = WmpAlchemyEngine::new(WmpAlchemyPreset::SwirlSilk);
            for frame in 0..5 {
                engine.step(1.0 / 144.0, true, &spec, &wl, &wr, 0.7, frame == beat_frame);
            }
            engine.step(1.0 / 144.0, true, &spec, &wl, &wr, 0.7, false);
            engine.step(1.0 / 30.0, true, &spec, &wl, &wr, 0.7, false);
            assert!(engine.bass_bounce.zoom < 0.96, "the beat on frame {beat_frame} was lost");
        }
    }

    #[test]
    fn alchemy_rests_once_dark_and_builds_the_next_warp_in_parts() {
        let (spec, _) = synthetic_spectrum(0.5);
        let (wl, wr) = synthetic_waveform(0.5);
        let mut engine = WmpAlchemyEngine::new(WmpAlchemyPreset::Random);
        let mut stage_changes = 0;
        for _ in 0..900 {
            let old = engine.next_warp.is_none().then(|| engine.warp_table.clone());
            engine.step(1.0 / 30.0, true, &spec, &wl, &wr, 0.7, false);
            if let (Some(old), Some(build)) = (old, &engine.next_warp) {
                stage_changes += 1;
                assert_eq!(build.table.len(), WarpBuild::ROWS_PER_TICK * ALCHEMY_W as usize);
                assert!(old == engine.warp_table, "the old warp stays until the new one is whole");
            }
        }
        assert!(stage_changes >= 2);

        for _ in 0..240 {
            engine.step(1.0 / 30.0, false, &spec, &[], &[], 0.0, false);
        }
        assert!(engine.dark && engine.surf_a.iter().all(|px| *px == BG_BLACK));
        assert!(engine.take_picture_changed());
        engine.step(1.0 / 30.0, false, &spec, &[], &[], 0.0, false);
        assert!(!engine.take_picture_changed(), "a black picture is not drawn again");
        engine.step(1.0 / 30.0, true, &spec, &wl, &wr, 0.7, true);
        assert!(engine.take_picture_changed());
        assert!(engine.surf_a.iter().any(|px| *px != BG_BLACK), "music brings it back");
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
