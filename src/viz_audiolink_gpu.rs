#![cfg(target_os = "windows")]

//! Native Direct3D 11 HLSL AudioLink GPU bus and visualizer engine inspired by
//! `llealloo/audiolink`.
//!
//! Streams a live `128 x 16` `RGBA32F` dynamic texture (`_AudioTexture`) containing
//! 4-band derivative/fluctuation 128-frame delay histories, 128-bin logarithmic DFT, triggered
//! stereo waveform, Chronotensity phase clocks, Theme Colors, and a ColorChord harmonic strip
//! into seven distinct HLSL pixel shaders executing inside an isolated `ID3DDeviceContextState`.

use crate::theme::Color;
use std::ffi::c_void;
use windows::core::{Interface, HRESULT, PCSTR, PCWSTR};
use windows::Win32::Foundation::{HMODULE, RECT};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_PIXEL_FORMAT,
};
use windows::Win32::Graphics::Direct2D::{
    ID2D1Bitmap1, ID2D1DeviceContext, D2D1_BITMAP_OPTIONS_NONE, D2D1_BITMAP_PROPERTIES1,
};
use windows::Win32::Graphics::Direct3D::{
    ID3DBlob, D3D_FEATURE_LEVEL_11_0, D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST,
};
use windows::Win32::Graphics::Direct3D11::{
    ID3D11BlendState, ID3D11Buffer, ID3D11Device, ID3D11Device1, ID3D11DeviceContext,
    ID3D11DeviceContext1, ID3D11PixelShader, ID3D11RasterizerState, ID3D11RenderTargetView,
    ID3D11ShaderResourceView, ID3D11Texture2D, ID3D11VertexShader, ID3DDeviceContextState,
    D3D11_BIND_CONSTANT_BUFFER, D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE,
    D3D11_BLEND_DESC, D3D11_BUFFER_DESC, D3D11_COLOR_WRITE_ENABLE_ALL, D3D11_CPU_ACCESS_WRITE,
    D3D11_CULL_NONE, D3D11_FILL_SOLID, D3D11_MAPPED_SUBRESOURCE, D3D11_MAP_WRITE_DISCARD,
    D3D11_RASTERIZER_DESC, D3D11_RENDER_TARGET_BLEND_DESC, D3D11_SDK_VERSION,
    D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT, D3D11_USAGE_DYNAMIC, D3D11_VIEWPORT,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_R32G32B32A32_FLOAT, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::IDXGISurface;
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};

// ============================================================================
// Public Demo Enum
// ============================================================================

/// Selectable AudioLink visualizer demo driven by `_AudioTexture` / `AudioLinkBus`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AudioLinkDemo {
    /// 3D octagonal portal tunnel where depth indexes 128-frame AudioLink delay rows + ChronoTime twist.
    PulseTunnel,
    /// 3D perspective horizon ridge terrain sampling delayed 4-band & DFT history + radiant ColorChord sun.
    ChronoTerrain,
    /// Geometric hexagonal AudioLink LED wall driven by radial delay rings + ColorChord strip + live Bus HUD.
    ColorChordMatrix,
    /// Minimalist 30px-tall rigid horizontal light-conduit bars with traveling luminous derivative segments.
    MinimalLines,
    /// Architectural topographic contour elevation print sculpted by delayed derivative pulses.
    ContourLines,
    /// Pure geometric concentric ripple circles launched outward by per-band transient fluctuations.
    ConcentricRings,
    /// Soft restrained architectural indirect cove/wall-wash ambient lighting breathing with flux.
    AmbientLights,
    /// Stage lighting rig rendered in `visualizers.rs` driven by `AudioLinkBus` derivative pulses.
    StageLights,
    /// Clockwork orbital timepiece rendered in `visualizers.rs` driven by `AudioLinkBus` Chronotensity.
    ClockworkOrbit,
    /// Silk wave backdrop rendered in `visualizers.rs` ("丝绸波纹").
    SilkBackdrop,
    /// Classic WMP Alchemy plasma ribbons rendered in `visualizers.rs` ("XP 炼金").
    WmpAlchemy,
}

impl AudioLinkDemo {
    pub const ALL: [AudioLinkDemo; 11] = [
        Self::PulseTunnel,
        Self::ChronoTerrain,
        Self::ColorChordMatrix,
        Self::MinimalLines,
        Self::ContourLines,
        Self::ConcentricRings,
        Self::AmbientLights,
        Self::StageLights,
        Self::ClockworkOrbit,
        Self::SilkBackdrop,
        Self::WmpAlchemy,
    ];

    pub fn next(self) -> Self {
        match self {
            Self::PulseTunnel => Self::ChronoTerrain,
            Self::ChronoTerrain => Self::ColorChordMatrix,
            Self::ColorChordMatrix => Self::MinimalLines,
            Self::MinimalLines => Self::ContourLines,
            Self::ContourLines => Self::ConcentricRings,
            Self::ConcentricRings => Self::AmbientLights,
            Self::AmbientLights => Self::StageLights,
            Self::StageLights => Self::ClockworkOrbit,
            Self::ClockworkOrbit => Self::SilkBackdrop,
            Self::SilkBackdrop => Self::WmpAlchemy,
            Self::WmpAlchemy => Self::PulseTunnel,
        }
    }

    pub fn prev(self) -> Self {
        match self {
            Self::PulseTunnel => Self::WmpAlchemy,
            Self::ChronoTerrain => Self::PulseTunnel,
            Self::ColorChordMatrix => Self::ChronoTerrain,
            Self::MinimalLines => Self::ColorChordMatrix,
            Self::ContourLines => Self::MinimalLines,
            Self::ConcentricRings => Self::ContourLines,
            Self::AmbientLights => Self::ConcentricRings,
            Self::StageLights => Self::AmbientLights,
            Self::ClockworkOrbit => Self::StageLights,
            Self::SilkBackdrop => Self::ClockworkOrbit,
            Self::WmpAlchemy => Self::SilkBackdrop,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::PulseTunnel => "脉冲隧道",
            Self::ChronoTerrain => "声链地形",
            Self::ColorChordMatrix => "色弦矩阵",
            Self::MinimalLines => "纯线波纹",
            Self::ContourLines => "等高线谱",
            Self::ConcentricRings => "同心圆脉冲",
            Self::AmbientLights => "氛围灯影",
            Self::StageLights => "绘光舞台",
            Self::ClockworkOrbit => "时计星轨",
            Self::SilkBackdrop => "丝绸波纹",
            Self::WmpAlchemy => "XP 炼金",
        }
    }

    pub const fn is_gpu_shader(self) -> bool {
        !matches!(
            self,
            Self::StageLights | Self::ClockworkOrbit | Self::SilkBackdrop | Self::WmpAlchemy
        )
    }
}

// ============================================================================
// AudioLink Texture Bus Constants & Color Helpers
// ============================================================================

pub const AUDIOLINK_WIDTH: usize = 128;
pub const AUDIOLINK_HEIGHT: usize = 16;
pub const AUDIOLINK_TEXEL_COUNT: usize = AUDIOLINK_WIDTH * AUDIOLINK_HEIGHT;

const ROW_BASS: usize = 0;
const ROW_LOWMIDS: usize = 1;
const ROW_HIGHMIDS: usize = 2;
const ROW_TREBLE: usize = 3;
const ROW_DFT: usize = 4;
const ROW_WAVEFORM: usize = 5;
const ROW_CHRONOTENSITY: usize = 6;
const ROW_THEME_COLORS: usize = 7;
const ROW_CCSTRIP: usize = 8;

/// Fixed 60 Hz delay-line shift period so wave travel speed matches across 60 / 120 / 144 Hz monitors.
const DELAY_SHIFT_PERIOD_SEC: f32 = 1.0 / 60.0;
const DELAY_SHIFT_EPS: f32 = 1e-6;
const SILENCE_SNAP: f32 = 1e-4;

/// 64-bin log-spectrum (28 Hz .. 18.5 kHz) splits matching AudioLink 4-band boundaries:
/// Bass (20-160 Hz), Low-Mids (160-700 Hz), High-Mids (700-3500 Hz), Treble (3.5-18 kHz).
const BAND_BIN_RANGES: [(usize, usize); 4] = [(0, 17), (17, 32), (32, 48), (48, 64)];

#[inline]
fn clean_f32(v: f32, fallback: f32) -> f32 {
    if v.is_finite() {
        v
    } else {
        fallback
    }
}

#[inline]
fn snap_zero(v: f32) -> f32 {
    if v.abs() < SILENCE_SNAP {
        0.0
    } else {
        v
    }
}

#[inline]
fn turn_hue(h: f32, deg: f32) -> f32 {
    (h + deg).rem_euclid(360.0)
}

fn rgb_to_hsv(r: f32, g: f32, b: f32) -> (f32, f32, f32) {
    let r = clean_f32(r, 0.0).clamp(0.0, 1.0);
    let g = clean_f32(g, 0.0).clamp(0.0, 1.0);
    let b = clean_f32(b, 0.0).clamp(0.0, 1.0);
    let max_c = r.max(g).max(b);
    let min_c = r.min(g).min(b);
    let delta = max_c - min_c;
    let s = if max_c > 1e-6 { delta / max_c } else { 0.0 };
    let h = if delta <= 1e-6 {
        0.0
    } else if (max_c - r).abs() <= 1e-6 {
        60.0 * (((g - b) / delta).rem_euclid(6.0))
    } else if (max_c - g).abs() <= 1e-6 {
        60.0 * ((b - r) / delta + 2.0)
    } else {
        60.0 * ((r - g) / delta + 4.0)
    };
    (h.rem_euclid(360.0), s, max_c)
}

fn hsv_to_rgb_deg(h_deg: f32, s: f32, v: f32) -> [f32; 3] {
    let h = clean_f32(h_deg, 0.0).rem_euclid(360.0);
    let s = clean_f32(s, 0.0).clamp(0.0, 1.0);
    let v = clean_f32(v, 0.0).clamp(0.0, 1.0);
    let c = v * s;
    let hp = h / 60.0;
    let x = c * (1.0 - ((hp % 2.0) - 1.0).abs());
    let (r1, g1, b1) = if hp < 1.0 {
        (c, x, 0.0)
    } else if hp < 2.0 {
        (x, c, 0.0)
    } else if hp < 3.0 {
        (0.0, c, x)
    } else if hp < 4.0 {
        (0.0, x, c)
    } else if hp < 5.0 {
        (x, 0.0, c)
    } else {
        (c, 0.0, x)
    };
    let m = v - c;
    [
        (r1 + m).clamp(0.0, 1.0),
        (g1 + m).clamp(0.0, 1.0),
        (b1 + m).clamp(0.0, 1.0),
    ]
}

/// Direct port of `AudioLinkCCtoRGB` from `AudioLink.cginc` (perceptual ColorChord note wheel:
/// YELLOW -> RED -> BLUE -> YELLOW across 12 semitones / 24 quarter-tone bins).
fn audiolink_cc_to_rgb(bin: f32, intensity: f32, root_note: i32) -> [f32; 3] {
    const AUDIOLINK_EXPBINS: f32 = 24.0;
    let mut note = (bin / AUDIOLINK_EXPBINS) * 12.0;
    note = (4.0 - note + (root_note as f32)).rem_euclid(12.0);
    let hue = if note < 4.0 {
        note / 24.0
    } else if note < 8.0 {
        (note - 2.0) / 12.0
    } else {
        (note - 4.0) / 8.0
    };
    let val = (intensity - 0.1).clamp(0.0, 1.0);
    hsv_to_rgb_deg(hue.rem_euclid(1.0) * 360.0, 0.96, val)
}

/// Derives AudioLink's 4 Theme Colors (`ThemeColor0..3`) from a cover/UI accent with guaranteed
/// dark-studio luminous separation across Bass, Low-Mid, High-Mid, and Treble accents.
fn derive_theme_colors(accent: Color) -> [[f32; 4]; 4] {
    let (raw_h, raw_s, _) = rgb_to_hsv(accent.r, accent.g, accent.b);
    let base_h = if raw_s < 0.14 { 196.0 } else { raw_h };
    let base_s = if raw_s < 0.14 {
        0.84
    } else {
        raw_s.clamp(0.72, 0.94)
    };

    let c0 = hsv_to_rgb_deg(base_h, base_s, 0.98);
    let c1 = hsv_to_rgb_deg(turn_hue(base_h, 194.0), 0.86, 0.96);
    let c2 = hsv_to_rgb_deg(turn_hue(base_h, -74.0), 0.84, 0.95);
    let c3 = hsv_to_rgb_deg(turn_hue(base_h, 42.0), 0.70, 1.00);
    [
        [c0[0], c0[1], c0[2], 1.0],
        [c1[0], c1[1], c1[2], 1.0],
        [c2[0], c2[1], c2[2], 1.0],
        [c3[0], c3[1], c3[2], 1.0],
    ]
}

fn find_waveform_trigger(wave_l: &[f32], wave_r: &[f32]) -> usize {
    let n = wave_l.len().min(wave_r.len());
    if n <= AUDIOLINK_WIDTH {
        return 0;
    }
    let search_limit = (n - AUDIOLINK_WIDTH).min(n / 2).max(1);
    let mut best_idx = 0usize;
    let mut best_slope = 0.0f32;
    for i in 1..search_limit {
        let prev = 0.5 * (clean_f32(wave_l[i - 1], 0.0) + clean_f32(wave_r[i - 1], 0.0));
        let curr = 0.5 * (clean_f32(wave_l[i], 0.0) + clean_f32(wave_r[i], 0.0));
        if prev <= 0.0 && curr > 0.004 {
            let slope = curr - prev;
            if slope > best_slope {
                best_slope = slope;
                best_idx = i;
            }
        }
    }
    best_idx
}

// ============================================================================
// AudioLinkBus (CPU-maintained 128 x 16 RGBA32F GPU Data Bus)
// ============================================================================

const FLUX_DEADZONE: f32 = 0.014;
const FLUX_PEAK_FLOOR: f32 = 0.035;
const FLUX_PEAK_INIT: f32 = 0.12;

/// Live `128 x 16` `RGBA32F` AudioLink GPU bus texture state.
pub struct AudioLinkBus {
    texels: Vec<[f32; 4]>,
    shift_acc: f32,
    time_sec: f64,
    active_blend: f32,
    fast_env: [f32; 4],
    slow_base: [f32; 4],
    prev_fast: [f32; 4],
    flux_peak: [f32; 4],
    pulse_out: [f32; 4],
    pulse_soft: [f32; 4],
    deriv_edge: [f32; 4],
    chrono_phase: [f64; 4],
    chrono_smooth_phase: [f64; 4],
    dft_smooth: [f32; AUDIOLINK_WIDTH],
    dft_peak: [f32; AUDIOLINK_WIDTH],
    cc_strip_smooth: [[f32; 4]; AUDIOLINK_WIDTH],
    theme_colors: [[f32; 4]; 4],
    theme_initialized: bool,
    pending_head: [[f32; 4]; 4],
    pending_has_sample: bool,
}

impl Default for AudioLinkBus {
    fn default() -> Self {
        Self::new()
    }
}

impl AudioLinkBus {
    pub fn new() -> Self {
        let mut bus = Self {
            texels: vec![[0.0; 4]; AUDIOLINK_TEXEL_COUNT],
            shift_acc: 0.0,
            time_sec: 0.0,
            active_blend: 0.0,
            fast_env: [0.0; 4],
            slow_base: [0.0; 4],
            prev_fast: [0.0; 4],
            flux_peak: [FLUX_PEAK_INIT; 4],
            pulse_out: [0.0; 4],
            pulse_soft: [0.0; 4],
            deriv_edge: [0.0; 4],
            chrono_phase: [0.0; 4],
            chrono_smooth_phase: [0.0; 4],
            dft_smooth: [0.0; AUDIOLINK_WIDTH],
            dft_peak: [0.0; AUDIOLINK_WIDTH],
            cc_strip_smooth: [[0.0; 4]; AUDIOLINK_WIDTH],
            theme_colors: derive_theme_colors(Color::rgb(250, 45, 72)),
            theme_initialized: false,
            pending_head: [[0.0; 4]; 4],
            pending_has_sample: false,
        };
        bus.write_theme_row();
        bus
    }

    pub fn reset(&mut self) {
        self.texels.fill([0.0; 4]);
        self.shift_acc = 0.0;
        self.time_sec = 0.0;
        self.active_blend = 0.0;
        self.fast_env = [0.0; 4];
        self.slow_base = [0.0; 4];
        self.prev_fast = [0.0; 4];
        self.flux_peak = [FLUX_PEAK_INIT; 4];
        self.pulse_out = [0.0; 4];
        self.pulse_soft = [0.0; 4];
        self.deriv_edge = [0.0; 4];
        self.chrono_phase = [0.0; 4];
        self.chrono_smooth_phase = [0.0; 4];
        self.dft_smooth = [0.0; AUDIOLINK_WIDTH];
        self.dft_peak = [0.0; AUDIOLINK_WIDTH];
        self.cc_strip_smooth = [[0.0; 4]; AUDIOLINK_WIDTH];
        self.theme_colors = derive_theme_colors(Color::rgb(250, 45, 72));
        self.theme_initialized = false;
        self.pending_head = [[0.0; 4]; 4];
        self.pending_has_sample = false;
        self.write_theme_row();
    }

    #[inline]
    fn write_texel(&mut self, x: usize, y: usize, val: [f32; 4]) {
        self.texels[y * AUDIOLINK_WIDTH + x] = val;
    }

    fn write_theme_row(&mut self) {
        for x in 0..4 {
            self.write_texel(x, ROW_THEME_COLORS, self.theme_colors[x]);
        }
    }

