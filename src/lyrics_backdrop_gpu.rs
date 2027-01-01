#![cfg(target_os = "windows")]

//! Native Direct3D 11 + HLSL port of the LyricsBlossom dynamic backdrop pipeline.
//!
//! Stages:
//! 1. **Cover Analysis & Crossfade (`128x128`, `MIRROR` wrap)**: CPU 6-metric Rec.709 analysis
//!    chooses adaptive `u_blackScrimAlpha` (`0.50` vs `0.35`), crossfading linearly over `300 ms`.
//! 2. **Stage 1 (`Backdrop.MeshSource`)**: Quantized offscreen target (`1366x1024` / `645x1398`,
//!    `0.05` step, min `24x24`) running the 3-layer rotating mirrored cover shader with low/mid
//!    quadratic scale pulse, low-band contrast pulse, high-band Rec.709 saturation drift, and
//!    standard (`+0.095`) / retro-landscape (`-0.10`) white scrim.
//! 3. **Stage 2 (`Backdrop.BroadBlur`)**: 4-level `RGBA16F` pyramid — 4-tap downsample, 2-pass
//!    separable 9-tap bilinear-packed symmetric Gaussian blur, and 4-tap cubic B-spline upsample.
//!    Blur radius slews smoothly at `(dt_ms / 16.6667) * 0.5` per frame.
//! 4. **Stage 3 (Fluid Mesh Warp)**: Subdivided `9x9` (landscape, `65x65` verts) or `6x6`
//!    (portrait / retro landscape, `41x41` verts) mesh evaluated via tensor-product Uniform Cubic
//!    B-Spline over the 16 control-point grids with `3%` outward margin, `acos(sin(...)) -> smoothstep`
//!    breathing wave, `400 ms` `cubic-bezier(0.42, 0, 0.58, 1)` lyric transition, optional portrait
//!    vibrant scrim, optional wireframe overlay, stage debug views (`Final`/`Blur`/`Raw3Layer`/`Split`),
//!    and 1:1 physical-pixel TPDF Interleaved Gradient Noise dithering.
//!
//! All D3D11 commands run inside [`D3D11ContextIsolation`] so Direct2D 1.1's shared pipeline
//! state is preserved with zero `EndDraw` errors.

use crate::viz_shader_cache::{get_or_compile_hlsl, D3D11ContextIsolation, ShaderProfile};
use serde::{Deserialize, Serialize};
use std::hash::{Hash, Hasher};
use std::time::Instant;
use windows::core::{Interface, PCSTR};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_PIXEL_FORMAT,
};
use windows::Win32::Graphics::Direct2D::{
    ID2D1Bitmap1, ID2D1DeviceContext, D2D1_BITMAP_OPTIONS_NONE, D2D1_BITMAP_OPTIONS_TARGET,
    D2D1_BITMAP_PROPERTIES1,
};
use windows::Win32::Graphics::Direct3D::{
    D3D_FEATURE_LEVEL, D3D_PRIMITIVE_TOPOLOGY_LINELIST, D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST,
};
use windows::Win32::Graphics::Direct3D11::{
    ID3D11BlendState, ID3D11Buffer, ID3D11Device, ID3D11DeviceContext, ID3D11InputLayout,
    ID3D11PixelShader, ID3D11RasterizerState, ID3D11RenderTargetView, ID3D11SamplerState,
    ID3D11ShaderResourceView, ID3D11Texture2D, ID3D11VertexShader, D3D11_BIND_CONSTANT_BUFFER,
    D3D11_BIND_INDEX_BUFFER, D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE,
    D3D11_BIND_VERTEX_BUFFER, D3D11_BLEND_DESC, D3D11_BLEND_INV_SRC_ALPHA, D3D11_BLEND_ONE,
    D3D11_BLEND_OP_ADD, D3D11_BLEND_SRC_ALPHA, D3D11_BUFFER_DESC, D3D11_COLOR_WRITE_ENABLE_ALL,
    D3D11_COMPARISON_NEVER, D3D11_CPU_ACCESS_WRITE, D3D11_CULL_NONE, D3D11_FILL_SOLID,
    D3D11_FILTER_MIN_MAG_MIP_LINEAR, D3D11_FORMAT_SUPPORT_RENDER_TARGET,
    D3D11_FORMAT_SUPPORT_SHADER_SAMPLE, D3D11_FORMAT_SUPPORT_TEXTURE2D,
    D3D11_INPUT_ELEMENT_DESC, D3D11_INPUT_PER_VERTEX_DATA, D3D11_MAPPED_SUBRESOURCE,
    D3D11_MAP_WRITE_DISCARD, D3D11_RASTERIZER_DESC, D3D11_RENDER_TARGET_BLEND_DESC,
    D3D11_SAMPLER_DESC, D3D11_SUBRESOURCE_DATA, D3D11_TEXTURE2D_DESC,
    D3D11_TEXTURE_ADDRESS_CLAMP, D3D11_TEXTURE_ADDRESS_MIRROR, D3D11_USAGE_DEFAULT,
    D3D11_USAGE_DYNAMIC, D3D11_USAGE_IMMUTABLE, D3D11_VIEWPORT,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_R16G16B16A16_FLOAT,
    DXGI_FORMAT_R16_UINT, DXGI_FORMAT_R32G32_FLOAT, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::IDXGISurface;

pub const COVER_SRC_DIM: u32 = 128;
pub const MESH_PRESET_COUNT: usize = 5;
pub const CROSSFADE_MS: f32 = 300.0;
pub const LYRIC_TRANS_MS: f32 = 400.0;
pub const REACTIVITY_FADE_RATE_PER_MS: f32 = 0.0025; // 400 ms fade
pub const PYRAMID_LEVELS: usize = 4;
pub const GAUSS_PAIRS: usize = 8; // 1 center + 8 bilinear pairs covering [-16..+16]

pub const SENSITIVITY_MIN: f32 = 0.0;
pub const SENSITIVITY_MAX: f32 = 2.5;
pub const SPEED_MUL_MIN: f32 = 0.0;
pub const SPEED_MUL_MAX: f32 = 4.0;
pub const BASE_SAT_MIN: f32 = 0.5;
pub const BASE_SAT_MAX: f32 = 3.5;
pub const MANUAL_SCRIM_MIN: f32 = 0.0;
pub const MANUAL_SCRIM_MAX: f32 = 0.85;
pub const MANUAL_BLUR_MIN: f32 = 0.0;
pub const MANUAL_BLUR_MAX: f32 = 120.0;
pub const AUTO_SCRIM_BASE_FACTOR: f32 = 1.2;
pub const AUTO_BLUR_BASE_FACTOR: f32 = 1.2;

#[inline]
pub fn resolve_auto_scrim(base_scrim: f32) -> f32 {
    (base_scrim * AUTO_SCRIM_BASE_FACTOR).clamp(MANUAL_SCRIM_MIN, MANUAL_SCRIM_MAX)
}

#[inline]
pub fn resolve_auto_blur(
    has_lyrics: bool,
    is_land: bool,
    is_retro_land: bool,
    view_w: f32,
    view_h: f32,
) -> f32 {
    let base = if has_lyrics {
        if is_retro_land {
            47.5
        } else if is_land {
            60.0
        } else if view_w > 1024.0 || view_h > 1200.0 {
            47.5
        } else {
            42.5
        }
    } else if is_land {
        100.0
    } else {
        80.0
    };
    (base * AUTO_BLUR_BASE_FACTOR).clamp(MANUAL_BLUR_MIN, MANUAL_BLUR_MAX)
}

// ============================================================================
// Public Config, Stage Enum & CPU Cover Scrim Analyzer
// ============================================================================

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum BackdropStageView {
    #[default]
    Final,
    Blur,
    Raw3Layer,
    Split,
}

impl BackdropStageView {
    pub const ALL: [Self; 4] = [Self::Final, Self::Blur, Self::Raw3Layer, Self::Split];

    #[inline]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Final => "最终",
            Self::Blur => "模糊",
            Self::Raw3Layer => "三层",
            Self::Split => "对比",
        }
    }

    #[inline]
    pub const fn as_u32(self) -> u32 {
        match self {
            Self::Final => 0,
            Self::Blur => 1,
            Self::Raw3Layer => 2,
            Self::Split => 3,
        }
    }
}

