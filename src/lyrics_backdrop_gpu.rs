#![cfg(target_os = "windows")]

//! Native Direct3D 11 3-pass Apple-Music-style lyrics backdrop engine.
//!
//! Architecture (100% original MIT-licensed HLSL shaders, procedural pinch presets, and
//! parametric filmic soft-clip tone mapping):
//! - Pass 1 (`rot_tex`, `192x192` `RGBA16F`): 3 rotated/offset/scaled cover quads with radial
//!   feathering, aspect compensation, audio zoom/contrast pulse, bright-cover safety scrim, and
//!   unclamped FP16 Rec.709 saturation boost.
//! - Pass 2 (`blur_tmp_tex` + `blur_slots[2]`, `192x192` `RGBA16F`): 2-iteration separable H+V
//!   linear-sampled Gaussian blur (`sigma_iter = 11.31 px`, `sigma_total = 16.0 px = 0.0833 * 192`).
//! - Pass 3 (`output_tex`, `dst_w x dst_h` `BGRA8`): `33x33` procedural pinch mesh (`22s` breathing
//!   warp + smooth entry ease), `2.0s` ease-out post-blur crossfade between double-slot FP16 textures,
//!   white scrim lift, original parametric filmic soft-clip tone-map with bright-cover dark-mode
//!   ceiling guard, and 1:1 physical-pixel TPDF Interleaved Gradient Noise dithering.
//!
//! All D3D11 commands run inside [`D3D11ContextIsolation`] so Direct2D 1.1's shared pipeline
//! state is preserved with zero `EndDraw` errors.

use crate::viz_shader_cache::{
    get_or_compile_hlsl, spawn_background_prewarm, D3D11ContextIsolation, ShaderProfile,
};
use std::f32::consts::TAU;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;
use windows::core::{Interface, PCSTR};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_PIXEL_FORMAT,
};
use windows::Win32::Graphics::Direct2D::{
    ID2D1Bitmap1, ID2D1DeviceContext, D2D1_BITMAP_OPTIONS_NONE, D2D1_BITMAP_OPTIONS_TARGET,
    D2D1_BITMAP_PROPERTIES1,
};
use windows::Win32::Graphics::Direct3D::{D3D_FEATURE_LEVEL, D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST};
use windows::Win32::Graphics::Direct3D11::{
    ID3D11BlendState, ID3D11Buffer, ID3D11Device, ID3D11DeviceContext, ID3D11InputLayout,
    ID3D11PixelShader, ID3D11RasterizerState, ID3D11RenderTargetView, ID3D11SamplerState,
    ID3D11ShaderResourceView, ID3D11Texture2D, ID3D11VertexShader, D3D11_BIND_CONSTANT_BUFFER,
    D3D11_BIND_INDEX_BUFFER, D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE,
    D3D11_BIND_VERTEX_BUFFER, D3D11_BLEND_BLEND_FACTOR, D3D11_BLEND_DESC,
    D3D11_BLEND_INV_BLEND_FACTOR, D3D11_BLEND_INV_SRC_ALPHA, D3D11_BLEND_ONE, D3D11_BLEND_OP_ADD, D3D11_BLEND_SRC_ALPHA, D3D11_BUFFER_DESC, D3D11_COLOR_WRITE_ENABLE_ALL,
    D3D11_COMPARISON_NEVER, D3D11_CPU_ACCESS_WRITE, D3D11_CULL_NONE, D3D11_FILL_SOLID,
    D3D11_FILTER_MIN_MAG_MIP_LINEAR, D3D11_FORMAT_SUPPORT_RENDER_TARGET,
    D3D11_FORMAT_SUPPORT_SHADER_SAMPLE, D3D11_FORMAT_SUPPORT_TEXTURE2D,
    D3D11_INPUT_ELEMENT_DESC, D3D11_INPUT_PER_VERTEX_DATA, D3D11_MAPPED_SUBRESOURCE,
    D3D11_MAP_WRITE_DISCARD, D3D11_RASTERIZER_DESC, D3D11_RENDER_TARGET_BLEND_DESC,
    D3D11_SAMPLER_DESC, D3D11_SUBRESOURCE_DATA, D3D11_TEXTURE2D_DESC,
    D3D11_TEXTURE_ADDRESS_CLAMP, D3D11_USAGE_DEFAULT, D3D11_USAGE_DYNAMIC,
    D3D11_USAGE_IMMUTABLE, D3D11_VIEWPORT,
};
#[cfg(test)]
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT;
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_R16G16B16A16_FLOAT, DXGI_FORMAT_R16_UINT,
    DXGI_FORMAT_R32G32_FLOAT, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::IDXGISurface;

pub const COVER_SRC_DIM: u32 = 128;
pub const BLUR_DIM: u32 = 192;
#[cfg(test)]
pub const BLUR_SIGMA_TOTAL: f32 = 16.0;
/// Two separable passes of `sigma = 16 / sqrt(2) ≈ 11.3137 px` yield exact `sigma_total = 16.0 px`.
pub const BLUR_SIGMA_ITER: f32 = 11.313_708;
pub const BLUR_LINEAR_PAIRS: usize = 14;
pub const MESH_GRID_SIDE: usize = 33;
pub const MESH_VERTEX_COUNT: usize = MESH_GRID_SIDE * MESH_GRID_SIDE; // 1089
pub const MESH_INDEX_COUNT: usize = (MESH_GRID_SIDE - 1) * (MESH_GRID_SIDE - 1) * 6; // 6144
pub const MESH_PRESET_COUNT: usize = 5;
pub const CROSSFADE_SEC: f32 = 2.0;
pub const PINCH_BREATH_PERIOD_SEC: f32 = 22.0;
pub const PINCH_EASE_SEC: f32 = 1.1;
/// Seconds per turn of the three cover copies.
const ROTATION_PERIODS_SEC: [f32; 3] = [120.0, -70.0, 90.0];
/// Where `phase_sec` starts over: a whole number of every period above, so nothing jumps.
/// (Also within 1.2 s of a whole number of the D2D aurora's `200π` loops.)
pub const PHASE_LOOP_SEC: f64 = 471_240.0;

/// Vertex format for the `33x33` procedural pinch mesh.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PinchVertex {
    pub base_pos: [f32; 2],
    pub warp_delta: [f32; 2],
    pub uv: [f32; 2],
}

/// 3-band audio reactivity shaper: 4-frame FIR + asymmetric attack/decay + steep threshold curve.
#[derive(Clone, Debug)]
pub struct AudioBandShaper {
    history: [[f32; 4]; 3],
    smoothed: [f32; 3],
    shaped: [f32; 3],
    /// Time not yet covered by a [`Self::STEP_SEC`] step.
    pending_sec: f32,
}

impl Default for AudioBandShaper {
    fn default() -> Self {
        Self::new()
    }
}

impl AudioBandShaper {
    const FIR: [f32; 4] = [0.40, 0.30, 0.20, 0.10];
    const ATTACK: f32 = 0.35;
    const DECAY: f32 = 0.08;
    const PARAMS: [(f32, f32); 3] = [(0.22, 2.0), (0.28, 2.4), (0.34, 2.8)];
    /// Interval the FIR and the attack/decay factors are tuned for.
    pub const STEP_SEC: f32 = 1.0 / 30.0;
    const MAX_CATCH_UP_STEPS: f32 = 4.0;

    pub const fn new() -> Self {
        Self {
            history: [[0.0; 4]; 3],
            smoothed: [0.0; 3],
            shaped: [0.0; 3],
            pending_sec: 0.0,
        }
    }

    pub fn reset(&mut self) {
        self.history = [[0.0; 4]; 3];
        self.smoothed = [0.0; 3];
        self.shaped = [0.0; 3];
        self.pending_sec = 0.0;
    }

    /// Runs as many fixed steps as `dt_sec` covers, so the response takes the same time whether
    /// the backdrop is drawn 20 or 240 times a second.
    pub fn advance(&mut self, raw_bands: [f32; 3], dt_sec: f32) -> [f32; 3] {
        self.pending_sec = (self.pending_sec + dt_sec.max(0.0))
            .min(Self::STEP_SEC * Self::MAX_CATCH_UP_STEPS);
        // The slack keeps one step per frame when frames land a touch under the step length.
        while self.pending_sec >= Self::STEP_SEC * 0.9 {
            self.pending_sec -= Self::STEP_SEC;
            self.push(raw_bands);
        }
        self.shaped
    }

    #[inline]
    pub fn shape_threshold(v: f32, thresh: f32, exp: f32) -> f32 {
        if !v.is_finite() {
            return 0.0;
        }
        let c = ((v - thresh) / (1.0 - thresh)).clamp(0.0, 1.0);
        let smoother = c * c * c * (c * (c * 6.0 - 15.0) + 10.0);
        (c.powf(exp) * smoother).clamp(0.0, 1.0)
    }

    pub fn push(&mut self, raw_bands: [f32; 3]) -> [f32; 3] {
        for b in 0..3 {
            let v = if raw_bands[b].is_finite() {
                raw_bands[b].clamp(0.0, 1.0)
            } else {
                0.0
            };
            self.history[b][3] = self.history[b][2];
            self.history[b][2] = self.history[b][1];
            self.history[b][1] = self.history[b][0];
            self.history[b][0] = v;

            let fir = self.history[b][0] * Self::FIR[0]
                + self.history[b][1] * Self::FIR[1]
                + self.history[b][2] * Self::FIR[2]
                + self.history[b][3] * Self::FIR[3];
            let k = if fir > self.smoothed[b] {
                Self::ATTACK
            } else {
                Self::DECAY
            };
            self.smoothed[b] += (fir - self.smoothed[b]) * k;
            let (thresh, exp) = Self::PARAMS[b];
            self.shaped[b] = Self::shape_threshold(self.smoothed[b], thresh, exp);
        }
        self.shaped
    }

    #[cfg(test)]
    #[inline]
    pub fn current(&self) -> [f32; 3] {
        self.shaped
    }
}