    /// Advances the AudioLink texture bus by `dt` seconds, extracting per-band positive
    /// derivative / fluctuation flux into the 4-band 128-frame 60 Hz delay history, and updating
    /// the 128-bin DFT, triggered stereo waveform, Chronotensity clocks, Theme Colors, and
    /// ColorChord harmonic strip.
    #[allow(clippy::too_many_arguments)]
    pub fn step(
        &mut self,
        dt: f32,
        active: bool,
        spec_l_64: &[f32; 64],
        spec_r_64: &[f32; 64],
        wave_l: &[f32],
        wave_r: &[f32],
        _beat_pulse: f32,
        beat_phase: f32,
        bpm: f32,
        accent: Color,
    ) {
        let dt = clean_f32(dt, DELAY_SHIFT_PERIOD_SEC).clamp(0.0, 0.1);
        let beat_phase = clean_f32(beat_phase, 0.0).rem_euclid(1.0);
        let bpm_norm = (clean_f32(bpm, 120.0).clamp(0.0, 300.0)) / 240.0;

        // 1. Update Theme Colors (Row 7)
        let target_theme = derive_theme_colors(accent);
        if !self.theme_initialized {
            self.theme_colors = target_theme;
            self.theme_initialized = true;
        } else {
            let k = 1.0 - (-dt * 4.5).exp();
            for i in 0..4 {
                for ch in 0..3 {
                    self.theme_colors[i][ch] +=
                        (target_theme[i][ch] - self.theme_colors[i][ch]) * k;
                }
                self.theme_colors[i][3] = 1.0;
            }
        }
        self.write_theme_row();

        // 2. Extract 4-band positive derivative / fluctuation flux (steady DC cancels to 0.0)
        let mut raw_bands = [0.0f32; 4];
        if active {
            for (b, &(lo, hi)) in BAND_BIN_RANGES.iter().enumerate() {
                let mut sum = 0.0f32;
                let count = (hi - lo).max(1) as f32;
                for i in lo..hi {
                    let l = clean_f32(spec_l_64[i], 0.0).clamp(0.0, 1.0);
                    let r = clean_f32(spec_r_64[i], 0.0).clamp(0.0, 1.0);
                    sum += 0.5 * (l + r);
                }
                raw_bands[b] = (sum / count).clamp(0.0, 1.0);
            }
        }

        let fast_k = 1.0 - (-dt / 0.014).exp();
        let slow_up_k = 1.0 - (-dt / 0.240).exp();
        let slow_down_k = 1.0 - (-dt / 0.180).exp();
        let slow_idle_k = 1.0 - (-dt / 0.110).exp();
        let peak_decay = (-dt / 2.4).exp();
        let peak_rise_k = 1.0 - (-dt / 0.060).exp();
        let pulse_atk_k = 1.0 - (-dt / 0.010).exp();
        let pulse_rel_k = 1.0 - (-dt / 0.068).exp();
        let soft_atk_k = 1.0 - (-dt / 0.022).exp();
        let soft_rel_k = 1.0 - (-dt / 0.130).exp();

        let mut head_texels = [[0.0f32; 4]; 4];
        for b in 0..4 {
            let raw = raw_bands[b];
            let prev_fast = self.prev_fast[b];
            let next_fast = snap_zero(self.fast_env[b] + (raw - self.fast_env[b]) * fast_k);
            self.fast_env[b] = next_fast;

            let slow_k = if !active {
                slow_idle_k
            } else if next_fast > self.slow_base[b] {
                slow_up_k
            } else {
                slow_down_k
            };
            self.slow_base[b] =
                snap_zero(self.slow_base[b] + (next_fast - self.slow_base[b]) * slow_k);

            self.flux_peak[b] = (self.flux_peak[b] * peak_decay).max(FLUX_PEAK_FLOOR);

            let (instant_flux, deriv_norm) = if active {
                let deriv = ((next_fast - prev_fast) / dt.max(0.004)).max(0.0) * 0.055;
                let excursion = (next_fast - self.slow_base[b]).max(0.0);
                let change = deriv * 0.65 + excursion * 0.95;

                let change_eff = (change - FLUX_DEADZONE).max(0.0);
                if change_eff > self.flux_peak[b] {
                    self.flux_peak[b] += (change_eff - self.flux_peak[b]) * peak_rise_k;
                }

                let denom = self.flux_peak[b].max(FLUX_PEAK_FLOOR);
                let flux = if change <= FLUX_DEADZONE {
                    0.0
                } else {
                    ((change - FLUX_DEADZONE) / denom).clamp(0.0, 1.0).powf(0.85)
                };
                let edge_deadzone = FLUX_DEADZONE * 0.75;
                let d_norm = if deriv <= edge_deadzone {
                    0.0
                } else {
                    ((deriv - edge_deadzone) / (denom * 0.85))
                        .clamp(0.0, 1.0)
                        .powf(0.85)
                };
                (flux, d_norm)
            } else {
                (0.0, 0.0)
            };

            self.prev_fast[b] = next_fast;
            self.deriv_edge[b] = snap_zero(deriv_norm);

            let pk = if instant_flux > self.pulse_out[b] {
                pulse_atk_k
            } else {
                pulse_rel_k
            };
            self.pulse_out[b] = snap_zero(
                (self.pulse_out[b] + (instant_flux - self.pulse_out[b]) * pk).clamp(0.0, 1.0),
            );

            let sk = if self.pulse_out[b] > self.pulse_soft[b] {
                soft_atk_k
            } else {
                soft_rel_k
            };
            self.pulse_soft[b] = snap_zero(
                (self.pulse_soft[b] + (self.pulse_out[b] - self.pulse_soft[b]) * sk)
                    .clamp(0.0, 1.0),
            );

            // Row 0..3 texel layout:
            //   .r = derivative/fluctuation pulse (0..1, steady audio -> 0.0)
            //   .g = sharpest leading-edge slope df/dt (0..1)
            //   .b = softened flux tail for ambient/glow shaders (0..1)
            //   .a = optional raw band magnitude metadata (never main .r driver)
            head_texels[b] = [
                self.pulse_out[b],
                self.deriv_edge[b],
                self.pulse_soft[b],
                snap_zero(raw),
            ];
        }

        // 3. Latch sub-60Hz peaks and shift Rows 0..3 strictly on the fixed 60 Hz cadence
        if !self.pending_has_sample {
            self.pending_head = head_texels;
            self.pending_has_sample = true;
        } else {
            for b in 0..4 {
                self.pending_head[b][0] = self.pending_head[b][0].max(head_texels[b][0]);
                self.pending_head[b][1] = self.pending_head[b][1].max(head_texels[b][1]);
                self.pending_head[b][2] = head_texels[b][2];
                self.pending_head[b][3] = self.pending_head[b][3].max(head_texels[b][3]);
            }
        }

        self.shift_acc += dt;
        let mut shifts = 0usize;
        while self.shift_acc + DELAY_SHIFT_EPS >= DELAY_SHIFT_PERIOD_SEC && shifts < 4 {
            self.shift_acc = (self.shift_acc - DELAY_SHIFT_PERIOD_SEC).max(0.0);
            shifts += 1;
        }
        if shifts == 4 && self.shift_acc > DELAY_SHIFT_PERIOD_SEC {
            self.shift_acc = self.shift_acc.rem_euclid(DELAY_SHIFT_PERIOD_SEC);
        }

        const BAND_ROWS: [usize; 4] = [ROW_BASS, ROW_LOWMIDS, ROW_HIGHMIDS, ROW_TREBLE];
        if shifts > 0 {
            for (b, &row) in BAND_ROWS.iter().enumerate() {
                let base = row * AUDIOLINK_WIDTH;
                let row_slice = &mut self.texels[base..base + AUDIOLINK_WIDTH];
                row_slice.copy_within(0..AUDIOLINK_WIDTH - shifts, shifts);
                for slot in 0..shifts {
                    row_slice[slot] = self.pending_head[b];
                }
            }
            self.pending_head = [[0.0; 4]; 4];
            self.pending_has_sample = false;
        }

        // 4. 128-bin Logarithmic Spectrum DFT (Row 4)
        let dft_atk = 1.0 - (-dt * 30.0).exp();
        let dft_rel = 1.0 - (-dt * 11.0).exp();
        let dft_peak_fall = dt * 1.15;
        let mut dft_inst = [0.0f32; AUDIOLINK_WIDTH];
        for x in 0..AUDIOLINK_WIDTH {
            let (inst, diff) = if active {
                let pos = (x as f32) * 63.0 / ((AUDIOLINK_WIDTH - 1) as f32);
                let i0 = (pos.floor() as usize).min(63);
                let i1 = (i0 + 1).min(63);
                let frac = pos - (i0 as f32);
                let l = clean_f32(spec_l_64[i0], 0.0).clamp(0.0, 1.0) * (1.0 - frac)
                    + clean_f32(spec_l_64[i1], 0.0).clamp(0.0, 1.0) * frac;
                let r = clean_f32(spec_r_64[i0], 0.0).clamp(0.0, 1.0) * (1.0 - frac)
                    + clean_f32(spec_r_64[i1], 0.0).clamp(0.0, 1.0) * frac;
                (snap_zero(0.5 * (l + r)), snap_zero((l - r).clamp(-1.0, 1.0)))
            } else {
                (0.0, 0.0)
            };
            dft_inst[x] = inst;
            let k = if inst > self.dft_smooth[x] {
                dft_atk
            } else {
                dft_rel
            };
            self.dft_smooth[x] = snap_zero(self.dft_smooth[x] + (inst - self.dft_smooth[x]) * k);
            if inst >= self.dft_peak[x] {
                self.dft_peak[x] = inst;
            } else {
                self.dft_peak[x] = snap_zero((self.dft_peak[x] - dft_peak_fall).max(0.0));
            }
            self.write_texel(x, ROW_DFT, [inst, self.dft_smooth[x], self.dft_peak[x], diff]);
        }

        // 5. 128-sample Triggered Stereo Waveform (Row 5)
        let n_wave = wave_l.len().min(wave_r.len());
        if active && n_wave > 0 {
            let trig = find_waveform_trigger(wave_l, wave_r);
            let avail = n_wave - trig;
            for x in 0..AUDIOLINK_WIDTH {
                let (l, r) = if avail >= AUDIOLINK_WIDTH {
                    (
                        clean_f32(wave_l[trig + x], 0.0).clamp(-1.0, 1.0),
                        clean_f32(wave_r[trig + x], 0.0).clamp(-1.0, 1.0),
                    )
                } else if avail == 1 {
                    (
                        clean_f32(wave_l[trig], 0.0).clamp(-1.0, 1.0),
                        clean_f32(wave_r[trig], 0.0).clamp(-1.0, 1.0),
                    )
                } else {
                    let pos =
                        (x as f32) * ((avail - 1) as f32) / ((AUDIOLINK_WIDTH - 1) as f32);
                    let i0 = (pos.floor() as usize).min(avail - 1);
                    let i1 = (i0 + 1).min(avail - 1);
                    let f = pos - (i0 as f32);
                    let wl = clean_f32(wave_l[trig + i0], 0.0) * (1.0 - f)
                        + clean_f32(wave_l[trig + i1], 0.0) * f;
                    let wr = clean_f32(wave_r[trig + i0], 0.0) * (1.0 - f)
                        + clean_f32(wave_r[trig + i1], 0.0) * f;
                    (wl.clamp(-1.0, 1.0), wr.clamp(-1.0, 1.0))
                };
                let mono = 0.5 * (l + r);
                let side = 0.5 * (l - r);
                self.write_texel(x, ROW_WAVEFORM, [l, r, mono, side]);
            }
        } else {
            let decay = (-dt * 18.0).exp();
            let base = ROW_WAVEFORM * AUDIOLINK_WIDTH;
            for x in 0..AUDIOLINK_WIDTH {
                let cur = self.texels[base + x];
                self.texels[base + x] = [
                    snap_zero(cur[0] * decay),
                    snap_zero(cur[1] * decay),
                    snap_zero(cur[2] * decay),
                    snap_zero(cur[3] * decay),
                ];
            }
        }

        // 6. Chronotensity Clocks (Row 6, x = 0..3) & Bus Metadata (x = 4)
        self.time_sec += dt as f64;
        let active_target = if active { 1.0 } else { 0.0 };
        self.active_blend = snap_zero(
            self.active_blend + (active_target - self.active_blend) * (1.0 - (-dt * 8.0).exp()),
        );
        for b in 0..4 {
            let flux = self.pulse_out[b] as f64;
            let soft = self.pulse_soft[b] as f64;
            let edge = self.deriv_edge[b] as f64;
            self.chrono_phase[b] += (dt as f64) * (0.08 + 3.2 * flux + 0.9 * edge);
            self.chrono_smooth_phase[b] += (dt as f64) * (0.08 + 2.4 * soft + 1.2 * flux);
            self.write_texel(
                b,
                ROW_CHRONOTENSITY,
                [
                    self.chrono_phase[b] as f32,
                    self.chrono_smooth_phase[b] as f32,
                    self.pulse_out[b],
                    self.deriv_edge[b],
                ],
            );
        }
        self.write_texel(
            4,
            ROW_CHRONOTENSITY,
            [self.time_sec as f32, bpm_norm, beat_phase, self.active_blend],
        );

        // 7. 128-column ColorChord Harmonic Strip (Row 8, ALPASS_CCSTRIP)
        self.update_colorchord_strip(dt, active, &dft_inst);
    }

    fn update_colorchord_strip(&mut self, dt: f32, active: bool, dft_inst: &[f32; AUDIOLINK_WIDTH]) {
        // Fold 128 log bins (~9.37 octaves from 28 Hz to 18.5 kHz) into 12 chromatic pitch classes.
        const TOTAL_OCTAVES: f32 = 9.367;
        let mut note_energy = [0.0f32; 12];
        let mut total_energy = 0.0f32;

        if active {
            for x in 0..AUDIOLINK_WIDTH {
                let mag = (0.45 * dft_inst[x] + 0.55 * self.dft_smooth[x]).clamp(0.0, 1.0);
                if mag <= 0.015 {
                    continue;
                }
                let oct = (x as f32) * (TOTAL_OCTAVES / (AUDIOLINK_WIDTH as f32));
                let semitone_f = (oct * 12.0).rem_euclid(12.0);
                let n0 = (semitone_f.floor() as usize) % 12;
                let n1 = (n0 + 1) % 12;
                let frac = semitone_f - semitone_f.floor();
                // Weight pitched mid/bass-harmonic bins cleanly so ColorChord tracks harmony
                let harmonic_w = 0.65 + 0.35 * (1.0 - ((x as f32) / 127.0 - 0.38).abs().min(1.0));
                let sharp = mag * mag * harmonic_w;
                note_energy[n0] += sharp * (1.0 - frac);
                note_energy[n1] += sharp * frac;
                total_energy += sharp;
            }
        }

        // Build proportional ColorChord segments across the 128-texel strip.
        let mut raw_strip = [[0.0f32; 4]; AUDIOLINK_WIDTH];
        if total_energy > 0.01 {
            // Sort top 6 strongest notes for clean non-muddy harmonic blocks
            let mut order: [usize; 12] = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11];
            order.sort_by(|&a, &b| {
                note_energy[b]
                    .partial_cmp(&note_energy[a])
                    .unwrap_or(std::cmp::Ordering::Equal)
            });

            let mut top_sum = 0.0f32;
            let mut top_max = 0.0f32;
            for &n in &order[..6] {
                top_sum += note_energy[n];
                top_max = top_max.max(note_energy[n]);
            }
            if top_sum > 1e-5 {
                let mut cursor = 0.0f32;
                for &n in &order[..6] {
                    let e = note_energy[n];
                    if e <= 1e-5 {
                        continue;
                    }
                    let span = (e / top_sum) * (AUDIOLINK_WIDTH as f32);
                    let start = (cursor.round() as usize).min(AUDIOLINK_WIDTH);
                    cursor += span;
                    let end = (cursor.round() as usize).min(AUDIOLINK_WIDTH);
                    let rel_strength = (e / top_max.max(1e-5)).clamp(0.25, 1.0);
                    let col = audiolink_cc_to_rgb((n as f32) * 2.0, 0.30 + 0.80 * rel_strength, 0);
                    let alpha = (0.35 + 0.65 * (e / (top_max + 0.15)).sqrt()).clamp(0.0, 1.0);
                    for px in &mut raw_strip[start..end] {
                        *px = [col[0], col[1], col[2], alpha];
                    }
                }
            }
        } else {
            // Quiet fallback: dark ambient blend across ThemeColor0..2 with zero energy alpha
            for (x, px) in raw_strip.iter_mut().enumerate() {
                let u = (x as f32) / ((AUDIOLINK_WIDTH - 1) as f32);
                let (ca, cb, f) = if u < 0.5 {
                    (self.theme_colors[0], self.theme_colors[1], u * 2.0)
                } else {
                    (self.theme_colors[1], self.theme_colors[2], (u - 0.5) * 2.0)
                };
                *px = [
                    (ca[0] + (cb[0] - ca[0]) * f) * 0.18,
                    (ca[1] + (cb[1] - ca[1]) * f) * 0.18,
                    (ca[2] + (cb[2] - ca[2]) * f) * 0.18,
                    0.0,
                ];
            }
        }

        // Spatial smoothing across adjacent strip texels + temporal smoothing into ROW_CCSTRIP
        let smooth_k = 1.0 - (-dt * 11.0).exp();
        for x in 0..AUDIOLINK_WIDTH {
            let xm2 = x.saturating_sub(2);
            let xm1 = x.saturating_sub(1);
            let xp1 = (x + 1).min(AUDIOLINK_WIDTH - 1);
            let xp2 = (x + 2).min(AUDIOLINK_WIDTH - 1);
            let mut blended = [0.0f32; 4];
            for ch in 0..4 {
                blended[ch] = raw_strip[xm2][ch] * 0.12
                    + raw_strip[xm1][ch] * 0.22
                    + raw_strip[x][ch] * 0.32
                    + raw_strip[xp1][ch] * 0.22
                    + raw_strip[xp2][ch] * 0.12;
                let next = self.cc_strip_smooth[x][ch]
                    + (blended[ch] - self.cc_strip_smooth[x][ch]) * smooth_k;
                self.cc_strip_smooth[x][ch] = snap_zero(next.clamp(0.0, 1.0));
            }
            self.write_texel(x, ROW_CCSTRIP, self.cc_strip_smooth[x]);
        }
    }

    /// Returns the full `128 x 16` (`2048` float4 texels) backing slice for `_AudioTexture`.
    pub fn texels_rgba32f(&self) -> &[[f32; 4]] {
        &self.texels
    }

    /// Returns the current 4-band AudioLink derivative flux pulses `[bass, low_mids, high_mids, treble]`.
    pub fn current_bands(&self) -> [f32; 4] {
        self.pulse_out
    }

    /// Returns the `.r` derivative/fluctuation pulse for `band` (`0..=3`) at `delay` (`0..=127`).
    pub fn band_delay(&self, band: usize, delay: usize) -> f32 {
        let row = band.min(3);
        let col = delay.min(AUDIOLINK_WIDTH - 1);
        self.texels[row * AUDIOLINK_WIDTH + col][0]
    }

    /// Returns the `.g` sharpest leading-edge slope (`df/dt`) for `band` (`0..=3`) at `delay = 0`.
    pub fn band_edge(&self, band: usize) -> f32 {
        let row = band.min(3);
        self.texels[row * AUDIOLINK_WIDTH][1]
    }

    /// Returns the 4 Chronotensity phase clocks `[bass, low_mids, high_mids, treble]`.
    pub fn chrono_phases(&self) -> [f32; 4] {
        [
            self.chrono_phase[0] as f32,
            self.chrono_phase[1] as f32,
            self.chrono_phase[2] as f32,
            self.chrono_phase[3] as f32,
        ]
    }

    /// Returns the 4 current AudioLink Theme RGB colors (`ThemeColor0..3`).
    pub fn theme_colors(&self) -> [[f32; 3]; 4] {
        [
            [
                self.theme_colors[0][0],
                self.theme_colors[0][1],
                self.theme_colors[0][2],
            ],
            [
                self.theme_colors[1][0],
                self.theme_colors[1][1],
                self.theme_colors[1][2],
            ],
            [
                self.theme_colors[2][0],
                self.theme_colors[2][1],
                self.theme_colors[2][2],
            ],
            [
                self.theme_colors[3][0],
                self.theme_colors[3][1],
                self.theme_colors[3][2],
            ],
        ]
    }
}

// ============================================================================
// HLSL Shaders (SM 4.0: Fullscreen VS + Shared AudioLink Bus + 7 GPU Demos)
// ============================================================================

const HLSL_VS_FULLSCREEN: &str = r#"
struct VSOut {
    float4 pos : SV_Position;
    float2 uv  : TEXCOORD0;
};

VSOut main(uint vid : SV_VertexID) {
    VSOut o;
    float2 uv = float2((vid << 1) & 2, vid & 2);
    o.uv = uv;
    o.pos = float4(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, 0.0, 1.0);
    return o;
}
"#;

const HLSL_AUDIOLINK_COMMON: &str = r#"
cbuffer AudioLinkFrameCB : register(b0) {
    float4 uViewport; // x = width, y = height, z = aspect, w = 1.0 / height
    float4 uFrame;    // x = time_sec, y = demo_id, z = 0, w = 0
};

Texture2D<float4> _AudioTexture : register(t0);

static const uint AUDIOLINK_WIDTH  = 128u;
static const uint AUDIOLINK_HEIGHT = 16u;

static const uint2 ALPASS_AUDIOBASS     = uint2(0u, 0u);
static const uint2 ALPASS_AUDIOLOWMIDS  = uint2(0u, 1u);
static const uint2 ALPASS_AUDIOHIGHMIDS = uint2(0u, 2u);
static const uint2 ALPASS_AUDIOTREBLE   = uint2(0u, 3u);
static const uint2 ALPASS_DFT           = uint2(0u, 4u);
static const uint2 ALPASS_WAVEFORM      = uint2(0u, 5u);
static const uint2 ALPASS_CHRONOTENSITY = uint2(0u, 6u);
static const uint2 ALPASS_THEME_COLORS  = uint2(0u, 7u);
static const uint2 ALPASS_CCSTRIP       = uint2(0u, 8u);

static const float AL_PI  = 3.14159265;
static const float AL_TAU = 6.28318530;

struct PSIn {
    float4 pos : SV_Position;
    float2 uv  : TEXCOORD0;
};

float4 AudioLinkData(uint2 xy) {
    uint2 c = uint2(min(xy.x, AUDIOLINK_WIDTH - 1u), min(xy.y, AUDIOLINK_HEIGHT - 1u));
    return _AudioTexture.Load(int3(c, 0));
}

float4 AudioLinkLerp(float2 xy) {
    float x = clamp(xy.x, 0.0, 127.0);
    uint y = (uint)clamp(floor(xy.y + 0.5), 0.0, 15.0);
    uint x0 = (uint)floor(x);
    uint x1 = min(x0 + 1u, 127u);
    return lerp(AudioLinkData(uint2(x0, y)), AudioLinkData(uint2(x1, y)), frac(x));
}

float4 AudioLinkBand(uint band, float delay01) {
    return AudioLinkLerp(float2(saturate(delay01) * 127.0, (float)min(band, 3u)));
}

float4 AudioLinkBandSmooth(uint band, float delay01, float spreadTexels) {
    float x = saturate(delay01) * 127.0;
    float y = (float)min(band, 3u);
    float4 s = AudioLinkLerp(float2(x, y)) * 0.28;
    s += (AudioLinkLerp(float2(x - spreadTexels, y)) + AudioLinkLerp(float2(x + spreadTexels, y))) * 0.22;
    s += (AudioLinkLerp(float2(x - spreadTexels * 2.0, y)) + AudioLinkLerp(float2(x + spreadTexels * 2.0, y))) * 0.14;
    return s;
}

float4 AudioLinkChrono(uint band) {
    return AudioLinkData(uint2(min(band, 3u), ALPASS_CHRONOTENSITY.y));
}

float3 AudioLinkTheme(uint idx) {
    return AudioLinkData(uint2(min(idx, 3u), ALPASS_THEME_COLORS.y)).rgb;
}

float4 AudioLinkBusMeta() {
    return AudioLinkData(uint2(4u, ALPASS_CHRONOTENSITY.y));
}

float4 AudioLinkDFT(float norm01) {
    return AudioLinkLerp(float2(saturate(norm01) * 127.0, (float)ALPASS_DFT.y));
}

float4 AudioLinkWave(float norm01) {
    return AudioLinkLerp(float2(saturate(norm01) * 127.0, (float)ALPASS_WAVEFORM.y));
}

float4 AudioLinkCCStrip(float norm01) {
    return AudioLinkLerp(float2(saturate(norm01) * 127.0, (float)ALPASS_CCSTRIP.y));
}

float alHash(float2 p) {
    return frac(sin(dot(p, float2(127.1, 311.7))) * 43758.5453);
}

float3 alTonemap(float3 x) {
    x = max(x, 0.0);
    float luma = dot(x, float3(0.2126, 0.7152, 0.0722));
    float mapped = luma / (1.0 + luma * 0.52);
    float scale = (luma > 1e-5) ? (mapped / luma) : 1.0;
    float3 c = x * scale;
    return saturate(c / (1.0 + max(c - 0.88, 0.0) * 0.65));
}
"#;

/// Demo 1: PulseTunnel ("脉冲隧道")
/// Sleek 3D octagonal portal tunnel where depth z directly indexes AudioLink delay rows 0..3,
/// ChronoTime twists and undulates the corridor spine, Bass launches glowing neon portal rings,
/// High-Mids energize longitudinal corner rails, and Treble sparks crisp intersection nodes.
const HLSL_PS_AUDIOLINK_TUNNEL: &str = r#"
float2 rot2(float2 p, float a) {
    float c = cos(a);
    float s = sin(a);
    return float2(p.x * c - p.y * s, p.x * s + p.y * c);
}

