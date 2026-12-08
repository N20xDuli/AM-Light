#![cfg(target_os = "windows")]

use crate::audio_viz::{AudioOutputDevice, LiveVisualizerSnapshot, StreamAudioSpecs};
use crate::d2d_renderer::{D2DRenderer, GlassBtnVariant, SfIcon, TextAlign};
use crate::theme::{Color, RectF, Theme};
use crate::viz_audiolink_gpu::{AudioLinkBus, AudioLinkDemo};
use crate::viz_shaders_gpu::{
    palette_from_accent, CloudyBackdropPreset, OsuLazerParams, VizBackdropParams,
};
use crate::viz_support::{AudioPrefs, VizTrackMeta};
use crate::viz_wmp::{WmpAlchemyEngine, WmpAlchemyPreset, WmpBarsPreset, WmpBarsWavesEngine};
use std::f32::consts::{FRAC_1_SQRT_2, PI, TAU};

const SLOT_SOUNDSTAGE: usize = 0;
const SLOT_WMP_BARS: usize = 1;
const SLOT_WMP_ALCHEMY: usize = 2;
const SLOT_CLOUDY_GRAM: usize = 3;
const SLOT_SF_LISSAJOUS: usize = 4;
const SLOT_SF_PAN_WATERFALL: usize = 5;

const SOUNDSTAGE_SURF_W: usize = 640;
const SOUNDSTAGE_SURF_H: usize = 384;

const SF_LISSAJOUS_W: usize = 360;
const SF_LISSAJOUS_H: usize = 360;

const SF_PAN_WF_W: usize = 160;
const SF_PAN_WF_H: usize = 112;

const CLOUDY_GRAM_W: usize = 220;
const CLOUDY_GRAM_H: usize = 48;

/// Maps stereo `(L, R)` samples into an upper-semicircle vector goniometer coordinate `(nx, ny)`
/// with `ny >= 0.0` and `nx^2 + ny^2 <= 1.0`, folding negative mid across the origin while
/// preserving stereo panning polarity (`nx < 0` Left, `nx > 0` Right).
#[inline]
pub fn map_lr_to_semicircle(l: f32, r: f32, gain: f32) -> (f32, f32) {
    let mut s = (r - l) * FRAC_1_SQRT_2 * gain;
    let mut m = (l + r) * FRAC_1_SQRT_2 * gain;
    if m < 0.0 {
        m = -m;
        s = -s;
    }
    let rad = (s * s + m * m).sqrt();
    if rad <= 1e-6 {
        return (0.0, 0.0);
    }
    let comp = rad.tanh().min(0.96);
    let scale = comp / rad;
    (s * scale, (m * scale).max(0.0))
}

/// Maps stereo `(L, R)` samples into an unfolded 360-degree M/S Lissajous coordinate `(sx, sy)`
/// with `sx^2 + sy^2 <= 0.95^2`, preserving negative mid in the lower quadrants so out-of-phase
/// energy is directly readable without semicircle folding.
#[inline]
pub fn map_lr_to_full_lissajous(l: f32, r: f32, gain: f32) -> (f32, f32) {
    let sx = (r - l) * FRAC_1_SQRT_2 * gain;
    let sy = (l + r) * FRAC_1_SQRT_2 * gain;
    let rad = (sx * sx + sy * sy).sqrt();
    if rad <= 1e-6 {
        return (0.0, 0.0);
    }
    let comp = rad.tanh().min(0.95);
    let scale = comp / rad;
    (sx * scale, sy * scale)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
pub enum VizStyle {
    AudioInspector,
    SoundfieldLab,
    OsuCircle,
    AudioLink,
    ChernobylRods,
    WmpBarsWaves,
    WmpAlchemy,
    CloudyAnalysis,
    CloudyBackdrop,
    FoliaPendolo,
    FoliaLumiere,
}

impl VizStyle {
    pub const ALL: [VizStyle; 11] = [
        VizStyle::AudioInspector,
        VizStyle::SoundfieldLab,
        VizStyle::OsuCircle,
        VizStyle::AudioLink,
        VizStyle::ChernobylRods,
        VizStyle::WmpBarsWaves,
        VizStyle::WmpAlchemy,
        VizStyle::CloudyAnalysis,
        VizStyle::CloudyBackdrop,
        VizStyle::FoliaPendolo,
        VizStyle::FoliaLumiere,
    ];

    pub fn label(self) -> &'static str {
        match self {
            VizStyle::AudioInspector => "音质鉴真",
            VizStyle::SoundfieldLab => "全景声场",
            VizStyle::OsuCircle => "律动圆环",
            VizStyle::AudioLink => "声链脉冲",
            VizStyle::ChernobylRods => "反应堆芯",
            VizStyle::WmpBarsWaves => "XP 波形",
            VizStyle::WmpAlchemy => "XP 炼金",
            VizStyle::CloudyAnalysis => "云析仪表",
            VizStyle::CloudyBackdrop => "丝绸波纹",
            VizStyle::FoliaPendolo => "时计星轨",
            VizStyle::FoliaLumiere => "绘光舞台",
        }
    }
}

impl<'de> serde::Deserialize<'de> for VizStyle {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let raw = String::deserialize(deserializer)?;
        Ok(match raw.as_str() {
            "AudioInspector" => VizStyle::AudioInspector,
            "SoundfieldLab" => VizStyle::SoundfieldLab,
            "OsuCircle" => VizStyle::OsuCircle,
            "AudioLink" => VizStyle::AudioLink,
            "ChernobylRods" => VizStyle::ChernobylRods,
            "WmpBarsWaves" | "WinXpRetro" => VizStyle::WmpBarsWaves,
            "WmpAlchemy" => VizStyle::WmpAlchemy,
            "CloudyAnalysis" => VizStyle::CloudyAnalysis,
            "CloudyBackdrop" | "SilkAurora" => VizStyle::CloudyBackdrop,
            "FoliaPendolo" => VizStyle::FoliaPendolo,
            "FoliaLumiere" => VizStyle::FoliaLumiere,
            _ => VizStyle::AudioInspector,
        })
    }
}

#[derive(Clone, Debug)]
pub enum VizHitAction {
    SelectStyle(VizStyle),
    InspectorReset,
    InspectorTogglePause,
    InspectorToggleAutoReset,
    SwitchQualityTier(i64, bool, i64), // (streaming_quality, lossless_enabled, atmos_setting)
    CycleOutputDevice,
    CycleWmpBarsPreset,
    CycleWmpAlchemyPreset,
    CycleCloudyBackdropPreset,
    CycleAudioLinkDemo,
    ToggleReactorSubStyle,
    ToggleSoundstageColorMode,
}

#[derive(Clone, Debug)]
pub struct VizHitZone {
    pub rect: RectF,
    pub action: VizHitAction,
}

struct OsuParticle {
    angle: f32,
    dist_norm: f32,
    speed: f32,
    size: f32,
    alpha: f32,
}

#[derive(Clone, Copy)]
struct ReactorRod {
    gx: i32,
    gy: i32,
    dist_norm: f32,
    angle: f32,
    rod_kind: u8, // 0 = fuel, 1 = red manual rod, 2 = yellow short rod, 3 = blue emergency AZ-5 rod
    z: f32,
    vz: f32,
}

#[derive(Clone, Copy)]
struct MatrixPillar {
    gx: i32,
    gy: i32,
    dist_norm: f32,
    angle: f32,
    seed: f32,
    z: f32,
    vz: f32,
}

struct LumiereMote {
    nx: f32,
    ny: f32,
    vx: f32,
    vy: f32,
    size: f32,
    phase: f32,
}

struct LumiereCube {
    nx: f32,
    ny: f32,
    depth: f32, // 0.35 (far) .. 1.0 (near)
    size: f32,
    rx: f32,
    ry: f32,
    rz: f32,
    vrx: f32,
    vry: f32,
    vrz: f32,
    bob_phase: f32,
    zone: usize,
}

/// True fixed-coordinate CRT phosphor surface for the Audio Inspector Vectorscope (`声场图`).
/// Decays exponentially on EVERY render frame (playing, quiet, or stopped) and injects fresh
/// stereo samples ONLY when a new audio batch (`audio_seq`) arrives.
struct SoundstagePhosphorSurface {
    w: usize,
    h: usize,
    accum_rgb: Vec<[f32; 3]>,
    bgra_out: Vec<u8>,
    max_energy: f32,
    last_audio_seq: u64,
    lit_pixels: usize,
    band_inject_counts: [usize; 5],
}

impl SoundstagePhosphorSurface {
    fn new() -> Self {
        let count = SOUNDSTAGE_SURF_W * SOUNDSTAGE_SURF_H;
        Self {
            w: SOUNDSTAGE_SURF_W,
            h: SOUNDSTAGE_SURF_H,
            accum_rgb: vec![[0.0; 3]; count],
            bgra_out: vec![0u8; count * 4],
            max_energy: 0.0,
            last_audio_seq: 0,
            lit_pixels: 0,
            band_inject_counts: [0; 5],
        }
    }

    fn clear(&mut self) {
        self.accum_rgb.fill([0.0; 3]);
        self.bgra_out.fill(0);
        self.max_energy = 0.0;
        self.last_audio_seq = 0;
        self.lit_pixels = 0;
        self.band_inject_counts = [0; 5];
    }

    fn decay(&mut self, dt: f32) -> bool {
        let had_energy = self.max_energy > 0.0;
        if !had_energy {
            return false;
        }
        let k = (-7.8 * dt).exp();
        let mut max_e = 0.0f32;
        let mut lit = 0usize;
        for px in &mut self.accum_rgb {
            if px[0] == 0.0 && px[1] == 0.0 && px[2] == 0.0 {
                continue;
            }
            px[0] *= k;
            px[1] *= k;
            px[2] *= k;
            let e = px[0].max(px[1]).max(px[2]);
            if e < 1e-4 {
                *px = [0.0, 0.0, 0.0];
            } else {
                if e > max_e {
                    max_e = e;
                }
                if e > 0.005 {
                    lit += 1;
                }
            }
        }
        self.max_energy = max_e;
        self.lit_pixels = lit;
        if max_e == 0.0 {
            self.band_inject_counts = [0; 5];
        }
        true
    }

    fn splat_points(&mut self, band_pts: &[[f32; 3]], gain: f32, multicolor: bool) {
        const MONO_RGB: [f32; 3] = [96.0 / 255.0, 196.0 / 255.0, 1.0];
        const ENERGY: f32 = 0.56;

        let w = self.w;
        let h = self.h;
        let max_x = (w - 2) as f32;
        let max_y = (h - 2) as f32;
        let span_x = (w - 3) as f32;
        let span_y = (h - 4) as f32;

        for &[l, r, bf] in band_pts {
            if !l.is_finite() || !r.is_finite() {
                continue;
            }
            let (sx, sy) = map_lr_to_semicircle(l, r, gain);
            if sx.abs() + sy.abs() < 0.008 {
                continue;
            }
            let band = if bf.is_finite() {
                (bf.round() as usize).min(4)
            } else {
                0
            };
            self.band_inject_counts[band] = self.band_inject_counts[band].saturating_add(1);

            let rgb = if multicolor {
                let c = SOUNDSTAGE_BAND_COLORS[band];
                [c.r, c.g, c.b]
            } else {
                MONO_RGB
            };

            let u = (sx + 1.0) * 0.5;
            let v = 1.0 - sy.clamp(0.0, 1.0);
            let fx = (1.0 + u * span_x).clamp(1.0, max_x);
            let fy = (1.0 + v * span_y).clamp(1.0, max_y);
            let x0 = (fx.floor() as usize).min(w - 2);
            let y0 = (fy.floor() as usize).min(h - 2);
            let tx = (fx - (x0 as f32)).clamp(0.0, 1.0);
            let ty = (fy - (y0 as f32)).clamp(0.0, 1.0);

            let taps = [
                (x0, y0, ENERGY * (1.0 - tx) * (1.0 - ty)),
                (x0 + 1, y0, ENERGY * tx * (1.0 - ty)),
                (x0, y0 + 1, ENERGY * (1.0 - tx) * ty),
                (x0 + 1, y0 + 1, ENERGY * tx * ty),
            ];
            for (px_x, px_y, weight) in taps {
                if weight <= 1e-5 {
                    continue;
                }
                let idx = px_y * w + px_x;
                let cell = &mut self.accum_rgb[idx];
                let was_lit = cell[0].max(cell[1]).max(cell[2]) > 0.005;
                cell[0] = (cell[0] + rgb[0] * weight).min(6.0);
                cell[1] = (cell[1] + rgb[1] * weight).min(6.0);
                cell[2] = (cell[2] + rgb[2] * weight).min(6.0);
                let e = cell[0].max(cell[1]).max(cell[2]);
                if e > self.max_energy {
                    self.max_energy = e;
                }
                if !was_lit && e > 0.005 {
                    self.lit_pixels += 1;
                }
            }
        }
    }

    fn pack_bgra(&mut self) {
        for (px, out) in self.accum_rgb.iter().zip(self.bgra_out.chunks_exact_mut(4)) {
            let lum = px[0].max(px[1]).max(px[2]);
            if lum <= 1e-4 {
                out[0] = 0;
                out[1] = 0;
                out[2] = 0;
                out[3] = 0;
                continue;
            }
            let a = (1.0 - (-lum * 1.40).exp()).clamp(0.0, 0.96);
            let inv = 1.0 / lum;
            let core_lift = (1.0 - (-lum * 0.26).exp()).clamp(0.0, 0.26);
            let nr = (px[0] * inv * (1.0 - core_lift) + core_lift).clamp(0.0, 1.0);
            let ng = (px[1] * inv * (1.0 - core_lift) + core_lift).clamp(0.0, 1.0);
            let nb = (px[2] * inv * (1.0 - core_lift) + core_lift).clamp(0.0, 1.0);
            out[0] = (nb * a * 255.0 + 0.5).min(255.0) as u8;
            out[1] = (ng * a * 255.0 + 0.5).min(255.0) as u8;
            out[2] = (nr * a * 255.0 + 0.5).min(255.0) as u8;
            out[3] = (a * 255.0 + 0.5).min(255.0) as u8;
        }
    }

    /// Samples maximum phosphor luminance inside normalized semicircle region `sx in [x0, x1]`.
    #[cfg(test)]
    fn region_max_energy(&self, sx_lo: f32, sx_hi: f32) -> f32 {
        let span_x = (self.w - 3) as f32;
        let x0 = (1.0 + ((sx_lo + 1.0) * 0.5).clamp(0.0, 1.0) * span_x).floor() as usize;
        let x1 = ((1.0 + ((sx_hi + 1.0) * 0.5).clamp(0.0, 1.0) * span_x).ceil() as usize)
            .min(self.w - 1);
        let mut best = 0.0f32;
        for y in 0..self.h {
            let row = y * self.w;
            for x in x0..=x1 {
                let p = self.accum_rgb[row + x];
                let e = p[0].max(p[1]).max(p[2]);
                if e > best {
                    best = e;
                }
            }
        }
        best
    }

    fn snapshot_lit_coords(&self) -> Vec<(f32, f32, f32)> {
        let mut out = Vec::new();
        let span_x = (self.w - 3) as f32;
        let span_y = (self.h - 4) as f32;
        for x in 0..self.w {
            let sx = (((x as f32) - 1.0) / span_x) * 2.0 - 1.0;
            for y in 0..self.h {
                let p = self.accum_rgb[y * self.w + x];
                let e = p[0].max(p[1]).max(p[2]);
                if e > 0.005 {
                    let sy = 1.0 - (((y as f32) - 1.0) / span_y);
                    out.push((sx, sy.clamp(0.0, 1.0), e));
                }
            }
        }
        out
    }
}

/// Full-circle 360-degree unfolded M/S Lissajous pinpoint phosphor surface for `SoundfieldLab`.
struct LissajousPhosphorSurface {
    w: usize,
    h: usize,
    accum_rgb: Vec<[f32; 3]>,
    bgra_out: Vec<u8>,
    max_energy: f32,
    last_audio_seq: u64,
    lit_pixels: usize,
}

impl LissajousPhosphorSurface {
    fn new() -> Self {
        let count = SF_LISSAJOUS_W * SF_LISSAJOUS_H;
        Self {
            w: SF_LISSAJOUS_W,
            h: SF_LISSAJOUS_H,
            accum_rgb: vec![[0.0; 3]; count],
            bgra_out: vec![0u8; count * 4],
            max_energy: 0.0,
            last_audio_seq: 0,
            lit_pixels: 0,
        }
    }

    fn clear(&mut self) {
        self.accum_rgb.fill([0.0; 3]);
        self.bgra_out.fill(0);
        self.max_energy = 0.0;
        self.last_audio_seq = 0;
        self.lit_pixels = 0;
    }

    fn decay(&mut self, dt: f32) -> bool {
        if self.max_energy <= 0.0 {
            return false;
        }
        let k = (-7.8 * dt).exp();
        let mut max_e = 0.0f32;
        let mut lit = 0usize;
        for px in &mut self.accum_rgb {
            if px[0] == 0.0 && px[1] == 0.0 && px[2] == 0.0 {
                continue;
            }
            px[0] *= k;
            px[1] *= k;
            px[2] *= k;
            let e = px[0].max(px[1]).max(px[2]);
            if e < 1e-4 {
                *px = [0.0, 0.0, 0.0];
            } else {
                if e > max_e {
                    max_e = e;
                }
                if e > 0.005 {
                    lit += 1;
                }
            }
        }
        self.max_energy = max_e;
        self.lit_pixels = lit;
        true
    }

    fn splat_points(&mut self, band_pts: &[[f32; 3]], gain: f32, multicolor: bool) {
        const MONO_RGB: [f32; 3] = [96.0 / 255.0, 196.0 / 255.0, 1.0];
        const ENERGY: f32 = 0.56;

        let w = self.w;
        let h = self.h;
        let max_x = (w - 2) as f32;
        let max_y = (h - 2) as f32;
        let span_x = (w - 3) as f32;
        let span_y = (h - 3) as f32;

        for &[l, r, bf] in band_pts {
            if !l.is_finite() || !r.is_finite() {
                continue;
            }
            let (sx, sy) = map_lr_to_full_lissajous(l, r, gain);
            if sx.abs() + sy.abs() < 0.008 {
                continue;
            }
            let band = if bf.is_finite() {
                (bf.round() as usize).min(4)
            } else {
                0
            };
            let rgb = if multicolor {
                let c = SOUNDSTAGE_BAND_COLORS[band];
                [c.r, c.g, c.b]
            } else {
                MONO_RGB
            };

            let u = (sx + 1.0) * 0.5;
            let v = (1.0 - sy) * 0.5;
            let fx = (1.0 + u * span_x).clamp(1.0, max_x);
            let fy = (1.0 + v * span_y).clamp(1.0, max_y);
            let x0 = (fx.floor() as usize).min(w - 2);
            let y0 = (fy.floor() as usize).min(h - 2);
            let tx = (fx - (x0 as f32)).clamp(0.0, 1.0);
            let ty = (fy - (y0 as f32)).clamp(0.0, 1.0);

            let taps = [
                (x0, y0, ENERGY * (1.0 - tx) * (1.0 - ty)),
                (x0 + 1, y0, ENERGY * tx * (1.0 - ty)),
                (x0, y0 + 1, ENERGY * (1.0 - tx) * ty),
                (x0 + 1, y0 + 1, ENERGY * tx * ty),
            ];
            for (px_x, px_y, weight) in taps {
                if weight <= 1e-5 {
                    continue;
                }
                let idx = px_y * w + px_x;
                let cell = &mut self.accum_rgb[idx];
                let was_lit = cell[0].max(cell[1]).max(cell[2]) > 0.005;
                cell[0] = (cell[0] + rgb[0] * weight).min(6.0);
                cell[1] = (cell[1] + rgb[1] * weight).min(6.0);
                cell[2] = (cell[2] + rgb[2] * weight).min(6.0);
                let e = cell[0].max(cell[1]).max(cell[2]);
                if e > self.max_energy {
                    self.max_energy = e;
                }
                if !was_lit && e > 0.005 {
                    self.lit_pixels += 1;
                }
            }
        }
    }

    fn pack_bgra(&mut self) {
        for (px, out) in self.accum_rgb.iter().zip(self.bgra_out.chunks_exact_mut(4)) {
            let lum = px[0].max(px[1]).max(px[2]);
            if lum <= 1e-4 {
                out[0] = 0;
                out[1] = 0;
                out[2] = 0;
                out[3] = 0;
                continue;
            }
            let a = (1.0 - (-lum * 1.40).exp()).clamp(0.0, 0.96);
            let inv = 1.0 / lum;
            let core_lift = (1.0 - (-lum * 0.26).exp()).clamp(0.0, 0.26);
            let nr = (px[0] * inv * (1.0 - core_lift) + core_lift).clamp(0.0, 1.0);
            let ng = (px[1] * inv * (1.0 - core_lift) + core_lift).clamp(0.0, 1.0);
            let nb = (px[2] * inv * (1.0 - core_lift) + core_lift).clamp(0.0, 1.0);
            out[0] = (nb * a * 255.0 + 0.5).min(255.0) as u8;
            out[1] = (ng * a * 255.0 + 0.5).min(255.0) as u8;
            out[2] = (nr * a * 255.0 + 0.5).min(255.0) as u8;
            out[3] = (a * 255.0 + 0.5).min(255.0) as u8;
        }
    }

    #[cfg(test)]
    fn lower_half_max_energy(&self) -> f32 {
        let mut best = 0.0f32;
        for y in (self.h / 2 + 4)..self.h {
            let row = y * self.w;
            for x in 0..self.w {
                let p = self.accum_rgb[row + x];
                let e = p[0].max(p[1]).max(p[2]);
                if e > best {
                    best = e;
                }
            }
        }
        best
    }
}

/// Scrolling 160x112 stereo azimuth pan history waterfall (`声像瀑布`) with zero per-frame allocations.
struct PanWaterfallSurface {
    w: usize,
    h: usize,
    bgra_out: Vec<u8>,
    row_rgb: Vec<[f32; 3]>,
    last_audio_seq: u64,
    idle_acc: f32,
    has_content: bool,
}

impl PanWaterfallSurface {
    fn new() -> Self {
        Self {
            w: SF_PAN_WF_W,
            h: SF_PAN_WF_H,
            bgra_out: vec![0u8; SF_PAN_WF_W * SF_PAN_WF_H * 4],
            row_rgb: vec![[0.0; 3]; SF_PAN_WF_W],
            last_audio_seq: 0,
            idle_acc: 0.0,
            has_content: false,
        }
    }

    fn clear(&mut self) {
        self.bgra_out.fill(0);
        self.row_rgb.fill([0.0; 3]);
        self.last_audio_seq = 0;
        self.idle_acc = 0.0;
        self.has_content = false;
    }

    fn shift_down_one_row(&mut self) {
        let row_bytes = self.w * 4;
        self.bgra_out
            .copy_within(0..((self.h - 1) * row_bytes), row_bytes);
        self.bgra_out[0..row_bytes].fill(0);
    }

    fn push_points(&mut self, band_pts: &[[f32; 3]], gain: f32, multicolor: bool) {
        const MONO_RGB: [f32; 3] = [96.0 / 255.0, 196.0 / 255.0, 1.0];
        self.shift_down_one_row();
        self.row_rgb.fill([0.0; 3]);

        let max_bin = (self.w - 2) as f32;
        for &[l, r, bf] in band_pts {
            if !l.is_finite() || !r.is_finite() {
                continue;
            }
            let (sx, sy) = map_lr_to_semicircle(l, r, gain);
            let mag = (sx * sx + sy * sy).sqrt();
            if mag < 0.008 {
                continue;
            }
            let band = if bf.is_finite() {
                (bf.round() as usize).min(4)
            } else {
                0
            };
            let rgb = if multicolor {
                let c = SOUNDSTAGE_BAND_COLORS[band];
                [c.r, c.g, c.b]
            } else {
                MONO_RGB
            };
            let pan = (sx.atan2(sy.max(1e-5)) / (PI * 0.42)).clamp(-1.0, 1.0);
            let fbin = ((pan + 1.0) * 0.5 * max_bin).clamp(0.0, max_bin);
            let b0 = fbin.floor() as usize;
            let frac = fbin - (b0 as f32);
            let w0 = mag * 0.34 * (1.0 - frac);
            let w1 = mag * 0.34 * frac;
            for ch in 0..3 {
                self.row_rgb[b0][ch] = (self.row_rgb[b0][ch] + rgb[ch] * w0).min(4.0);
                self.row_rgb[b0 + 1][ch] = (self.row_rgb[b0 + 1][ch] + rgb[ch] * w1).min(4.0);
            }
        }

        let mut any_lit = false;
        for (x, px) in self.row_rgb.iter().enumerate() {
            let lum = px[0].max(px[1]).max(px[2]);
            let dst = x * 4;
            if lum <= 1e-4 {
                self.bgra_out[dst] = 0;
                self.bgra_out[dst + 1] = 0;
                self.bgra_out[dst + 2] = 0;
                self.bgra_out[dst + 3] = 0;
                continue;
            }
            any_lit = true;
            let a = (1.0 - (-lum * 1.35).exp()).clamp(0.0, 0.95);
            let inv = 1.0 / lum;
            let lift = (1.0 - (-lum * 0.28).exp()).clamp(0.0, 0.28);
            let nr = (px[0] * inv * (1.0 - lift) + lift).clamp(0.0, 1.0);
            let ng = (px[1] * inv * (1.0 - lift) + lift).clamp(0.0, 1.0);
            let nb = (px[2] * inv * (1.0 - lift) + lift).clamp(0.0, 1.0);
            self.bgra_out[dst] = (nb * a * 255.0 + 0.5).min(255.0) as u8;
            self.bgra_out[dst + 1] = (ng * a * 255.0 + 0.5).min(255.0) as u8;
            self.bgra_out[dst + 2] = (nr * a * 255.0 + 0.5).min(255.0) as u8;
            self.bgra_out[dst + 3] = (a * 255.0 + 0.5).min(255.0) as u8;
        }
        if any_lit {
            self.has_content = true;
        }
        self.idle_acc = 0.0;
    }

    fn step_idle(&mut self, dt: f32) {
        if !self.has_content {
            return;
        }
        self.idle_acc += dt;
        while self.idle_acc >= (1.0 / 30.0) {
            self.idle_acc -= 1.0 / 30.0;
            self.shift_down_one_row();
            if self.bgra_out.iter().skip(3).step_by(4).all(|&a| a == 0) {
                self.has_content = false;
                self.idle_acc = 0.0;
                break;
            }
        }
    }

    fn non_zero_alpha_count(&self) -> usize {
        self.bgra_out.iter().skip(3).step_by(4).filter(|&&a| a > 0).count()
    }
}

/// Dedicated state for `VizStyle::SoundfieldLab` (`全景声场`) multi-instrument studio.
struct SoundfieldLabState {
    lissajous: LissajousPhosphorSurface,
    pan_wf: PanWaterfallSurface,
    rose_pan: [f32; 32],
    rose_mag: [f32; 32],
    rose_centroid_pan: f32,
    raw_band_corr: [f32; 5],
    raw_band_width: [f32; 5],
    raw_band_balance: [f32; 5],
    raw_band_energy: [f32; 5],
    band_corr: [f32; 5],
    band_width: [f32; 5],
    band_balance: [f32; 5],
    band_energy: [f32; 5],
    last_metrics_seq: u64,
}

impl SoundfieldLabState {
    fn new() -> Self {
        Self {
            lissajous: LissajousPhosphorSurface::new(),
            pan_wf: PanWaterfallSurface::new(),
            rose_pan: [0.0; 32],
            rose_mag: [0.0; 32],
            rose_centroid_pan: 0.0,
            raw_band_corr: [0.0; 5],
            raw_band_width: [0.0; 5],
            raw_band_balance: [0.0; 5],
            raw_band_energy: [0.0; 5],
            band_corr: [0.0; 5],
            band_width: [0.0; 5],
            band_balance: [0.0; 5],
            band_energy: [0.0; 5],
            last_metrics_seq: 0,
        }
    }

    fn clear(&mut self) {
        self.lissajous.clear();
        self.pan_wf.clear();
        self.rose_pan.fill(0.0);
        self.rose_mag.fill(0.0);
        self.rose_centroid_pan = 0.0;
        self.raw_band_corr.fill(0.0);
        self.raw_band_width.fill(0.0);
        self.raw_band_balance.fill(0.0);
        self.raw_band_energy.fill(0.0);
        self.band_corr.fill(0.0);
        self.band_width.fill(0.0);
        self.band_balance.fill(0.0);
        self.band_energy.fill(0.0);
        self.last_metrics_seq = 0;
    }

    fn has_settling(&self) -> bool {
        self.lissajous.max_energy > 0.005
            || self.rose_mag.iter().any(|&v| v > 0.008)
            || self.band_energy.iter().any(|&v| v > 0.008)
            || self.band_width.iter().any(|&v| v > 0.5)
    }

    fn ingest_band_metrics(&mut self, band_pts: &[[f32; 3]]) {
        let mut sum_lr = [0.0f32; 5];
        let mut sum_l2 = [0.0f32; 5];
        let mut sum_r2 = [0.0f32; 5];
        let mut sum_m2 = [0.0f32; 5];
        let mut sum_s2 = [0.0f32; 5];
        let mut counts = [0u32; 5];

        for &[l, r, bf] in band_pts {
            if !l.is_finite() || !r.is_finite() {
                continue;
            }
            let b = if bf.is_finite() {
                (bf.round() as usize).min(4)
            } else {
                0
            };
            sum_lr[b] += l * r;
            sum_l2[b] += l * l;
            sum_r2[b] += r * r;
            let m = l + r;
            let s = r - l;
            sum_m2[b] += m * m;
            sum_s2[b] += s * s;
            counts[b] += 1;
        }

        for b in 0..5 {
            if counts[b] > 0 && (sum_l2[b] + sum_r2[b]) > 1e-8 {
                let denom = (sum_l2[b] * sum_r2[b]).sqrt();
                self.raw_band_corr[b] = if denom > 1e-8 {
                    (sum_lr[b] / denom).clamp(-1.0, 1.0)
                } else {
                    0.0
                };
                self.raw_band_width[b] =
                    ((sum_s2[b] / (sum_m2[b] + sum_s2[b] + 1e-8)).sqrt() * 140.0).clamp(0.0, 100.0);
                let inv_n = 1.0 / (counts[b] as f32);
                let rms_l = (sum_l2[b] * inv_n).sqrt();
                let rms_r = (sum_r2[b] * inv_n).sqrt();
                self.raw_band_balance[b] =
                    ((rms_r - rms_l) / (rms_l + rms_r + 1e-6)).clamp(-1.0, 1.0);
                self.raw_band_energy[b] = ((rms_l + rms_r) * 1.4).clamp(0.0, 1.0);
            } else {
                self.raw_band_energy[b] = 0.0;
                self.raw_band_width[b] = 0.0;
                self.raw_band_balance[b] = 0.0;
                self.raw_band_corr[b] = 0.0;
            }
        }
    }

    fn smooth_band_metrics(&mut self, dt: f32, active: bool) {
        let k = (1.0 - (-8.5 * dt).exp()).clamp(0.04, 1.0);
        let rel = (1.0 - (-4.5 * dt).exp()).clamp(0.02, 1.0);
        for b in 0..5 {
            let (tc, tw, tb, te) = if active {
                (
                    self.raw_band_corr[b],
                    self.raw_band_width[b],
                    self.raw_band_balance[b],
                    self.raw_band_energy[b],
                )
            } else {
                (0.0, 0.0, 0.0, 0.0)
            };
            let fk = if active { k } else { rel };
            self.band_corr[b] += (tc - self.band_corr[b]) * fk;
            self.band_width[b] += (tw - self.band_width[b]) * fk;
            self.band_balance[b] += (tb - self.band_balance[b]) * fk;
            self.band_energy[b] += (te - self.band_energy[b]) * fk;
            if !active {
                if self.band_corr[b].abs() < 1e-3 {
                    self.band_corr[b] = 0.0;
                }
                if self.band_width[b] < 0.05 {
                    self.band_width[b] = 0.0;
                }
                if self.band_balance[b].abs() < 1e-3 {
                    self.band_balance[b] = 0.0;
                }
                if self.band_energy[b] < 1e-3 {
                    self.band_energy[b] = 0.0;
                }
            }
        }
    }
}

/// State for the Cloudy Analysis Deck (`云析仪表`, inspired by `nya-owo/cloudy`).
struct CloudyAnalysisState {
    vinyl_angle_deg: f32,
    vinyl_spin: f32,
    spec_l: [f32; 64],
    spec_r: [f32; 64],
    peaks_l: [f32; 64],
    peaks_r: [f32; 64],
    gram_bgra: Vec<u8>,
    gram_acc: f32,
    loud_ring: [f32; 240],
    loud_head: usize,
    loud_count: usize,
    loud_acc: f32,
    loud_shown: f32,
    loud_peak: f32,
    lv_l: f32,
    lv_r: f32,
    hold_l: f32,
    hold_r: f32,
    smooth_bal: f32,
    smooth_corr: f32,
    smooth_wid: f32,
    beat_flash: f32,
}

impl CloudyAnalysisState {
    fn new() -> Self {
        Self {
            vinyl_angle_deg: 0.0,
            vinyl_spin: 0.0,
            spec_l: [0.0; 64],
            spec_r: [0.0; 64],
            peaks_l: [0.0; 64],
            peaks_r: [0.0; 64],
            gram_bgra: vec![0u8; CLOUDY_GRAM_W * CLOUDY_GRAM_H * 4],
            gram_acc: 0.0,
            loud_ring: [0.0; 240],
            loud_head: 0,
            loud_count: 0,
            loud_acc: 0.0,
            loud_shown: 0.0,
            loud_peak: 0.0,
            lv_l: 0.0,
            lv_r: 0.0,
            hold_l: 0.0,
            hold_r: 0.0,
            smooth_bal: 0.0,
            smooth_corr: 1.0,
            smooth_wid: 0.0,
            beat_flash: 0.0,
        }
    }

    fn clear(&mut self) {
        self.spec_l.fill(0.0);
        self.spec_r.fill(0.0);
        self.peaks_l.fill(0.0);
        self.peaks_r.fill(0.0);
        self.gram_bgra.fill(0);
        self.gram_acc = 0.0;
        self.loud_ring.fill(0.0);
        self.loud_head = 0;
        self.loud_count = 0;
        self.loud_acc = 0.0;
        self.loud_shown = 0.0;
        self.loud_peak = 0.0;
        self.lv_l = 0.0;
        self.lv_r = 0.0;
        self.hold_l = 0.0;
        self.hold_r = 0.0;
        self.beat_flash = 0.0;
    }

    fn has_settling(&self) -> bool {
        self.vinyl_spin > 0.015
            || self.beat_flash > 0.02
            || self.loud_shown > 0.01
            || self.lv_l > 0.01
            || self.lv_r > 0.01
            || self.spec_l.iter().any(|&v| v > 0.008)
            || self.spec_r.iter().any(|&v| v > 0.008)
    }

    fn push_gram_column(&mut self, accent: Color) {
        let row_bytes = CLOUDY_GRAM_W * 4;
        for y in 0..CLOUDY_GRAM_H {
            let off = y * row_bytes;
            self.gram_bgra.copy_within((off + 4)..(off + row_bytes), off);
            let b = (((CLOUDY_GRAM_H - 1 - y) * 63) / (CLOUDY_GRAM_H - 1)).min(63);
            let mono = ((self.spec_l[b] + self.spec_r[b]) * 0.5).clamp(0.0, 1.0);
            let lv = mono.powf(1.55);
            let dst = off + (CLOUDY_GRAM_W - 1) * 4;
            if lv < 0.025 {
                self.gram_bgra[dst] = 0;
                self.gram_bgra[dst + 1] = 0;
                self.gram_bgra[dst + 2] = 0;
                self.gram_bgra[dst + 3] = 0;
            } else {
                let col = accent.lerp(Color::rgb(255, 255, 255), lv * 0.72);
                let a = (lv * 1.18).clamp(0.0, 0.96);
                self.gram_bgra[dst] = (col.b * a * 255.0 + 0.5).min(255.0) as u8;
                self.gram_bgra[dst + 1] = (col.g * a * 255.0 + 0.5).min(255.0) as u8;
                self.gram_bgra[dst + 2] = (col.r * a * 255.0 + 0.5).min(255.0) as u8;
                self.gram_bgra[dst + 3] = (a * 255.0 + 0.5).min(255.0) as u8;
            }
        }
    }
}

/// Default monochrome Soundstage phosphor color (luminous studio sky-cyan)
pub const SOUNDSTAGE_MONO_BLUE: Color = Color::rgb(96, 196, 255);

/// 5 frequency-band Soundstage palette from Bass (Low) to Treble (High)
pub const SOUNDSTAGE_BAND_COLORS: [Color; 5] = [
    Color::rgb(255, 88, 66),   // 0: Sub / Bass (20–160 Hz) — Warm Red-Orange
    Color::rgb(255, 190, 56),  // 1: Low-Mid (160–500 Hz) — Amber Gold
    Color::rgb(52, 214, 118),  // 2: Mid (500–2000 Hz) — Emerald Green
    Color::rgb(50, 184, 242),  // 3: High-Mid (2–6 kHz) — Cyan Blue
    Color::rgb(196, 108, 255), // 4: Treble (6 kHz+) — Violet Magenta
];

pub const SOUNDSTAGE_BAND_LABELS: [&str; 5] = ["低", "中低", "中", "中高", "高"];

#[inline]
pub fn soundstage_band_color(band: u8) -> Color {
    SOUNDSTAGE_BAND_COLORS[(band as usize).min(4)]
}

/// Computes the adaptive spectrogram & FFT display frequency ceiling:
/// - Defaults to `min(24 kHz, nyquist)` so standard 44.1/48 kHz music fills the full chart cleanly.
/// - Automatically expands to `48 kHz` or `96 kHz` (clamped to `nyquist`) when real ultrasonic
///   signal energy (`> -78 dBFS` across adjacent bins) is detected above `24.5 kHz` / `48.5 kHz`.
/// - Resets cleanly back to `24 kHz` when `analyzed_frames < 2` (track switch / Reset).
pub fn compute_adaptive_display_max_hz(
    cur_max_hz: f32,
    nyquist_hz: f32,
    inst_db: &[f32],
    peak_db: &[f32],
    cutoff_hz: f32,
    analyzed_frames: u64,
) -> f32 {
    let nyq = nyquist_hz.max(8_000.0);
    let base = nyq.min(24_000.0);
    if nyq <= 24_800.0 {
        return nyq;
    }
    if analyzed_frames < 2 {
        return base;
    }

    let mut target = cur_max_hz.clamp(base, nyq);
    let has_band_energy = |bins: &[f32], lo_hz: f32, hi_hz: f32, thresh_db: f32| -> bool {
        let n = bins.len();
        if n < 32 || lo_hz >= nyq {
            return false;
        }
        let b0 = (((lo_hz / nyq) * (n as f32)).floor() as usize).clamp(1, n - 1);
        let b1 = (((hi_hz.min(nyq) / nyq) * (n as f32)).ceil() as usize).clamp(b0 + 1, n);
        let mut hits = 0usize;
        for b in b0..b1 {
            if bins[b] >= thresh_db {
                hits += 1;
                if hits >= 2 {
                    return true;
                }
            }
        }
        false
    };

    let ultra_48 = cutoff_hz > 48_500.0
        || has_band_energy(peak_db, 48_500.0, nyq, -78.0)
        || has_band_energy(inst_db, 48_500.0, nyq, -74.0);
    let ultra_24 = cutoff_hz > 24_500.0
        || has_band_energy(peak_db, 24_500.0, 48_500.0, -78.0)
        || has_band_energy(inst_db, 24_500.0, 48_500.0, -74.0);

    if ultra_48 {
        target = target.max(nyq.min(96_000.0));
    } else if ultra_24 {
        target = target.max(nyq.min(48_000.0));
    }
    target.clamp(base, nyq)
}

pub struct VisualizerState {
    pub style: VizStyle,
    /// `0` = Default 3D Luminescent Cuboid Matrix Core,
    /// `1` = Classic RBMK-1000 Cherenkov Control Rods (click reactor viewport to toggle!)
    pub reactor_sub_style: u8,
    pub time_sec: f32,
    pub last_dt_sec: f32,
    ambient_phase: f32,
    silk_phase: f32,
    ambient_blend: f32,
    inertia_bass: f32,
    inertia_mid: f32,
    inertia_high: f32,
    inertia_beat_pulse: f32,
    inertia_groove: f32,
    inertia_bpm_norm: f32,
    inertia_spec_64: [f32; 64],
    inertia_radial_120: [f32; 120],
    inertia_spec_32: [f32; 32],
    last_reduce_motion: bool,

    // Style 0 & 1: Audio Quality Inspector + Dedicated Soundfield Lab
    soundstage_surface: SoundstagePhosphorSurface,
    soundfield_lab: SoundfieldLabState,
    /// `false` (default) = clean studio blue monochrome dots; `true` = 5 frequency-band colors.
    pub soundstage_multicolor: bool,
    soundstage_gain: f32,
    soundstage_rms_ema: f32,
    adaptive_max_hz: f32,
    smooth_lvl_l: f32,
    smooth_lvl_r: f32,
    wave_fade: f32,
    last_wave_l: Vec<f32>,
    last_wave_r: Vec<f32>,
    soundstage_arcs_cache: (u32, u32, u32, [Vec<(f32, f32)>; 3]),

    // Style 2: Authentic osu!lazer (GPU shader + OsuLogo.cs / LogoVisualisation.cs physics)
    osu_bars: [f32; 200],
    osu_index_offset: usize,
    osu_update_acc: f32,
    osu_rot: f32,
    emblem_scale: f32,
    emblem_vel: f32,
    osu_tri_scroll_bg: f32,
    osu_tri_scroll_disc: f32,
    osu_tri_vel: f32,
    osu_beat_tuck: f32,
    osu_beat_tuck_age: f32,
    osu_beat_tuck_amp: f32,
    osu_amp_scale: f32,
    osu_hover_scale: f32,
    osu_hover_vel: f32,
    osu_drag_offset: [f32; 2],
    osu_drag_vel: [f32; 2],
    osu_dragging: bool,
    osu_ripple_age: f32,
    osu_impact_age: f32,
    osu_flash_alpha: f32,
    osu_vis_alpha: f32,
    osu_beat_count: u64,
    particles: Vec<OsuParticle>,

    // Style 3: Native D3D11 HLSL AudioLink GPU Bus + 3 Selectable Demos
    audiolink_bus: AudioLinkBus,
    audiolink_demo: AudioLinkDemo,
    audiolink_time: f32,
    audiolink_last_accent: Color,

    // Style 2: Reactor Core (3D Matrix Core + RBMK-1000 Control Rods)
    rods: Vec<ReactorRod>,
    matrix_pillars: Vec<MatrixPillar>,
    reactor_agc: f32,
    broadband_ema: f32,
    bass_ema: f32,
    mid_ema: f32,
    high_ema: f32,
    shockwave_radius: f32,
    shockwave_strength: f32,
    matrix_kick_cd: f32,
    flux_cooldown_sec: f32,
    onset_counter: u32,
    elena_ring_cache: (u32, u32, u32, u32, Vec<(f32, f32)>),
    pub last_matrix_drawn_count: usize,

    // Styles 3 & 4: Authentic Windows XP WMP 9/10 Engines
    wmp_bars: WmpBarsWavesEngine,
    wmp_alchemy: WmpAlchemyEngine,

    // Style 5: Cloudy Analysis Deck
    cloudy_analysis: CloudyAnalysisState,
    cloudy_last_accent: Color,

    // Style 6: Cloudy Living Backdrop (GPU HLSL Silk / Pool / Latent)
    cloudy_preset: CloudyBackdropPreset,
    cloudy_mesh_time: f32,
    pool_drops: [[f32; 4]; 8],
    pool_drop_cursor: usize,
    pool_leaves: [[f32; 4]; 6],
    silk_pointer: [f32; 4],
    silk_pull: [f32; 2],
    last_hover_norm: (f32, f32),
    drop_cooldown: f32,

    // Style 7: Folia Pendolo Astronomical Clockwork
    pendolo_main_angle: f32,
    pendolo_beat_angle: f32,
    pendolo_beat_vel: f32,
    pendolo_wave_r: f32,
    pendolo_wave_alpha: f32,
    pendolo_stars: Vec<(f32, f32, f32, f32)>,

    // Style 8: Folia Lumiere Stage + 3D Diorama Dot Polyhedra
    lumiere_motes: Vec<LumiereMote>,
    lumiere_cubes: Vec<LumiereCube>,
    lumiere_ripples: Vec<(f32, f32, f32, f32)>,

    /// Reusable polyline scratch buffers to eliminate per-frame heap allocations
    scratch_pts_a: Vec<(f32, f32)>,
    scratch_pts_b: Vec<(f32, f32)>,
    pub hit_zones: Vec<VizHitZone>,
}

impl Default for VisualizerState {
    fn default() -> Self {
        let mut particles = Vec::with_capacity(64);
        for i in 0..64 {
            let seed = (i as f32) * 1.618_034;
            particles.push(OsuParticle {
                angle: (seed * TAU) % TAU,
                dist_norm: ((i as f32) / 64.0).fract(),
                speed: 0.14 + ((i * 7 % 13) as f32) * 0.018,
                size: 1.3 + ((i * 3 % 5) as f32) * 0.50,
                alpha: 0.28 + ((i * 5 % 7) as f32) * 0.08,
            });
        }

        // Build RBMK-1000 circular 15x15 biological shield core map (~177 channels)
        let mut rods = Vec::with_capacity(185);
        for gy in -7i32..=7 {
            for gx in -7i32..=7 {
                let r2 = (gx * gx + gy * gy) as f32;
                if r2 <= 53.5 {
                    let dist_norm = (r2.sqrt() / 7.32).clamp(0.0, 1.0);
                    let angle = (gy as f32).atan2(gx as f32);
                    let rod_kind = if (gx + gy * 2).rem_euclid(7) == 0 {
                        1
                    } else if (gx * 3 - gy).rem_euclid(11) == 0 {
                        2
                    } else if gx == 0 && gy == 0 || (gx.abs() == 3 && gy.abs() == 3) {
                        3
                    } else {
                        0
                    };
                    rods.push(ReactorRod {
                        gx,
                        gy,
                        dist_norm,
                        angle,
                        rod_kind,
                        z: 0.0,
                        vz: 0.0,
                    });
                }
            }
        }
        rods.sort_by_key(|r| r.gx + r.gy);

        // Build high-density 37x37 (1,369 cuboids) isometric luminescent matrix core
        let mut matrix_pillars = Vec::with_capacity(37 * 37);
        for gy in -18i32..=18 {
            for gx in -18i32..=18 {
                let r = ((gx * gx + gy * gy) as f32).sqrt();
                let dist_norm = (r / 18.8).clamp(0.0, 1.38);
                let angle = (gy as f32).atan2(gx as f32);
                let hash = ((gx * 73856093) ^ (gy * 19349663)).unsigned_abs();
                let seed = ((hash % 1000) as f32) / 1000.0;
                matrix_pillars.push(MatrixPillar {
                    gx,
                    gy,
                    dist_norm,
                    angle,
                    seed,
                    z: 0.0,
                    vz: 0.0,
                });
            }
        }
        matrix_pillars.sort_by_key(|p| p.gx + p.gy);

        // Folia Pendolo 64 twinkling astronomical stars
        let mut pendolo_stars = Vec::with_capacity(64);
        for i in 0..64 {
            let f = i as f32;
            let nx = ((f * 0.754_877).fract()).clamp(0.02, 0.98);
            let ny = ((f * 0.569_840 + 0.13).fract()).clamp(0.03, 0.97);
            let sz = 0.9 + ((i * 5 % 7) as f32) * 0.30;
            let ph = (f * 2.399_963) % TAU;
            pendolo_stars.push((nx, ny, sz, ph));
        }

        // Folia Lumiere 48 drifting luminous dust motes
        let mut lumiere_motes = Vec::with_capacity(48);
        for i in 0..48 {
            let f = i as f32;
            lumiere_motes.push(LumiereMote {
                nx: (f * 0.618_034).fract(),
                ny: (f * 0.381_966 + 0.11).fract(),
                vx: (((i * 7 % 11) as f32) - 5.0) * 0.0045,
                vy: -0.014 - ((i * 3 % 7) as f32) * 0.0035,
                size: 1.1 + ((i * 5 % 5) as f32) * 0.45,
                phase: f * 1.91,
            });
        }

        // Folia Lumiere 10 floating 3D dot-wireframe polyhedra in parallax depth
        let mut lumiere_cubes = Vec::with_capacity(10);
        const CUBE_LAYOUT: [(f32, f32, f32, f32); 10] = [
            (0.11, 0.34, 0.94, 34.0),
            (0.24, 0.25, 0.62, 24.0),
            (0.17, 0.58, 0.52, 20.0),
            (0.36, 0.68, 0.70, 26.0),
            (0.46, 0.22, 0.74, 27.0),
            (0.55, 0.62, 0.55, 22.0),
            (0.64, 0.38, 0.50, 20.0),
            (0.79, 0.28, 0.66, 25.0),
            (0.87, 0.44, 0.88, 33.0),
            (0.92, 0.66, 1.00, 38.0),
        ];
        for (idx, &(nx, ny, depth, size)) in CUBE_LAYOUT.iter().enumerate() {
            let fi = idx as f32;
            lumiere_cubes.push(LumiereCube {
                nx,
                ny,
                depth,
                size,
                rx: fi * 0.71,
                ry: fi * 1.13,
                rz: fi * 0.47,
                vrx: 0.26 + ((idx * 3 % 5) as f32) * 0.07,
                vry: 0.34 + ((idx * 7 % 5) as f32) * 0.08,
                vrz: 0.14 + ((idx * 2 % 4) as f32) * 0.05,
                bob_phase: fi * 1.45,
                zone: idx % 5,
            });
        }

        Self {
            style: VizStyle::AudioInspector,
            reactor_sub_style: 0,
            time_sec: 0.0,
            last_dt_sec: 1.0 / 60.0,
            ambient_phase: 0.0,
            silk_phase: 0.0,
            ambient_blend: 0.0,
            inertia_bass: 0.0,
            inertia_mid: 0.0,
            inertia_high: 0.0,
            inertia_beat_pulse: 0.0,
            inertia_groove: 0.0,
            inertia_bpm_norm: 0.0,
            inertia_spec_64: [0.0; 64],
            inertia_radial_120: [0.0; 120],
            inertia_spec_32: [0.0; 32],
            last_reduce_motion: false,
            soundstage_surface: SoundstagePhosphorSurface::new(),
            soundfield_lab: SoundfieldLabState::new(),
            soundstage_multicolor: false,
            soundstage_gain: 1.28,
            soundstage_rms_ema: 0.18,
            adaptive_max_hz: 24_000.0,
            smooth_lvl_l: 0.0,
            smooth_lvl_r: 0.0,
            wave_fade: 0.0,
            last_wave_l: Vec::new(),
            last_wave_r: Vec::new(),
            soundstage_arcs_cache: (0, 0, 0, [Vec::new(), Vec::new(), Vec::new()]),
            osu_bars: [0.0; 200],
            osu_index_offset: 0,
            osu_update_acc: 0.0,
            osu_rot: 0.0,
            emblem_scale: 1.0,
            emblem_vel: 0.0,
            osu_tri_scroll_bg: 0.0,
            osu_tri_scroll_disc: 0.0,
            osu_tri_vel: 0.50,
            osu_beat_tuck: 0.0,
            osu_beat_tuck_age: 10.0,
            osu_beat_tuck_amp: 0.0,
            osu_amp_scale: 1.0,
            osu_hover_scale: 1.0,
            osu_hover_vel: 0.0,
            osu_drag_offset: [0.0, 0.0],
            osu_drag_vel: [0.0, 0.0],
            osu_dragging: false,
            osu_ripple_age: 10.0,
            osu_impact_age: 10.0,
            osu_flash_alpha: 0.0,
            osu_vis_alpha: 0.50,
            osu_beat_count: 0,
            particles,
            audiolink_bus: AudioLinkBus::new(),
            audiolink_demo: AudioLinkDemo::PulseTunnel,
            audiolink_time: 0.0,
            audiolink_last_accent: Color::rgb(255, 62, 118),
            rods,
            matrix_pillars,
            reactor_agc: 0.24,
            broadband_ema: 0.0,
            bass_ema: 0.0,
            mid_ema: 0.0,
            high_ema: 0.0,
            shockwave_radius: 2.0,
            shockwave_strength: 0.0,
            matrix_kick_cd: 0.0,
            flux_cooldown_sec: 0.0,
            onset_counter: 0,
            elena_ring_cache: (0, 0, 0, 0, Vec::new()),
            last_matrix_drawn_count: 0,
            wmp_bars: WmpBarsWavesEngine::new(WmpBarsPreset::OceanMist),
            wmp_alchemy: WmpAlchemyEngine::new(WmpAlchemyPreset::Random),
            cloudy_analysis: CloudyAnalysisState::new(),
            cloudy_last_accent: Theme::ACCENT_RED,
            cloudy_preset: CloudyBackdropPreset::Silk,
            cloudy_mesh_time: 0.0,
            pool_drops: [[0.0; 4]; 8],
            pool_drop_cursor: 0,
            pool_leaves: [
                [0.18, 0.24, 0.62, 0.048],
                [0.82, 0.58, 2.85, 0.056],
                [0.44, 0.84, 5.15, 0.064],
                [0.68, 0.19, 4.05, 0.050],
                [0.29, 0.66, 1.48, 0.044],
                [0.74, 0.82, 3.62, 0.052],
            ],
            silk_pointer: [0.0; 4],
            silk_pull: [0.0; 2],
            last_hover_norm: (0.0, 0.0),
            drop_cooldown: 0.0,
            pendolo_main_angle: 0.0,
            pendolo_beat_angle: 0.0,
            pendolo_beat_vel: 0.0,
            pendolo_wave_r: 2.0,
            pendolo_wave_alpha: 0.0,
            pendolo_stars,
            lumiere_motes,
            lumiere_cubes,
            lumiere_ripples: Vec::with_capacity(8),
            scratch_pts_a: Vec::with_capacity(256),
            scratch_pts_b: Vec::with_capacity(256),
            hit_zones: Vec::with_capacity(24),
        }
    }
}

pub const INSPECTOR_HEADER_FONT_SIZE: f32 = 11.0;

pub fn inspector_detected_header_avail_w(det_card_w: f32) -> f32 {
    (det_card_w - 146.0 - 14.0 - 6.0).max(56.0)
}

pub fn format_inspector_detected_header(
    active_signal: bool,
    confidence_pct: u8,
    avail_width_dip: f32,
) -> String {
    if !active_signal {
        return "静音待命".to_string();
    }
    if avail_width_dip >= 120.0 {
        format!("实测 · 置信度 {confidence_pct}%")
    } else {
        format!("实测 · {confidence_pct}%")
    }
}

/// Formats the restrained 3-line Apple-style copy for the "应有音质" card:
/// Line 1: `Playing` / `Paused` / `Idle`
/// Line 2: `高解析度无损` / `无损` / `杜比全景声` / `高质量 AAC`
/// Line 3: `24-bit / 192 kHz · ALAC  @5440 kbps`
pub fn format_expected_quality_lines(
    playback_status: &str,
    expected_specs: Option<&StreamAudioSpecs>,
    expected_badge: Option<&str>,
    prefs: &AudioPrefs,
    snap: &LiveVisualizerSnapshot,
) -> (String, String, String) {
    let status_line = match playback_status {
        "Playing" => "Playing",
        "Paused" => "Paused",
        _ => {
            if snap.active_signal {
                "Playing"
            } else {
                "Idle"
            }
        }
    }
    .to_string();

    if let Some(sp) = expected_specs {
        let is_alac = sp.codec.eq_ignore_ascii_case("ALAC");
        let is_atmos = sp.codec.contains("EC-3")
            || sp.codec.contains("AC-4")
            || sp.tier_label.contains("全景声");
        let is_hires_eff = is_alac
            && (sp.sample_rate_hz > 48_000
                || (sp.hires_catalog_trait
                    && prefs.lossless_enabled
                    && prefs.streaming_audio_quality >= 20));

        let tier_line = if is_atmos {
            "杜比全景声"
        } else if is_hires_eff {
            "高解析度无损"
        } else if is_alac {
            "无损"
        } else if sp.codec.contains("40.5") {
            "高效 AAC"
        } else {
            "高质量 AAC"
        }
        .to_string();

        let codec_short = if is_alac {
            "ALAC"
        } else if is_atmos {
            "Atmos"
        } else if sp.codec.contains("40.5") {
            "HE-AAC"
        } else {
            "AAC"
        };

        let eff_sr_hz = if sp.hires_catalog_trait
            && sp.sample_rate_hz <= 48_000
            && prefs.lossless_enabled
            && prefs.streaming_audio_quality >= 20
            && is_alac
            && snap.cutoff_hz > 25_000.0
            && snap.sample_rate > 48_000
        {
            snap.sample_rate.min(192_000)
        } else {
            sp.sample_rate_hz
        };

        let sr_khz = (eff_sr_hz as f32) / 1000.0;
        let sr_str = if sp.hires_catalog_trait
            && eff_sr_hz <= 48_000
            && prefs.lossless_enabled
            && prefs.streaming_audio_quality >= 20
            && is_alac
        {
            "96–192 kHz".to_string()
        } else if (sr_khz - sr_khz.round()).abs() < 0.05 {
            format!("{:.0} kHz", sr_khz)
        } else {
            format!("{:.1} kHz", sr_khz)
        };

        let bd_prefix = sp
            .bit_depth
            .map(|b| format!("{b}-bit / "))
            .unwrap_or_default();

        let eff_kbps = if eff_sr_hz > sp.sample_rate_hz && is_alac {
            let bd = sp.bit_depth.unwrap_or(24) as u32;
            ((eff_sr_hz * bd * 2) / 1000) * 58 / 100
        } else {
            sp.bitrate_kbps
        };

        let spec_line = if eff_kbps > 0 {
            format!("{bd_prefix}{sr_str} · {codec_short}  @{eff_kbps} kbps")
        } else {
            format!("{bd_prefix}{sr_str} · {codec_short}")
        };

        (status_line, tier_line, spec_line)
    } else {
        let (tier_line, fallback_spec) = if prefs.dolby_atmos_setting == 20 {
            ("杜比全景声", "48 kHz · Atmos")
        } else if !prefs.lossless_enabled {
            ("高质量 AAC", "44.1 kHz · AAC  @256 kbps")
        } else if prefs.streaming_audio_quality >= 20 {
            ("高解析度无损", "24-bit / 192 kHz · ALAC")
        } else {
            ("无损", "24-bit / 48 kHz · ALAC")
        };
        let spec_line = expected_badge
            .filter(|b| !b.trim().is_empty())
            .map(|b| format!("{b} · {fallback_spec}"))
            .unwrap_or_else(|| fallback_spec.to_string());
        (status_line, tier_line.to_string(), spec_line)
    }
}

impl VisualizerState {
    /// Applies local UI state mutations for a [`VizHitAction`]. Shared by both `AppUi` and
    /// standalone `AM-Light-Viz` so preset cycling and reset clearing stay 100% consistent.
    pub fn apply_local_action(&mut self, action: &VizHitAction) -> bool {
        match *action {
            VizHitAction::SelectStyle(st) => {
                self.style = st;
                true
            }
            VizHitAction::CycleWmpBarsPreset => {
                self.wmp_bars.cycle_preset();
                true
            }
            VizHitAction::CycleWmpAlchemyPreset => {
                self.wmp_alchemy.cycle_preset();
                true
            }
            VizHitAction::CycleCloudyBackdropPreset => {
                self.cloudy_preset = self.cloudy_preset.next();
                true
            }
            VizHitAction::CycleAudioLinkDemo => {
                self.audiolink_demo = self.audiolink_demo.next();
                true
            }
            VizHitAction::ToggleReactorSubStyle => {
                self.reactor_sub_style = (self.reactor_sub_style + 1) % 2;
                true
            }
            VizHitAction::ToggleSoundstageColorMode => {
                self.soundstage_multicolor = !self.soundstage_multicolor;
                true
            }
            VizHitAction::InspectorReset => {
                self.soundstage_surface.clear();
                self.soundfield_lab.clear();
                self.cloudy_analysis.clear();
                self.adaptive_max_hz = 24_000.0;
                true
            }
            _ => false,
        }
    }

    pub fn wmp_bars_preset(&self) -> WmpBarsPreset {
        self.wmp_bars.preset()
    }

    pub fn wmp_alchemy_preset(&self) -> WmpAlchemyPreset {
        self.wmp_alchemy.preset()
    }

    pub fn cloudy_backdrop_preset(&self) -> CloudyBackdropPreset {
        self.cloudy_preset
    }

    pub fn audiolink_demo(&self) -> AudioLinkDemo {
        self.audiolink_demo
    }

    /// Exposes `(band_corr, band_width_pct, band_balance)` for Soundfield Lab verification.
    pub fn soundfield_band_metrics(&self) -> ([f32; 5], [f32; 5], [f32; 5]) {
        (
            self.soundfield_lab.band_corr,
            self.soundfield_lab.band_width,
            self.soundfield_lab.band_balance,
        )
    }

    /// Exposes `(max_energy, lit_pixels)` of the 360-degree Lissajous pinpoint surface.
    pub fn soundfield_lissajous_stats(&self) -> (f32, usize) {
        (
            self.soundfield_lab.lissajous.max_energy,
            self.soundfield_lab.lissajous.lit_pixels,
        )
    }

    /// Returns count of lit pixels currently inside the 160x112 stereo azimuth pan waterfall.
    pub fn soundfield_pan_waterfall_non_zero(&self) -> usize {
        self.soundfield_lab.pan_wf.non_zero_alpha_count()
    }

    /// Returns `(mean_lift_px, max_lift_px)` across all 3D Luminescent Matrix Core pillars.
    pub fn matrix_pillar_stats(&self) -> (f32, f32) {
        if self.matrix_pillars.is_empty() {
            return (0.0, 0.0);
        }
        let mut sum = 0.0f32;
        let mut max_z = 0.0f32;
        for p in &self.matrix_pillars {
            sum += p.z;
            if p.z > max_z {
                max_z = p.z;
            }
        }
        (sum / (self.matrix_pillars.len() as f32), max_z)
    }

    /// Returns total count of 3D Matrix Core cuboids (`37x37 = 1,369`).
    pub fn matrix_pillar_count(&self) -> usize {
        self.matrix_pillars.len()
    }

    /// Returns the number of active 3D Matrix Core cuboids selected for rendering (`<= 361`).
    pub fn matrix_render_active_count(&self) -> usize {
        self.matrix_pillars
            .iter()
            .filter(|p| (p.gx & 1) == 0 && (p.gy & 1) == 0 && !(p.dist_norm > 1.12 && p.z < 0.8))
            .count()
    }

    /// Returns `(lit_pixel_count_capped, smooth_lvl_l, smooth_lvl_r)` for Soundstage verification.
    pub fn soundstage_stats(&self) -> (usize, f32, f32) {
        (
            self.soundstage_surface.lit_pixels.min(420),
            self.smooth_lvl_l,
            self.smooth_lvl_r,
        )
    }

    /// Exposes `(sx, sy, energy)` of lit phosphor pixels in fixed coordinate order.
    pub fn phosphor_dots_snapshot(&self) -> Vec<(f32, f32, f32)> {
        self.soundstage_surface.snapshot_lit_coords()
    }

    pub fn soundstage_max_energy(&self) -> f32 {
        self.soundstage_surface.max_energy
    }

    pub fn adaptive_display_max_hz(&self) -> f32 {
        self.adaptive_max_hz
    }

    pub fn soundstage_gain_value(&self) -> f32 {
        self.soundstage_gain
    }

    pub fn soundstage_band_counts(&self) -> [usize; 5] {
        self.soundstage_surface.band_inject_counts
    }

    /// Returns `(mean_lift_px, max_lift_px, std_dev_lift_px)` across all RBMK reactor rods.
    pub fn rod_lift_stats(&self) -> (f32, f32, f32) {
        if self.rods.is_empty() {
            return (0.0, 0.0, 0.0);
        }
        let n = self.rods.len() as f32;
        let mut sum = 0.0f32;
        let mut max_z = 0.0f32;
        for r in &self.rods {
            sum += r.z;
            if r.z > max_z {
                max_z = r.z;
            }
        }
        let mean = sum / n;
        let var = self
            .rods
            .iter()
            .map(|r| {
                let d = r.z - mean;
                d * d
            })
            .sum::<f32>()
            / n;
        (mean, max_z, var.sqrt())
    }

    /// Continuous slow ambient phase in radians (`[0, 2π * 1024)`), advancing smoothly
    /// during silence unless `snap.paused` or `reduce_motion` is active.
    #[inline]
    pub fn ambient_phase(&self) -> f32 {
        self.ambient_phase
    }

    /// Continuous integrated forward-advancing phase for Cloudy Living Backdrop & motion ribbons.
    #[inline]
    pub fn silk_phase(&self) -> f32 {
        self.silk_phase
    }

    /// Smooth idle-to-ambient crossfade weight (`0.0..=1.0`).
    #[inline]
    pub fn ambient_blend(&self) -> f32 {
        self.ambient_blend
    }

    /// Exponentially decaying audio inertia energies `(bass, mid, high, beat_pulse)`.
    #[inline]
    pub fn inertia_energies(&self) -> (f32, f32, f32, f32) {
        (
            self.inertia_bass,
            self.inertia_mid,
            self.inertia_high,
            self.inertia_beat_pulse,
        )
    }

    /// Exposes `(osu_rot_rad, emblem_scale, first_particle_dist_norm)` for continuity checks.
    #[inline]
    pub fn osu_motion_snapshot(&self) -> (f32, f32, f32) {
        let p0 = self.particles.first().map(|p| p.dist_norm).unwrap_or(0.0);
        (self.osu_rot, self.emblem_scale, p0)
    }

    /// Evaluates a subtle, organic, low-amplitude harmonic breathing floor at `u` in `0.0..=1.0`.
    /// Returns `0.0` cleanly whenever `reduce_motion` is active.
    #[inline]
    pub fn eval_ambient_ripple(&self, u: f32) -> f32 {
        if self.last_reduce_motion || self.ambient_blend <= 1e-5 {
            return 0.0;
        }
        let u = if u.is_finite() { u.clamp(0.0, 1.0) } else { 0.0 };
        let p = self.ambient_phase;
        let w1 = (u * 4.0 * PI - p * 1.25).sin() * 0.5 + 0.5;
        let w2 = (u * 7.0 * PI + p * 0.78).cos() * 0.5 + 0.5;
        self.ambient_blend * (0.022 + 0.036 * w1 + 0.018 * w2)
    }

    /// Returns `true` when the active visualizer style should continue scheduling smooth ambient
    /// frames even with zero audio and zero mouse movement (respecting `reduce_motion`).
    #[inline]
    pub fn wants_ambient_frame(&self, reduce_motion: bool) -> bool {
        !reduce_motion
    }

    pub fn has_settling_motion(&self) -> bool {
        match self.style {
            VizStyle::AudioInspector => {
                self.soundstage_surface.max_energy > 0.005
                    || self.smooth_lvl_l > 0.006
                    || self.smooth_lvl_r > 0.006
                    || self.wave_fade > 0.01
                    || self.inertia_spec_32.iter().any(|&v| v > 0.008)
            }
            VizStyle::SoundfieldLab => {
                self.soundstage_surface.max_energy > 0.005
                    || self.smooth_lvl_l > 0.006
                    || self.smooth_lvl_r > 0.006
                    || self.soundfield_lab.has_settling()
            }
            VizStyle::ChernobylRods => {
                if self.reactor_sub_style == 0 {
                    self.matrix_pillars
                        .iter()
                        .any(|p| p.z > 0.05 || p.vz.abs() > 0.25)
                } else {
                    self.rods.iter().any(|r| r.z > 0.05 || r.vz.abs() > 0.25)
                }
            }
            VizStyle::OsuCircle => {
                let ambient_rest = if self.last_reduce_motion {
                    1.0
                } else {
                    1.0 + 0.014 * (self.ambient_phase * 0.92).sin() * self.ambient_blend
                };
                self.osu_ripple_age < 0.52
                    || self.osu_impact_age < 0.46
                    || self.osu_flash_alpha > 0.01
                    || self.osu_beat_tuck.abs() > 0.002
                    || (self.osu_vis_alpha - 0.50).abs() > 0.012
                    || (self.emblem_scale - ambient_rest).abs() > 0.006
                    || self.inertia_groove > 0.003
                    || self.inertia_bass > 0.006
                    || self.inertia_beat_pulse > 0.006
                    || self.osu_bars.iter().any(|&v| v > 0.008)
            }
            VizStyle::AudioLink => {
                self.inertia_bass > 0.006
                    || self.inertia_mid > 0.006
                    || self.inertia_high > 0.006
                    || self.inertia_beat_pulse > 0.006
            }
            VizStyle::WmpBarsWaves | VizStyle::WmpAlchemy => {
                self.inertia_bass > 0.006
                    || self.inertia_mid > 0.006
                    || self.inertia_high > 0.006
                    || self.inertia_spec_64.iter().any(|&v| v > 0.008)
            }
            VizStyle::CloudyAnalysis => {
                self.cloudy_analysis.has_settling()
                    || self.inertia_bass > 0.006
                    || self.inertia_mid > 0.006
            }
            VizStyle::CloudyBackdrop => {
                self.inertia_bass > 0.006
                    || self.inertia_mid > 0.006
                    || self.inertia_high > 0.006
                    || self.inertia_beat_pulse > 0.006
            }
            VizStyle::FoliaPendolo => {
                self.pendolo_beat_vel.abs() > 0.04
                    || self.pendolo_wave_alpha > 0.01
                    || self.inertia_bass > 0.006
                    || self.inertia_mid > 0.006
            }
            VizStyle::FoliaLumiere => {
                !self.lumiere_ripples.is_empty()
                    || self.inertia_bass > 0.006
                    || self.inertia_mid > 0.006
                    || self.inertia_high > 0.006
            }
        }
    }

    /// Steps ALL visualizer subsystems (used by unit tests verifying multiple styles on a single `VisualizerState`).
    pub fn step(&mut self, snap: &LiveVisualizerSnapshot, dt_sec: f32, reduce_motion: bool) {
        self.step_impl(snap, dt_sec, reduce_motion, true);
    }

    /// Production hot-path stepper: steps ONLY the active `self.style` (and active Reactor sub-style).
    pub fn step_active(&mut self, snap: &LiveVisualizerSnapshot, dt_sec: f32, reduce_motion: bool) {
        crate::audio_viz::set_active_viz_style_inspector(self.style == VizStyle::AudioInspector);
        crate::audio_viz::set_active_viz_style_soundfield(self.style == VizStyle::SoundfieldLab);
        self.step_impl(snap, dt_sec, reduce_motion, false);
    }

    fn step_impl(
        &mut self,
        snap: &LiveVisualizerSnapshot,
        dt_sec: f32,
        reduce_motion: bool,
        step_all_styles: bool,
    ) {
        let dt = if dt_sec.is_finite() {
            dt_sec.clamp(0.001, 0.05)
        } else {
            1.0 / 60.0
        };
        self.last_dt_sec = dt;
        self.last_reduce_motion = reduce_motion;
        if snap.paused {
            return;
        }
        self.time_sec = (self.time_sec + dt) % 10_000.0;
        if !reduce_motion {
            self.ambient_phase = (self.ambient_phase + dt * 0.85) % (TAU * 1024.0);
        }

        #[inline]
        fn clean_unit(v: f32) -> f32 {
            if v.is_finite() {
                v.clamp(0.0, 1.0)
            } else {
                0.0
            }
        }
        #[inline]
        fn clean_wave(v: f32) -> f32 {
            if v.is_finite() {
                v.clamp(-1.5, 1.5)
            } else {
                0.0
            }
        }

        // Volume-independent audibility gate: trust `CanonicalVizStream`'s -78.4 / -86 dBFS hysteresis gate!
        let is_audible = snap.active_signal;

        let spec_peak = snap.spectrum_64[4..58]
            .iter()
            .copied()
            .filter(|v| v.is_finite())
            .fold(0.0f32, f32::max);

        // Smooth exponential inertia envelopes (~1.8–2.2s release instead of instant drop on silence)
        let atk_k = (1.0 - (-18.0 * dt).exp()).clamp(0.05, 1.0);
        let rel_k = (1.0 - (-1.18 * dt).exp()).clamp(0.004, 1.0);
        let smooth_follow = |cur: &mut f32, target: f32| {
            let k = if target > *cur { atk_k } else { rel_k };
            *cur += (target - *cur) * k;
            if target == 0.0 && *cur < 1e-5 {
                *cur = 0.0;
            }
        };

        let in_bass = if is_audible {
            clean_unit(snap.bass_energy)
        } else {
            0.0
        };
        let in_mid = if is_audible {
            clean_unit(snap.mid_energy)
        } else {
            0.0
        };
        let in_high = if is_audible {
            clean_unit(snap.high_energy)
        } else {
            0.0
        };
        let in_beat = if is_audible {
            clean_unit(snap.beat_pulse)
        } else {
            0.0
        };
        let in_bpm_norm = if is_audible && snap.estimated_bpm.is_finite() {
            ((snap.estimated_bpm - 70.0) / 110.0).clamp(0.0, 1.2)
        } else {
            0.0
        };
        smooth_follow(&mut self.inertia_bass, in_bass);
        smooth_follow(&mut self.inertia_mid, in_mid);
        smooth_follow(&mut self.inertia_high, in_high);
        smooth_follow(&mut self.inertia_beat_pulse, in_beat);
        smooth_follow(&mut self.inertia_bpm_norm, in_bpm_norm);

        if !reduce_motion {
            let flow = (self.inertia_bass + self.inertia_mid).clamp(0.0, 1.0);
            self.silk_phase = (self.silk_phase + dt * (1.05 + 1.15 * flow)) % (TAU * 1024.0);
        }

        // Crossfade subtle ambient breathing floor in over ~1.8s of silence, out smoothly on audio
        if reduce_motion {
            self.ambient_blend *= (-4.5 * dt).exp();
            if self.ambient_blend < 1e-4 {
                self.ambient_blend = 0.0;
            }
        } else if is_audible {
            self.ambient_blend *= (-3.2 * dt).exp();
            if self.ambient_blend < 1e-4 {
                self.ambient_blend = 0.0;
            }
        } else {
            let k_amb = (1.0 - (-0.95 * dt).exp()).clamp(0.004, 1.0);
            self.ambient_blend =
                (self.ambient_blend + (1.0 - self.ambient_blend) * k_amb).clamp(0.0, 1.0);
        }

        let run_inspector = step_all_styles || self.style == VizStyle::AudioInspector;
        let run_soundfield = step_all_styles || self.style == VizStyle::SoundfieldLab;
        let run_soundstage = run_inspector || run_soundfield;
        let run_osu = step_all_styles || self.style == VizStyle::OsuCircle;
        let run_audiolink = step_all_styles || self.style == VizStyle::AudioLink;
        let run_reactor = step_all_styles || self.style == VizStyle::ChernobylRods;
        let run_matrix = step_all_styles || (run_reactor && self.reactor_sub_style == 0);
        let run_rods = step_all_styles || (run_reactor && self.reactor_sub_style != 0);
        let run_wmp_bars = step_all_styles || self.style == VizStyle::WmpBarsWaves;
        let run_wmp_alchemy = step_all_styles || self.style == VizStyle::WmpAlchemy;
        let run_cloudy_analysis = step_all_styles || self.style == VizStyle::CloudyAnalysis;
        let run_cloudy_backdrop = step_all_styles || self.style == VizStyle::CloudyBackdrop;
        let run_folia_pendolo = step_all_styles || self.style == VizStyle::FoliaPendolo;
        let run_folia_lumiere = step_all_styles || self.style == VizStyle::FoliaLumiere;

        if run_inspector {
            for i in 0..32 {
                let target = if is_audible {
                    clean_unit(snap.spectrum_32[i])
                } else {
                    0.0
                };
                smooth_follow(&mut self.inertia_spec_32[i], target);
            }
        }
        if run_osu {
            for i in 0..120 {
                let target = if is_audible {
                    clean_unit(snap.radial_120[i])
                } else {
                    0.0
                };
                smooth_follow(&mut self.inertia_radial_120[i], target);
            }
        }
        if run_reactor || run_wmp_bars || run_wmp_alchemy || run_cloudy_backdrop || run_folia_lumiere
        {
            for i in 0..64 {
                let target = if is_audible {
                    clean_unit(snap.spectrum_64[i])
                } else {
                    0.0
                };
                smooth_follow(&mut self.inertia_spec_64[i], target);
            }
        }

        // ---- Style 0: Audio Quality Inspector (FFT/Waterfall/Scope) ----
        if run_inspector {
            self.adaptive_max_hz = compute_adaptive_display_max_hz(
                self.adaptive_max_hz,
                snap.nyquist_hz,
                &snap.inst_spectrum_db,
                &snap.peak_envelope_db,
                snap.cutoff_hz,
                snap.analyzed_frames,
            );

            // Oscilloscope direct-snapshot fade envelope (zero temporal EMA blur during playback!)
            if is_audible && snap.wave_l.len() >= 16 && snap.wave_r.len() >= 16 {
                self.wave_fade = 1.0;
                self.last_wave_l.clear();
                self.last_wave_l
                    .extend(snap.wave_l.iter().map(|&v| clean_wave(v)));
                self.last_wave_r.clear();
                self.last_wave_r
                    .extend(snap.wave_r.iter().map(|&v| clean_wave(v)));
            } else if self.wave_fade > 0.0 {
                self.wave_fade *= (-2.6 * dt).exp();
                if self.wave_fade < 0.008 {
                    self.wave_fade = 0.0;
                }
            }
        }

        // ---- Shared Soundstage Pinpoint Surface (AudioInspector + SoundfieldLab) ----
        if run_soundstage {
            // Continuous pinpoint phosphor decay EVERY frame (playing, quiet, or stopped)
            let decayed = self.soundstage_surface.decay(dt);
            let mut injected = false;
            let liss_decayed = if run_soundfield {
                self.soundfield_lab.lissajous.decay(dt)
            } else {
                false
            };
            let mut liss_injected = false;

            if is_audible {
                // Volume-independent L/R level bars derived from AGC-normalized canonical energy
                let spec_l_rms = (snap
                    .spectrum_l_64
                    .iter()
                    .map(|&v| {
                        let c = clean_unit(v);
                        c * c
                    })
                    .sum::<f32>()
                    / 64.0)
                    .sqrt();
                let spec_r_rms = (snap
                    .spectrum_r_64
                    .iter()
                    .map(|&v| {
                        let c = clean_unit(v);
                        c * c
                    })
                    .sum::<f32>()
                    / 64.0)
                    .sqrt();
                let wave_l_rms = if !snap.wave_l.is_empty() {
                    (snap
                        .wave_l
                        .iter()
                        .map(|&v| {
                            let c = clean_wave(v);
                            c * c
                        })
                        .sum::<f32>()
                        / (snap.wave_l.len() as f32))
                        .sqrt()
                } else {
                    0.0
                };
                let wave_r_rms = if !snap.wave_r.is_empty() {
                    (snap
                        .wave_r
                        .iter()
                        .map(|&v| {
                            let c = clean_wave(v);
                            c * c
                        })
                        .sum::<f32>()
                        / (snap.wave_r.len() as f32))
                        .sqrt()
                } else {
                    0.0
                };

                let (tgt_l, tgt_r) = if spec_l_rms > 1e-4 || spec_r_rms > 1e-4 {
                    let sl = (spec_l_rms * 1.55).clamp(0.0, 1.0);
                    let sr = (spec_r_rms * 1.55).clamp(0.0, 1.0);
                    let wl = (wave_l_rms * 1.45).clamp(0.0, 1.0);
                    let wr = (wave_r_rms * 1.45).clamp(0.0, 1.0);
                    (
                        (sl * 0.65 + wl * 0.35).clamp(0.0, 1.0),
                        (sr * 0.65 + wr * 0.35).clamp(0.0, 1.0),
                    )
                } else if wave_l_rms > 1e-4 || wave_r_rms > 1e-4 {
                    (
                        (wave_l_rms * 1.55).clamp(0.0, 1.0),
                        (wave_r_rms * 1.55).clamp(0.0, 1.0),
                    )
                } else if !snap.soundstage_lr.is_empty() {
                    let mut sum_l2 = 0.0f32;
                    let mut sum_r2 = 0.0f32;
                    for &[l, rr] in &snap.soundstage_lr {
                        let cl = clean_wave(l);
                        let cr = clean_wave(rr);
                        sum_l2 += cl * cl;
                        sum_r2 += cr * cr;
                    }
                    let inv = 1.0 / (snap.soundstage_lr.len() as f32);
                    let rl = (sum_l2 * inv).sqrt();
                    let rr = (sum_r2 * inv).sqrt();
                    ((rl * 2.2).clamp(0.0, 1.0), (rr * 2.2).clamp(0.0, 1.0))
                } else {
                    (0.0, 0.0)
                };
                let k_bar = (1.0 - (-18.0 * dt).exp()).clamp(0.05, 1.0);
                self.smooth_lvl_l += (tgt_l - self.smooth_lvl_l) * k_bar;
                self.smooth_lvl_r += (tgt_r - self.smooth_lvl_r) * k_bar;

                // Track soundstage AGC telemetry (canonical agc_gain when audio_seq > 0, fallback RMS AGC for synthetic raw snapshots)
                if snap.audio_seq > 0 {
                    if snap.agc_gain.is_finite() && snap.agc_gain > 0.0 {
                        self.soundstage_gain = snap.agc_gain;
                    }
                } else if !snap.soundstage_lr.is_empty() {
                    let mut sum2 = 0.0f32;
                    for &[l, rr] in &snap.soundstage_lr {
                        let cl = clean_wave(l);
                        let cr = clean_wave(rr);
                        sum2 += 0.5 * (cl * cl + cr * cr);
                    }
                    let rms_avg = (sum2 / (snap.soundstage_lr.len() as f32)).sqrt();
                    let rms_k = if rms_avg > self.soundstage_rms_ema {
                        (1.0 - (-10.0 * dt).exp()).clamp(0.04, 1.0)
                    } else {
                        (1.0 - (-2.6 * dt).exp()).clamp(0.02, 1.0)
                    };
                    self.soundstage_rms_ema +=
                        (rms_avg.max(0.0025) - self.soundstage_rms_ema) * rms_k;
                    let target_gain =
                        (0.42 / self.soundstage_rms_ema.max(0.0035)).clamp(0.65, 24.0);
                    let gain_rate = if target_gain < self.soundstage_gain {
                        (9.0 * dt).min(1.0)
                    } else {
                        (3.0 * dt).min(1.0)
                    };
                    self.soundstage_gain += (target_gain - self.soundstage_gain) * gain_rate;
                }

                let has_pts =
                    !snap.soundstage_band_pts.is_empty() || !snap.soundstage_lr.is_empty();
                let need_semi = if snap.audio_seq > 0 {
                    snap.audio_seq != self.soundstage_surface.last_audio_seq
                } else {
                    has_pts
                };
                let need_liss = run_soundfield
                    && if snap.audio_seq > 0 {
                        snap.audio_seq != self.soundfield_lab.lissajous.last_audio_seq
                    } else {
                        has_pts
                    };
                let need_wf = run_soundfield
                    && if snap.audio_seq > 0 {
                        snap.audio_seq != self.soundfield_lab.pan_wf.last_audio_seq
                    } else {
                        has_pts
                    };
                let need_metrics = run_soundfield
                    && if snap.audio_seq > 0 {
                        snap.audio_seq != self.soundfield_lab.last_metrics_seq
                    } else {
                        has_pts
                    };

                if need_semi || need_liss || need_wf || need_metrics {
                    let from_band_pts = !snap.soundstage_band_pts.is_empty();
                    let fallback_bands;
                    let band_pts: &[[f32; 3]] = if from_band_pts {
                        &snap.soundstage_band_pts
                    } else if !snap.soundstage_lr.is_empty() {
                        fallback_bands = crate::audio_viz::split_stereo_5band_soundstage(
                            &snap.soundstage_lr,
                            snap.sample_rate.max(8_000),
                        );
                        &fallback_bands
                    } else {
                        &[]
                    };
                    let semi_gain = if snap.audio_seq > 0 {
                        if from_band_pts { 3.1 } else { 2.4 }
                    } else {
                        self.soundstage_gain
                    };
                    let liss_gain = if snap.audio_seq > 0 {
                        if from_band_pts { 2.9 } else { 2.2 }
                    } else {
                        self.soundstage_gain
                    };

                    if need_semi {
                        if snap.audio_seq > 0 {
                            self.soundstage_surface.last_audio_seq = snap.audio_seq;
                        }
                        if !band_pts.is_empty() {
                            self.soundstage_surface.splat_points(
                                band_pts,
                                semi_gain,
                                self.soundstage_multicolor,
                            );
                            injected = true;
                        }
                    }
                    if need_liss {
                        if snap.audio_seq > 0 {
                            self.soundfield_lab.lissajous.last_audio_seq = snap.audio_seq;
                        }
                        if !band_pts.is_empty() {
                            self.soundfield_lab.lissajous.splat_points(
                                band_pts,
                                liss_gain,
                                self.soundstage_multicolor,
                            );
                            liss_injected = true;
                        }
                    }
                    if need_wf {
                        if snap.audio_seq > 0 {
                            self.soundfield_lab.pan_wf.last_audio_seq = snap.audio_seq;
                        }
                        if !band_pts.is_empty() {
                            self.soundfield_lab.pan_wf.push_points(
                                band_pts,
                                semi_gain,
                                self.soundstage_multicolor,
                            );
                        }
                    }
                    if need_metrics {
                        if snap.audio_seq > 0 {
                            self.soundfield_lab.last_metrics_seq = snap.audio_seq;
                        }
                        if !band_pts.is_empty() {
                            self.soundfield_lab.ingest_band_metrics(band_pts);
                        }
                    }
                }
            } else {
                let decay = (-2.35 * dt).exp();
                self.smooth_lvl_l *= decay;
                self.smooth_lvl_r *= decay;
                if self.smooth_lvl_l < 0.003 {
                    self.smooth_lvl_l = 0.0;
                }
                if self.smooth_lvl_r < 0.003 {
                    self.smooth_lvl_r = 0.0;
                }
                if run_soundfield {
                    self.soundfield_lab.pan_wf.step_idle(dt);
                }
            }

            if decayed || injected {
                self.soundstage_surface.pack_bgra();
            }
            if run_soundfield {
                if liss_decayed || liss_injected {
                    self.soundfield_lab.lissajous.pack_bgra();
                }

                // 32-Band Polar Stereo Frequency Rose smoothing
                let has_lr = snap.spectrum_l_64.iter().any(|&v| v.is_finite() && v > 1e-5)
                    || snap.spectrum_r_64.iter().any(|&v| v.is_finite() && v > 1e-5);
                let spec_l = if has_lr {
                    &snap.spectrum_l_64
                } else {
                    &snap.spectrum_64
                };
                let spec_r = if has_lr {
                    &snap.spectrum_r_64
                } else {
                    &snap.spectrum_64
                };
                let rose_atk = (1.0 - (-20.0 * dt).exp()).clamp(0.05, 1.0);
                let rose_rel = (1.0 - (-5.8 * dt).exp()).clamp(0.02, 1.0);
                let pan_k = (1.0 - (-12.0 * dt).exp()).clamp(0.04, 1.0);
                let mut cent_num = 0.0f32;
                let mut cent_den = 0.0f32;
                for k in 0..32 {
                    let b0 = k * 2;
                    let b1 = b0 + 1;
                    let (mag_t, pan_t) = if is_audible {
                        let le = 0.5 * (clean_unit(spec_l[b0]) + clean_unit(spec_l[b1]));
                        let re = 0.5 * (clean_unit(spec_r[b0]) + clean_unit(spec_r[b1]));
                        let m = (0.5 * (le + re)).clamp(0.0, 1.0);
                        let p = if le + re > 1e-4 {
                            ((re - le) / (le + re + 1e-4)).clamp(-1.0, 1.0)
                        } else {
                            0.0
                        };
                        (m, p)
                    } else {
                        (0.0, 0.0)
                    };
                    let mk = if mag_t > self.soundfield_lab.rose_mag[k] {
                        rose_atk
                    } else {
                        rose_rel
                    };
                    self.soundfield_lab.rose_mag[k] += (mag_t - self.soundfield_lab.rose_mag[k]) * mk;
                    if !is_audible && self.soundfield_lab.rose_mag[k] < 1e-4 {
                        self.soundfield_lab.rose_mag[k] = 0.0;
                    }
                    self.soundfield_lab.rose_pan[k] +=
                        (pan_t - self.soundfield_lab.rose_pan[k]) * pan_k;
                    if !is_audible && self.soundfield_lab.rose_pan[k].abs() < 1e-4 {
                        self.soundfield_lab.rose_pan[k] = 0.0;
                    }
                    let w = self.soundfield_lab.rose_mag[k];
                    cent_num += self.soundfield_lab.rose_pan[k] * w;
                    cent_den += w;
                }
                let cent_t = if cent_den > 1e-4 {
                    (cent_num / cent_den).clamp(-1.0, 1.0)
                } else {
                    0.0
                };
                self.soundfield_lab.rose_centroid_pan +=
                    (cent_t - self.soundfield_lab.rose_centroid_pan) * pan_k;
                if !is_audible && self.soundfield_lab.rose_centroid_pan.abs() < 1e-4 {
                    self.soundfield_lab.rose_centroid_pan = 0.0;
                }

                self.soundfield_lab.smooth_band_metrics(dt, is_audible);
            }
        }

        // ---- Style 2: Authentic osu!lazer (OsuLogo.cs + LogoVisualisation.cs 200x5 physics) ----
        if run_osu {
            let decay = dt * 2.4;
            for b in &mut self.osu_bars {
                *b = (*b - decay * (*b + 0.03)).max(0.0);
            }
            self.osu_update_acc += dt;
            while self.osu_update_acc >= 0.05 {
                self.osu_update_acc -= 0.05;
                if is_audible {
                    let boost = 0.72 + 0.36 * self.inertia_bass;
                    for i in 0..200 {
                        let src_i = (i + self.osu_index_offset) % 200;
                        let pos = (src_i as f32 / 199.0) * 119.0;
                        let idx0 = (pos.floor() as usize).min(119);
                        let idx1 = (idx0 + 1).min(119);
                        let frac = pos - (idx0 as f32);
                        let raw = clean_unit(snap.radial_120[idx0]) * (1.0 - frac)
                            + clean_unit(snap.radial_120[idx1]) * frac;
                        let target = (raw * boost).clamp(0.0, 1.0);
                        if target > self.osu_bars[i] {
                            self.osu_bars[i] = target;
                        }
                    }
                    self.osu_index_offset = (self.osu_index_offset + 5) % 200;
                }
            }

            if reduce_motion {
                self.emblem_scale = 1.0 + self.inertia_bass * 0.03;
                self.emblem_vel = 0.0;
                self.inertia_groove = 0.0;
                self.osu_beat_tuck = 0.0;
                self.osu_beat_tuck_age = 10.0;
                self.osu_beat_tuck_amp = 0.0;
                self.osu_amp_scale = 1.0;
                self.osu_tri_vel = 0.50;
                self.osu_ripple_age = 10.0;
                self.osu_impact_age = 10.0;
                self.osu_flash_alpha = 0.0;
                self.osu_vis_alpha = 0.50;
                self.osu_hover_scale = 1.0;
                self.osu_hover_vel = 0.0;
                self.osu_drag_offset = [0.0, 0.0];
                self.osu_drag_vel = [0.0, 0.0];
                self.osu_dragging = false;
            } else {
                self.osu_rot = (self.osu_rot
                    + dt * (0.11 + self.inertia_bass * 0.22 + self.inertia_bpm_norm * 0.06))
                    % TAU;
                let kiai_blend =
                    (self.inertia_bass * 0.58 + self.inertia_mid * 0.42 + self.inertia_beat_pulse * 0.24 - 0.30)
                        .clamp(0.0, 1.0);

                if snap.beat_triggered && is_audible {
                    self.osu_beat_count = self.osu_beat_count.wrapping_add(1);
                    self.emblem_vel += 2.65 + self.inertia_bass * 1.45;
                    let amp_adj = (0.45 + self.inertia_bass * 0.55).clamp(0.45, 1.0);
                    self.osu_beat_tuck_age = 0.0;
                    self.osu_beat_tuck_amp = (0.024 + 0.021 * amp_adj).clamp(0.020, 0.045);
                    self.osu_ripple_age = 0.0;
                    if self.osu_beat_count % 4 == 0 || self.inertia_bass > 0.58 {
                        self.osu_impact_age = 0.0;
                    }
                    self.osu_flash_alpha =
                        (self.osu_flash_alpha + 0.16 + 0.15 * amp_adj * (0.4 + 0.6 * kiai_blend))
                            .min(0.35);
                    self.osu_vis_alpha = self
                        .osu_vis_alpha
                        .max(0.50 + 0.40 * amp_adj * (0.45 + 0.55 * kiai_blend))
                        .min(0.90);
                    self.osu_tri_vel =
                        (self.osu_tri_vel + amp_adj * (0.85 + 1.05 * kiai_blend)).min(2.40);
                }

                // OsuLogo.cs logoBeatContainer tuck (-0.045 attack, OutQuint rebound to 0.0)
                self.osu_beat_tuck_age = (self.osu_beat_tuck_age + dt).min(10.0);
                let tuck_target = if self.osu_beat_tuck_age < 0.06 {
                    let t = (self.osu_beat_tuck_age / 0.06).clamp(0.0, 1.0);
                    -self.osu_beat_tuck_amp * (1.0 - (1.0 - t) * (1.0 - t))
                } else if self.osu_beat_tuck_age < 0.54 {
                    let u = ((self.osu_beat_tuck_age - 0.06) / 0.48).clamp(0.0, 1.0);
                    -self.osu_beat_tuck_amp * (1.0 - u).powi(5)
                } else {
                    0.0
                };
                let tuck_k = (1.0 - (-42.0 * dt).exp()).clamp(0.08, 1.0);
                self.osu_beat_tuck += (tuck_target - self.osu_beat_tuck) * tuck_k;
                if self.osu_beat_tuck_age >= 0.54 && self.osu_beat_tuck.abs() < 1e-4 {
                    self.osu_beat_tuck = 0.0;
                }

                // OsuLogo.cs logoAmplitudeContainer (1.0 - 0.04 * bass)
                let amp_target = 1.0 - 0.04 * self.inertia_bass;
                self.osu_amp_scale +=
                    (amp_target - self.osu_amp_scale) * (1.0 - (-12.0 * dt).exp());

                // OsuLogo.cs:343-380 TrianglesV2 velocity surges on beat/kiai, damps toward 0.50
                let vel_target = 0.50 + 0.42 * kiai_blend;
                self.osu_tri_vel +=
                    (vel_target - self.osu_tri_vel) * (1.0 - (-3.2 * dt).exp());
                self.osu_tri_scroll_bg =
                    (self.osu_tri_scroll_bg + self.osu_tri_vel * dt * 0.42) % 4096.0;
                self.osu_tri_scroll_disc =
                    (self.osu_tri_scroll_disc + self.osu_tri_vel * dt * 0.58) % 4096.0;

                // Expanding ghost ripple, crisp white impact shock ring, additive flash, vis alpha
                self.osu_ripple_age = (self.osu_ripple_age + dt).min(10.0);
                self.osu_impact_age = (self.osu_impact_age + dt).min(10.0);
                self.osu_flash_alpha *= (-7.5 * dt).exp();
                if self.osu_flash_alpha < 1e-4 {
                    self.osu_flash_alpha = 0.0;
                }
                let vis_target = 0.50 + 0.14 * kiai_blend;
                self.osu_vis_alpha +=
                    (vis_target - self.osu_vis_alpha) * (1.0 - (-5.2 * dt).exp());
                if kiai_blend < 1e-4 && (self.osu_vis_alpha - 0.50).abs() < 1e-4 {
                    self.osu_vis_alpha = 0.50;
                }

                let groove_target = if is_audible && snap.beat_phase.is_finite() {
                    (-snap.beat_phase.clamp(0.0, 1.0) * 5.4).exp() * 0.055
                } else {
                    0.0
                };
                if groove_target > self.inertia_groove {
                    self.inertia_groove += (groove_target - self.inertia_groove) * atk_k;
                } else {
                    self.inertia_groove *= (-1.45 * dt).exp();
                    if self.inertia_groove < 1e-5 {
                        self.inertia_groove = 0.0;
                    }
                }
                let ambient_breath =
                    0.014 * (self.ambient_phase * 0.92).sin() * self.ambient_blend;
                let target_scale =
                    1.0 + self.inertia_groove + self.inertia_bass * 0.035 + ambient_breath;
                let force = -205.0 * (self.emblem_scale - target_scale) - 19.0 * self.emblem_vel;
                self.emblem_vel += force * dt;
                self.emblem_scale = (self.emblem_scale + self.emblem_vel * dt).clamp(0.94, 1.28);

                let ambient_drift =
                    0.15 * (0.5 + 0.5 * (self.ambient_phase * 0.72).sin()) * self.ambient_blend;
                let energy_boost = 0.85
                    + self.inertia_bass * 2.6
                    + self.inertia_beat_pulse * 1.9
                    + ambient_drift;
                for p in &mut self.particles {
                    p.dist_norm += p.speed * energy_boost * dt;
                    if p.dist_norm >= 1.0 {
                        p.dist_norm -= 1.0;
                    }
                }
            }
        }

        // ---- Style 3: Native D3D11 HLSL AudioLink 128x16 GPU Bus ----
        if run_audiolink {
            if !reduce_motion {
                self.audiolink_time = (self.audiolink_time + dt) % 10_000.0;
            }
            if is_audible {
                let has_lr = snap.spectrum_l_64.iter().any(|&v| v.is_finite() && v > 1e-5)
                    || snap.spectrum_r_64.iter().any(|&v| v.is_finite() && v > 1e-5);
                let spec_l = if has_lr {
                    &snap.spectrum_l_64
                } else {
                    &snap.spectrum_64
                };
                let spec_r = if has_lr {
                    &snap.spectrum_r_64
                } else {
                    &snap.spectrum_64
                };
                self.audiolink_bus.step(
                    dt,
                    true,
                    spec_l,
                    spec_r,
                    &snap.wave_l,
                    &snap.wave_r,
                    self.inertia_beat_pulse,
                    snap.beat_phase,
                    snap.estimated_bpm,
                    self.audiolink_last_accent,
                );
            } else if !reduce_motion && self.ambient_blend > 0.02 {
                // Gentle low-amplitude ambient breathing harmonics during silence so all 3 demos stay alive
                let amb = self.ambient_blend;
                let ph = self.ambient_phase;
                let mut amb_l = [0.0f32; 64];
                let mut amb_r = [0.0f32; 64];
                for i in 0..64 {
                    let u = (i as f32) / 63.0;
                    let w1 = (u * 5.0 * PI - ph * 1.15).sin() * 0.5 + 0.5;
                    let w2 = (u * 9.0 * PI + ph * 0.72).cos() * 0.5 + 0.5;
                    let env = (1.0 - u * 0.55).max(0.25);
                    amb_l[i] = (amb * env * (0.04 + 0.11 * w1 + 0.05 * w2)).clamp(0.0, 0.26);
                    let w1r = (u * 5.0 * PI - ph * 1.15 + 0.55).sin() * 0.5 + 0.5;
                    amb_r[i] = (amb * env * (0.04 + 0.11 * w1r + 0.05 * w2)).clamp(0.0, 0.26);
                }
                let mut wave_amb_l = [0.0f32; 128];
                let mut wave_amb_r = [0.0f32; 128];
                for i in 0..128 {
                    let t = (i as f32) / 127.0;
                    let win = (t * PI).sin();
                    wave_amb_l[i] =
                        (t * 4.0 * PI - ph * 1.35).sin() * 0.14 * amb * win;
                    wave_amb_r[i] =
                        (t * 4.0 * PI - ph * 1.35 + 0.60).sin() * 0.13 * amb * win;
                }
                let idle_pulse = (0.5 + 0.5 * (ph * 0.85).sin()) * 0.16 * amb;
                let idle_phase = (ph / TAU).fract();
                self.audiolink_bus.step(
                    dt,
                    true,
                    &amb_l,
                    &amb_r,
                    &wave_amb_l,
                    &wave_amb_r,
                    idle_pulse,
                    idle_phase,
                    92.0,
                    self.audiolink_last_accent,
                );
            } else {
                let zero_spec = [0.0f32; 64];
                self.audiolink_bus.step(
                    dt,
                    false,
                    &zero_spec,
                    &zero_spec,
                    &[],
                    &[],
                    0.0,
                    0.0,
                    120.0,
                    self.audiolink_last_accent,
                );
            }
        }

        // ---- Style 2: Reactor Core (Volume-Independent!) ----
        if run_reactor {
            if reduce_motion {
                if run_matrix {
                    for p in &mut self.matrix_pillars {
                        p.vz = 0.0;
                        p.z = if is_audible {
                            let dome = (-2.6 * p.dist_norm * p.dist_norm).exp();
                            let b = ((p.dist_norm * 46.0) as usize).min(60);
                            ((clean_unit(snap.spectrum_64[b]) * 0.85 + in_bass * dome) * 52.0)
                                .clamp(0.0, 56.0)
                        } else {
                            0.0
                        };
                    }
                }
                if run_rods {
                    for rod in &mut self.rods {
                        rod.vz = 0.0;
                        rod.z = if is_audible {
                            let b = (11 + ((rod.dist_norm * 32.0) as usize)).min(58);
                            (clean_unit(snap.spectrum_64[b]) * 34.0).clamp(0.0, 38.0)
                        } else {
                            0.0
                        };
                    }
                }
            } else if is_audible {
                let target_agc = spec_peak.clamp(0.14, 0.88);
                let agc_rate = if target_agc > self.reactor_agc {
                    (8.5 * dt).min(1.0)
                } else {
                    (1.4 * dt).min(1.0)
                };
                self.reactor_agc += (target_agc - self.reactor_agc) * agc_rate;

                // Volume-independent scale derived strictly from AGC-normalized canonical energy
                let loud_scale = (0.64 + 0.38 * spec_peak).clamp(0.62, 1.02);
                let agc_inv = (1.0 / self.reactor_agc.max(0.14)).clamp(0.95, 3.8);

                let bass_flux = (in_bass - self.bass_ema).max(0.0);
                let mid_flux = (in_mid - self.mid_ema).max(0.0);
                let high_flux = (in_high - self.high_ema).max(0.0);
                let band_ema_k = (1.0 - (-5.2 * dt).exp()).clamp(0.01, 1.0);
                self.bass_ema += (in_bass - self.bass_ema) * band_ema_k;
                self.mid_ema += (in_mid - self.mid_ema) * band_ema_k;
                self.high_ema += (in_high - self.high_ema) * band_ema_k;

                let broadband_now = in_bass * 0.90 + in_mid * 1.15 + in_high * 0.78;
                let bb_rise = (broadband_now - self.broadband_ema).max(0.0);
                self.broadband_ema += (broadband_now - self.broadband_ema) * band_ema_k;
                self.flux_cooldown_sec = (self.flux_cooldown_sec - dt).max(0.0);
                self.matrix_kick_cd = (self.matrix_kick_cd - dt).max(0.0);

                let flux_onset = (bb_rise > 0.058 || bass_flux > 0.068 || mid_flux > 0.072)
                    && self.flux_cooldown_sec <= 0.0;
                let transient_hit = snap.beat_triggered || flux_onset;
                if transient_hit {
                    self.onset_counter = self.onset_counter.wrapping_add(1);
                    if !snap.beat_triggered {
                        self.flux_cooldown_sec = 0.125;
                    }
                }

                if run_rods {
                    let onset_group = (self.onset_counter as usize) % 3;
                    let wave_phase = self.time_sec * 6.8;
                    for (idx, rod) in self.rods.iter_mut().enumerate() {
                        let azim_slot = (((rod.angle + PI) / TAU) * 14.0).floor() as usize % 14;
                        let musical_b =
                            (10 + ((rod.dist_norm * 30.0) as usize) + azim_slot).min(58);
                        let upper_b = (musical_b + 5).min(62);
                        let raw_band = clean_unit(snap.spectrum_64[musical_b])
                            .max(clean_unit(snap.spectrum_64[upper_b]) * 0.88)
                            .max(in_mid * 0.72 + in_high * 0.42 * rod.dist_norm);
                        let bass_punch =
                            (1.0 - rod.dist_norm * 0.70).max(0.0) * in_bass * 0.88;
                        let flux_boost = bass_flux * 0.85 + mid_flux * 0.92 + high_flux * 0.70;
                        let norm_exc = ((raw_band + bass_punch + flux_boost) * agc_inv)
                            .clamp(0.0, 1.25)
                            * loud_scale;

                        let radial_wave =
                            (rod.dist_norm * 7.2 - wave_phase + rod.angle * 2.0).sin() * 0.5 + 0.5;
                        let phase_i = (idx as f32) * 2.399_963;
                        let chatter_freq = 10.6 + ((idx % 5) as f32) * 1.40;
                        let chatter_osc =
                            (self.time_sec * chatter_freq + phase_i).sin() * 0.5 + 0.5;
                        let kind_gain = if rod.rod_kind != 0 { 1.24 } else { 0.98 };
                        let core_surge = (1.0 - rod.dist_norm * 0.62).max(0.0)
                            * in_beat
                            * 0.48
                            * loud_scale;

                        let drive = norm_exc
                            * (0.40 + 0.34 * radial_wave + 0.38 * chatter_osc)
                            * kind_gain
                            + core_surge;
                        let raw_z = drive * 38.0;
                        let u_z = (raw_z / 54.0).max(0.0);
                        let target_z = (54.0 * (u_z / (1.0 + 0.45 * u_z))).clamp(0.0, 56.0);

                        if snap.beat_triggered && rod.dist_norm < 0.68 {
                            rod.vz += (1.0 - rod.dist_norm * 0.72) * 130.0 * loud_scale;
                        } else if transient_hit && (idx % 3 == onset_group) {
                            let flux_kick =
                                (bb_rise * agc_inv * 115.0).clamp(24.0, 98.0) * loud_scale;
                            rod.vz += flux_kick * kind_gain;
                        }

                        let gravity = if rod.z > target_z { -102.0 } else { 0.0 };
                        let accel = (target_z - rod.z) * 160.0 - rod.vz * 13.8 + gravity;
                        rod.vz += accel * dt;
                        rod.z = (rod.z + rod.vz * dt).min(58.0);
                        if rod.z < 0.0 {
                            rod.z = 0.0;
                            if rod.vz < -12.0 {
                                rod.vz = -rod.vz * 0.24;
                            } else {
                                rod.vz = 0.0;
                            }
                        }
                    }
                }

                if run_matrix {
                    if (snap.beat_triggered || bass_flux > 0.078 || mid_flux > 0.088)
                        && self.matrix_kick_cd <= 0.0
                    {
                        self.shockwave_radius = 0.04;
                        self.shockwave_strength =
                            (0.42 + in_bass * 0.45 + bass_flux * 1.8 + mid_flux * 1.4)
                                .clamp(0.32, 0.98);
                        self.matrix_kick_cd = 0.135;
                    } else {
                        self.shockwave_radius += (2.15 + in_bass * 0.95) * dt;
                        self.shockwave_strength *= (-3.4 * dt).exp();
                    }

                    let radial_phase = self.time_sec * 4.8;
                    for p in &mut self.matrix_pillars {
                        let d = p.dist_norm;
                        let core_dome = (-2.65 * d * d).exp();
                        let mid_ring = (-((d - 0.52) * 3.1).powi(2)).exp();
                        let outer_skirt =
                            ((d - 0.55) * 1.4).clamp(0.0, 1.0) * (1.38 - d).clamp(0.0, 1.0);

                        let azim = (((p.angle + PI) / TAU) * 20.0).floor() as usize % 20;
                        let spec_bin = ((d * 38.0) as usize + azim).min(61);
                        let hi_bin = (36 + ((p.seed * 24.0) as usize)).min(62);
                        let band_e = (clean_unit(snap.spectrum_64[spec_bin]) * agc_inv).clamp(0.0, 1.25);
                        let hi_e = (clean_unit(snap.spectrum_64[hi_bin]) * agc_inv).clamp(0.0, 1.15);

                        let ripple = (d * 10.5 - radial_phase + p.seed * 4.2 + p.angle * 2.0).sin()
                            * 0.5
                            + 0.5;
                        let micro =
                            (self.time_sec * (5.6 + p.seed * 4.8) + p.seed * 23.0).sin() * 0.5
                                + 0.5;

                        let sw_dist = d - self.shockwave_radius;
                        let shockwave_lift =
                            (-sw_dist * sw_dist * 38.0).exp() * self.shockwave_strength * 18.0;

                        let core_drive = core_dome
                            * (0.20 + in_bass * 1.05 + in_mid * 0.76 + in_beat * 0.62 + bass_flux * 1.6)
                            * (0.62 + 0.36 * micro + 0.30 * p.seed);
                        let mid_drive = (mid_ring * 0.80 + (1.0 - (d * 0.65).min(0.92)) * 0.48)
                            * (band_e * 0.92 + mid_flux * 1.5)
                            * (0.34 + 0.42 * ripple + 0.24 * micro);
                        let high_drive = outer_skirt
                            * (hi_e * 0.78 + in_high * 0.98 + high_flux * 2.0)
                            * (0.35 + 0.58 * micro);

                        let raw_z = (core_drive * 40.0
                            + mid_drive * 26.0
                            + high_drive * 19.0
                            + shockwave_lift)
                            * loud_scale;
                        let u_z = (raw_z / 76.0).max(0.0);
                        let target_z = (76.0 * (u_z / (1.0 + 0.45 * u_z))).clamp(0.0, 80.0);

                        if snap.beat_triggered && d < 0.65 {
                            p.vz += core_dome * (92.0 + p.seed * 52.0) * loud_scale;
                        } else if flux_onset && p.seed > 0.58 {
                            p.vz += (mid_flux + high_flux)
                                * 125.0
                                * (0.4 + 0.6 * p.seed)
                                * loud_scale;
                        }

                        let accel = (target_z - p.z) * 175.0 - p.vz * 13.8;
                        p.vz += accel * dt;
                        p.z = (p.z + p.vz * dt).clamp(0.0, 88.0);
                    }
                }
            } else {
                let ema_decay = (-1.6 * dt).exp();
                self.broadband_ema *= ema_decay;
                self.bass_ema *= ema_decay;
                self.mid_ema *= ema_decay;
                self.high_ema *= ema_decay;
                if self.broadband_ema < 1e-5 {
                    self.broadband_ema = 0.0;
                }
                if self.bass_ema < 1e-5 {
                    self.bass_ema = 0.0;
                }
                if self.mid_ema < 1e-5 {
                    self.mid_ema = 0.0;
                }
                if self.high_ema < 1e-5 {
                    self.high_ema = 0.0;
                }
                self.shockwave_radius += 1.45 * dt;
                self.shockwave_strength *= (-2.6 * dt).exp();
                if self.shockwave_strength < 1e-4 {
                    self.shockwave_strength = 0.0;
                }
                self.matrix_kick_cd = (self.matrix_kick_cd - dt).max(0.0);
                self.flux_cooldown_sec = (self.flux_cooldown_sec - dt).max(0.0);
                if run_rods {
                    for rod in &mut self.rods {
                        if rod.z > 0.0 || rod.vz != 0.0 {
                            let accel = -rod.z * 155.0 - rod.vz * 16.5 - 105.0;
                            rod.vz += accel * dt;
                            rod.z += rod.vz * dt;
                            if rod.z <= 0.02 && rod.vz.abs() < 6.0 {
                                rod.z = 0.0;
                                rod.vz = 0.0;
                            } else if rod.z < 0.0 {
                                rod.z = 0.0;
                                rod.vz = -rod.vz * 0.16;
                            }
                        }
                    }
                }
                if run_matrix {
                    for p in &mut self.matrix_pillars {
                        if p.z > 0.0 || p.vz != 0.0 {
                            let accel = -p.z * 165.0 - p.vz * 22.0 - 95.0;
                            p.vz += accel * dt;
                            p.z += p.vz * dt;
                            if p.z <= 0.02 && p.vz.abs() < 6.0 {
                                p.z = 0.0;
                                p.vz = 0.0;
                            } else if p.z < 0.0 {
                                p.z = 0.0;
                                p.vz = -p.vz * 0.12;
                            }
                        }
                    }
                }
            }
        }

        // ---- Styles 3 & 4: Authentic WMP 9/10 Engines (step ONLY when active!) ----
        if run_wmp_bars {
            let has_lr = snap.spectrum_l_64.iter().any(|&v| v.is_finite() && v > 1e-5)
                || snap.spectrum_r_64.iter().any(|&v| v.is_finite() && v > 1e-5);
            let spec_l = if has_lr {
                &snap.spectrum_l_64
            } else {
                &snap.spectrum_64
            };
            let spec_r = if has_lr {
                &snap.spectrum_r_64
            } else {
                &snap.spectrum_64
            };
            self.wmp_bars.step(dt, is_audible, spec_l, spec_r, &snap.wave_l);
        }

        if run_wmp_alchemy {
            self.wmp_alchemy.step(
                dt,
                is_audible,
                &snap.spectrum_64,
                &snap.wave_l,
                &snap.wave_r,
                self.inertia_bass,
                snap.beat_triggered && is_audible,
            );
        }

        // ---- Style 5: Cloudy Analysis Deck ----
        if run_cloudy_analysis {
            let ca = &mut self.cloudy_analysis;
            let spin_target = if is_audible && !reduce_motion { 1.0 } else { 0.0 };
            let spin_k = if spin_target > ca.vinyl_spin {
                1.0 - (-6.0 * dt).exp()
            } else {
                1.0 - (-3.5 * dt).exp()
            };
            ca.vinyl_spin += (spin_target - ca.vinyl_spin) * spin_k;
            if (spin_target - ca.vinyl_spin).abs() < 0.002 {
                ca.vinyl_spin = spin_target;
            }
            if !reduce_motion {
                ca.vinyl_angle_deg = (ca.vinyl_angle_deg + dt * 200.0 * ca.vinyl_spin) % 360.0;
            }

            if is_audible && snap.beat_triggered {
                ca.beat_flash = 1.0;
            } else {
                ca.beat_flash = (ca.beat_flash - dt * 4.0).max(0.0);
            }

            let up_k = 1.0 - (-24.0 * dt).exp();
            let dn_k = 1.0 - (-7.0 * dt).exp();
            let has_lr = snap.spectrum_l_64.iter().any(|&v| v.is_finite() && v > 1e-5)
                || snap.spectrum_r_64.iter().any(|&v| v.is_finite() && v > 1e-5);
            let mut sum_l2 = 0.0f32;
            let mut sum_r2 = 0.0f32;
            for i in 0..64 {
                let tl = if is_audible {
                    clean_unit(if has_lr {
                        snap.spectrum_l_64[i]
                    } else {
                        snap.spectrum_64[i]
                    })
                } else {
                    0.0
                };
                let tr = if is_audible {
                    clean_unit(if has_lr {
                        snap.spectrum_r_64[i]
                    } else {
                        snap.spectrum_64[i]
                    })
                } else {
                    0.0
                };
                ca.spec_l[i] += (tl - ca.spec_l[i]) * if tl > ca.spec_l[i] { up_k } else { dn_k };
                ca.spec_r[i] += (tr - ca.spec_r[i]) * if tr > ca.spec_r[i] { up_k } else { dn_k };
                if !is_audible && ca.spec_l[i] < 1e-4 {
                    ca.spec_l[i] = 0.0;
                }
                if !is_audible && ca.spec_r[i] < 1e-4 {
                    ca.spec_r[i] = 0.0;
                }
                let ext_pl = if is_audible && has_lr {
                    clean_unit(snap.peaks_l_64[i])
                } else {
                    ca.spec_l[i]
                };
                let ext_pr = if is_audible && has_lr {
                    clean_unit(snap.peaks_r_64[i])
                } else {
                    ca.spec_r[i]
                };
                ca.peaks_l[i] = ext_pl.max((ca.peaks_l[i] - dt * 0.35).max(ca.spec_l[i]));
                ca.peaks_r[i] = ext_pr.max((ca.peaks_r[i] - dt * 0.35).max(ca.spec_r[i]));
                sum_l2 += ca.spec_l[i] * ca.spec_l[i];
                sum_r2 += ca.spec_r[i] * ca.spec_r[i];
            }

            let lv_l_t = ((sum_l2 / 64.0).sqrt() * 1.55).clamp(0.0, 1.0);
            let lv_r_t = ((sum_r2 / 64.0).sqrt() * 1.55).clamp(0.0, 1.0);
            ca.lv_l += (lv_l_t - ca.lv_l) * if lv_l_t > ca.lv_l { up_k } else { dn_k };
            ca.lv_r += (lv_r_t - ca.lv_r) * if lv_r_t > ca.lv_r { up_k } else { dn_k };
            ca.hold_l = ca.lv_l.max((ca.hold_l - dt * 0.35).max(0.0));
            ca.hold_r = ca.lv_r.max((ca.hold_r - dt * 0.35).max(0.0));

            let s_k = 1.0 - (-6.0 * dt).exp();
            let bal_t = if is_audible && snap.stereo_balance.is_finite() {
                snap.stereo_balance.clamp(-1.0, 1.0)
            } else {
                0.0
            };
            let corr_t = if is_audible && snap.phase_correlation.is_finite() {
                snap.phase_correlation.clamp(-1.0, 1.0)
            } else {
                1.0
            };
            let wid_t = if is_audible && snap.stereo_width_pct.is_finite() {
                (snap.stereo_width_pct / 100.0).clamp(0.0, 1.0)
            } else {
                0.0
            };
            ca.smooth_bal += (bal_t - ca.smooth_bal) * s_k;
            ca.smooth_corr += (corr_t - ca.smooth_corr) * s_k;
            ca.smooth_wid += (wid_t - ca.smooth_wid) * s_k;

            let lufs_norm = if is_audible && snap.lufs_momentary.is_finite() && snap.lufs_momentary > -68.0 {
                ((snap.lufs_momentary + 34.0) / 30.0).clamp(0.0, 1.0)
            } else if is_audible {
                ((ca.lv_l + ca.lv_r) * 0.5).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let lk = if lufs_norm > ca.loud_shown {
                1.0 - (-36.0 * dt).exp()
            } else {
                1.0 - (-8.0 * dt).exp()
            };
            ca.loud_shown += (lufs_norm - ca.loud_shown) * lk;
            if !is_audible && ca.loud_shown < 0.004 {
                ca.loud_shown = 0.0;
            }
            ca.loud_peak = ca.loud_shown.max((ca.loud_peak - dt * 0.14).max(0.0));

            if is_audible {
                ca.loud_acc += dt;
                while ca.loud_acc >= 0.125 {
                    ca.loud_acc -= 0.125;
                    ca.loud_ring[ca.loud_head] = ca.loud_shown;
                    ca.loud_head = (ca.loud_head + 1) % ca.loud_ring.len();
                    ca.loud_count = (ca.loud_count + 1).min(ca.loud_ring.len());
                }

                ca.gram_acc += dt;
                while ca.gram_acc >= (1.0 / 36.0) {
                    ca.gram_acc -= 1.0 / 36.0;
                    ca.push_gram_column(self.cloudy_last_accent);
                }
            }
        }

        // ---- Style 6: Cloudy Living Backdrop (Silk / Pool / Latent GPU Shader) ----
        if run_cloudy_backdrop {
            self.drop_cooldown = (self.drop_cooldown - dt).max(0.0);
            if !reduce_motion {
                let mesh_speed = 0.65 + self.inertia_bass * 1.15 + self.inertia_beat_pulse * 0.95;
                self.cloudy_mesh_time = (self.cloudy_mesh_time + dt * mesh_speed) % 10_000.0;

                // Drift Pool leaves smoothly across the water surface
                for (idx, lf) in self.pool_leaves.iter_mut().enumerate() {
                    let vx = 0.011 + (idx as f32) * 0.0022;
                    let vy = 0.005 * ((self.time_sec * 0.35 + (idx as f32) * 1.7).sin());
                    lf[0] += vx * dt;
                    lf[1] += vy * dt;
                    lf[2] = (lf[2] + (0.06 + (idx as f32) * 0.012) * dt) % TAU;
                    if lf[0] > 1.08 {
                        lf[0] = -0.08;
                    }
                    if lf[1] > 1.06 {
                        lf[1] = -0.06;
                    } else if lf[1] < -0.06 {
                        lf[1] = 1.06;
                    }
                }

                // Spawn beat ripples in Summer Pool
                let audio_drop = is_audible
                    && (snap.beat_triggered || self.inertia_bass > 0.62)
                    && self.drop_cooldown <= 0.0;
                let ambient_drop = !is_audible
                    && self.cloudy_preset == CloudyBackdropPreset::Pool
                    && self.drop_cooldown <= 0.0
                    && self.ambient_blend > 0.2;
                if audio_drop || ambient_drop {
                    let c = self.pool_drop_cursor as f32 + (self.time_sec * 1.37);
                    let dx = 0.14 + ((c * 0.618_034).fract()) * 0.72;
                    let dy = 0.14 + ((c * 0.381_966 + 0.29).fract()) * 0.72;
                    let strength = if is_audible {
                        (0.68 + self.inertia_bass * 0.42).clamp(0.55, 1.0)
                    } else {
                        0.45
                    };
                    self.pool_drops[self.pool_drop_cursor] = [dx, dy, self.time_sec, strength];
                    self.pool_drop_cursor = (self.pool_drop_cursor + 1) % 8;
                    self.drop_cooldown = if is_audible { 0.28 } else { 2.4 };
                }

                // Smoothly decay pointer stir for Silk
                let ptr_decay = (-3.2 * dt).exp();
                self.silk_pointer[2] *= ptr_decay;
                if self.silk_pointer[2] < 1e-4 {
                    self.silk_pointer[2] = 0.0;
                }
                self.silk_pull[0] *= ptr_decay;
                self.silk_pull[1] *= ptr_decay;
            }
        }

        // ---- Style 7: Folia Pendolo Precision Clockwork ----
        if run_folia_pendolo {
            if !reduce_motion {
                let drive_w = 0.14 + self.inertia_mid * 0.26 + self.inertia_bass * 0.12;
                self.pendolo_main_angle = (self.pendolo_main_angle + dt * drive_w) % TAU;

                if is_audible && snap.beat_triggered {
                    self.pendolo_beat_vel += 4.2 + self.inertia_bass * 3.4;
                    self.pendolo_wave_r = 0.02;
                    self.pendolo_wave_alpha = 0.80;
                }
                self.pendolo_beat_vel *= (-7.2 * dt).exp();
                if self.pendolo_beat_vel.abs() < 1e-3 {
                    self.pendolo_beat_vel = 0.0;
                }
                self.pendolo_beat_angle =
                    (self.pendolo_beat_angle + self.pendolo_beat_vel * dt) % TAU;

                if self.pendolo_wave_alpha > 0.0 {
                    self.pendolo_wave_r += dt * 0.92;
                    self.pendolo_wave_alpha = (self.pendolo_wave_alpha - dt * 0.65).max(0.0);
                }
            } else {
                self.pendolo_beat_vel = 0.0;
                self.pendolo_wave_alpha = 0.0;
            }
        }

        // ---- Style 8: Folia Lumiere Stage + Diorama Dot Polyhedra ----
        if run_folia_lumiere {
            if !reduce_motion {
                let speed_mul = 0.72 + self.inertia_mid * 1.15 + self.inertia_bass * 0.65;
                for cube in &mut self.lumiere_cubes {
                    cube.rx = (cube.rx + cube.vrx * speed_mul * dt) % TAU;
                    cube.ry = (cube.ry + cube.vry * speed_mul * dt) % TAU;
                    cube.rz = (cube.rz + cube.vrz * speed_mul * dt) % TAU;
                }
                for mote in &mut self.lumiere_motes {
                    let drift = 0.65 + self.inertia_high * 1.25;
                    mote.nx = (mote.nx + (mote.vx + (self.time_sec * 0.7 + mote.phase).sin() * 0.005) * dt)
                        .rem_euclid(1.0);
                    mote.ny += mote.vy * drift * dt;
                    if mote.ny < -0.04 {
                        mote.ny = 1.04;
                    }
                }
                if is_audible && snap.beat_triggered && self.lumiere_ripples.len() < 6 {
                    let s = self.time_sec * 1.91 + self.lumiere_ripples.len() as f32 * 0.618;
                    let nx = 0.18 + (s.fract()) * 0.64;
                    let ny = 0.75 + ((s * 1.618).fract()) * 0.16;
                    self.lumiere_ripples.push((nx, ny, 0.015, 0.78));
                }
                for rip in &mut self.lumiere_ripples {
                    rip.2 += dt * (0.28 + self.inertia_bass * 0.22);
                    rip.3 -= dt * 0.56;
                }
                self.lumiere_ripples.retain(|r| r.3 > 0.015);
            } else {
                self.lumiere_ripples.clear();
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn draw(
        &mut self,
        r: &mut D2DRenderer,
        area: RectF,
        snap: &LiveVisualizerSnapshot,
        track: &VizTrackMeta,
        expected_specs: Option<&StreamAudioSpecs>,
        expected_badge: Option<&str>,
        prefs: &AudioPrefs,
        devices: &[AudioOutputDevice],
        artwork_key: Option<&str>,
        measured_fps: f32,
        is_animating: bool,
        fps_cap_label: &str,
        show_spatial_pill: bool,
        hovered_pt: (f32, f32),
        mouse_down: bool,
        reduce_transparency: bool,
    ) {
        self.hit_zones.clear();
        crate::audio_viz::set_active_viz_style_inspector(self.style == VizStyle::AudioInspector);
        crate::audio_viz::set_active_viz_style_soundfield(self.style == VizStyle::SoundfieldLab);

        let pad = 22.0;
        let top_y = area.y + 56.0;

        // Left title "可视化"
        r.draw_text(
            "可视化",
            RectF::new(area.x + pad, top_y, 92.0, 34.0),
            24.0,
            700,
            Theme::TEXT_PRIMARY,
            TextAlign::Left,
            true,
            false,
        );

        // Right FPS telemetry badge
        let fps_txt = if !is_animating {
            format!("静默待机 · {}", fps_cap_label)
        } else if measured_fps > 1.0 {
            format!("{:.0} Hz · {}", measured_fps, fps_cap_label)
        } else {
            format!("60+ Hz · {}", fps_cap_label)
        };
        let fps_w = if area.w >= 1200.0 { 154.0 } else { 118.0 };
        r.draw_mono_text(
            &fps_txt,
            RectF::new(area.right() - pad - fps_w, top_y, fps_w, 34.0),
            11.2,
            500,
            Theme::TEXT_MUTED,
            TextAlign::Right,
            true,
        );

        // Responsive 11-style Liquid Glass Switcher Bar (1 row >= 1040px, balanced 2 rows 6+5 < 1040px)
        let extra_body_shift = if area.w >= 1040.0 {
            let max_avail = (area.w - pad * 2.0 - 96.0 - fps_w - 16.0).max(660.0);
            let seg_w = (area.w - 220.0).clamp(740.0, 968.0).min(max_avail);
            let seg_x = (area.center_x() - seg_w * 0.5).clamp(
                area.x + pad + 96.0,
                (area.right() - pad - fps_w - 8.0 - seg_w).max(area.x + pad + 96.0),
            );
            let seg_rect = RectF::new(seg_x, top_y, seg_w, 34.0);
            r.draw_liquid_glass_button(
                seg_rect,
                17.0,
                GlassBtnVariant::Subtle,
                false,
                false,
                hovered_pt,
                reduce_transparency,
            );
            let pill_w = (seg_w - 8.0) / (VizStyle::ALL.len() as f32);
            let font_sz = if pill_w < 76.0 { 10.6 } else { 11.4 };
            for (idx, &st) in VizStyle::ALL.iter().enumerate() {
                let ir = RectF::new(
                    seg_rect.x + 4.0 + (idx as f32) * pill_w,
                    seg_rect.y + 3.0,
                    pill_w,
                    28.0,
                );
                self.draw_style_pill(r, ir, st, font_sz, hovered_pt, mouse_down, reduce_transparency);
            }
            0.0
        } else {
            let row_h = 30.0;
            let row_gap = 4.0;
            let avail_w = (area.w - pad * 2.0 - 96.0 - fps_w - 12.0).max(340.0);
            let row1_w = avail_w.min(588.0);
            let row1_x = (area.center_x() - row1_w * 0.5).clamp(
                area.x + pad + 96.0,
                (area.right() - pad - fps_w - 6.0 - row1_w).max(area.x + pad + 96.0),
            );
            let row1_rect = RectF::new(row1_x, top_y, row1_w, row_h);
            r.draw_liquid_glass_button(
                row1_rect,
                15.0,
                GlassBtnVariant::Subtle,
                false,
                false,
                hovered_pt,
                reduce_transparency,
            );
            let pw1 = (row1_w - 8.0) / 6.0;
            let fs1 = if pw1 < 76.0 { 10.6 } else { 11.4 };
            for idx in 0..6 {
                let st = VizStyle::ALL[idx];
                let ir = RectF::new(
                    row1_rect.x + 4.0 + (idx as f32) * pw1,
                    row1_rect.y + 3.0,
                    pw1,
                    row_h - 6.0,
                );
                self.draw_style_pill(r, ir, st, fs1, hovered_pt, mouse_down, reduce_transparency);
            }

            let row2_w = (row1_w * (5.0 / 6.0)).clamp(290.0, row1_w);
            let row2_x = area.center_x() - row2_w * 0.5;
            let row2_rect = RectF::new(row2_x, top_y + row_h + row_gap, row2_w, row_h);
            r.draw_liquid_glass_button(
                row2_rect,
                15.0,
                GlassBtnVariant::Subtle,
                false,
                false,
                hovered_pt,
                reduce_transparency,
            );
            let pw2 = (row2_w - 8.0) / 5.0;
            let fs2 = if pw2 < 76.0 { 10.6 } else { 11.4 };
            for idx in 0..5 {
                let st = VizStyle::ALL[6 + idx];
                let ir = RectF::new(
                    row2_rect.x + 4.0 + (idx as f32) * pw2,
                    row2_rect.y + 3.0,
                    pw2,
                    row_h - 6.0,
                );
                self.draw_style_pill(r, ir, st, fs2, hovered_pt, mouse_down, reduce_transparency);
            }
            34.0
        };

        let body_y = top_y + 44.0 + extra_body_shift;
        let body = RectF::new(
            area.x + pad,
            body_y,
            (area.w - pad * 2.0).max(200.0),
            (area.bottom() - body_y - 86.0).max(220.0),
        );

        match self.style {
            VizStyle::AudioInspector => {
                self.draw_audio_inspector_style(
                    r,
                    body,
                    snap,
                    track,
                    expected_specs,
                    expected_badge,
                    prefs,
                    devices,
                    show_spatial_pill,
                    hovered_pt,
                    mouse_down,
                    reduce_transparency,
                );
            }
            VizStyle::SoundfieldLab => {
                self.draw_soundfield_lab_style(
                    r,
                    body,
                    snap,
                    hovered_pt,
                    mouse_down,
                    reduce_transparency,
                );
            }
            VizStyle::OsuCircle => {
                self.draw_osu_circle_style(r, body, snap, artwork_key, hovered_pt, mouse_down);
            }
            VizStyle::AudioLink => {
                self.draw_audiolink_style(
                    r,
                    body,
                    artwork_key,
                    hovered_pt,
                    mouse_down,
                    reduce_transparency,
                );
            }
            VizStyle::ChernobylRods => {
                if self.reactor_sub_style == 0 {
                    self.draw_reactor_matrix_core_style(r, body, snap, track, artwork_key);
                } else {
                    self.draw_chernobyl_rods_style(r, body, snap);
                }
            }
            VizStyle::WmpBarsWaves => {
                self.draw_wmp_bars_style(
                    r,
                    body,
                    snap,
                    hovered_pt,
                    mouse_down,
                    reduce_transparency,
                );
            }
            VizStyle::WmpAlchemy => {
                self.draw_wmp_alchemy_style(r, body, hovered_pt, mouse_down, reduce_transparency);
            }
            VizStyle::CloudyAnalysis => {
                self.draw_cloudy_analysis_style(r, body, snap, track, artwork_key);
            }
            VizStyle::CloudyBackdrop => {
                self.draw_cloudy_backdrop_style(
                    r,
                    body,
                    snap,
                    track,
                    artwork_key,
                    hovered_pt,
                    mouse_down,
                    reduce_transparency,
                );
            }
            VizStyle::FoliaPendolo => {
                self.draw_folia_pendolo_style(r, body, snap, track, artwork_key);
            }
            VizStyle::FoliaLumiere => {
                self.draw_folia_lumiere_style(r, body, snap, artwork_key);
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_style_pill(
        &mut self,
        r: &mut D2DRenderer,
        ir: RectF,
        st: VizStyle,
        font_size: f32,
        hovered_pt: (f32, f32),
        mouse_down: bool,
        reduce_transparency: bool,
    ) {
        let is_sel = self.style == st;
        let is_hov = ir.contains(hovered_pt.0, hovered_pt.1);
        let rad = ir.h * 0.5;
        if is_sel {
            r.draw_liquid_glass_button(
                ir,
                rad,
                GlassBtnVariant::Tinted(Theme::ACCENT_RED),
                is_hov,
                mouse_down,
                hovered_pt,
                reduce_transparency,
            );
        } else if is_hov {
            r.draw_liquid_glass_button(
                ir,
                rad,
                GlassBtnVariant::Regular,
                true,
                mouse_down,
                hovered_pt,
                reduce_transparency,
            );
        }
        r.draw_text(
            st.label(),
            ir,
            font_size,
            if is_sel { 600 } else { 400 },
            if is_sel || is_hov {
                Theme::TEXT_PRIMARY
            } else {
                Theme::TEXT_SECONDARY
            },
            TextAlign::Center,
            true,
            false,
        );
        self.hit_zones.push(VizHitZone {
            rect: ir,
            action: VizHitAction::SelectStyle(st),
        });
    }

    // ========================================================================
    // Style 0: Merged Audio Quality Inspector + Soundstage (ONLY style showing quality details!)
    // ========================================================================
    #[allow(clippy::too_many_arguments)]
    fn draw_audio_inspector_style(
        &mut self,
        r: &mut D2DRenderer,
        body: RectF,
        snap: &LiveVisualizerSnapshot,
        track: &VizTrackMeta,
        expected_specs: Option<&StreamAudioSpecs>,
        expected_badge: Option<&str>,
        prefs: &AudioPrefs,
        devices: &[AudioOutputDevice],
        show_spatial_pill: bool,
        hovered_pt: (f32, f32),
        mouse_down: bool,
        reduce_transparency: bool,
    ) {
        let gap = 12.0;
        let top_cards_h = 124.0f32.min(body.h * 0.29).max(106.0);
        let half_w = (body.w - gap) * 0.5;

        // --- Card A: Expected Stream Audio Quality (restrained 3-line hierarchy) ---
        let exp_card = RectF::new(body.x, body.y, half_w, top_cards_h);
        r.fill_rounded_rect(exp_card, 12.0, Theme::BG_ELEVATED);
        r.stroke_rounded_rect(exp_card, 12.0, Theme::SEPARATOR, 1.0);

        let pb_status = if track.active {
            track.status.as_str()
        } else {
            ""
        };
        let (exp_status, exp_tier, exp_spec) = format_expected_quality_lines(
            pb_status,
            expected_specs,
            expected_badge,
            prefs,
            snap,
        );

        let status_col = if exp_status == "Playing" {
            Theme::SIGNAL_GREEN
        } else {
            Theme::TEXT_MUTED
        };
        r.draw_text(
            &exp_status,
            RectF::new(exp_card.x + 14.0, exp_card.y + 10.0, exp_card.w - 28.0, 16.0),
            11.5,
            600,
            status_col,
            TextAlign::Left,
            true,
            false,
        );
        r.draw_text(
            &exp_tier,
            RectF::new(exp_card.x + 14.0, exp_card.y + 30.0, exp_card.w - 28.0, 26.0),
            17.5,
            700,
            Theme::TEXT_PRIMARY,
            TextAlign::Left,
            true,
            false,
        );
        r.draw_mono_text(
            &exp_spec,
            RectF::new(exp_card.x + 14.0, exp_card.y + 59.0, exp_card.w - 28.0, 18.0),
            12.2,
            500,
            Theme::SIGNAL_CYAN,
            TextAlign::Left,
            true,
        );

        // Quick Tier Pills at bottom of Expected Card (spatial/Atmos hidden by default unless enabled)
        let tiers: &[(&str, i64, bool, i64)] = if show_spatial_pill || prefs.dolby_atmos_setting == 20 {
            &[
                ("Hi-Res", 20i64, true, 30i64),
                ("无损", 15, true, 30),
                ("AAC", 10, false, 30),
                ("全景声", 20, true, 20),
            ]
        } else {
            &[
                ("Hi-Res", 20i64, true, 30i64),
                ("无损", 15, true, 30),
                ("AAC", 10, false, 30),
            ]
        };
        let mut pill_x = exp_card.x + 14.0;
        let pill_y = exp_card.bottom() - 28.0;
        for &(lbl, q, loss, atm) in tiers {
            let active = if atm == 20 {
                prefs.dolby_atmos_setting == 20
            } else if !loss {
                !prefs.lossless_enabled && prefs.dolby_atmos_setting != 20
            } else {
                prefs.lossless_enabled
                    && prefs.dolby_atmos_setting != 20
                    && prefs.streaming_audio_quality == q
            };
            let pr = RectF::new(pill_x, pill_y, 52.0, 21.0);
            let is_hov = pr.contains(hovered_pt.0, hovered_pt.1);
            r.draw_liquid_glass_button(
                pr,
                10.5,
                if active {
                    GlassBtnVariant::Tinted(Theme::ACCENT_RED)
                } else {
                    GlassBtnVariant::Subtle
                },
                is_hov,
                mouse_down,
                hovered_pt,
                reduce_transparency,
            );
            r.draw_text(
                lbl,
                pr,
                11.0,
                if active { 600 } else { 400 },
                if active || is_hov {
                    Theme::TEXT_PRIMARY
                } else {
                    Theme::TEXT_SECONDARY
                },
                TextAlign::Center,
                true,
                false,
            );
            self.hit_zones.push(VizHitZone {
                rect: pr,
                action: VizHitAction::SwitchQualityTier(q, loss, atm),
            });
            pill_x += 57.0;
        }

        if devices.len() > 1 {
            let dev_btn = RectF::new(exp_card.right() - 80.0, pill_y, 66.0, 21.0);
            if dev_btn.x > pill_x + 4.0 {
                let dev_hov = dev_btn.contains(hovered_pt.0, hovered_pt.1);
                r.draw_liquid_glass_button(
                    dev_btn,
                    10.5,
                    GlassBtnVariant::Subtle,
                    dev_hov,
                    mouse_down,
                    hovered_pt,
                    reduce_transparency,
                );
                r.draw_text(
                    "切换设备",
                    dev_btn,
                    10.8,
                    500,
                    if dev_hov {
                        Theme::TEXT_PRIMARY
                    } else {
                        Theme::TEXT_SECONDARY
                    },
                    TextAlign::Center,
                    true,
                    false,
                );
                self.hit_zones.push(VizHitZone {
                    rect: dev_btn,
                    action: VizHitAction::CycleOutputDevice,
                });
            }
        }

        // --- Card B: Actual Detected System Audio Quality (Maximally Restrained, ZERO Color Transitions) ---
        let det_card = RectF::new(exp_card.right() + gap, body.y, half_w, top_cards_h);
        r.fill_rounded_rect(det_card, 12.0, Theme::BG_ELEVATED);
        r.stroke_rounded_rect(det_card, 12.0, Theme::SEPARATOR, 1.0);

        let rst_btn = RectF::new(det_card.right() - 48.0, det_card.y + 8.0, 36.0, 21.0);
        let frz_btn = RectF::new(rst_btn.x - 42.0, det_card.y + 8.0, 38.0, 21.0);
        let auto_btn = RectF::new(frz_btn.x - 56.0, det_card.y + 8.0, 52.0, 21.0);

        let hdr_avail_w = inspector_detected_header_avail_w(det_card.w);
        let status_hdr =
            format_inspector_detected_header(snap.active_signal, snap.confidence_pct, hdr_avail_w);
        r.draw_text(
            &status_hdr,
            RectF::new(det_card.x + 14.0, det_card.y + 10.0, hdr_avail_w, 16.0),
            INSPECTOR_HEADER_FONT_SIZE,
            500,
            Theme::TEXT_MUTED,
            TextAlign::Left,
            true,
            false,
        );
        for (br, lbl, is_active_toggle, act) in [
            (
                auto_btn,
                if snap.auto_reset_silence {
                    "自动清零"
                } else {
                    "保持"
                },
                snap.auto_reset_silence,
                VizHitAction::InspectorToggleAutoReset,
            ),
            (
                frz_btn,
                if snap.paused { "恢复" } else { "冻结" },
                snap.paused,
                VizHitAction::InspectorTogglePause,
            ),
            (rst_btn, "重测", false, VizHitAction::InspectorReset),
        ] {
            let bhov = br.contains(hovered_pt.0, hovered_pt.1);
            r.draw_liquid_glass_button(
                br,
                10.5,
                GlassBtnVariant::Subtle,
                bhov,
                mouse_down,
                hovered_pt,
                reduce_transparency,
            );
            if is_active_toggle {
                r.stroke_rounded_rect(br, 10.5, Color::rgba(255, 255, 255, 0.22), 1.0);
            }
            r.draw_text(
                lbl,
                br,
                10.6,
                500,
                if is_active_toggle || bhov {
                    Theme::TEXT_PRIMARY
                } else {
                    Theme::TEXT_SECONDARY
                },
                TextAlign::Center,
                true,
                false,
            );
            self.hit_zones.push(VizHitZone {
                rect: br,
                action: act,
            });
        }

        r.draw_text(
            &snap.verdict_title,
            RectF::new(det_card.x + 14.0, det_card.y + 30.0, det_card.w - 28.0, 26.0),
            16.5,
            600,
            Theme::TEXT_PRIMARY,
            TextAlign::Left,
            true,
            false,
        );

        let cut_str = if snap.cutoff_hz > 1000.0 {
            format!("{:.1} kHz", snap.cutoff_hz / 1000.0)
        } else {
            "--".to_string()
        };
        let det_spec = if snap.active_signal || snap.paused {
            format!(
                "{cut_str} · {} · {}",
                snap.detected_bit_grid, snap.estimated_bitrate
            )
        } else {
            format!(
                "{:.1} kHz / {}-bit",
                snap.sample_rate as f32 / 1000.0,
                snap.bit_depth
            )
        };
        r.draw_mono_text(
            &det_spec,
            RectF::new(det_card.x + 14.0, det_card.y + 59.0, det_card.w - 28.0, 18.0),
            11.8,
            500,
            Theme::TEXT_SECONDARY,
            TextAlign::Left,
            true,
        );

        let det_foot = if snap.active_signal || snap.paused {
            format!(
                "落差 {:.1} dB · 空洞 {:.1}% · {:.1} dBFS",
                snap.brickwall_drop_db, snap.mdct_hole_pct, snap.rms_db
            )
        } else {
            snap.device_name.clone()
        };
        r.draw_mono_text(
            &det_foot,
            RectF::new(
                det_card.x + 14.0,
                det_card.bottom() - 26.0,
                det_card.w - 28.0,
                16.0,
            ),
            10.8,
            400,
            Theme::TEXT_MUTED,
            TextAlign::Left,
            true,
        );

        // --- 2x2 High-Refresh Instrument Grid ---
        let grid_y = body.y + top_cards_h + gap;
        let grid_h = (body.bottom() - grid_y).max(160.0);
        let cell_h = (grid_h - gap) * 0.5;

        let p_tl = RectF::new(body.x, grid_y, half_w, cell_h);
        let p_tr = RectF::new(body.x + half_w + gap, grid_y, half_w, cell_h);
        let p_bl = RectF::new(body.x, grid_y + cell_h + gap, half_w, cell_h);
        let p_br = RectF::new(body.x + half_w + gap, grid_y + cell_h + gap, half_w, cell_h);

        self.draw_waterfall_panel(r, p_tl, snap);
        self.draw_fft_cutoff_panel(r, p_tr, snap);
        self.draw_soundstage_panel(r, p_bl, snap);
        self.draw_musical_scope_panel(r, p_br, snap);
    }

    fn draw_waterfall_panel(
        &self,
        r: &mut D2DRenderer,
        panel: RectF,
        snap: &LiveVisualizerSnapshot,
    ) {
        r.fill_rounded_rect(panel, 12.0, Color::rgb(8, 9, 14));
        r.stroke_rounded_rect(panel, 12.0, Theme::SEPARATOR, 1.0);

        let nyq_hz = snap.nyquist_hz.max(8_000.0);
        let disp_max_hz = self.adaptive_max_hz.clamp(8_000.0, nyq_hz);
        let disp_khz = disp_max_hz / 1000.0;
        r.draw_text(
            &format!("声谱瀑布 · 0–{disp_khz:.0} kHz"),
            RectF::new(panel.x + 12.0, panel.y + 6.0, panel.w - 24.0, 18.0),
            11.5,
            600,
            Theme::TEXT_SECONDARY,
            TextAlign::Left,
            true,
            false,
        );

        let plot = RectF::new(
            panel.x + 40.0,
            panel.y + 30.0,
            (panel.w - 50.0).max(40.0),
            (panel.h - 38.0).max(40.0),
        );
        r.update_and_draw_waterfall(
            plot,
            &snap.inst_spectrum_db,
            Some(&snap.inst_spectrum_low24_db),
            nyq_hz,
            disp_max_hz,
            !snap.paused && snap.active_signal,
            self.last_dt_sec,
        );

        let step_k = if disp_khz > 52.0 {
            16.0
        } else if disp_khz > 28.0 {
            8.0
        } else {
            4.0
        };
        let mut khz = 0.0f32;
        while khz <= disp_khz + 0.05 {
            let y = plot.y + plot.h * (1.0 - (khz / disp_khz).clamp(0.0, 1.0));
            r.draw_line(
                plot.x,
                y,
                plot.right(),
                y,
                Color::rgba(255, 255, 255, 0.08),
                1.0,
            );
            r.draw_mono_text(
                &format!("{khz:.0}k"),
                RectF::new(panel.x + 2.0, y - 7.0, 34.0, 14.0),
                10.0,
                400,
                Theme::TEXT_MUTED,
                TextAlign::Right,
                true,
            );
            khz += step_k;
        }

        if snap.cutoff_hz > 4000.0 && snap.analyzed_frames >= 4 {
            let ratio = (snap.cutoff_hz / disp_max_hz.max(1.0)).clamp(0.0, 1.0);
            let cy = plot.y + plot.h * (1.0 - ratio);
            let is_lossy_cut = snap.tier_code.starts_with("lossy");
            let line_col = if is_lossy_cut {
                Theme::ACCENT_RED
            } else {
                Theme::SIGNAL_CYAN
            };
            r.draw_line(plot.x, cy, plot.right(), cy, line_col, 1.5);
            let tag_rect = RectF::new(plot.x + 6.0, (cy - 18.0).max(plot.y + 2.0), 74.0, 16.0);
            r.fill_rounded_rect(tag_rect, 4.0, Color::rgba(8, 10, 16, 0.84));
            let tag_lbl = format!("{:.1} kHz", snap.cutoff_hz / 1000.0);
            r.draw_mono_text(
                &tag_lbl,
                tag_rect,
                10.0,
                600,
                line_col,
                TextAlign::Center,
                true,
            );
        }
    }

    fn draw_fft_cutoff_panel(
        &mut self,
        r: &mut D2DRenderer,
        panel: RectF,
        snap: &LiveVisualizerSnapshot,
    ) {
        r.fill_rounded_rect(panel, 12.0, Color::rgb(8, 9, 14));
        r.stroke_rounded_rect(panel, 12.0, Theme::SEPARATOR, 1.0);

        let nyq = snap.nyquist_hz.max(8_000.0);
        let disp_max = self.adaptive_max_hz.clamp(8_000.0, nyq);
        let disp_khz = disp_max / 1000.0;
        r.draw_text(
            &format!("FFT 频谱 · 0–{disp_khz:.0} kHz"),
            RectF::new(panel.x + 12.0, panel.y + 6.0, panel.w - 24.0, 18.0),
            11.5,
            600,
            Theme::TEXT_SECONDARY,
            TextAlign::Left,
            true,
            false,
        );

        let plot = RectF::new(
            panel.x + 38.0,
            panel.y + 30.0,
            (panel.w - 48.0).max(40.0),
            (panel.h - 46.0).max(40.0),
        );
        let min_db = -108.0f32;
        let max_db = 0.0f32;

        for &db in &[0.0f32, -24.0, -48.0, -72.0, -96.0] {
            let y = plot.y + plot.h * ((max_db - db) / (max_db - min_db));
            r.draw_line(
                plot.x,
                y,
                plot.right(),
                y,
                Color::rgba(255, 255, 255, 0.065),
                1.0,
            );
            r.draw_mono_text(
                &format!("{db:.0}"),
                RectF::new(panel.x + 2.0, y - 7.0, 32.0, 14.0),
                9.8,
                400,
                Theme::TEXT_MUTED,
                TextAlign::Right,
                true,
            );
        }

        for &(hz, col) in &[
            (16_000.0f32, Color::rgba(250, 45, 72, 0.25)),
            (20_000.0f32, Color::rgba(191, 90, 242, 0.28)),
            (22_050.0f32, Color::rgba(48, 209, 88, 0.28)),
            (24_000.0f32, Color::rgba(50, 173, 230, 0.26)),
            (48_000.0f32, Color::rgba(255, 190, 56, 0.26)),
        ] {
            if hz < disp_max - 200.0 {
                let x = plot.x + plot.w * (hz / disp_max);
                r.draw_line(x, plot.y, x, plot.bottom(), col, 1.0);
            }
        }

        let step_k = if disp_khz > 52.0 {
            16.0
        } else if disp_khz > 28.0 {
            8.0
        } else {
            4.0
        };
        let mut k = 0.0f32;
        while k <= disp_khz + 0.05 {
            let x = plot.x + plot.w * (k / disp_khz).clamp(0.0, 1.0);
            r.draw_mono_text(
                &format!("{k:.0}k"),
                RectF::new(x - 16.0, plot.bottom() + 2.0, 32.0, 14.0),
                9.8,
                400,
                Theme::TEXT_MUTED,
                TextAlign::Center,
                true,
            );
            k += step_k;
        }

        let use_low24 = disp_max <= 24_050.0 && snap.peak_envelope_low24_db.len() >= 64;
        let low_cap_hz = nyq.min(24_000.0);
        let fill_curve = |pts: &mut Vec<(f32, f32)>, bins: &[f32], src_max_hz: f32| {
            let n_src = bins.len();
            pts.clear();
            const CURVE_SAMPLES: usize = 128;
            for i in 0..CURVE_SAMPLES {
                let u = (i as f32) / ((CURVE_SAMPLES - 1) as f32);
                let freq = u * disp_max;
                let pos = ((freq / src_max_hz.max(1.0)) * ((n_src - 1) as f32))
                    .clamp(0.0, (n_src - 1) as f32);
                let i0 = pos.floor() as usize;
                let i1 = (i0 + 1).min(n_src - 1);
                let frac = pos - (i0 as f32);
                let db = (bins[i0] + (bins[i1] - bins[i0]) * frac).clamp(min_db, max_db);
                let x = plot.x + u * plot.w;
                let y = plot.y + plot.h * ((max_db - db) / (max_db - min_db));
                pts.push((x, y));
            }
        };

        let env_bins = if use_low24 {
            (&snap.peak_envelope_low24_db, low_cap_hz)
        } else {
            (&snap.peak_envelope_db, nyq)
        };
        if env_bins.0.len() >= 64 {
            fill_curve(&mut self.scratch_pts_a, env_bins.0, env_bins.1);
            r.draw_polyline(
                &self.scratch_pts_a,
                Theme::SIGNAL_CYAN.with_alpha(0.92),
                1.6,
                false,
            );
        }

        let inst_bins = if use_low24 && snap.inst_spectrum_low24_db.len() >= 64 {
            (&snap.inst_spectrum_low24_db, low_cap_hz)
        } else {
            (&snap.inst_spectrum_db, nyq)
        };
        if inst_bins.0.len() >= 64 {
            fill_curve(&mut self.scratch_pts_a, inst_bins.0, inst_bins.1);
            r.draw_polyline(
                &self.scratch_pts_a,
                Theme::ACCENT_RED.with_alpha(0.84),
                1.25,
                false,
            );
        }

        if snap.cutoff_hz > 4000.0 && snap.analyzed_frames >= 4 {
            let cx = plot.x + (snap.cutoff_hz / disp_max).clamp(0.0, 1.0) * plot.w;
            r.draw_line(cx, plot.y, cx, plot.bottom(), Theme::SIGNAL_AMBER, 1.6);
        }
    }

    /// Panel 3 (BL): Stereo Soundstage / Goniometer (`声场图`) backed by a continuous-decay CRT
    /// phosphor surface (`SoundstagePhosphorSurface`). Click panel to toggle monochrome <-> 5-band!
    fn draw_soundstage_panel(
        &mut self,
        r: &mut D2DRenderer,
        panel: RectF,
        snap: &LiveVisualizerSnapshot,
    ) {
        self.hit_zones.push(VizHitZone {
            rect: panel,
            action: VizHitAction::ToggleSoundstageColorMode,
        });

        r.fill_rounded_rect(panel, 12.0, Color::rgb(8, 9, 14));
        r.stroke_rounded_rect(panel, 12.0, Theme::SEPARATOR, 1.0);

        r.draw_text(
            "声场图",
            RectF::new(panel.x + 12.0, panel.y + 6.0, 64.0, 18.0),
            11.5,
            600,
            Theme::TEXT_SECONDARY,
            TextAlign::Left,
            true,
            false,
        );
        let stage_hdr_metrics = if snap.active_signal || snap.paused {
            format!(
                "{:.0}% · {:+.2}",
                snap.stereo_width_pct, snap.phase_correlation
            )
        } else {
            "-- · --".to_string()
        };
        r.draw_mono_text(
            &stage_hdr_metrics,
            RectF::new(panel.right() - 120.0, panel.y + 6.0, 108.0, 18.0),
            10.5,
            500,
            if snap.active_signal {
                Theme::SIGNAL_CYAN
            } else {
                Theme::TEXT_MUTED
            },
            TextAlign::Right,
            true,
        );

        let stage_rect = RectF::new(
            panel.x + 12.0,
            panel.y + 26.0,
            panel.w - 24.0,
            (panel.h - 46.0).max(40.0),
        );
        let cx = stage_rect.center_x();
        let rad = (stage_rect.w * 0.44).min(stage_rect.h - 22.0).max(28.0);
        let cy = (stage_rect.bottom() - 10.0).max(stage_rect.y + rad + 12.0);

        // Cached upper-semicircle concentric reference arcs (0.33, 0.66, 1.0)
        let arc_key = (cx.to_bits(), cy.to_bits(), rad.to_bits());
        if self.soundstage_arcs_cache.0 != arc_key.0
            || self.soundstage_arcs_cache.1 != arc_key.1
            || self.soundstage_arcs_cache.2 != arc_key.2
            || self.soundstage_arcs_cache.3[0].is_empty()
        {
            const FRACS: [f32; 3] = [1.0, 0.66, 0.33];
            for (idx, &frac) in FRACS.iter().enumerate() {
                let rr = rad * frac;
                let dst = &mut self.soundstage_arcs_cache.3[idx];
                dst.clear();
                dst.reserve(37);
                for k in 0..=36 {
                    let ang = (k as f32 / 36.0) * PI;
                    dst.push((cx + rr * ang.cos(), cy - rr * ang.sin()));
                }
            }
            self.soundstage_arcs_cache.0 = arc_key.0;
            self.soundstage_arcs_cache.1 = arc_key.1;
            self.soundstage_arcs_cache.2 = arc_key.2;
        }
        for (idx, a) in [(0usize, 0.13f32), (1, 0.08), (2, 0.05)] {
            r.draw_polyline(
                &self.soundstage_arcs_cache.3[idx],
                Color::rgba(255, 255, 255, a),
                1.0,
                false,
            );
        }
        r.draw_line(cx - rad, cy, cx + rad, cy, Color::rgba(255, 255, 255, 0.12), 1.0);
        r.draw_line(cx, cy, cx, cy - rad, Color::rgba(255, 255, 255, 0.12), 1.0);
        let diag = rad * FRAC_1_SQRT_2;
        r.draw_line(cx, cy, cx - diag, cy - diag, Color::rgba(50, 173, 230, 0.22), 1.0);
        r.draw_line(cx, cy, cx + diag, cy - diag, Color::rgba(250, 45, 72, 0.22), 1.0);

        r.draw_mono_text(
            "M",
            RectF::new(cx - 10.0, cy - rad - 13.0, 20.0, 12.0),
            9.5,
            600,
            Theme::TEXT_MUTED,
            TextAlign::Center,
            true,
        );
        r.draw_mono_text(
            "L",
            RectF::new(cx - diag - 15.0, cy - diag - 11.0, 15.0, 12.0),
            9.5,
            600,
            Theme::SIGNAL_CYAN,
            TextAlign::Center,
            true,
        );
        r.draw_mono_text(
            "R",
            RectF::new(cx + diag + 1.0, cy - diag - 11.0, 15.0, 12.0),
            9.5,
            600,
            Theme::ACCENT_RED,
            TextAlign::Center,
            true,
        );

        // Compact color mode indicator in top-left of Soundstage panel
        let mut lx = panel.x + 12.0;
        let ly = panel.y + 26.0;
        if self.soundstage_multicolor {
            for b in 0..5 {
                let col = SOUNDSTAGE_BAND_COLORS[b];
                r.fill_circle(lx + 4.0, ly + 6.0, 3.0, col);
                let lbl = SOUNDSTAGE_BAND_LABELS[b];
                let lw = if lbl.chars().count() > 1 { 24.0 } else { 15.0 };
                r.draw_text(
                    lbl,
                    RectF::new(lx + 9.0, ly, lw, 12.0),
                    9.2,
                    500,
                    Theme::TEXT_MUTED,
                    TextAlign::Left,
                    true,
                    false,
                );
                lx += lw + 12.0;
            }
        } else {
            r.fill_circle(lx + 4.0, ly + 6.0, 3.0, SOUNDSTAGE_MONO_BLUE);
            r.draw_text(
                "单色",
                RectF::new(lx + 10.0, ly, 34.0, 12.0),
                9.2,
                500,
                Theme::TEXT_MUTED,
                TextAlign::Left,
                true,
                false,
            );
        }

        // Composite the continuous-decay premultiplied BGRA phosphor surface cleanly over the semicircle!
        if self.soundstage_surface.max_energy > 0.0005 {
            let semi_rect = RectF::new(cx - rad, cy - rad, rad * 2.0, rad + 2.0);
            r.draw_bgra_surface(
                SLOT_SOUNDSTAGE,
                self.soundstage_surface.w as u32,
                self.soundstage_surface.h as u32,
                &self.soundstage_surface.bgra_out,
                semi_rect,
                0.0,
                true,
                1.0,
            );
        } else if !self.last_reduce_motion && self.ambient_blend > 0.01 {
            let breath = 0.5 + 0.5 * (self.ambient_phase * 0.95).sin();
            let glow_r = (rad * (0.14 + 0.08 * breath)).max(10.0);
            r.fill_radial_glow(
                cx,
                cy - 2.0,
                glow_r,
                glow_r * 0.72,
                SOUNDSTAGE_MONO_BLUE.with_alpha((0.10 + 0.08 * breath) * self.ambient_blend),
                SOUNDSTAGE_MONO_BLUE.with_alpha(0.0),
            );
            r.fill_circle(
                cx,
                cy - 2.0,
                1.8 + 0.55 * breath * self.ambient_blend,
                SOUNDSTAGE_MONO_BLUE.with_alpha(0.56 + 0.24 * breath * self.ambient_blend),
            );
        } else {
            r.fill_circle(cx, cy - 2.0, 1.8, SOUNDSTAGE_MONO_BLUE.with_alpha(0.58));
        }

        // Bottom Symmetric Left (`L`) & Right (`R`) AGC-Normalized Channel Level Bars
        let bar_y = panel.bottom() - 16.0;
        let total_bar = RectF::new(panel.x + 26.0, bar_y, (panel.w - 52.0).max(40.0), 6.0);
        let gap_mid = 6.0;
        let half_bar_w = ((total_bar.w - gap_mid) * 0.5).max(12.0);
        let left_track = RectF::new(total_bar.x, bar_y, half_bar_w, 6.0);
        let right_track = RectF::new(total_bar.x + half_bar_w + gap_mid, bar_y, half_bar_w, 6.0);

        r.fill_rounded_rect(left_track, 3.0, Color::rgba(255, 255, 255, 0.08));
        r.fill_rounded_rect(right_track, 3.0, Color::rgba(255, 255, 255, 0.08));
        r.fill_circle(total_bar.center_x(), bar_y + 3.0, 1.6, Theme::TEXT_MUTED);

        let (lvl_l, lvl_r) = (self.smooth_lvl_l, self.smooth_lvl_r);
        if lvl_l > 0.01 {
            let fw_l = (lvl_l * half_bar_w).clamp(3.0, half_bar_w);
            r.fill_rounded_rect(
                RectF::new(left_track.right() - fw_l, bar_y, fw_l, 6.0),
                3.0,
                Theme::SIGNAL_CYAN,
            );
        }
        if lvl_r > 0.01 {
            let fw_r = (lvl_r * half_bar_w).clamp(3.0, half_bar_w);
            r.fill_rounded_rect(
                RectF::new(right_track.x, bar_y, fw_r, 6.0),
                3.0,
                Theme::ACCENT_RED,
            );
        }

        r.draw_mono_text(
            "L",
            RectF::new(panel.x + 6.0, bar_y - 4.0, 18.0, 14.0),
            9.5,
            600,
            Theme::SIGNAL_CYAN,
            TextAlign::Left,
            true,
        );
        r.draw_mono_text(
            "R",
            RectF::new(panel.right() - 24.0, bar_y - 4.0, 18.0, 14.0),
            9.5,
            600,
            Theme::ACCENT_RED,
            TextAlign::Right,
            true,
        );
    }

    /// Panel 4 (BR): Schmitt-Triggered Direct Stereo Oscilloscope (top 40%) + 32-Band Spectrum (bottom 60%)
    fn draw_musical_scope_panel(
        &mut self,
        r: &mut D2DRenderer,
        panel: RectF,
        snap: &LiveVisualizerSnapshot,
    ) {
        r.fill_rounded_rect(panel, 12.0, Color::rgb(8, 9, 14));
        r.stroke_rounded_rect(panel, 12.0, Theme::SEPARATOR, 1.0);

        r.draw_text(
            "频谱与示波",
            RectF::new(panel.x + 12.0, panel.y + 6.0, panel.w - 150.0, 18.0),
            11.5,
            600,
            Theme::TEXT_SECONDARY,
            TextAlign::Left,
            true,
            false,
        );
        r.draw_mono_text(
            &format!(
                "Peak {:.1} · DR {:.1} dB",
                snap.peak_db_l.max(snap.peak_db_r),
                snap.dynamic_range_db
            ),
            RectF::new(panel.right() - 148.0, panel.y + 6.0, 136.0, 18.0),
            10.5,
            500,
            Theme::TEXT_MUTED,
            TextAlign::Right,
            true,
        );

        let inner = RectF::new(
            panel.x + 12.0,
            panel.y + 26.0,
            (panel.w - 24.0).max(40.0),
            (panel.h - 36.0).max(40.0),
        );
        let wave_h = inner.h * 0.40;
        let spec_y = inner.y + wave_h + 6.0;
        let spec_h = (inner.bottom() - spec_y).max(24.0);

        // Top 40%: Direct Schmitt-triggered 20ms AGC-normalized stereo oscilloscope
        let mid_y = inner.y + wave_h * 0.5;
        r.draw_line(
            inner.x,
            mid_y,
            inner.right(),
            mid_y,
            Color::rgba(255, 255, 255, 0.07),
            1.0,
        );
        {
            const DRAW_PTS: usize = 96;
            self.scratch_pts_a.clear();
            self.scratch_pts_b.clear();
            let denom = (DRAW_PTS - 1) as f32;
            let show_idle_trace = !self.last_reduce_motion && self.ambient_blend > 0.01;
            let phase = self.ambient_phase;

            let (src_l, src_r, src_gain): (&[f32], &[f32], f32) =
                if snap.active_signal && snap.wave_l.len() >= 16 && snap.wave_r.len() >= 16 {
                    (&snap.wave_l, &snap.wave_r, 1.0)
                } else if self.wave_fade > 0.008
                    && self.last_wave_l.len() >= 16
                    && self.last_wave_r.len() >= 16
                {
                    (&self.last_wave_l, &self.last_wave_r, self.wave_fade)
                } else {
                    (&[], &[], 0.0)
                };

            for i in 0..DRAW_PTS {
                let u = (i as f32) / denom;
                let x = inner.x + u * inner.w;
                let idle_env = (u * PI).sin().max(0.0);
                let idle_l = if show_idle_trace {
                    (u * 4.0 * PI - phase * 1.15).sin() * 0.055 * idle_env * self.ambient_blend
                } else {
                    0.0
                };
                let idle_r = if show_idle_trace {
                    (u * 4.0 * PI - phase * 1.15 + 0.65).sin()
                        * 0.044
                        * idle_env
                        * self.ambient_blend
                } else {
                    0.0
                };

                let (sl, sr) = if !src_l.is_empty() && !src_r.is_empty() {
                    let nl = src_l.len();
                    let nr = src_r.len();
                    let pos_l = u * ((nl - 1) as f32);
                    let il0 = (pos_l.floor() as usize).min(nl - 1);
                    let il1 = (il0 + 1).min(nl - 1);
                    let fl = pos_l - (il0 as f32);
                    let vl = src_l[il0] * (1.0 - fl) + src_l[il1] * fl;

                    let pos_r = u * ((nr - 1) as f32);
                    let ir0 = (pos_r.floor() as usize).min(nr - 1);
                    let ir1 = (ir0 + 1).min(nr - 1);
                    let fr = pos_r - (ir0 as f32);
                    let vr = src_r[ir0] * (1.0 - fr) + src_r[ir1] * fr;
                    (
                        if vl.is_finite() { vl * src_gain } else { 0.0 },
                        if vr.is_finite() { vr * src_gain } else { 0.0 },
                    )
                } else {
                    (0.0, 0.0)
                };

                let wl = (sl + idle_l).clamp(-1.0, 1.0);
                let wr = (sr + idle_r).clamp(-1.0, 1.0);
                self.scratch_pts_a.push((x, mid_y - wl * wave_h * 0.44));
                self.scratch_pts_b.push((x, mid_y - wr * wave_h * 0.44));
            }
            r.draw_polyline(
                &self.scratch_pts_b,
                Theme::SIGNAL_CYAN.with_alpha(0.68),
                1.3,
                false,
            );
            r.draw_polyline(
                &self.scratch_pts_a,
                Theme::ACCENT_RED.with_alpha(0.90),
                1.6,
                false,
            );
        }

        // Bottom 60%: 32-band musical spectrum + aligned peak-hold caps
        let step = inner.w / 32.0;
        let bw = (step * 0.68).max(2.5);
        let base_y = spec_y + spec_h;
        for i in 0..32 {
            let v = self.inertia_spec_32[i].clamp(0.0, 1.0);
            let bh = (v * spec_h).max(2.0);
            let bx = inner.x + (i as f32) * step + (step - bw) * 0.5;
            let bar_col = Theme::SIGNAL_CYAN.lerp(Theme::ACCENT_RED, (i as f32) / 31.0);
            r.fill_rounded_rect(RectF::new(bx, base_y - bh, bw, bh), 2.0, bar_col);

            let pk = snap.peaks_32[i].clamp(0.0, 1.0).max(v);
            if pk > 0.03 {
                r.fill_rect(
                    RectF::new(bx, (base_y - pk * spec_h - 2.0).max(spec_y), bw, 2.0),
                    Color::rgba(255, 255, 255, 0.80),
                );
            }
        }
    }

    // ========================================================================
    // Style 2: Authentic osu!lazer (律动圆环 — D3D11 HLSL TrianglesV2 + 200x5 Sunburst + OsuLogo physics)
    // ========================================================================
    fn draw_osu_circle_style(
        &mut self,
        r: &mut D2DRenderer,
        body: RectF,
        snap: &LiveVisualizerSnapshot,
        artwork_key: Option<&str>,
        hovered_pt: (f32, f32),
        mouse_down: bool,
    ) {
        let stage = body;
        let min_dim = stage.w.min(stage.h).max(1.0);
        let base_cx = stage.center_x();
        let base_cy = stage.center_y() - stage.h * 0.012;
        let base_disc_r = min_dim * 0.235;

        // Smooth interactive elastic hover (1.0 -> 1.06, mouse_down -> 0.95) & +-24 DIP rubber-band drag
        let dt = self.last_dt_sec.clamp(0.001, 0.05);
        if self.last_reduce_motion {
            self.osu_hover_scale = 1.0;
            self.osu_hover_vel = 0.0;
            self.osu_drag_offset = [0.0, 0.0];
            self.osu_drag_vel = [0.0, 0.0];
            self.osu_dragging = false;
        } else {
            let cur_cx = base_cx + self.osu_drag_offset[0];
            let cur_cy = base_cy + self.osu_drag_offset[1];
            let dx_c = hovered_pt.0 - cur_cx;
            let dy_c = hovered_pt.1 - cur_cy;
            let in_disc = stage.contains(hovered_pt.0, hovered_pt.1)
                && (dx_c * dx_c + dy_c * dy_c).sqrt() <= base_disc_r * 1.16;

            if !mouse_down {
                self.osu_dragging = false;
            } else if in_disc {
                self.osu_dragging = true;
            }

            let hover_target = if self.osu_dragging {
                0.95
            } else if in_disc {
                1.06
            } else {
                1.0
            };
            let h_force =
                -220.0 * (self.osu_hover_scale - hover_target) - 18.0 * self.osu_hover_vel;
            self.osu_hover_vel += h_force * dt;
            self.osu_hover_scale = (self.osu_hover_scale + self.osu_hover_vel * dt).clamp(0.90, 1.12);
            if (self.osu_hover_scale - hover_target).abs() < 1e-4 && self.osu_hover_vel.abs() < 1e-3
            {
                self.osu_hover_scale = hover_target;
                self.osu_hover_vel = 0.0;
            }

            if self.osu_dragging {
                let pull_x = ((hovered_pt.0 - base_cx) * 0.28).clamp(-24.0, 24.0);
                let pull_y = ((hovered_pt.1 - base_cy) * 0.28).clamp(-24.0, 24.0);
                let dk = (1.0 - (-18.0 * dt).exp()).clamp(0.05, 1.0);
                self.osu_drag_offset[0] =
                    (self.osu_drag_offset[0] + (pull_x - self.osu_drag_offset[0]) * dk)
                        .clamp(-24.0, 24.0);
                self.osu_drag_offset[1] =
                    (self.osu_drag_offset[1] + (pull_y - self.osu_drag_offset[1]) * dk)
                        .clamp(-24.0, 24.0);
                self.osu_drag_vel = [0.0, 0.0];
            } else if self.osu_drag_offset[0].abs() > 0.04
                || self.osu_drag_offset[1].abs() > 0.04
                || self.osu_drag_vel[0].abs() > 0.1
                || self.osu_drag_vel[1].abs() > 0.1
            {
                for ax in 0..2 {
                    let f = -210.0 * self.osu_drag_offset[ax] - 16.0 * self.osu_drag_vel[ax];
                    self.osu_drag_vel[ax] += f * dt;
                    self.osu_drag_offset[ax] =
                        (self.osu_drag_offset[ax] + self.osu_drag_vel[ax] * dt).clamp(-24.0, 24.0);
                }
            } else {
                self.osu_drag_offset = [0.0, 0.0];
                self.osu_drag_vel = [0.0, 0.0];
            }
        }

        let center_uv = [
            ((base_cx + self.osu_drag_offset[0] - stage.x) / stage.w.max(1.0)).clamp(0.25, 0.75),
            ((base_cy + self.osu_drag_offset[1] - stage.y) / stage.h.max(1.0)).clamp(0.25, 0.75),
        ];
        let ambient_mul = if self.last_reduce_motion {
            1.0
        } else {
            1.0 + 0.008 * (self.ambient_phase * 0.92).sin() * self.ambient_blend
        };
        let disc_radius_norm = (0.235
            * (1.0 + self.osu_beat_tuck)
            * self.osu_amp_scale
            * self.osu_hover_scale
            * ambient_mul)
            .clamp(0.14, 0.34);

        let (ripple_scale, ripple_alpha) = if self.osu_ripple_age < 0.52 {
            let u = (self.osu_ripple_age / 0.52).clamp(0.0, 1.0);
            let ease = 1.0 - (1.0 - u).powi(5);
            (1.0 + 0.12 * ease, 0.28 * (1.0 - ease))
        } else {
            (1.0, 0.0)
        };
        let (impact_scale, impact_alpha) = if self.osu_impact_age < 0.46 {
            let u = (self.osu_impact_age / 0.46).clamp(0.0, 1.0);
            let ease = 1.0 - (1.0 - u).powi(5);
            (0.94 + 0.30 * ease, 0.88 * (1.0 - ease))
        } else {
            (0.94, 0.0)
        };

        let mut bars_200 = [0.0f32; 200];
        for (i, dst) in bars_200.iter_mut().enumerate() {
            let amb = self.eval_ambient_ripple((i as f32) / 200.0) * 0.65;
            *dst = self.osu_bars[i].max(amb).clamp(0.0, 1.0);
        }

        let art_key = artwork_key.filter(|k| !k.is_empty());
        let has_artwork = art_key.is_some_and(|k| r.has_artwork(k, false));
        let accent_rgb = art_key
            .and_then(|k| r.get_artwork_palette(k))
            .map(|p| [p[0].r, p[0].g, p[0].b])
            .unwrap_or([1.0, 0.4, 0.67]);
        let kiai_blend =
            (self.inertia_bass * 0.58 + self.inertia_mid * 0.42 + self.inertia_beat_pulse * 0.24 - 0.30)
                .clamp(0.0, 1.0);

        let params = OsuLazerParams {
            time_sec: if self.last_reduce_motion {
                0.0
            } else {
                self.time_sec
            },
            tri_scroll_bg: self.osu_tri_scroll_bg,
            tri_scroll_disc: self.osu_tri_scroll_disc,
            rot_rad: self.osu_rot * 0.35,
            center_uv,
            disc_radius_norm,
            vis_alpha: self.osu_vis_alpha,
            kiai_blend,
            bass: self.inertia_bass,
            beat_pulse: self.inertia_beat_pulse,
            ripple_scale,
            ripple_alpha,
            impact_scale,
            impact_alpha,
            flash_alpha: self.osu_flash_alpha,
            has_artwork,
            accent_rgb,
            bars_200,
        };

        let cx = stage.x + center_uv[0] * stage.w;
        let cy = stage.y + center_uv[1] * stage.h;
        let disc_r = (disc_radius_norm * min_dim).max(16.0);
        let ring_w = (disc_r * 0.072).max(4.0);

        let drew_gpu = r.draw_osu_lazer_stage(stage, 16.0, &params);
        r.push_clip(stage);
        if !drew_gpu {
            r.fill_rounded_rect(stage, 16.0, Color::rgb(10, 11, 18));
            let max_p_dist = min_dim * 0.54;
            for p in &self.particles {
                let d = disc_r * 0.96 + p.dist_norm * max_p_dist;
                let px = cx + d * p.angle.cos();
                let py = cy + d * p.angle.sin();
                let fade = (1.0 - p.dist_norm).max(0.0).powf(0.75) * p.alpha;
                r.fill_circle(px, py, p.size, Color::rgba(255, 240, 248, fade));
            }
            r.fill_circle(cx, cy, disc_r, Color::rgb(235, 88, 158));
            r.stroke_circle(cx, cy, disc_r - ring_w * 0.5, Color::rgb(255, 255, 255), ring_w);
        }

        if has_artwork {
            let inner_r = (disc_r * 0.964).max(8.0);
            let disc_rect = RectF::new(cx - inner_r, cy - inner_r, inner_r * 2.0, inner_r * 2.0);
            let clipped = r.push_rounded_clip(disc_rect, inner_r);
            if let Some(k) = art_key {
                let _ = r.draw_rounded_artwork(k, true, disc_rect, inner_r, 1.0);
            }
            if self.osu_flash_alpha > 0.004 {
                r.fill_circle(
                    cx,
                    cy,
                    inner_r,
                    Color::rgba(255, 255, 255, self.osu_flash_alpha * 0.65),
                );
            }
            if clipped {
                r.pop_layer();
            }
            // Crisp pure-white outer rim overlay seamlessly framing circular cover art
            r.stroke_circle(
                cx,
                cy,
                disc_r - ring_w * 0.5,
                Color::rgb(255, 255, 255),
                ring_w,
            );
        } else {
            let em_sz = (disc_r * 0.46).clamp(24.0, 72.0);
            r.draw_text(
                "AM",
                RectF::new(
                    cx - disc_r * 0.75 + 2.0,
                    cy - em_sz * 0.60 + 2.5,
                    disc_r * 1.5,
                    em_sz * 1.25,
                ),
                em_sz,
                800,
                Color::rgba(116, 18, 66, 0.36),
                TextAlign::Center,
                true,
                false,
            );
            r.draw_text(
                "AM",
                RectF::new(cx - disc_r * 0.75, cy - em_sz * 0.60, disc_r * 1.5, em_sz * 1.25),
                em_sz,
                800,
                Color::rgb(255, 255, 255),
                TextAlign::Center,
                true,
                false,
            );
        }

        // Restrained bottom BPM readout pill
        let bpm_pill = RectF::new(stage.center_x() - 46.0, stage.bottom() - 34.0, 92.0, 22.0);
        let beat_flash = if snap.active_signal {
            (-snap.beat_phase.clamp(0.0, 1.0) * 6.0).exp()
        } else if !self.last_reduce_motion {
            (0.15 + 0.25 * (0.5 + 0.5 * (self.ambient_phase * 0.92).sin())) * self.ambient_blend
        } else {
            0.0
        };
        r.fill_rounded_rect(bpm_pill, 11.0, Color::rgba(14, 15, 24, 0.76));
        r.stroke_rounded_rect(
            bpm_pill,
            11.0,
            Color::rgba(255, 255, 255, 0.14 + 0.36 * beat_flash),
            1.0,
        );
        r.draw_mono_text(
            &format!("{:.0} BPM", snap.estimated_bpm.round()),
            bpm_pill,
            10.8,
            600,
            Theme::TEXT_PRIMARY,
            TextAlign::Center,
            true,
        );

        r.pop_clip();
        r.stroke_rounded_rect(stage, 16.0, Theme::SEPARATOR, 1.0);
    }

    // ========================================================================
    // Style 1: Dedicated Soundfield Studio (全景声场 — 5 Soundfield-Only Instruments)
    // ========================================================================
    #[allow(clippy::too_many_arguments)]
    fn draw_soundfield_lab_style(
        &mut self,
        r: &mut D2DRenderer,
        body: RectF,
        snap: &LiveVisualizerSnapshot,
        hovered_pt: (f32, f32),
        mouse_down: bool,
        reduce_transparency: bool,
    ) {
        let gap = 12.0;
        let left_w = ((body.w - gap) * 0.52).clamp(240.0, (body.w - gap - 240.0).max(240.0));
        let right_x = body.x + left_w + gap;
        let right_w = (body.right() - right_x).max(220.0);

        let hero_rect = RectF::new(body.x, body.y, left_w, body.h);
        let cell_w = ((right_w - gap) * 0.5).max(100.0);
        let cell_h = ((body.h - gap) * 0.5).max(100.0);

        let r_tl = RectF::new(right_x, body.y, cell_w, cell_h);
        let r_tr = RectF::new(right_x + cell_w + gap, body.y, cell_w, cell_h);
        let r_bl = RectF::new(right_x, body.y + cell_h + gap, cell_w, cell_h);
        let r_br = RectF::new(right_x + cell_w + gap, body.y + cell_h + gap, cell_w, cell_h);

        self.draw_sf_hero_semicircle(
            r,
            hero_rect,
            snap,
            hovered_pt,
            mouse_down,
            reduce_transparency,
        );
        self.draw_sf_lissajous_360(r, r_tl, snap);
        self.draw_sf_frequency_rose(r, r_tr, snap);
        self.draw_sf_pan_waterfall(r, r_bl, snap);
        self.draw_sf_band_matrix(r, r_br, snap);
    }

    /// Soundfield Lab Instrument 1 (Left Hero ~52%): `主半圆声场` (640x384 pinpoint upper-semicircle vectorscope)
    #[allow(clippy::too_many_arguments)]
    fn draw_sf_hero_semicircle(
        &mut self,
        r: &mut D2DRenderer,
        panel: RectF,
        snap: &LiveVisualizerSnapshot,
        hovered_pt: (f32, f32),
        mouse_down: bool,
        reduce_transparency: bool,
    ) {
        self.hit_zones.push(VizHitZone {
            rect: panel,
            action: VizHitAction::ToggleSoundstageColorMode,
        });

        r.fill_rounded_rect(panel, 14.0, Color::rgb(8, 9, 14));
        r.stroke_rounded_rect(panel, 14.0, Theme::SEPARATOR, 1.0);

        r.draw_text(
            "主半圆声场",
            RectF::new(panel.x + 14.0, panel.y + 10.0, 120.0, 20.0),
            12.8,
            600,
            Theme::TEXT_PRIMARY,
            TextAlign::Left,
            true,
            false,
        );

        let readout = if snap.active_signal || snap.paused {
            format!(
                "声宽 {:.0}% · 相位 {:+.2}",
                snap.stereo_width_pct, snap.phase_correlation
            )
        } else {
            "声宽 -- · 相位 --".to_string()
        };
        r.draw_mono_text(
            &readout,
            RectF::new(panel.right() - 184.0, panel.y + 10.0, 170.0, 20.0),
            11.0,
            500,
            if snap.active_signal {
                Theme::SIGNAL_CYAN
            } else {
                Theme::TEXT_MUTED
            },
            TextAlign::Right,
            true,
        );

        // Top-left clickable monochrome / 5-band color toggle pill
        let toggle_pill = RectF::new(panel.x + 14.0, panel.y + 34.0, 74.0, 22.0);
        let thov = toggle_pill.contains(hovered_pt.0, hovered_pt.1);
        r.draw_liquid_glass_button(
            toggle_pill,
            11.0,
            if self.soundstage_multicolor {
                GlassBtnVariant::Tinted(Theme::SIGNAL_CYAN)
            } else {
                GlassBtnVariant::Subtle
            },
            thov,
            mouse_down,
            hovered_pt,
            reduce_transparency,
        );
        r.draw_text(
            if self.soundstage_multicolor {
                "五频段"
            } else {
                "单色"
            },
            toggle_pill,
            10.6,
            500,
            if self.soundstage_multicolor || thov {
                Theme::TEXT_PRIMARY
            } else {
                Theme::TEXT_SECONDARY
            },
            TextAlign::Center,
            true,
            false,
        );
        self.hit_zones.push(VizHitZone {
            rect: toggle_pill,
            action: VizHitAction::ToggleSoundstageColorMode,
        });

        // 5-band legend dots beside toggle pill when multicolor is active
        if self.soundstage_multicolor {
            let mut lx = toggle_pill.right() + 10.0;
            let ly = toggle_pill.y + 5.0;
            for b in 0..5 {
                let lbl = SOUNDSTAGE_BAND_LABELS[b];
                let lw = if lbl.chars().count() > 1 { 24.0 } else { 15.0 };
                if lx + lw + 12.0 > panel.right() - 12.0 {
                    break;
                }
                r.fill_circle(lx + 4.0, ly + 6.0, 3.0, SOUNDSTAGE_BAND_COLORS[b]);
                r.draw_text(
                    lbl,
                    RectF::new(lx + 9.0, ly, lw, 12.0),
                    9.4,
                    500,
                    Theme::TEXT_MUTED,
                    TextAlign::Left,
                    true,
                    false,
                );
                lx += lw + 12.0;
            }
        }

        let stage_rect = RectF::new(
            panel.x + 14.0,
            panel.y + 62.0,
            (panel.w - 28.0).max(80.0),
            (panel.h - 94.0).max(80.0),
        );
        let cx = stage_rect.center_x();
        let rad = (stage_rect.w * 0.465).min(stage_rect.h - 40.0).max(40.0);
        let cy_min = stage_rect.y + rad + 22.0;
        let cy_max = (stage_rect.bottom() - 14.0).max(cy_min);
        let cy = (stage_rect.center_y() + rad * 0.46).clamp(cy_min, cy_max);

        let arc_key = (cx.to_bits(), cy.to_bits(), rad.to_bits());
        if self.soundstage_arcs_cache.0 != arc_key.0
            || self.soundstage_arcs_cache.1 != arc_key.1
            || self.soundstage_arcs_cache.2 != arc_key.2
            || self.soundstage_arcs_cache.3[0].is_empty()
        {
            const FRACS: [f32; 3] = [1.0, 0.66, 0.33];
            for (idx, &frac) in FRACS.iter().enumerate() {
                let rr = rad * frac;
                let dst = &mut self.soundstage_arcs_cache.3[idx];
                dst.clear();
                dst.reserve(49);
                for k in 0..=48 {
                    let ang = (k as f32 / 48.0) * PI;
                    dst.push((cx + rr * ang.cos(), cy - rr * ang.sin()));
                }
            }
            self.soundstage_arcs_cache.0 = arc_key.0;
            self.soundstage_arcs_cache.1 = arc_key.1;
            self.soundstage_arcs_cache.2 = arc_key.2;
        }
        for (idx, a, db_lbl, frac) in [
            (0usize, 0.16f32, "0 dB", 1.0f32),
            (1, 0.10, "-6 dB", 0.66),
            (2, 0.07, "-12 dB", 0.33),
        ] {
            r.draw_polyline(
                &self.soundstage_arcs_cache.3[idx],
                Color::rgba(255, 255, 255, a),
                1.0,
                false,
            );
            let rr = rad * frac;
            r.draw_mono_text(
                db_lbl,
                RectF::new(cx + 4.0, cy - rr + 2.0, 42.0, 12.0),
                8.8,
                500,
                Color::rgba(255, 255, 255, 0.30),
                TextAlign::Left,
                true,
            );
        }

        r.draw_line(
            cx - rad,
            cy,
            cx + rad,
            cy,
            Color::rgba(255, 255, 255, 0.14),
            1.0,
        );
        r.draw_line(
            cx,
            cy,
            cx,
            cy - rad,
            Color::rgba(255, 255, 255, 0.14),
            1.0,
        );
        let diag = rad * FRAC_1_SQRT_2;
        r.draw_line(
            cx,
            cy,
            cx - diag,
            cy - diag,
            Color::rgba(50, 173, 230, 0.26),
            1.0,
        );
        r.draw_line(
            cx,
            cy,
            cx + diag,
            cy - diag,
            Color::rgba(250, 45, 72, 0.26),
            1.0,
        );
        r.draw_mono_text(
            "M",
            RectF::new(cx - 10.0, cy - rad - 15.0, 20.0, 13.0),
            10.2,
            600,
            Theme::TEXT_SECONDARY,
            TextAlign::Center,
            true,
        );
        r.draw_mono_text(
            "L",
            RectF::new(cx - diag - 17.0, cy - diag - 12.0, 16.0, 13.0),
            10.2,
            600,
            Theme::SIGNAL_CYAN,
            TextAlign::Center,
            true,
        );
        r.draw_mono_text(
            "R",
            RectF::new(cx + diag + 2.0, cy - diag - 12.0, 16.0, 13.0),
            10.2,
            600,
            Theme::ACCENT_RED,
            TextAlign::Center,
            true,
        );

        if self.soundstage_surface.max_energy > 0.0005 {
            let semi_rect = RectF::new(cx - rad, cy - rad, rad * 2.0, rad + 2.0);
            r.draw_bgra_surface(
                SLOT_SOUNDSTAGE,
                self.soundstage_surface.w as u32,
                self.soundstage_surface.h as u32,
                &self.soundstage_surface.bgra_out,
                semi_rect,
                0.0,
                true,
                1.0,
            );
        } else if !self.last_reduce_motion && self.ambient_blend > 0.01 {
            let breath = 0.5 + 0.5 * (self.ambient_phase * 0.95).sin();
            let glow_r = (rad * (0.14 + 0.08 * breath)).max(12.0);
            r.fill_radial_glow(
                cx,
                cy - 2.0,
                glow_r,
                glow_r * 0.72,
                SOUNDSTAGE_MONO_BLUE.with_alpha((0.10 + 0.08 * breath) * self.ambient_blend),
                SOUNDSTAGE_MONO_BLUE.with_alpha(0.0),
            );
            r.fill_circle(
                cx,
                cy - 2.0,
                2.0 + 0.55 * breath * self.ambient_blend,
                SOUNDSTAGE_MONO_BLUE.with_alpha(0.56 + 0.24 * breath * self.ambient_blend),
            );
        } else {
            r.fill_circle(cx, cy - 2.0, 2.0, SOUNDSTAGE_MONO_BLUE.with_alpha(0.58));
        }

        // Bottom Symmetric L / R Level Balance Bar
        let bar_y = panel.bottom() - 18.0;
        let total_bar = RectF::new(panel.x + 28.0, bar_y, (panel.w - 56.0).max(40.0), 6.0);
        let gap_mid = 6.0;
        let half_bar_w = ((total_bar.w - gap_mid) * 0.5).max(12.0);
        let left_track = RectF::new(total_bar.x, bar_y, half_bar_w, 6.0);
        let right_track = RectF::new(total_bar.x + half_bar_w + gap_mid, bar_y, half_bar_w, 6.0);

        r.fill_rounded_rect(left_track, 3.0, Color::rgba(255, 255, 255, 0.08));
        r.fill_rounded_rect(right_track, 3.0, Color::rgba(255, 255, 255, 0.08));
        r.fill_circle(total_bar.center_x(), bar_y + 3.0, 1.6, Theme::TEXT_MUTED);

        if self.smooth_lvl_l > 0.01 {
            let fw_l = (self.smooth_lvl_l * half_bar_w).clamp(3.0, half_bar_w);
            r.fill_rounded_rect(
                RectF::new(left_track.right() - fw_l, bar_y, fw_l, 6.0),
                3.0,
                Theme::SIGNAL_CYAN,
            );
        }
        if self.smooth_lvl_r > 0.01 {
            let fw_r = (self.smooth_lvl_r * half_bar_w).clamp(3.0, half_bar_w);
            r.fill_rounded_rect(
                RectF::new(right_track.x, bar_y, fw_r, 6.0),
                3.0,
                Theme::ACCENT_RED,
            );
        }
        r.draw_mono_text(
            "L",
            RectF::new(panel.x + 8.0, bar_y - 4.0, 18.0, 14.0),
            9.6,
            600,
            Theme::SIGNAL_CYAN,
            TextAlign::Left,
            true,
        );
        r.draw_mono_text(
            "R",
            RectF::new(panel.right() - 26.0, bar_y - 4.0, 18.0, 14.0),
            9.6,
            600,
            Theme::ACCENT_RED,
            TextAlign::Right,
            true,
        );
    }

    /// Soundfield Lab Instrument 2 (Right Top-Left): `360° 李萨如` (Full-Circle Unfolded X-Y Scope)
    fn draw_sf_lissajous_360(
        &mut self,
        r: &mut D2DRenderer,
        panel: RectF,
        snap: &LiveVisualizerSnapshot,
    ) {
        r.fill_rounded_rect(panel, 12.0, Color::rgb(8, 9, 14));
        r.stroke_rounded_rect(panel, 12.0, Theme::SEPARATOR, 1.0);

        r.draw_text(
            "360° 李萨如",
            RectF::new(panel.x + 12.0, panel.y + 7.0, panel.w - 72.0, 18.0),
            11.4,
            600,
            Theme::TEXT_SECONDARY,
            TextAlign::Left,
            true,
            false,
        );
        r.draw_mono_text(
            if snap.active_signal { "M / S" } else { "IDLE" },
            RectF::new(panel.right() - 56.0, panel.y + 7.0, 44.0, 18.0),
            9.6,
            500,
            Theme::TEXT_MUTED,
            TextAlign::Right,
            true,
        );

        let inner = RectF::new(
            panel.x + 10.0,
            panel.y + 28.0,
            (panel.w - 20.0).max(40.0),
            (panel.h - 38.0).max(40.0),
        );
        let cx = inner.center_x();
        let cy = inner.center_y();
        let rad = (inner.w.min(inner.h) * 0.5 - 12.0).max(24.0);

        // Full 360-degree circular graticule (+M, -M, -S, +S, L, R)
        r.stroke_circle(cx, cy, rad, Color::rgba(255, 255, 255, 0.14), 1.0);
        r.stroke_circle(cx, cy, rad * 0.66, Color::rgba(255, 255, 255, 0.08), 1.0);
        r.stroke_circle(cx, cy, rad * 0.33, Color::rgba(255, 255, 255, 0.05), 1.0);

        r.draw_line(cx - rad, cy, cx + rad, cy, Color::rgba(255, 255, 255, 0.11), 1.0);
        r.draw_line(cx, cy - rad, cx, cy + rad, Color::rgba(255, 255, 255, 0.11), 1.0);
        let diag = rad * FRAC_1_SQRT_2;
        r.draw_line(
            cx - diag,
            cy - diag,
            cx + diag,
            cy + diag,
            Color::rgba(50, 173, 230, 0.18),
            1.0,
        );
        r.draw_line(
            cx + diag,
            cy - diag,
            cx - diag,
            cy + diag,
            Color::rgba(250, 45, 72, 0.18),
            1.0,
        );

        r.draw_mono_text(
            "+M",
            RectF::new(cx - 12.0, cy - rad - 12.0, 24.0, 11.0),
            8.8,
            600,
            Theme::TEXT_MUTED,
            TextAlign::Center,
            true,
        );
        r.draw_mono_text(
            "-M",
            RectF::new(cx - 12.0, cy + rad + 1.0, 24.0, 11.0),
            8.8,
            600,
            Color::rgba(240, 96, 108, 0.65),
            TextAlign::Center,
            true,
        );
        r.draw_mono_text(
            "-S",
            RectF::new(cx - rad - 18.0, cy - 5.5, 16.0, 11.0),
            8.6,
            500,
            Theme::TEXT_MUTED,
            TextAlign::Right,
            true,
        );
        r.draw_mono_text(
            "+S",
            RectF::new(cx + rad + 2.0, cy - 5.5, 16.0, 11.0),
            8.6,
            500,
            Theme::TEXT_MUTED,
            TextAlign::Left,
            true,
        );
        r.draw_mono_text(
            "L",
            RectF::new(cx - diag - 13.0, cy - diag - 10.0, 12.0, 11.0),
            8.8,
            600,
            Theme::SIGNAL_CYAN,
            TextAlign::Center,
            true,
        );
        r.draw_mono_text(
            "R",
            RectF::new(cx + diag + 1.0, cy - diag - 10.0, 12.0, 11.0),
            8.8,
            600,
            Theme::ACCENT_RED,
            TextAlign::Center,
            true,
        );

        if self.soundfield_lab.lissajous.max_energy > 0.0005 {
            let sq = RectF::new(cx - rad, cy - rad, rad * 2.0, rad * 2.0);
            r.draw_bgra_surface(
                SLOT_SF_LISSAJOUS,
                self.soundfield_lab.lissajous.w as u32,
                self.soundfield_lab.lissajous.h as u32,
                &self.soundfield_lab.lissajous.bgra_out,
                sq,
                0.0,
                true,
                1.0,
            );
        } else {
            let breath = if !self.last_reduce_motion && self.ambient_blend > 0.01 {
                0.5 + 0.5 * (self.ambient_phase * 0.95).sin()
            } else {
                0.0
            };
            r.fill_circle(
                cx,
                cy,
                1.8 + 0.45 * breath * self.ambient_blend,
                SOUNDSTAGE_MONO_BLUE.with_alpha(0.50 + 0.25 * breath * self.ambient_blend),
            );
        }
    }

    /// Soundfield Lab Instrument 3 (Right Top-Right): `频段玫瑰图` (32-Band Polar Stereo Frequency Rose)
    fn draw_sf_frequency_rose(
        &mut self,
        r: &mut D2DRenderer,
        panel: RectF,
        snap: &LiveVisualizerSnapshot,
    ) {
        r.fill_rounded_rect(panel, 12.0, Color::rgb(8, 9, 14));
        r.stroke_rounded_rect(panel, 12.0, Theme::SEPARATOR, 1.0);

        r.draw_text(
            "频段玫瑰图",
            RectF::new(panel.x + 12.0, panel.y + 7.0, panel.w - 80.0, 18.0),
            11.4,
            600,
            Theme::TEXT_SECONDARY,
            TextAlign::Left,
            true,
            false,
        );
        let cent_str = if snap.active_signal {
            let p = self.soundfield_lab.rose_centroid_pan;
            if p.abs() < 0.04 {
                "C".to_string()
            } else if p < 0.0 {
                format!("L{:.0}", (-p * 100.0).round())
            } else {
                format!("R{:.0}", (p * 100.0).round())
            }
        } else {
            "--".to_string()
        };
        r.draw_mono_text(
            &cent_str,
            RectF::new(panel.right() - 56.0, panel.y + 7.0, 44.0, 18.0),
            9.8,
            600,
            if snap.active_signal {
                Theme::SIGNAL_CYAN
            } else {
                Theme::TEXT_MUTED
            },
            TextAlign::Right,
            true,
        );

        let inner = RectF::new(
            panel.x + 10.0,
            panel.y + 28.0,
            (panel.w - 20.0).max(40.0),
            (panel.h - 38.0).max(40.0),
        );
        let cx = inner.center_x();
        let rad = (inner.w * 0.455).min(inner.h - 26.0).max(28.0);
        let cy_min = inner.y + rad + 16.0;
        let cy_max = (inner.bottom() - 8.0).max(cy_min);
        let cy = (inner.center_y() + rad * 0.44).clamp(cy_min, cy_max);

        // Polar compass reference arcs (upper semicircle 0..PI) + radial azimuth spokes
        for (frac, a) in [(1.0f32, 0.14f32), (0.66, 0.09), (0.33, 0.06)] {
            let rr = rad * frac;
            self.scratch_pts_a.clear();
            for s in 0..=36 {
                let ang = (s as f32 / 36.0) * PI;
                self.scratch_pts_a.push((cx + rr * ang.cos(), cy - rr * ang.sin()));
            }
            r.draw_polyline(&self.scratch_pts_a, Color::rgba(255, 255, 255, a), 1.0, false);
        }
        r.draw_line(cx - rad, cy, cx + rad, cy, Color::rgba(255, 255, 255, 0.12), 1.0);
        for &deg in &[-60.0f32, -30.0, 0.0, 30.0, 60.0] {
            let ang = -PI * 0.5 + deg.to_radians();
            let (sa, ca) = ang.sin_cos();
            r.draw_line(
                cx,
                cy,
                cx + rad * ca,
                cy + rad * sa,
                Color::rgba(255, 255, 255, if deg == 0.0 { 0.12 } else { 0.06 }),
                1.0,
            );
        }

        r.draw_mono_text(
            "M",
            RectF::new(cx - 10.0, cy - rad - 13.0, 20.0, 11.0),
            9.0,
            600,
            Theme::TEXT_MUTED,
            TextAlign::Center,
            true,
        );
        let l_ang = -PI * 0.5 - 78.0_f32.to_radians();
        let r_ang = -PI * 0.5 + 78.0_f32.to_radians();
        r.draw_mono_text(
            "L",
            RectF::new(cx + (rad + 8.0) * l_ang.cos() - 7.0, cy + (rad + 8.0) * l_ang.sin() - 6.0, 14.0, 11.0),
            9.0,
            600,
            Theme::SIGNAL_CYAN,
            TextAlign::Center,
            true,
        );
        r.draw_mono_text(
            "R",
            RectF::new(cx + (rad + 8.0) * r_ang.cos() - 7.0, cy + (rad + 8.0) * r_ang.sin() - 6.0, 14.0, 11.0),
            9.0,
            600,
            Theme::ACCENT_RED,
            TextAlign::Center,
            true,
        );

        // 32 log-spaced frequency petals plotted by stereo pan (-78°..+78° around top M)
        let max_azim = 78.0_f32.to_radians();
        for k in 0..32usize {
            let band = match k {
                0..=5 => 0,
                6..=11 => 1,
                12..=18 => 2,
                19..=25 => 3,
                _ => 4,
            };
            let amb = self.eval_ambient_ripple((k as f32) / 31.0) * 1.4;
            let mag = self.soundfield_lab.rose_mag[k].max(amb).clamp(0.0, 1.0);
            if mag < 0.015 {
                continue;
            }
            let pan = if self.soundfield_lab.rose_mag[k] > 0.015 {
                self.soundfield_lab.rose_pan[k]
            } else {
                // Gentle symmetrical fan spread during silent ambient breathing
                (((k as f32) / 31.0) * 2.0 - 1.0) * 0.55
            };
            let theta = -PI * 0.5 + pan.clamp(-1.0, 1.0) * max_azim;
            let shaped_mag = (mag * 1.18).clamp(0.0, 1.0).powf(0.75);
            let len = rad * (0.16 + 0.80 * shaped_mag);
            let half_w = (4.8 - (band as f32) * 0.55).to_radians();
            let col = SOUNDSTAGE_BAND_COLORS[band];

            let (st, ct) = theta.sin_cos();
            let (sl, cl) = (theta - half_w).sin_cos();
            let (sr, cr) = (theta + half_w).sin_cos();
            let mid_r = len * 0.68;
            let petal = [
                (cx, cy),
                (cx + mid_r * cl, cy + mid_r * sl),
                (cx + len * ct, cy + len * st),
                (cx + mid_r * cr, cy + mid_r * sr),
            ];
            r.fill_polygon(&petal, col.with_alpha((0.18 + 0.34 * mag).clamp(0.12, 0.55)));
            r.draw_line(
                cx,
                cy,
                cx + len * ct,
                cy + len * st,
                col.with_alpha((0.36 + 0.52 * mag).clamp(0.25, 0.88)),
                1.2,
            );
            r.fill_circle(
                cx + len * ct,
                cy + len * st,
                1.5 + 1.2 * mag,
                col.lerp(Color::rgb(255, 255, 255), 0.32).with_alpha(0.86),
            );
        }

        // Subtle energy-weighted stereo centroid needle
        let cent_ang = -PI * 0.5 + self.soundfield_lab.rose_centroid_pan.clamp(-1.0, 1.0) * max_azim;
        let (csa, cca) = cent_ang.sin_cos();
        r.draw_line(
            cx,
            cy,
            cx + rad * 0.96 * cca,
            cy + rad * 0.96 * csa,
            Color::rgba(255, 255, 255, if snap.active_signal { 0.78 } else { 0.28 }),
            1.6,
        );
        r.fill_circle(cx, cy, 3.0, Color::rgba(255, 255, 255, 0.82));
    }

    /// Soundfield Lab Instrument 4 (Right Bottom-Left): `声像瀑布` (160x112 Scrolling Azimuth Pan Waterfall)
    fn draw_sf_pan_waterfall(
        &mut self,
        r: &mut D2DRenderer,
        panel: RectF,
        snap: &LiveVisualizerSnapshot,
    ) {
        r.fill_rounded_rect(panel, 12.0, Color::rgb(8, 9, 14));
        r.stroke_rounded_rect(panel, 12.0, Theme::SEPARATOR, 1.0);

        r.draw_text(
            "声像瀑布",
            RectF::new(panel.x + 12.0, panel.y + 7.0, panel.w - 86.0, 18.0),
            11.4,
            600,
            Theme::TEXT_SECONDARY,
            TextAlign::Left,
            true,
            false,
        );
        r.draw_mono_text(
            if snap.active_signal { "LIVE ▼" } else { "L · C · R" },
            RectF::new(panel.right() - 68.0, panel.y + 7.0, 56.0, 18.0),
            9.4,
            500,
            Theme::TEXT_MUTED,
            TextAlign::Right,
            true,
        );

        let plot = RectF::new(
            panel.x + 12.0,
            panel.y + 28.0,
            (panel.w - 24.0).max(40.0),
            (panel.h - 50.0).max(36.0),
        );
        r.fill_rounded_rect(plot, 8.0, Color::rgb(5, 6, 10));

        if self.soundfield_lab.pan_wf.has_content {
            r.draw_bgra_surface(
                SLOT_SF_PAN_WATERFALL,
                self.soundfield_lab.pan_wf.w as u32,
                self.soundfield_lab.pan_wf.h as u32,
                &self.soundfield_lab.pan_wf.bgra_out,
                plot,
                8.0,
                true,
                1.0,
            );
        }

        // Subtle vertical L / C / R guide lines & horizontal time ticks
        let lx = plot.x + plot.w * 0.20;
        let cx = plot.center_x();
        let rx = plot.x + plot.w * 0.80;
        r.draw_line(lx, plot.y, lx, plot.bottom(), Color::rgba(50, 173, 230, 0.22), 1.0);
        r.draw_line(cx, plot.y, cx, plot.bottom(), Color::rgba(255, 255, 255, 0.16), 1.0);
        r.draw_line(rx, plot.y, rx, plot.bottom(), Color::rgba(250, 45, 72, 0.22), 1.0);
        for k in 1..=3 {
            let gy = plot.y + plot.h * (k as f32 * 0.25);
            r.draw_line(plot.x, gy, plot.right(), gy, Color::rgba(255, 255, 255, 0.05), 1.0);
        }
        r.stroke_rounded_rect(plot, 8.0, Color::rgba(255, 255, 255, 0.08), 1.0);

        let lbl_y = plot.bottom() + 4.0;
        r.draw_mono_text(
            "L",
            RectF::new(lx - 10.0, lbl_y, 20.0, 12.0),
            9.2,
            600,
            Theme::SIGNAL_CYAN,
            TextAlign::Center,
            true,
        );
        r.draw_mono_text(
            "C",
            RectF::new(cx - 10.0, lbl_y, 20.0, 12.0),
            9.2,
            600,
            Theme::TEXT_SECONDARY,
            TextAlign::Center,
            true,
        );
        r.draw_mono_text(
            "R",
            RectF::new(rx - 10.0, lbl_y, 20.0, 12.0),
            9.2,
            600,
            Theme::ACCENT_RED,
            TextAlign::Center,
            true,
        );
    }

    /// Soundfield Lab Instrument 5 (Right Bottom-Right): `分频相位与声宽` (5-Band Phase Correlation & Width Matrix)
    fn draw_sf_band_matrix(
        &mut self,
        r: &mut D2DRenderer,
        panel: RectF,
        snap: &LiveVisualizerSnapshot,
    ) {
        const BAND_NAMES: [&str; 5] = ["低频", "中低", "中频", "中高", "高频"];

        r.fill_rounded_rect(panel, 12.0, Color::rgb(8, 9, 14));
        r.stroke_rounded_rect(panel, 12.0, Theme::SEPARATOR, 1.0);

        r.draw_text(
            "分频相位与声宽",
            RectF::new(panel.x + 12.0, panel.y + 7.0, panel.w - 24.0, 18.0),
            11.4,
            600,
            Theme::TEXT_SECONDARY,
            TextAlign::Left,
            true,
            false,
        );

        let inner = RectF::new(
            panel.x + 12.0,
            panel.y + 30.0,
            (panel.w - 24.0).max(80.0),
            (panel.h - 40.0).max(80.0),
        );

        // Column header hints: Phase Correlation (-1..+1) | Width (%)
        let lbl_w = 44.0;
        let num_corr_w = 38.0;
        let num_wid_w = 34.0;
        let col_gap = 8.0;
        let bars_avail = (inner.w - lbl_w - num_corr_w - num_wid_w - col_gap * 3.0).max(40.0);
        let corr_bar_w = (bars_avail * 0.56).max(22.0);
        let wid_bar_w = (bars_avail - corr_bar_w).max(18.0);

        let corr_x = inner.x + lbl_w + col_gap;
        let corr_num_x = corr_x + corr_bar_w + 4.0;
        let wid_x = corr_num_x + num_corr_w + col_gap;
        let wid_num_x = wid_x + wid_bar_w + 4.0;

        let corr_hdr = if corr_bar_w < 54.0 {
            "相位"
        } else {
            "-1 0 +1"
        };
        r.draw_mono_text(
            corr_hdr,
            RectF::new(corr_x - 8.0, inner.y, corr_bar_w + 16.0, 12.0),
            8.4,
            500,
            Theme::TEXT_MUTED,
            TextAlign::Center,
            true,
        );
        r.draw_mono_text(
            "声宽",
            RectF::new(wid_x, inner.y, wid_bar_w + num_wid_w, 12.0),
            8.4,
            500,
            Theme::TEXT_MUTED,
            TextAlign::Left,
            true,
        );

        let rows_top = inner.y + 15.0;
        let rows_h = (inner.bottom() - rows_top).max(60.0);
        let row_pitch = rows_h / 5.0;

        for b in 0..5usize {
            let ry = rows_top + (b as f32) * row_pitch;
            let mid_y = ry + row_pitch * 0.5;
            let band_col = SOUNDSTAGE_BAND_COLORS[b];
            let corr = self.soundfield_lab.band_corr[b].clamp(-1.0, 1.0);
            let width = self.soundfield_lab.band_width[b].clamp(0.0, 100.0);
            let active_band =
                (snap.active_signal || snap.paused) && self.soundfield_lab.band_energy[b] > 0.01;

            // Band color dot + label
            r.fill_circle(inner.x + 4.0, mid_y, 3.2, band_col);
            r.draw_text(
                BAND_NAMES[b],
                RectF::new(inner.x + 11.0, mid_y - 7.0, lbl_w - 11.0, 14.0),
                10.2,
                500,
                Theme::TEXT_SECONDARY,
                TextAlign::Left,
                true,
                false,
            );

            // Bipolar phase correlation bar (-1..0..+1)
            let c_track = RectF::new(corr_x, mid_y - 3.5, corr_bar_w, 7.0);
            r.fill_rounded_rect(c_track, 3.5, Color::rgba(255, 255, 255, 0.07));
            let c_mid = c_track.center_x();
            r.fill_rect(
                RectF::new(c_mid - 0.5, c_track.y - 1.5, 1.0, c_track.h + 3.0),
                Color::rgba(255, 255, 255, 0.28),
            );
            if active_band && corr.abs() > 0.01 {
                let half = c_track.w * 0.5;
                if corr >= 0.0 {
                    let fw = (corr * half).clamp(2.0, half);
                    let col = Theme::SIGNAL_CYAN.lerp(Theme::SIGNAL_GREEN, corr);
                    r.fill_rounded_rect(RectF::new(c_mid, c_track.y, fw, c_track.h), 3.0, col);
                } else {
                    let fw = (-corr * half).clamp(2.0, half);
                    let col = Color::rgb(236, 86, 98);
                    r.fill_rounded_rect(
                        RectF::new(c_mid - fw, c_track.y, fw, c_track.h),
                        3.0,
                        col,
                    );
                }
            }
            let corr_txt = if active_band {
                format!("{corr:+.2}")
            } else {
                "--".to_string()
            };
            r.draw_mono_text(
                &corr_txt,
                RectF::new(corr_num_x, mid_y - 6.5, num_corr_w, 13.0),
                9.2,
                500,
                if active_band && corr < -0.05 {
                    Color::rgb(244, 108, 118)
                } else if active_band {
                    Theme::TEXT_PRIMARY
                } else {
                    Theme::TEXT_MUTED
                },
                TextAlign::Right,
                true,
            );

            // Stereo width bar (0..100%)
            let w_track = RectF::new(wid_x, mid_y - 3.5, wid_bar_w, 7.0);
            r.fill_rounded_rect(w_track, 3.5, Color::rgba(255, 255, 255, 0.07));
            if active_band && width > 1.0 {
                let fw = ((width / 100.0) * w_track.w).clamp(2.0, w_track.w);
                r.fill_rounded_rect(
                    RectF::new(w_track.x, w_track.y, fw, w_track.h),
                    3.0,
                    band_col.with_alpha(0.86),
                );
            }
            let wid_txt = if active_band {
                format!("{width:.0}%")
            } else {
                "--".to_string()
            };
            r.draw_mono_text(
                &wid_txt,
                RectF::new(wid_num_x, mid_y - 6.5, num_wid_w, 13.0),
                9.2,
                500,
                if active_band {
                    Theme::TEXT_SECONDARY
                } else {
                    Theme::TEXT_MUTED
                },
                TextAlign::Right,
                true,
            );
        }
    }

    // ========================================================================
    // Style 3: Native D3D11 HLSL AudioLink GPU Bus (声链脉冲 — 128x16 RGBA32F Bus + 3 Demos)
    // ========================================================================
    #[allow(clippy::too_many_arguments)]
    fn draw_audiolink_style(
        &mut self,
        r: &mut D2DRenderer,
        body: RectF,
        artwork_key: Option<&str>,
        hovered_pt: (f32, f32),
        mouse_down: bool,
        reduce_transparency: bool,
    ) {
        self.hit_zones.push(VizHitZone {
            rect: body,
            action: VizHitAction::CycleAudioLinkDemo,
        });

        let accent = artwork_key
            .filter(|k| !k.is_empty())
            .and_then(|k| r.get_artwork_palette(k))
            .map(|p| p[0])
            .unwrap_or(Color::rgb(255, 62, 118));
        self.audiolink_last_accent = accent;

        r.fill_rounded_rect(body, 16.0, Color::rgb(6, 8, 14));
        let stage = body.inset(1.5, 1.5);
        let drew_gpu = r.draw_audiolink_demo(
            stage,
            14.0,
            self.audiolink_demo,
            &self.audiolink_bus,
            if self.last_reduce_motion {
                0.0
            } else {
                self.audiolink_time
            },
        );
        if !drew_gpu {
            r.fill_linear_gradient_rect(
                stage,
                14.0,
                stage.x,
                stage.y,
                stage.right(),
                stage.bottom(),
                Color::rgb(12, 14, 24),
                accent.lerp(Color::rgb(6, 8, 14), 0.78),
            );
        }
        r.stroke_rounded_rect(body, 16.0, Color::rgba(255, 255, 255, 0.12), 1.0);

        r.draw_mono_text(
            "AudioLink · 128×16 GPU Bus",
            RectF::new(body.x + 16.0, body.y + 13.0, 240.0, 18.0),
            10.8,
            600,
            Color::rgba(195, 220, 255, 0.68),
            TextAlign::Left,
            true,
        );

        let pill = RectF::new(body.right() - 122.0, body.y + 10.0, 108.0, 28.0);
        let hov = pill.contains(hovered_pt.0, hovered_pt.1);
        r.draw_liquid_glass_button(
            pill,
            14.0,
            GlassBtnVariant::Subtle,
            hov,
            mouse_down,
            hovered_pt,
            reduce_transparency,
        );
        r.draw_text(
            self.audiolink_demo.label(),
            pill,
            11.6,
            500,
            Theme::TEXT_PRIMARY,
            TextAlign::Center,
            true,
            false,
        );
        self.hit_zones.push(VizHitZone {
            rect: pill,
            action: VizHitAction::CycleAudioLinkDemo,
        });
    }

    // ========================================================================
    // Style 2A (Default): 3D Luminescent Cuboid Matrix Core (点击切换控制棒)
    // ========================================================================
    fn draw_reactor_matrix_core_style(
        &mut self,
        r: &mut D2DRenderer,
        body: RectF,
        _snap: &LiveVisualizerSnapshot,
        track: &VizTrackMeta,
        artwork_key: Option<&str>,
    ) {
        self.hit_zones.push(VizHitZone {
            rect: body,
            action: VizHitAction::ToggleReactorSubStyle,
        });

        r.fill_linear_gradient_rect(
            body,
            16.0,
            body.x,
            body.y,
            body.x,
            body.bottom(),
            Color::rgb(35, 39, 61),
            Color::rgb(13, 11, 23),
        );
        r.stroke_rounded_rect(body, 16.0, Theme::SEPARATOR, 1.0);
        r.push_clip(body);

        let cx = body.center_x() - body.w * 0.02;
        let cy = body.y + body.h * 0.63;
        let span_w = (body.w * 0.90).clamp(340.0, 1280.0);
        let base_tile_w = (span_w / 34.2).clamp(8.6, 31.0);
        let base_tile_h = base_tile_w * 0.47;

        let mean_z = self.matrix_pillars.iter().map(|p| p.z).sum::<f32>()
            / (self.matrix_pillars.len().max(1) as f32);
        let ambient_core_pulse = if !self.last_reduce_motion {
            0.09 * (0.5 + 0.5 * (self.ambient_phase * 0.82).sin()) * self.ambient_blend
        } else {
            0.0
        };
        let core_glow_energy =
            ((mean_z / 11.5) + self.inertia_bass * 0.52 + ambient_core_pulse).clamp(0.16, 1.0);

        r.fill_radial_glow(
            cx,
            cy - base_tile_h * 1.6,
            span_w * 0.46,
            span_w * 0.23,
            Color::rgba(154, 56, 244, 0.30 * core_glow_energy),
            Color::rgba(18, 12, 30, 0.0),
        );

        let mut drawn_cuboids = 0usize;
        for p in &self.matrix_pillars {
            if (p.gx & 1) != 0 || (p.gy & 1) != 0 {
                continue;
            }
            let d = p.dist_norm;
            if d > 1.12 && p.z < 0.8 {
                continue;
            }
            let fx = p.gx as f32;
            let fy = p.gy as f32;
            let depth_row = (fx + fy) / 36.0;
            let persp = 1.0 + depth_row * 0.17;

            let step_x = base_tile_w * 0.50 * persp;
            let step_y = base_tile_h * 0.50 * (0.94 + depth_row * 0.11);
            let iso_x = cx + (fx - fy) * step_x;
            let iso_y_base = cy + (fx + fy) * step_y;

            if iso_x < body.x - 48.0
                || iso_x > body.right() + 48.0
                || iso_y_base > body.bottom() + 48.0
                || iso_y_base < body.y - 28.0
            {
                continue;
            }

            let rest_dome = (-2.9 * d * d).exp() * (2.6 + p.seed * 2.4);
            let ambient_lift = if !self.last_reduce_motion {
                let dome = (-1.95 * d * d).exp();
                let wave =
                    (d * 5.2 - self.ambient_phase * 1.15 + p.angle + p.seed * 3.1).sin() * 0.5
                        + 0.5;
                let tail = self.inertia_bass * 11.0 * dome * (0.65 + 0.35 * wave);
                let breath = self.ambient_blend * dome * (1.2 + 2.9 * wave);
                tail + breath
            } else {
                0.0
            };
            let h = (p.z * persp + rest_dome + ambient_lift).clamp(0.5, 92.0);
            let h_norm = (h / 54.0).clamp(0.0, 1.0);
            let core_prox = (1.0 - (d / 0.88).clamp(0.0, 1.0)).powf(1.55);

            let heat =
                (h_norm * 0.66 + core_prox * (0.26 + core_glow_energy * 0.30)).clamp(0.0, 1.0);
            let top_col = matrix_core_heat_color(heat);
            let left_col = Color {
                r: (top_col.r * 0.88 + 0.04 * heat).min(1.0),
                g: (top_col.g * 0.84 + 0.02 * heat).min(1.0),
                b: (top_col.b * 0.90).min(1.0),
                a: 1.0,
            };
            let right_col = Color {
                r: top_col.r * 0.56,
                g: top_col.g * 0.50,
                b: (top_col.b * 0.66 + 0.03).min(1.0),
                a: 1.0,
            };
            let bevel_col = if heat > 0.10 {
                top_col
                    .lerp(Color::rgb(255, 245, 252), 0.36)
                    .with_alpha((0.20 + heat * 0.54).min(0.84))
            } else {
                Color::rgba(92, 64, 148, 0.18)
            };

            let half_tw = step_x * 1.76;
            let half_th = step_y * 1.76;
            r.draw_iso_matrix_cuboid(
                iso_x,
                iso_y_base,
                h,
                half_tw,
                half_th,
                left_col,
                right_col,
                top_col,
                bevel_col,
            );
            drawn_cuboids += 1;
        }
        self.last_matrix_drawn_count = drawn_cuboids;

        r.fill_radial_glow(
            cx,
            cy - 18.0 - mean_z * 0.7,
            span_w * 0.22,
            span_w * 0.12,
            Color::rgba(255, 195, 148, 0.16 * core_glow_energy),
            Color::rgba(218, 78, 240, 0.0),
        );

        let card_w = 296.0f32.min(body.w - 32.0);
        let card_h = 82.0f32;
        if card_w >= 200.0 {
            let card = RectF::new(body.right() - card_w - 20.0, body.y + 18.0, card_w, card_h);
            r.fill_rounded_rect(card, 14.0, Color::rgba(28, 31, 46, 0.82));
            r.stroke_rounded_rect(card, 14.0, Color::rgba(255, 255, 255, 0.09), 1.0);

            let art_r = RectF::new(card.x + 12.0, card.y + 11.0, 60.0, 60.0);
            let drew = artwork_key
                .filter(|k| !k.is_empty())
                .map(|k| r.draw_rounded_artwork(k, false, art_r, 10.0, 1.0))
                .unwrap_or(false);
            if !drew {
                r.fill_rounded_rect(art_r, 10.0, Color::rgba(255, 255, 255, 0.08));
                r.draw_icon(SfIcon::MusicNote, art_r.inset(16.0, 16.0), Theme::TEXT_MUTED);
            }

            let tx = art_r.right() + 14.0;
            let tw = (card.right() - tx - 14.0).max(60.0);
            let title = if track.title.is_empty() {
                "AM Light"
            } else {
                &track.title
            };
            let artist = if track.artist.is_empty() {
                "正在监听系统音频流"
            } else {
                &track.artist
            };
            r.draw_text(
                title,
                RectF::new(tx, card.y + 14.0, tw, 20.0),
                14.2,
                700,
                Theme::TEXT_PRIMARY,
                TextAlign::Left,
                true,
                false,
            );
            r.draw_text(
                artist,
                RectF::new(tx, card.y + 34.0, tw, 16.0),
                11.8,
                400,
                Color::rgba(200, 204, 220, 0.62),
                TextAlign::Left,
                true,
                false,
            );

            let dur = track.duration_sec.max(0.0);
            let pos = track.position_sec.clamp(0.0, dur.max(0.0));
            let ts_str = format!("{} / {}", fmt_viz_mmss(pos), fmt_viz_mmss(dur));
            r.draw_mono_text(
                &ts_str,
                RectF::new(card.right() - 78.0, card.bottom() - 23.0, 66.0, 14.0),
                10.0,
                500,
                Color::rgba(200, 204, 220, 0.68),
                TextAlign::Right,
                true,
            );

            let bar_w = (tw - 74.0).max(36.0);
            let bar = RectF::new(tx, card.bottom() - 17.5, bar_w, 3.2);
            r.fill_rounded_rect(bar, 1.6, Color::rgba(255, 255, 255, 0.10));
            let frac = if dur > 0.5 {
                (pos / dur).clamp(0.0, 1.0) as f32
            } else {
                0.0
            };
            if frac > 0.005 {
                r.fill_rounded_rect(
                    RectF::new(bar.x, bar.y, (bar.w * frac).max(3.2), bar.h),
                    1.6,
                    Color::rgb(156, 198, 232),
                );
            }
        }

        r.draw_text(
            "立体发光堆芯 · 点击画面切换控制棒视图",
            RectF::new(body.x + 16.0, body.bottom() - 26.0, 260.0, 18.0),
            11.0,
            500,
            Color::rgba(210, 198, 240, 0.44),
            TextAlign::Left,
            true,
            false,
        );

        r.pop_clip();
    }

    // ========================================================================
    // Style 2B: Chernobyl RBMK-1000 Biological Shield Control Rods
    // ========================================================================
    fn draw_chernobyl_rods_style(
        &mut self,
        r: &mut D2DRenderer,
        body: RectF,
        snap: &LiveVisualizerSnapshot,
    ) {
        self.hit_zones.push(VizHitZone {
            rect: body,
            action: VizHitAction::ToggleReactorSubStyle,
        });

        r.fill_rounded_rect(body, 16.0, Color::rgb(7, 10, 16));
        r.stroke_rounded_rect(body, 16.0, Theme::SEPARATOR, 1.0);
        r.push_clip(body);

        let cx = body.center_x();
        let cy = body.center_y() + body.h * 0.04;

        let total_lift: f32 =
            self.rods.iter().map(|rd| rd.z).sum::<f32>() / (self.rods.len().max(1) as f32);
        let idle_cherenkov = if !self.last_reduce_motion {
            0.05 + 0.065 * (0.5 + 0.5 * (self.ambient_phase * 0.88).sin()) * self.ambient_blend
        } else {
            0.05
        };
        let cherenkov_intensity = if total_lift > 0.05 || self.inertia_bass > 0.01 {
            (total_lift / 22.0 + self.inertia_bass * 0.35).clamp(idle_cherenkov, 1.0)
        } else {
            idle_cherenkov
        };
        let core_rx = (body.w.min(body.h * 1.65) * 0.42).clamp(150.0, 380.0);
        let core_ry = core_rx * 0.53;

        r.fill_radial_glow(
            cx,
            cy,
            core_rx * 1.18,
            core_ry * 1.25,
            Color::rgba(0, 174, 255, 0.24 * cherenkov_intensity),
            Color::rgba(0, 60, 140, 0.0),
        );

        let ring_key = (cx.to_bits(), cy.to_bits(), core_rx.to_bits(), core_ry.to_bits());
        if self.elena_ring_cache.0 != ring_key.0
            || self.elena_ring_cache.1 != ring_key.1
            || self.elena_ring_cache.2 != ring_key.2
            || self.elena_ring_cache.3 != ring_key.3
            || self.elena_ring_cache.4.is_empty()
        {
            self.elena_ring_cache.4.clear();
            self.elena_ring_cache.4.reserve(49);
            for i in 0..=48 {
                let a = (i as f32 / 48.0) * TAU;
                self.elena_ring_cache
                    .4
                    .push((cx + core_rx * 1.06 * a.cos(), cy + core_ry * 1.06 * a.sin()));
            }
            self.elena_ring_cache.0 = ring_key.0;
            self.elena_ring_cache.1 = ring_key.1;
            self.elena_ring_cache.2 = ring_key.2;
            self.elena_ring_cache.3 = ring_key.3;
        }
        r.draw_polyline(
            &self.elena_ring_cache.4,
            Color::rgba(80, 110, 145, 0.35),
            2.0,
            true,
        );

        let tile_w = (core_rx / 9.2).clamp(16.0, 38.0);
        let tile_h = tile_w * 0.52;
        let half_tw = tile_w * 0.46;
        let half_th = tile_h * 0.46;

        for rod in &self.rods {
            let fx = rod.gx as f32;
            let fy = rod.gy as f32;
            let iso_x = cx + (fx - fy) * (tile_w * 0.52);
            let iso_y_base = cy + (fx + fy) * (tile_h * 0.52);
            if iso_x < body.x - 42.0
                || iso_x > body.right() + 42.0
                || iso_y_base > body.bottom() + 42.0
                || iso_y_base < body.y - 42.0
            {
                continue;
            }
            let lift = rod.z;
            let wall_h = (lift + 5.5).min(52.0);
            let glow_a = if lift > 1.2 {
                ((lift / 28.0).clamp(0.08, 0.92)) * 0.85
            } else {
                0.0
            };

            let blue_tint = (lift / 34.0).clamp(0.0, 0.72);
            let left_col =
                Color::rgb(34, 39, 48).lerp(Color::rgb(18, 128, 215), blue_tint * 0.75);
            let right_col =
                Color::rgb(24, 28, 36).lerp(Color::rgb(10, 96, 185), blue_tint * 0.65);

            let cap_base = match rod.rod_kind {
                1 => Color::rgb(176, 56, 58),
                2 => Color::rgb(182, 148, 48),
                3 => Color::rgb(46, 118, 196),
                _ => Color::rgb(64, 71, 82),
            };
            let cap_lit = cap_base.lerp(Color::rgb(175, 235, 255), blue_tint * 0.35);
            let rim_col = Color::rgba(205, 230, 255, 0.18 + blue_tint * 0.35);

            r.draw_iso_reactor_rod(
                iso_x,
                iso_y_base,
                lift,
                half_tw,
                half_th,
                wall_h,
                glow_a,
                left_col,
                right_col,
                cap_lit,
                rim_col,
            );
        }

        let mwt = if snap.active_signal && total_lift > 0.05 {
            3200.0 * (0.18 + cherenkov_intensity * 1.45)
        } else {
            0.0
        };
        r.draw_mono_text(
            &format!("RBMK-1000 · UPPER BIOLOGICAL SHIELD   {mwt:5.0} MWt"),
            RectF::new(body.x + 16.0, body.y + 12.0, 380.0, 20.0),
            11.0,
            600,
            Color::rgba(120, 210, 255, 0.78),
            TextAlign::Left,
            true,
        );
        r.draw_text(
            "控制棒视图 · 点击画面切换立体发光堆芯",
            RectF::new(body.x + 16.0, body.bottom() - 26.0, 260.0, 18.0),
            11.0,
            500,
            Color::rgba(120, 210, 255, 0.46),
            TextAlign::Left,
            true,
            false,
        );

        r.pop_clip();
    }

    // ========================================================================
    // Style 5: Authentic Windows XP WMP 9/10 "Bars and Waves" (XP 波形)
    // ========================================================================
    #[allow(clippy::too_many_arguments)]
    fn draw_wmp_bars_style(
        &mut self,
        r: &mut D2DRenderer,
        body: RectF,
        snap: &LiveVisualizerSnapshot,
        hovered_pt: (f32, f32),
        mouse_down: bool,
        reduce_transparency: bool,
    ) {
        self.hit_zones.push(VizHitZone {
            rect: body,
            action: VizHitAction::CycleWmpBarsPreset,
        });

        r.fill_rounded_rect(body, 14.0, Color::rgb(0, 0, 0));
        let stage = body.inset(1.5, 1.5);
        let tw = (stage.w.round() as u32).clamp(320, 1280);
        let th = (stage.h.round() as u32).clamp(180, 720);
        let (cur_w, cur_h, _) = self.wmp_bars.surface_bgra();
        if cur_w != tw || cur_h != th {
            self.wmp_bars.ensure_size(tw, th);
            let has_lr = snap.spectrum_l_64.iter().any(|&v| v.is_finite() && v > 1e-5)
                || snap.spectrum_r_64.iter().any(|&v| v.is_finite() && v > 1e-5);
            let spec_l = if has_lr {
                &snap.spectrum_l_64
            } else {
                &snap.spectrum_64
            };
            let spec_r = if has_lr {
                &snap.spectrum_r_64
            } else {
                &snap.spectrum_64
            };
            self.wmp_bars
                .step(1.0 / 30.0, snap.active_signal, spec_l, spec_r, &snap.wave_l);
        }
        let (w, h, buf) = self.wmp_bars.surface_bgra();
        r.draw_bgra_surface(SLOT_WMP_BARS, w, h, buf, stage, 13.0, false, 1.0);
        r.stroke_rounded_rect(body, 14.0, Color::rgb(36, 52, 86), 1.2);

        r.draw_mono_text(
            "Windows Media Player · Bars and Waves",
            RectF::new(body.x + 16.0, body.y + 13.0, 280.0, 18.0),
            10.8,
            600,
            Color::rgba(165, 205, 255, 0.65),
            TextAlign::Left,
            true,
        );

        let pill = RectF::new(body.right() - 164.0, body.y + 10.0, 150.0, 26.0);
        let hov = pill.contains(hovered_pt.0, hovered_pt.1);
        r.draw_liquid_glass_button(
            pill,
            13.0,
            GlassBtnVariant::Subtle,
            hov,
            mouse_down,
            hovered_pt,
            reduce_transparency,
        );
        r.draw_text(
            self.wmp_bars.preset().label(),
            pill,
            11.4,
            500,
            if hov {
                Theme::TEXT_PRIMARY
            } else {
                Theme::TEXT_SECONDARY
            },
            TextAlign::Center,
            true,
            false,
        );
        self.hit_zones.push(VizHitZone {
            rect: pill,
            action: VizHitAction::CycleWmpBarsPreset,
        });
    }

    // ========================================================================
    // Style 4: Authentic Windows XP WMP 9/10 "Alchemy" (XP 炼金)
    // ========================================================================
    fn draw_wmp_alchemy_style(
        &mut self,
        r: &mut D2DRenderer,
        body: RectF,
        hovered_pt: (f32, f32),
        mouse_down: bool,
        reduce_transparency: bool,
    ) {
        self.hit_zones.push(VizHitZone {
            rect: body,
            action: VizHitAction::CycleWmpAlchemyPreset,
        });

        r.fill_rounded_rect(body, 14.0, Color::rgb(0, 0, 0));
        let stage = body.inset(1.5, 1.5);
        let (w, h, buf) = self.wmp_alchemy.surface_bgra();
        r.draw_bgra_surface(SLOT_WMP_ALCHEMY, w, h, buf, stage, 13.0, true, 1.0);
        r.stroke_rounded_rect(body, 14.0, Color::rgb(46, 38, 86), 1.2);

        r.draw_mono_text(
            "Windows Media Player · Alchemy",
            RectF::new(body.x + 16.0, body.y + 13.0, 240.0, 18.0),
            10.8,
            600,
            Color::rgba(205, 195, 255, 0.65),
            TextAlign::Left,
            true,
        );

        let pill = RectF::new(body.right() - 132.0, body.y + 10.0, 118.0, 26.0);
        let hov = pill.contains(hovered_pt.0, hovered_pt.1);
        r.draw_liquid_glass_button(
            pill,
            13.0,
            GlassBtnVariant::Subtle,
            hov,
            mouse_down,
            hovered_pt,
            reduce_transparency,
        );
        r.draw_text(
            self.wmp_alchemy.preset().label(),
            pill,
            11.4,
            500,
            if hov {
                Theme::TEXT_PRIMARY
            } else {
                Theme::TEXT_SECONDARY
            },
            TextAlign::Center,
            true,
            false,
        );
        self.hit_zones.push(VizHitZone {
            rect: pill,
            action: VizHitAction::CycleWmpAlchemyPreset,
        });
    }

    // ========================================================================
    // Style 5: Cloudy Analysis Deck (云析仪表 — Inspired by nya-owo/cloudy)
    // ========================================================================
    fn draw_cloudy_analysis_style(
        &mut self,
        r: &mut D2DRenderer,
        body: RectF,
        snap: &LiveVisualizerSnapshot,
        track: &VizTrackMeta,
        artwork_key: Option<&str>,
    ) {
        let art_pal = artwork_key
            .filter(|k| !k.is_empty())
            .and_then(|k| r.get_artwork_palette(k));
        let accent = art_pal.map(|p| p[0]).unwrap_or(Theme::ACCENT_RED);
        let accent2 = art_pal.map(|p| p[1]).unwrap_or(Theme::SIGNAL_CYAN);
        self.cloudy_last_accent = accent;

        r.fill_rounded_rect(body, 16.0, Color::rgb(11, 13, 20));
        r.push_clip(body);

        // Ambient cover-palette wash underneath the frosted cards
        r.fill_radial_glow(
            body.x + body.w * 0.24,
            body.y + body.h * 0.25,
            body.w * 0.55,
            body.h * 0.55,
            accent.with_alpha(0.16),
            Color::rgba(11, 13, 20, 0.0),
        );
        r.fill_radial_glow(
            body.x + body.w * 0.78,
            body.y + body.h * 0.72,
            body.w * 0.50,
            body.h * 0.50,
            accent2.with_alpha(0.12),
            Color::rgba(11, 13, 20, 0.0),
        );

        let inner = body.inset(14.0, 12.0);
        let hero_h = (inner.h * 0.29).clamp(96.0, 144.0);
        let hero = RectF::new(inner.x, inner.y, inner.w, hero_h);
        r.fill_rounded_rect(hero, 14.0, Color::rgba(255, 255, 255, 0.055));
        r.stroke_rounded_rect(hero, 14.0, Color::rgba(255, 255, 255, 0.11), 1.0);

        // Top Hero Card: Spinning Vinyl half-emerging from behind rounded cover art
        let cover_s = (hero.h - 18.0).clamp(64.0, 124.0);
        let cover_r = RectF::new(hero.x + 14.0, hero.center_y() - cover_s * 0.5, cover_s, cover_s);
        let vinyl_r = cover_s * 0.46;
        let vinyl_cx = cover_r.right() + vinyl_r * 0.12;
        let vinyl_cy = cover_r.center_y();

        // Vinyl platter body + grooves + rotating sheen + center label
        r.fill_circle(vinyl_cx, vinyl_cy, vinyl_r, Color::rgb(17, 18, 22));
        for g in 0..8 {
            let gr = vinyl_r * (0.44 + 0.52 * (g as f32 / 7.0));
            r.stroke_circle(
                vinyl_cx,
                vinyl_cy,
                gr,
                Color::rgba(255, 255, 255, 0.045 + 0.018 * ((g % 3) as f32)),
                0.9,
            );
        }
        // Rotating dual sheen rays showing smooth 33 1/3 RPM platter spin
        let spin_rad = self.cloudy_analysis.vinyl_angle_deg.to_radians();
        for k in 0..2 {
            let a = spin_rad + (k as f32) * PI;
            let (sa, ca) = a.sin_cos();
            r.draw_line(
                vinyl_cx + vinyl_r * 0.38 * ca,
                vinyl_cy + vinyl_r * 0.38 * sa,
                vinyl_cx + vinyl_r * 0.94 * ca,
                vinyl_cy + vinyl_r * 0.94 * sa,
                Color::rgba(255, 255, 255, 0.16),
                2.2,
            );
        }
        r.fill_circle(vinyl_cx, vinyl_cy, vinyl_r * 0.34, accent.with_alpha(0.88));
        r.stroke_circle(
            vinyl_cx,
            vinyl_cy,
            vinyl_r,
            Color::rgba(255, 255, 255, 0.14),
            1.0,
        );
        r.fill_circle(vinyl_cx, vinyl_cy, 3.0, Color::rgb(12, 13, 18));

        // Album Cover Art layered cleanly over left half of vinyl
        let drew_art = artwork_key
            .filter(|k| !k.is_empty())
            .map(|k| r.draw_rounded_artwork(k, false, cover_r, 10.0, 1.0))
            .unwrap_or(false);
        if !drew_art {
            r.fill_linear_gradient_rect(
                cover_r,
                10.0,
                cover_r.x,
                cover_r.y,
                cover_r.right(),
                cover_r.bottom(),
                accent.with_alpha(0.45),
                Color::rgb(26, 28, 38),
            );
            r.draw_icon(
                SfIcon::MusicNote,
                cover_r.inset(cover_s * 0.28, cover_s * 0.28),
                Color::rgba(255, 255, 255, 0.85),
            );
        }
        r.stroke_rounded_rect(cover_r, 10.0, Color::rgba(255, 255, 255, 0.16), 1.0);

        // Hero Track Info + BPM Pulse + LUFS / DR / Stereo Width telemetry
        let info_x = vinyl_cx + vinyl_r + 22.0;
        let info_w = (hero.right() - info_x - 16.0).max(120.0);
        let title = if track.title.is_empty() {
            "AM Light"
        } else {
            &track.title
        };
        let artist = if track.artist.is_empty() {
            "正在监听系统音频流"
        } else {
            &track.artist
        };
        r.draw_text(
            title,
            RectF::new(info_x, hero.y + 14.0, info_w, 26.0),
            18.0,
            700,
            Theme::TEXT_PRIMARY,
            TextAlign::Left,
            true,
            false,
        );
        r.draw_text(
            artist,
            RectF::new(info_x, hero.y + 42.0, info_w, 20.0),
            13.0,
            500,
            Theme::TEXT_SECONDARY,
            TextAlign::Left,
            true,
            false,
        );

        let tele_y = hero.bottom() - 32.0;
        let pulse_a = 0.24 + 0.76 * self.cloudy_analysis.beat_flash;
        r.fill_circle(info_x + 5.0, tele_y + 9.0, 4.0, accent.with_alpha(pulse_a));
        let lufs_val = if snap.active_signal && snap.lufs_momentary > -68.0 {
            format!("{:.1} LUFS", snap.lufs_momentary)
        } else {
            "-- LUFS".to_string()
        };
        let tele_str = format!(
            "{:.0} BPM   ·   {}   ·   DR {:.1} dB   ·   宽度 {:.0}%",
            snap.estimated_bpm.round(),
            lufs_val,
            snap.dynamic_range_db,
            self.cloudy_analysis.smooth_wid * 100.0
        );
        r.draw_mono_text(
            &tele_str,
            RectF::new(info_x + 15.0, tele_y, (info_w - 15.0).max(80.0), 18.0),
            11.4,
            500,
            Theme::TEXT_SECONDARY,
            TextAlign::Left,
            true,
        );

        // --- Bottom Analysis Card (Left 68% / Right 32%) ---
        let deck_y = hero.bottom() + 10.0;
        let deck = RectF::new(inner.x, deck_y, inner.w, (inner.bottom() - deck_y).max(150.0));
        r.fill_rounded_rect(deck, 14.0, Color::rgba(255, 255, 255, 0.045));
        r.stroke_rounded_rect(deck, 14.0, Color::rgba(255, 255, 255, 0.10), 1.0);

        let d_in = deck.inset(14.0, 10.0);
        let col_gap = 18.0;
        let left_w = ((d_in.w - col_gap) * 0.68).max(160.0);
        let right_x = d_in.x + left_w + col_gap;
        let right_w = (d_in.right() - right_x).max(110.0);

        // Vertical hairline divider
        r.draw_line(
            d_in.x + left_w + col_gap * 0.5,
            d_in.y + 4.0,
            d_in.x + left_w + col_gap * 0.5,
            d_in.bottom() - 4.0,
            Color::rgba(255, 255, 255, 0.08),
            1.0,
        );

        // ---- Left 1: Mirrored L/R 64-Band Stereo Spectrum ----
        let spec_block_h = (d_in.h * 0.42).max(58.0);
        r.draw_text(
            "立体声频谱",
            RectF::new(d_in.x, d_in.y, 120.0, 16.0),
            11.2,
            600,
            Theme::TEXT_SECONDARY,
            TextAlign::Left,
            true,
            false,
        );
        r.draw_mono_text(
            "左 ▲ · 右 ▼",
            RectF::new(d_in.x + left_w - 92.0, d_in.y, 92.0, 16.0),
            10.2,
            500,
            Theme::TEXT_MUTED,
            TextAlign::Right,
            true,
        );

        let sp = RectF::new(d_in.x, d_in.y + 18.0, left_w, (spec_block_h - 32.0).max(28.0));
        let mid_y = sp.center_y();
        r.draw_line(sp.x, mid_y, sp.right(), mid_y, Color::rgba(255, 255, 255, 0.18), 1.0);
        let slot = sp.w / 64.0;
        let bw = (slot * 0.58).max(1.2);
        let max_half = (sp.h * 0.5 - 3.0).max(8.0);
        for i in 0..64 {
            let bx = sp.x + (i as f32) * slot + (slot - bw) * 0.5;
            let lv = self.cloudy_analysis.spec_l[i].clamp(0.0, 1.0).powf(1.22);
            let rv = self.cloudy_analysis.spec_r[i].clamp(0.0, 1.0).powf(1.22);
            let hl = (lv * max_half).max(1.0);
            let hr = (rv * max_half).max(1.0);
            r.fill_rect(
                RectF::new(bx, mid_y - hl, bw, hl),
                Color::rgba(255, 255, 255, 0.28 + 0.62 * lv),
            );
            r.fill_rect(
                RectF::new(bx, mid_y + 1.0, bw, hr),
                Color::rgba(255, 255, 255, 0.20 + 0.52 * rv),
            );
            let pl = self.cloudy_analysis.peaks_l[i].clamp(0.0, 1.0).powf(1.22) * max_half;
            if pl > 2.0 {
                r.fill_rect(RectF::new(bx, mid_y - pl - 2.5, bw, 1.8), accent);
            }
            let pr = self.cloudy_analysis.peaks_r[i].clamp(0.0, 1.0).powf(1.22) * max_half;
            if pr > 2.0 {
                r.fill_rect(
                    RectF::new(bx, mid_y + 1.5 + pr, bw, 1.8),
                    accent.with_alpha(0.75),
                );
            }
        }
        // Log frequency axis ticks: 30, 100, 300, 1k, 3k, 10k
        let log_span = (16_000.0_f32 / 30.0).ln();
        for &(hz, lbl) in &[
            (30.0f32, "30"),
            (100.0, "100"),
            (300.0, "300"),
            (1000.0, "1k"),
            (3000.0, "3k"),
            (10000.0, "10k"),
        ] {
            let u = ((hz / 30.0).ln() / log_span).clamp(0.0, 1.0);
            let tx = sp.x + u * sp.w;
            r.draw_mono_text(
                lbl,
                RectF::new(tx - 14.0, sp.bottom() + 1.0, 28.0, 12.0),
                9.2,
                500,
                Theme::TEXT_MUTED,
                TextAlign::Center,
                true,
            );
        }

        // ---- Left 2: Scrolling 6s Spectrogram Waterfall ----
        let gram_top = d_in.y + spec_block_h + 4.0;
        let gram_block_h = (d_in.h * 0.25).max(40.0);
        r.draw_text(
            "频谱瀑布",
            RectF::new(d_in.x, gram_top, 100.0, 15.0),
            11.0,
            600,
            Theme::TEXT_SECONDARY,
            TextAlign::Left,
            true,
            false,
        );
        r.draw_mono_text(
            "6s",
            RectF::new(d_in.x + left_w - 40.0, gram_top, 40.0, 15.0),
            10.0,
            500,
            Theme::TEXT_MUTED,
            TextAlign::Right,
            true,
        );
        let gr = RectF::new(d_in.x, gram_top + 17.0, left_w, (gram_block_h - 20.0).max(22.0));
        r.fill_rounded_rect(gr, 8.0, Color::rgba(255, 255, 255, 0.035));
        r.draw_bgra_surface(
            SLOT_CLOUDY_GRAM,
            CLOUDY_GRAM_W as u32,
            CLOUDY_GRAM_H as u32,
            &self.cloudy_analysis.gram_bgra,
            gr,
            8.0,
            true,
            1.0,
        );
        r.stroke_rounded_rect(gr, 8.0, Color::rgba(255, 255, 255, 0.07), 1.0);

        // ---- Left 3: 30s Loudness Curve + Momentary Vertical Meter ----
        let loud_top = gram_top + gram_block_h + 4.0;
        let loud_rem = (d_in.bottom() - loud_top).max(38.0);
        r.draw_text(
            "响度曲线",
            RectF::new(d_in.x, loud_top, 100.0, 15.0),
            11.0,
            600,
            Theme::TEXT_SECONDARY,
            TextAlign::Left,
            true,
            false,
        );
        r.draw_mono_text(
            &lufs_val,
            RectF::new(d_in.x + left_w - 86.0, loud_top, 86.0, 15.0),
            10.0,
            500,
            Theme::TEXT_MUTED,
            TextAlign::Right,
            true,
        );
        let lg_y = loud_top + 17.0;
        let lg_h = (loud_rem - 18.0).max(20.0);
        let meter_r = RectF::new(d_in.x, lg_y, 8.0, lg_h);
        r.fill_rounded_rect(meter_r, 3.0, Color::rgba(255, 255, 255, 0.08));
        let m_fill = self.cloudy_analysis.loud_shown * lg_h;
        if m_fill > 1.0 {
            r.fill_rounded_rect(
                RectF::new(meter_r.x, meter_r.bottom() - m_fill, meter_r.w, m_fill),
                3.0,
                accent.with_alpha(0.90),
            );
        }
        if self.cloudy_analysis.loud_peak > 0.02 {
            let py = meter_r.y + lg_h * (1.0 - self.cloudy_analysis.loud_peak);
            r.fill_rect(RectF::new(meter_r.x - 1.5, py, meter_r.w + 3.0, 2.0), accent);
        }

        let curve_r = RectF::new(d_in.x + 15.0, lg_y, (left_w - 15.0).max(40.0), lg_h);
        r.fill_rounded_rect(curve_r, 8.0, Color::rgba(255, 255, 255, 0.035));
        for &ref_lv in &[0.25f32, 0.65f32] {
            let ry = curve_r.y + curve_r.h * (1.0 - ref_lv);
            r.draw_line(
                curve_r.x + 6.0,
                ry,
                curve_r.right() - 6.0,
                ry,
                Color::rgba(255, 255, 255, 0.07),
                1.0,
            );
        }
        let n_hist = self.cloudy_analysis.loud_count;
        if n_hist >= 2 {
            let ring_len = self.cloudy_analysis.loud_ring.len();
            let step_x = curve_r.w / ((ring_len - 1) as f32);
            let x0 = curve_r.x + ((ring_len - n_hist) as f32) * step_x;
            let pad_y = curve_r.h * 0.10;
            self.scratch_pts_a.clear();
            self.scratch_pts_b.clear();
            self.scratch_pts_b.push((x0, curve_r.bottom()));
            let mut sum = 0.0f32;
            for i in 0..n_hist {
                let idx = (self.cloudy_analysis.loud_head + ring_len - n_hist + i) % ring_len;
                let lv = self.cloudy_analysis.loud_ring[idx].clamp(0.0, 1.0);
                sum += lv;
                let x = x0 + (i as f32) * step_x;
                let y = curve_r.y + pad_y + (1.0 - lv) * (curve_r.h - pad_y * 2.0);
                self.scratch_pts_a.push((x, y));
                self.scratch_pts_b.push((x, y));
            }
            self.scratch_pts_b.push((curve_r.right(), curve_r.bottom()));
            let clipped = r.push_rounded_clip(curve_r, 8.0);
            r.fill_polygon(&self.scratch_pts_b, Color::rgba(255, 255, 255, 0.12));
            r.draw_polyline(
                &self.scratch_pts_a,
                Color::rgba(255, 255, 255, 0.85),
                1.4,
                false,
            );
            let mean_lv = sum / (n_hist as f32);
            let ay = curve_r.y + pad_y + (1.0 - mean_lv) * (curve_r.h - pad_y * 2.0);
            let mut dx = 0.0f32;
            while dx < curve_r.w {
                r.fill_rect(
                    RectF::new(curve_r.x + dx, ay, 4.0, 1.0),
                    accent.with_alpha(0.75),
                );
                dx += 8.0;
            }
            if clipped {
                r.pop_layer();
            }
        }
        r.stroke_rounded_rect(curve_r, 8.0, Color::rgba(255, 255, 255, 0.07), 1.0);

        // ---- Right Column: Stereo Balance, Phase Correlation, Low/Mid/High, L/R Peak Meters ----
        let row_pitch = ((d_in.h - 10.0) / 7.2).clamp(22.0, 38.0);
        let mut ry = d_in.y + 4.0;

        let draw_meter_bar = |r: &mut D2DRenderer,
                              y: f32,
                              lbl: &str,
                              val_txt: &str,
                              fill: f32,
                              hold: f32,
                              fill_col: Color| {
            r.draw_text(
                lbl,
                RectF::new(right_x, y, 64.0, 14.0),
                10.8,
                600,
                Theme::TEXT_SECONDARY,
                TextAlign::Left,
                true,
                false,
            );
            r.draw_mono_text(
                val_txt,
                RectF::new(right_x + right_w - 58.0, y, 58.0, 14.0),
                10.2,
                500,
                Theme::TEXT_MUTED,
                TextAlign::Right,
                true,
            );
            let track_r = RectF::new(right_x, y + 16.0, right_w, 5.0);
            r.fill_rounded_rect(track_r, 2.5, Color::rgba(255, 255, 255, 0.10));
            let fw = (fill.clamp(0.0, 1.0) * track_r.w).max(0.0);
            if fw > 1.5 {
                r.fill_rounded_rect(
                    RectF::new(track_r.x, track_r.y, fw, track_r.h),
                    2.5,
                    fill_col,
                );
            }
            if hold > 0.02 {
                let hx = track_r.x + (hold.clamp(0.0, 1.0) * track_r.w).min(track_r.w - 2.0);
                r.fill_rect(RectF::new(hx, track_r.y - 2.0, 2.0, track_r.h + 4.0), accent);
            }
        };

        // L / R Stereo Peak Meters
        draw_meter_bar(
            r,
            ry,
            "L",
            &format!("{:.0}%", self.cloudy_analysis.lv_l * 100.0),
            self.cloudy_analysis.lv_l,
            self.cloudy_analysis.hold_l,
            Color::rgba(255, 255, 255, 0.85),
        );
        ry += row_pitch;
        draw_meter_bar(
            r,
            ry,
            "R",
            &format!("{:.0}%", self.cloudy_analysis.lv_r * 100.0),
            self.cloudy_analysis.lv_r,
            self.cloudy_analysis.hold_r,
            Color::rgba(255, 255, 255, 0.78),
        );
        ry += row_pitch;

        // Stereo Balance (L · C · R)
        r.draw_text(
            "声道平衡",
            RectF::new(right_x, ry, 80.0, 14.0),
            10.8,
            600,
            Theme::TEXT_SECONDARY,
            TextAlign::Left,
            true,
            false,
        );
        r.draw_mono_text(
            "L · C · R",
            RectF::new(right_x + right_w - 64.0, ry, 64.0, 14.0),
            9.8,
            500,
            Theme::TEXT_MUTED,
            TextAlign::Right,
            true,
        );
        let bal_track = RectF::new(right_x, ry + 16.0, right_w, 5.0);
        r.fill_rounded_rect(bal_track, 2.5, Color::rgba(255, 255, 255, 0.10));
        r.fill_rect(
            RectF::new(bal_track.center_x() - 0.5, bal_track.y - 2.5, 1.0, bal_track.h + 5.0),
            Color::rgba(255, 255, 255, 0.35),
        );
        let bal_u = (0.5 + self.cloudy_analysis.smooth_bal * 0.48).clamp(0.03, 0.97);
        r.fill_circle(bal_track.x + bal_track.w * bal_u, bal_track.center_y(), 4.5, accent);
        ry += row_pitch;

        // Phase Correlation (-1 .. +1)
        r.draw_text(
            "相位相关",
            RectF::new(right_x, ry, 80.0, 14.0),
            10.8,
            600,
            Theme::TEXT_SECONDARY,
            TextAlign::Left,
            true,
            false,
        );
        r.draw_mono_text(
            &format!("{:+.2}", self.cloudy_analysis.smooth_corr),
            RectF::new(right_x + right_w - 58.0, ry, 58.0, 14.0),
            10.2,
            500,
            Theme::TEXT_MUTED,
            TextAlign::Right,
            true,
        );
        let corr_track = RectF::new(right_x, ry + 16.0, right_w, 5.0);
        r.fill_rounded_rect(corr_track, 2.5, Color::rgba(255, 255, 255, 0.10));
        r.fill_rect(
            RectF::new(corr_track.center_x() - 0.5, corr_track.y - 2.5, 1.0, corr_track.h + 5.0),
            Color::rgba(255, 255, 255, 0.30),
        );
        let corr_u = ((self.cloudy_analysis.smooth_corr + 1.0) * 0.5).clamp(0.03, 0.97);
        let corr_col = if self.cloudy_analysis.smooth_corr >= 0.0 {
            Theme::SIGNAL_GREEN
        } else {
            Theme::SIGNAL_AMBER
        };
        r.fill_circle(corr_track.x + corr_track.w * corr_u, corr_track.center_y(), 4.5, corr_col);
        ry += row_pitch + 2.0;

        // Low / Mid / High Energy Bars
        for (lbl, val, col) in [
            ("低频", self.inertia_bass, accent),
            ("中频", self.inertia_mid, accent.lerp(Theme::SIGNAL_CYAN, 0.48)),
            ("高频", self.inertia_high, Theme::SIGNAL_CYAN),
        ] {
            draw_meter_bar(
                r,
                ry,
                lbl,
                &format!("{:.0}%", val * 100.0),
                val,
                0.0,
                col.with_alpha(0.86),
            );
            ry += row_pitch;
        }

        r.pop_clip();
        r.stroke_rounded_rect(body, 16.0, Theme::SEPARATOR, 1.0);
    }

    // ========================================================================
    // Style 6: Cloudy Living Backdrop (丝绸波纹 — D3D11 HLSL Silk / Pool / Latent)
    // ========================================================================
    #[allow(clippy::too_many_arguments)]
    fn draw_cloudy_backdrop_style(
        &mut self,
        r: &mut D2DRenderer,
        body: RectF,
        _snap: &LiveVisualizerSnapshot,
        track: &VizTrackMeta,
        artwork_key: Option<&str>,
        hovered_pt: (f32, f32),
        mouse_down: bool,
        reduce_transparency: bool,
    ) {
        self.hit_zones.push(VizHitZone {
            rect: body,
            action: VizHitAction::CycleCloudyBackdropPreset,
        });

        // Feed pointer hover motion smoothly into Silk shader stir field
        if body.contains(hovered_pt.0, hovered_pt.1) && !self.last_reduce_motion && body.h > 1.0 {
            let nx = (hovered_pt.0 - body.center_x()) / body.h;
            let ny = (body.center_y() - hovered_pt.1) / body.h;
            let dx = nx - self.last_hover_norm.0;
            let dy = ny - self.last_hover_norm.1;
            let speed = dx.hypot(dy);
            if speed > 0.0005 && speed < 0.8 {
                self.silk_pointer[0] = nx;
                self.silk_pointer[1] = ny;
                self.silk_pointer[2] = (self.silk_pointer[2] + speed * 5.2).clamp(0.0, 1.15);
                self.silk_pull[0] = (self.silk_pull[0] * 0.55 + dx * 6.0).clamp(-1.4, 1.4);
                self.silk_pull[1] = (self.silk_pull[1] * 0.55 + dy * 6.0).clamp(-1.4, 1.4);
            }
            self.last_hover_norm = (nx, ny);
        }

        let accent = artwork_key
            .filter(|k| !k.is_empty())
            .and_then(|k| r.get_artwork_palette(k))
            .map(|p| p[0])
            .unwrap_or(Theme::ACCENT_RED);

        let params = VizBackdropParams {
            preset: self.cloudy_preset,
            time_sec: if self.last_reduce_motion {
                0.0
            } else {
                self.time_sec
            },
            mesh_time_sec: if self.last_reduce_motion {
                0.0
            } else {
                self.cloudy_mesh_time
            },
            bass: self.inertia_bass,
            mid: self.inertia_mid,
            high: self.inertia_high,
            beat_pulse: self.inertia_beat_pulse,
            dpi_scale: r.dpi_scale.max(1.0),
            pointer: self.silk_pointer,
            pointer_pull: self.silk_pull,
            palette: palette_from_accent(accent, self.cloudy_preset),
            drops: self.pool_drops,
            leaves: self.pool_leaves,
        };

        let drew_gpu = r.draw_cloudy_backdrop(body, 16.0, &params);
        if !drew_gpu {
            // Graceful Direct2D gradient fallback when HLSL runtime compiler is unavailable
            r.fill_linear_gradient_rect(
                body,
                16.0,
                body.x,
                body.y,
                body.right(),
                body.bottom(),
                Color::rgb(16, 18, 30),
                accent.lerp(Color::rgb(10, 12, 20), 0.72),
            );
            r.fill_radial_glow(
                body.center_x(),
                body.center_y(),
                body.w * 0.45,
                body.h * 0.45,
                accent.with_alpha(0.24 + self.inertia_bass * 0.16),
                Color::rgba(0, 0, 0, 0.0),
            );
        }
        r.stroke_rounded_rect(body, 16.0, Color::rgba(255, 255, 255, 0.12), 1.0);

        // Top-right restrained Liquid Glass preset pill ("丝绸流光" / "夏日波纹" / "隐现像素")
        let pill = RectF::new(body.right() - 122.0, body.y + 12.0, 108.0, 28.0);
        let phov = pill.contains(hovered_pt.0, hovered_pt.1);
        r.draw_liquid_glass_button(
            pill,
            14.0,
            GlassBtnVariant::Subtle,
            phov,
            mouse_down,
            hovered_pt,
            reduce_transparency,
        );
        r.draw_text(
            self.cloudy_preset.label(),
            pill,
            11.6,
            500,
            Theme::TEXT_PRIMARY,
            TextAlign::Center,
            true,
            false,
        );
        self.hit_zones.push(VizHitZone {
            rect: pill,
            action: VizHitAction::CycleCloudyBackdropPreset,
        });

        // Bottom-left subtle glass mini-card (cover + title + artist + 24-bar hairline spectrum)
        let card_w = 276.0f32.min(body.w - 32.0);
        if card_w >= 180.0 {
            let card = RectF::new(body.x + 18.0, body.bottom() - 88.0, card_w, 70.0);
            r.fill_rounded_rect(card, 14.0, Color::rgba(14, 16, 24, 0.56));
            r.stroke_rounded_rect(card, 14.0, Color::rgba(255, 255, 255, 0.14), 1.0);

            let art_r = RectF::new(card.x + 10.0, card.y + 10.0, 50.0, 50.0);
            let drew_art = artwork_key
                .filter(|k| !k.is_empty())
                .map(|k| r.draw_rounded_artwork(k, false, art_r, 8.0, 1.0))
                .unwrap_or(false);
            if !drew_art {
                r.fill_rounded_rect(art_r, 8.0, Color::rgba(255, 255, 255, 0.10));
                r.draw_icon(SfIcon::MusicNote, art_r.inset(13.0, 13.0), Theme::TEXT_SECONDARY);
            }

            let tx = art_r.right() + 11.0;
            let tw = (card.right() - tx - 12.0).max(60.0);
            let title = if track.title.is_empty() {
                "AM Light"
            } else {
                &track.title
            };
            let artist = if track.artist.is_empty() {
                "正在监听系统音频流"
            } else {
                &track.artist
            };
            r.draw_text(
                title,
                RectF::new(tx, card.y + 9.0, tw, 18.0),
                13.0,
                600,
                Theme::TEXT_PRIMARY,
                TextAlign::Left,
                true,
                false,
            );
            r.draw_text(
                artist,
                RectF::new(tx, card.y + 27.0, tw, 14.0),
                10.8,
                400,
                Color::rgba(235, 238, 248, 0.68),
                TextAlign::Left,
                true,
                false,
            );

            // 24-bar hairline spectrum inside mini-card
            let spec_r = RectF::new(tx, card.bottom() - 19.0, tw, 12.0);
            let slot = spec_r.w / 24.0;
            let bw = (slot * 0.55).max(1.5);
            for i in 0..24 {
                let bin = (i * 63 / 23).min(63);
                let v = self.inertia_spec_64[bin]
                    .max(self.eval_ambient_ripple((i as f32) / 23.0))
                    .clamp(0.0, 1.0);
                let bh = (v * spec_r.h).max(1.8);
                let bx = spec_r.x + (i as f32) * slot + (slot - bw) * 0.5;
                r.fill_rounded_rect(
                    RectF::new(bx, spec_r.bottom() - bh, bw, bh),
                    0.9,
                    Color::rgba(255, 255, 255, 0.36 + 0.54 * v),
                );
            }
        }
    }

    // ========================================================================
    // Style 7: Folia Pendolo Precision Clockwork (时计星轨 — Inspired by folia-major)
    // ========================================================================
    fn draw_folia_pendolo_style(
        &mut self,
        r: &mut D2DRenderer,
        body: RectF,
        snap: &LiveVisualizerSnapshot,
        track: &VizTrackMeta,
        artwork_key: Option<&str>,
    ) {
        r.fill_linear_gradient_rect(
            body,
            16.0,
            body.x,
            body.y,
            body.right(),
            body.bottom(),
            Color::rgb(9, 12, 20),
            Color::rgb(19, 26, 44),
        );
        r.stroke_rounded_rect(body, 16.0, Theme::SEPARATOR, 1.0);
        r.push_clip(body);

        let accent = artwork_key
            .filter(|k| !k.is_empty())
            .and_then(|k| r.get_artwork_palette(k))
            .map(|p| p[0])
            .unwrap_or(Color::rgb(132, 184, 255));
        let silver = Color::rgb(206, 222, 244);

        let cx = body.center_x();
        let cy = body.center_y();
        let dial_r = (body.w.min(body.h) * 0.39).clamp(90.0, 238.0);

        // Nocturnal celestial bloom behind the horology dial
        r.fill_radial_glow(
            cx,
            cy,
            dial_r * 1.9,
            dial_r * 1.9,
            accent.with_alpha(0.14 + self.inertia_bass * 0.12),
            Color::rgba(9, 12, 20, 0.0),
        );

        // 64 subtle twinkling astronomical stars
        for &(nx, ny, sz, ph) in &self.pendolo_stars {
            let sx = body.x + nx * body.w;
            let sy = body.y + ny * body.h;
            let tw = if self.last_reduce_motion {
                0.55
            } else {
                0.30 + 0.70 * (0.5 + 0.5 * (self.ambient_phase * 1.4 + ph).sin())
            };
            r.fill_circle(sx, sy, sz, Color::rgba(232, 240, 255, tw * 0.65));
        }

        // Expanding radial beat pulse wave
        let wave_px = self.pendolo_wave_r * dial_r * 1.35;
        if self.pendolo_wave_alpha > 0.01 {
            r.stroke_circle(
                cx,
                cy,
                wave_px,
                silver.lerp(accent, 0.45).with_alpha(self.pendolo_wave_alpha * 0.45),
                1.6,
            );
        }

        // Outer 60-tick chronometer dial ring
        let outer_r = dial_r * 1.08;
        r.stroke_circle(cx, cy, outer_r, silver.with_alpha(0.22), 1.0);
        r.stroke_circle(cx, cy, outer_r + 12.0, silver.with_alpha(0.10), 1.0);
        let wave_hit = if self.pendolo_wave_alpha > 0.02 {
            (1.0 - ((wave_px - outer_r).abs() / (dial_r * 0.18)).clamp(0.0, 1.0))
                * self.pendolo_wave_alpha
        } else {
            0.0
        };
        for i in 0..60 {
            let ang = -PI * 0.5 + (i as f32 / 60.0) * TAU;
            let (sa, ca) = ang.sin_cos();
            let is_cardinal = i % 15 == 0;
            let is_major = i % 5 == 0;
            let tick_len = if is_cardinal {
                12.0
            } else if is_major {
                8.0
            } else {
                4.2
            };
            let base_a = if is_cardinal {
                0.62
            } else if is_major {
                0.40
            } else {
                0.20
            };
            let col = silver
                .lerp(Color::rgb(255, 255, 255), wave_hit * 0.7)
                .with_alpha((base_a + wave_hit * 0.40).clamp(0.0, 1.0));
            r.draw_line(
                cx + (outer_r - tick_len) * ca,
                cy + (outer_r - tick_len) * sa,
                cx + outer_r * ca,
                cy + outer_r * sa,
                col,
                if is_cardinal { 1.6 } else { 1.0 },
            );
        }

        // Main 36-tooth astronomical gear
        let main_r = dial_r * 0.88;
        let main_ang = self.pendolo_main_angle;
        draw_clockwork_gear(
            r,
            &mut self.scratch_pts_a,
            cx,
            cy,
            main_r,
            36,
            main_ang,
            6,
            silver.with_alpha(0.46),
            1.4,
        );

        // 5 mathematically meshed planetary / escapement gears around the main wheel
        const PLANETS: [(f32, usize, f32, f32); 5] = [
            (-1.05, 18, 0.30, 1.0),
            (-0.18, 14, 0.24, -1.0),
            (0.92, 22, 0.35, 1.0),
            (2.22, 16, 0.26, -1.0),
            (3.48, 12, 0.21, 1.0),
        ];
        for (idx, &(orbit_ang, teeth, r_frac, beat_dir)) in PLANETS.iter().enumerate() {
            let pr = dial_r * r_frac;
            let dist = main_r * 0.72;
            let gx = cx + dist * orbit_ang.cos();
            let gy = cy + dist * orbit_ang.sin();
            let ratio = 36.0 / (teeth as f32);
            let g_ang = -main_ang * ratio + self.pendolo_beat_angle * beat_dir * (0.45 + 0.1 * idx as f32);
            let g_col = if idx % 2 == 0 {
                silver.with_alpha(0.38)
            } else {
                silver.lerp(accent, 0.32).with_alpha(0.42)
            };
            draw_clockwork_gear(
                r,
                &mut self.scratch_pts_a,
                gx,
                gy,
                pr,
                teeth,
                g_ang,
                if teeth >= 18 { 5 } else { 4 },
                g_col,
                1.2,
            );
        }

        // Delicate concentric frequency telemetry arcs (Bass / Mid / High)
        let arc_specs = [
            (dial_r * 0.56, self.inertia_bass, accent.with_alpha(0.76), 2.2),
            (
                dial_r * 0.62,
                self.inertia_mid,
                silver.lerp(accent, 0.35).with_alpha(0.62),
                1.6,
            ),
            (dial_r * 0.68, self.inertia_high, silver.with_alpha(0.48), 1.2),
        ];
        for (idx, &(ar, energy, col, width)) in arc_specs.iter().enumerate() {
            let sweep = (0.35 + energy * 1.65) * PI;
            let start = main_ang * (1.2 - idx as f32 * 0.45) + (idx as f32) * 1.9;
            self.scratch_pts_a.clear();
            let steps = 40usize;
            for s in 0..=steps {
                let a = start + (s as f32 / steps as f32) * sweep;
                self.scratch_pts_a.push((cx + ar * a.cos(), cy + ar * a.sin()));
            }
            r.draw_polyline(&self.scratch_pts_a, col, width, false);
        }

        // Center inner sun gear + circular cover art / brushed astrolabe core
        let core_r = dial_r * 0.33;
        draw_clockwork_gear(
            r,
            &mut self.scratch_pts_a,
            cx,
            cy,
            core_r * 1.12,
            16,
            -main_ang * 1.5 + self.pendolo_beat_angle * 0.5,
            0,
            silver.with_alpha(0.55),
            1.3,
        );
        let core_rect = RectF::new(cx - core_r, cy - core_r, core_r * 2.0, core_r * 2.0);
        let drew_art = artwork_key
            .filter(|k| !k.is_empty())
            .map(|k| r.draw_rounded_artwork(k, true, core_rect, core_r, 0.92))
            .unwrap_or(false);
        if !drew_art {
            r.fill_radial_glow(
                cx,
                cy,
                core_r,
                core_r,
                Color::rgb(28, 38, 62),
                Color::rgb(12, 16, 28),
            );
            r.stroke_circle(cx, cy, core_r * 0.65, silver.with_alpha(0.28), 1.0);
            r.draw_line(
                cx - core_r * 0.72,
                cy,
                cx + core_r * 0.72,
                cy,
                silver.with_alpha(0.20),
                1.0,
            );
            r.draw_line(
                cx,
                cy - core_r * 0.72,
                cx,
                cy + core_r * 0.72,
                silver.with_alpha(0.20),
                1.0,
            );
            r.fill_circle(cx, cy, 4.0, silver.with_alpha(0.80));
        }
        r.stroke_circle(cx, cy, core_r, silver.with_alpha(0.68), 1.5);

        // Restrained astronomical caption in bottom-right
        let title_str = if track.title.is_empty() {
            "PENDOLO · CHRONOMETER"
        } else {
            &track.title
        };
        r.draw_mono_text(
            &format!("{:.0} BPM", snap.estimated_bpm.round()),
            RectF::new(body.right() - 120.0, body.bottom() - 42.0, 102.0, 16.0),
            11.2,
            600,
            silver.with_alpha(0.75),
            TextAlign::Right,
            true,
        );
        r.draw_text(
            title_str,
            RectF::new(body.right() - 260.0, body.bottom() - 24.0, 242.0, 16.0),
            10.8,
            400,
            silver.with_alpha(0.45),
            TextAlign::Right,
            true,
            false,
        );

        r.pop_clip();
    }

    // ========================================================================
    // Style 8: Folia Lumiere Stage + 3D Diorama Dot Polyhedra (绘光舞台)
    // ========================================================================
    fn draw_folia_lumiere_style(
        &mut self,
        r: &mut D2DRenderer,
        body: RectF,
        _snap: &LiveVisualizerSnapshot,
        artwork_key: Option<&str>,
    ) {
        r.fill_rounded_rect(body, 16.0, Color::rgb(7, 9, 16));
        r.stroke_rounded_rect(body, 16.0, Theme::SEPARATOR, 1.0);
        r.push_clip(body);

        let horizon_y = body.y + body.h * 0.73;
        // Subtle mirror reflection gradient across the lower stage plane
        r.fill_linear_gradient_rect(
            RectF::new(body.x, horizon_y, body.w, body.bottom() - horizon_y),
            0.0,
            body.x,
            horizon_y,
            body.x,
            body.bottom(),
            Color::rgb(16, 22, 38),
            Color::rgb(6, 8, 14),
        );
        r.draw_line(
            body.x,
            horizon_y,
            body.right(),
            horizon_y,
            Color::rgba(190, 215, 255, 0.14),
            1.0,
        );

        // Harmonized 5-beam stage palette derived from cover art or curated theatrical hues
        let beam_colors: [Color; 5] = if let Some(pal) = artwork_key
            .filter(|k| !k.is_empty())
            .and_then(|k| r.get_artwork_palette(k))
        {
            [
                pal[0].lerp(Color::rgb(255, 255, 255), 0.18),
                pal[1].lerp(Color::rgb(255, 255, 255), 0.15),
                pal[2].lerp(Color::rgb(210, 235, 255), 0.25),
                pal[3].lerp(Color::rgb(255, 255, 255), 0.20),
                pal[0].lerp(pal[2], 0.55),
            ]
        } else {
            [
                Color::rgb(98, 206, 255),  // Sub: Ice Cyan
                Color::rgb(172, 132, 255), // Low-Mid: Violet
                Color::rgb(255, 118, 178), // Mid: Rose Magenta
                Color::rgb(255, 198, 112), // Upper-Mid: Warm Amber
                Color::rgb(122, 235, 212), // Treble: Mint Aqua
            ]
        };

        // 5 audio frequency zone energies from inertia_spec_64
        const ZONE_RANGES: [(usize, usize); 5] = [(0, 6), (6, 16), (16, 30), (30, 46), (46, 64)];
        let mut zone_e = [0.0f32; 5];
        for (zi, &(lo, hi)) in ZONE_RANGES.iter().enumerate() {
            let sum: f32 = self.inertia_spec_64[lo..hi].iter().sum();
            let avg = sum / ((hi - lo) as f32);
            zone_e[zi] = avg
                .max(self.eval_ambient_ripple((zi as f32) / 4.0) * 1.4)
                .clamp(0.0, 1.0);
        }

        // 1. Five sweeping volumetric stage light cones anchored at top truss
        let mut beam_floor_x = [0.0f32; 5];
        for k in 0..5usize {
            let kf = k as f32;
            let anchor_x = body.x + body.w * (0.12 + kf * 0.19);
            let anchor_y = body.y - 4.0;
            let energy = zone_e[k];
            let sway = if self.last_reduce_motion {
                0.0
            } else {
                (self.ambient_phase * (0.58 + kf * 0.11) + kf * 1.35).sin() * body.w * 0.13
            };
            let target_x = (anchor_x + sway).clamp(body.x + 24.0, body.right() - 24.0);
            beam_floor_x[k] = target_x;
            let spread_outer = (body.w * (0.068 + 0.055 * energy)).clamp(36.0, 145.0);
            let spread_inner = spread_outer * 0.44;
            let col = beam_colors[k];

            let outer_quad = [
                (anchor_x - 8.0, anchor_y),
                (anchor_x + 8.0, anchor_y),
                (target_x + spread_outer, horizon_y + body.h * 0.10),
                (target_x - spread_outer, horizon_y + body.h * 0.10),
            ];
            r.fill_polygon(&outer_quad, col.with_alpha(0.05 + 0.09 * energy));

            let inner_quad = [
                (anchor_x - 3.5, anchor_y),
                (anchor_x + 3.5, anchor_y),
                (target_x + spread_inner, horizon_y + body.h * 0.06),
                (target_x - spread_inner, horizon_y + body.h * 0.06),
            ];
            r.fill_polygon(&inner_quad, col.with_alpha(0.07 + 0.13 * energy));

            // Glowing top truss lamp & mirror-plane light pool
            r.fill_radial_glow(
                anchor_x,
                body.y + 4.0,
                22.0 + 18.0 * energy,
                14.0 + 10.0 * energy,
                col.lerp(Color::rgb(255, 255, 255), 0.55)
                    .with_alpha(0.32 + 0.40 * energy),
                Color::rgba(0, 0, 0, 0.0),
            );
            r.fill_radial_glow(
                target_x,
                horizon_y + 8.0,
                spread_outer * 0.95,
                18.0 + 12.0 * energy,
                col.with_alpha(0.14 + 0.18 * energy),
                Color::rgba(0, 0, 0, 0.0),
            );
        }

        // 2. Water-mirror concentric elliptical beat ripples on lower stage plane
        for &(nx, ny, rad_norm, alpha) in &self.lumiere_ripples {
            let rx = rad_norm * body.w * 0.45;
            let ry = rx * 0.24;
            let rcx = body.x + nx * body.w;
            let rcy = body.y + ny * body.h;
            for ring in 0..2 {
                let scale = 1.0 - (ring as f32) * 0.34;
                let rr_x = rx * scale;
                let rr_y = ry * scale;
                if rr_x < 4.0 {
                    continue;
                }
                self.scratch_pts_a.clear();
                for s in 0..32 {
                    let a = (s as f32 / 32.0) * TAU;
                    self.scratch_pts_a.push((rcx + rr_x * a.cos(), rcy + rr_y * a.sin()));
                }
                r.draw_polyline(
                    &self.scratch_pts_a,
                    Color::rgba(220, 236, 255, (alpha * (0.42 - ring as f32 * 0.14)).max(0.0)),
                    1.2,
                    true,
                );
            }
        }

        // 3. Ten rotating 3D-projected dot-grid / wireframe polyhedra (folia_diorama aesthetic)
        const CUBE_VERTS: [[f32; 3]; 8] = [
            [-1.0, -1.0, -1.0],
            [1.0, -1.0, -1.0],
            [1.0, 1.0, -1.0],
            [-1.0, 1.0, -1.0],
            [-1.0, -1.0, 1.0],
            [1.0, -1.0, 1.0],
            [1.0, 1.0, 1.0],
            [-1.0, 1.0, 1.0],
        ];
        const CUBE_EDGES: [(usize, usize); 12] = [
            (0, 1),
            (1, 2),
            (2, 3),
            (3, 0),
            (4, 5),
            (5, 6),
            (6, 7),
            (7, 4),
            (0, 4),
            (1, 5),
            (2, 6),
            (3, 7),
        ];
        // Visible-face 4x4 dot lattice templates (2 orthogonal faces for crisp diorama stipple density)
        const DOT_FACES: [([f32; 3], [f32; 3], [f32; 3]); 3] = [
            ([0.0, 0.0, 1.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]),
            ([1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]),
            ([0.0, 1.0, 0.0], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]),
        ];

        for cube in &self.lumiere_cubes {
            let energy = zone_e[cube.zone];
            let bob = if self.last_reduce_motion {
                0.0
            } else {
                (self.ambient_phase * 0.8 + cube.bob_phase).sin() * 8.0 * cube.depth
            };
            let ccx = body.x + cube.nx * body.w;
            let ccy = body.y + cube.ny * body.h + bob;
            let scale = cube.size * (0.88 + 0.24 * energy) * (body.h / 540.0).clamp(0.65, 1.45);

            let (sx, cx_r) = cube.rx.sin_cos();
            let (sy, cy_r) = cube.ry.sin_cos();
            let (sz, cz_r) = cube.rz.sin_cos();

            let project = |p: [f32; 3]| -> (f32, f32, f32) {
                // Rotate X -> Y -> Z
                let y1 = p[1] * cx_r - p[2] * sx;
                let z1 = p[1] * sx + p[2] * cx_r;
                let x2 = p[0] * cy_r + z1 * sy;
                let z2 = -p[0] * sy + z1 * cy_r;
                let x3 = x2 * cz_r - y1 * sz;
                let y3 = x2 * sz + y1 * cz_r;
                let persp = 3.2 / (3.8 - z2 * 0.55);
                (ccx + x3 * scale * persp, ccy + y3 * scale * persp, z2)
            };

            let mut proj_v = [(0.0f32, 0.0f32, 0.0f32); 8];
            let mut front_idx = 0usize;
            for (vi, &v) in CUBE_VERTS.iter().enumerate() {
                proj_v[vi] = project(v);
                if proj_v[vi].2 > proj_v[front_idx].2 {
                    front_idx = vi;
                }
            }

            // Luminous diorama aura hugging the frontmost corner (signature folia_diorama bloom!)
            let (fx, fy, _) = proj_v[front_idx];
            let cube_tint = beam_colors[cube.zone].lerp(Color::rgb(235, 244, 255), 0.72);
            r.fill_radial_glow(
                fx,
                fy,
                scale * 0.95,
                scale * 0.95,
                cube_tint.with_alpha((0.28 + 0.28 * energy) * cube.depth),
                Color::rgba(0, 0, 0, 0.0),
            );

            // Delicate wireframe edges
            let edge_col = cube_tint.with_alpha((0.14 + 0.14 * energy) * cube.depth);
            for &(a, b) in &CUBE_EDGES {
                r.draw_line(proj_v[a].0, proj_v[a].1, proj_v[b].0, proj_v[b].1, edge_col, 0.9);
            }

            // Crisp 4x4 stippled dot grids across 3 principal cube faces
            let dot_r = (0.85 + 0.55 * cube.depth).clamp(0.8, 1.5);
            for &(nrm, u_ax, v_ax) in &DOT_FACES {
                for iu in 0..4 {
                    let fu = -0.82 + (iu as f32) * (1.64 / 3.0);
                    for iv in 0..4 {
                        let fv = -0.82 + (iv as f32) * (1.64 / 3.0);
                        let pt = [
                            nrm[0] + u_ax[0] * fu + v_ax[0] * fv,
                            nrm[1] + u_ax[1] * fu + v_ax[1] * fv,
                            nrm[2] + u_ax[2] * fu + v_ax[2] * fv,
                        ];
                        let (px, py, pz) = project(pt);
                        let depth_a = ((pz + 1.5) / 3.0).clamp(0.22, 1.0);
                        r.fill_circle(
                            px,
                            py,
                            dot_r,
                            Color::rgba(235, 244, 255, (depth_a * (0.45 + 0.40 * energy) * cube.depth).min(0.92)),
                        );
                    }
                }
            }
        }

        // 4. 48 glowing dust motes catching the volumetric light cones
        for mote in &self.lumiere_motes {
            let mx = body.x + mote.nx * body.w;
            let my = body.y + mote.ny * body.h;
            let mut beam_boost = 0.0f32;
            for (k, &fx) in beam_floor_x.iter().enumerate() {
                let d = ((mx - fx).abs() / (body.w * 0.12)).clamp(0.0, 1.0);
                beam_boost = beam_boost.max((1.0 - d) * (0.4 + 0.6 * zone_e[k]));
            }
            let alpha = (0.14 + beam_boost * 0.65).clamp(0.10, 0.82);
            r.fill_circle(mx, my, mote.size, Color::rgba(236, 244, 255, alpha));
        }

        r.pop_clip();
    }
}

/// Draws a precision involute-style toothed horology gear using closed Direct2D polylines,
/// radial spokes, inner hub ring, and axle jewel.
#[allow(clippy::too_many_arguments)]
fn draw_clockwork_gear(
    r: &mut D2DRenderer,
    pts: &mut Vec<(f32, f32)>,
    cx: f32,
    cy: f32,
    pitch_r: f32,
    teeth: usize,
    angle: f32,
    spokes: usize,
    color: Color,
    stroke_w: f32,
) {
    let n = teeth.max(8);
    let tooth_h = (pitch_r * 0.095).clamp(3.2, 11.0);
    let r_root = pitch_r - tooth_h * 0.45;
    let r_tip = pitch_r + tooth_h * 0.55;
    let step = TAU / (n as f32);

    pts.clear();
    pts.reserve(n * 4);
    for i in 0..n {
        let a0 = angle + (i as f32) * step;
        let a1 = a0 + step * 0.18;
        let a2 = a0 + step * 0.48;
        let a3 = a0 + step * 0.66;
        pts.push((cx + r_root * a0.cos(), cy + r_root * a0.sin()));
        pts.push((cx + r_tip * a1.cos(), cy + r_tip * a1.sin()));
        pts.push((cx + r_tip * a2.cos(), cy + r_tip * a2.sin()));
        pts.push((cx + r_root * a3.cos(), cy + r_root * a3.sin()));
    }
    r.draw_polyline(pts, color, stroke_w, true);

    let rim_inner = r_root * 0.84;
    let hub_r = (pitch_r * 0.22).clamp(4.0, 24.0);
    r.stroke_circle(cx, cy, rim_inner, color.with_alpha(color.a * 0.72), stroke_w * 0.85);
    if spokes > 0 && rim_inner > hub_r + 4.0 {
        r.stroke_circle(cx, cy, hub_r, color.with_alpha(color.a * 0.85), stroke_w * 0.85);
        for s in 0..spokes {
            let a = angle + (s as f32 / spokes as f32) * TAU;
            let (sa, ca) = a.sin_cos();
            r.draw_line(
                cx + hub_r * ca,
                cy + hub_r * sa,
                cx + rim_inner * ca,
                cy + rim_inner * sa,
                color.with_alpha(color.a * 0.68),
                stroke_w * 0.85,
            );
        }
        r.fill_circle(cx, cy, (hub_r * 0.28).clamp(1.8, 3.6), color);
    }
}

/// Multi-stop luminescent color ramp for the 3D Matrix Core:
/// Dark Slate -> Deep Violet -> Electric Amethyst -> Neon Orchid -> Sakura Pink -> Peach-Coral -> Molten Gold
fn matrix_core_heat_color(t: f32) -> Color {
    const STOPS: &[(f32, Color)] = &[
        (0.00, Color::rgb(26, 23, 43)),
        (0.16, Color::rgb(58, 30, 104)),
        (0.36, Color::rgb(120, 46, 222)),
        (0.56, Color::rgb(208, 74, 246)),
        (0.75, Color::rgb(255, 138, 198)),
        (0.90, Color::rgb(255, 186, 132)),
        (1.00, Color::rgb(255, 228, 142)),
    ];
    let x = t.clamp(0.0, 1.0);
    for i in 0..(STOPS.len() - 1) {
        let (p0, c0) = STOPS[i];
        let (p1, c1) = STOPS[i + 1];
        if x >= p0 && x <= p1 {
            let u = (x - p0) / (p1 - p0).max(1e-5);
            return c0.lerp(c1, u);
        }
    }
    STOPS[STOPS.len() - 1].1
}

fn fmt_viz_mmss(sec: f64) -> String {
    let s = sec.max(0.0).floor() as u64;
    format!("{}:{:02}", s / 60, s % 60)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn viz_style_serde_backward_compatibility() {
        // Legacy serialized names migrate cleanly to their modern replacements
        assert_eq!(
            serde_json::from_str::<VizStyle>("\"WinXpRetro\"").expect("legacy WinXpRetro"),
            VizStyle::WmpBarsWaves
        );
        assert_eq!(
            serde_json::from_str::<VizStyle>("\"SilkAurora\"").expect("legacy SilkAurora"),
            VizStyle::CloudyBackdrop
        );
        assert_eq!(
            serde_json::from_str::<VizStyle>("\"SoundfieldLab\"").expect("SoundfieldLab"),
            VizStyle::SoundfieldLab
        );
        assert_eq!(
            serde_json::from_str::<VizStyle>("\"AudioLink\"").expect("AudioLink"),
            VizStyle::AudioLink
        );
        // Any unknown future or corrupt style name falls back gracefully without failing settings load
        assert_eq!(
            serde_json::from_str::<VizStyle>("\"NonExistentFutureStyle\"").expect("unknown fallback"),
            VizStyle::AudioInspector
        );

        // All 11 canonical variants round-trip cleanly and have distinct labels
        assert_eq!(VizStyle::ALL.len(), 11);
        let mut seen_labels = std::collections::HashSet::new();
        for &st in &VizStyle::ALL {
            let json = serde_json::to_string(&st).expect("serialize VizStyle");
            let parsed: VizStyle = serde_json::from_str(&json).expect("deserialize VizStyle");
            assert_eq!(parsed, st);
            assert!(!st.label().is_empty());
            assert!(
                seen_labels.insert(st.label()),
                "duplicate VizStyle label: {}",
                st.label()
            );
        }
    }

    #[test]
    fn soundstage_phosphor_fades_continuously_while_playing_and_stopping() {
        let mut viz = VisualizerState::default();
        viz.style = VizStyle::AudioInspector;
        assert_eq!(viz.soundstage_surface.w, 640);
        assert_eq!(viz.soundstage_surface.h, 384);
        let dt = 1.0 / 60.0;

        // Verify sub-pixel 2x2 bilinear pinpoint splatting (a single sample lights at most 4 pixels, zero 3x3 halo)
        let mut single_pt = SoundstagePhosphorSurface::new();
        single_pt.splat_points(&[[0.75, 0.25, 2.0]], 1.28, true);
        assert!(
            (1..=4).contains(&single_pt.lit_pixels),
            "single pinpoint splat must illuminate 1..=4 bilinear pixels, got {}",
            single_pt.lit_pixels
        );

        // Frame 1: audio_seq = 1, strongly panned LEFT ([0.85, 0.0, 0.0]) -> sx < 0
        let mut snap_left = LiveVisualizerSnapshot {
            active_signal: true,
            audio_seq: 1,
            agc_gain: 1.5,
            soundstage_band_pts: vec![[0.85, 0.0, 0.0]; 32],
            ..LiveVisualizerSnapshot::default()
        };
        snap_left.spectrum_l_64.fill(0.5);
        viz.step_active(&snap_left, dt, false);
        let left_e1 = viz.soundstage_surface.region_max_energy(-1.0, -0.15);
        let right_e1 = viz.soundstage_surface.region_max_energy(0.15, 1.0);
        assert!(left_e1 > 0.25, "left pan must ignite left phosphor region: {left_e1}");
        assert!(right_e1 < 1e-4, "right region must be dark on pure left signal: {right_e1}");

        // Frame 2: SAME audio_seq = 1 (high-refresh UI frame without new audio batch)
        // Must NOT re-inject duplicates; left region must decay smoothly with (-7.8 * dt).exp()!
        viz.step_active(&snap_left, dt, false);
        let left_e2 = viz.soundstage_surface.region_max_energy(-1.0, -0.15);
        let expected_ratio = (-7.8 * dt).exp();
        assert!(
            left_e2 < left_e1 && (left_e2 / left_e1 - expected_ratio).abs() < 0.015,
            "duplicate audio_seq frame must smoothly decay at exp(-7.8*dt): e1={left_e1}, e2={left_e2}"
        );

        // Frame 3: NEW audio_seq = 2, strongly panned RIGHT ([0.0, 0.85, 3.0]) -> sx > 0
        // Old left coordinate continues fading smoothly WHILE new right coordinate glows!
        let mut snap_right = LiveVisualizerSnapshot {
            active_signal: true,
            audio_seq: 2,
            agc_gain: 1.5,
            soundstage_band_pts: vec![[0.0, 0.85, 3.0]; 32],
            ..LiveVisualizerSnapshot::default()
        };
        snap_right.spectrum_r_64.fill(0.5);
        viz.step_active(&snap_right, dt, false);
        let left_e3 = viz.soundstage_surface.region_max_energy(-1.0, -0.15);
        let right_e3 = viz.soundstage_surface.region_max_energy(0.15, 1.0);
        assert!(
            left_e3 < left_e2 && left_e3 > 0.05,
            "old left phosphor must keep fading during active playback of new right audio: e2={left_e2}, e3={left_e3}"
        );
        assert!(
            right_e3 > 0.25,
            "new right pan must ignite right phosphor region: {right_e3}"
        );

        // Silence frames: max_energy decays monotonically to exact 0.0 (faster ~89ms half-life)
        let silent = LiveVisualizerSnapshot::default();
        let mut prev_max = viz.soundstage_max_energy();
        for _ in 0..160 {
            viz.step_active(&silent, dt, false);
            let cur = viz.soundstage_max_energy();
            assert!(
                cur <= prev_max + 1e-6,
                "phosphor energy must decay monotonically on silence: prev={prev_max}, cur={cur}"
            );
            prev_max = cur;
        }
        assert_eq!(
            viz.soundstage_max_energy(),
            0.0,
            "phosphor surface must converge cleanly to 0.0 after silence"
        );
    }

    #[test]
    fn soundfield_lab_instruments_compute_band_metrics_360_lissajous_and_pan_waterfall() {
        let mut viz = VisualizerState::default();
        viz.style = VizStyle::SoundfieldLab;
        let dt = 1.0 / 60.0;

        // Build deterministic multi-band stereo test points:
        // Band 0: pure mono in-phase (+1.0 correlation, ~0% width)
        // Band 1: negative mid (-L, -R) -> must illuminate lower half of unfolded 360-degree Lissajous!
        // Band 2: pure right channel (+1.0 balance)
        // Band 4: pure antiphase (+L, -R) -> (-1.0 correlation, 100% width)
        let mut pts = Vec::new();
        for _ in 0..24 {
            pts.push([0.62, 0.62, 0.0]);
            pts.push([-0.58, -0.52, 1.0]);
            pts.push([0.0, 0.65, 2.0]);
            pts.push([0.55, 0.25, 3.0]);
            pts.push([0.62, -0.62, 4.0]);
        }

        let mut snap = LiveVisualizerSnapshot {
            active_signal: true,
            audio_seq: 1,
            agc_gain: 1.4,
            soundstage_band_pts: pts,
            ..LiveVisualizerSnapshot::default()
        };
        for i in 0..64 {
            snap.spectrum_l_64[i] = 0.35;
            snap.spectrum_r_64[i] = 0.65;
        }

        for f in 1..=25 {
            snap.audio_seq = f;
            viz.step_active(&snap, dt, false);
        }

        let (corr, width, bal) = viz.soundfield_band_metrics();
        assert!(
            corr[0] > 0.85 && width[0] < 10.0,
            "Band 0 in-phase mono expected corr>0.85 width<10%, got corr={} width={}",
            corr[0],
            width[0]
        );
        assert!(
            corr[4] < -0.85 && width[4] > 85.0,
            "Band 4 antiphase expected corr<-0.85 width>85%, got corr={} width={}",
            corr[4],
            width[4]
        );
        assert!(
            bal[2] > 0.80,
            "Band 2 pure right expected balance>0.80, got {}",
            bal[2]
        );

        let (liss_e, liss_lit) = viz.soundfield_lissajous_stats();
        let lower_e = viz.soundfield_lab.lissajous.lower_half_max_energy();
        assert!(
            liss_e > 0.25 && liss_lit > 4 && lower_e > 0.20,
            "360-degree Lissajous must illuminate lower quadrants on negative-mid audio: e={liss_e}, lit={liss_lit}, lower={lower_e}"
        );

        let wf_lit = viz.soundfield_pan_waterfall_non_zero();
        assert!(
            wf_lit > 20,
            "Pan waterfall must record azimuth history pixels: wf_lit={wf_lit}"
        );

        // Continuous fade to exact 0.0 on silence for 360-degree Lissajous
        let silent = LiveVisualizerSnapshot::default();
        let mut prev = liss_e;
        for _ in 0..160 {
            viz.step_active(&silent, dt, false);
            let (cur, _) = viz.soundfield_lissajous_stats();
            assert!(cur <= prev + 1e-6);
            prev = cur;
        }
        assert_eq!(viz.soundfield_lissajous_stats().0, 0.0);

        // Verify AudioLink demo cycling action
        assert_eq!(viz.audiolink_demo(), AudioLinkDemo::PulseTunnel);
        assert!(viz.apply_local_action(&VizHitAction::CycleAudioLinkDemo));
        assert_eq!(viz.audiolink_demo(), AudioLinkDemo::ChronoTerrain);
        assert!(viz.apply_local_action(&VizHitAction::CycleAudioLinkDemo));
        assert_eq!(viz.audiolink_demo(), AudioLinkDemo::ColorChordMatrix);
        assert!(viz.apply_local_action(&VizHitAction::CycleAudioLinkDemo));
        assert_eq!(viz.audiolink_demo(), AudioLinkDemo::PulseTunnel);
    }

    #[test]
    fn all_eleven_styles_render_offscreen_zero_d2d_errors() {
        use windows::core::{w, PCWSTR};
        use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
        use windows::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED};
        use windows::Win32::System::LibraryLoader::GetModuleHandleW;
        use windows::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DefWindowProcW, DestroyWindow, RegisterClassW, CS_HREDRAW, CS_VREDRAW,
            WNDCLASSW, WS_EX_NOREDIRECTIONBITMAP, WS_POPUP,
        };

        unsafe extern "system" fn offscreen_wnd_proc(
            h: HWND,
            m: u32,
            w: WPARAM,
            l: LPARAM,
        ) -> LRESULT {
            DefWindowProcW(h, m, w, l)
        }

        let (width, height) = (1280u32, 720u32);
        let hwnd = unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            let hinst: HINSTANCE = GetModuleHandleW(None).unwrap_or_default().into();
            let cls = w!("AMLightAllElevenVizOffscreenTestHost");
            let wc = WNDCLASSW {
                style: CS_HREDRAW | CS_VREDRAW,
                lpfnWndProc: Some(offscreen_wnd_proc),
                hInstance: hinst,
                lpszClassName: cls,
                ..Default::default()
            };
            let _ = RegisterClassW(&wc);
            CreateWindowExW(
                WS_EX_NOREDIRECTIONBITMAP,
                cls,
                PCWSTR(w!("AM Light All Eleven Viz Offscreen Test").as_ptr()),
                WS_POPUP,
                0,
                0,
                width as i32,
                height as i32,
                None,
                None,
                Some(hinst),
                None,
            )
            .expect("CreateWindowExW offscreen host")
        };

        let mut renderer =
            D2DRenderer::new(hwnd, width, height, 1.0).expect("D2DRenderer::new offscreen");
        let mut viz = VisualizerState::default();
        let track = VizTrackMeta {
            active: true,
            status: "Playing".to_string(),
            title: "Starlight Symphony".to_string(),
            artist: "AM Light Ensemble".to_string(),
            position_sec: 42.0,
            duration_sec: 215.0,
        };
        let prefs = AudioPrefs::default();
        let devices: Vec<AudioOutputDevice> = Vec::new();
        let area = RectF::new(0.0, 0.0, width as f32, height as f32);

        let mut snap = LiveVisualizerSnapshot {
            active_signal: true,
            audio_seq: 1,
            agc_gain: 1.8,
            rms_db: -15.0,
            peak_db_l: -9.5,
            peak_db_r: -10.2,
            lufs_momentary: -14.2,
            stereo_balance: 0.12,
            dynamic_range_db: 9.4,
            phase_correlation: 0.78,
            stereo_width_pct: 64.0,
            bass_energy: 0.72,
            mid_energy: 0.64,
            high_energy: 0.55,
            beat_pulse: 0.85,
            beat_phase: 0.12,
            beat_triggered: true,
            estimated_bpm: 126.0,
            cutoff_hz: 22_050.0,
            analyzed_frames: 32,
            confidence_pct: 96,
            tier_code: "lossless_cd".to_string(),
            verdict_title: "真无损 CD 音质".to_string(),
            detected_bit_grid: "24-bit".to_string(),
            estimated_bitrate: "~980 kbps".to_string(),
            ..LiveVisualizerSnapshot::default()
        };
        for i in 0..32 {
            snap.spectrum_32[i] = 0.25 + 0.65 * ((i as f32 * 0.31).sin().abs());
            snap.peaks_32[i] = (snap.spectrum_32[i] + 0.08).min(1.0);
        }
        for i in 0..64 {
            let v = 0.22 + 0.68 * ((i as f32 * 0.21).cos().abs());
            snap.spectrum_64[i] = v;
            snap.spectrum_l_64[i] = v;
            snap.spectrum_r_64[i] = (v * 0.92).clamp(0.0, 1.0);
            snap.peaks_64[i] = (v + 0.06).min(1.0);
            snap.peaks_l_64[i] = (v + 0.06).min(1.0);
            snap.peaks_r_64[i] = (v + 0.05).min(1.0);
        }
        for i in 0..120 {
            snap.radial_120[i] = 0.20 + 0.72 * ((i as f32 * 0.14).sin().abs());
        }
        snap.wave_l = (0..192).map(|i| ((i as f32) * 0.18).sin() * 0.72).collect();
        snap.wave_r = (0..192).map(|i| ((i as f32) * 0.18).cos() * 0.68).collect();
        snap.soundstage_lr = (0..192).map(|i| [snap.wave_l[i], snap.wave_r[i]]).collect();
        snap.soundstage_band_pts = (0..120)
            .map(|i| [snap.wave_l[i], snap.wave_r[i], (i % 5) as f32])
            .collect();

        // Render every single one of the 11 styles (wide >= 1040px single-row layout)
        for &st in &VizStyle::ALL {
            viz.style = st;
            snap.audio_seq += 1;
            for _ in 0..4 {
                viz.step_active(&snap, 1.0 / 60.0, false);
            }
            renderer.begin_draw(Color::rgb(12, 12, 16));
            viz.draw(
                &mut renderer,
                area,
                &snap,
                &track,
                None,
                None,
                &prefs,
                &devices,
                None,
                60.0,
                true,
                "VSync",
                false,
                (640.0, 360.0),
                false,
                false,
            );
            renderer.end_draw_and_present(false);
            let style_pills = viz
                .hit_zones
                .iter()
                .filter(|hz| matches!(hz.action, VizHitAction::SelectStyle(_)))
                .count();
            assert_eq!(style_pills, 11, "wide switcher must expose all 11 style pills for {st:?}");
            assert_eq!(
                renderer.total_d2d_end_draw_errors(),
                0,
                "style {st:?} produced D2D EndDraw errors"
            );
        }

        // Cycle all sub-presets: SoundfieldLab multicolor, AudioLink 3 demos, Reactor RBMK, WMP Bars, WMP Alchemy, Cloudy Backdrop
        viz.style = VizStyle::SoundfieldLab;
        viz.apply_local_action(&VizHitAction::ToggleSoundstageColorMode);
        snap.audio_seq += 1;
        viz.step_active(&snap, 1.0 / 60.0, false);
        renderer.begin_draw(Color::rgb(12, 12, 16));
        viz.draw(&mut renderer, area, &snap, &track, None, None, &prefs, &devices, None, 60.0, true, "VSync", false, (0.0, 0.0), false, false);
        renderer.end_draw_and_present(false);

        viz.style = VizStyle::AudioLink;
        for _ in 0..AudioLinkDemo::ALL.len() {
            viz.apply_local_action(&VizHitAction::CycleAudioLinkDemo);
            viz.step_active(&snap, 1.0 / 60.0, false);
            renderer.begin_draw(Color::rgb(12, 12, 16));
            viz.draw(&mut renderer, area, &snap, &track, None, None, &prefs, &devices, None, 60.0, true, "VSync", false, (640.0, 360.0), false, false);
            renderer.end_draw_and_present(false);
        }

        viz.style = VizStyle::ChernobylRods;
        viz.apply_local_action(&VizHitAction::ToggleReactorSubStyle);
        viz.step_active(&snap, 1.0 / 60.0, false);
        renderer.begin_draw(Color::rgb(12, 12, 16));
        viz.draw(&mut renderer, area, &snap, &track, None, None, &prefs, &devices, None, 60.0, true, "VSync", false, (0.0, 0.0), false, false);
        renderer.end_draw_and_present(false);

        viz.style = VizStyle::WmpBarsWaves;
        for _ in 0..WmpBarsPreset::ALL.len() {
            viz.apply_local_action(&VizHitAction::CycleWmpBarsPreset);
            viz.step_active(&snap, 1.0 / 30.0, false);
            renderer.begin_draw(Color::rgb(12, 12, 16));
            viz.draw(&mut renderer, area, &snap, &track, None, None, &prefs, &devices, None, 60.0, true, "VSync", false, (0.0, 0.0), false, false);
            renderer.end_draw_and_present(false);
        }

        viz.style = VizStyle::WmpAlchemy;
        for _ in 0..WmpAlchemyPreset::ALL.len() {
            viz.apply_local_action(&VizHitAction::CycleWmpAlchemyPreset);
            viz.step_active(&snap, 1.0 / 30.0, false);
            renderer.begin_draw(Color::rgb(12, 12, 16));
            viz.draw(&mut renderer, area, &snap, &track, None, None, &prefs, &devices, None, 60.0, true, "VSync", false, (0.0, 0.0), false, false);
            renderer.end_draw_and_present(false);
        }

        viz.style = VizStyle::CloudyBackdrop;
        for _ in 0..CloudyBackdropPreset::ALL.len() {
            viz.apply_local_action(&VizHitAction::CycleCloudyBackdropPreset);
            viz.step_active(&snap, 1.0 / 60.0, false);
            renderer.begin_draw(Color::rgb(12, 12, 16));
            viz.draw(&mut renderer, area, &snap, &track, None, None, &prefs, &devices, None, 60.0, true, "VSync", false, (512.0, 320.0), false, false);
            renderer.end_draw_and_present(false);
        }

        // Verify narrow (< 1040px) balanced 6+5 2-row responsive switcher layout exposes all 11 style pills
        let narrow_area = RectF::new(0.0, 0.0, 860.0, 560.0);
        renderer.begin_draw(Color::rgb(12, 12, 16));
        viz.draw(&mut renderer, narrow_area, &snap, &track, None, None, &prefs, &devices, None, 60.0, true, "VSync", false, (0.0, 0.0), false, false);
        renderer.end_draw_and_present(false);
        let style_pills = viz
            .hit_zones
            .iter()
            .filter(|hz| matches!(hz.action, VizHitAction::SelectStyle(_)))
            .count();
        assert_eq!(style_pills, 11, "narrow 2-row switcher must expose all 11 style pills");

        assert_eq!(
            renderer.total_d2d_end_draw_errors(),
            0,
            "all 11 styles and sub-presets must produce 0 D2D EndDraw errors"
        );

        drop(renderer);
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
    }

    #[test]
    fn silent_ambient_motion_evolves_smoothly_across_180_frames_without_discontinuity() {
        let mut viz = VisualizerState::default();
        let silent = LiveVisualizerSnapshot::default();
        let dt = 1.0 / 60.0;

        let mut prev_amb_phase = viz.ambient_phase();
        let mut prev_silk_phase = viz.silk_phase();
        let mut prev_blend = viz.ambient_blend();
        let mut prev_ripple = viz.eval_ambient_ripple(0.5);
        let (mut prev_rot, mut prev_scale, mut prev_p0) = viz.osu_motion_snapshot();

        let mut min_ripple_after_warmup = f32::INFINITY;
        let mut max_ripple_after_warmup = 0.0f32;
        let mut particle_advances = 0usize;

        for frame in 1..=180 {
            viz.step(&silent, dt, false);

            let amb_phase = viz.ambient_phase();
            let silk_phase = viz.silk_phase();
            let blend = viz.ambient_blend();
            let (rot, scale, p0) = viz.osu_motion_snapshot();
            let (ib, im, ih, ibp) = viz.inertia_energies();

            assert!(amb_phase.is_finite() && silk_phase.is_finite() && blend.is_finite());
            assert!(rot.is_finite() && scale.is_finite() && p0.is_finite());
            assert!(ib.is_finite() && im.is_finite() && ih.is_finite() && ibp.is_finite());

            let d_amb = amb_phase - prev_amb_phase;
            let d_silk = silk_phase - prev_silk_phase;
            assert!(
                d_amb > 0.005 && d_amb < 0.04,
                "frame {frame}: ambient_phase step out of smooth range: {d_amb}"
            );
            assert!(
                d_silk > 0.008 && d_silk < 0.05,
                "frame {frame}: silk_phase step out of smooth range: {d_silk}"
            );

            let d_blend = blend - prev_blend;
            assert!(
                d_blend >= -1e-6 && d_blend <= 0.03,
                "frame {frame}: ambient_blend discontinuity: prev={prev_blend}, cur={blend}"
            );

            for &u in &[0.0f32, 0.25, 0.5, 0.75, 1.0] {
                let rv = viz.eval_ambient_ripple(u);
                assert!(rv.is_finite() && (0.0..=0.15).contains(&rv));
            }
            let r_mid = viz.eval_ambient_ripple(0.5);
            assert!(
                (r_mid - prev_ripple).abs() <= 0.01,
                "frame {frame}: ripple step jump: prev={prev_ripple}, cur={r_mid}"
            );
            if frame >= 60 {
                min_ripple_after_warmup = min_ripple_after_warmup.min(r_mid);
                max_ripple_after_warmup = max_ripple_after_warmup.max(r_mid);
            }

            let d_rot = (rot - prev_rot).rem_euclid(TAU);
            assert!(d_rot > 0.0005 && d_rot < 0.02, "frame {frame}: rot jump {d_rot}");
            assert!(
                (scale - prev_scale).abs() < 0.015,
                "frame {frame}: emblem scale jump: prev={prev_scale}, cur={scale}"
            );
            let d_p0 = (p0 - prev_p0).rem_euclid(1.0);
            if d_p0 > 0.0005 {
                particle_advances += 1;
            }

            prev_amb_phase = amb_phase;
            prev_silk_phase = silk_phase;
            prev_blend = blend;
            prev_ripple = r_mid;
            prev_rot = rot;
            prev_scale = scale;
            prev_p0 = p0;
        }

        assert!(
            viz.ambient_blend() > 0.85,
            "ambient_blend should smoothly approach 1.0 after 3s silence: {}",
            viz.ambient_blend()
        );
        assert!(
            max_ripple_after_warmup > 0.03
                && max_ripple_after_warmup > min_ripple_after_warmup + 0.005,
            "ambient ripple must actively breathe over 180 silent frames: min={min_ripple_after_warmup}, max={max_ripple_after_warmup}"
        );
        assert_eq!(
            particle_advances, 180,
            "particles must drift on every single silent frame without stalling"
        );

        for &st in &VizStyle::ALL {
            viz.style = st;
            assert!(
                viz.wants_ambient_frame(false),
                "style {st:?} must report wants_ambient_frame(false) == true"
            );
            assert!(
                !viz.wants_ambient_frame(true),
                "style {st:?} must respect reduce_motion == true"
            );
            assert!(
                !viz.has_settling_motion(),
                "style {st:?} must report has_settling_motion() == false during pure silence"
            );
        }
    }

    #[test]
    fn audio_to_silence_transition_has_smooth_exponential_inertia_no_instant_drop() {
        let mut viz = VisualizerState::default();
        let mut loud = LiveVisualizerSnapshot {
            active_signal: true,
            audio_seq: 1,
            rms_db: -14.0,
            peak_db_l: -9.0,
            peak_db_r: -9.0,
            bass_energy: 0.85,
            mid_energy: 0.72,
            high_energy: 0.60,
            beat_pulse: 0.90,
            beat_triggered: true,
            estimated_bpm: 128.0,
            ..LiveVisualizerSnapshot::default()
        };
        loud.spectrum_64.fill(0.75);
        loud.spectrum_l_64.fill(0.75);
        loud.spectrum_r_64.fill(0.75);
        loud.spectrum_32.fill(0.75);
        loud.radial_120.fill(0.75);
        loud.wave_l = (0..128).map(|i| ((i as f32) * 0.25).sin() * 0.7).collect();
        loud.wave_r = (0..128).map(|i| ((i as f32) * 0.25).cos() * 0.7).collect();
        loud.soundstage_lr = (0..128).map(|i| [loud.wave_l[i], loud.wave_r[i]]).collect();

        let dt = 1.0 / 60.0;
        for f in 0..30 {
            loud.audio_seq = (f + 1) as u64;
            viz.step(&loud, dt, false);
        }
        let (bass_before, mid_before, high_before, beat_before) = viz.inertia_energies();
        let (_, lvl_l_before, _) = viz.soundstage_stats();
        assert!(bass_before > 0.75 && mid_before > 0.65 && high_before > 0.50);
        assert!(lvl_l_before > 0.65);

        let silent = LiveVisualizerSnapshot::default();
        let mut prev_silk = viz.silk_phase();
        let mut prev_bass = bass_before;

        viz.step(&silent, dt, false);
        for &st in &VizStyle::ALL {
            viz.style = st;
            assert!(
                viz.has_settling_motion(),
                "style {st:?} must report has_settling_motion() == true immediately after audio stops"
            );
        }
        let (bass_f1, mid_f1, high_f1, beat_f1) = viz.inertia_energies();
        assert!(
            bass_f1 > bass_before * 0.92
                && mid_f1 > mid_before * 0.92
                && high_f1 > high_before * 0.92
                && beat_f1 > beat_before * 0.92,
            "frame 1 of silence must not snap energies down: before=({bass_before},{mid_before},{high_before}), f1=({bass_f1},{mid_f1},{high_f1})"
        );

        for frame in 2..=120 {
            viz.step(&silent, dt, false);
            let (b, _, _, _) = viz.inertia_energies();
            let sp = viz.silk_phase();
            assert!(
                sp > prev_silk,
                "frame {frame}: silk_phase must never jump backward during decay: prev={prev_silk}, cur={sp}"
            );
            assert!(
                b <= prev_bass + 1e-6 && (prev_bass - b) <= 0.04,
                "frame {frame}: bass inertia discontinuity: prev={prev_bass}, cur={b}"
            );
            if frame == 30 {
                assert!(
                    b > bass_before * 0.40 && b < bass_before * 0.75,
                    "at 0.5s bass should be mid-decay: b={b}, before={bass_before}"
                );
            }
            if frame == 90 {
                assert!(
                    b > bass_before * 0.08 && b < bass_before * 0.35,
                    "at 1.5s bass should still have smooth inertia tail: b={b}, before={bass_before}"
                );
                assert!(
                    viz.ambient_blend() > 0.55,
                    "ambient_blend should smoothly crossfade in by 1.5s: {}",
                    viz.ambient_blend()
                );
            }
            prev_silk = sp;
            prev_bass = b;
        }
    }

    #[test]
    fn reduce_motion_and_non_finite_inputs_stay_clean() {
        let mut viz = VisualizerState::default();
        let silent = LiveVisualizerSnapshot::default();
        for _ in 0..60 {
            viz.step(&silent, 1.0 / 60.0, true);
        }
        assert_eq!(viz.ambient_phase(), 0.0);
        assert_eq!(viz.silk_phase(), 0.0);
        assert_eq!(viz.ambient_blend(), 0.0);
        assert_eq!(viz.eval_ambient_ripple(0.5), 0.0);
        assert!(!viz.wants_ambient_frame(true));

        let mut bad = LiveVisualizerSnapshot {
            active_signal: true,
            audio_seq: 1,
            agc_gain: f32::NAN,
            rms_db: f32::NAN,
            peak_db_l: f32::INFINITY,
            peak_db_r: f32::NEG_INFINITY,
            lufs_momentary: f32::NAN,
            stereo_balance: f32::INFINITY,
            bass_energy: f32::NAN,
            mid_energy: f32::INFINITY,
            high_energy: f32::NEG_INFINITY,
            beat_pulse: f32::NAN,
            estimated_bpm: f32::NAN,
            beat_phase: f32::NAN,
            ..LiveVisualizerSnapshot::default()
        };
        bad.spectrum_64[0] = f32::NAN;
        bad.spectrum_l_64[0] = f32::NAN;
        bad.spectrum_r_64[0] = f32::INFINITY;
        bad.spectrum_32[0] = f32::INFINITY;
        bad.radial_120[0] = f32::NEG_INFINITY;
        bad.wave_l = vec![f32::NAN; 32];
        bad.wave_r = vec![f32::INFINITY; 32];
        for _ in 0..10 {
            viz.step(&bad, f32::NAN, false);
        }
        assert!(viz.ambient_phase().is_finite());
        assert!(viz.silk_phase().is_finite());
        assert!(viz.ambient_blend().is_finite());
        let (b, m, h, bp) = viz.inertia_energies();
        assert!(b.is_finite() && m.is_finite() && h.is_finite() && bp.is_finite());
        let (rot, scale, p0) = viz.osu_motion_snapshot();
        assert!(rot.is_finite() && scale.is_finite() && p0.is_finite());
    }
}