/// Precomputed linear-sampled Gaussian blur taps: `center_weight` plus symmetric `(offset_px, weight)` pairs.
#[derive(Clone, Copy, Debug)]
pub struct GaussianLinearTaps {
    pub center_weight: f32,
    pub pairs: [(f32, f32); BLUR_LINEAR_PAIRS],
}

/// Computes normalized linear-filtered Gaussian tap pairs spanning +/- 28 texels around center.
pub fn compute_gaussian_linear_taps(sigma_px: f32) -> GaussianLinearTaps {
    let s2 = 2.0 * sigma_px * sigma_px;
    let mut discrete = [0.0f32; BLUR_LINEAR_PAIRS * 2 + 1];
    let mut sum = 0.0f32;
    for (i, w) in discrete.iter_mut().enumerate() {
        let d = i as f32;
        let v = (-(d * d) / s2).exp();
        *w = v;
        sum += if i == 0 { v } else { 2.0 * v };
    }
    let inv = if sum > 1e-8 { 1.0 / sum } else { 1.0 };
    for w in &mut discrete {
        *w *= inv;
    }

    let mut pairs = [(0.0f32, 0.0f32); BLUR_LINEAR_PAIRS];
    for p in 0..BLUR_LINEAR_PAIRS {
        let i0 = 1 + p * 2;
        let i1 = i0 + 1;
        let w0 = discrete[i0];
        let w1 = discrete[i1];
        let wt = w0 + w1;
        let off = if wt > 1e-10 {
            (i0 as f32 * w0 + i1 as f32 * w1) / wt
        } else {
            i0 as f32 + 0.5
        };
        pairs[p] = (off, wt);
    }

    GaussianLinearTaps {
        center_weight: discrete[0],
        pairs,
    }
}

/// 5 original parametric `6x6` control-point displacement grids (border points are zero so the
/// mesh always covers 100% of the viewport cleanly with zero edge seams).
fn preset_control_grid(preset_idx: usize) -> [[[f32; 2]; 6]; 6] {
    let mut g = [[[0.0f32; 2]; 6]; 6];
    let idx = preset_idx % MESH_PRESET_COUNT;
    for iy in 1..5 {
        let v = (iy as f32) / 5.0;
        let env_y = (v * std::f32::consts::PI).sin();
        for ix in 1..5 {
            let u = (ix as f32) / 5.0;
            let env_x = (u * std::f32::consts::PI).sin();
            let env = (env_x * env_y).powf(0.85);
            let px = u * 2.0 - 1.0;
            let py = v * 2.0 - 1.0;
            let (dx, dy) = match idx {
                // 0: Diagonal S-ribbon fold
                0 => {
                    let s = ((px + py * 0.85) * 2.1).sin();
                    let c = ((px * 0.75 - py) * 1.9).cos();
                    (0.115 * s * env + 0.03 * c * env, -0.095 * s * env + 0.04 * py * env)
                }
                // 1: Twin counter-swirl
                1 => {
                    let r1x = px + 0.34;
                    let r1y = py - 0.14;
                    let d1 = (r1x * r1x + r1y * r1y + 0.08).sqrt();
                    let r2x = px - 0.34;
                    let r2y = py + 0.14;
                    let d2 = (r2x * r2x + r2y * r2y + 0.08).sqrt();
                    let sw1 = 0.082 * (-d1 * 2.1).exp();
                    let sw2 = -0.082 * (-d2 * 2.1).exp();
                    (
                        (-r1y / d1 * sw1 + -r2y / d2 * sw2) * env * 1.35,
                        (r1x / d1 * sw1 + r2x / d2 * sw2) * env * 1.35,
                    )
                }
                // 2: Off-center radial breath
                2 => {
                    let rx = px - 0.18;
                    let ry = py + 0.16;
                    let r = (rx * rx + ry * ry + 0.12).sqrt();
                    let wave = (r * 3.1).sin() * 0.105;
                    (rx / r * wave * env, ry / r * wave * env)
                }
                // 3: Horizontal wave swell
                3 => {
                    let wx = (py * 2.4 + px * 0.65).sin() * 0.11;
                    let wy = (px * 2.2 - py * 0.45).cos() * 0.08;
                    (wx * env, wy * env)
                }
                // 4: Asymmetric crescent pocket
                _ => {
                    let qx = px + 0.22;
                    let qy = py - 0.20;
                    let ang = qy.atan2(qx);
                    let r = (qx * qx + qy * qy).sqrt();
                    let pull = (r * 2.8 + ang * 0.9).sin() * 0.10;
                    (
                        (pull * ang.cos() + 0.03 * (py * 2.5).sin()) * env,
                        (pull * ang.sin() - 0.03 * (px * 2.5).cos()) * env,
                    )
                }
            };
            g[iy][ix] = [dx.clamp(-0.135, 0.135), dy.clamp(-0.135, 0.135)];
        }
    }
    g
}

#[inline]
fn catmull_rom(p0: f32, p1: f32, p2: f32, p3: f32, t: f32) -> f32 {
    let t2 = t * t;
    let t3 = t2 * t;
    0.5 * ((2.0 * p1)
        + (-p0 + p2) * t
        + (2.0 * p0 - 5.0 * p1 + 4.0 * p2 - p3) * t2
        + (-p0 + 3.0 * p1 - 3.0 * p2 + p3) * t3)
}

#[inline]
fn sample_grid_catmull_rom(grid: &[[[f32; 2]; 6]; 6], u: f32, v: f32) -> [f32; 2] {
    let fx = (u * 5.0).clamp(0.0, 5.0);
    let fy = (v * 5.0).clamp(0.0, 5.0);
    let ix = (fx.floor() as isize).clamp(0, 4);
    let iy = (fy.floor() as isize).clamp(0, 4);
    let tx = fx - ix as f32;
    let ty = fy - iy as f32;
    let clamp_i = |k: isize| k.clamp(0, 5) as usize;

    let mut out = [0.0f32; 2];
    for c in 0..2 {
        let mut rows = [0.0f32; 4];
        for (ry, r_out) in rows.iter_mut().enumerate() {
            let gy = clamp_i(iy - 1 + ry as isize);
            let p0 = grid[gy][clamp_i(ix - 1)][c];
            let p1 = grid[gy][clamp_i(ix)][c];
            let p2 = grid[gy][clamp_i(ix + 1)][c];
            let p3 = grid[gy][clamp_i(ix + 2)][c];
            *r_out = catmull_rom(p0, p1, p2, p3, tx);
        }
        out[c] = catmull_rom(rows[0], rows[1], rows[2], rows[3], ty);
    }
    out
}

/// Builds a `33x33` subdivided pinch mesh (`1089` verts) from one of 5 original procedural
/// `6x6` control-point grids. Border vertices have exact zero displacement (`[0.0, 0.0]`) and
/// interior displacement is capped at `<= 0.14` NDC so triangles never fold.
pub fn build_pinch_mesh_preset(preset_idx: usize) -> Vec<PinchVertex> {
    let grid = preset_control_grid(preset_idx);
    let mut verts = Vec::with_capacity(MESH_VERTEX_COUNT);
    let last = MESH_GRID_SIDE - 1;
    let inv = 1.0 / (last as f32);

    for iy in 0..MESH_GRID_SIDE {
        let v = iy as f32 * inv;
        let ndc_y = 1.0 - v * 2.0; // top = +1, bottom = -1
        for ix in 0..MESH_GRID_SIDE {
            let u = ix as f32 * inv;
            let ndc_x = u * 2.0 - 1.0; // left = -1, right = +1
            let is_border = ix == 0 || ix == last || iy == 0 || iy == last;
            let warp_delta = if is_border {
                [0.0, 0.0]
            } else {
                let d = sample_grid_catmull_rom(&grid, u, v);
                // Smooth border taper ensures C1 seam-free clamping at viewport edges.
                let ex = (u * std::f32::consts::PI).sin();
                let ey = (v * std::f32::consts::PI).sin();
                let taper = (ex * ey).clamp(0.0, 1.0).sqrt();
                [
                    (d[0] * taper).clamp(-0.14, 0.14),
                    (d[1] * taper).clamp(-0.14, 0.14),
                ]
            };
            verts.push(PinchVertex {
                base_pos: [ndc_x, ndc_y],
                warp_delta,
                uv: [u, v],
            });
        }
    }
    verts
}

/// Builds the static `u16` triangle-list index buffer for the `33x33` pinch mesh (`6144` indices).
pub fn build_pinch_mesh_indices() -> Vec<u16> {
    let mut indices = Vec::with_capacity(MESH_INDEX_COUNT);
    let s = MESH_GRID_SIDE as u16;
    for iy in 0..(s - 1) {
        for ix in 0..(s - 1) {
            let i00 = iy * s + ix;
            let i10 = i00 + 1;
            let i01 = i00 + s;
            let i11 = i01 + 1;
            indices.push(i00);
            indices.push(i10);
            indices.push(i01);
            indices.push(i10);
            indices.push(i11);
            indices.push(i01);
        }
    }
    indices
}

/// Per-frame parameters supplied by `D2DRenderer` to [`LyricsBackdropGpu::render_frame`].
#[derive(Clone, Copy, Debug)]
pub struct LyricsBackdropParams {
    pub dst_w_px: u32,
    pub dst_h_px: u32,
    pub phase_sec: f32,
    pub audio_bands: [f32; 3],
    pub bright_t: f32,
    pub is_light: bool,
    pub free_blur: bool,
    pub reduce_motion: bool,
    pub cover_changed: bool,
}

// ============================================================================
// Constant Buffers (16-byte aligned)
// ============================================================================