float4 main(PSIn i) : SV_Target {
    float2 size = max(uViewport.xy, float2(1.0, 1.0));
    float2 pos = i.pos.xy;
    float2 p = (pos - 0.5 * size) * uViewport.w;

    float4 ch0 = AudioLinkChrono(0u);
    float4 ch1 = AudioLinkChrono(1u);
    float4 ch2 = AudioLinkChrono(2u);
    float4 ch3 = AudioLinkChrono(3u);
    float4 meta = AudioLinkBusMeta();
    float active = saturate(meta.w);

    float3 col0 = AudioLinkTheme(0u);
    float3 col1 = AudioLinkTheme(1u);
    float3 col2 = AudioLinkTheme(2u);
    float3 col3 = AudioLinkTheme(3u);

    // Subtle organic corridor camera sway + ChronoTime twist
    float baseTwist = ch1.x * 0.24 + sin(ch0.y * 0.28) * 0.16;
    float2 camShift = float2(
        sin(ch1.x * 0.36) * 0.042,
        cos(ch2.x * 0.31) * 0.032
    ) * (0.25 + 0.75 * active);

    float2 q0 = p - camShift;
    float rEst = max(length(q0), 0.022);
    float zEst = 0.72 / rEst;

    // Gentle spine undulation down -Z driven by Low-Mid + ChronoTime
    float bendScale = saturate((zEst - 0.8) * 0.12) * (0.35 + 0.65 * ch1.z);
    float2 bend = float2(
        sin(zEst * 0.22 - ch1.x * 0.45),
        cos(zEst * 0.19 - ch2.x * 0.38)
    ) * 0.055 * bendScale;

    float2 q = rot2(q0 + bend, baseTwist + zEst * 0.035 * (0.35 + 0.65 * ch1.z));

    // Exact 8-sided octagonal corridor wall projection
    float sector = AL_PI * 0.25;
    float ang = atan2(q.y, q.x);
    float angPos = ang + AL_PI + sector * 0.5;
    float sectorIdx = floor(angPos / sector);
    float aLoc = (angPos - sectorIdx * sector) - sector * 0.5;
    float rOct = length(q) * cos(aLoc) / cos(sector * 0.5);

    // Perspective depth along corridor (-Z)
    float z = 0.68 / max(rOct, 0.015);
    float fog = exp(-z * 0.22);
    float nearFade = smoothstep(0.022, 0.085, rOct);
    // Smoothly attenuate ultra-dense distant ribs so vanishing point stays clean without moire
    float ribFade = smoothstep(8.2, 2.8, z);

    // Direct AudioLink delay sampling: depth z indexes 128-frame delay rows 0..3
    float delayTex = frac(z * 0.14) * 120.0;
    float delay01 = delayTex / 127.0;
    float4 b0 = AudioLinkBand(0u, delay01);
    float4 b1 = AudioLinkBand(1u, delay01);
    float4 b2 = AudioLinkBand(2u, delay01);
    float4 b3 = AudioLinkBand(3u, delay01);
    float4 cc = AudioLinkCCStrip(frac(delay01 * 0.85 + sectorIdx * 0.125));

    // Base deep obsidian architectural corridor walls with subtle facet shading
    float facetShade = 0.55 + 0.45 * cos(aLoc * 4.0);
    float panelGroove = smoothstep(0.02, 0.07, abs(frac(z * 1.45 - ch0.x * 0.42) - 0.5));
    float3 wallBase = float3(0.010, 0.014, 0.028) * facetShade * (0.72 + 0.28 * panelGroove);

    // Traveling continuous AudioLink bass & low-mid derivative wave wash along corridor walls
    float bassWave = pow(max(b0.b, 1e-4), 1.45) + b0.r * 0.65 + b0.g * 0.35;
    float lowMidWave = pow(max(b1.b, 1e-4), 1.40) + b1.r * 0.45;
    float3 wallGlow = col0 * bassWave * 0.24 + col1 * lowMidWave * 0.18 + cc.rgb * cc.a * 0.06;

    // 1. Bass Luminous Octagonal Portal Rings advancing down the corridor
    float ringFreq = 1.40;
    float ringPhase = z * ringFreq - ch0.x * 0.48;
    float ringCell = abs(frac(ringPhase) - 0.5);
    float ringWidth = (0.013 + 0.016 * b0.r + 0.010 * b0.g) * (1.0 + z * 0.10);
    float ringCore = (1.0 - smoothstep(ringWidth * 0.35, ringWidth * 1.45, ringCell)) * ribFade;
    float ringHalo = exp(-ringCell * (15.0 - 5.2 * b0.b)) * (0.14 + 1.25 * b0.r + 0.68 * b0.g) * (0.35 + 0.65 * ribFade);
    float3 ringColor = lerp(col0, lerp(col3, float3(1.0, 0.94, 0.90), 0.32), saturate(ringCore * 0.38 + b0.g * 0.42));
    float3 rings = ringColor * (ringCore * (0.34 + 1.75 * b0.r + 0.85 * b0.g) + ringHalo * 0.62);

    // 2. Low-Mid Offset Harmonic Sub-Rings (half-phase sleek neon ribs)
    float subCell = abs(frac(ringPhase + 0.5) - 0.5);
    float subW = 0.010 * (1.0 + z * 0.12);
    float subLine = (1.0 - smoothstep(subW * 0.6, subW * 2.4, subCell)) * ribFade;
    float subHalo = exp(-subCell * 19.0) * (0.08 + 0.78 * b1.b + 0.35 * b1.r) * (0.35 + 0.65 * ribFade);
    float3 subRings = col1 * (subLine * (0.18 + 1.25 * b1.r + 0.40 * b1.g) + subHalo * 0.45);

    // 3. High-Mid Longitudinal Side-Rails at the 8 octagonal vertices
    float cornerAngDist = abs(abs(aLoc) - sector * 0.5);
    float railMetric = cornerAngDist * max(rOct, 0.045);
    float railAA = max(0.0022, uViewport.w * 1.6);
    float railCore = 1.0 - smoothstep(railAA * 0.55, railAA * 2.5, railMetric);
    float railHalo = exp(-railMetric * 56.0) * (0.12 + 1.15 * b2.b + 0.45 * b2.r);
    float3 rails = lerp(col2, col1, 0.22) * (railCore * (0.30 + 1.45 * b2.r + 0.55 * b2.g) + railHalo * 0.50);

    // Subtle secondary mid-facet guide rails
    float midFacetMetric = abs(aLoc) * max(rOct, 0.045);
    float midRail = (1.0 - smoothstep(railAA * 0.5, railAA * 2.2, midFacetMetric)) * (0.05 + 0.36 * b1.r) * ribFade;
    rails += col1 * midRail * 0.38;

    // 4. Treble Sparkling Node Highlights at Ring x Corner-Rail Intersections
    float nodeZ = ringCell / max(ringFreq * 0.11, 0.04);
    float nodeA = railMetric * 24.0;
    float nodeD = sqrt(nodeZ * nodeZ + nodeA * nodeA);
    float nodeCore = exp(-nodeD * 4.8);
    float nodeCross = exp(-(abs(nodeZ) * 7.8 + abs(nodeA) * 2.4)) + exp(-(abs(nodeZ) * 2.4 + abs(nodeA) * 7.8));
    float trebleSpark = (0.12 + 1.45 * b3.r + 0.72 * b3.b + 0.65 * b3.g) * ribFade;
    float3 nodes = lerp(col3, float3(1.0, 0.97, 0.92), 0.38) * (nodeCore * 1.25 + nodeCross * 0.38) * trebleSpark;

    // Compose illuminated corridor with clean atmospheric distance fog
    float3 tunnelCol = (wallBase + wallGlow + rings + subRings + rails + nodes) * fog * nearFade;

    // 5. Elegant Vanishing-Point Portal Core (modulated by live DFT + Beat bloom)
    float rCenter = length(q0);
    float dftU = abs(ang) / AL_PI;
    float4 dft = AudioLinkDFT(dftU);
    float portalRingR = 0.056 + 0.016 * ch0.z + 0.020 * dft.g;
    float portalEdge = abs(rCenter - portalRingR);
    float portalRim = exp(-portalEdge * 105.0) * (0.42 + 1.10 * dft.g + 0.55 * ch0.w);
    float portalInnerDark = smoothstep(0.015, portalRingR * 0.92, rCenter);
    float portalMist = exp(-rCenter * 10.5) * (0.20 + 0.55 * ch0.z + 0.28 * ch1.z);
    float3 coreGlow = lerp(col1, col0, 0.45 + 0.35 * sin(ch0.x * 0.6)) * portalMist
        + lerp(col1, col3, 0.52) * portalRim;

    // Deep cosmic-obsidian void backdrop behind the aperture
    float3 voidBg = float3(0.008, 0.010, 0.020) + col2 * 0.016 * exp(-rCenter * 3.5);
    float3 col = voidBg + tunnelCol + coreGlow * (0.35 + 0.65 * portalInnerDark);

    // Subtle radial edge vignette + anti-banding dither
    float2 vc = pos / size - 0.5;
    col *= 1.0 - 0.30 * dot(vc, vc);
    col = alTonemap(col * 1.06);
    col += (alHash(pos * 1.37 + float2(1.1, 4.7)) - 0.5) * 0.004;
    return float4(saturate(col), 1.0);
}
"#;

/// Demo 2: ChronoTerrain ("声链地形")
/// 3D raymarched perspective AudioLink ridge terrain (lower 58%) where each depth row samples
/// delayed 4-band & DFT history with glowing wireframe elevation ridges, paired with a dark
/// atmospheric sky, radiant segmented ColorChord sun with DFT corona, and horizon waveform.
const HLSL_PS_AUDIOLINK_TERRAIN: &str = r#"
float terrainHeight(float wx, float wz, float4 ch0, out float bandMix, out float crestEnergy) {
    float delay01 = saturate((wz - 1.2) / 14.5) * (115.0 / 127.0);
    float4 b0 = AudioLinkBand(0u, delay01);
    float4 b1 = AudioLinkBand(1u, delay01);
    float4 b2 = AudioLinkBand(2u, delay01);
    float4 b3 = AudioLinkBand(3u, delay01);

    float ax = abs(wx);
    float dftU = saturate(ax / 7.2);
    float4 dft = AudioLinkDFT(dftU);

    // Sleek central canyon lane leading straight toward the sun, dramatic flanking mountain ridges
    float valley = smoothstep(0.65, 2.35, ax);
    float farRoll = smoothstep(0.0, 1.8, wz - 0.8);

    // Smooth harmonic spatial profile so ridges read as sculpted 3D mountain waves
    float waveA = 0.5 + 0.5 * cos(ax * 1.35 - 0.7);
    float waveB = 0.5 + 0.5 * sin(ax * 2.45 + wz * 0.42 - ch0.x * 0.65);
    float waveC = 0.5 + 0.5 * cos(ax * 0.65 - wz * 0.28 + 1.1);

    // Blend the 4 AudioLink derivative flux bands across lateral ridges + central bass pulse ripples
    float bassPulse = (0.68 * b0.r + 0.32 * b0.b) * (1.0 - valley * 0.35);
    float midRidge = ((0.65 * b1.r + 0.35 * b1.b) * 0.55 + (0.65 * b2.r + 0.35 * b2.b) * 0.45) * waveA;
    float treblePeak = (0.70 * b3.r + 0.30 * b3.b) * waveB * 0.62;
    float dftSculpt = dft.g * (0.45 + 0.55 * waveC);

    // Keep subtle sculptural silhouette even on quiet passages
    float baseSculpt = valley * (0.28 + 0.42 * waveA + 0.22 * waveC);
    float audioLift = valley * (1.05 * (0.65 * b0.r + 0.35 * b0.b) + 1.35 * midRidge + 0.62 * dftSculpt + 0.68 * treblePeak)
        + (1.0 - valley) * (0.18 * bassPulse * (0.5 + 0.5 * sin(wz * 1.6 - ch0.x * 2.2)));

    bandMix = saturate(ax / 6.2);
    crestEnergy = saturate(b0.r * 0.55 + b0.g * 0.25 + midRidge * 0.75 + dft.g * 0.35 + b3.r * 0.42);
    return (baseSculpt + audioLift) * farRoll;
}

float4 main(PSIn i) : SV_Target {
    float2 size = max(uViewport.xy, float2(1.0, 1.0));
    float2 pos = i.pos.xy;
    float2 uv = pos / size;

    float horizonY = 0.42;
    float2 p = float2((uv.x - 0.5) * uViewport.z, horizonY - uv.y);

    float4 ch0 = AudioLinkChrono(0u);
    float4 ch1 = AudioLinkChrono(1u);
    float4 ch2 = AudioLinkChrono(2u);
    float4 ch3 = AudioLinkChrono(3u);

    float3 col0 = AudioLinkTheme(0u);
    float3 col1 = AudioLinkTheme(1u);
    float3 col2 = AudioLinkTheme(2u);
    float3 col3 = AudioLinkTheme(3u);

    // ------------------------------------------------------------------------
    // 1. Atmospheric Dark Studio Sky + Radiant Segmented ColorChord Sun
    // ------------------------------------------------------------------------
    float skyT = saturate(p.y / max(horizonY, 0.01));
    float3 skyCol = lerp(float3(0.025, 0.022, 0.052), float3(0.008, 0.010, 0.022), pow(max(skyT, 1e-4), 0.65));

    // Horizon atmospheric bloom energized by Bass & Low-Mids
    float horBand = exp(-abs(p.y) * 14.0);
    float3 horizonTint = lerp(col2, col0, 0.48) * (0.28 + 0.48 * ch0.z) + col1 * (0.14 + 0.22 * ch1.z);
    skyCol += horizonTint * horBand * exp(-abs(p.x) * 1.15);

    // Crisp subtle starfield in upper sky
    if (p.y > 0.03) {
        float2 starCell = floor(pos * 0.16);
        float sh = alHash(starCell);
        if (sh > 0.992) {
            float2 sf = frac(pos * 0.16) - 0.5;
            float sd = length(sf);
            float tw = 0.55 + 0.45 * sin(ch3.x * 2.4 + sh * 120.0);
            float star = (1.0 - smoothstep(0.05, 0.24, sd)) * tw * smoothstep(0.03, 0.18, p.y);
            skyCol += lerp(float3(0.85, 0.92, 1.0), col3, 0.35) * star * (0.55 + 0.55 * ch3.z);
        }
    }

    // Radiant segmented AudioLink Sun above the horizon
    float2 sunCenter = float2(0.0, 0.155);
    float2 sp = p - sunCenter;
    float sunDist = length(sp);
    float sunRadius = 0.195 + 0.014 * ch0.z + 0.010 * ch0.w;

    // Outer DFT spectral corona halo radiating around the sun
    float sunAng = atan2(sp.y, sp.x);
    float coronaDftU = abs(sunAng) / AL_PI;
    float4 coronaDft = AudioLinkDFT(coronaDftU);
    float4 coronaCC = AudioLinkCCStrip(frac(coronaDftU * 0.75 + ch2.x * 0.04));
    float coronaReach = sunRadius + 0.025 + 0.095 * coronaDft.g + 0.035 * coronaDft.b;
    float coronaAura = exp(-max(sunDist - sunRadius, 0.0) * (10.5 - 3.5 * coronaDft.g))
        * smoothstep(coronaReach + 0.14, sunRadius * 0.92, sunDist);
    float3 coronaCol = lerp(col0, lerp(col3, coronaCC.rgb, 0.45), 0.5);
    skyCol += coronaCol * coronaAura * (0.34 + 0.62 * coronaDft.g + 0.35 * ch0.w);

    // Crisp DFT corona ring ticks just outside the sun rim
    float rimRing = exp(-abs(sunDist - (sunRadius + 0.014 + 0.038 * coronaDft.g)) * 135.0);
    skyCol += lerp(col3, float3(1.0, 0.96, 0.90), 0.45) * rimRing * (0.28 + 0.95 * coronaDft.r) * step(-0.01, p.y);

    // Sun disc with classic AudioLink horizontal scan-slices
    float sunAA = max(uViewport.w * 1.8, 0.002);
    float sunMask = (1.0 - smoothstep(sunRadius - sunAA, sunRadius + sunAA, sunDist)) * smoothstep(-0.004, 0.008, p.y);
    if (sunMask > 0.001) {
        float sunV = saturate((sp.y + sunRadius) / (2.0 * sunRadius));
        float4 sunCC = AudioLinkCCStrip(saturate(1.0 - sunV * 0.85));
        float3 sunGrad = lerp(col2, col0, smoothstep(0.05, 0.52, sunV));
        sunGrad = lerp(sunGrad, col3, smoothstep(0.45, 0.96, sunV));
        sunGrad = lerp(sunGrad, sunCC.rgb * 1.15, 0.22 * sunCC.a);

        // Clean horizontal retro-studio scan cuts across lower 58% of sun
        float cutRegion = smoothstep(0.62, 0.10, sunV);
        float stripePos = frac(sunV * 13.0 - ch0.x * 0.15);
        float cutWidth = (0.08 + 0.36 * cutRegion) * (1.0 - 0.18 * ch0.z);
        float sliceMask = smoothstep(cutWidth - 0.03, cutWidth + 0.03, stripePos);
        float finalSun = sunMask * lerp(1.0, sliceMask, step(0.02, cutRegion));
        skyCol = lerp(skyCol, sunGrad * (1.22 + 0.25 * ch0.z), finalSun);
    }

    // Horizon Stereo Waveform Trace (ALPASS_WAVEFORM) composited into the horizon plane
    // so foreground 3D mountain ridges cleanly occlude it for real parallax depth
    float4 wf = AudioLinkWave(uv.x);
    float wfScale = 0.044 * smoothstep(0.0, 0.10, uv.x) * smoothstep(1.0, 0.90, uv.x);
    float wfDistL = abs(p.y - 0.015 - wf.x * wfScale);
    float wfDistR = abs(p.y - 0.015 - wf.y * wfScale);
    float wfAA = max(uViewport.w * 2.2, 0.0025);
    float traceL = (1.0 - smoothstep(wfAA * 0.4, wfAA * 2.1, wfDistL)) + exp(-wfDistL * 110.0) * 0.35;
    float traceR = (1.0 - smoothstep(wfAA * 0.4, wfAA * 2.1, wfDistR)) + exp(-wfDistR * 110.0) * 0.35;
    float wfVis = 0.30 + 0.70 * saturate(ch0.z + ch1.z + ch2.z);
    skyCol += col1 * traceL * 0.65 * wfVis + col0 * traceR * 0.50 * wfVis;

    // ------------------------------------------------------------------------
    // 2. 3D Perspective Heightfield Raymarch for AudioLink Ridge Terrain
    // ------------------------------------------------------------------------
    float3 ro = float3(0.0, 1.55, 0.0);
    float3 rd = normalize(float3(p.x, p.y - 0.055, 1.28));

    bool hit = false;
    float hitT = 0.0;
    float hitH = 0.0;
    float hitBandMix = 0.0;
    float hitCrest = 0.0;

    if (rd.y < 0.24) {
        float t = 1.20;
        float prevT = t;
        float prevDiff = 1.0;

        [loop]
        for (int stepIdx = 0; stepIdx < 56; stepIdx++) {
            float3 rp = ro + rd * t;
            float bm = 0.0;
            float ce = 0.0;
            float h = terrainHeight(rp.x, rp.z, ch0, bm, ce);
            float diff = rp.y - h;
            if (diff <= 0.0) {
                // Binary search refinement for razor-sharp 3D silhouette & grid intersection
                float lo = prevT;
                float hi = t;
                [unroll]
                for (int r = 0; r < 5; r++) {
                    float midT = 0.5 * (lo + hi);
                    float3 mp = ro + rd * midT;
                    float mbm = 0.0;
                    float mce = 0.0;
                    float mh = terrainHeight(mp.x, mp.z, ch0, mbm, mce);
                    if (mp.y - mh <= 0.0) {
                        hi = midT;
                        hitH = mh;
                        hitBandMix = mbm;
                        hitCrest = mce;
                    } else {
                        lo = midT;
                    }
                }
                hitT = hi;
                hit = true;
                break;
            }
            prevT = t;
            prevDiff = diff;
            t += 0.10 + 0.038 * t;
            if (t > 17.5) {
                break;
            }
        }
        if (prevDiff < -999.0) {
            hit = false;
        }
    }

    float3 col = skyCol;

    if (hit) {
        float3 hp = ro + rd * hitT;
        float wz = hp.z;
        float wx = hp.x;

        // Analytic heightfield normal via finite difference for metallic dark-slope lighting
        float eps = 0.08;
        float bmX = 0.0;
        float ceX = 0.0;
        float bmZ = 0.0;
        float ceZ = 0.0;
        float hx = terrainHeight(wx + eps, wz, ch0, bmX, ceX);
        float hz = terrainHeight(wx, wz + eps, ch0, bmZ, ceZ);
        float3 nrm = normalize(float3(hitH - hx, eps, hitH - hz));

        float3 sunDir = normalize(float3(0.0, 0.32, 1.0));
        float ndl = saturate(dot(nrm, sunDir));
        float ndv = saturate(dot(nrm, -rd));
        float fresnel = pow(max(1.0 - ndv, 1e-4), 3.0);
        float grazingBoost = lerp(1.85, 1.0, smoothstep(0.08, 0.45, ndv));

        // Deep obsidian reflective terrain body
        float3 bodyCol = float3(0.010, 0.013, 0.028)
            + lerp(col2, col0, 0.45) * ndl * 0.15
            + lerp(col1, col3, 0.35) * fresnel * (0.14 + 0.26 * hitCrest);

        // Crisp anti-aliased 3D perspective wireframe grid aligned to AudioLink delay rows
        float gridX = abs(frac(wx * 1.15 + 0.5) - 0.5);
        float gridZ = abs(frac(wz * 1.05 - ch0.x * 0.72 + 0.5) - 0.5);
        float aaX = clamp((0.015 + wz * 0.0055) * grazingBoost, 0.015, 0.16);
        float aaZ = clamp((0.017 + wz * 0.0068) * grazingBoost, 0.017, 0.18);

        float lineX = 1.0 - smoothstep(aaX * 0.40, aaX * 1.90, gridX);
        float lineZ = 1.0 - smoothstep(aaZ * 0.40, aaZ * 1.90, gridZ);
        float gridMask = max(lineX * 0.85, lineZ);

        // Soft glowing grid halo
        float glowX = exp(-gridX * 19.0) * 0.28;
        float glowZ = exp(-gridZ * 17.0) * 0.42;

        // Color transition: electric cyan valley -> neon violet slopes -> crimson/amber peaks
        float3 gridCol = lerp(col1, col2, smoothstep(0.10, 0.55, hitBandMix));
        gridCol = lerp(gridCol, col0, smoothstep(0.35, 1.10, hitH));
        gridCol = lerp(gridCol, col3, smoothstep(1.05, 1.85, hitH) * (0.45 + 0.55 * hitCrest));

        // Central bass highway accent rails
        float laneRail = exp(-abs(abs(wx) - 0.92) * 15.0);
        float3 laneGlow = lerp(col1, col3, 0.30) * laneRail * (0.28 + 0.88 * ch0.z);

        // Elevation crest rim highlight
        float crestGlow = smoothstep(0.60, 1.70, hitH) * (0.16 + 0.52 * hitCrest);

        float3 terrCol = bodyCol
            + gridCol * (gridMask * (0.78 + 1.18 * hitCrest) + (glowX + glowZ) * (0.34 + 0.52 * hitCrest))
            + laneGlow
            + lerp(col0, col3, 0.55) * crestGlow * 0.42;

        // Smooth perspective horizon fog blending distant terrain seamlessly into radiant haze
        float fog = exp(-max(wz - 2.2, 0.0) * 0.155);
        float3 fogCol = lerp(float3(0.018, 0.015, 0.038), horizonTint * 0.62, exp(-abs(p.x) * 1.15));
        col = lerp(fogCol, terrCol, fog);
    }

    // Subtle edge vignette + dither
    float2 vc = uv - 0.5;
    col *= 1.0 - 0.24 * dot(vc, vc);
    col = alTonemap(col * 1.08);
    col += (alHash(pos * 1.29 + float2(2.3, 7.1)) - 0.5) * 0.004;
    return float4(saturate(col), 1.0);
}
"#;