fn default_true() -> bool {
    true
}
fn default_one() -> f32 {
    1.0
}
fn default_base_sat() -> f32 {
    2.0
}
fn default_manual_scrim() -> f32 {
    0.35
}
fn default_manual_blur() -> f32 {
    60.0
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct LyricsBackdropConfig {
    #[serde(default = "default_true")]
    pub audio_reactivity: bool,
    #[serde(default = "default_true")]
    pub volume_norm: bool,
    #[serde(default = "default_one")]
    pub sensitivity: f32,
    /// `0` = auto-rotate on entry, `1..=5` = locked preset P1..P5.
    #[serde(default)]
    pub mesh_preset: u8,
    #[serde(default)]
    pub retro_style: bool,
    #[serde(default)]
    pub reduce_motion: bool,
    #[serde(default)]
    pub portrait_scrim: bool,
    #[serde(default)]
    pub wireframe: bool,
    #[serde(default)]
    pub stage: BackdropStageView,
    #[serde(default = "default_one")]
    pub speed_mul: f32,
    #[serde(default = "default_base_sat")]
    pub base_saturation: f32,
    #[serde(default = "default_true")]
    pub auto_scrim: bool,
    #[serde(default = "default_manual_scrim")]
    pub manual_scrim: f32,
    #[serde(default = "default_true")]
    pub auto_blur: bool,
    #[serde(default = "default_manual_blur")]
    pub manual_blur: f32,
}

impl Default for LyricsBackdropConfig {
    fn default() -> Self {
        Self {
            audio_reactivity: true,
            volume_norm: true,
            sensitivity: 1.0,
            mesh_preset: 0,
            retro_style: false,
            reduce_motion: false,
            portrait_scrim: false,
            wireframe: false,
            stage: BackdropStageView::Final,
            speed_mul: 1.0,
            base_saturation: 2.0,
            auto_scrim: true,
            manual_scrim: 0.35,
            auto_blur: true,
            manual_blur: 60.0,
        }
    }
}

impl LyricsBackdropConfig {
    pub fn clamped(self) -> Self {
        let clamp_f = |v: f32, lo: f32, hi: f32, def: f32| {
            if v.is_finite() {
                v.clamp(lo, hi)
            } else {
                def
            }
        };
        Self {
            mesh_preset: self.mesh_preset.min(MESH_PRESET_COUNT as u8),
            sensitivity: clamp_f(self.sensitivity, SENSITIVITY_MIN, SENSITIVITY_MAX, 1.0),
            speed_mul: clamp_f(self.speed_mul, SPEED_MUL_MIN, SPEED_MUL_MAX, 1.0),
            base_saturation: clamp_f(self.base_saturation, BASE_SAT_MIN, BASE_SAT_MAX, 2.0),
            manual_scrim: clamp_f(self.manual_scrim, MANUAL_SCRIM_MIN, MANUAL_SCRIM_MAX, 0.35),
            manual_blur: clamp_f(self.manual_blur, MANUAL_BLUR_MIN, MANUAL_BLUR_MAX, 60.0),
            ..self
        }
    }

    pub fn fingerprint(self) -> u64 {
        let mut h = std::collections::hash_map::DefaultHasher::new();
        self.audio_reactivity.hash(&mut h);
        self.volume_norm.hash(&mut h);
        self.sensitivity.to_bits().hash(&mut h);
        self.mesh_preset.hash(&mut h);
        self.retro_style.hash(&mut h);
        self.reduce_motion.hash(&mut h);
        self.portrait_scrim.hash(&mut h);
        self.wireframe.hash(&mut h);
        self.stage.hash(&mut h);
        self.speed_mul.to_bits().hash(&mut h);
        self.base_saturation.to_bits().hash(&mut h);
        self.auto_scrim.hash(&mut h);
        self.manual_scrim.to_bits().hash(&mut h);
        self.auto_blur.hash(&mut h);
        self.manual_blur.to_bits().hash(&mut h);
        h.finish()
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CoverScrimStats {
    pub avg_luma: f32,
    pub bright_ratio: f32,
    pub pale_bright_ratio: f32,
    pub dark_ratio: f32,
    pub avg_chroma: f32,
    pub luma_std_dev: f32,
    pub recommended_scrim: f32,
    pub is_near_black: bool,
}

impl Default for CoverScrimStats {
    fn default() -> Self {
        Self {
            avg_luma: 0.25,
            bright_ratio: 0.0,
            pale_bright_ratio: 0.0,
            dark_ratio: 0.0,
            avg_chroma: 0.25,
            luma_std_dev: 0.1,
            recommended_scrim: 0.35,
            is_near_black: false,
        }
    }
}

/// Exact LyricsBlossom 6-metric Rec.709 cover pixel analyzer (`0x2f7b00` / `0x2f7f00`).
pub fn analyze_cover_bgra(bgra: &[u8], w: u32, h: u32) -> CoverScrimStats {
    let expected = (w as usize).saturating_mul(h as usize).saturating_mul(4);
    if w == 0 || h == 0 || bgra.len() < expected {
        return CoverScrimStats::default();
    }

    let grid_w = w.min(COVER_SRC_DIM);
    let grid_h = h.min(COVER_SRC_DIM);
    let total = (grid_w as usize) * (grid_h as usize);
    let mut sum_y = 0.0f64;
    let mut sum_y2 = 0.0f64;
    let mut sum_c = 0.0f64;
    let mut bright = 0usize;
    let mut pale_bright = 0usize;
    let mut dark = 0usize;

    for gy in 0..grid_h {
        let sy = ((gy as u64) * (h as u64) / (grid_h as u64)) as usize;
        let row_off = sy * (w as usize);
        for gx in 0..grid_w {
            let sx = ((gx as u64) * (w as u64) / (grid_w as u64)) as usize;
            let idx = (row_off + sx) * 4;
            let b = (bgra[idx] as f32) / 255.0;
            let g = (bgra[idx + 1] as f32) / 255.0;
            let r = (bgra[idx + 2] as f32) / 255.0;
            let y = 0.2126 * r + 0.7152 * g + 0.0722 * b;
            let c = r.max(g).max(b) - r.min(g).min(b);

            sum_y += y as f64;
            sum_y2 += (y as f64) * (y as f64);
            sum_c += c as f64;
            if y > 0.6 {
                bright += 1;
            }
            if y > 0.5 && c < 0.12 {
                pale_bright += 1;
            }
            if y < 0.15 {
                dark += 1;
            }
        }
    }

    let inv_t = 1.0 / (total.max(1) as f64);
    let avg_luma = (sum_y * inv_t) as f32;
    let avg_chroma = (sum_c * inv_t) as f32;
    let bright_ratio = (bright as f64 * inv_t) as f32;
    let pale_bright_ratio = (pale_bright as f64 * inv_t) as f32;
    let dark_ratio = (dark as f64 * inv_t) as f32;
    let var = (sum_y2 * inv_t - (avg_luma as f64) * (avg_luma as f64)).max(0.0);
    let luma_std_dev = var.sqrt() as f32;

    let recommended_scrim = if avg_chroma > 0.55
        || (bright_ratio > 0.5 && avg_luma > 0.5 && pale_bright_ratio < 0.3 && avg_chroma > 0.15)
        || avg_luma > 0.55
        || bright_ratio > 0.6
        || (dark_ratio > 0.3 && bright_ratio > 0.2 && luma_std_dev > 0.3)
    {
        0.50
    } else {
        0.35
    };
    let is_near_black = avg_luma < 0.012 && bright_ratio == 0.0 && luma_std_dev < 0.015;

    CoverScrimStats {
        avg_luma,
        bright_ratio,
        pale_bright_ratio,
        dark_ratio,
        avg_chroma,
        luma_std_dev,
        recommended_scrim,
        is_near_black,
    }
}

// ============================================================================
// Exact 16 Decoded Mesh Control Grids & Uniform Cubic B-Spline Basis (0x1d83f0)
// ============================================================================

const MESH_GRIDS_9X9: [[f32; 162]; 6] = [
    [0.0,0.0,0.13,0.0,0.25,0.0,0.38,0.0,0.5,0.0,0.63,0.0,0.75,0.0,0.88,0.0,1.0,0.0,0.0,0.13,0.13,0.13,0.25,0.13,0.38,0.13,0.5,0.13,0.63,0.13,0.75,0.13,0.88,0.13,1.0,0.13,0.0,0.25,0.13,0.25,0.25,0.25,0.38,0.25,0.5,0.25,0.63,0.25,0.75,0.25,0.88,0.25,1.0,0.25,0.0,0.38,0.13,0.38,0.25,0.38,0.38,0.38,0.5,0.38,0.63,0.38,0.75,0.38,0.88,0.38,1.0,0.38,0.0,0.5,0.13,0.5,0.25,0.5,0.38,0.5,0.5,0.5,0.63,0.5,0.75,0.5,0.88,0.5,1.0,0.5,0.0,0.63,0.13,0.63,0.25,0.63,0.38,0.63,0.5,0.63,0.63,0.63,0.75,0.63,0.88,0.63,1.0,0.63,0.0,0.75,0.13,0.75,0.25,0.75,0.38,0.75,0.5,0.75,0.63,0.75,0.75,0.75,0.88,0.75,1.0,0.75,0.0,0.88,0.13,0.88,0.25,0.88,0.38,0.88,0.5,0.88,0.63,0.88,0.75,0.88,0.88,0.88,1.0,0.88,0.0,1.0,0.13,1.0,0.25,1.0,0.38,1.0,0.5,1.0,0.63,1.0,0.75,1.0,0.88,1.0,1.0,1.0],
    [-0.2292,-0.0529,-0.0402,-0.127,0.1116,-0.3122,0.0923,-0.336,1.1205,-0.164,1.0089,-0.0635,1.1205,-0.0529,1.1116,-0.0899,1.1979,-0.0741,-0.2202,0.2685,0.0238,0.1435,0.0997,0.0933,0.0774,0.1091,0.75,0.0933,0.7738,0.1091,0.7991,0.1435,1.2798,0.088,1.1801,0.1435,-0.1667,0.3611,0.0432,0.25,0.1116,0.25,0.0923,0.2791,0.5387,0.2791,0.5908,0.3161,0.625,0.3161,0.9896,0.2791,1.0893,0.2341,-0.1176,0.4544,0.0625,0.3909,0.1503,0.4418,0.1637,0.4306,0.4836,0.3909,0.6161,0.4544,0.6458,0.4544,0.7411,0.3909,1.064,0.338,-0.0625,0.5344,0.0997,0.5159,0.2664,0.5721,0.2589,0.5721,0.4836,0.5344,0.7113,0.5344,0.7411,0.5344,0.7991,0.5159,1.0461,0.5,-0.0402,0.6574,0.375,0.713,0.3929,0.6574,0.375,0.625,0.5,0.6038,0.7991,0.5721,0.808,0.625,0.875,0.625,1.0461,0.6435,-0.0298,0.7685,0.3586,0.9041,0.4063,0.8003,0.4568,0.75,0.625,0.6574,0.8616,0.67,0.8408,0.713,0.8943,0.7288,1.1265,0.8214,-0.0402,0.9041,0.2589,1.0152,0.4747,0.9676,0.4568,0.8882,0.7411,0.8538,0.8616,0.8538,0.8408,0.875,0.9211,0.9438,1.1116,0.9676,-0.0625,1.0979,0.0238,1.2196,0.3304,1.0688,0.375,1.0,0.7887,1.0556,0.8408,1.0556,0.875,1.0688,0.9435,1.0688,1.0893,1.2196],
    [-0.1726,-0.1984,0.0551,-0.2593,0.2158,-0.2593,0.3839,-0.1984,0.5119,-0.1984,0.6473,-0.1243,0.744,-0.2698,1.0179,-0.4259,1.2515,-0.2698,0.0,0.0562,0.125,0.1971,0.2381,0.2679,0.375,0.2917,0.5,0.2202,0.625,0.125,0.8467,-0.1111,1.0,-0.1528,1.1042,0.0146,-0.0193,0.0357,0.125,0.1766,0.25,0.25,0.375,0.3082,0.5,0.25,0.625,0.1766,0.7887,0.0146,0.9598,-0.0648,1.0551,-0.0172,0.0,0.3353,0.125,0.3896,0.2167,0.3444,0.375,0.3231,0.5119,0.3772,0.625,0.3353,0.7768,0.1025,0.9464,0.0562,1.0685,0.1647,-0.0521,0.5192,0.125,0.4471,0.2229,0.3824,0.375,0.3444,0.5119,0.3933,0.6577,0.4353,0.75,0.4677,0.8601,0.4353,1.1473,0.2345,-0.0402,0.6442,0.125,0.5192,0.2277,0.4,0.375,0.3664,0.5119,0.4074,0.6577,0.4677,0.75,0.5,0.8527,0.4471,1.128,0.2345,-0.0253,0.7718,0.1116,0.5675,0.2339,0.4353,0.3708,0.4219,0.5148,0.4353,0.6726,0.5,0.7649,0.578,0.8601,0.5357,1.1622,0.3082,-0.0253,0.9041,0.0982,0.7718,0.2381,0.6872,0.375,0.6442,0.5119,0.6442,0.6577,0.6872,0.8229,0.7348,0.875,0.875,1.2411,1.1343,-0.0521,1.1005,0.0982,1.0556,0.2277,1.0556,0.3557,1.0556,0.5,1.1587,0.625,1.1799,0.7649,1.3677,0.8958,1.4841,1.0685,1.3519],
    [-0.064,-0.1323,0.0893,-0.1614,0.25,-0.0608,0.5729,-0.1614,0.6771,-0.1614,0.7292,-0.1614,0.7634,-0.1217,0.875,-0.0608,1.0164,-0.0423,-0.0714,0.1091,0.2054,0.0985,0.2292,0.1091,0.375,0.125,0.5357,0.2077,0.6131,0.25,0.6458,0.125,0.75,-0.0284,1.0164,0.1091,-0.0565,0.25,0.1696,0.2077,0.1771,0.2262,0.2143,0.2262,0.375,0.1759,0.625,0.2937,0.6369,0.3161,0.6652,0.2262,1.0104,0.2262,-0.0565,0.375,0.0997,0.375,0.125,0.375,0.1771,0.3882,0.3616,0.2077,0.6131,0.3406,0.6548,0.3406,0.7068,0.375,1.0313,0.3538,-0.1429,0.6058,0.1414,0.5,0.1563,0.5,0.1949,0.5,0.5193,0.2937,0.6964,0.4517,0.7158,0.4517,0.7902,0.4841,1.0461,0.4841,-0.0714,0.6753,0.2054,0.625,0.2054,0.625,0.2292,0.625,0.6131,0.375,0.7158,0.5298,0.7634,0.5456,0.8557,0.625,1.0789,0.625,-0.0565,0.8108,0.2143,0.75,0.2292,0.75,0.25,0.7315,0.6652,0.6865,0.7634,0.6462,0.8095,0.7077,0.8914,0.75,1.0923,0.75,-0.0565,0.9306,0.2054,0.9067,0.2054,0.9306,0.2292,0.9411,0.625,0.875,0.7634,0.7718,0.8557,0.8108,0.939,0.8538,1.0789,0.9306,0.0,1.0,-0.0714,1.2169,0.125,1.4021,0.25,1.0794,0.625,1.0794,0.7902,1.0794,0.875,1.0794,0.9509,1.0582,1.0104,1.0794],
    [-0.2292,-0.3968,0.0699,-0.3439,0.2217,-0.1799,0.3512,-0.1376,0.6533,-0.2407,0.6845,-0.164,0.7753,-0.3148,0.9494,-0.3677,1.381,-0.5476,-0.1711,0.0827,-0.0387,-0.1263,0.25,0.125,0.2887,0.125,0.5,0.125,0.5565,0.125,0.7827,-0.0787,0.9182,-0.1799,1.2039,-0.0628,-0.1057,0.2209,0.0268,0.1918,0.25,0.25,0.2679,0.2844,0.2887,0.2685,0.3958,0.2844,0.6771,0.125,0.9702,0.0542,1.2113,0.1091,-0.1176,0.2983,0.1101,0.33,0.25,0.42,0.317,0.42,0.3571,0.42,0.3958,0.42,0.6369,0.2983,0.9107,0.2844,1.2113,0.33,-0.1533,0.375,0.1533,0.375,0.2292,0.42,0.375,0.5,0.4301,0.5377,0.4583,0.5377,0.6845,0.4735,0.811,0.4735,1.1369,0.463,-0.0938,0.5728,0.1533,0.4054,0.3363,0.5,0.4167,0.5377,0.5,0.625,0.5476,0.6991,0.7887,0.6118,0.8378,0.588,1.1563,0.5608,-0.0789,0.75,0.25,0.5608,0.3958,0.5608,0.4732,0.625,0.5402,0.75,0.5967,0.7976,0.8839,0.7361,0.8839,0.7811,1.1563,0.6389,-0.1057,0.9226,0.125,0.875,0.2976,0.875,0.4464,0.8882,0.5908,0.9041,0.625,0.875,0.9702,0.9041,1.0268,1.0,1.1726,1.0443,-0.0387,1.1138,0.0878,1.1349,0.2292,1.1138,0.4301,1.1852,0.625,1.2804,0.625,1.3254,1.0372,1.2328,0.9568,1.2328,1.0938,1.2328],
    [-0.0952,-0.1561,0.0997,-0.1561,0.2396,-0.0847,0.3586,-0.0608,0.4926,-0.0608,0.6086,-0.1561,0.7426,-0.1772,0.8616,-0.1561,1.064,-0.2275,-0.0521,0.0933,-0.0521,0.3062,0.2708,0.375,0.375,0.3485,0.4926,0.3062,0.625,0.2335,0.75,0.125,0.875,-0.0337,1.064,-0.1772,-0.125,0.3611,0.0789,0.5,0.2827,0.4147,0.3824,0.375,0.4926,0.33,0.625,0.25,0.75,0.1812,0.8988,0.0146,1.0804,-0.123,-0.0952,0.5119,0.1518,0.5344,0.2827,0.4683,0.3824,0.4147,0.4926,0.375,0.625,0.2851,0.7589,0.2163,0.8988,0.2335,1.119,0.4147,-0.0521,0.625,0.2827,0.5344,0.2961,0.5985,0.3646,0.5119,0.4926,0.3995,0.6324,0.3062,0.7589,0.2619,0.9286,0.3062,1.1071,0.4683,-0.1399,0.6938,0.2902,0.5721,0.2604,0.6759,0.3586,0.5344,0.5,0.4286,0.6414,0.33,0.8006,0.3062,0.9673,0.375,1.119,0.5985,-0.0521,0.7897,0.192,0.8294,0.25,0.75,0.2708,0.6759,0.5,0.5119,0.7738,0.5589,0.8988,0.7315,0.9286,0.713,1.119,0.75,-0.0685,0.9438,0.1518,0.9438,0.1979,0.875,0.25,0.957,0.5,0.7718,0.7738,0.7315,0.936,0.9755,1.0,1.0205,1.1726,0.957,-0.0283,1.0873,0.0997,1.1561,0.125,1.1799,0.2604,1.1243,0.4926,1.0688,0.8006,1.0873,0.9167,1.1376,1.0313,1.2698,1.1548,1.3228],
];

const MESH_GRIDS_6X6: [[f32; 72]; 10] = [
    [0.0,0.0,0.2,0.0,0.4,0.0,0.6,0.0,0.8,0.0,1.0,0.0,0.0,0.2,-0.0933,0.4,0.4,0.2,0.6,0.2,0.3653,0.1335,1.0,0.2,0.0,0.4,0.4232,0.359,0.3429,0.5349,0.6,0.4,0.832,0.4148,1.0,0.4,0.0,0.6,0.2,0.6,0.2293,0.7775,0.7829,0.5595,0.6514,0.7302,1.0,0.6,0.0,0.8,0.2,0.8,0.28,0.9195,0.4773,0.8,0.8,0.8,1.0,0.8,0.0,1.0,0.6514,1.1073,0.4,1.0,1.0,1.0317,1.0,1.1302,1.0,1.0],
    [0.0,0.0,0.2,0.0,0.4,0.0,0.6,0.0,0.8,0.0,1.0,0.0,0.0,0.2,-0.0933,0.4,0.4,0.2,0.6,0.2,0.8587,0.2234,1.0,0.2,0.0,0.4,0.4526,0.6053,0.3429,0.5349,0.6,0.4,0.832,0.4148,1.0,0.4,0.0,0.6,0.2,0.6,0.2293,0.7775,0.7829,0.5595,0.6514,0.7302,1.0,0.6,0.0,0.8,0.2,0.8,0.28,0.9195,0.4773,0.8,0.8,0.8,1.0,0.8,0.0,1.0,0.6514,1.1073,0.4,1.0,1.0,1.0317,1.0,1.1302,1.0,1.0],
    [0.0,0.0,0.2,0.0,0.4,0.0,0.6,0.0,0.8,0.0,1.0,0.0,0.0,0.2,0.3265,0.3839,0.4,0.2,0.462,0.3424,0.683,0.2797,1.0,0.2,0.0,0.4,0.2,0.4,0.4,0.4,0.6,0.4903,0.6574,0.4903,1.1357,0.4,-0.1173,0.4597,0.3771,0.4384,0.6415,0.5947,0.8254,0.6935,0.9334,0.5862,1.0,0.6,-0.0437,0.6533,0.2,0.6618,0.683,0.7362,0.8139,0.833,0.9104,0.8085,1.0,0.8,0.0,1.0,0.2,1.0,0.4,1.0,0.6,1.0,0.8,1.0,1.0,1.0],
    [0.0,0.0,0.2,0.0,0.4,0.0,0.6,0.0,0.8,0.0,1.0,0.0,0.0,0.2,0.2437,0.4392,0.4,0.2,0.462,0.3424,0.683,0.2797,1.0,0.2,0.0,0.4,0.1494,0.4787,0.4,0.5063,0.6966,0.516,0.8139,0.4478,1.1357,0.4,-0.1173,0.4597,0.2437,0.6085,0.6414,0.5756,0.8254,0.6935,0.9334,0.5862,1.0,0.6,-0.0437,0.6533,0.2,0.6618,0.683,0.7362,0.8139,0.833,0.9104,0.8085,1.0,0.8,0.0,1.0,0.2,1.0,0.4,1.0,0.6,1.0,0.8,1.0,1.0,1.0],
    [0.0,0.0,0.2,0.0,0.4,0.0,0.7465,-0.0935,0.9702,-0.0872,1.5935,-0.0308,-0.1675,0.2878,0.7185,0.3087,0.5952,0.0728,0.7823,0.0815,0.9318,0.301,1.1369,0.3756,0.0,0.4,0.3295,0.4607,0.7823,0.3087,0.7465,0.365,0.9514,0.4305,1.1514,0.4424,0.0,0.6,0.2,0.6,0.3295,0.4424,0.5703,0.5,0.7887,0.4847,1.0,0.6,0.0,0.8,0.2414,0.7926,0.0418,0.7303,0.5952,0.4688,0.9433,0.6929,1.0,0.8,0.0,1.0,0.2,1.0,0.4,1.0,0.6,1.0,0.8,1.0,1.0,1.0],
    [0.0,0.0,0.2,0.0,0.4,0.0,0.7465,-0.0935,0.9702,-0.0872,1.5935,-0.0308,-0.1675,0.2878,0.5414,0.2825,0.5952,0.0728,0.7823,0.0815,0.9318,0.301,1.1369,0.3756,0.0,0.4,0.2881,0.4479,0.7823,0.3087,0.8363,0.3661,0.9514,0.4305,1.1514,0.4424,0.0,0.6,0.177,0.6,0.4,0.4775,0.5703,0.5,0.7887,0.4847,1.0,0.6,0.0,0.8,0.2414,0.7926,0.1499,0.7324,0.5952,0.5623,0.9433,0.6929,1.0,0.8,0.0,1.0,0.2,1.0,0.4,1.0,0.6,1.0,0.8,1.0,1.0,1.0],
    [0.0,0.0,0.2,0.0,0.4,0.0,0.7465,-0.0935,0.9702,-0.0872,1.5935,-0.0308,-0.1675,0.2878,0.7185,0.3087,0.5952,0.0728,0.7823,0.0815,0.9318,0.301,1.1369,0.3756,0.0,0.4,0.3295,0.4607,0.7823,0.3087,0.7465,0.365,0.9514,0.4305,1.1514,0.4424,0.0,0.6,0.2,0.6,0.3295,0.4424,0.5703,0.5,0.7887,0.4847,1.0,0.6,0.0,0.8,0.2414,0.7926,0.0418,0.7303,0.5952,0.4688,0.9433,0.6929,1.0,0.8,0.0,1.0,0.2,1.0,0.4,1.0,0.6,1.0,0.8,1.0,1.0,1.0],
    [0.0,0.0,0.2,0.0,0.4,0.0,0.7465,-0.0935,0.9702,-0.0872,1.5935,-0.0308,-0.1675,0.2878,0.5414,0.2825,0.5952,0.0728,0.7823,0.0815,0.9318,0.301,1.1369,0.3756,0.0,0.4,0.2881,0.4479,0.7823,0.3087,0.8363,0.3661,0.9514,0.4305,1.1514,0.4424,0.0,0.6,0.177,0.6,0.4,0.4775,0.5703,0.5,0.7887,0.4847,1.0,0.6,0.0,0.8,0.2414,0.7926,0.1499,0.7324,0.5952,0.5623,0.9433,0.6929,1.0,0.8,0.0,1.0,0.2,1.0,0.4,1.0,0.6,1.0,0.8,1.0,1.0,1.0],
    [-0.2351,-0.0967,0.2135,-0.1414,0.9221,-0.0908,0.9221,-0.0685,1.3027,0.0253,1.2351,0.1786,-0.3768,0.1851,0.2,0.2,0.6615,0.3146,0.9543,0.0,0.6969,0.1911,1.0,0.2,0.0,0.4,0.2,0.4,0.0776,0.2318,0.6,0.4,0.6615,0.3851,1.0,0.4,0.0,0.6,0.1291,0.6,0.4,0.6,0.4,0.4304,0.4264,0.5792,1.2029,0.8188,-0.1192,1.0,0.6,0.8,0.4264,0.8104,0.6,0.8,0.8,0.8,1.0,0.8,0.0,1.0,0.0776,1.0283,0.4,1.0,0.6,1.0,0.8,1.0,1.1868,1.0283],
    [-0.2351,-0.0967,0.2135,-0.1414,0.9221,-0.0908,0.9221,-0.0685,1.3027,0.0253,1.2351,0.1786,-0.3768,0.1851,0.1839,0.2,0.7034,0.2952,0.9543,0.0,0.7775,0.3339,1.0,0.2,0.0,0.4,0.0357,0.5369,0.0776,0.2318,0.6,0.4,0.6615,0.3851,1.0,0.4,0.0,0.6,0.2,0.6878,0.4,0.6,0.5,0.5896,0.6454,0.6878,1.2029,0.8188,-0.1192,1.0,0.6193,0.9027,0.4264,0.8104,0.6,0.8,0.8,0.8,1.0,0.8,0.0,1.0,0.0776,1.0283,0.4,1.0,0.6,1.0,0.8,1.0,1.1868,1.0283],
];

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct BlossomMeshVertex {
    pub static_pos: [f32; 2],
    pub warp_a: [f32; 2],
    pub warp_b: [f32; 2],
    pub uv: [f32; 2],
}

/// Evaluates the exact tensor-product Uniform Cubic B-Spline patch (`0x1d83f0`) with
/// endpoint-clamped domain `sx = u * (dim + 1) - 2.0`.
pub fn eval_grid_bspline(grid: &[f32], dim: usize, u: f32, v: f32) -> [f32; 2] {
    let sx = u.clamp(0.0, 1.0) * ((dim + 1) as f32) - 2.0;
    let sy = v.clamp(0.0, 1.0) * ((dim + 1) as f32) - 2.0;
    let ix = sx.floor() as isize;
    let iy = sy.floor() as isize;
    let tx = sx - ix as f32;
    let ty = sy - iy as f32;

    let tx2 = tx * tx;
    let tx3 = tx2 * tx;
    let omt = 1.0 - tx;
    let bx = [
        (omt * omt * omt) / 6.0,
        (3.0 * tx3 - 6.0 * tx2 + 4.0) / 6.0,
        (-3.0 * tx3 + 3.0 * tx2 + 3.0 * tx + 1.0) / 6.0,
        tx3 / 6.0,
    ];

    let ty2 = ty * ty;
    let ty3 = ty2 * ty;
    let omy = 1.0 - ty;
    let by = [
        (omy * omy * omy) / 6.0,
        (3.0 * ty3 - 6.0 * ty2 + 4.0) / 6.0,
        (-3.0 * ty3 + 3.0 * ty2 + 3.0 * ty + 1.0) / 6.0,
        ty3 / 6.0,
    ];

    let max_i = (dim as isize) - 1;
    let mut rx = 0.0f32;
    let mut ry = 0.0f32;
    for (j, &wy) in by.iter().enumerate() {
        let cy = (iy + j as isize).clamp(0, max_i) as usize;
        for (i, &wx) in bx.iter().enumerate() {
            let cx = (ix + i as isize).clamp(0, max_i) as usize;
            let w = wx * wy;
            let idx = (cy * dim + cx) * 2;
            rx += grid[idx] * w;
            ry += grid[idx + 1] * w;
        }
    }
    [rx, ry]
}

fn cubic_bezier_ease(x: f32, x1: f32, y1: f32, x2: f32, y2: f32) -> f32 {
    if x <= 0.0 {
        return 0.0;
    }
    if x >= 1.0 {
        return 1.0;
    }
    let cx = 3.0 * x1;
    let bx = 3.0 * (x2 - x1) - cx;
    let ax = 1.0 - cx - bx;
    let cy = 3.0 * y1;
    let by = 3.0 * (y2 - y1) - cy;
    let ay = 1.0 - cy - by;
    let mut t = x;
    for _ in 0..6 {
        let xt = ((ax * t + bx) * t + cx) * t - x;
        let dx = (3.0 * ax * t + 2.0 * bx) * t + cx;
        if xt.abs() < 1e-6 || dx.abs() < 1e-6 {
            break;
        }
        t = (t - xt / dx).clamp(0.0, 1.0);
    }
    ((ay * t + by) * t + cy) * t
}

fn build_mesh_geometry(dim: usize, preset_idx: usize) -> Vec<BlossomMeshVertex> {
    let p = preset_idx % MESH_PRESET_COUNT;
    let (grid_a, grid_b): (&[f32], &[f32]) = if dim == 9 {
        (&MESH_GRIDS_9X9[0], &MESH_GRIDS_9X9[p + 1])
    } else {
        (&MESH_GRIDS_6X6[p * 2], &MESH_GRIDS_6X6[p * 2 + 1])
    };
    let sub_n = (dim - 1) * 8; // subdivisionLevel = 3 (64 or 40 segments)
    let side = sub_n + 1;
    let inv = 1.0 / (sub_n as f32);
    let mut verts = Vec::with_capacity(side * side);
    for y in 0..side {
        let v = (y as f32) * inv;
        for x in 0..side {
            let u = (x as f32) * inv;
            verts.push(BlossomMeshVertex {
                static_pos: [u, v],
                warp_a: eval_grid_bspline(grid_a, dim, u, v),
                warp_b: eval_grid_bspline(grid_b, dim, u, v),
                uv: [u, v],
            });
        }
    }
    verts
}

fn build_mesh_indices(dim: usize) -> (Vec<u16>, Vec<u16>) {
    let sub_n = (dim - 1) * 8;
    let side = (sub_n + 1) as u16;
    let mut tris = Vec::with_capacity(sub_n * sub_n * 6);
    for y in 0..sub_n as u16 {
        for x in 0..sub_n as u16 {
            let i0 = y * side + x;
            let i1 = i0 + 1;
            let i2 = i0 + side;
            let i3 = i2 + 1;
            tris.push(i0);
            tris.push(i2);
            tris.push(i1);
            tris.push(i1);
            tris.push(i2);
            tris.push(i3);
        }
    }
    let mut lines = Vec::new();
    let step = 4u16; // 2 lines per control cell
    let mut y = 0u16;
    while y < side {
        for x in 0..sub_n as u16 {
            let i0 = y * side + x;
            lines.push(i0);
            lines.push(i0 + 1);
        }
        y += step;
    }
    let mut x = 0u16;
    while x < side {
        for y2 in 0..sub_n as u16 {
            let i0 = y2 * side + x;
            lines.push(i0);
            lines.push(i0 + side);
        }
        x += step;
    }
    (tris, lines)
}

#[derive(Clone, Copy, Debug)]
pub struct GaussianBilinearKernel {
    pub center_weight: f32,
    pub pairs: [(f32, f32); GAUSS_PAIRS],
}

/// Computes 1 center + 8 bilinear-packed symmetric Gaussian pairs covering `[-16..+16]` texels.
pub fn compute_gaussian_kernel(sigma: f32) -> GaussianBilinearKernel {
    let s = sigma.max(0.25);
    let inv2s2 = 1.0 / (2.0 * s * s);
    let mut raw = [0.0f32; 17];
    raw[0] = 1.0;
    let mut total = 1.0f32;
    for (k, w) in raw.iter_mut().enumerate().skip(1) {
        let v = (-((k * k) as f32) * inv2s2).exp();
        *w = v;
        total += 2.0 * v;
    }
    let inv_sum = if total > 1e-8 { 1.0 / total } else { 1.0 };
    let mut pairs = [(0.0f32, 0.0f32); GAUSS_PAIRS];
    for (p, slot) in pairs.iter_mut().enumerate() {
        let k1 = (p * 2 + 1) as f32;
        let k2 = (p * 2 + 2) as f32;
        let w1 = raw[p * 2 + 1] * inv_sum;
        let w2 = raw[p * 2 + 2] * inv_sum;
        let wp = w1 + w2;
        let off = if wp > 1e-8 {
            (k1 * w1 + k2 * w2) / wp
        } else {
            k1
        };
        *slot = (off, wp);
    }
    GaussianBilinearKernel {
        center_weight: raw[0] * inv_sum,
        pairs,
    }
}

#[inline]
pub fn compute_mesh_source_dims(view_w_dip: f32, view_h_dip: f32) -> (u32, u32) {
    let w = view_w_dip.max(64.0);
    let h = view_h_dip.max(64.0);
    let is_land = w >= h;
    let (ref_w, ref_h) = if is_land {
        (1366.0f32, 1024.0f32)
    } else {
        (645.0f32, 1398.0f32)
    };
    let s = ((w / ref_w).min(h / ref_h).max(1.0) / 0.05).round() * 0.05;
    let tex_w = ((w * 0.5) / s).round().max(24.0) as u32;
    let tex_h = ((h * 0.5) / s).round().max(24.0) as u32;
    (tex_w, tex_h)
}

// ============================================================================
// Constant Buffers (16-byte aligned)
// ============================================================================

#[repr(C)]
#[derive(Clone, Copy)]
struct Stage1CB {
    /// `(lerp_1, time, low_freq, mid_freq)`
    p0: [f32; 4],
    /// `(high_freq, has_lyric, res_x, res_y)`
    p1: [f32; 4],
    /// `(black_scrim, white_scrim, base_saturation, 0.0)`
    p2: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct DownsampleCB {
    src_texel: [f32; 4], // `(1/src_w, 1/src_h, 0, 0)`
}

#[repr(C)]
#[derive(Clone, Copy)]
struct GaussCB {
    /// `(dir_x, dir_y, center_weight, 0.0)`
    dir_center: [f32; 4],
    /// 4 float4s = 8 bilinear pairs `(off0, w0, off1, w1)`
    taps: [[f32; 4]; GAUSS_PAIRS / 2],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct UpsampleCB {
    src_size: [f32; 4], // `(src_w, src_h, 0, 0)`
}

#[repr(C)]
#[derive(Clone, Copy)]
struct MeshCB {
    /// `(morph, lyric, viewport_w_dip, viewport_h_dip)`
    p0: [f32; 4],
    /// `(stage_mode, viewport_w_px, viewport_h_px, use_vibrant_scrim)`
    p1: [f32; 4],
}

// ============================================================================
// HLSL Shaders (SM4.0 + SM5.0 compatible)
// ============================================================================

const HLSL_FULLSCREEN_VS: &str = r#"
struct VSOut {
    float4 pos : SV_POSITION;
    float2 uv  : TEXCOORD0;
};

VSOut main(uint vid : SV_VertexID) {
    float2 p = float2((vid == 2) ? 3.0 : -1.0, (vid == 1) ? -3.0 : 1.0);
    VSOut o;
    o.pos = float4(p, 0.0, 1.0);
    // Top-down UVs (0,0 = top-left, 1,1 = bottom-right) matching SkSL origin natively.
    o.uv = float2(p.x * 0.5 + 0.5, 0.5 - p.y * 0.5);
    return o;
}
"#;

// Exact port of LyricsBlossom.exe decrypted SkSL pid=0x37.
const HLSL_STAGE1_PS: &str = r#"
Texture2D u_tex0 : register(t0);
Texture2D u_tex1 : register(t1);
SamplerState u_mirror : register(s0);

cbuffer Stage1CB : register(b0) {
    float4 u_p0; // lerp_1, time, low_freq, mid_freq
    float4 u_p1; // high_freq, has_lyric, res_x, res_y
    float4 u_p2; // black_scrim, white_scrim, base_saturation, 0
};

static const float PI = 3.14159265359;
static const float TWO_PI = 6.28318530718;
static const float SPEC_MIX_FACTOR = 0.1;
static const float SPEC_SCALE_COEFF = 0.33;
static const float SPEC_CONTRAST_COEFF = 0.076;
static const float SPEC_SAT_COEFF = 0.166;
static const float INSTANCE_SCRIM_STEP = 0.0076;
static const float TIME_SCALE_0 = 120.0;
static const float TIME_SCALE_1 = 70.0;
static const float TIME_SCALE_2 = 90.0;
static const float3 LUMA_709 = float3(0.2126, 0.7152, 0.0722);

float4 calculateLayer(
    float2 uvCenter,
    float2 center,
    float size,
    float rotation,
    int instanceId,
    float specContrast,
    float saturation
) {
    float2 p = uvCenter - center;
    float c = cos(rotation);
    float s = sin(rotation);
    // Matches GLSL column-major mat2(c, -s, s, c) * p
    float2 rotated = float2(c * p.x + s * p.y, -s * p.x + c * p.y);

    float halfSize = size * 0.5;
    if (abs(rotated.x) > halfSize || abs(rotated.y) > halfSize) {
        return float4(0.0, 0.0, 0.0, 0.0);
    }

    float2 sampleUV = rotated / size - 0.5;
    float3 c0 = u_tex0.Sample(u_mirror, sampleUV).rgb;
    float3 c1 = u_tex1.Sample(u_mirror, sampleUV).rgb;
    float3 color = min(lerp(c0, c1, u_p0.x), float3(1.0, 1.0, 1.0));

    float layerScrim = saturate(u_p2.x + float(instanceId) * INSTANCE_SCRIM_STEP);
    color = lerp(color, float3(0.0, 0.0, 0.0), layerScrim);
    color = (color - 0.5) * specContrast + 0.5;
    float luma = dot(color, LUMA_709);
    color = lerp(luma.xxx, color, saturation);
    return float4(saturate(color), 1.0);
}

float4 main(float4 pos : SV_POSITION, float2 uv : TEXCOORD0) : SV_TARGET {
    float u_time = u_p0.y;
    float u_lowFreq = u_p0.z;
    float u_midFreq = u_p0.w;
    float u_highFreq = u_p1.x;
    float u_hasLyric = u_p1.y;
    float2 res = u_p1.zw;
    float u_whiteScrimAlpha = u_p2.y;
    float u_saturation = u_p2.z;

    float zoomScale = (1.0 - u_hasLyric) * 0.25 + 1.0;
    float specMix = lerp(u_lowFreq, u_midFreq, SPEC_MIX_FACTOR);
    float spectrumScale = specMix * specMix * SPEC_SCALE_COEFF + 1.0;
    float specContrast = u_lowFreq * SPEC_CONTRAST_COEFF + 1.0;
    float saturation = u_saturation + u_highFreq * SPEC_SAT_COEFF + (1.0 - u_hasLyric) * 0.5;

    float2 uvCenter = ((uv - 0.5) / (spectrumScale * zoomScale) + 0.5) * 2.0 - 1.0;
    if (res.x >= res.y) {
        uvCenter.y *= res.y / max(res.x, 1.0);
    } else {
        uvCenter.x *= res.x / max(res.y, 1.0);
    }

    float angle0 = u_time * TWO_PI / TIME_SCALE_0;
    float angle1 = u_time * TWO_PI / TIME_SCALE_1;
    float angle2 = u_time * TWO_PI / TIME_SCALE_2 + PI;

    float2 center0 = float2(0.0, 0.0);
    float2 center1 = float2(0.1 + cos(-angle1 * 0.5), sin(-angle1 * 0.5));
    float2 center2 = float2(-0.25, 0.15);

    float4 l0 = calculateLayer(uvCenter, center0, 2.8, angle0, 0, specContrast, saturation);
    float4 l1 = calculateLayer(uvCenter, center1, 1.4, angle1, 1, specContrast, saturation);
    float4 l2 = calculateLayer(uvCenter, center2, 1.4, angle2, 2, specContrast, saturation);

    float3 result = l0.rgb;
    if (l2.a > 0.0) result = lerp(result, l2.rgb, l2.a);
    if (l1.a > 0.0) result = lerp(result, l1.rgb, l1.a);

    result = lerp(result, float3(1.0, 1.0, 1.0), u_whiteScrimAlpha);
    return float4(saturate(result), 1.0);
}
"#;

const HLSL_DOWNSAMPLE_PS: &str = r#"
Texture2D u_src : register(t0);
SamplerState u_clamp : register(s0);

cbuffer DownsampleCB : register(b0) {
    float4 u_src_texel;
};

float4 main(float4 pos : SV_POSITION, float2 uv : TEXCOORD0) : SV_TARGET {
    float2 d = u_src_texel.xy * 0.5;
    float3 c = u_src.Sample(u_clamp, uv + float2(-d.x, -d.y)).rgb
             + u_src.Sample(u_clamp, uv + float2( d.x, -d.y)).rgb
             + u_src.Sample(u_clamp, uv + float2(-d.x,  d.y)).rgb
             + u_src.Sample(u_clamp, uv + float2( d.x,  d.y)).rgb;
    return float4(c * 0.25, 1.0);
}
"#;

const HLSL_GAUSS_PS: &str = r#"
Texture2D u_src : register(t0);
SamplerState u_clamp : register(s0);

cbuffer GaussCB : register(b0) {
    float4 u_dir_center; // dir_x, dir_y, center_weight, 0
    float4 u_taps[4];    // 8 bilinear pairs (off0, w0, off1, w1)
};

float4 main(float4 pos : SV_POSITION, float2 uv : TEXCOORD0) : SV_TARGET {
    float2 dir = u_dir_center.xy;
    float3 acc = u_src.Sample(u_clamp, uv).rgb * u_dir_center.z;

    [unroll]
    for (int i = 0; i < 4; ++i) {
        float4 t = u_taps[i];
        float2 o0 = dir * t.x;
        float2 o1 = dir * t.z;
        acc += (u_src.Sample(u_clamp, uv + o0).rgb + u_src.Sample(u_clamp, uv - o0).rgb) * t.y;
        acc += (u_src.Sample(u_clamp, uv + o1).rgb + u_src.Sample(u_clamp, uv - o1).rgb) * t.w;
    }
    return float4(acc, 1.0);
}
"#;

const HLSL_BSPLINE_UP_PS: &str = r#"
Texture2D u_src : register(t0);
SamplerState u_clamp : register(s0);

cbuffer UpsampleCB : register(b0) {
    float4 u_src_size;
};

float4 main(float4 pos : SV_POSITION, float2 uv : TEXCOORD0) : SV_TARGET {
    float2 sz = u_src_size.xy;
    float2 coord = uv * sz - 0.5;
    float2 f = frac(coord);
    coord -= f;

    float2 f2 = f * f;
    float2 f3 = f2 * f;

    float2 w0 = (-f3 + 3.0 * f2 - 3.0 * f + 1.0) / 6.0;
    float2 w1 = (3.0 * f3 - 6.0 * f2 + 4.0) / 6.0;
    float2 w2 = (-3.0 * f3 + 3.0 * f2 + 3.0 * f + 1.0) / 6.0;
    float2 w3 = f3 / 6.0;

    float2 g0 = w0 + w1;
    float2 g1 = w2 + w3;
    float2 h0 = (w1 / g0) - 0.5 + coord;
    float2 h1 = (w3 / g1) + 1.5 + coord;

    float2 inv = 1.0 / max(sz, float2(1.0, 1.0));
    float3 c00 = u_src.Sample(u_clamp, float2(h0.x, h0.y) * inv).rgb;
    float3 c10 = u_src.Sample(u_clamp, float2(h1.x, h0.y) * inv).rgb;
    float3 c01 = u_src.Sample(u_clamp, float2(h0.x, h1.y) * inv).rgb;
    float3 c11 = u_src.Sample(u_clamp, float2(h1.x, h1.y) * inv).rgb;

    float3 top = lerp(c10, c00, g0.x);
    float3 bot = lerp(c11, c01, g0.x);
    return float4(lerp(bot, top, g0.y), 1.0);
}
"#;

const HLSL_MESH_VS: &str = r#"
cbuffer MeshCB : register(b0) {
    float4 u_p0; // morph, lyric, viewport_w_dip, viewport_h_dip
    float4 u_p1; // stage_mode, viewport_w_px, viewport_h_px, use_vibrant_scrim
};

struct VSIn {
    float2 static_pos : POSITION;
    float2 warp_a     : TEXCOORD0;
    float2 warp_b     : TEXCOORD1;
    float2 uv         : TEXCOORD2;
};

struct VSOut {
    float4 pos : SV_POSITION;
    float2 uv  : TEXCOORD0;
};

VSOut main(VSIn v) {
    float2 warped = lerp(v.warp_a, v.warp_b, u_p0.x);
    float2 posNorm = lerp(v.static_pos, warped, u_p0.y);

    float vw = max(u_p0.z, 1.0);
    float vh = max(u_p0.w, 1.0);
    float margin = 0.03 * max(vw, vh);
    float px = -margin + posNorm.x * (vw + 2.0 * margin);
    float py = -margin + posNorm.y * (vh + 2.0 * margin);

    float2 ndc = float2((px / vw) * 2.0 - 1.0, 1.0 - (py / vh) * 2.0);
    VSOut o;
    o.pos = float4(ndc, 0.0, 1.0);
    o.uv = v.uv;
    return o;
}
"#;

const HLSL_MESH_PS: &str = r#"
Texture2D u_blur : register(t0);
Texture2D u_raw  : register(t1);
SamplerState u_clamp : register(s0);

cbuffer MeshCB : register(b0) {
    float4 u_p0; // morph, lyric, viewport_w_dip, viewport_h_dip
    float4 u_p1; // stage_mode, viewport_w_px, viewport_h_px, use_vibrant_scrim
};

float ign(float2 p) {
    return frac(52.9829189 * frac(dot(p, float2(0.06711056, 0.00583715))));
}

// Exact LyricsBlossom.exe 0x3e + 0x3f Portrait.ComposeArtwork color matrix & vertical curve.
float3 applyVibrantScrim(float3 col, float y) {
    float w;
    if (y < 0.20) {
        float t = y / 0.20;
        w = (1.0 - t * t * (3.0 - 2.0 * t)) * 0.54;
    } else {
        float t = saturate((y - 0.20) / 0.80);
        w = t * t * (3.0 - 2.0 * t);
    }
    float3 vib = float3(
        0.63071 * col.r - 0.08929 * col.g - 0.08929 * col.b + 0.0651,
       -0.30038 * col.r + 0.41962 * col.g - 0.30038 * col.b + 0.0651,
       -0.03032 * col.r - 0.03032 * col.g + 0.68968 * col.b + 0.0651
    );
    return lerp(col, saturate(vib), w);
}

float4 main(float4 pos : SV_POSITION, float2 uv : TEXCOORD0) : SV_TARGET {
    float mode = u_p1.x;
    float vw_px = max(u_p1.y, 1.0);
    float vh_px = max(u_p1.z, 1.0);
    float2 screenUv = float2(pos.x / vw_px, pos.y / vh_px);

    float3 col;
    if (mode > 2.5) {
        // Split: left = unwarped raw 3-layer, right = BroadBlur + Mesh Warp
        float halfDist = abs(pos.x - vw_px * 0.5);
        if (halfDist < 0.75) {
            col = float3(0.92, 0.94, 0.98);
        } else if (screenUv.x < 0.5) {
            col = u_raw.Sample(u_clamp, screenUv).rgb;
        } else {
            col = u_blur.Sample(u_clamp, uv).rgb;
        }
    } else {
        col = u_blur.Sample(u_clamp, uv).rgb;
    }

    if (u_p1.w > 0.5) {
        col = applyVibrantScrim(col, uv.y);
    }

    // 1:1 physical-pixel TPDF Interleaved Gradient Noise dither (zero 8-bit banding).
    float d0 = ign(pos.xy);
    float d1 = ign(pos.xy + float2(17.0, 31.0));
    float tpdf = (d0 + d1 - 1.0) / 255.0;
    return float4(saturate(col + tpdf), 1.0);
}
"#;

const HLSL_DISPLAY_PS: &str = r#"
Texture2D u_tex : register(t0);
SamplerState u_clamp : register(s0);

float4 main(float4 pos : SV_POSITION, float2 uv : TEXCOORD0) : SV_TARGET {
    return float4(u_tex.Sample(u_clamp, uv).rgb, 1.0);
}
"#;

const HLSL_WIRE_PS: &str = r#"
float4 main(float4 pos : SV_POSITION, float2 uv : TEXCOORD0) : SV_TARGET {
    return float4(1.0, 1.0, 1.0, 0.24);
}
"#;

// ============================================================================
// GPU Resource Structures
// ============================================================================

struct CoverSlot {
    _tex: ID3D11Texture2D,
    srv: ID3D11ShaderResourceView,
    d2d_bmp: ID2D1Bitmap1,
}

struct SurfaceSlot {
    _tex: ID3D11Texture2D,
    rtv: ID3D11RenderTargetView,
    srv: ID3D11ShaderResourceView,
    w: u32,
    h: u32,
}

struct MeshGpuSet {
    vb_presets: [ID3D11Buffer; MESH_PRESET_COUNT],
    ib_tri: ID3D11Buffer,
    tri_count: u32,
    ib_line: ID3D11Buffer,
    line_count: u32,
}

#[derive(Clone, Copy, Debug)]
pub struct BlossomFrameParams {
    pub view_w_dip: f32,
    pub view_h_dip: f32,
    pub dst_w_px: u32,
    pub dst_h_px: u32,
    pub dt_sec: f32,
    pub has_lyrics: bool,
    pub audio_bands: [f32; 3],
    pub global_reduce_motion: bool,
    pub cfg: LyricsBackdropConfig,
}

pub struct LyricsBackdropGpu {
    device: ID3D11Device,
    ctx: ID3D11DeviceContext,
    isolation: D3D11ContextIsolation,
    #[cfg(test)]
    #[allow(dead_code)]
    profile: ShaderProfile,
    stage_fmt: DXGI_FORMAT,
    // Shaders & static pipeline state
    vs_fs: ID3D11VertexShader,
    ps_stage1: ID3D11PixelShader,
    ps_down: ID3D11PixelShader,
    ps_gauss: ID3D11PixelShader,
    ps_up: ID3D11PixelShader,
    vs_mesh: ID3D11VertexShader,
    ps_mesh: ID3D11PixelShader,
    ps_display: ID3D11PixelShader,
    ps_wire: ID3D11PixelShader,
    il_mesh: ID3D11InputLayout,
    blend_replace: ID3D11BlendState,
    blend_alpha: ID3D11BlendState,
    rast_none: ID3D11RasterizerState,
    sampler_mirror: ID3D11SamplerState,
    sampler_clamp: ID3D11SamplerState,
    // Constant buffers & mesh geometry
    cb_stage1: ID3D11Buffer,
    cb_down: ID3D11Buffer,
    cb_gauss: ID3D11Buffer,
    cb_up: ID3D11Buffer,
    cb_mesh: ID3D11Buffer,
    mesh_9x9: MeshGpuSet,
    mesh_6x6: MeshGpuSet,
    // 128x128 dual cover bridge textures (crossfade u_texture_0 -> u_texture_1)
    cover_slots: [CoverSlot; 2],
    prev_cover_idx: usize,
    curr_cover_idx: usize,
    cover_lerp: f32,
    cover_lerp_started: Option<Instant>,
    prev_scrim_target: f32,
    curr_scrim_target: f32,
    black_scrim_cur: f32,
    // Transient Stage 1 + 4-level BroadBlur pyramid + output surface
    mesh_src_slot: Option<SurfaceSlot>,
    pyr_slots: Vec<SurfaceSlot>,
    ping_slots: Vec<SurfaceSlot>,
    mesh_src_dims: (u32, u32),
    output_tex: Option<ID3D11Texture2D>,
    output_rtv: Option<ID3D11RenderTargetView>,
    output_d2d_bmp: Option<ID2D1Bitmap1>,
    output_dims: (u32, u32),
    // Continuous animation state matching LyricsBlossom.exe
    phase_ms: f64,
    blur_cur: f32,
    reactivity_fade: f32,
    lyric_from: f32,
    lyric_target: f32,
    lyric_progress: f32,
    lyric_cur: f32,
    auto_preset: usize,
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

        let stage_fmt = unsafe {
            let support = device
                .CheckFormatSupport(DXGI_FORMAT_R16G16B16A16_FLOAT)
                .unwrap_or(0);
            let required = D3D11_FORMAT_SUPPORT_TEXTURE2D.0 as u32
                | D3D11_FORMAT_SUPPORT_RENDER_TARGET.0 as u32
                | D3D11_FORMAT_SUPPORT_SHADER_SAMPLE.0 as u32;
            if (support & required) == required {
                DXGI_FORMAT_R16G16B16A16_FLOAT
            } else {
                DXGI_FORMAT_B8G8R8A8_UNORM
            }
        };

        let (
            profile,
            vs_fs_bc,
            ps_s1_bc,
            ps_dn_bc,
            ps_ga_bc,
            ps_up_bc,
            vs_m_bc,
            ps_m_bc,
            ps_dp_bc,
            ps_w_bc,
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
                    .map_err(|e| {
                        format!(
                            "CreateVertexShader({name}) hr=0x{:08X}: {e}",
                            e.code().0 as u32
                        )
                    })?;
                out.ok_or_else(|| format!("{name} null"))
            };
            let create_ps = |bc: &[u8], name: &str| -> Result<ID3D11PixelShader, String> {
                let mut out: Option<ID3D11PixelShader> = None;
                device
                    .CreatePixelShader(bc, None, Some(&mut out))
                    .map_err(|e| {
                        format!(
                            "CreatePixelShader({name}) hr=0x{:08X}: {e}",
                            e.code().0 as u32
                        )
                    })?;
                out.ok_or_else(|| format!("{name} null"))
            };

            let vs_fs = create_vs(&vs_fs_bc, "blossom_fs_vs")?;
            let ps_stage1 = create_ps(&ps_s1_bc, "blossom_stage1_ps")?;
            let ps_down = create_ps(&ps_dn_bc, "blossom_down_ps")?;
            let ps_gauss = create_ps(&ps_ga_bc, "blossom_gauss_ps")?;
            let ps_up = create_ps(&ps_up_bc, "blossom_up_ps")?;
            let vs_mesh = create_vs(&vs_m_bc, "blossom_mesh_vs")?;
            let ps_mesh = create_ps(&ps_m_bc, "blossom_mesh_ps")?;
            let ps_display = create_ps(&ps_dp_bc, "blossom_display_ps")?;
            let ps_wire = create_ps(&ps_w_bc, "blossom_wire_ps")?;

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
                D3D11_INPUT_ELEMENT_DESC {
                    SemanticName: PCSTR(b"TEXCOORD\0".as_ptr()),
                    SemanticIndex: 2,
                    Format: DXGI_FORMAT_R32G32_FLOAT,
                    InputSlot: 0,
                    AlignedByteOffset: 24,
                    InputSlotClass: D3D11_INPUT_PER_VERTEX_DATA,
                    InstanceDataStepRate: 0,
                },
            ];
            let mut il_opt: Option<ID3D11InputLayout> = None;
            device
                .CreateInputLayout(&elems, &vs_m_bc, Some(&mut il_opt))
                .map_err(|e| {
                    format!("CreateInputLayout hr=0x{:08X}: {e}", e.code().0 as u32)
                })?;
            let il_mesh = il_opt.ok_or_else(|| "il_mesh null".to_string())?;

            let mut blend_rep_desc = D3D11_BLEND_DESC::default();
            blend_rep_desc.RenderTarget[0] = D3D11_RENDER_TARGET_BLEND_DESC {
                BlendEnable: false.into(),
                RenderTargetWriteMask: D3D11_COLOR_WRITE_ENABLE_ALL.0 as u8,
                ..Default::default()
            };
            let mut br_opt: Option<ID3D11BlendState> = None;
            device
                .CreateBlendState(&blend_rep_desc, Some(&mut br_opt))
                .map_err(|e| format!("CreateBlendState(rep): {e}"))?;
            let blend_replace = br_opt.ok_or_else(|| "blend_replace null".to_string())?;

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
                .map_err(|e| format!("CreateBlendState(alpha): {e}"))?;
            let blend_alpha = ba_opt.ok_or_else(|| "blend_alpha null".to_string())?;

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
                .map_err(|e| format!("CreateRasterizerState: {e}"))?;
            let rast_none = rast_opt.ok_or_else(|| "rast_none null".to_string())?;

            let make_sampler = |addr| -> Result<ID3D11SamplerState, String> {
                let d = D3D11_SAMPLER_DESC {
                    Filter: D3D11_FILTER_MIN_MAG_MIP_LINEAR,
                    AddressU: addr,
                    AddressV: addr,
                    AddressW: addr,
                    MipLODBias: 0.0,
                    MaxAnisotropy: 1,
                    ComparisonFunc: D3D11_COMPARISON_NEVER,
                    BorderColor: [0.0; 4],
                    MinLOD: 0.0,
                    MaxLOD: f32::MAX,
                };
                let mut out: Option<ID3D11SamplerState> = None;
                device
                    .CreateSamplerState(&d, Some(&mut out))
                    .map_err(|e| format!("CreateSamplerState: {e}"))?;
                out.ok_or_else(|| "sampler null".to_string())
            };
            let sampler_mirror = make_sampler(D3D11_TEXTURE_ADDRESS_MIRROR)?;
            let sampler_clamp = make_sampler(D3D11_TEXTURE_ADDRESS_CLAMP)?;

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
                    .map_err(|e| format!("CreateBuffer({name}): {e}"))?;
                out.ok_or_else(|| format!("{name} null"))
            };
            let cb_stage1 = make_cb(std::mem::size_of::<Stage1CB>(), "cb_stage1")?;
            let cb_down = make_cb(std::mem::size_of::<DownsampleCB>(), "cb_down")?;
            let cb_gauss = make_cb(std::mem::size_of::<GaussCB>(), "cb_gauss")?;
            let cb_up = make_cb(std::mem::size_of::<UpsampleCB>(), "cb_up")?;
            let cb_mesh = make_cb(std::mem::size_of::<MeshCB>(), "cb_mesh")?;

            let build_mesh_set = |dim: usize| -> Result<MeshGpuSet, String> {
                let mut vbs = Vec::with_capacity(MESH_PRESET_COUNT);
                for p in 0..MESH_PRESET_COUNT {
                    let verts = build_mesh_geometry(dim, p);
                    let desc = D3D11_BUFFER_DESC {
                        ByteWidth: (verts.len() * std::mem::size_of::<BlossomMeshVertex>()) as u32,
                        Usage: D3D11_USAGE_IMMUTABLE,
                        BindFlags: D3D11_BIND_VERTEX_BUFFER.0 as u32,
                        CPUAccessFlags: 0,
                        MiscFlags: 0,
                        StructureByteStride: std::mem::size_of::<BlossomMeshVertex>() as u32,
                    };
                    let init = D3D11_SUBRESOURCE_DATA {
                        pSysMem: verts.as_ptr() as *const _,
                        SysMemPitch: 0,
                        SysMemSlicePitch: 0,
                    };
                    let mut vb_opt: Option<ID3D11Buffer> = None;
                    device
                        .CreateBuffer(&desc, Some(&init), Some(&mut vb_opt))
                        .map_err(|e| format!("CreateBuffer(vb_{dim}_{p}): {e}"))?;
                    vbs.push(vb_opt.ok_or_else(|| format!("vb_{dim}_{p} null"))?);
                }
                let (tris, lines) = build_mesh_indices(dim);
                let make_ib = |data: &[u16], name: &str| -> Result<ID3D11Buffer, String> {
                    let desc = D3D11_BUFFER_DESC {
                        ByteWidth: (data.len() * std::mem::size_of::<u16>()) as u32,
                        Usage: D3D11_USAGE_IMMUTABLE,
                        BindFlags: D3D11_BIND_INDEX_BUFFER.0 as u32,
                        CPUAccessFlags: 0,
                        MiscFlags: 0,
                        StructureByteStride: 0,
                    };
                    let init = D3D11_SUBRESOURCE_DATA {
                        pSysMem: data.as_ptr() as *const _,
                        SysMemPitch: 0,
                        SysMemSlicePitch: 0,
                    };
                    let mut ib_opt: Option<ID3D11Buffer> = None;
                    device
                        .CreateBuffer(&desc, Some(&init), Some(&mut ib_opt))
                        .map_err(|e| format!("CreateBuffer({name}): {e}"))?;
                    ib_opt.ok_or_else(|| format!("{name} null"))
                };
                Ok(MeshGpuSet {
                    vb_presets: vbs.try_into().map_err(|_| "vb_presets len".to_string())?,
                    ib_tri: make_ib(&tris, "ib_tri")?,
                    tri_count: tris.len() as u32,
                    ib_line: make_ib(&lines, "ib_line")?,
                    line_count: lines.len() as u32,
                })
            };

            let mesh_9x9 = build_mesh_set(9)?;
            let mesh_6x6 = build_mesh_set(6)?;

            let make_cover_slot = |idx: usize| -> Result<CoverSlot, String> {
                let desc = D3D11_TEXTURE2D_DESC {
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
                let mut tex_opt: Option<ID3D11Texture2D> = None;
                device
                    .CreateTexture2D(&desc, None, Some(&mut tex_opt))
                    .map_err(|e| format!("CreateTexture2D(cover_{idx}): {e}"))?;
                let tex = tex_opt.ok_or_else(|| format!("cover_{idx} null"))?;
                let mut srv_opt: Option<ID3D11ShaderResourceView> = None;
                device
                    .CreateShaderResourceView(&tex, None, Some(&mut srv_opt))
                    .map_err(|e| format!("CreateSRV(cover_{idx}): {e}"))?;
                let srv = srv_opt.ok_or_else(|| format!("cover_srv_{idx} null"))?;
                let surf: IDXGISurface = tex
                    .cast()
                    .map_err(|e| format!("cover_{idx} IDXGISurface: {e}"))?;
                let props = D2D1_BITMAP_PROPERTIES1 {
                    pixelFormat: D2D1_PIXEL_FORMAT {
                        format: DXGI_FORMAT_B8G8R8A8_UNORM,
                        alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                    },
                    dpiX: 96.0,
                    dpiY: 96.0,
                    bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET,
                    colorContext: std::mem::ManuallyDrop::new(None),
                };
                let d2d_bmp = dc
                    .CreateBitmapFromDxgiSurface(&surf, Some(&props))
                    .map_err(|e| format!("CreateBitmapFromDxgiSurface(cover_{idx}): {e}"))?;
                Ok(CoverSlot {
                    _tex: tex,
                    srv,
                    d2d_bmp,
                })
            };

            let cover_slots = [make_cover_slot(0)?, make_cover_slot(1)?];

            Ok(Self {
                device: device.clone(),
                ctx,
                isolation,
                #[cfg(test)]
                profile,
                stage_fmt,
                vs_fs,
                ps_stage1,
                ps_down,
                ps_gauss,
                ps_up,
                vs_mesh,
                ps_mesh,
                ps_display,
                ps_wire,
                il_mesh,
                blend_replace,
                blend_alpha,
                rast_none,
                sampler_mirror,
                sampler_clamp,
                cb_stage1,
                cb_down,
                cb_gauss,
                cb_up,
                cb_mesh,
                mesh_9x9,
                mesh_6x6,
                cover_slots,
                prev_cover_idx: 0,
                curr_cover_idx: 1,
                cover_lerp: 1.0,
                cover_lerp_started: None,
                prev_scrim_target: 0.35,
                curr_scrim_target: 0.35,
                black_scrim_cur: resolve_auto_scrim(0.35),
                mesh_src_slot: None,
                pyr_slots: Vec::new(),
                ping_slots: Vec::new(),
                mesh_src_dims: (0, 0),
                output_tex: None,
                output_rtv: None,
                output_d2d_bmp: None,
                output_dims: (0, 0),
                phase_ms: 12_000.0,
                blur_cur: resolve_auto_blur(true, true, false, 1280.0, 800.0),
                reactivity_fade: 1.0,
                lyric_from: 1.0,
                lyric_target: 1.0,
                lyric_progress: 1.0,
                lyric_cur: 1.0,
                auto_preset: 0,
            })
        }
    }

    #[allow(clippy::type_complexity)]
    fn compile_all_shaders(
        primary: ShaderProfile,
    ) -> Result<
        (
            ShaderProfile,
            Vec<u8>,
            Vec<u8>,
            Vec<u8>,
            Vec<u8>,
            Vec<u8>,
            Vec<u8>,
            Vec<u8>,
            Vec<u8>,
            Vec<u8>,
        ),
        String,
    > {
        let try_profile = |p: ShaderProfile| {
            let vs_t = p.vs_target_nul();
            let ps_t = p.ps_target_nul();
            Ok::<_, String>((
                p,
                get_or_compile_hlsl(
                    &p.scoped_cache_key("blossom_bg_fs_vs_v1"),
                    HLSL_FULLSCREEN_VS,
                    b"blossom_bg_fs_vs\0",
                    vs_t,
                )?,
                get_or_compile_hlsl(
                    &p.scoped_cache_key("blossom_bg_stage1_ps_v1"),
                    HLSL_STAGE1_PS,
                    b"blossom_bg_stage1_ps\0",
                    ps_t,
                )?,
                get_or_compile_hlsl(
                    &p.scoped_cache_key("blossom_bg_down_ps_v1"),
                    HLSL_DOWNSAMPLE_PS,
                    b"blossom_bg_down_ps\0",
                    ps_t,
                )?,
                get_or_compile_hlsl(
                    &p.scoped_cache_key("blossom_bg_gauss_ps_v1"),
                    HLSL_GAUSS_PS,
                    b"blossom_bg_gauss_ps\0",
                    ps_t,
                )?,
                get_or_compile_hlsl(
                    &p.scoped_cache_key("blossom_bg_up_ps_v1"),
                    HLSL_BSPLINE_UP_PS,
                    b"blossom_bg_up_ps\0",
                    ps_t,
                )?,
                get_or_compile_hlsl(
                    &p.scoped_cache_key("blossom_bg_mesh_vs_v1"),
                    HLSL_MESH_VS,
                    b"blossom_bg_mesh_vs\0",
                    vs_t,
                )?,
                get_or_compile_hlsl(
                    &p.scoped_cache_key("blossom_bg_mesh_ps_v1"),
                    HLSL_MESH_PS,
                    b"blossom_bg_mesh_ps\0",
                    ps_t,
                )?,
                get_or_compile_hlsl(
                    &p.scoped_cache_key("blossom_bg_display_ps_v1"),
                    HLSL_DISPLAY_PS,
                    b"blossom_bg_display_ps\0",
                    ps_t,
                )?,
                get_or_compile_hlsl(
                    &p.scoped_cache_key("blossom_bg_wire_ps_v1"),
                    HLSL_WIRE_PS,
                    b"blossom_bg_wire_ps\0",
                    ps_t,
                )?,
            ))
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
    #[allow(dead_code)]
    #[inline]
    pub fn shader_profile(&self) -> ShaderProfile {
        self.profile
    }

    #[cfg(test)]
    #[inline]
    pub fn active_preset(&self) -> usize {
        self.auto_preset
    }

    #[allow(dead_code)]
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
        self.output_d2d_bmp.is_some() || self.mesh_src_slot.is_some() || !self.pyr_slots.is_empty()
    }

    #[inline]
    pub fn is_crossfading(&self) -> bool {
        self.cover_lerp < 0.999
    }

    #[allow(dead_code)]
    #[inline]
    pub fn finish_crossfade(&mut self) {
        self.cover_lerp = 1.0;
        self.cover_lerp_started = None;
        self.black_scrim_cur = self.curr_scrim_target;
    }

    #[cfg(test)]
    pub fn age_crossfade(&mut self, secs: f32) {
        if let Some(started) = self.cover_lerp_started {
            let dur = std::time::Duration::from_secs_f32(secs.max(0.0));
            self.cover_lerp_started = started.checked_sub(dur);
        }
    }

    #[inline]
    pub fn effective_preset(&self, cfg: &LyricsBackdropConfig) -> usize {
        if (1..=MESH_PRESET_COUNT as u8).contains(&cfg.mesh_preset) {
            (cfg.mesh_preset - 1) as usize
        } else {
            self.auto_preset
        }
    }

    /// Selects a fresh automatic mesh preset (never identical to previous) on Lyrics page entry.
    pub fn select_next_preset(&mut self, seed: u64) {
        let mut h = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15);
        h ^= h >> 30;
        let offset = 1 + (h as usize % (MESH_PRESET_COUNT - 1));
        self.auto_preset = (self.auto_preset + offset) % MESH_PRESET_COUNT;
    }

    /// Prepares the `128x128` D2D upload target for either initial cover seeding or a `300 ms`
    /// linear crossfade from the previous cover. Caller draws into the returned bitmap and calls
    /// `flush_dc()` before `render_frame`.
    pub fn prepare_cover_upload_slot(&mut self, is_first: bool, target_scrim: f32) -> ID2D1Bitmap1 {
        if is_first {
            self.prev_cover_idx = 0;
            self.curr_cover_idx = 0;
            self.cover_lerp = 1.0;
            self.cover_lerp_started = None;
            self.prev_scrim_target = target_scrim;
            self.curr_scrim_target = target_scrim;
            self.black_scrim_cur = target_scrim;
            self.cover_slots[0].d2d_bmp.clone()
        } else {
            if self.prev_cover_idx == self.curr_cover_idx {
                self.curr_cover_idx = 1 - self.prev_cover_idx;
            } else {
                std::mem::swap(&mut self.prev_cover_idx, &mut self.curr_cover_idx);
            }
            self.prev_scrim_target = self.black_scrim_cur;
            self.curr_scrim_target = target_scrim;
            self.cover_lerp = 0.0;
            self.cover_lerp_started = Some(Instant::now());
            self.cover_slots[self.curr_cover_idx].d2d_bmp.clone()
        }
    }

    /// Updates only the target adaptive scrim (e.g., if a higher-res cover replaces a thumbnail of the same stem).
    pub fn set_target_scrim(&mut self, target_scrim: f32) {
        self.curr_scrim_target = target_scrim;
    }

    /// Drops transient pyramid & output targets while keeping shaders, mesh VBs, and cover slots.
    pub fn release_transient_surfaces(&mut self) {
        self.mesh_src_slot = None;
        self.pyr_slots.clear();
        self.ping_slots.clear();
        self.mesh_src_dims = (0, 0);
        self.output_d2d_bmp = None;
        self.output_rtv = None;
        self.output_tex = None;
        self.output_dims = (0, 0);
        self.cover_lerp = 1.0;
        self.cover_lerp_started = None;
    }

    unsafe fn create_surface_slot(&self, w: u32, h: u32) -> Result<SurfaceSlot, String> {
        let desc = D3D11_TEXTURE2D_DESC {
            Width: w.max(1),
            Height: h.max(1),
            MipLevels: 1,
            ArraySize: 1,
            Format: self.stage_fmt,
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
            .map_err(|e| format!("CreateTexture2D(surf {w}x{h}): {e}"))?;
        let tex = tex_opt.ok_or_else(|| "surf tex null".to_string())?;
        let mut rtv_opt: Option<ID3D11RenderTargetView> = None;
        self.device
            .CreateRenderTargetView(&tex, None, Some(&mut rtv_opt))
            .map_err(|e| format!("CreateRTV(surf {w}x{h}): {e}"))?;
        let rtv = rtv_opt.ok_or_else(|| "surf rtv null".to_string())?;
        let mut srv_opt: Option<ID3D11ShaderResourceView> = None;
        self.device
            .CreateShaderResourceView(&tex, None, Some(&mut srv_opt))
            .map_err(|e| format!("CreateSRV(surf {w}x{h}): {e}"))?;
        let srv = srv_opt.ok_or_else(|| "surf srv null".to_string())?;
        Ok(SurfaceSlot {
            _tex: tex,
            rtv,
            srv,
            w: w.max(1),
            h: h.max(1),
        })
    }

    unsafe fn ensure_transient_surfaces(
        &mut self,
        dc: &ID2D1DeviceContext,
        view_w_dip: f32,
        view_h_dip: f32,
        dst_w_px: u32,
        dst_h_px: u32,
    ) -> Result<(), String> {
        let (tw, th) = compute_mesh_source_dims(view_w_dip, view_h_dip);
        if self.mesh_src_slot.is_none()
            || self.mesh_src_dims != (tw, th)
            || self.pyr_slots.len() != PYRAMID_LEVELS
            || self.ping_slots.len() != PYRAMID_LEVELS
        {
            self.mesh_src_slot = Some(self.create_surface_slot(tw, th)?);
            self.pyr_slots.clear();
            self.ping_slots.clear();
            let mut lw = tw;
            let mut lh = th;
            for _ in 0..PYRAMID_LEVELS {
                self.pyr_slots.push(self.create_surface_slot(lw, lh)?);
                self.ping_slots.push(self.create_surface_slot(lw, lh)?);
                lw = ((lw + 1) / 2).max(16);
                lh = ((lh + 1) / 2).max(16);
            }
            self.mesh_src_dims = (tw, th);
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
                .map_err(|e| format!("CreateTexture2D(output {w}x{h}): {e}"))?;
            let tex = tex_opt.ok_or_else(|| "output tex null".to_string())?;
            let mut rtv_opt: Option<ID3D11RenderTargetView> = None;
            self.device
                .CreateRenderTargetView(&tex, None, Some(&mut rtv_opt))
                .map_err(|e| format!("CreateRTV(output {w}x{h}): {e}"))?;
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
                .map_err(|e| format!("CreateBitmapFromDxgiSurface(output): {e}"))?;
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

    pub fn render_frame(
        &mut self,
        dc: &ID2D1DeviceContext,
        params: &BlossomFrameParams,
    ) -> Result<ID2D1Bitmap1, String> {
        let cfg = params.cfg.clamped();
        let view_w = params.view_w_dip.max(64.0);
        let view_h = params.view_h_dip.max(64.0);
        let dst_w = params.dst_w_px.clamp(1, 8192);
        let dst_h = params.dst_h_px.clamp(1, 8192);
        let dt_ms = if params.dt_sec.is_finite() {
            (params.dt_sec * 1000.0).clamp(0.0, 50.0)
        } else {
            16.6667
        };

        let is_land = view_w >= view_h;
        let is_retro_land = cfg.retro_style && is_land;
        let eff_reduce = cfg.reduce_motion || params.global_reduce_motion;

        // 1. Phase advancement (exact speeds from LyricsBlossom.exe).
        let base_speed = if is_retro_land {
            0.20
        } else if eff_reduce {
            if is_land { 0.05 } else { 0.035 }
        } else if is_land {
            0.13
        } else {
            0.091
        };
        self.phase_ms += (base_speed * cfg.speed_mul * dt_ms) as f64;
        let u_time = (self.phase_ms / 60.0) as f32;

        // 2. 300 ms linear cover crossfade.
        if self.cover_lerp < 1.0 {
            if let Some(started) = self.cover_lerp_started {
                self.cover_lerp = (started.elapsed().as_secs_f32() * 1000.0 / CROSSFADE_MS)
                    .clamp(0.0, 1.0);
                if self.cover_lerp >= 1.0 {
                    self.cover_lerp_started = None;
                }
            } else {
                self.cover_lerp = 1.0;
            }
        }

        // 3. Adaptive / manual / retro scrim + white scrim + saturation.
        let prev_auto_scrim = resolve_auto_scrim(self.prev_scrim_target);
        let curr_auto_scrim = resolve_auto_scrim(self.curr_scrim_target);
        let (target_black_scrim, white_scrim, base_sat) = if is_retro_land {
            let bs = if cfg.auto_scrim {
                resolve_auto_scrim(0.25)
            } else {
                cfg.manual_scrim
            };
            (bs, -0.10, 2.5)
        } else {
            let bs = if cfg.auto_scrim {
                curr_auto_scrim
            } else {
                cfg.manual_scrim
            };
            (bs, 0.095, cfg.base_saturation)
        };
        if cfg.auto_scrim && !is_retro_land && self.cover_lerp < 1.0 {
            self.black_scrim_cur =
                prev_auto_scrim + (curr_auto_scrim - prev_auto_scrim) * self.cover_lerp;
        } else {
            self.black_scrim_cur +=
                (target_black_scrim - self.black_scrim_cur) * (dt_ms * 0.015).min(1.0);
        }

        // 4. 400 ms audio reactivity fade.
        let fade_target = if cfg.audio_reactivity && !eff_reduce && params.has_lyrics && !is_retro_land {
            1.0
        } else {
            0.0
        };
        let fade_step = REACTIVITY_FADE_RATE_PER_MS * dt_ms;
        if self.reactivity_fade < fade_target {
            self.reactivity_fade = (self.reactivity_fade + fade_step).min(fade_target);
        } else {
            self.reactivity_fade = (self.reactivity_fade - fade_step).max(fade_target);
        }
        let low_freq = params.audio_bands[0].clamp(0.0, 1.0) * self.reactivity_fade;
        let mid_freq = params.audio_bands[1].clamp(0.0, 1.0) * self.reactivity_fade;
        let high_freq = params.audio_bands[2].clamp(0.0, 1.0) * self.reactivity_fade;

        // 5. Blur radius slew: (dt_ms / 16.6667) * 0.5 per frame.
        let target_blur = if !cfg.auto_blur {
            cfg.manual_blur
        } else {
            resolve_auto_blur(params.has_lyrics, is_land, is_retro_land, view_w, view_h)
        };
        let max_blur_delta = (dt_ms / 16.6667) * 0.5;
        let blur_diff = target_blur - self.blur_cur;
        if blur_diff.abs() <= max_blur_delta {
            self.blur_cur = target_blur;
        } else {
            self.blur_cur += blur_diff.signum() * max_blur_delta;
        }

        // 6. Lyric morph easing: 400 ms CSS cubic-bezier(0.42, 0.0, 0.58, 1.0).
        let want_lyric = if params.has_lyrics { 1.0 } else { 0.0 };
        if (self.lyric_target - want_lyric).abs() > 0.001 {
            self.lyric_from = self.lyric_cur;
            self.lyric_target = want_lyric;
            self.lyric_progress = 0.0;
        }
        if self.lyric_progress < 1.0 {
            self.lyric_progress = (self.lyric_progress + dt_ms / LYRIC_TRANS_MS).min(1.0);
            let e = cubic_bezier_ease(self.lyric_progress, 0.42, 0.0, 0.58, 1.0);
            self.lyric_cur = self.lyric_from + (self.lyric_target - self.lyric_from) * e;
        } else {
            self.lyric_cur = self.lyric_target;
        }

        // 7. Breathing mesh wave: smoothstep(acos(clamp(sin(phase * 0.0015 * m * PI))) / PI).
        let m = if is_land { 1.0f64 } else { 0.5f64 };
        let sin_arg = self.phase_ms * 0.0015 * m * std::f64::consts::PI;
        let u_wave = (sin_arg.sin().clamp(-1.0, 1.0).acos() / std::f64::consts::PI) as f32;
        let w_morph = u_wave * u_wave * (3.0 - 2.0 * u_wave);

        unsafe {
            self.ensure_transient_surfaces(dc, view_w, view_h, dst_w, dst_h)?;
            let (Some(mesh_src), Some(out_rtv)) =
                (self.mesh_src_slot.as_ref(), self.output_rtv.as_ref())
            else {
                return Err("transient surfaces missing".to_string());
            };
            let _guard = self.isolation.enter(&self.ctx);
            self.ctx
                .IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            self.ctx.RSSetState(&self.rast_none);
            self.ctx.OMSetBlendState(&self.blend_replace, None, 0xFFFF_FFFF);

            let set_vp = |w: u32, h: u32| {
                let vp = D3D11_VIEWPORT {
                    TopLeftX: 0.0,
                    TopLeftY: 0.0,
                    Width: w as f32,
                    Height: h as f32,
                    MinDepth: 0.0,
                    MaxDepth: 1.0,
                };
                self.ctx.RSSetViewports(Some(&[vp]));
            };

            // ------------------------------------------------------------------
            // Pass 1: Backdrop.MeshSource (exact 0x37 3-layer rotating cover shader)
            // ------------------------------------------------------------------
            self.ctx.IASetInputLayout(None::<&ID3D11InputLayout>);
            self.ctx.VSSetShader(&self.vs_fs, None);
            self.ctx.PSSetShader(&self.ps_stage1, None);
            self.ctx
                .OMSetRenderTargets(Some(&[Some(mesh_src.rtv.clone())]), None);
            set_vp(mesh_src.w, mesh_src.h);
            self.ctx
                .PSSetSamplers(0, Some(&[Some(self.sampler_mirror.clone())]));
            self.ctx
                .PSSetConstantBuffers(0, Some(&[Some(self.cb_stage1.clone())]));
            let s1_cb = Stage1CB {
                p0: [self.cover_lerp, u_time, low_freq, mid_freq],
                p1: [high_freq, self.lyric_cur, mesh_src.w as f32, mesh_src.h as f32],
                p2: [self.black_scrim_cur, white_scrim, base_sat, 0.0],
            };
            self.write_cb(&self.cb_stage1, &s1_cb);
            let s1_srvs = [
                Some(self.cover_slots[self.prev_cover_idx].srv.clone()),
                Some(self.cover_slots[self.curr_cover_idx].srv.clone()),
            ];
            self.ctx.PSSetShaderResources(0, Some(&s1_srvs));
            self.ctx.Draw(3, 0);
            self.ctx.PSSetShaderResources(0, Some(&[None, None]));
            self.ctx.OMSetRenderTargets(None, None);

            // Switch to CLAMP sampler for BroadBlur and Stage 3.
            self.ctx
                .PSSetSamplers(0, Some(&[Some(self.sampler_clamp.clone())]));

            // ------------------------------------------------------------------
            // Pass 2: Backdrop.BroadBlur (4-level Gaussian pyramid + B-spline upsample)
            // ------------------------------------------------------------------
            let need_blur = cfg.stage != BackdropStageView::Raw3Layer && self.blur_cur > 0.25;
            let blur_srv = if need_blur {
                let sigma0 = self.blur_cur
                    * ((mesh_src.w as f32) / view_w.max(1.0))
                    * 0.57735
                    * 1.15;
                let level = (sigma0 / 2.8)
                    .max(1.0)
                    .log2()
                    .floor()
                    .clamp(0.0, (PYRAMID_LEVELS - 1) as f32) as usize;
                let sigma_l = sigma0 / ((1u32 << level) as f32);
                let sigma_pass = (sigma_l / std::f32::consts::SQRT_2).clamp(0.35, 4.4);
                let kernel = compute_gaussian_kernel(sigma_pass);

                if level == 0 {
                    let dst = &self.pyr_slots[0];
                    self.ctx
                        .OMSetRenderTargets(Some(&[Some(dst.rtv.clone())]), None);
                    set_vp(dst.w, dst.h);
                    self.ctx.PSSetShader(&self.ps_display, None);
                    self.ctx
                        .PSSetShaderResources(0, Some(&[Some(mesh_src.srv.clone())]));
                    self.ctx.Draw(3, 0);
                    self.ctx.PSSetShaderResources(0, Some(&[None]));
                    self.ctx.OMSetRenderTargets(None, None);
                } else {
                    self.ctx.PSSetShader(&self.ps_down, None);
                    self.ctx
                        .PSSetConstantBuffers(0, Some(&[Some(self.cb_down.clone())]));
                    let mut src_srv = mesh_src.srv.clone();
                    let mut src_w = mesh_src.w;
                    let mut src_h = mesh_src.h;
                    for lv in 1..=level {
                        let dst = &self.pyr_slots[lv];
                        self.ctx
                            .OMSetRenderTargets(Some(&[Some(dst.rtv.clone())]), None);
                        set_vp(dst.w, dst.h);
                        let cb = DownsampleCB {
                            src_texel: [1.0 / (src_w as f32), 1.0 / (src_h as f32), 0.0, 0.0],
                        };
                        self.write_cb(&self.cb_down, &cb);
                        self.ctx.PSSetShaderResources(0, Some(&[Some(src_srv)]));
                        self.ctx.Draw(3, 0);
                        self.ctx.PSSetShaderResources(0, Some(&[None]));
                        self.ctx.OMSetRenderTargets(None, None);
                        src_srv = dst.srv.clone();
                        src_w = dst.w;
                        src_h = dst.h;
                    }
                }

                // 2 passes of separable H + V Gaussian at chosen pyramid level
                let work = &self.pyr_slots[level];
                let scratch = &self.ping_slots[level];
                self.ctx.PSSetShader(&self.ps_gauss, None);
                self.ctx
                    .PSSetConstantBuffers(0, Some(&[Some(self.cb_gauss.clone())]));
                set_vp(work.w, work.h);
                let mut taps = [[0.0f32; 4]; GAUSS_PAIRS / 2];
                for (i, slot) in taps.iter_mut().enumerate() {
                    let (o0, w0) = kernel.pairs[i * 2];
                    let (o1, w1) = kernel.pairs[i * 2 + 1];
                    *slot = [o0, w0, o1, w1];
                }
                let cb_h = GaussCB {
                    dir_center: [1.0 / (work.w as f32), 0.0, kernel.center_weight, 0.0],
                    taps,
                };
                let cb_v = GaussCB {
                    dir_center: [0.0, 1.0 / (work.h as f32), kernel.center_weight, 0.0],
                    taps,
                };
                for _ in 0..2 {
                    self.ctx
                        .OMSetRenderTargets(Some(&[Some(scratch.rtv.clone())]), None);
                    self.write_cb(&self.cb_gauss, &cb_h);
                    self.ctx
                        .PSSetShaderResources(0, Some(&[Some(work.srv.clone())]));
                    self.ctx.Draw(3, 0);
                    self.ctx.PSSetShaderResources(0, Some(&[None]));
                    self.ctx.OMSetRenderTargets(None, None);

                    self.ctx
                        .OMSetRenderTargets(Some(&[Some(work.rtv.clone())]), None);
                    self.write_cb(&self.cb_gauss, &cb_v);
                    self.ctx
                        .PSSetShaderResources(0, Some(&[Some(scratch.srv.clone())]));
                    self.ctx.Draw(3, 0);
                    self.ctx.PSSetShaderResources(0, Some(&[None]));
                    self.ctx.OMSetRenderTargets(None, None);
                }

                // Cubic B-spline upsample back to level 0
                if level > 0 {
                    self.ctx.PSSetShader(&self.ps_up, None);
                    self.ctx
                        .PSSetConstantBuffers(0, Some(&[Some(self.cb_up.clone())]));
                    for lv in (1..=level).rev() {
                        let src = &self.pyr_slots[lv];
                        let dst = &self.pyr_slots[lv - 1];
                        self.ctx
                            .OMSetRenderTargets(Some(&[Some(dst.rtv.clone())]), None);
                        set_vp(dst.w, dst.h);
                        let cb = UpsampleCB {
                            src_size: [src.w as f32, src.h as f32, 0.0, 0.0],
                        };
                        self.write_cb(&self.cb_up, &cb);
                        self.ctx
                            .PSSetShaderResources(0, Some(&[Some(src.srv.clone())]));
                        self.ctx.Draw(3, 0);
                        self.ctx.PSSetShaderResources(0, Some(&[None]));
                        self.ctx.OMSetRenderTargets(None, None);
                    }
                }
                self.pyr_slots[0].srv.clone()
            } else {
                mesh_src.srv.clone()
            };

            // ------------------------------------------------------------------
            // Pass 3: Output (Final / Blur / Raw3Layer / Split + Optional Wireframe)
            // ------------------------------------------------------------------
            self.ctx
                .OMSetRenderTargets(Some(&[Some(out_rtv.clone())]), None);
            set_vp(dst_w, dst_h);

            let use_mesh = matches!(
                cfg.stage,
                BackdropStageView::Final | BackdropStageView::Split
            );
            let use_6x6 = !is_land || cfg.retro_style;
            let preset_idx = self.effective_preset(&cfg);
            let mesh_set = if use_6x6 {
                &self.mesh_6x6
            } else {
                &self.mesh_9x9
            };

            let mesh_cb = MeshCB {
                p0: [w_morph, self.lyric_cur, view_w, view_h],
                p1: [
                    cfg.stage.as_u32() as f32,
                    dst_w as f32,
                    dst_h as f32,
                    if cfg.portrait_scrim && !is_land {
                        1.0
                    } else {
                        0.0
                    },
                ],
            };
            self.write_cb(&self.cb_mesh, &mesh_cb);

            if use_mesh {
                self.ctx.IASetInputLayout(&self.il_mesh);
                let stride = std::mem::size_of::<BlossomMeshVertex>() as u32;
                let offset = 0u32;
                let vb = mesh_set.vb_presets[preset_idx].clone();
                self.ctx
                    .IASetVertexBuffers(0, 1, Some(&Some(vb)), Some(&stride), Some(&offset));
                self.ctx
                    .IASetIndexBuffer(&mesh_set.ib_tri, DXGI_FORMAT_R16_UINT, 0);
                self.ctx.VSSetShader(&self.vs_mesh, None);
                self.ctx.PSSetShader(&self.ps_mesh, None);
                self.ctx
                    .VSSetConstantBuffers(0, Some(&[Some(self.cb_mesh.clone())]));
                self.ctx
                    .PSSetConstantBuffers(0, Some(&[Some(self.cb_mesh.clone())]));
                let srvs = [Some(blur_srv), Some(mesh_src.srv.clone())];
                self.ctx.PSSetShaderResources(0, Some(&srvs));
                self.ctx.DrawIndexed(mesh_set.tri_count, 0, 0);
                self.ctx.PSSetShaderResources(0, Some(&[None, None]));
            } else {
                let show_srv = if cfg.stage == BackdropStageView::Raw3Layer {
                    mesh_src.srv.clone()
                } else {
                    blur_srv
                };
                self.ctx.IASetInputLayout(None::<&ID3D11InputLayout>);
                self.ctx.VSSetShader(&self.vs_fs, None);
                self.ctx.PSSetShader(&self.ps_display, None);
                self.ctx.PSSetShaderResources(0, Some(&[Some(show_srv)]));
                self.ctx.Draw(3, 0);
                self.ctx.PSSetShaderResources(0, Some(&[None]));
            }

            if cfg.wireframe {
                self.ctx.OMSetBlendState(&self.blend_alpha, None, 0xFFFF_FFFF);
                self.ctx
                    .IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_LINELIST);
                self.ctx.IASetInputLayout(&self.il_mesh);
                let stride = std::mem::size_of::<BlossomMeshVertex>() as u32;
                let offset = 0u32;
                let vb = mesh_set.vb_presets[preset_idx].clone();
                self.ctx
                    .IASetVertexBuffers(0, 1, Some(&Some(vb)), Some(&stride), Some(&offset));
                self.ctx
                    .IASetIndexBuffer(&mesh_set.ib_line, DXGI_FORMAT_R16_UINT, 0);
                self.ctx.VSSetShader(&self.vs_mesh, None);
                self.ctx.PSSetShader(&self.ps_wire, None);
                self.ctx
                    .VSSetConstantBuffers(0, Some(&[Some(self.cb_mesh.clone())]));
                self.ctx.DrawIndexed(mesh_set.line_count, 0, 0);
                self.ctx
                    .IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
                self.ctx.OMSetBlendState(&self.blend_replace, None, 0xFFFF_FFFF);
            }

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
    fn bspline_meshes_have_zero_interior_folds_and_exact_endpoints() {
        // Uniform Grid 0 maps [0, 1] -> [0, 1] seamlessly.
        let p0 = eval_grid_bspline(&MESH_GRIDS_9X9[0], 9, 0.0, 0.5);
        let p1 = eval_grid_bspline(&MESH_GRIDS_9X9[0], 9, 1.0, 0.5);
        assert!(p0[0].abs() < 1e-4 && (p1[0] - 1.0).abs() < 1e-4, "{p0:?} {p1:?}");

        for &(dim, preset) in &[
            (9usize, 0usize), (9, 1), (9, 2), (9, 3), (9, 4),
            (6, 0), (6, 1), (6, 2), (6, 3), (6, 4),
        ] {
            let verts = build_mesh_geometry(dim, preset);
            let (tris, lines) = build_mesh_indices(dim);
            assert!(!lines.is_empty());
            let mut interior_folds = 0usize;
            for tri in tris.chunks_exact(3) {
                let a = verts[tri[0] as usize].warp_a;
                let b = verts[tri[1] as usize].warp_a;
                let c = verts[tri[2] as usize].warp_a;
                // `build_mesh_indices` winds triangles `(i0, i2, i1)` with `i2 = +y, i1 = +x`,
                // so un-folded quads have negative signed area.
                let area = (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
                if area > 0.0 && a[0] > 0.02 && a[0] < 0.98 && a[1] > 0.02 && a[1] < 0.98 {
                    interior_folds += 1;
                }
            }
            assert_eq!(
                interior_folds, 0,
                "dim={dim} preset={preset} had {interior_folds} interior folds"
            );
        }
    }

    #[test]
    fn gaussian_kernel_sums_to_one() {
        for sigma in [0.5f32, 1.5, 3.0, 4.4] {
            let k = compute_gaussian_kernel(sigma);
            let mut total = k.center_weight;
            for (off, w) in k.pairs {
                assert!(off > 0.0 && w >= 0.0);
                total += 2.0 * w;
            }
            assert!((total - 1.0).abs() < 1e-3, "sigma={sigma} total={total}");
        }
    }

    #[test]
    fn cover_scrim_analyzer_triggers_all_five_rules() {
        let make_solid = |r: u8, g: u8, b: u8| -> Vec<u8> {
            let mut px = Vec::with_capacity(64 * 64 * 4);
            for _ in 0..(64 * 64) {
                px.extend_from_slice(&[b, g, r, 255]);
            }
            px
        };
        // Default dark muted -> 0.35
        let dark = analyze_cover_bgra(&make_solid(30, 35, 65), 64, 64);
        assert_eq!(dark.recommended_scrim, 0.35);
        assert!(!dark.is_near_black);

        // Rule 1: avgChroma > 0.55 -> 0.50
        let chroma = analyze_cover_bgra(&make_solid(255, 0, 120), 64, 64);
        assert_eq!(chroma.recommended_scrim, 0.50);

        // Rule 3: avgLuma > 0.55 -> 0.50
        let bright = analyze_cover_bgra(&make_solid(235, 230, 225), 64, 64);
        assert_eq!(bright.recommended_scrim, 0.50);

        // Rule 5: high contrast (half black, half white) -> 0.50
        let mut hc = Vec::with_capacity(64 * 64 * 4);
        for i in 0..(64 * 64) {
            let v = if i < 2048 { 0 } else { 255 };
            hc.extend_from_slice(&[v, v, v, 255]);
        }
        let hc_stats = analyze_cover_bgra(&hc, 64, 64);
        assert_eq!(hc_stats.recommended_scrim, 0.50);

        // Pure black blank frame -> is_near_black == true
        let blank = analyze_cover_bgra(&make_solid(0, 0, 0), 64, 64);
        assert!(blank.is_near_black);
    }

    #[test]
    fn config_clamp_and_serde_defaults() {
        let parsed: LyricsBackdropConfig = serde_json::from_str("{}").expect("empty json");
        assert_eq!(parsed, LyricsBackdropConfig::default());
        let dirty = LyricsBackdropConfig {
            mesh_preset: 99,
            sensitivity: 9.0,
            speed_mul: -2.0,
            base_saturation: f32::NAN,
            manual_scrim: 2.0,
            manual_blur: 999.0,
            ..Default::default()
        }
        .clamped();
        assert_eq!(dirty.mesh_preset, 5);
        assert_eq!(dirty.sensitivity, SENSITIVITY_MAX);
        assert_eq!(dirty.speed_mul, SPEED_MUL_MIN);
        assert_eq!(dirty.base_saturation, 2.0);
        assert_eq!(dirty.manual_scrim, MANUAL_SCRIM_MAX);
        assert_eq!(dirty.manual_blur, MANUAL_BLUR_MAX);
    }

    #[test]
    fn auto_scrim_and_blur_apply_1_2x_base_factor() {
        assert!((resolve_auto_scrim(0.35) - 0.42).abs() < 1e-4);
        assert!((resolve_auto_scrim(0.50) - 0.60).abs() < 1e-4);
        assert!((resolve_auto_scrim(0.25) - 0.30).abs() < 1e-4);
        assert!((resolve_auto_blur(true, true, false, 1280.0, 800.0) - 72.0).abs() < 1e-4);
        assert!((resolve_auto_blur(true, false, false, 480.0, 900.0) - 51.0).abs() < 1e-4);
        assert!((resolve_auto_blur(false, true, false, 1280.0, 800.0) - 120.0).abs() < 1e-4);
        assert!((resolve_auto_blur(false, false, false, 480.0, 900.0) - 96.0).abs() < 1e-4);
    }
}