#[repr(C)]
#[derive(Clone, Copy)]
struct RotationCB {
    /// `(cos_a, sin_a, scale, alpha_weight)`
    transform: [f32; 4],
    /// `(offset_x, offset_y, aspect_x, aspect_y)`
    offset_aspect: [f32; 4],
    /// `(scrim_dark, contrast, saturation, feathered_flag)`
    grade: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct BlurCB {
    /// `(dir_x, dir_y, center_weight, 0.0)`
    dir_center: [f32; 4],
    /// `pairs[0..14]`: `(offset_uv, weight, 0, 0)` packed two per float4 -> 7 float4s!
    /// `(off0, w0, off1, w1)` for exact SM4/SM5 alignment without wasted registers.
    taps: [[f32; 4]; BLUR_LINEAR_PAIRS / 2],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct MeshCB {
    /// `(warp_mix, crossfade_t, white_scrim_lift, bright_t)`
    params0: [f32; 4],
    /// `(is_light_f, ceiling_luma, 0.0, 0.0)`
    params1: [f32; 4],
}

// ============================================================================
// Original MIT-licensed HLSL Shaders (Pass 1, Pass 2, Pass 3)
// ============================================================================

const HLSL_ROTATION_VS: &str = r#"
cbuffer RotationCB : register(b0) {
    float4 u_transform;     // cos_a, sin_a, scale, alpha_weight
    float4 u_offset_aspect; // offset_x, offset_y, aspect_x, aspect_y
    float4 u_grade;         // scrim_dark, contrast, saturation, feathered_flag
};

struct VSOut {
    float4 pos : SV_POSITION;
    float2 uv  : TEXCOORD0;
};

VSOut main(uint vid : SV_VertexID) {
    static const float2 corners[6] = {
        float2(-1.0,  1.0),
        float2( 1.0,  1.0),
        float2(-1.0, -1.0),
        float2( 1.0,  1.0),
        float2( 1.0, -1.0),
        float2(-1.0, -1.0),
    };
    float2 p = corners[vid];
    float2 uv = float2(p.x * 0.5 + 0.5, 0.5 - p.y * 0.5);

    float cs = u_transform.x;
    float sn = u_transform.y;
    float sc = u_transform.z;

    float2 scaled = p * sc;
    float2 rot = float2(
        scaled.x * cs - scaled.y * sn,
        scaled.x * sn + scaled.y * cs
    );
    float2 placed = rot * u_offset_aspect.zw + u_offset_aspect.xy;

    VSOut o;
    o.pos = float4(placed, 0.0, 1.0);
    o.uv = uv;
    return o;
}
"#;

const HLSL_ROTATION_PS: &str = r#"
Texture2D u_cover : register(t0);
SamplerState u_sampler : register(s0);

cbuffer RotationCB : register(b0) {
    float4 u_transform;     // cos_a, sin_a, scale, alpha_weight
    float4 u_offset_aspect; // offset_x, offset_y, aspect_x, aspect_y
    float4 u_grade;         // scrim_dark, contrast, saturation, feathered_flag
};

float4 main(float4 pos : SV_POSITION, float2 uv : TEXCOORD0) : SV_TARGET {
    float3 rgb = u_cover.Sample(u_sampler, uv).rgb;

    // Per-instance dark/light scrim with bright-cover safety.
    float scrim = u_grade.x;
    rgb = rgb * (1.0 - scrim);

    // Audio contrast pulse around mid-tone.
    float contrast = u_grade.y;
    rgb = (rgb - 0.5) * contrast + 0.5;

    // Unclamped FP16 Rec.709 saturation boost — intentionally NOT clamped before Gaussian blur.
    float lum = dot(rgb, float3(0.2126, 0.7152, 0.0722));
    float sat = u_grade.z;
    rgb = lerp(lum.xxx, rgb, sat);

    float alpha = u_transform.w;
    if (u_grade.w > 0.5) {
        float dist = length(uv * 2.0 - 1.0);
        alpha *= smoothstep(0.95, 0.35, dist);
    }
    return float4(rgb, saturate(alpha));
}
"#;

const HLSL_FULLSCREEN_VS: &str = r#"
struct VSOut {
    float4 pos : SV_POSITION;
    float2 uv  : TEXCOORD0;
};

VSOut main(uint vid : SV_VertexID) {
    // Full-screen oversized triangle covering [-1, 1]^2 with zero diagonal seam.
    float2 p = float2((vid == 2) ? 3.0 : -1.0, (vid == 1) ? -3.0 : 1.0);
    VSOut o;
    o.pos = float4(p, 0.0, 1.0);
    o.uv = float2(p.x * 0.5 + 0.5, 0.5 - p.y * 0.5);
    return o;
}
"#;

const HLSL_BLUR_PS: &str = r#"
Texture2D u_src : register(t0);
SamplerState u_sampler : register(s0);

cbuffer BlurCB : register(b0) {
    float4 u_dir_center; // dir_x, dir_y, center_weight, 0
    float4 u_taps[7];    // (off0, w0, off1, w1) * 7 = 14 symmetric linear pairs
};

float4 main(float4 pos : SV_POSITION, float2 uv : TEXCOORD0) : SV_TARGET {
    float2 dir = u_dir_center.xy;
    float3 acc = u_src.Sample(u_sampler, uv).rgb * u_dir_center.z;

    [unroll]
    for (int i = 0; i < 7; ++i) {
        float4 t = u_taps[i];
        float2 o0 = dir * t.x;
        float2 o1 = dir * t.z;
        acc += (u_src.Sample(u_sampler, uv + o0).rgb + u_src.Sample(u_sampler, uv - o0).rgb) * t.y;
        acc += (u_src.Sample(u_sampler, uv + o1).rgb + u_src.Sample(u_sampler, uv - o1).rgb) * t.w;
    }
    return float4(acc, 1.0);
}
"#;

const HLSL_MESH_VS: &str = r#"
cbuffer MeshCB : register(b0) {
    float4 u_params0; // warp_mix, crossfade_t, white_scrim_lift, bright_t
    float4 u_params1; // is_light_f, ceiling_luma, 0, 0
};

struct VSIn {
    float2 base_pos   : POSITION;
    float2 warp_delta : TEXCOORD0;
    float2 uv         : TEXCOORD1;
};

struct VSOut {
    float4 pos : SV_POSITION;
    float2 uv  : TEXCOORD0;
};

VSOut main(VSIn v) {
    VSOut o;
    float2 warped = v.base_pos + v.warp_delta * u_params0.x;
    o.pos = float4(warped, 0.0, 1.0);
    o.uv = v.uv;
    return o;
}
"#;

const HLSL_MESH_PS: &str = r#"
Texture2D u_blur_cur  : register(t0);
Texture2D u_blur_prev : register(t1);
SamplerState u_sampler : register(s0);

cbuffer MeshCB : register(b0) {
    float4 u_params0; // warp_mix, crossfade_t, white_scrim_lift, bright_t
    float4 u_params1; // is_light_f, ceiling_luma, 0, 0
};

float ign(float2 p) {
    return frac(52.9829189 * frac(dot(p, float2(0.06711056, 0.00583715))));
}

float4 main(float4 pos : SV_POSITION, float2 uv : TEXCOORD0) : SV_TARGET {
    float cf = u_params0.y;
    float3 rgb = u_blur_cur.Sample(u_sampler, uv).rgb;
    if (cf < 0.999) {
        float3 prev_rgb = u_blur_prev.Sample(u_sampler, uv).rgb;
        rgb = lerp(prev_rgb, rgb, cf);
    }

    // White scrim lift (before tone mapping so bright gradients stay airy without clipping).
    float lift = u_params0.z;
    rgb = lerp(rgb, float3(1.0, 1.0, 1.0), lift);

    // Gentle negative-toe preservation before soft-clip roll-off.
    float3 neg = min(rgb, 0.0);
    rgb = max(rgb, 0.0) + neg * 0.0;

    // Original parametric filmic soft-clip tone map (luminance-preserving + per-channel shoulder).
    float y_in = dot(rgb, float3(0.2126, 0.7152, 0.0722));
    float lum_scale = 1.0 / (1.0 + 0.28 * max(y_in, 0.0));
    float3 chan_soft = rgb / (1.0 + 0.24 * rgb);
    rgb = lerp(rgb * lum_scale, chan_soft, 0.35);

    // Bright-cover dark-mode ceiling guard: prevents pure-white covers from flashing behind white lyrics.
    float bright_t = u_params0.w;
    float is_light = u_params1.x;
    if (is_light < 0.5 && bright_t > 0.001) {
        float ceil_luma = u_params1.y;
        float y_out = dot(rgb, float3(0.2126, 0.7152, 0.0722));
        if (y_out > ceil_luma) {
            float excess = y_out - ceil_luma;
            float compressed = ceil_luma + excess / (1.0 + excess * 4.5);
            rgb *= (compressed / max(y_out, 1e-5));
        }
    }

    // 1:1 physical-pixel TPDF Interleaved Gradient Noise dither (breaks 8-bit gradient banding).
    float d0 = ign(pos.xy);
    float d1 = ign(pos.xy + float2(17.0, 31.0));
    float tpdf = (d0 + d1 - 1.0) / 255.0;
    return float4(saturate(rgb + tpdf), 1.0);
}
"#;

struct ShaderDef {
    cache_key: &'static str,
    source: &'static str,
    name_nul: &'static [u8],
    is_vertex: bool,
}

impl ShaderDef {
    fn target_nul(&self, profile: ShaderProfile) -> &'static [u8] {
        if self.is_vertex {
            profile.vs_target_nul()
        } else {
            profile.ps_target_nul()
        }
    }
}

const SHADERS: [ShaderDef; 6] = [
    ShaderDef {
        cache_key: "lyrics_backdrop_rot_vs_v1",
        source: HLSL_ROTATION_VS,
        name_nul: b"lyrics_backdrop_rot_vs\0",
        is_vertex: true,
    },
    ShaderDef {
        cache_key: "lyrics_backdrop_rot_ps_v1",
        source: HLSL_ROTATION_PS,
        name_nul: b"lyrics_backdrop_rot_ps\0",
        is_vertex: false,
    },
    ShaderDef {
        cache_key: "lyrics_backdrop_fs_vs_v1",
        source: HLSL_FULLSCREEN_VS,
        name_nul: b"lyrics_backdrop_fs_vs\0",
        is_vertex: true,
    },
    ShaderDef {
        cache_key: "lyrics_backdrop_blur_ps_v1",
        source: HLSL_BLUR_PS,
        name_nul: b"lyrics_backdrop_blur_ps\0",
        is_vertex: false,
    },
    ShaderDef {
        cache_key: "lyrics_backdrop_mesh_vs_v1",
        source: HLSL_MESH_VS,
        name_nul: b"lyrics_backdrop_mesh_vs\0",
        is_vertex: true,
    },
    ShaderDef {
        cache_key: "lyrics_backdrop_mesh_ps_v2",
        source: HLSL_MESH_PS,
        name_nul: b"lyrics_backdrop_mesh_ps\0",
        is_vertex: false,
    },
];

/// Fills the shader cache on a background thread, once per process, so that opening the lyrics
/// page for the first time does not compile six shaders inside a frame.
pub fn prewarm_shaders(feature_level: D3D_FEATURE_LEVEL) {
    static REQUESTED: AtomicBool = AtomicBool::new(false);
    if REQUESTED.load(Ordering::Relaxed)
        || REQUESTED.swap(true, Ordering::Relaxed)
        || !ShaderProfile::supports_sm4(feature_level)
    {
        return;
    }
    let profile = ShaderProfile::for_feature_level(feature_level);
    spawn_background_prewarm(
        SHADERS
            .iter()
            .map(|sh| {
                (sh.cache_key, sh.source.to_string(), sh.name_nul, sh.target_nul(profile))
            })
            .collect(),
    );
}

struct BlurSlot {
    _tex: ID3D11Texture2D,
    rtv: ID3D11RenderTargetView,
    srv: ID3D11ShaderResourceView,
}

pub struct LyricsBackdropGpu {
    device: ID3D11Device,
    ctx: ID3D11DeviceContext,
    isolation: D3D11ContextIsolation,
    #[cfg(test)]
    profile: ShaderProfile,
    // Shaders & static pipeline state
    vs_rot: ID3D11VertexShader,
    ps_rot: ID3D11PixelShader,
    vs_fs: ID3D11VertexShader,
    ps_blur: ID3D11PixelShader,
    vs_mesh: ID3D11VertexShader,
    ps_mesh: ID3D11PixelShader,
    input_layout_mesh: ID3D11InputLayout,
    blend_alpha: ID3D11BlendState,
    blend_replace: ID3D11BlendState,
    /// `dst = src * factor + dst * (1 - factor)`.
    blend_mix: ID3D11BlendState,
    rast_none: ID3D11RasterizerState,
    sampler_clamp: ID3D11SamplerState,
    // Constant & geometry buffers
    cb_rot: ID3D11Buffer,
    cb_blur: ID3D11Buffer,
    cb_mesh: ID3D11Buffer,
    ib_mesh: ID3D11Buffer,
    vb_presets: [ID3D11Buffer; MESH_PRESET_COUNT],
    taps_iter: GaussianLinearTaps,
    // Cover downsample bridge (128x128 BGRA8 D2D target <-> D3D11 SRV)
    _cover_tex: ID3D11Texture2D,
    cover_srv: ID3D11ShaderResourceView,
    cover_d2d_bmp: ID2D1Bitmap1,
    // Transient FP16 blur & BGRA8 output targets (rebuilt lazily after release_transient_surfaces)
    rot_slot: Option<BlurSlot>,
    blur_tmp_slot: Option<BlurSlot>,
    blur_slots: [Option<BlurSlot>; 2],
    cur_slot_idx: usize,
    has_prev_slot: bool,
    crossfade_started: Option<Instant>,
    last_is_light: bool,
    output_tex: Option<ID3D11Texture2D>,
    output_rtv: Option<ID3D11RenderTargetView>,
    output_d2d_bmp: Option<ID2D1Bitmap1>,
    output_dims: (u32, u32),
    // Mesh preset & audio state
    active_preset: usize,
    pinch_entered_at: Option<Instant>,
    audio_shaper: AudioBandShaper,
    audio_stepped_at: Option<Instant>,
    /// Exposure (`bright_t`) of the final pass: last drawn, and at the start of the crossfade.
    bright_shown: f32,
    bright_from: f32,
}

impl LyricsBackdropGpu {
    pub fn new(
        device: &ID3D11Device,
        dc: &ID2D1DeviceContext,
        feature_level: D3D_FEATURE_LEVEL,
    ) -> Result<Self, String> {
        let primary_profile = ShaderProfile::for_feature_level(feature_level);
        if !ShaderProfile::supports_sm4(feature_level) {
            return Err(format!("feature level 0x{:X} < 10_0", feature_level.0));
        }

        unsafe {
            let support = device
                .CheckFormatSupport(DXGI_FORMAT_R16G16B16A16_FLOAT)
                .map_err(|e| format!("CheckFormatSupport(RGBA16F) failed: {e}"))?;
            let required = D3D11_FORMAT_SUPPORT_TEXTURE2D.0 as u32
                | D3D11_FORMAT_SUPPORT_RENDER_TARGET.0 as u32
                | D3D11_FORMAT_SUPPORT_SHADER_SAMPLE.0 as u32;
            if (support & required) != required {
                return Err(format!(
                    "RGBA16F missing required render/sample flags (support=0x{support:08X})"
                ));
            }
        }

        // Compile all 3 passes (fall back Sm50 -> Sm40 if driver rejects SM5).
        let (
            profile,
            vs_rot_bc,
            ps_rot_bc,
            vs_fs_bc,
            ps_blur_bc,
            vs_mesh_bc,
            ps_mesh_bc,
        ) = Self::compile_all_shaders(primary_profile)?;
        let _ = &profile;

        unsafe {
            let ctx = device
                .GetImmediateContext()
                .map_err(|e| format!("GetImmediateContext hr=0x{:08X}: {e}", e.code().0 as u32))?;
            let isolation = D3D11ContextIsolation::new(device, &ctx, "lyrics_backdrop_gpu");

            let create_vs = |bc: &[u8], name: &str| -> Result<ID3D11VertexShader, String> {
                let mut out: Option<ID3D11VertexShader> = None;
                device
                    .CreateVertexShader(bc, None, Some(&mut out))
                    .map_err(|e| format!("CreateVertexShader({name}) hr=0x{:08X}: {e}", e.code().0 as u32))?;
                out.ok_or_else(|| format!("{name} null"))
            };
            let create_ps = |bc: &[u8], name: &str| -> Result<ID3D11PixelShader, String> {
                let mut out: Option<ID3D11PixelShader> = None;
                device
                    .CreatePixelShader(bc, None, Some(&mut out))
                    .map_err(|e| format!("CreatePixelShader({name}) hr=0x{:08X}: {e}", e.code().0 as u32))?;
                out.ok_or_else(|| format!("{name} null"))
            };

            let vs_rot = create_vs(&vs_rot_bc, "rot_vs")?;
            let ps_rot = create_ps(&ps_rot_bc, "rot_ps")?;
            let vs_fs = create_vs(&vs_fs_bc, "fs_vs")?;
            let ps_blur = create_ps(&ps_blur_bc, "blur_ps")?;
            let vs_mesh = create_vs(&vs_mesh_bc, "mesh_vs")?;
            let ps_mesh = create_ps(&ps_mesh_bc, "mesh_ps")?;

            let elems = [
                D3D11_INPUT_ELEMENT_DESC {
                    SemanticName: PCSTR(b"POSITION\0".as_ptr()),
                    SemanticIndex: 0,
                    Format: DXGI_FORMAT_R32G32_FLOAT,
                    InputSlot: 0,
                    AlignedByteOffset: 0,
                    InputSlotClass: D3D11_INPUT_PER_VERTEX_DATA,
                    InstanceDataStepRate: 0,
                },
                D3D11_INPUT_ELEMENT_DESC {
                    SemanticName: PCSTR(b"TEXCOORD\0".as_ptr()),
                    SemanticIndex: 0,
                    Format: DXGI_FORMAT_R32G32_FLOAT,
                    InputSlot: 0,
                    AlignedByteOffset: 8,
                    InputSlotClass: D3D11_INPUT_PER_VERTEX_DATA,
                    InstanceDataStepRate: 0,
                },
                D3D11_INPUT_ELEMENT_DESC {
                    SemanticName: PCSTR(b"TEXCOORD\0".as_ptr()),
                    SemanticIndex: 1,
                    Format: DXGI_FORMAT_R32G32_FLOAT,
                    InputSlot: 0,
                    AlignedByteOffset: 16,
                    InputSlotClass: D3D11_INPUT_PER_VERTEX_DATA,
                    InstanceDataStepRate: 0,
                },
            ];
            let mut il_opt: Option<ID3D11InputLayout> = None;
            device
                .CreateInputLayout(&elems, &vs_mesh_bc, Some(&mut il_opt))
                .map_err(|e| format!("CreateInputLayout hr=0x{:08X}: {e}", e.code().0 as u32))?;
            let input_layout_mesh = il_opt.ok_or_else(|| "input_layout_mesh null".to_string())?;

            let mut blend_alpha_desc = D3D11_BLEND_DESC::default();
            blend_alpha_desc.RenderTarget[0] = D3D11_RENDER_TARGET_BLEND_DESC {
                BlendEnable: true.into(),
                SrcBlend: D3D11_BLEND_SRC_ALPHA,
                DestBlend: D3D11_BLEND_INV_SRC_ALPHA,
                BlendOp: D3D11_BLEND_OP_ADD,
                SrcBlendAlpha: D3D11_BLEND_ONE,
                DestBlendAlpha: D3D11_BLEND_INV_SRC_ALPHA,
                BlendOpAlpha: D3D11_BLEND_OP_ADD,
                RenderTargetWriteMask: D3D11_COLOR_WRITE_ENABLE_ALL.0 as u8,
            };
            let mut ba_opt: Option<ID3D11BlendState> = None;
            device
                .CreateBlendState(&blend_alpha_desc, Some(&mut ba_opt))
                .map_err(|e| format!("CreateBlendState(alpha) hr=0x{:08X}: {e}", e.code().0 as u32))?;
            let blend_alpha = ba_opt.ok_or_else(|| "blend_alpha null".to_string())?;

            let mut blend_rep_desc = D3D11_BLEND_DESC::default();
            blend_rep_desc.RenderTarget[0] = D3D11_RENDER_TARGET_BLEND_DESC {
                BlendEnable: false.into(),
                RenderTargetWriteMask: D3D11_COLOR_WRITE_ENABLE_ALL.0 as u8,
                ..Default::default()
            };
            let mut br_opt: Option<ID3D11BlendState> = None;
            device
                .CreateBlendState(&blend_rep_desc, Some(&mut br_opt))
                .map_err(|e| format!("CreateBlendState(replace) hr=0x{:08X}: {e}", e.code().0 as u32))?;
            let blend_replace = br_opt.ok_or_else(|| "blend_replace null".to_string())?;

            let mut blend_mix_desc = D3D11_BLEND_DESC::default();
            blend_mix_desc.RenderTarget[0] = D3D11_RENDER_TARGET_BLEND_DESC {
                BlendEnable: true.into(),
                SrcBlend: D3D11_BLEND_BLEND_FACTOR,
                DestBlend: D3D11_BLEND_INV_BLEND_FACTOR,
                BlendOp: D3D11_BLEND_OP_ADD,
                SrcBlendAlpha: D3D11_BLEND_BLEND_FACTOR,
                DestBlendAlpha: D3D11_BLEND_INV_BLEND_FACTOR,
                BlendOpAlpha: D3D11_BLEND_OP_ADD,
                RenderTargetWriteMask: D3D11_COLOR_WRITE_ENABLE_ALL.0 as u8,
            };
            let mut bm_opt: Option<ID3D11BlendState> = None;
            device
                .CreateBlendState(&blend_mix_desc, Some(&mut bm_opt))
                .map_err(|e| format!("CreateBlendState(mix) hr=0x{:08X}: {e}", e.code().0 as u32))?;
            let blend_mix = bm_opt.ok_or_else(|| "blend_mix null".to_string())?;

            let rast_desc = D3D11_RASTERIZER_DESC {
                FillMode: D3D11_FILL_SOLID,
                CullMode: D3D11_CULL_NONE,
                FrontCounterClockwise: false.into(),
                DepthBias: 0,
                DepthBiasClamp: 0.0,
                SlopeScaledDepthBias: 0.0,
                DepthClipEnable: false.into(),
                ScissorEnable: false.into(),
                MultisampleEnable: false.into(),
                AntialiasedLineEnable: false.into(),
            };
            let mut rast_opt: Option<ID3D11RasterizerState> = None;
            device
                .CreateRasterizerState(&rast_desc, Some(&mut rast_opt))
                .map_err(|e| format!("CreateRasterizerState hr=0x{:08X}: {e}", e.code().0 as u32))?;
            let rast_none = rast_opt.ok_or_else(|| "rast_none null".to_string())?;

            let samp_desc = D3D11_SAMPLER_DESC {
                Filter: D3D11_FILTER_MIN_MAG_MIP_LINEAR,
                AddressU: D3D11_TEXTURE_ADDRESS_CLAMP,
                AddressV: D3D11_TEXTURE_ADDRESS_CLAMP,
                AddressW: D3D11_TEXTURE_ADDRESS_CLAMP,
                MipLODBias: 0.0,
                MaxAnisotropy: 1,
                ComparisonFunc: D3D11_COMPARISON_NEVER,
                BorderColor: [0.0; 4],
                MinLOD: 0.0,
                MaxLOD: f32::MAX,
            };
            let mut samp_opt: Option<ID3D11SamplerState> = None;
            device
                .CreateSamplerState(&samp_desc, Some(&mut samp_opt))
                .map_err(|e| format!("CreateSamplerState hr=0x{:08X}: {e}", e.code().0 as u32))?;
            let sampler_clamp = samp_opt.ok_or_else(|| "sampler_clamp null".to_string())?;

            let make_cb = |size: usize, name: &str| -> Result<ID3D11Buffer, String> {
                let desc = D3D11_BUFFER_DESC {
                    ByteWidth: ((size as u32) + 15) & !15,
                    Usage: D3D11_USAGE_DYNAMIC,
                    BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
                    CPUAccessFlags: D3D11_CPU_ACCESS_WRITE.0 as u32,
                    MiscFlags: 0,
                    StructureByteStride: 0,
                };
                let mut out: Option<ID3D11Buffer> = None;
                device
                    .CreateBuffer(&desc, None, Some(&mut out))
                    .map_err(|e| format!("CreateBuffer({name}) hr=0x{:08X}: {e}", e.code().0 as u32))?;
                out.ok_or_else(|| format!("{name} null"))
            };
            let cb_rot = make_cb(std::mem::size_of::<RotationCB>(), "cb_rot")?;
            let cb_blur = make_cb(std::mem::size_of::<BlurCB>(), "cb_blur")?;
            let cb_mesh = make_cb(std::mem::size_of::<MeshCB>(), "cb_mesh")?;

            let indices = build_pinch_mesh_indices();
            let ib_desc = D3D11_BUFFER_DESC {
                ByteWidth: (indices.len() * std::mem::size_of::<u16>()) as u32,
                Usage: D3D11_USAGE_IMMUTABLE,
                BindFlags: D3D11_BIND_INDEX_BUFFER.0 as u32,
                CPUAccessFlags: 0,
                MiscFlags: 0,
                StructureByteStride: 0,
            };
            let ib_init = D3D11_SUBRESOURCE_DATA {
                pSysMem: indices.as_ptr() as *const _,
                SysMemPitch: 0,
                SysMemSlicePitch: 0,
            };
            let mut ib_opt: Option<ID3D11Buffer> = None;
            device
                .CreateBuffer(&ib_desc, Some(&ib_init), Some(&mut ib_opt))
                .map_err(|e| format!("CreateBuffer(ib_mesh) hr=0x{:08X}: {e}", e.code().0 as u32))?;
            let ib_mesh = ib_opt.ok_or_else(|| "ib_mesh null".to_string())?;

            let mut vb_vec: Vec<ID3D11Buffer> = Vec::with_capacity(MESH_PRESET_COUNT);
            for p_idx in 0..MESH_PRESET_COUNT {
                let verts = build_pinch_mesh_preset(p_idx);
                let vb_desc = D3D11_BUFFER_DESC {
                    ByteWidth: (verts.len() * std::mem::size_of::<PinchVertex>()) as u32,
                    Usage: D3D11_USAGE_IMMUTABLE,
                    BindFlags: D3D11_BIND_VERTEX_BUFFER.0 as u32,
                    CPUAccessFlags: 0,
                    MiscFlags: 0,
                    StructureByteStride: std::mem::size_of::<PinchVertex>() as u32,
                };
                let vb_init = D3D11_SUBRESOURCE_DATA {
                    pSysMem: verts.as_ptr() as *const _,
                    SysMemPitch: 0,
                    SysMemSlicePitch: 0,
                };
                let mut vb_opt: Option<ID3D11Buffer> = None;
                device
                    .CreateBuffer(&vb_desc, Some(&vb_init), Some(&mut vb_opt))
                    .map_err(|e| format!("CreateBuffer(vb_{p_idx}) hr=0x{:08X}: {e}", e.code().0 as u32))?;
                vb_vec.push(vb_opt.ok_or_else(|| format!("vb_{p_idx} null"))?);
            }
            let vb_presets: [ID3D11Buffer; MESH_PRESET_COUNT] =
                vb_vec.try_into().map_err(|_| "vb_presets len".to_string())?;

            // Cover downsample bridge texture (128x128 BGRA8, D2D target + D3D11 SRV)
            let cover_desc = D3D11_TEXTURE2D_DESC {
                Width: COVER_SRC_DIM,
                Height: COVER_SRC_DIM,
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
            let mut cov_opt: Option<ID3D11Texture2D> = None;
            device
                .CreateTexture2D(&cover_desc, None, Some(&mut cov_opt))
                .map_err(|e| format!("CreateTexture2D(cover) hr=0x{:08X}: {e}", e.code().0 as u32))?;
            let cover_tex = cov_opt.ok_or_else(|| "cover_tex null".to_string())?;
            let mut cov_srv_opt: Option<ID3D11ShaderResourceView> = None;
            device
                .CreateShaderResourceView(&cover_tex, None, Some(&mut cov_srv_opt))
                .map_err(|e| format!("CreateSRV(cover) hr=0x{:08X}: {e}", e.code().0 as u32))?;
            let cover_srv = cov_srv_opt.ok_or_else(|| "cover_srv null".to_string())?;
            let cover_surf: IDXGISurface = cover_tex
                .cast()
                .map_err(|e| format!("cover IDXGISurface cast: {e}"))?;
            let cover_props = D2D1_BITMAP_PROPERTIES1 {
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                dpiX: 96.0,
                dpiY: 96.0,
                bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET,
                colorContext: std::mem::ManuallyDrop::new(None),
            };
            let cover_d2d_bmp = dc
                .CreateBitmapFromDxgiSurface(&cover_surf, Some(&cover_props))
                .map_err(|e| format!("CreateBitmapFromDxgiSurface(cover) hr=0x{:08X}: {e}", e.code().0 as u32))?;

            Ok(Self {
                device: device.clone(),
                ctx,
                isolation,
                #[cfg(test)]
                profile,
                vs_rot,
                ps_rot,
                vs_fs,
                ps_blur,
                vs_mesh,
                ps_mesh,
                input_layout_mesh,
                blend_alpha,
                blend_replace,
                blend_mix,
                rast_none,
                sampler_clamp,
                cb_rot,
                cb_blur,
                cb_mesh,
                ib_mesh,
                vb_presets,
                taps_iter: compute_gaussian_linear_taps(BLUR_SIGMA_ITER),
                _cover_tex: cover_tex,
                cover_srv,
                cover_d2d_bmp,
                rot_slot: None,
                blur_tmp_slot: None,
                blur_slots: [None, None],
                cur_slot_idx: 0,
                has_prev_slot: false,
                crossfade_started: None,
                last_is_light: false,
                output_tex: None,
                output_rtv: None,
                output_d2d_bmp: None,
                output_dims: (0, 0),
                active_preset: 0,
                pinch_entered_at: None,
                audio_shaper: AudioBandShaper::new(),
                audio_stepped_at: None,
                bright_shown: 0.0,
                bright_from: 0.0,
            })
        }
    }

    #[allow(clippy::type_complexity)]
    fn compile_all_shaders(
        primary: ShaderProfile,
    ) -> Result<(ShaderProfile, Vec<u8>, Vec<u8>, Vec<u8>, Vec<u8>, Vec<u8>, Vec<u8>), String> {
        let try_profile = |p: ShaderProfile| {
            let mut bytecode = Vec::with_capacity(SHADERS.len());
            for sh in &SHADERS {
                bytecode.push(get_or_compile_hlsl(
                    &p.scoped_cache_key(sh.cache_key),
                    sh.source,
                    sh.name_nul,
                    sh.target_nul(p),
                )?);
            }
            let bytecode: [Vec<u8>; SHADERS.len()] =
                bytecode.try_into().map_err(|_| "shader count".to_string())?;
            let [vs_rot, ps_rot, vs_fs, ps_blur, vs_mesh, ps_mesh] = bytecode;
            Ok::<_, String>((p, vs_rot, ps_rot, vs_fs, ps_blur, vs_mesh, ps_mesh))
        };

        match try_profile(primary) {
            Ok(res) => Ok(res),
            Err(err) => {
                if let Some(fb) = primary.fallback_profile() {
                    crate::logger::warn(
                        "lyrics_backdrop_gpu",
                        &format!("SM compile failed on {primary:?} ({err}); retrying {fb:?}"),
                    );
                    try_profile(fb)
                } else {
                    Err(err)
                }
            }
        }
    }

    #[cfg(test)]
    #[inline]
    pub fn blur_format(&self) -> DXGI_FORMAT {
        DXGI_FORMAT_R16G16B16A16_FLOAT
    }

    #[cfg(test)]
    #[inline]
    pub fn shader_profile(&self) -> ShaderProfile {
        self.profile
    }

    #[inline]
    pub fn cover_d2d_target(&self) -> &ID2D1Bitmap1 {
        &self.cover_d2d_bmp
    }

    #[inline]
    pub fn output_dims(&self) -> (u32, u32) {
        self.output_dims
    }

    #[inline]
    pub fn output_d2d_bitmap(&self) -> Option<&ID2D1Bitmap1> {
        self.output_d2d_bmp.as_ref()
    }

    #[inline]
    pub fn has_transient_surfaces(&self) -> bool {
        self.output_d2d_bmp.is_some()
            || self.rot_slot.is_some()
            || self.blur_tmp_slot.is_some()
            || self.blur_slots.iter().any(|s| s.is_some())
    }

    #[cfg(test)]
    #[inline]
    pub fn active_preset(&self) -> usize {
        self.active_preset
    }

    #[cfg(test)]
    #[inline]
    pub fn finish_crossfade(&mut self) {
        self.has_prev_slot = false;
        self.crossfade_started = None;
    }

    /// Makes the running crossfade `sec` seconds older.
    #[cfg(test)]
    pub fn age_crossfade(&mut self, sec: f32) {
        self.crossfade_started = self
            .crossfade_started
            .and_then(|t| t.checked_sub(std::time::Duration::from_secs_f32(sec)));
    }

    #[inline]
    pub fn is_crossfading(&self) -> bool {
        self.has_prev_slot
            && self
                .crossfade_started
                .is_some_and(|t| t.elapsed().as_secs_f32() < CROSSFADE_SEC)
    }

    /// Eased weight of the current cover over the previous one (`1.0` when not crossfading).
    fn crossfade_t(&self) -> f32 {
        if !self.has_prev_slot {
            return 1.0;
        }
        let inv = 1.0
            - self
                .crossfade_started
                .map_or(1.0, |t| (t.elapsed().as_secs_f32() / CROSSFADE_SEC).clamp(0.0, 1.0));
        1.0 - inv * inv * inv
    }

    /// Chooses a fresh procedural pinch mesh preset (never identical to the previous one) and
    /// resets the smooth entry ease-in timer.
    pub fn select_next_preset(&mut self, seed: u64) {
        let mut h = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15);
        h ^= h >> 30;
        let offset = 1 + (h as usize % (MESH_PRESET_COUNT - 1));
        self.active_preset = (self.active_preset + offset) % MESH_PRESET_COUNT;
        self.pinch_entered_at = Some(Instant::now());
    }