/// Demo 3: ColorChordMatrix ("色弦矩阵")
/// Geometric hexagonal AudioLink LED tile wall driven by radial 128-frame delay rings,
/// 4-band interference, and ColorChord harmonic strip, plus a crisp bottom-right inset
/// Live `_AudioTexture` Bus Monitor HUD reading all bus rows directly from GPU SRV `t0`.
const HLSL_PS_AUDIOLINK_MATRIX: &str = r#"
// Exact integer-quantized flat-top hexagonal lattice (zero fp32 cell-ID seam flicker).
float4 hexCoords(float2 uv) {
    float2 r = float2(1.0, 1.7320508);
    float2 h = r * 0.5;
    float2 ca = floor(uv / r);
    float2 cb = floor((uv - h) / r);
    float2 a = uv - (ca + 0.5) * r;
    float2 b = (uv - h) - (cb + 0.5) * r;
    if (dot(a, a) < dot(b, b)) {
        return float4(a.x, a.y, (ca.x + 0.5) * r.x, (ca.y + 0.5) * r.y);
    }
    return float4(b.x, b.y, (cb.x + 1.0) * r.x, (cb.y + 1.0) * r.y);
}

float hexEdgeDist(float2 p) {
    float2 a = abs(p);
    return max(dot(a, normalize(float2(1.0, 1.7320508))), a.x);
}

float sdRoundedBox(float2 p, float2 b, float r) {
    float2 q = abs(p) - b + r;
    return length(max(q, 0.0)) + min(max(q.x, q.y), 0.0) - r;
}

float4 main(PSIn i) : SV_Target {
    float2 size = max(uViewport.xy, float2(1.0, 1.0));
    float2 pos = i.pos.xy;
    float2 uv = pos / size;
    float2 p = (pos - 0.5 * size) * uViewport.w;

    float4 ch0 = AudioLinkChrono(0u);
    float4 ch1 = AudioLinkChrono(1u);
    float4 ch2 = AudioLinkChrono(2u);
    float4 ch3 = AudioLinkChrono(3u);

    float3 col0 = AudioLinkTheme(0u);
    float3 col1 = AudioLinkTheme(1u);
    float3 col2 = AudioLinkTheme(2u);
    float3 col3 = AudioLinkTheme(3u);

    // ------------------------------------------------------------------------
    // 1. Geometric Hexagonal AudioLink LED Tile Field
    // ------------------------------------------------------------------------
    float hexScale = 12.2;
    float4 hc = hexCoords(p * hexScale);
    float2 localP = hc.xy;
    float2 cellCenter = hc.zw / hexScale;

    float dist = length(cellCenter);
    float ang = atan2(cellCenter.y, cellCenter.x);
    // Symmetric periodic angle in [0..1] eliminates any +/-PI branch-cut discontinuity
    float angSym = abs(ang) / AL_PI;

    // Radial delay-line lookup: concentric waves march outward directly from _AudioTexture
    float delay01 = saturate(dist * 1.15) * (115.0 / 127.0);
    float4 b0 = AudioLinkBand(0u, delay01);
    float4 b1 = AudioLinkBand(1u, saturate(delay01 + 0.06));
    float4 b2 = AudioLinkBand(2u, delay01);
    float4 b3 = AudioLinkBand(3u, saturate(delay01 * 0.72));

    // Harmonic ColorChord strip lookup + Theme harmonization
    float ccU = frac(dist * 0.65 + angSym * 0.45 + ch2.x * 0.025);
    float4 cc = AudioLinkCCStrip(ccU);
    float4 dftCell = AudioLinkDFT(saturate(dist * 1.08));

    // Crisp radial AudioLink wavefront rings + 6-fold harmonic sectors on dark obsidian ground
    float ringWave = pow(max(0.5 + 0.5 * cos(dist * 24.0 - ch0.x * 2.2), 1e-4), 2.2);
    float sectorWave = pow(max(0.5 + 0.5 * cos(ang * 6.0 + ch1.x * 0.80 - dist * 5.0), 1e-4), 1.8);
    float shimmer = pow(max(0.5 + 0.5 * sin(dot(hc.zw, float2(1.73, 2.41)) + ch3.x * 2.3), 1e-4), 2.6);

    float bassPulse = (0.72 * b0.r + 0.28 * b0.b) * (0.28 + 0.72 * ringWave) + b0.g * 0.55;
    float lowMidPulse = (0.68 * b1.r + 0.32 * b1.b) * (0.22 + 0.78 * sectorWave);
    float highMidPulse = (0.68 * b2.r + 0.32 * b2.b) * (0.30 + 0.70 * dftCell.g);
    float trebleSpark = (0.68 * b3.r + 0.32 * b3.g) * shimmer;

    float rawEnergy = bassPulse * 0.68 + lowMidPulse * 0.46 + highMidPulse * 0.38 + trebleSpark * 0.44;
    // High-contrast studio power curve so quiet valleys remain dark machined obsidian
    float tileEnergy = pow(saturate(rawEnergy), 1.45);
    float rimEnergy = saturate(highMidPulse * 0.90 + bassPulse * 0.80 + trebleSpark * 0.95);

    // Vivid saturated ColorChord + AudioLink Theme palette per hex module
    float3 themeBlend = lerp(col0, col1, saturate(sectorWave * 0.80 + lowMidPulse * 0.40));
    themeBlend = lerp(themeBlend, col2, smoothstep(0.18, 0.72, dist) * 0.58);
    themeBlend = lerp(themeBlend, col3, saturate(trebleSpark * 0.85));
    // Boost ColorChord saturation cleanly without desaturating toward gray
    float ccMax = max(cc.r, max(cc.g, cc.b));
    float3 ccVivid = (ccMax > 0.05) ? pow(saturate(cc.rgb / ccMax), 1.35) : themeBlend;
    float3 tileHue = pow(saturate(lerp(themeBlend, ccVivid, saturate(cc.a * 0.62))), 1.12);

    // Precision hex tile bezel, recessed obsidian glass, crisp neon rim, and glowing LED diffuser
    float hd = hexEdgeDist(localP);
    float pxHex = hexScale * uViewport.w;
    float groutMask = 1.0 - smoothstep(0.452 - pxHex * 1.4, 0.466 + pxHex * 1.0, hd);
    float innerRim = (1.0 - smoothstep(0.010, 0.034 + pxHex * 1.4, abs(hd - 0.410))) * groutMask;
    float bevelSheen = smoothstep(0.18, -0.35, localP.y) * innerRim;
    float coreDiffuser = exp(-dot(localP, localP) * (8.5 - 3.6 * tileEnergy)) * groutMask;
    float centerDiode = exp(-dot(localP, localP) * 42.0) * groutMask;

    // Deep obsidian grout + architectural dark-glass tile base
    float3 col = float3(0.006, 0.008, 0.016);
    float3 tileBase = float3(0.016, 0.021, 0.038) * (0.68 + 0.32 * (1.0 - hd * 1.65))
        + float3(0.035, 0.048, 0.075) * bevelSheen * 0.45;

    float3 tileLit = tileBase
        + tileHue * coreDiffuser * (0.08 + 1.55 * tileEnergy)
        + lerp(tileHue, col3, 0.16) * innerRim * (0.10 + 1.12 * rimEnergy)
        + lerp(tileHue, float3(1.0, 0.96, 0.92), 0.20) * centerDiode * (0.04 + 1.05 * pow(tileEnergy, 1.45));

    // Central bass emitter focal halo
    float centerGlow = exp(-dist * 5.8) * (0.14 + 0.48 * ch0.z + 0.40 * ch0.w);
    col = lerp(col, tileLit, groutMask);
    col += lerp(col0, col3, 0.28) * centerGlow * 0.45;

    // Gentle vignette before HUD so HUD stays crisp and legible
    float2 vc = uv - 0.5;
    col *= 1.0 - 0.30 * dot(vc, vc);
    col = alTonemap(col * 1.10);

    // ------------------------------------------------------------------------
    // 2. Bottom-Right Live _AudioTexture Bus Monitor HUD (~24% W x 21% H)
    // ------------------------------------------------------------------------
    float2 hudMin = float2(0.735, 0.755);
    float2 hudMax = float2(0.975, 0.965);
    float2 hudCenterPx = 0.5 * (hudMin + hudMax) * size;
    float2 hudHalfPx = 0.5 * (hudMax - hudMin) * size;
    float hudRadiusPx = max(6.0, size.y * 0.015);
    float hudSd = sdRoundedBox(pos - hudCenterPx, hudHalfPx, hudRadiusPx);

    // Soft outer drop shadow around the HUD glass panel
    float shadow = exp(-max(hudSd, 0.0) * 0.14) * 0.62;
    col *= 1.0 - shadow * step(0.0, hudSd);

    if (hudSd < 2.0) {
        float panelMask = 1.0 - smoothstep(-1.0, 1.0, hudSd);
        float borderMask = 1.0 - smoothstep(0.2, 1.6, abs(hudSd + 0.6));

        // Dark studio obsidian glass backdrop
        float3 hudBg = lerp(col * 0.18, float3(0.018, 0.023, 0.040), 0.92);

        // Inner padded content coordinates huv in [0..1]^2
        float2 pad = float2(0.010, 0.014);
        float2 innerMin = hudMin + pad;
        float2 innerMax = hudMax - pad;
        float2 huv = (uv - innerMin) / max(innerMax - innerMin, float2(1e-4, 1e-4));

        if (huv.x >= 0.0 && huv.x <= 1.0 && huv.y >= 0.0 && huv.y <= 1.0) {
            // Subtle vertical time-grid ticks + crisp horizontal section hairlines
            float gridTick = 1.0 - smoothstep(0.0, 0.010, abs(frac(huv.x * 4.0) - 0.5));
            hudBg += float3(0.03, 0.04, 0.06) * gridTick * 0.45;
            float div1 = 1.0 - smoothstep(0.0, 0.008, abs(huv.y - 0.515));
            float div2 = 1.0 - smoothstep(0.0, 0.008, abs(huv.y - 0.745));
            float div3 = 1.0 - smoothstep(0.0, 0.008, abs(huv.y - 0.915));
            hudBg += float3(0.16, 0.20, 0.28) * max(div1, max(div2, div3)) * 0.55;

            // (A) Top 50%: 4 AudioLink Derivative-Flux Delay Strips (Rows 0..3: Bass, LowMid, HighMid, Treble)
            if (huv.y < 0.50) {
                float bandF = (huv.y / 0.50) * 4.0;
                uint bandIdx = min((uint)floor(bandF), 3u);
                float localY = frac(bandF);
                float laneMask = smoothstep(0.04, 0.10, localY) * smoothstep(0.96, 0.90, localY);

                // Map interior of lane cleanly to [0.0 (floor) .. 1.0 (ceiling)]
                float barY = saturate((0.92 - localY) / 0.82);

                // Subtle reference gridlines at 0.5 and 1.0 + clean dark baseline at 0.0
                float gridMid = (1.0 - smoothstep(0.0, 0.055, abs(barY - 0.5))) * laneMask;
                float gridTop = (1.0 - smoothstep(0.0, 0.055, abs(barY - 1.0))) * laneMask;
                float gridBase = (1.0 - smoothstep(0.0, 0.055, barY)) * laneMask;
                float dashMask = 0.55 + 0.45 * step(0.45, frac(huv.x * 24.0));

                float4 bd = AudioLinkBand(bandIdx, huv.x);
                float3 bCol = AudioLinkTheme(bandIdx);
                float pulse = saturate(bd.r);
                float edge = saturate(bd.g);

                // Clean dark valleys (0.0) with crisp rhythmic flux peaks & bright leading edges
                float hasPulse = smoothstep(0.008, 0.035, pulse);
                float fill = smoothstep(barY - 0.05, barY + 0.02, pulse) * hasPulse * laneMask;
                float vertGrad = 0.42 + 0.58 * saturate(barY / max(pulse, 0.08));
                float crestLine = (1.0 - smoothstep(0.0, 0.085, abs(barY - pulse))) * hasPulse * laneMask;
                float edgeHit = edge * fill * 0.55;

                hudBg += float3(0.11, 0.14, 0.22) * (gridMid * 0.42 * dashMask + gridTop * 0.34 + gridBase * 0.30)
                    + bCol * (fill * vertGrad * 0.86)
                    + lerp(bCol, float3(1.0, 0.98, 0.95), 0.62) * (crestLine * 0.92 + edgeHit);
            }
            // (B) Middle 20%: Live 128-bin DFT Spectrum (Row 4, ALPASS_DFT)
            else if (huv.y >= 0.53 && huv.y < 0.73) {
                float localY = (huv.y - 0.53) / 0.20;
                float barY = 1.0 - localY;
                float4 dft = AudioLinkDFT(huv.x);
                float4 stripC = AudioLinkCCStrip(huv.x);
                float3 specCol = lerp(lerp(col1, col0, huv.x), stripC.rgb * 1.20, saturate(stripC.a * 0.65));

                float fill = smoothstep(barY - 0.05, barY + 0.02, saturate(dft.g));
                float peak = 1.0 - smoothstep(0.0, 0.09, abs(barY - saturate(dft.b)));
                hudBg += float3(0.012, 0.016, 0.028)
                    + specCol * fill * 0.90
                    + lerp(col3, float3(1.0, 1.0, 1.0), 0.45) * peak * 0.85;
            }
            // (C) Lower 15%: Live Stereo Waveform Oscilloscope (Row 5, ALPASS_WAVEFORM)
            else if (huv.y >= 0.76 && huv.y < 0.90) {
                float localY = ((huv.y - 0.76) / 0.14) * 2.0 - 1.0;
                float4 wf = AudioLinkWave(huv.x);
                float zeroLine = 1.0 - smoothstep(0.0, 0.08, abs(localY));
                float traceL = 1.0 - smoothstep(0.02, 0.16, abs(localY - wf.x * 0.85));
                float traceR = 1.0 - smoothstep(0.02, 0.16, abs(localY - wf.y * 0.85));
                hudBg += float3(0.08, 0.10, 0.16) * zeroLine * 0.45
                    + col1 * traceL * 0.95
                    + col0 * traceR * 0.85;
            }
            // (D) Bottom 7%: 4 Theme Color Swatch Blocks + Live ColorChord Strip (Rows 7 & 8)
            else if (huv.y >= 0.93) {
                if (huv.x < 0.42) {
                    float swF = (huv.x / 0.42) * 4.0;
                    uint swIdx = min((uint)floor(swF), 3u);
                    float gap = smoothstep(0.06, 0.14, frac(swF)) * smoothstep(0.94, 0.86, frac(swF));
                    hudBg = lerp(hudBg, AudioLinkTheme(swIdx), gap);
                } else if (huv.x > 0.46) {
                    float ccPos = (huv.x - 0.46) / 0.54;
                    float4 ccHud = AudioLinkCCStrip(ccPos);
                    float cMax = max(ccHud.r, max(ccHud.g, ccHud.b));
                    float3 cCol = (cMax > 0.05) ? (ccHud.rgb / cMax) : ccHud.rgb;
                    hudBg = lerp(hudBg, cCol * (0.45 + 0.55 * ccHud.a), 0.95);
                }
            }
        }

        // Crisp translucent studio bezel border on HUD
        float3 borderCol = lerp(float3(0.55, 0.65, 0.80), col1, 0.35);
        hudBg = lerp(hudBg, borderCol, borderMask * 0.55);
        col = lerp(col, saturate(hudBg), panelMask);
    }

    col += (alHash(pos * 1.41 + float2(3.7, 1.9)) - 0.5) * 0.004;
    return float4(saturate(col), 1.0);
}
"#;

/// Demo 4: MinimalLines ("纯线波纹")
/// Architectural rigid horizontal light-conduit bars on deep matte obsidian (#06070B):
/// 8 dead-straight 30px-tall horizontal rails (`y = yCenter`, zero wave deformation) with
/// matte dark body (#10131C), crisp 1px bevels (#1D2232), and precision end caps (`4%..96%` W).
/// Completely calm dark rails at rest; AudioLink derivative flux sends bright luminous segments
/// gliding left-to-right through each rigid 30px conduit with restrained edge light spill.
const HLSL_PS_MINIMAL_LINES: &str = r#"
float4 minimalBarCubic(uint band, float xTex) {
    float x = clamp(xTex, 0.0, 127.0);
    uint y = min(band, 3u);
    uint x0 = (uint)floor(x);
    uint x1 = min(x0 + 1u, 127u);
    float f = frac(x);
    float s = f * f * (3.0 - 2.0 * f);
    return lerp(AudioLinkData(uint2(x0, y)), AudioLinkData(uint2(x1, y)), s);
}

// Unit-spaced C1-smooth Gaussian filter (step = 1.0 texel <= Nyquist) eliminates
// picket-fence comb ripples so each transient renders as one sleek luminous light segment.
float4 minimalBarSmooth(uint band, float xTex) {
    float4 acc = minimalBarCubic(band, xTex) * 0.26;
    acc += (minimalBarCubic(band, xTex - 1.0) + minimalBarCubic(band, xTex + 1.0)) * 0.21;
    acc += (minimalBarCubic(band, xTex - 2.0) + minimalBarCubic(band, xTex + 2.0)) * 0.12;
    acc += (minimalBarCubic(band, xTex - 3.0) + minimalBarCubic(band, xTex + 3.0)) * 0.04;
    return acc;
}

float4 main(PSIn i) : SV_Target {
    float2 size = max(uViewport.xy, float2(1.0, 1.0));
    float2 pos = i.pos.xy;
    float2 uv = pos / size;
    float W = size.x;
    float H = size.y;

    float3 theme[4];
    theme[0] = AudioLinkTheme(0u);
    theme[1] = AudioLinkTheme(1u);
    theme[2] = AudioLinkTheme(2u);
    theme[3] = AudioLinkTheme(3u);

    // Deep matte obsidian canvas (#06070B) with subtle studio poise
    float3 col = float3(0.024, 0.027, 0.043);
    float2 vc = uv - 0.5;
    col *= 1.0 - 0.14 * dot(vc, vc);

    // Exact 30.0px rigid bar height at 720p+ (scales proportionally below 720p so 8 bars never collide)
    float scaleY = min(H / 720.0, 1.0);
    float halfH = 15.0 * scaleY;
    float pitch = H * 0.105;

    float xLeft = floor(0.04 * W + 0.5);
    float xRight = floor(0.96 * W + 0.5);
    float barW = max(xRight - xLeft, 1.0);
    float xCenter = 0.5 * (xLeft + xRight);
    float rCap = clamp(halfH * 0.18, 1.0, 2.5);
    float2 boxHalf = float2(0.5 * barW, halfH);

    float spillScale = max(14.0 * scaleY, 2.0);
    float spillCutoff = halfH + spillScale * 3.8;

    [unroll]
    for (int idx = 0; idx < 8; idx++) {
        // Strictly straight horizontal bar centered at yCenter (ZERO vertical displacement or deformation)
        float yCenter = floor(0.5 * H + ((float)idx - 3.5) * pitch + 0.5);
        float dy = abs(pos.y - yCenter);

        if (dy < spillCutoff) {
            float2 rel = float2(pos.x - xCenter, pos.y - yCenter);
            float2 qBox = abs(rel) - (boxHalf - float2(rCap, rCap));
            float sdBar = length(max(qBox, 0.0)) + min(max(qBox.x, qBox.y), 0.0) - rCap;
            float barMask = 1.0 - smoothstep(-0.55, 0.55, sdBar);

            uint band = (uint)idx & 3u;
            float phaseOff = (float)(idx >> 2) * 10.0;
            float u = saturate((pos.x - xLeft) / barW);
            float delayTex = clamp(u * 116.0 + phaseOff, 0.0, 127.0);

            float4 bd = minimalBarSmooth(band, delayTex);
            float pulse = saturate(bd.r * 1.15);
            float edge = saturate(
                minimalBarCubic(band, delayTex).g * 0.50
                    + (minimalBarCubic(band, delayTex - 0.85).g
                        + minimalBarCubic(band, delayTex + 0.85).g)
                        * 0.25
            );
            float glowSeg = smoothstep(0.06, 0.72, pulse);

            float3 themeCol = theme[band];

            // Resting architectural conduit: matte #10131C body + crisp 1px #1D2232 top/bottom bevel & end caps
            float normDy = saturate(dy / max(halfH, 1.0));
            float groove = 0.88 + 0.14 * (normDy * normDy);
            float3 railBody = float3(0.063, 0.075, 0.110) * groove;
            float bevelMask = 1.0 - smoothstep(0.0, 1.15, abs(sdBar + 0.75));
            float topCatch = (rel.y < 0.0) ? 1.14 : 0.88;
            float capEdge = 1.0 - smoothstep(1.5, 4.5, min(pos.x - xLeft, xRight - pos.x));
            float3 railCol = lerp(
                railBody,
                float3(0.114, 0.133, 0.196) * topCatch,
                saturate(bevelMask + capEdge * 0.35)
            );

            // Traveling luminous light segment gliding strictly inside the rigid 30px bar
            float coreProfile = pow(max(1.0 - normDy, 1e-4), 0.55);
            float3 segTint = lerp(themeCol, float3(0.96, 0.98, 1.00), 0.55 * coreProfile);
            float3 leadEdge = lerp(themeCol, float3(1.00, 0.99, 0.98), 0.72)
                * (edge * 0.25 * (0.35 + 0.65 * coreProfile));
            float3 litAdd = segTint * (0.50 + 1.05 * coreProfile) * glowSeg
                + leadEdge * smoothstep(0.03, 0.22, pulse)
                + lerp(themeCol, float3(0.96, 0.98, 1.00), 0.35) * bevelMask * glowSeg * 0.55;

            col = lerp(col, railCol + litAdd, barMask);

            // Restrained soft ambient light spill right outside the lit segment without deforming bar edges
            float outDist = max(sdBar, 0.0);
            float spill = exp(-outDist / spillScale) * (1.0 - barMask) * glowSeg * 0.22;
            col += themeCol * spill;
        }
    }

    col = alTonemap(col);
    float n1 = alHash(pos + float2(0.51, 2.13));
    float n2 = alHash(pos + float2(6.37, 4.19));
    col += (n1 + n2 - 1.0) * (1.0 / 255.0);
    return float4(saturate(col), 1.0);
}
"#;

/// Demo 5: ContourLines ("等高线谱")
/// Architectural topographic contour elevation print on deep matte slate-black (#08090E).
/// C1-smooth 2D scalar heightfield sculpted by 4 gently drifting Gaussian topographic basins
/// whose elevations lift smoothly via spatially filtered delayed derivative pulses + slow
/// Chronotensity drift, rendered as razor-sharp `fwidth` major (1.2px) and minor (0.7px) isolines.
const HLSL_PS_CONTOUR_LINES: &str = r#"
float4 audioLinkCubic(uint band, float xTex) {
    float x = clamp(xTex, 0.0, 127.0);
    uint y = min(band, 3u);
    uint x0 = (uint)floor(x);
    uint x1 = min(x0 + 1u, 127u);
    float f = frac(x);
    float s = f * f * (3.0 - 2.0 * f);
    return lerp(AudioLinkData(uint2(x0, y)), AudioLinkData(uint2(x1, y)), s);
}

float4 sampleSmoothContourBand(uint band, float delay01) {
    // 7-tap Hermite-interpolated Gaussian kernel along delay yields C1-smooth cartographic curves
    float x = saturate(delay01) * 127.0;
    float4 acc = audioLinkCubic(band, x) * 0.24;
    acc += (audioLinkCubic(band, x - 3.5) + audioLinkCubic(band, x + 3.5)) * 0.19;
    acc += (audioLinkCubic(band, x - 7.5) + audioLinkCubic(band, x + 7.5)) * 0.12;
    acc += (audioLinkCubic(band, x - 12.0) + audioLinkCubic(band, x + 12.0)) * 0.07;
    return acc;
}

float evalContourHeight(
    float2 p,
    float4 ch0, float4 ch1, float4 ch2, float4 ch3,
    float3 t0, float3 t1, float3 t2, float3 t3,
    out float fluxRidge,
    out float3 ridgeTint
) {
    // 4 gently drifting topographic summits driven by slow Chronotensity orbits
    float2 c0 = float2(-0.36, -0.05) + float2(cos(ch0.x * 0.11) * 0.07, sin(ch0.x * 0.09) * 0.05);
    float2 c1 = float2( 0.05, -0.17) + float2(sin(ch1.x * 0.10) * 0.08, cos(ch1.x * 0.12) * 0.05);
    float2 c2 = float2( 0.37,  0.07) + float2(cos(ch2.x * 0.09 + 1.2) * 0.07, sin(ch2.x * 0.11) * 0.06);
    float2 c3 = float2(-0.08,  0.21) + float2(sin(ch3.x * 0.13 + 2.1) * 0.07, cos(ch3.x * 0.10) * 0.05);

    float r0 = length(p - c0);
    float r1 = length(p - c1);
    float r2 = length(p - c2);
    float r3 = length(p - c3);

    // Gentle spatial delay gradient across each basin (smooth rolling hills, zero shockwave cliffs)
    float4 b0 = sampleSmoothContourBand(0u, saturate(r0 * 0.42) * (92.0 / 127.0));
    float4 b1 = sampleSmoothContourBand(1u, saturate(r1 * 0.42) * (92.0 / 127.0));
    float4 b2 = sampleSmoothContourBand(2u, saturate(r2 * 0.42) * (92.0 / 127.0));
    float4 b3 = sampleSmoothContourBand(3u, saturate(r3 * 0.42) * (92.0 / 127.0));

    // Smooth cartographic base landform (gentle architectural relief even at rest)
    float g0 = exp(-r0 * r0 * 4.2);
    float g1 = exp(-r1 * r1 * 5.0);
    float g2 = exp(-r2 * r2 * 4.5);
    float g3 = exp(-r3 * r3 * 5.4);

    // Subtle harmonic topographic terrain folds so isolines bend organically like Swiss maps
    float fold = 0.085 * sin(p.x * 2.5 + p.y * 1.6 + ch0.y * 0.08) * cos(p.y * 2.3 - p.x * 1.4)
        + 0.045 * cos(p.x * 4.2 - p.y * 3.1);

    float baseH = g0 * 0.44 + g1 * 0.38 + g2 * 0.40 + g3 * 0.34 + fold;

    // Smooth derivative flux elevation lift per topographic basin
    float lift0 = g0 * (0.62 * b0.r + 0.46 * b0.b) + exp(-r0 * r0 * 1.6) * (0.20 * b0.b);
    float lift1 = g1 * (0.58 * b1.r + 0.42 * b1.b) + exp(-r1 * r1 * 1.8) * (0.18 * b1.b);
    float lift2 = g2 * (0.56 * b2.r + 0.40 * b2.b) + exp(-r2 * r2 * 1.8) * (0.18 * b2.b);
    float lift3 = g3 * (0.52 * b3.r + 0.38 * b3.b) + exp(-r3 * r3 * 2.0) * (0.16 * b3.b);

    float totalLift = lift0 + lift1 + lift2 + lift3;
    fluxRidge = saturate(totalLift * 1.35);
    float wSum = totalLift + 1e-4;
    ridgeTint = (t0 * lift0 + t1 * lift1 + t2 * lift2 + t3 * lift3) / wSum;

    return baseH + totalLift;
}

float4 main(PSIn i) : SV_Target {
    float2 size = max(uViewport.xy, float2(1.0, 1.0));
    float2 pos = i.pos.xy;
    float2 uv = pos / size;
    float2 p = (pos - 0.5 * size) * uViewport.w;

    float4 ch0 = AudioLinkChrono(0u);
    float4 ch1 = AudioLinkChrono(1u);
    float4 ch2 = AudioLinkChrono(2u);
    float4 ch3 = AudioLinkChrono(3u);

    float3 t0 = AudioLinkTheme(0u);
    float3 t1 = AudioLinkTheme(1u);
    float3 t2 = AudioLinkTheme(2u);
    float3 t3 = AudioLinkTheme(3u);

    float fluxRidge = 0.0;
    float3 ridgeTint = float3(0.85, 0.72, 0.55);
    float h = evalContourHeight(p, ch0, ch1, ch2, ch3, t0, t1, t2, t3, fluxRidge, ridgeTint);

    // Spacious Swiss cartographic contour intervals computed cleanly in uniform flow via fwidth
    const float LEVELS = 12.0;
    float scMin = h * LEVELS;
    float fwMin = max(fwidth(scMin), 1e-4);
    float dMin = abs(frac(scMin + 0.5) - 0.5) / fwMin;
    float aaMin = saturate(1.25 - fwMin * 1.35);
    float minorLine = (1.0 - smoothstep(0.22, 0.92, dMin)) * aaMin;

    // Major index contours every 4th elevation tier (1.2px crisp matte ivory)
    float scMaj = h * (LEVELS * 0.25);
    float fwMaj = max(fwidth(scMaj), 1e-4);
    float dMaj = abs(frac(scMaj + 0.5) - 0.5) / fwMaj;
    float aaMaj = saturate(1.30 - fwMaj * 1.20);
    float majorLine = (1.0 - smoothstep(0.55, 1.45, dMaj)) * aaMaj;

    // Matte slate-black archival print ground (#08090E) + subtle hypsometric elevation wash
    float3 bg = float3(0.031, 0.035, 0.055);
    float3 elevTint = float3(0.024, 0.028, 0.044) * saturate(h * 0.65);

    // Restrained matte ivory / warm stone & muted slate-blue palette
    float3 warmAccent = lerp(float3(0.90, 0.75, 0.56), ridgeTint, 0.36);
    float3 minorCol = lerp(float3(0.32, 0.39, 0.49), lerp(float3(0.74, 0.76, 0.78), warmAccent, 0.34), fluxRidge);
    float3 majorCol = lerp(float3(0.76, 0.74, 0.69), lerp(float3(0.97, 0.94, 0.88), warmAccent, 0.38), fluxRidge);

    // Subtle warm contour glow strictly along elevated flux ridges
    float ridgeGlow = exp(-dMaj * 0.42) * fluxRidge * 0.32 * aaMaj;

    // Clean architectural print margin frame fade
    float frameFade = smoothstep(0.028, 0.060, uv.x) * smoothstep(0.972, 0.940, uv.x)
        * smoothstep(0.042, 0.075, uv.y) * smoothstep(0.958, 0.925, uv.y);

    float3 col = bg + elevTint * frameFade
        + minorCol * minorLine * (0.46 + 0.46 * fluxRidge) * frameFade
        + majorCol * majorLine * (0.76 + 0.56 * fluxRidge) * frameFade
        + warmAccent * ridgeGlow * frameFade;

    // Crisp 1px cartographic border inset
    float borderX = min(uv.x, 1.0 - uv.x);
    float borderY = min(uv.y, 1.0 - uv.y);
    float bDistPx = min(abs(borderX - 0.032) * size.x, abs(borderY - 0.048) * size.y);
    float inBox = step(0.031, borderX) * step(0.047, borderY);
    float borderLine = (1.0 - smoothstep(0.35, 1.25, bDistPx)) * inBox;
    col += float3(0.15, 0.18, 0.24) * borderLine * 0.42;

    float2 vc = uv - 0.5;
    col *= 1.0 - 0.22 * dot(vc, vc);
    col = alTonemap(col);
    float n1 = alHash(pos + float2(1.13, 3.41));
    float n2 = alHash(pos + float2(5.29, 0.83));
    col += (n1 + n2 - 1.0) * (1.2 / 255.0);
    return float4(saturate(col), 1.0);
}
"#;

/// Demo 6: ConcentricRings ("同心圆脉冲")
/// Pure minimal geometric concentric circles on deep ink-black (#06070B), spaced cleanly from
/// radius 0.04 to 0.95 (aspect-corrected). Each ring samples `_AudioTexture` at
/// `delay = ring_radius * 116.0` across interleaved harmonic frequency tracks so every kick,
/// snare, or hi-hat launches a crisp 1px luminous ring expanding outward across the viewport.
const HLSL_PS_CONCENTRIC_RINGS: &str = r#"
float4 main(PSIn i) : SV_Target {
    float2 size = max(uViewport.xy, float2(1.0, 1.0));
    float2 pos = i.pos.xy;
    float2 uv = pos / size;
    float2 p = (pos - 0.5 * size) * uViewport.w;

    float r = length(p);
    float ang = atan2(p.y, p.x);
    float px = max(uViewport.w, 1e-4);

    float4 ch0 = AudioLinkChrono(0u);
    float3 t0 = AudioLinkTheme(0u);
    float3 t1 = AudioLinkTheme(1u);
    float3 t2 = AudioLinkTheme(2u);
    float3 t3 = AudioLinkTheme(3u);

    // Deep ink-black ground (#06070B)
    float3 col = float3(0.024, 0.027, 0.043);
    col += float3(0.012, 0.015, 0.024) * exp(-r * 3.8);

    // Whisper-faint cardinal axis hairlines framing the geometric center
    float axisDist = min(abs(p.x), abs(p.y)) / px;
    float axisLine = (1.0 - smoothstep(0.4, 1.25, axisDist))
        * smoothstep(0.032, 0.055, r) * smoothstep(0.96, 0.72, r);
    col += float3(0.032, 0.038, 0.054) * axisLine;

    // 28 cleanly spaced concentric geometric rings from r = 0.04 to r = 0.95
    const float R_MIN = 0.04;
    const float R_MAX = 0.95;
    const float RING_MAX_IDX = 27.0;
    const float DR = (R_MAX - R_MIN) / RING_MAX_IDX;

    float ringCoord = (r - R_MIN) / DR;
    float baseIdx = floor(ringCoord + 0.5);

    [unroll]
    for (int k = -1; k <= 1; k++) {
        float n = baseIdx + (float)k;
        if (n >= 0.0 && n <= RING_MAX_IDX) {
            float rN = R_MIN + n * DR;
            float delay01 = saturate((rN * 116.0) / 127.0);

            float4 b0 = AudioLinkBand(0u, delay01);
            float4 b1 = AudioLinkBand(1u, delay01);
            float4 b2 = AudioLinkBand(2u, delay01);
            float4 b3 = AudioLinkBand(3u, delay01);

            // Interleave Bass, LowMid, HighMid, Treble across concentric harmonic tracks
            // plus smooth radial-sector harmonic resonance so pulses travel cleanly outward
            uint track = (uint)n & 3u;
            float4 bTrack = (track == 0u) ? b0 : ((track == 1u) ? b1 : ((track == 2u) ? b2 : b3));
            float3 trackTheme = (track == 0u) ? t0 : ((track == 1u) ? t1 : ((track == 2u) ? t2 : t3));

            float sectorMod = 0.82 + 0.18 * cos(ang * 2.0 - (float)track * (AL_PI * 0.5));
            float allPeak = max(max(b0.r, b1.r), max(b2.r, b3.r));
            float allSoft = max(max(b0.b, b1.b), max(b2.b, b3.b));

            float pulse = saturate(max(bTrack.r, allPeak * 0.46) * sectorMod);
            float edge = saturate(bTrack.g);
            float soft = saturate(max(bTrack.b, allSoft * 0.40));

            // Crisp 1px stroke at rest with subtle luminous expansion on transient peaks
            float d = abs(r - rN);
            float strokeHalf = px * (0.48 + 1.15 * pulse + 0.55 * edge);
            float ringCore = 1.0 - smoothstep(strokeHalf * 0.35, strokeHalf + px * 0.95, d);
            float ringHalo = exp(-d / max(px * (2.2 + 8.5 * pulse), 1e-4))
                * (0.025 + 0.32 * pulse + 0.16 * soft);

            // Outer viewport edge fade so wide rings taper with poise
            float outerFade = smoothstep(1.02, 0.78, rN);

            // Palette: graphite-platinum at rest -> crisp cool-white + restrained theme accent
            float3 restRing = float3(0.16, 0.19, 0.26);
            float3 platinum = float3(0.94, 0.96, 1.00);
            float3 peakCol = lerp(platinum, lerp(trackTheme, platinum, 0.52), 0.34 + 0.24 * edge);
            float3 ringCol = lerp(restRing, peakCol, saturate(pulse * 1.15 + edge * 0.45));
            float coreGain = 0.42 + 1.05 * pulse + 0.45 * edge;

            col += (ringCol * ringCore * coreGain + lerp(platinum, trackTheme, 0.45) * ringHalo * 0.55) * outerFade;
        }
    }

    // Minimal geometric origin dot pulsing gently on delay = 0 transients
    float coreR = 0.0085 + 0.0045 * ch0.z;
    float coreDot = 1.0 - smoothstep(coreR - px, coreR + px, r);
    float coreAura = exp(-r * 34.0) * (0.16 + 0.58 * ch0.z + 0.32 * ch0.w);
    col += lerp(float3(0.92, 0.95, 1.0), t0, 0.25) * (coreDot * (0.68 + 0.65 * ch0.z) + coreAura * 0.48);

    float2 vc = uv - 0.5;
    col *= 1.0 - 0.26 * dot(vc, vc);
    col = alTonemap(col);
    float n1 = alHash(pos + float2(2.17, 5.43));
    float n2 = alHash(pos + float2(8.31, 1.09));
    col += (n1 + n2 - 1.0) * (1.2 / 255.0);
    return float4(saturate(col), 1.0);
}
"#;

/// Demo 7: AmbientLights ("氛围灯影")
/// Calm architectural indirect wall-wash / cove ambient lighting on velvety matte charcoal plaster.
/// Multi-zone indirect light fields (Bass warm bottom-left wash, LowMid cool top-right wash,
/// HighMid soft center-horizon recessed cove breath, Treble delicate upper-edge ceiling shimmer)
/// breathe strictly in response to broadly smoothed derivative flux with exact triangular dither
/// (+-1.5/255) eliminating 8-bit gradient banding and zero sharp shockwave seams.
const HLSL_PS_AMBIENT_LIGHTS: &str = r#"
float3 muteArchitecturalTone(float3 c, float satKeep, float3 warmBias, float warmAmt) {
    float luma = dot(c, float3(0.2126, 0.7152, 0.0722));
    float3 muted = lerp(float3(luma, luma, luma), c, satKeep);
    return lerp(muted, warmBias, warmAmt);
}

// Broad architectural diffuser integral over recent delay history: smooth breathing glow,
// zero sharp shockwave seams across plaster gradients.
float sampleAmbientBreath(uint band, float subtleDelay01) {
    float d = saturate(subtleDelay01) * 0.16;
    float4 s0 = AudioLinkBandSmooth(band, d, 5.5);
    float4 s1 = AudioLinkBandSmooth(band, saturate(d + 0.08), 10.0);
    float4 s2 = AudioLinkBandSmooth(band, saturate(d + 0.18), 14.0);
    float avgB = s0.b * 0.48 + s1.b * 0.34 + s2.b * 0.18;
    float avgR = s0.r * 0.54 + s1.r * 0.30 + s2.r * 0.16;
    float crest = max(s0.b, max(s1.b, s0.r * 0.85));
    return saturate((0.58 * avgB + 0.42 * avgR) * 1.15 + crest * 0.32);
}