    /// Drops transient FP16 blur & BGRA8 output targets while keeping compiled shaders and mesh VBs.
    pub fn release_transient_surfaces(&mut self) {
        self.rot_slot = None;
        self.blur_tmp_slot = None;
        self.blur_slots = [None, None];
        self.has_prev_slot = false;
        self.crossfade_started = None;
        self.output_d2d_bmp = None;
        self.output_rtv = None;
        self.output_tex = None;
        self.output_dims = (0, 0);
        self.audio_shaper.reset();
        self.audio_stepped_at = None;
    }

    unsafe fn create_blur_slot(&self) -> Result<BlurSlot, String> {
        let desc = D3D11_TEXTURE2D_DESC {
            Width: BLUR_DIM,
            Height: BLUR_DIM,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_R16G16B16A16_FLOAT,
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
        self.device
            .CreateTexture2D(&desc, None, Some(&mut tex_opt))
            .map_err(|e| format!("CreateTexture2D(blur FP16) hr=0x{:08X}: {e}", e.code().0 as u32))?;
        let tex = tex_opt.ok_or_else(|| "blur tex null".to_string())?;
        let mut rtv_opt: Option<ID3D11RenderTargetView> = None;
        self.device
            .CreateRenderTargetView(&tex, None, Some(&mut rtv_opt))
            .map_err(|e| format!("CreateRTV(blur FP16) hr=0x{:08X}: {e}", e.code().0 as u32))?;
        let rtv = rtv_opt.ok_or_else(|| "blur rtv null".to_string())?;
        let mut srv_opt: Option<ID3D11ShaderResourceView> = None;
        self.device
            .CreateShaderResourceView(&tex, None, Some(&mut srv_opt))
            .map_err(|e| format!("CreateSRV(blur FP16) hr=0x{:08X}: {e}", e.code().0 as u32))?;
        let srv = srv_opt.ok_or_else(|| "blur srv null".to_string())?;
        Ok(BlurSlot { _tex: tex, rtv, srv })
    }

    unsafe fn ensure_transient_surfaces(
        &mut self,
        dc: &ID2D1DeviceContext,
        dst_w_px: u32,
        dst_h_px: u32,
    ) -> Result<(), String> {
        if self.rot_slot.is_none() {
            self.rot_slot = Some(self.create_blur_slot()?);
        }
        if self.blur_tmp_slot.is_none() {
            self.blur_tmp_slot = Some(self.create_blur_slot()?);
        }
        if self.blur_slots[0].is_none() {
            self.blur_slots[0] = Some(self.create_blur_slot()?);
        }
        if self.blur_slots[1].is_none() {
            self.blur_slots[1] = Some(self.create_blur_slot()?);
        }
        let w = dst_w_px.clamp(1, 8192);
        let h = dst_h_px.clamp(1, 8192);
        if self.output_dims != (w, h) || self.output_d2d_bmp.is_none() || self.output_rtv.is_none() {
            self.output_d2d_bmp = None;
            self.output_rtv = None;
            self.output_tex = None;
            self.output_dims = (0, 0);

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
            self.device
                .CreateTexture2D(&desc, None, Some(&mut tex_opt))
                .map_err(|e| format!("CreateTexture2D(output) hr=0x{:08X}: {e}", e.code().0 as u32))?;
            let tex = tex_opt.ok_or_else(|| "output tex null".to_string())?;
            let mut rtv_opt: Option<ID3D11RenderTargetView> = None;
            self.device
                .CreateRenderTargetView(&tex, None, Some(&mut rtv_opt))
                .map_err(|e| format!("CreateRTV(output) hr=0x{:08X}: {e}", e.code().0 as u32))?;
            let rtv = rtv_opt.ok_or_else(|| "output rtv null".to_string())?;
            let surf: IDXGISurface = tex
                .cast()
                .map_err(|e| format!("output IDXGISurface cast: {e}"))?;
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
            let bmp = dc
                .CreateBitmapFromDxgiSurface(&surf, Some(&props))
                .map_err(|e| {
                    format!("CreateBitmapFromDxgiSurface(output) hr=0x{:08X}: {e}", e.code().0 as u32)
                })?;

            self.output_tex = Some(tex);
            self.output_rtv = Some(rtv);
            self.output_d2d_bmp = Some(bmp);
            self.output_dims = (w, h);
        }
        Ok(())
    }

    unsafe fn write_cb<T: Copy>(&self, buf: &ID3D11Buffer, val: &T) {
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        if self
            .ctx
            .Map(buf, 0, D3D11_MAP_WRITE_DISCARD, 0, Some(&mut mapped))
            .is_ok()
            && !mapped.pData.is_null()
        {
            std::ptr::copy_nonoverlapping(val, mapped.pData as *mut T, 1);
            self.ctx.Unmap(buf, 0);
        }
    }

    /// Executes Pass 1 (Rotation 3-instance FP16) -> Pass 2 (2-iter separable Gaussian Blur FP16)
    /// -> Pass 3 (33x33 Procedural Pinch Mesh + crossfade + white lift + filmic soft-clip + TPDF dither).
    ///
    /// Caller MUST have already rendered the latest cover art into `cover_d2d_target()` and flushed `dc`.
    pub fn render_frame(
        &mut self,
        dc: &ID2D1DeviceContext,
        params: &LyricsBackdropParams,
    ) -> Result<ID2D1Bitmap1, String> {
        let w = params.dst_w_px.clamp(1, 8192);
        let h = params.dst_h_px.clamp(1, 8192);
        unsafe {
            self.ensure_transient_surfaces(dc, w, h)?;

            // Never crossfade a stale opposing-theme scrim texture on Light/Dark switches.
            if self.last_is_light != params.is_light {
                self.has_prev_slot = false;
                self.crossfade_started = None;
                self.last_is_light = params.is_light;
            }

            // Advance double-slot crossfade on cover artwork switch.
            let mut fold_mix = None;
            if params.reduce_motion {
                self.has_prev_slot = false;
                self.crossfade_started = None;
            } else if params.cover_changed {
                if self.crossfade_started.is_some() || self.has_prev_slot {
                    let shown_t = self.crossfade_t();
                    if self.has_prev_slot && shown_t < 0.999 {
                        // Still blending from an earlier cover: keep what is on screen as the
                        // outgoing image, or the half-faded cover would jump to full strength.
                        fold_mix = Some(shown_t);
                    } else {
                        self.cur_slot_idx = 1 - self.cur_slot_idx;
                    }
                    self.has_prev_slot = true;
                    self.bright_from = self.bright_shown;
                }
                self.crossfade_started = Some(Instant::now());
            } else if self.crossfade_started.is_none() {
                self.crossfade_started = Some(Instant::now());
            }
            let crossfade_t = self.crossfade_t();
            if crossfade_t >= 0.999 && self.has_prev_slot {
                self.has_prev_slot = false;
                self.crossfade_started = None;
            }

            let bands = if params.reduce_motion {
                self.audio_shaper.reset();
                self.audio_stepped_at = None;
                [0.0; 3]
            } else {
                let now = Instant::now();
                let dt = self
                    .audio_stepped_at
                    .replace(now)
                    .map_or(AudioBandShaper::STEP_SEC, |t| (now - t).as_secs_f32());
                self.audio_shaper.advance(params.audio_bands, dt)
            };
            let (bass_s, mid_s, high_s) = (bands[0], bands[1], bands[2]);
            let bright_t = params.bright_t.clamp(0.0, 1.0);
            // The final pass grades both covers at once, so its exposure moves with the crossfade.
            let bright_out = if self.has_prev_slot {
                self.bright_from + (bright_t - self.bright_from) * crossfade_t
            } else {
                bright_t
            };
            self.bright_shown = bright_out;
            let is_light = params.is_light;
            let phase = params.phase_sec;

            // Aspect compensation inside square RT so rotated album covers keep circular symmetry.
            let aspect = (w as f32) / (h as f32).max(1.0);
            let (aspect_x, aspect_y) = if aspect >= 1.0 {
                (1.0, aspect.min(2.2))
            } else {
                ((1.0 / aspect).min(2.2), 1.0)
            };
            let zoom_pulse = 1.0 + bass_s * 0.20 + mid_s * 0.08;
            let contrast = 1.0 + mid_s * 0.26 + bass_s * 0.10;
            let sat_base = if is_light {
                1.85
            } else if params.free_blur {
                2.35
            } else {
                2.10
            };
            let sat = (sat_base + high_s * 0.20 - bright_t * 0.35).max(1.1);

            let cur_idx = self.cur_slot_idx;
            let prev_idx = 1 - cur_idx;
            let (Some(rot_slot), Some(tmp_slot), Some(cur_slot), Some(prev_slot), Some(out_rtv)) = (
                self.rot_slot.as_ref(),
                self.blur_tmp_slot.as_ref(),
                self.blur_slots[cur_idx].as_ref(),
                self.blur_slots[prev_idx].as_ref(),
                self.output_rtv.as_ref(),
            ) else {
                return Err("transient surfaces missing".to_string());
            };

            let _guard = self.isolation.enter(&self.ctx);
            self.ctx.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            self.ctx.RSSetState(&self.rast_none);
            let samps = [Some(self.sampler_clamp.clone())];
            self.ctx.PSSetSamplers(0, Some(&samps));

            let blur_vp = D3D11_VIEWPORT {
                TopLeftX: 0.0,
                TopLeftY: 0.0,
                Width: BLUR_DIM as f32,
                Height: BLUR_DIM as f32,
                MinDepth: 0.0,
                MaxDepth: 1.0,
            };
            let out_vp = D3D11_VIEWPORT {
                TopLeftX: 0.0,
                TopLeftY: 0.0,
                Width: w as f32,
                Height: h as f32,
                MinDepth: 0.0,
                MaxDepth: 1.0,
            };

            if let Some(mix) = fold_mix {
                let copy_cb = BlurCB {
                    dir_center: [0.0, 0.0, 1.0, 0.0],
                    taps: [[0.0; 4]; BLUR_LINEAR_PAIRS / 2],
                };
                self.write_cb(&self.cb_blur, &copy_cb);
                self.ctx
                    .OMSetRenderTargets(Some(&[Some(prev_slot.rtv.clone())]), None);
                self.ctx
                    .OMSetBlendState(&self.blend_mix, Some(&[mix; 4]), 0xFFFF_FFFF);
                self.ctx.RSSetViewports(Some(&[blur_vp]));
                self.ctx.IASetInputLayout(None::<&ID3D11InputLayout>);
                self.ctx.VSSetShader(&self.vs_fs, None);
                self.ctx.PSSetShader(&self.ps_blur, None);
                self.ctx
                    .PSSetConstantBuffers(0, Some(&[Some(self.cb_blur.clone())]));
                self.ctx
                    .PSSetShaderResources(0, Some(&[Some(cur_slot.srv.clone())]));
                self.ctx.Draw(3, 0);
                self.ctx.PSSetShaderResources(0, Some(&[None]));
            }

            // ------------------------------------------------------------------
            // Pass 1: 3-instance rotated/offset/scaled cover composition (RGBA16F)
            // ------------------------------------------------------------------
            let clear_col = [0.0f32, 0.0, 0.0, 1.0];
            self.ctx.ClearRenderTargetView(&rot_slot.rtv, &clear_col);
            self.ctx
                .OMSetRenderTargets(Some(&[Some(rot_slot.rtv.clone())]), None);
            self.ctx.OMSetBlendState(&self.blend_alpha, None, 0xFFFF_FFFF);
            self.ctx.RSSetViewports(Some(&[blur_vp]));
            self.ctx.IASetInputLayout(None::<&ID3D11InputLayout>);
            self.ctx.VSSetShader(&self.vs_rot, None);
            self.ctx.PSSetShader(&self.ps_rot, None);
            self.ctx
                .VSSetConstantBuffers(0, Some(&[Some(self.cb_rot.clone())]));
            self.ctx
                .PSSetConstantBuffers(0, Some(&[Some(self.cb_rot.clone())]));
            self.ctx
                .PSSetShaderResources(0, Some(&[Some(self.cover_srv.clone())]));

            let instances: [(f32, f32, f32, f32, f32, f32); 3] = [
                // (scale, offset_x, offset_y, period_sec, alpha_weight, feathered)
                (1.42, 0.0, 0.0, ROTATION_PERIODS_SEC[0], 1.0, 0.0),
                (0.78, -0.25, 0.15, ROTATION_PERIODS_SEC[1], 0.74, 1.0),
                (0.78, 0.58, 0.55, ROTATION_PERIODS_SEC[2], 0.70, 1.0),
            ];
            let base_scrim = if is_light {
                0.32 + bright_t * 0.14
            } else {
                (if params.free_blur { 0.34 } else { 0.40 }) + bright_t * 0.36
            };
            for (i, &(base_sc, ox, oy, period, alpha_w, feathered)) in
                instances.iter().enumerate()
            {
                let angle = phase * (TAU / period);
                let cb = RotationCB {
                    transform: [angle.cos(), angle.sin(), base_sc * zoom_pulse, alpha_w],
                    offset_aspect: [ox, oy, aspect_x, aspect_y],
                    grade: [
                        (base_scrim + 0.0075 * (i as f32)).clamp(0.0, 0.88),
                        contrast,
                        sat,
                        feathered,
                    ],
                };
                self.write_cb(&self.cb_rot, &cb);
                self.ctx.Draw(6, 0);
            }
            // Unbind cover SRV before next pass.
            self.ctx.PSSetShaderResources(0, Some(&[None]));

            // ------------------------------------------------------------------
            // Pass 2: 2-iteration separable H+V Gaussian Blur on RGBA16F
            // ------------------------------------------------------------------
            self.ctx.OMSetBlendState(&self.blend_replace, None, 0xFFFF_FFFF);
            self.ctx.VSSetShader(&self.vs_fs, None);
            self.ctx.PSSetShader(&self.ps_blur, None);
            self.ctx
                .PSSetConstantBuffers(0, Some(&[Some(self.cb_blur.clone())]));

            let inv_dim = 1.0 / (BLUR_DIM as f32);
            let make_blur_cb = |dx: f32, dy: f32| {
                let mut taps = [[0.0f32; 4]; BLUR_LINEAR_PAIRS / 2];
                for (i, dst) in taps.iter_mut().enumerate() {
                    let (o0, w0) = self.taps_iter.pairs[i * 2];
                    let (o1, w1) = self.taps_iter.pairs[i * 2 + 1];
                    *dst = [o0 * inv_dim, w0, o1 * inv_dim, w1];
                }
                BlurCB {
                    dir_center: [dx, dy, self.taps_iter.center_weight, 0.0],
                    taps,
                }
            };
            let cb_h = make_blur_cb(1.0, 0.0);
            let cb_v = make_blur_cb(0.0, 1.0);

            let run_blur_step = |src_srv: &ID3D11ShaderResourceView,
                                 dst_rtv: &ID3D11RenderTargetView,
                                 cb: &BlurCB| {
                self.ctx.OMSetRenderTargets(Some(&[Some(dst_rtv.clone())]), None);
                self.ctx
                    .PSSetShaderResources(0, Some(&[Some(src_srv.clone())]));
                self.write_cb(&self.cb_blur, cb);
                self.ctx.Draw(3, 0);
                self.ctx.PSSetShaderResources(0, Some(&[None]));
                self.ctx.OMSetRenderTargets(None, None);
            };

            // Iteration 1: rot -> tmp (H), tmp -> rot (V)
            run_blur_step(&rot_slot.srv, &tmp_slot.rtv, &cb_h);
            run_blur_step(&tmp_slot.srv, &rot_slot.rtv, &cb_v);
            // Iteration 2: rot -> tmp (H), tmp -> blur_slots[cur] (V)
            run_blur_step(&rot_slot.srv, &tmp_slot.rtv, &cb_h);
            run_blur_step(&tmp_slot.srv, &cur_slot.rtv, &cb_v);

            // ------------------------------------------------------------------
            // Pass 3: 33x33 Procedural Pinch Mesh + Crossfade + Lift + Filmic + TPDF
            // ------------------------------------------------------------------
            let pinch_ease = if params.reduce_motion {
                0.0
            } else if let Some(entered) = self.pinch_entered_at {
                let t = (entered.elapsed().as_secs_f32() / PINCH_EASE_SEC).clamp(0.0, 1.0);
                t * t * (3.0 - 2.0 * t)
            } else {
                1.0
            };
            let warp_mix = (0.5 + 0.5 * (phase * (TAU / PINCH_BREATH_PERIOD_SEC)).sin()) * pinch_ease;
            let lift = if is_light {
                0.10
            } else {
                0.050 * (1.0 - 0.78 * bright_out)
            };
            let ceiling_luma = 1.0 - 0.48 * bright_out; // dark mode pure-white art capped ~0.52
            let mesh_cb = MeshCB {
                params0: [warp_mix, crossfade_t, lift, bright_out],
                params1: [if is_light { 1.0 } else { 0.0 }, ceiling_luma, 0.0, 0.0],
            };

            self.ctx
                .OMSetRenderTargets(Some(&[Some(out_rtv.clone())]), None);
            self.ctx.RSSetViewports(Some(&[out_vp]));
            self.ctx.IASetInputLayout(&self.input_layout_mesh);
            let stride = std::mem::size_of::<PinchVertex>() as u32;
            let offset = 0u32;
            let vb = self.vb_presets[self.active_preset].clone();
            self.ctx
                .IASetVertexBuffers(0, 1, Some(&Some(vb)), Some(&stride), Some(&offset));
            self.ctx
                .IASetIndexBuffer(&self.ib_mesh, DXGI_FORMAT_R16_UINT, 0);
            self.ctx.VSSetShader(&self.vs_mesh, None);
            self.ctx.PSSetShader(&self.ps_mesh, None);
            self.ctx
                .VSSetConstantBuffers(0, Some(&[Some(self.cb_mesh.clone())]));
            self.ctx
                .PSSetConstantBuffers(0, Some(&[Some(self.cb_mesh.clone())]));
            self.write_cb(&self.cb_mesh, &mesh_cb);
            let srvs = [Some(cur_slot.srv.clone()), Some(prev_slot.srv.clone())];
            self.ctx.PSSetShaderResources(0, Some(&srvs));
            self.ctx.DrawIndexed(MESH_INDEX_COUNT as u32, 0, 0);
            self.ctx.PSSetShaderResources(0, Some(&[None, None]));
            self.ctx.OMSetRenderTargets(None, None);

            self.output_d2d_bmp
                .clone()
                .ok_or_else(|| "output_d2d_bmp missing after render".to_string())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn audio_band_shaper_fir_asymmetric_decay_and_thresholds() {
        let mut shaper = AudioBandShaper::new();
        assert_eq!(shaper.push([0.0, 0.0, 0.0]), [0.0; 3]);
        // Below threshold produces exact zero.
        for _ in 0..8 {
            assert_eq!(shaper.push([0.15, 0.20, 0.25]), [0.0; 3]);
        }
        // Loud spike climbs strongly (attack > decay).
        let mut peak = [0.0f32; 3];
        for _ in 0..16 {
            peak = shaper.push([0.95, 0.95, 0.95]);
        }
        assert!(peak[0] > 0.5 && peak[1] > 0.4 && peak[2] > 0.3, "peak={peak:?}");
        let after_1_drop = shaper.push([0.0, 0.0, 0.0]);
        assert!(after_1_drop[0] < peak[0] && after_1_drop[0] > peak[0] * 0.4);
        shaper.reset();
        assert_eq!(shaper.current(), [0.0; 3]);
    }

    #[test]
    fn audio_response_does_not_depend_on_the_frame_rate() {
        let run = |fps: f32| {
            let mut shaper = AudioBandShaper::new();
            for _ in 0..(fps * 0.5) as u32 {
                shaper.advance([0.9; 3], 1.0 / fps);
            }
            let loud = shaper.current();
            for _ in 0..(fps * 0.3) as u32 {
                shaper.advance([0.0; 3], 1.0 / fps);
            }
            [loud, shaper.current()]
        };
        let base = run(30.0);
        assert!(base[1][0] < base[0][0] * 0.8 && base[1][0] > 0.0, "{base:?}");
        for fps in [60.0, 120.0, 144.0, 240.0] {
            let got = run(fps);
            for i in 0..2 {
                for b in 0..3 {
                    assert!(
                        (got[i][b] - base[i][b]).abs() < 0.12,
                        "fps={fps} got={got:?} base={base:?}"
                    );
                }
            }
        }
        // A frame just under the step length still steps.
        let mut shaper = AudioBandShaper::new();
        for _ in 0..10 {
            shaper.advance([0.9; 3], 0.0332);
        }
        let mut pushed = AudioBandShaper::new();
        for _ in 0..10 {
            pushed.push([0.9; 3]);
        }
        assert_eq!(shaper.current(), pushed.current());
    }

    #[test]
    fn phase_loop_is_seamless() {
        for period in ROTATION_PERIODS_SEC.into_iter().chain([PINCH_BREATH_PERIOD_SEC]) {
            assert_eq!(PHASE_LOOP_SEC % f64::from(period), 0.0, "period {period}");
        }
        let d2d_loop = 200.0 * std::f64::consts::PI;
        let off = PHASE_LOOP_SEC % d2d_loop;
        assert!(off.min(d2d_loop - off) < 1.2, "off={off}");
    }

    #[test]
    fn pinch_mesh_presets_are_finite_border_pinned_and_fold_free() {
        let indices = build_pinch_mesh_indices();
        assert_eq!(indices.len(), MESH_INDEX_COUNT);
        let last = MESH_GRID_SIDE - 1;
        for p in 0..MESH_PRESET_COUNT {
            let verts = build_pinch_mesh_preset(p);
            assert_eq!(verts.len(), MESH_VERTEX_COUNT);
            for iy in 0..MESH_GRID_SIDE {
                for ix in 0..MESH_GRID_SIDE {
                    let v = verts[iy * MESH_GRID_SIDE + ix];
                    assert!(v.base_pos[0].is_finite() && v.base_pos[1].is_finite());
                    assert!(v.warp_delta[0].is_finite() && v.warp_delta[1].is_finite());
                    if ix == 0 || ix == last || iy == 0 || iy == last {
                        assert_eq!(v.warp_delta, [0.0, 0.0], "preset {p} border ({ix},{iy})");
                    } else {
                        assert!(
                            v.warp_delta[0].abs() <= 0.141 && v.warp_delta[1].abs() <= 0.141,
                            "preset {p} interior ({ix},{iy}) {:?}",
                            v.warp_delta
                        );
                    }
                }
            }
            // Check every triangle keeps consistent positive/negative signed area at max warp.
            for tri in indices.chunks_exact(3) {
                let a = verts[tri[0] as usize];
                let b = verts[tri[1] as usize];
                let c = verts[tri[2] as usize];
                let pos = |v: PinchVertex| [v.base_pos[0] + v.warp_delta[0], v.base_pos[1] + v.warp_delta[1]];
                let (pa, pb, pc) = (pos(a), pos(b), pos(c));
                let area2 = (pb[0] - pa[0]) * (pc[1] - pa[1]) - (pb[1] - pa[1]) * (pc[0] - pa[0]);
                // Base winding has negative area2 because ndc_y goes top (+1) to bottom (-1).
                assert!(area2 < 0.0, "preset {p} folded triangle area2={area2}");
            }
        }
    }

    #[test]
    fn gaussian_linear_taps_sum_to_one() {
        let taps = compute_gaussian_linear_taps(BLUR_SIGMA_ITER);
        let mut total = taps.center_weight;
        let mut var = 0.0f32;
        for (off, w) in taps.pairs {
            assert!(off > 0.0 && w >= 0.0);
            total += 2.0 * w;
            var += 2.0 * w * off * off;
        }
        assert!((total - 1.0).abs() < 1e-4, "total={total}");
        assert!(var.sqrt() > 8.5 && var.sqrt() < 12.5, "sigma_eff={}", var.sqrt());
        assert!(
            (var.sqrt() * std::f32::consts::SQRT_2 - BLUR_SIGMA_TOTAL).abs() < 4.5,
            "two-pass sigma_total mismatch"
        );
    }

    #[test]
    fn high_precision_backdrop_brightness_sits_between_old_dark_and_legacy() {
        let eval_hp = |rgb: f32, bright_t: f32, free_blur: bool| -> f32 {
            let base_scrim = (if free_blur { 0.34 } else { 0.40 }) + bright_t * 0.36;
            let lift = 0.050 * (1.0 - 0.78 * bright_t);
            let lifted = (rgb * (1.0 - base_scrim)) * (1.0 - lift) + lift;
            let lum_scale = 1.0 / (1.0 + 0.28 * lifted.max(0.0));
            let chan_soft = lifted / (1.0 + 0.24 * lifted);
            lifted * lum_scale * 0.65 + chan_soft * 0.35
        };
        let old_hp = 0.311f32;
        let legacy_free = 0.65 * (1.0 - 0.24);
        let new_hp_free = eval_hp(0.65, 0.0, true);
        let new_hp_soft = eval_hp(0.65, 0.0, false);
        assert!(
            new_hp_free > old_hp && new_hp_free < legacy_free,
            "free_blur={new_hp_free} not between old={old_hp} and legacy={legacy_free}"
        );
        assert!(
            new_hp_soft > old_hp && new_hp_soft < 0.65 * (1.0 - 0.34),
            "soft={new_hp_soft} not between old={old_hp} and legacy_soft"
        );
        let white_dark = eval_hp(1.0, 1.0, true);
        assert!(white_dark < 0.52, "pure white cover too bright: {white_dark}");
    }
}