float4 main(PSIn i) : SV_Target {
    float2 size = max(uViewport.xy, float2(1.0, 1.0));
    float2 pos = i.pos.xy;
    float2 uv = pos / size;

    float4 ch0 = AudioLinkChrono(0u);
    float4 ch1 = AudioLinkChrono(1u);
    float4 ch3 = AudioLinkChrono(3u);

    // Harmonized muted gallery tones derived from AudioLinkTheme(0..3)
    float3 wash0 = muteArchitecturalTone(AudioLinkTheme(0u), 0.62, float3(0.96, 0.74, 0.58), 0.24);
    float3 wash1 = muteArchitecturalTone(AudioLinkTheme(1u), 0.58, float3(0.58, 0.78, 0.96), 0.24);
    float3 wash2 = muteArchitecturalTone(AudioLinkTheme(2u), 0.54, float3(0.88, 0.82, 0.94), 0.28);
    float3 wash3 = muteArchitecturalTone(AudioLinkTheme(3u), 0.50, float3(0.97, 0.92, 0.85), 0.36);

    // Deep velvety matte architectural plaster base (#06070B)
    float3 col = float3(0.020, 0.022, 0.030);
    float plasterShade = 0.94 + 0.06 * sin(uv.x * 2.8 + uv.y * 1.3) * cos(uv.y * 2.4 - uv.x * 0.8);
    col *= plasterShade;

    // Zone 0: Bass — Warm bottom-left architectural cove wall wash
    float2 c0 = float2(-0.08 + 0.03 * sin(ch0.y * 0.16), 1.08 + 0.02 * cos(ch0.y * 0.12));
    float d0 = length((uv - c0) * float2(uViewport.z * 0.65, 1.0));
    float f0 = sampleAmbientBreath(0u, saturate(d0 * 0.35));
    float fall0 = exp(-d0 * d0 * (1.52 - 0.34 * f0));
    col += wash0 * fall0 * (0.12 + 0.76 * f0);

    // Zone 1: LowMid — Cool top-right architectural cove wall wash
    float2 c1 = float2(1.08 + 0.03 * cos(ch1.y * 0.14), -0.08 + 0.02 * sin(ch1.y * 0.13));
    float d1 = length((uv - c1) * float2(uViewport.z * 0.65, 1.0));
    float f1 = sampleAmbientBreath(1u, saturate(d1 * 0.35));
    float fall1 = exp(-d1 * d1 * (1.62 - 0.34 * f1));
    col += wash1 * fall1 * (0.11 + 0.70 * f1);

    // Zone 2: HighMid — Soft center-horizon architectural recessed cove light shelf
    float dx2 = abs(uv.x - 0.50);
    float dy2 = uv.y - 0.53;
    float f2 = sampleAmbientBreath(2u, saturate(dx2 * 0.55));
    float shelfHoriz = exp(-dx2 * dx2 * (2.2 - 0.45 * f2));
    // Asymmetric velvety upward wall bounce + gentle shorter downward spill
    float upSpill = exp(-max(-dy2, 0.0) * (5.0 - 1.3 * f2)) * smoothstep(0.030, -0.008, dy2);
    float dnSpill = exp(-max(dy2, 0.0) * (10.8 - 2.4 * f2)) * smoothstep(-0.014, 0.016, dy2);
    float coveSlit = exp(-abs(dy2) * 115.0) * shelfHoriz * (0.28 + 0.92 * f2);
    col += wash2 * (upSpill * 0.44 + dnSpill * 0.22) * shelfHoriz * (0.14 + 0.74 * f2);
    col += lerp(wash2, float3(0.99, 0.97, 0.95), 0.65) * coveSlit * 0.92;

    // Zone 3: Treble — Delicate upper ceiling-edge gallery shimmer grazing smoothly downward
    float f3 = sampleAmbientBreath(3u, saturate(dx2 * 0.50));
    float shimmerWave = 0.84 + 0.16 * sin(uv.x * 5.2 - ch3.y * 0.26);
    float topGraze = exp(-uv.y * (6.0 - 1.4 * f3)) * exp(-dx2 * dx2 * 0.85) * shimmerWave;
    col += wash3 * topGraze * (0.08 + 0.56 * f3);

    // Gentle velvety vignette preserving architectural composure
    float2 vc = uv - 0.5;
    col *= 1.0 - 0.22 * dot(vc, vc);
    col = alTonemap(col);

    // Exact triangular-PDF film dither (+-1.5 / 255.0) for zero 8-bit gradient banding
    float n1 = alHash(pos + float2(0.37, 1.71));
    float n2 = alHash(pos + float2(7.13, 3.59));
    col += (n1 + n2 - 1.0) * (1.5 / 255.0);
    return float4(saturate(col), 1.0);
}
"#;

// ============================================================================
// Constant Buffer (16-byte aligned, 32 bytes)
// ============================================================================

#[repr(C)]
#[derive(Clone, Copy)]
struct AudioLinkFrameCB {
    viewport: [f32; 4],
    frame: [f32; 4],
}

// ============================================================================
// D3D11 Runtime Shader Compiler (d3dcompiler_47.dll)
// ============================================================================

type D3DCompileFn = unsafe extern "system" fn(
    p_src_data: *const c_void,
    src_data_size: usize,
    p_source_name: *const u8,
    p_defines: *const c_void,
    p_include: *const c_void,
    p_entrypoint: *const u8,
    p_target: *const u8,
    flags1: u32,
    flags2: u32,
    pp_code: *mut *mut c_void,
    pp_error_msgs: *mut *mut c_void,
) -> HRESULT;

fn load_d3d_compile() -> Option<(HMODULE, D3DCompileFn)> {
    const CANDIDATES: &[&[u16]] = &[
        &[
            b'd' as u16, b'3' as u16, b'd' as u16, b'c' as u16, b'o' as u16, b'm' as u16,
            b'p' as u16, b'i' as u16, b'l' as u16, b'e' as u16, b'r' as u16, b'_' as u16,
            b'4' as u16, b'7' as u16, b'.' as u16, b'd' as u16, b'l' as u16, b'l' as u16, 0,
        ],
        &[
            b'd' as u16, b'3' as u16, b'd' as u16, b'c' as u16, b'o' as u16, b'm' as u16,
            b'p' as u16, b'i' as u16, b'l' as u16, b'e' as u16, b'r' as u16, b'_' as u16,
            b'4' as u16, b'6' as u16, b'.' as u16, b'd' as u16, b'l' as u16, b'l' as u16, 0,
        ],
        &[
            b'd' as u16, b'3' as u16, b'd' as u16, b'c' as u16, b'o' as u16, b'm' as u16,
            b'p' as u16, b'i' as u16, b'l' as u16, b'e' as u16, b'r' as u16, b'_' as u16,
            b'4' as u16, b'3' as u16, b'.' as u16, b'd' as u16, b'l' as u16, b'l' as u16, 0,
        ],
    ];
    unsafe {
        for &wide in CANDIDATES {
            if let Ok(hmod) = LoadLibraryW(PCWSTR(wide.as_ptr())) {
                if let Some(proc_ptr) = GetProcAddress(hmod, PCSTR(b"D3DCompile\0".as_ptr())) {
                    let func: D3DCompileFn = std::mem::transmute(proc_ptr);
                    return Some((hmod, func));
                }
            }
        }
    }
    None
}

fn compile_hlsl_with_warnings(
    compile_fn: D3DCompileFn,
    source: &str,
    name_nul: &[u8],
    target_nul: &[u8],
) -> Result<(Vec<u8>, String), String> {
    unsafe {
        let mut code_raw: *mut c_void = std::ptr::null_mut();
        let mut err_raw: *mut c_void = std::ptr::null_mut();
        // D3DCOMPILE_OPTIMIZATION_LEVEL3 = (1 << 15)
        let hr = compile_fn(
            source.as_ptr() as *const c_void,
            source.len(),
            name_nul.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            b"main\0".as_ptr(),
            target_nul.as_ptr(),
            1 << 15,
            0,
            &mut code_raw,
            &mut err_raw,
        );
        let err_msg = if !err_raw.is_null() {
            let err_blob = ID3DBlob::from_raw(err_raw);
            let ptr = err_blob.GetBufferPointer() as *const u8;
            let len = err_blob.GetBufferSize();
            if !ptr.is_null() && len > 0 {
                String::from_utf8_lossy(std::slice::from_raw_parts(ptr, len)).into_owned()
            } else {
                String::new()
            }
        } else {
            String::new()
        };
        if hr.is_err() || code_raw.is_null() {
            return Err(format!(
                "D3DCompile failed (hr={:#x}): {}",
                hr.0 as u32,
                err_msg.trim()
            ));
        }
        let code_blob = ID3DBlob::from_raw(code_raw);
        let ptr = code_blob.GetBufferPointer() as *const u8;
        let len = code_blob.GetBufferSize();
        if ptr.is_null() || len == 0 {
            return Err("D3DCompile returned empty bytecode".to_string());
        }
        Ok((std::slice::from_raw_parts(ptr, len).to_vec(), err_msg))
    }
}

fn compile_hlsl(
    compile_fn: D3DCompileFn,
    source: &str,
    name_nul: &[u8],
    target_nul: &[u8],
) -> Result<Vec<u8>, String> {
    compile_hlsl_with_warnings(compile_fn, source, name_nul, target_nul).map(|(bc, _)| bc)
}

// ============================================================================
// Reusable DXGI/D2D Render Surface & Context State Isolation Guard
// ============================================================================

struct RenderSurface {
    _tex: ID3D11Texture2D,
    rtv: ID3D11RenderTargetView,
    d2d_bmp: ID2D1Bitmap1,
    width: u32,
    height: u32,
}

impl RenderSurface {
    fn create(
        device: &ID3D11Device,
        dc: &ID2D1DeviceContext,
        width: u32,
        height: u32,
    ) -> Result<Self, String> {
        let w = width.clamp(64, 1920);
        let h = height.clamp(64, 1080);
        unsafe {
            let desc = D3D11_TEXTURE2D_DESC {
                Width: w,
                Height: h,
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
                CPUAccessFlags: 0,
                MiscFlags: 0,
            };
            let mut tex_opt: Option<ID3D11Texture2D> = None;
            device
                .CreateTexture2D(&desc, None, Some(&mut tex_opt))
                .map_err(|e| format!("CreateTexture2D audiolink surface: {e}"))?;
            let tex = tex_opt.ok_or_else(|| "audiolink surface texture null".to_string())?;

            let mut rtv_opt: Option<ID3D11RenderTargetView> = None;
            device
                .CreateRenderTargetView(&tex, None, Some(&mut rtv_opt))
                .map_err(|e| format!("CreateRenderTargetView audiolink surface: {e}"))?;
            let rtv = rtv_opt.ok_or_else(|| "audiolink surface rtv null".to_string())?;

            let surface: IDXGISurface = tex
                .cast()
                .map_err(|e| format!("audiolink surface IDXGISurface cast: {e}"))?;
            let props = D2D1_BITMAP_PROPERTIES1 {
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                dpiX: 96.0,
                dpiY: 96.0,
                bitmapOptions: D2D1_BITMAP_OPTIONS_NONE,
                colorContext: std::mem::ManuallyDrop::new(None),
            };
            let d2d_bmp = dc
                .CreateBitmapFromDxgiSurface(&surface, Some(&props))
                .map_err(|e| format!("CreateBitmapFromDxgiSurface audiolink: {e}"))?;

            Ok(Self {
                _tex: tex,
                rtv,
                d2d_bmp,
                width: w,
                height: h,
            })
        }
    }
}

struct ContextStateGuard<'a> {
    ctx: &'a ID3D11DeviceContext,
    ctx1: &'a ID3D11DeviceContext1,
    prev: Option<ID3DDeviceContextState>,
}

impl<'a> ContextStateGuard<'a> {
    unsafe fn enter(
        ctx: &'a ID3D11DeviceContext,
        ctx1: &'a ID3D11DeviceContext1,
        state: &ID3DDeviceContextState,
    ) -> Self {
        let mut prev: Option<ID3DDeviceContextState> = None;
        ctx1.SwapDeviceContextState(state, Some(&mut prev));
        Self { ctx, ctx1, prev }
    }
}

impl<'a> Drop for ContextStateGuard<'a> {
    fn drop(&mut self) {
        unsafe {
            let empty_srvs: [Option<ID3D11ShaderResourceView>; 1] = [None];
            self.ctx.PSSetShaderResources(0, Some(&empty_srvs));
            let empty_rtvs: [Option<ID3D11RenderTargetView>; 1] = [None];
            self.ctx.OMSetRenderTargets(Some(&empty_rtvs), None);
            if let Some(ref prev) = self.prev {
                self.ctx1.SwapDeviceContextState(prev, None);
            }
        }
    }
}

fn resolve_target_size(width_px: u32, height_px: u32) -> (u32, u32) {
    let w = width_px.max(1) as f32;
    let h = height_px.max(1) as f32;
    let scale = (1920.0_f32 / w).min(1080.0_f32 / h).min(1.0);
    let tw = ((w * scale).round() as u32).clamp(64, 1920);
    let th = ((h * scale).round() as u32).clamp(64, 1080);
    (tw, th)
}

// ============================================================================
// AudioLinkGpu Engine
// ============================================================================

/// Native Direct3D 11 HLSL renderer driving all 7 AudioLink GPU demos from the live
/// `128 x 16` `RGBA32F` `_AudioTexture` SRV.
pub struct AudioLinkGpu {
    device: ID3D11Device,
    ctx: ID3D11DeviceContext,
    ctx1: ID3D11DeviceContext1,
    ctx_state: ID3DDeviceContextState,
    _compiler_mod: HMODULE,

    vs_quad: ID3D11VertexShader,
    ps_tunnel: ID3D11PixelShader,
    ps_terrain: ID3D11PixelShader,
    ps_matrix: ID3D11PixelShader,
    ps_minimal_lines: ID3D11PixelShader,
    ps_contour_lines: ID3D11PixelShader,
    ps_concentric_rings: ID3D11PixelShader,
    ps_ambient_lights: ID3D11PixelShader,

    cb_frame: ID3D11Buffer,
    audio_tex: ID3D11Texture2D,
    audio_srv: ID3D11ShaderResourceView,
    blend_replace: ID3D11BlendState,
    raster_scissor: ID3D11RasterizerState,

    surface: Option<RenderSurface>,
}

impl AudioLinkGpu {
    /// Compiles the fullscreen VS and all 7 AudioLink HLSL pixel shaders via `d3dcompiler_47.dll`,
    /// allocates the dynamic `128 x 16` `RGBA32F` `_AudioTexture` + SRV, and sets up an isolated
    /// `ID3DDeviceContextState` on `device`.
    pub fn new(device: &ID3D11Device, _dc: &ID2D1DeviceContext) -> Result<Self, String> {
        let (compiler_mod, compile_fn) =
            load_d3d_compile().ok_or_else(|| "d3dcompiler_47.dll unavailable".to_string())?;

        let compile_ps_src = |body: &str, name_nul: &[u8]| -> Result<Vec<u8>, String> {
            let full = format!("{HLSL_AUDIOLINK_COMMON}\n{body}");
            compile_hlsl(compile_fn, &full, name_nul, b"ps_4_0\0")
        };

        let vs_bc = compile_hlsl(
            compile_fn,
            HLSL_VS_FULLSCREEN,
            b"audiolink_vs.hlsl\0",
            b"vs_4_0\0",
        )?;
        let ps_tunnel_bc = compile_ps_src(HLSL_PS_AUDIOLINK_TUNNEL, b"audiolink_tunnel.hlsl\0")?;
        let ps_terrain_bc = compile_ps_src(HLSL_PS_AUDIOLINK_TERRAIN, b"audiolink_terrain.hlsl\0")?;
        let ps_matrix_bc = compile_ps_src(HLSL_PS_AUDIOLINK_MATRIX, b"audiolink_matrix.hlsl\0")?;
        let ps_minimal_lines_bc =
            compile_ps_src(HLSL_PS_MINIMAL_LINES, b"audiolink_minimal_lines.hlsl\0")?;
        let ps_contour_lines_bc =
            compile_ps_src(HLSL_PS_CONTOUR_LINES, b"audiolink_contour_lines.hlsl\0")?;
        let ps_concentric_rings_bc = compile_ps_src(
            HLSL_PS_CONCENTRIC_RINGS,
            b"audiolink_concentric_rings.hlsl\0",
        )?;
        let ps_ambient_lights_bc =
            compile_ps_src(HLSL_PS_AMBIENT_LIGHTS, b"audiolink_ambient_lights.hlsl\0")?;

        unsafe {
            let device1: ID3D11Device1 = device
                .cast()
                .map_err(|e| format!("ID3D11Device1 cast failed: {e}"))?;
            let ctx = device
                .GetImmediateContext()
                .map_err(|e| format!("GetImmediateContext failed: {e}"))?;
            let ctx1: ID3D11DeviceContext1 = ctx
                .cast()
                .map_err(|e| format!("ID3D11DeviceContext1 cast failed: {e}"))?;

            let fl = device.GetFeatureLevel();
            let fls = [fl];
            let mut chosen_fl = D3D_FEATURE_LEVEL_11_0;
            let mut ctx_state_opt: Option<ID3DDeviceContextState> = None;
            device1
                .CreateDeviceContextState(
                    0,
                    &fls,
                    D3D11_SDK_VERSION,
                    &ID3D11Device::IID,
                    Some(&mut chosen_fl),
                    Some(&mut ctx_state_opt),
                )
                .map_err(|e| format!("CreateDeviceContextState failed: {e}"))?;
            let ctx_state = ctx_state_opt.ok_or_else(|| "ctx_state null".to_string())?;

            let mut vs_opt: Option<ID3D11VertexShader> = None;
            device
                .CreateVertexShader(&vs_bc, None, Some(&mut vs_opt))
                .map_err(|e| format!("CreateVertexShader failed: {e}"))?;
            let vs_quad = vs_opt.ok_or_else(|| "vs_quad null".to_string())?;

            let create_ps = |bc: &[u8], label: &str| -> Result<ID3D11PixelShader, String> {
                let mut ps_opt: Option<ID3D11PixelShader> = None;
                device
                    .CreatePixelShader(bc, None, Some(&mut ps_opt))
                    .map_err(|e| format!("CreatePixelShader {label} failed: {e}"))?;
                ps_opt.ok_or_else(|| format!("{label} null"))
            };
            let ps_tunnel = create_ps(&ps_tunnel_bc, "ps_tunnel")?;
            let ps_terrain = create_ps(&ps_terrain_bc, "ps_terrain")?;
            let ps_matrix = create_ps(&ps_matrix_bc, "ps_matrix")?;
            let ps_minimal_lines = create_ps(&ps_minimal_lines_bc, "ps_minimal_lines")?;
            let ps_contour_lines = create_ps(&ps_contour_lines_bc, "ps_contour_lines")?;
            let ps_concentric_rings =
                create_ps(&ps_concentric_rings_bc, "ps_concentric_rings")?;
            let ps_ambient_lights = create_ps(&ps_ambient_lights_bc, "ps_ambient_lights")?;

            let cb_desc = D3D11_BUFFER_DESC {
                ByteWidth: ((std::mem::size_of::<AudioLinkFrameCB>() as u32) + 15) & !15,
                Usage: D3D11_USAGE_DYNAMIC,
                BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
                CPUAccessFlags: D3D11_CPU_ACCESS_WRITE.0 as u32,
                MiscFlags: 0,
                StructureByteStride: 0,
            };
            let mut cb_opt: Option<ID3D11Buffer> = None;
            device
                .CreateBuffer(&cb_desc, None, Some(&mut cb_opt))
                .map_err(|e| format!("CreateBuffer cb_frame: {e}"))?;
            let cb_frame = cb_opt.ok_or_else(|| "cb_frame null".to_string())?;

            // Dynamic 128 x 16 RGBA32F GPU AudioLink bus texture + ShaderResourceView
            let audio_desc = D3D11_TEXTURE2D_DESC {
                Width: AUDIOLINK_WIDTH as u32,
                Height: AUDIOLINK_HEIGHT as u32,
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_R32G32B32A32_FLOAT,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                Usage: D3D11_USAGE_DYNAMIC,
                BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
                CPUAccessFlags: D3D11_CPU_ACCESS_WRITE.0 as u32,
                MiscFlags: 0,
            };
            let mut audio_tex_opt: Option<ID3D11Texture2D> = None;
            device
                .CreateTexture2D(&audio_desc, None, Some(&mut audio_tex_opt))
                .map_err(|e| format!("CreateTexture2D _AudioTexture: {e}"))?;
            let audio_tex = audio_tex_opt.ok_or_else(|| "_AudioTexture null".to_string())?;

            let mut audio_srv_opt: Option<ID3D11ShaderResourceView> = None;
            device
                .CreateShaderResourceView(&audio_tex, None, Some(&mut audio_srv_opt))
                .map_err(|e| format!("CreateShaderResourceView _AudioTexture: {e}"))?;
            let audio_srv = audio_srv_opt.ok_or_else(|| "_AudioTexture SRV null".to_string())?;

            let mut blend_desc = D3D11_BLEND_DESC::default();
            blend_desc.RenderTarget[0] = D3D11_RENDER_TARGET_BLEND_DESC {
                BlendEnable: false.into(),
                RenderTargetWriteMask: D3D11_COLOR_WRITE_ENABLE_ALL.0 as u8,
                ..Default::default()
            };
            let mut blend_opt: Option<ID3D11BlendState> = None;
            device
                .CreateBlendState(&blend_desc, Some(&mut blend_opt))
                .map_err(|e| format!("CreateBlendState: {e}"))?;
            let blend_replace = blend_opt.ok_or_else(|| "blend_replace null".to_string())?;

            let rast_desc = D3D11_RASTERIZER_DESC {
                FillMode: D3D11_FILL_SOLID,
                CullMode: D3D11_CULL_NONE,
                FrontCounterClockwise: false.into(),
                DepthBias: 0,
                DepthBiasClamp: 0.0,
                SlopeScaledDepthBias: 0.0,
                DepthClipEnable: false.into(),
                ScissorEnable: true.into(),
                MultisampleEnable: false.into(),
                AntialiasedLineEnable: false.into(),
            };
            let mut rast_opt: Option<ID3D11RasterizerState> = None;
            device
                .CreateRasterizerState(&rast_desc, Some(&mut rast_opt))
                .map_err(|e| format!("CreateRasterizerState: {e}"))?;
            let raster_scissor = rast_opt.ok_or_else(|| "raster_scissor null".to_string())?;

            {
                let _guard = ContextStateGuard::enter(&ctx, &ctx1, &ctx_state);
                ctx.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
                ctx.IASetInputLayout(None);
                ctx.VSSetShader(&vs_quad, None);
                ctx.RSSetState(&raster_scissor);
                ctx.OMSetBlendState(&blend_replace, None, 0xFFFF_FFFF);
            }

            Ok(Self {
                device: device.clone(),
                ctx,
                ctx1,
                ctx_state,
                _compiler_mod: compiler_mod,
                vs_quad,
                ps_tunnel,
                ps_terrain,
                ps_matrix,
                ps_minimal_lines,
                ps_contour_lines,
                ps_concentric_rings,
                ps_ambient_lights,
                cb_frame,
                audio_tex,
                audio_srv,
                blend_replace,
                raster_scissor,
                surface: None,
            })
        }
    }

    /// Releases the cached DXGI/D2D render surface on resize or memory trim.
    pub fn release_surfaces(&mut self) {
        self.surface = None;
    }

    unsafe fn write_cb(&self, data: &AudioLinkFrameCB) -> bool {
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        if self
            .ctx
            .Map(
                &self.cb_frame,
                0,
                D3D11_MAP_WRITE_DISCARD,
                0,
                Some(&mut mapped),
            )
            .is_err()
            || mapped.pData.is_null()
        {
            return false;
        }
        std::ptr::copy_nonoverlapping(
            data as *const AudioLinkFrameCB,
            mapped.pData as *mut AudioLinkFrameCB,
            1,
        );
        self.ctx.Unmap(&self.cb_frame, 0);
        true
    }

    unsafe fn upload_audio_texture(&self, bus: &AudioLinkBus) -> bool {
        let texels = bus.texels_rgba32f();
        if texels.len() < AUDIOLINK_TEXEL_COUNT {
            return false;
        }
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        if self
            .ctx
            .Map(
                &self.audio_tex,
                0,
                D3D11_MAP_WRITE_DISCARD,
                0,
                Some(&mut mapped),
            )
            .is_err()
            || mapped.pData.is_null()
        {
            return false;
        }
        let row_bytes = AUDIOLINK_WIDTH * std::mem::size_of::<[f32; 4]>();
        let dst_base = mapped.pData as *mut u8;
        let row_pitch = (mapped.RowPitch as usize).max(row_bytes);
        for y in 0..AUDIOLINK_HEIGHT {
            let src = texels[y * AUDIOLINK_WIDTH..].as_ptr() as *const u8;
            let dst = dst_base.add(y * row_pitch);
            std::ptr::copy_nonoverlapping(src, dst, row_bytes);
        }
        self.ctx.Unmap(&self.audio_tex, 0);
        true
    }

    /// Uploads `bus` to the dynamic `128 x 16` `RGBA32F` `_AudioTexture` SRV, renders one frame
    /// of a GPU shader `demo`, and returns the shared DXGI/D2D bitmap for immediate `DrawBitmap`
    /// composition. Returns `None` cleanly for non-GPU demos (`StageLights`, `ClockworkOrbit`,
    /// `SilkBackdrop`, `WmpAlchemy`).
    pub fn render(
        &mut self,
        dc: &ID2D1DeviceContext,
        width_px: u32,
        height_px: u32,
        demo: AudioLinkDemo,
        bus: &AudioLinkBus,
        time_sec: f32,
    ) -> Option<&ID2D1Bitmap1> {
        if width_px == 0 || height_px == 0 || !demo.is_gpu_shader() {
            return None;
        }

        let (demo_id, ps) = match demo {
            AudioLinkDemo::PulseTunnel => (0.0f32, &self.ps_tunnel),
            AudioLinkDemo::ChronoTerrain => (1.0f32, &self.ps_terrain),
            AudioLinkDemo::ColorChordMatrix => (2.0f32, &self.ps_matrix),
            AudioLinkDemo::MinimalLines => (3.0f32, &self.ps_minimal_lines),
            AudioLinkDemo::ContourLines => (4.0f32, &self.ps_contour_lines),
            AudioLinkDemo::ConcentricRings => (5.0f32, &self.ps_concentric_rings),
            AudioLinkDemo::AmbientLights => (6.0f32, &self.ps_ambient_lights),
            AudioLinkDemo::StageLights
            | AudioLinkDemo::ClockworkOrbit
            | AudioLinkDemo::SilkBackdrop
            | AudioLinkDemo::WmpAlchemy => return None,
        };

        let (tw, th) = resolve_target_size(width_px, height_px);
        let need_alloc = match &self.surface {
            Some(s) => s.width != tw || s.height != th,
            None => true,
        };
        if need_alloc {
            let created = RenderSurface::create(&self.device, dc, tw, th).ok()?;
            self.surface = Some(created);
        }
        let rtv = self.surface.as_ref()?.rtv.clone();

        let cb = AudioLinkFrameCB {
            viewport: [
                tw as f32,
                th as f32,
                (tw as f32) / (th as f32),
                1.0 / (th as f32),
            ],
            frame: [clean_f32(time_sec, 0.0), demo_id, 0.0, 0.0],
        };

        unsafe {
            let _guard = ContextStateGuard::enter(&self.ctx, &self.ctx1, &self.ctx_state);
            if !self.write_cb(&cb) || !self.upload_audio_texture(bus) {
                return None;
            }
            self.ctx
                .IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            self.ctx.IASetInputLayout(None);
            self.ctx.VSSetShader(&self.vs_quad, None);
            self.ctx.PSSetShader(ps, None);
            self.ctx.RSSetState(&self.raster_scissor);
            self.ctx.OMSetBlendState(&self.blend_replace, None, 0xFFFF_FFFF);

            let cbs = [Some(self.cb_frame.clone())];
            self.ctx.PSSetConstantBuffers(0, Some(&cbs));
            let srvs = [Some(self.audio_srv.clone())];
            self.ctx.PSSetShaderResources(0, Some(&srvs));

            let rtvs = [Some(rtv)];
            self.ctx.OMSetRenderTargets(Some(&rtvs), None);
            let vp = D3D11_VIEWPORT {
                TopLeftX: 0.0,
                TopLeftY: 0.0,
                Width: tw as f32,
                Height: th as f32,
                MinDepth: 0.0,
                MaxDepth: 1.0,
            };
            let sc = RECT {
                left: 0,
                top: 0,
                right: tw as i32,
                bottom: th as i32,
            };
            self.ctx.RSSetViewports(Some(&[vp]));
            self.ctx.RSSetScissorRects(Some(&[sc]));
            self.ctx.Draw(3, 0);
        }

        self.surface.as_ref().map(|s| &s.d2d_bmp)
    }
}

// ============================================================================
// Unit & GPU Integration Tests
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use crate::d2d_renderer::D2DRenderer;
    use crate::theme::RectF;
    use std::f32::consts::TAU;
    use windows::core::{w, PCWSTR};
    use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
    use windows::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, RegisterClassW, CS_HREDRAW, CS_VREDRAW,
        WNDCLASSW, WS_EX_NOREDIRECTIONBITMAP, WS_POPUP,
    };

    fn create_hidden_test_window(w_px: i32, h_px: i32) -> HWND {
        unsafe extern "system" fn test_wnd_proc(
            h: HWND,
            m: u32,
            w: WPARAM,
            l: LPARAM,
        ) -> LRESULT {
            DefWindowProcW(h, m, w, l)
        }
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            let hinst: HINSTANCE = GetModuleHandleW(None).unwrap_or_default().into();
            let cls = w!("AMLightAudioLinkGpuTestHost");
            let wc = WNDCLASSW {
                style: CS_HREDRAW | CS_VREDRAW,
                lpfnWndProc: Some(test_wnd_proc),
                hInstance: hinst,
                lpszClassName: cls,
                ..Default::default()
            };
            let _ = RegisterClassW(&wc);
            CreateWindowExW(
                WS_EX_NOREDIRECTIONBITMAP,
                cls,
                PCWSTR(w!("AM Light AudioLinkGpu Test").as_ptr()),
                WS_POPUP,
                0,
                0,
                w_px,
                h_px,
                None,
                None,
                Some(hinst),
                None,
            )
            .expect("CreateWindowExW for AudioLinkGpu test")
        }
    }

    fn synth_music_frame(frame_idx: usize) -> ([f32; 64], [f32; 64], Vec<f32>, Vec<f32>, f32, f32) {
        let t = (frame_idx as f32) / 60.0;
        let bpm = 128.0f32;
        let beat_pos = t * (bpm / 60.0);
        let beat_phase = beat_pos.fract();
        let beat_pulse = (-beat_phase * 12.0).exp();

        let mut spec_l = [0.0f32; 64];
        let mut spec_r = [0.0f32; 64];

        // Bass (bins 0..17): sustained warm pad floor + crisp quarter-note kick transients
        let kick = if beat_phase < 0.28 {
            (-beat_phase * 15.0).exp()
        } else {
            0.0
        };
        for i in 0..17 {
            let shape = (1.0 - ((i as f32) - 5.0).abs() / 15.0).max(0.35);
            let v = (0.34 + kick * 0.58) * shape;
            spec_l[i] = v.clamp(0.0, 1.0);
            spec_r[i] = (v * 0.97).clamp(0.0, 1.0);
        }

        // Low-Mid (bins 17..32): steady harmonic bed + syncopated chord stabs
        let stab_phase = (beat_pos * 0.75 + 0.35).fract();
        let stab = if stab_phase < 0.25 {
            (-stab_phase * 13.0).exp()
        } else {
            0.0
        };
        let chord_peak = 22.0 + 3.5 * (t * 0.85).sin();
        for i in 17..32 {
            let d = ((i as f32) - chord_peak) / 5.2;
            let bed = 0.26 * (-d * d).exp() + 0.14;
            let v = bed + stab * 0.48 * (0.45 + 0.55 * (-d * d).exp());
            spec_l[i] = (v * (0.93 + 0.07 * (t * 1.7).cos())).clamp(0.0, 1.0);
            spec_r[i] = (v * (0.93 - 0.07 * (t * 1.7).cos())).clamp(0.0, 1.0);
        }

        // High-Mid (bins 32..48): subtle sustained synth + crisp offbeat snare & vocal/arp accents
        let snare_phase = (beat_pos + 0.5).fract();
        let snare = if snare_phase < 0.22 {
            (-snare_phase * 15.0).exp()
        } else {
            0.0
        };
        let arp_bin = 34.0 + ((frame_idx / 24) % 10) as f32;
        let arp_phase = (beat_pos * 0.5 + 0.15).fract();
        let arp_env = if arp_phase < 0.14 {
            (-arp_phase * 16.0).exp() * 0.42
        } else {
            0.0
        };
        for i in 32..48 {
            let d = ((i as f32) - arp_bin) / 3.0;
            let v = 0.18 + (-d * d).exp() * arp_env + snare * 0.52;
            spec_l[i] = v.clamp(0.0, 1.0);
            spec_r[i] = (v * 0.90 + snare * 0.08).clamp(0.0, 1.0);
        }

        // Treble (bins 48..64): realistic low-level air floor + crisp 8th-note hi-hat ticks
        // (deliberately lower raw amplitude to verify adaptive flux auto-ranging)
        let hat_phase = (beat_pos * 2.0 + 0.25).fract();
        let hat = if hat_phase < 0.18 {
            (-hat_phase * 18.0).exp()
        } else {
            0.0
        };
        for i in 48..64 {
            let v = 0.055 + 0.21 * hat * (0.72 + 0.28 * ((i as f32) * 0.65 + t * 8.0).sin());
            spec_l[i] = (v * 0.94).clamp(0.0, 1.0);
            spec_r[i] = (v * 1.04).clamp(0.0, 1.0);
        }

        // Rich triggered stereo waveform (192 samples)
        let mut wave_l = Vec::with_capacity(192);
        let mut wave_r = Vec::with_capacity(192);
        for s in 0..192 {
            let ph = (s as f32) / 192.0 * TAU;
            let fundamental = (ph * 2.0 + t * 6.0).sin() * (0.36 + 0.42 * kick);
            let harmonic = (ph * 5.0 - t * 11.0).sin() * (0.18 + 0.18 * stab);
            let sparkle = (ph * 13.0 + t * 19.0).sin() * (0.04 + 0.14 * hat);
            wave_l.push((fundamental + harmonic + sparkle).clamp(-1.0, 1.0));
            wave_r.push(
                (fundamental * 0.95 + (ph * 5.0 - t * 11.0 + 0.65).sin() * (0.20 + 0.16 * stab)
                    - sparkle)
                    .clamp(-1.0, 1.0),
            );
        }

        (spec_l, spec_r, wave_l, wave_r, beat_pulse, beat_phase)
    }

    #[test]
    fn audiolink_bus_outputs_only_on_fluctuations_not_steady_tones() {
        let accent = Color::rgb(250, 45, 72);
        let zero_wave = [0.0f32; 192];

        // 1. Feeding 90 frames of constant loud unvarying spectrum must settle all 4 bands to < 0.04
        let mut bus = AudioLinkBus::new();
        let steady_loud = [0.74f32; 64];
        for frame in 0..90 {
            bus.step(
                1.0 / 60.0,
                true,
                &steady_loud,
                &steady_loud,
                &zero_wave,
                &zero_wave,
                0.0,
                (frame as f32) * 0.03,
                120.0,
                accent,
            );
        }
        for b in 0..4 {
            let settled = bus.band_delay(b, 0);
            assert!(
                settled < 0.04,
                "Band {b} must settle near 0.0 on 90 frames of steady tone, got {settled}"
            );
            assert!(
                bus.band_edge(b) < 0.01,
                "Band {b} leading edge must be 0.0 on steady tone, got {}",
                bus.band_edge(b)
            );
        }

        // 2. Now settle on a realistic musical floor (including low-amplitude treble) then inject a burst
        let mut bus2 = AudioLinkBus::new();
        let mut floor_spec = [0.0f32; 64];
        for i in 0..17 {
            floor_spec[i] = 0.35;
        }
        for i in 17..32 {
            floor_spec[i] = 0.32;
        }
        for i in 32..48 {
            floor_spec[i] = 0.25;
        }
        for i in 48..64 {
            floor_spec[i] = 0.05;
        }
        for frame in 0..90 {
            bus2.step(
                1.0 / 60.0,
                true,
                &floor_spec,
                &floor_spec,
                &zero_wave,
                &zero_wave,
                0.0,
                (frame as f32) * 0.03,
                120.0,
                accent,
            );
        }
        for b in 0..4 {
            let settled = bus2.band_delay(b, 0);
            assert!(
                settled < 0.04,
                "Band {b} must settle to < 0.04 on steady floor before burst, got {settled}"
            );
        }

        // Inject a crisp transient step/burst across all 4 bands (including subtle treble tick)
        let mut burst_spec = floor_spec;
        for i in 0..17 {
            burst_spec[i] = 0.88;
        }
        for i in 17..32 {
            burst_spec[i] = 0.82;
        }
        for i in 32..48 {
            burst_spec[i] = 0.76;
        }
        for i in 48..64 {
            burst_spec[i] = 0.24;
        }
        bus2.step(
            1.0 / 60.0,
            true,
            &burst_spec,
            &burst_spec,
            &zero_wave,
            &zero_wave,
            0.0,
            0.0,
            120.0,
            accent,
        );
        for b in 0..4 {
            let spike = bus2.band_delay(b, 0);
            let edge = bus2.band_edge(b);
            assert!(
                spike > 0.55,
                "Band {b} must spike > 0.55 on transient burst, got {spike}"
            );
            assert!(
                edge > 0.35,
                "Band {b} leading edge must spike on upward transient, got {edge}"
            );
        }

        // Step 12 frames back at steady floor and verify the burst propagates cleanly down delay line
        for tick in 1..=12 {
            bus2.step(
                1.0 / 60.0,
                true,
                &floor_spec,
                &floor_spec,
                &zero_wave,
                &zero_wave,
                0.0,
                (tick as f32) * 0.03,
                120.0,
                accent,
            );
        }
        for b in 0..4 {
            let delayed = bus2.band_delay(b, 12);
            assert!(
                delayed > 0.55,
                "Band {b} transient spike must propagate to delay=12, got {delayed}"
            );
        }

        // After 60 more steady frames, the head must cleanly return to < 0.04
        for _ in 0..60 {
            bus2.step(
                1.0 / 60.0,
                true,
                &floor_spec,
                &floor_spec,
                &zero_wave,
                &zero_wave,
                0.0,
                0.0,
                120.0,
                accent,
            );
        }
        for b in 0..4 {
            assert!(
                bus2.band_delay(b, 0) < 0.04,
                "Band {b} must decay back below 0.04 once steady again, got {}",
                bus2.band_delay(b, 0)
            );
        }
    }

    #[test]
    fn audiolink_bus_delay_line_propagates_and_chrono_advances() {
        assert_eq!(AudioLinkDemo::ALL.len(), 11);
        for i in 0..AudioLinkDemo::ALL.len() {
            let cur = AudioLinkDemo::ALL[i];
            let next = AudioLinkDemo::ALL[(i + 1) % AudioLinkDemo::ALL.len()];
            let prev =
                AudioLinkDemo::ALL[(i + AudioLinkDemo::ALL.len() - 1) % AudioLinkDemo::ALL.len()];
            assert_eq!(cur.next(), next);
            assert_eq!(cur.prev(), prev);
        }
        assert_eq!(AudioLinkDemo::PulseTunnel.label(), "脉冲隧道");
        assert_eq!(AudioLinkDemo::ChronoTerrain.label(), "声链地形");
        assert_eq!(AudioLinkDemo::ColorChordMatrix.label(), "色弦矩阵");
        assert_eq!(AudioLinkDemo::MinimalLines.label(), "纯线波纹");
        assert_eq!(AudioLinkDemo::ContourLines.label(), "等高线谱");
        assert_eq!(AudioLinkDemo::ConcentricRings.label(), "同心圆脉冲");
        assert_eq!(AudioLinkDemo::AmbientLights.label(), "氛围灯影");
        assert_eq!(AudioLinkDemo::StageLights.label(), "绘光舞台");
        assert_eq!(AudioLinkDemo::ClockworkOrbit.label(), "时计星轨");
        assert_eq!(AudioLinkDemo::SilkBackdrop.label(), "丝绸波纹");
        assert_eq!(AudioLinkDemo::WmpAlchemy.label(), "XP 炼金");

        assert_eq!(
            AudioLinkDemo::ALL
                .iter()
                .filter(|d| d.is_gpu_shader())
                .count(),
            7
        );
        assert_eq!(
            AudioLinkDemo::ALL
                .iter()
                .filter(|d| !d.is_gpu_shader())
                .count(),
            4
        );
        assert!(!AudioLinkDemo::StageLights.is_gpu_shader());
        assert!(!AudioLinkDemo::ClockworkOrbit.is_gpu_shader());
        assert!(!AudioLinkDemo::SilkBackdrop.is_gpu_shader());
        assert!(!AudioLinkDemo::WmpAlchemy.is_gpu_shader());

        assert_eq!(std::mem::size_of::<AudioLinkFrameCB>() % 16, 0);

        let accent = Color::rgb(250, 45, 72);
        let zero_spec = [0.0f32; 64];
        let zero_wave = [0.0f32; 192];

        // 1. Feed a single-tick bass impulse and verify clean delay propagation x = 0 -> x = 1..10
        let mut bus = AudioLinkBus::new();
        assert_eq!(bus.texels_rgba32f().len(), AUDIOLINK_TEXEL_COUNT);

        let mut bass_impulse = [0.0f32; 64];
        for v in &mut bass_impulse[0..17] {
            *v = 0.92;
        }
        bus.step(
            1.0 / 60.0,
            true,
            &bass_impulse,
            &bass_impulse,
            &zero_wave,
            &zero_wave,
            0.9,
            0.0,
            128.0,
            accent,
        );
        let head0 = bus.band_delay(0, 0);
        assert!(
            head0 > 0.70,
            "Bass impulse must land at x=0 instantly, got {head0}"
        );
        assert!(
            bus.band_delay(0, 1) < 1e-4,
            "x=1 must still be empty right after the first impulse tick"
        );

        for tick in 1..=10 {
            bus.step(
                1.0 / 60.0,
                true,
                &zero_spec,
                &zero_spec,
                &zero_wave,
                &zero_wave,
                0.0,
                (tick as f32) * 0.05,
                128.0,
                accent,
            );
            let shifted = bus.band_delay(0, tick);
            assert!(
                shifted > 0.70,
                "Bass impulse must propagate cleanly to x={tick}, got {shifted}"
            );
        }

        // Verify fixed 60 Hz cadence across 120 Hz frame ticks (20 ticks @ 1/120s == 10 shifts)
        let mut bus_120 = AudioLinkBus::new();
        bus_120.step(
            1.0 / 60.0,
            true,
            &bass_impulse,
            &bass_impulse,
            &zero_wave,
            &zero_wave,
            0.0,
            0.0,
            128.0,
            accent,
        );
        for _ in 0..20 {
            bus_120.step(
                1.0 / 120.0,
                true,
                &zero_spec,
                &zero_spec,
                &zero_wave,
                &zero_wave,
                0.0,
                0.0,
                128.0,
                accent,
            );
        }
        assert!(
            bus_120.band_delay(0, 10) > 0.70,
            "120 Hz stepping must keep exact 60 Hz delay-line travel speed (expected impulse at x=10, got {})",
            bus_120.band_delay(0, 10)
        );

        // 2. Chronotensity clocks must advance monotonically and surge faster on fluctuating music
        let mut silent_bus = AudioLinkBus::new();
        let mut rhythmic_bus = AudioLinkBus::new();
        let mut prev_rhythmic = [0.0f32; 4];
        let mut prev_silent = [0.0f32; 4];

        for frame_idx in 0..90 {
            let (spec_l, spec_r, wave_l, wave_r, beat_pulse, beat_phase) =
                synth_music_frame(frame_idx);
            silent_bus.step(
                1.0 / 60.0,
                false,
                &zero_spec,
                &zero_spec,
                &zero_wave,
                &zero_wave,
                0.0,
                0.0,
                120.0,
                accent,
            );
            rhythmic_bus.step(
                1.0 / 60.0,
                true,
                &spec_l,
                &spec_r,
                &wave_l,
                &wave_r,
                beat_pulse,
                beat_phase,
                128.0,
                accent,
            );
            let s_phases = silent_bus.chrono_phases();
            let r_phases = rhythmic_bus.chrono_phases();
            for b in 0..4 {
                assert!(
                    s_phases[b] > prev_silent[b],
                    "Silent Chronotensity band {b} must still advance monotonically"
                );
                assert!(
                    r_phases[b] > prev_rhythmic[b],
                    "Rhythmic Chronotensity band {b} must advance monotonically"
                );
                prev_silent[b] = s_phases[b];
                prev_rhythmic[b] = r_phases[b];
            }
        }
        for b in 0..4 {
            assert!(
                prev_rhythmic[b] > prev_silent[b] * 4.0,
                "Fluctuating Chronotensity band {b} ({}) must surge much faster than silence ({})",
                prev_rhythmic[b],
                prev_silent[b]
            );
        }

        // Verify theme_colors getter returns valid RGB triples
        let themes = rhythmic_bus.theme_colors();
        for rgb in themes {
            for c in rgb {
                assert!(c.is_finite() && (0.0..=1.0).contains(&c));
            }
        }

        // 3. Silence must cleanly decay all 4 bands back to exact 0.0
        for _ in 0..90 {
            rhythmic_bus.step(
                1.0 / 60.0,
                false,
                &zero_spec,
                &zero_spec,
                &zero_wave,
                &zero_wave,
                0.0,
                0.0,
                120.0,
                accent,
            );
        }
        assert_eq!(
            rhythmic_bus.current_bands(),
            [0.0, 0.0, 0.0, 0.0],
            "All 4 bands must cleanly decay to 0.0 after silence"
        );
        for t in rhythmic_bus.texels_rgba32f() {
            for ch in t {
                assert!(ch.is_finite(), "All AudioLink bus texels must stay finite");
            }
        }
    }

    #[test]
    fn all_audiolink_hlsl_shaders_compile_zero_warnings() {
        let (_hmod, compile_fn) =
            load_d3d_compile().expect("d3dcompiler_47.dll must be available on Windows");
        let tunnel_src = format!("{HLSL_AUDIOLINK_COMMON}\n{HLSL_PS_AUDIOLINK_TUNNEL}");
        let terrain_src = format!("{HLSL_AUDIOLINK_COMMON}\n{HLSL_PS_AUDIOLINK_TERRAIN}");
        let matrix_src = format!("{HLSL_AUDIOLINK_COMMON}\n{HLSL_PS_AUDIOLINK_MATRIX}");
        let minimal_lines_src = format!("{HLSL_AUDIOLINK_COMMON}\n{HLSL_PS_MINIMAL_LINES}");
        let contour_lines_src = format!("{HLSL_AUDIOLINK_COMMON}\n{HLSL_PS_CONTOUR_LINES}");
        let concentric_rings_src = format!("{HLSL_AUDIOLINK_COMMON}\n{HLSL_PS_CONCENTRIC_RINGS}");
        let ambient_lights_src = format!("{HLSL_AUDIOLINK_COMMON}\n{HLSL_PS_AMBIENT_LIGHTS}");

        let cases: &[(&str, &str, &[u8], &[u8])] = &[
            (
                "vs_fullscreen",
                HLSL_VS_FULLSCREEN,
                b"audiolink_vs.hlsl\0",
                b"vs_4_0\0",
            ),
            (
                "ps_tunnel",
                &tunnel_src,
                b"audiolink_tunnel.hlsl\0",
                b"ps_4_0\0",
            ),
            (
                "ps_terrain",
                &terrain_src,
                b"audiolink_terrain.hlsl\0",
                b"ps_4_0\0",
            ),
            (
                "ps_matrix",
                &matrix_src,
                b"audiolink_matrix.hlsl\0",
                b"ps_4_0\0",
            ),
            (
                "ps_minimal_lines",
                &minimal_lines_src,
                b"audiolink_minimal_lines.hlsl\0",
                b"ps_4_0\0",
            ),
            (
                "ps_contour_lines",
                &contour_lines_src,
                b"audiolink_contour_lines.hlsl\0",
                b"ps_4_0\0",
            ),
            (
                "ps_concentric_rings",
                &concentric_rings_src,
                b"audiolink_concentric_rings.hlsl\0",
                b"ps_4_0\0",
            ),
            (
                "ps_ambient_lights",
                &ambient_lights_src,
                b"audiolink_ambient_lights.hlsl\0",
                b"ps_4_0\0",
            ),
        ];

        for &(label, src, name, target) in cases {
            let (bc, warnings) = compile_hlsl_with_warnings(compile_fn, src, name, target)
                .unwrap_or_else(|e| panic!("{label} compile failed: {e}"));
            assert!(bc.len() > 64, "{label} produced unexpectedly small bytecode");
            assert!(
                warnings.trim().is_empty(),
                "{label} emitted HLSL compiler warnings:\n{warnings}"
            );
        }
    }

    #[test]
    fn renders_all_seven_audiolink_gpu_demos_and_saves_previews() {
        let dump_dir = std::env::var("AM_LIGHT_AUDIOLINK_PREVIEW_DIR").ok();
        let (width, height): (u32, u32) = if dump_dir.is_some() {
            (1280, 720)
        } else {
            (480, 270)
        };
        let hwnd = create_hidden_test_window(width as i32, height as i32);
        let mut renderer =
            D2DRenderer::new(hwnd, width, height, 1.0).expect("D2DRenderer::new offscreen host");
        let d3d = renderer.d3d_device().expect("D3D11 device must be available");
        let mut gpu = AudioLinkGpu::new(&d3d, renderer.d2d_dc())
            .expect("AudioLinkGpu::new must compile all 7 HLSL demos and allocate _AudioTexture");

        // Step AudioLinkBus 136 frames with realistic rhythmic music (steady floors + sharp beats)
        // so all 128 delay slots show crisp rhythmic peaks separated by dark valleys on every band.
        let accent = Color::rgb(250, 45, 72);
        let mut bus = AudioLinkBus::new();
        for frame_idx in 0..136 {
            let (spec_l, spec_r, wave_l, wave_r, beat_pulse, beat_phase) =
                synth_music_frame(frame_idx);
            bus.step(
                1.0 / 60.0,
                true,
                &spec_l,
                &spec_r,
                &wave_l,
                &wave_r,
                beat_pulse,
                beat_phase,
                128.0,
                accent,
            );
        }

        // Verify all 4 bands exhibit sharp derivative peaks AND clean dark valleys across 128 slots
        for b in 0..4 {
            let mut min_v = f32::MAX;
            let mut max_v = 0.0f32;
            for d in 0..AUDIOLINK_WIDTH {
                let v = bus.band_delay(b, d);
                min_v = min_v.min(v);
                max_v = max_v.max(v);
            }
            assert!(
                min_v < 0.04 && max_v > 0.65,
                "Band {b} delay history must show both dark valleys (<0.04) and crisp peaks (>0.65), got min={min_v:.3}, max={max_v:.3}"
            );
        }

        // Non-GPU demos must cleanly return None without touching D2D/D3D state
        for non_gpu in [
            AudioLinkDemo::StageLights,
            AudioLinkDemo::ClockworkOrbit,
            AudioLinkDemo::SilkBackdrop,
            AudioLinkDemo::WmpAlchemy,
        ] {
            assert!(
                gpu.render(
                    renderer.d2d_dc(),
                    width,
                    height,
                    non_gpu,
                    &bus,
                    136.0 / 60.0
                )
                .is_none(),
                "Non-GPU variant {non_gpu:?} must return None from AudioLinkGpu::render"
            );
        }

        let gpu_demos: Vec<AudioLinkDemo> = AudioLinkDemo::ALL
            .into_iter()
            .filter(|d| d.is_gpu_shader())
            .collect();
        assert_eq!(gpu_demos.len(), 7);

        let mut frames: Vec<(AudioLinkDemo, Vec<u8>)> = Vec::with_capacity(7);

        for demo in gpu_demos {
            renderer.begin_draw(Color::rgb(0, 0, 0));
            let bmp = gpu
                .render(renderer.d2d_dc(), width, height, demo, &bus, 136.0 / 60.0)
                .expect("AudioLinkGpu::render must return a valid D2D bitmap")
                .clone();
            renderer.draw_d2d_bitmap(
                &bmp,
                RectF::new(0.0, 0.0, width as f32, height as f32),
                0.0,
                1.0,
            );
            renderer.end_draw_and_present(false);
            assert_eq!(
                renderer.total_d2d_end_draw_errors(),
                0,
                "D2D EndDraw must have zero errors after rendering {demo:?}"
            );

            if let Some(ref dir) = dump_dir {
                let _ = std::fs::create_dir_all(dir);
                let fname = match demo {
                    AudioLinkDemo::PulseTunnel => "audiolink_pulse_tunnel.png",
                    AudioLinkDemo::ChronoTerrain => "audiolink_chrono_terrain.png",
                    AudioLinkDemo::ColorChordMatrix => "audiolink_colorchord_matrix.png",
                    AudioLinkDemo::MinimalLines => "audiolink_minimal_lines.png",
                    AudioLinkDemo::ContourLines => "audiolink_contour_lines.png",
                    AudioLinkDemo::ConcentricRings => "audiolink_concentric_rings.png",
                    AudioLinkDemo::AmbientLights => "audiolink_ambient_lights.png",
                    AudioLinkDemo::StageLights
                    | AudioLinkDemo::ClockworkOrbit
                    | AudioLinkDemo::SilkBackdrop
                    | AudioLinkDemo::WmpAlchemy => unreachable!(),
                };
                renderer
                    .save_backbuffer_to_png(&std::path::Path::new(dir).join(fname))
                    .expect("save_backbuffer_to_png must succeed");
            }

            let (rw, rh, bgra) = renderer
                .readback_backbuffer_bgra()
                .expect("readback_backbuffer_bgra must succeed");
            assert_eq!((rw, rh), (width, height));

            let mut sum_luma = 0.0f64;
            let mut min_luma = 255u8;
            let mut max_luma = 0u8;
            let mut bright_px = 0usize;
            for px in bgra.chunks_exact(4) {
                let b = px[0] as u32;
                let g = px[1] as u32;
                let r = px[2] as u32;
                let luma = ((r * 299 + g * 587 + b * 114) / 1000) as u8;
                sum_luma += luma as f64;
                min_luma = min_luma.min(luma);
                max_luma = max_luma.max(luma);
                if luma >= 40 {
                    bright_px += 1;
                }
            }
            let total_px = (width * height) as usize;
            let mean_luma = sum_luma / (total_px as f64);
            // Minimalist 1px line demos are intentionally restrained dark studio compositions
            let (min_mean, min_bright_div) = match demo {
                AudioLinkDemo::MinimalLines
                | AudioLinkDemo::ContourLines
                | AudioLinkDemo::ConcentricRings => (8.0, 55),
                _ => (12.0, 15),
            };
            assert!(
                mean_luma > min_mean && bright_px > total_px / min_bright_div,
                "{demo:?} rendered too dark or empty (mean_luma={mean_luma:.1}, bright_px={bright_px}/{total_px})"
            );
            assert!(
                max_luma.saturating_sub(min_luma) >= 80,
                "{demo:?} lacked dynamic range (min={min_luma}, max={max_luma})"
            );

            frames.push((demo, bgra));
        }

        // Verify all 7 GPU demos render visually distinct frames from each other
        let total_px = (width * height) as usize;
        for i in 0..frames.len() {
            for j in (i + 1)..frames.len() {
                let (da, ref fa) = frames[i];
                let (db, ref fb) = frames[j];
                let diff_px = fa
                    .chunks_exact(4)
                    .zip(fb.chunks_exact(4))
                    .filter(|(a, b)| {
                        (a[0] as i32 - b[0] as i32).abs()
                            + (a[1] as i32 - b[1] as i32).abs()
                            + (a[2] as i32 - b[2] as i32).abs()
                            > 20
                    })
                    .count();
                // Two sparse hairline demos on obsidian background differ along their distinct strokes
                let min_diff = if matches!(
                    da,
                    AudioLinkDemo::MinimalLines
                        | AudioLinkDemo::ContourLines
                        | AudioLinkDemo::ConcentricRings
                ) && matches!(
                    db,
                    AudioLinkDemo::MinimalLines
                        | AudioLinkDemo::ContourLines
                        | AudioLinkDemo::ConcentricRings
                ) {
                    total_px / 18
                } else {
                    total_px / 6
                };
                assert!(
                    diff_px > min_diff,
                    "{da:?} and {db:?} must render distinct scenes, got {diff_px}/{total_px} differing pixels"
                );
            }
        }

        // Verify live GPU _AudioTexture responsiveness (active bus vs silent bus produces visible diff)
        let silent_bus = AudioLinkBus::new();
        for &(demo_idx, min_changed_div) in &[(0usize, 8usize), (3usize, 35usize), (6usize, 8usize)]
        {
            let demo = frames[demo_idx].0;
            renderer.begin_draw(Color::rgb(0, 0, 0));
            let bmp_silent = gpu
                .render(
                    renderer.d2d_dc(),
                    width,
                    height,
                    demo,
                    &silent_bus,
                    136.0 / 60.0,
                )
                .expect("render silent bus must succeed")
                .clone();
            renderer.draw_d2d_bitmap(
                &bmp_silent,
                RectF::new(0.0, 0.0, width as f32, height as f32),
                0.0,
                1.0,
            );
            renderer.end_draw_and_present(false);
            let (_, _, silent_bgra) = renderer.readback_backbuffer_bgra().unwrap();
            let audio_diff_px = frames[demo_idx]
                .1
                .chunks_exact(4)
                .zip(silent_bgra.chunks_exact(4))
                .filter(|(a, b)| {
                    (a[0] as i32 - b[0] as i32).abs()
                        + (a[1] as i32 - b[1] as i32).abs()
                        + (a[2] as i32 - b[2] as i32).abs()
                        > 18
                })
                .count();
            assert!(
                audio_diff_px > total_px / min_changed_div,
                "Active AudioLink bus must visibly drive {demo:?} (changed={audio_diff_px}/{total_px})"
            );
        }

        // Exercise release_surfaces + lazy re-allocation seamlessly
        gpu.release_surfaces();
        renderer.begin_draw(Color::rgb(0, 0, 0));
        let bmp_re = gpu
            .render(
                renderer.d2d_dc(),
                width,
                height,
                AudioLinkDemo::AmbientLights,
                &bus,
                137.0 / 60.0,
            )
            .expect("render after release_surfaces must lazily recreate surface")
            .clone();
        renderer.draw_d2d_bitmap(
            &bmp_re,
            RectF::new(0.0, 0.0, width as f32, height as f32),
            0.0,
            1.0,
        );
        renderer.end_draw_and_present(false);
        assert_eq!(renderer.total_d2d_end_draw_errors(), 0);

        drop(gpu);
        drop(renderer);
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
    }

    #[test]
    fn minimal_lines_renders_exact_30px_rigid_bars_with_traveling_luminous_segments() {
        let width: u32 = 1280;
        let height: u32 = 720;
        let hwnd = create_hidden_test_window(width as i32, height as i32);
        let mut renderer =
            D2DRenderer::new(hwnd, width, height, 1.0).expect("D2DRenderer::new 1280x720 host");
        let d3d = renderer.d3d_device().expect("D3D11 device must be available");
        let mut gpu = AudioLinkGpu::new(&d3d, renderer.d2d_dc())
            .expect("AudioLinkGpu::new must succeed for 1280x720 MinimalLines test");

        let pixel_luma = |bgra: &[u8], x: u32, y: u32| -> u8 {
            let idx = ((y * width + x) * 4) as usize;
            let b = bgra[idx] as u32;
            let g = bgra[idx + 1] as u32;
            let r = bgra[idx + 2] as u32;
            ((r * 299 + g * 587 + b * 114) / 1000) as u8
        };

        // 1. Render resting state (silent bus) and measure exact 30px bar geometry across X
        let silent_bus = AudioLinkBus::new();
        renderer.begin_draw(Color::rgb(0, 0, 0));
        let bmp_rest = gpu
            .render(
                renderer.d2d_dc(),
                width,
                height,
                AudioLinkDemo::MinimalLines,
                &silent_bus,
                0.0,
            )
            .expect("MinimalLines resting render must succeed")
            .clone();
        renderer.draw_d2d_bitmap(
            &bmp_rest,
            RectF::new(0.0, 0.0, width as f32, height as f32),
            0.0,
            1.0,
        );
        renderer.end_draw_and_present(false);
        assert_eq!(renderer.total_d2d_end_draw_errors(), 0);
        if let Ok(dir) = std::env::var("AM_LIGHT_AUDIOLINK_PREVIEW_DIR") {
            let _ = std::fs::create_dir_all(&dir);
            renderer
                .save_backbuffer_to_png(
                    &std::path::Path::new(&dir).join("audiolink_minimal_lines_rest_1280x720.png"),
                )
                .expect("save resting MinimalLines PNG must succeed");
        }
        let (rw, rh, rest_bgra) = renderer.readback_backbuffer_bgra().unwrap();
        assert_eq!((rw, rh), (width, height));

        // Measure contiguous bar spans along multiple columns inside [4%..96%] width
        let sample_cols: [u32; 5] = [200, 420, 640, 860, 1080];
        let mut ref_spans: Vec<(u32, u32)> = Vec::new();
        for &col_x in &sample_cols {
            let mut spans: Vec<(u32, u32)> = Vec::new();
            let mut in_bar = false;
            let mut start_y = 0u32;
            for y in 0..height {
                let lit = pixel_luma(&rest_bgra, col_x, y) >= 13;
                if lit && !in_bar {
                    in_bar = true;
                    start_y = y;
                } else if !lit && in_bar {
                    in_bar = false;
                    spans.push((start_y, y - 1));
                }
            }
            if in_bar {
                spans.push((start_y, height - 1));
            }
            assert_eq!(
                spans.len(),
                8,
                "Expected exactly 8 horizontal rails at x={col_x}, found {spans:?}"
            );
            for (bar_idx, &(y0, y1)) in spans.iter().enumerate() {
                let thickness = y1 - y0 + 1;
                assert_eq!(
                    thickness, 30,
                    "Bar {bar_idx} at x={col_x} must be exact 30px tall, got {thickness}px ({y0}..={y1})"
                );
            }
            if ref_spans.is_empty() {
                ref_spans = spans;
            } else {
                assert_eq!(
                    spans, ref_spans,
                    "Bars must be 100% rigid straight horizontal lines with zero bend across x={col_x}"
                );
            }
        }

        // 2. Render active rhythmic transient pulses and verify traveling glowing segments + ZERO deformation
        let accent = Color::rgb(250, 45, 72);
        let mut bus = AudioLinkBus::new();
        for frame_idx in 0..136 {
            let (spec_l, spec_r, wave_l, wave_r, beat_pulse, beat_phase) =
                synth_music_frame(frame_idx);
            bus.step(
                1.0 / 60.0,
                true,
                &spec_l,
                &spec_r,
                &wave_l,
                &wave_r,
                beat_pulse,
                beat_phase,
                128.0,
                accent,
            );
        }
        renderer.begin_draw(Color::rgb(0, 0, 0));
        let bmp_act = gpu
            .render(
                renderer.d2d_dc(),
                width,
                height,
                AudioLinkDemo::MinimalLines,
                &bus,
                136.0 / 60.0,
            )
            .expect("MinimalLines active render must succeed")
            .clone();
        renderer.draw_d2d_bitmap(
            &bmp_act,
            RectF::new(0.0, 0.0, width as f32, height as f32),
            0.0,
            1.0,
        );
        renderer.end_draw_and_present(false);
        assert_eq!(renderer.total_d2d_end_draw_errors(), 0);
        let (_, _, active_bgra) = renderer.readback_backbuffer_bgra().unwrap();

        // For every bar: verify (a) bright traveling segments exist AND dark unlit rail sections remain,
        // and (b) bright bar core remains strictly bounded within the exact resting 30px [y0..=y1] span!
        for (bar_idx, &(y0, y1)) in ref_spans.iter().enumerate() {
            let y_mid = (y0 + y1) / 2;
            let mut max_center_luma = 0u8;
            let mut min_center_luma = 255u8;
            let mut brightest_x = 640u32;
            for x in 80..(width - 80) {
                let l = pixel_luma(&active_bgra, x, y_mid);
                if l > max_center_luma {
                    max_center_luma = l;
                    brightest_x = x;
                }
                min_center_luma = min_center_luma.min(l);
            }
            assert!(
                max_center_luma >= 140,
                "Bar {bar_idx} must display bright luminous pulse segments (max_luma={max_center_luma})"
            );
            assert!(
                min_center_luma <= 45,
                "Bar {bar_idx} must retain calm dark unlit rail sections between pulses (min_luma={min_center_luma})"
            );

            // At the brightest glowing segment column, verify sharp 30px top/bottom drop-off:
            // pixels inside [y0..=y1] are bright, while 2px outside [y0 - 2] and [y1 + 2] drop sharply.
            let inside_top = pixel_luma(&active_bgra, brightest_x, y0 + 1);
            let inside_bot = pixel_luma(&active_bgra, brightest_x, y1 - 1);
            let outside_top = pixel_luma(&active_bgra, brightest_x, y0.saturating_sub(2));
            let outside_bot = pixel_luma(&active_bgra, brightest_x, (y1 + 2).min(height - 1));
            assert!(
                inside_top > outside_top.saturating_add(45)
                    && inside_bot > outside_bot.saturating_add(45),
                "Bar {bar_idx} at brightest x={brightest_x} must preserve razor-sharp undeformed 30px edges \
                 (in_top={inside_top}, out_top={outside_top}, in_bot={inside_bot}, out_bot={outside_bot})"
            );
        }

        // Verify dark negative space midway between adjacent bars stays dark even during active pulses
        for pair in ref_spans.windows(2) {
            let gap_y = (pair[0].1 + pair[1].0) / 2;
            let mut max_gap_luma = 0u8;
            for x in (80..(width - 80)).step_by(8) {
                max_gap_luma = max_gap_luma.max(pixel_luma(&active_bgra, x, gap_y));
            }
            assert!(
                max_gap_luma < 45,
                "Dark negative space at y={gap_y} between bars must remain clean (max_gap_luma={max_gap_luma})"
            );
        }

        drop(gpu);
        drop(renderer);
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
    }
}
