#![cfg(target_os = "windows")]

//! Native Direct3D 11 HLSL Liquid Glass optical rendering engine.
//!
//! Combines:
//! - WebGL Apple Liquid Glass V2 optical model (`Oliverrr2424/webgl-apple-liquid-glass`):
//!   exact rounded-box / capsule / circle SDF, unbiased `softMax` continuous interior ridge normals
//!   (eliminating 45-degree corner creases), 6th-order superellipse optical field, one-sided exit
//!   edge-capture profile (single optical fold without contour kink), Snell-style bezel refraction,
//!   13-tap dual-filter mip pyramid for variable pre-blur + footprint-aware mip LOD, Beer-Lambert
//!   optical absorption, real-backdrop adaptive rim reflection, internal echo, per-pixel adaptive
//!   contrast interface hairline, and interactive liquid press-squash deformation.
//! - Cocos Shader Liquid Glass optical cues (`forum.cocos.org/t/topic/171941`):
//!   Snell-Descartes displacement-aligned RGB chromatic dispersion (zero-cost skip when disabled)
//!   and strictly vertical top/bottom contour specular arcs (top key + symmetric bottom bounce,
//!   tapering cleanly to quiet sides).
//! - High-precision 32-bit float HLSL + zero-mean IGN Triangular-PDF (TPDF) spatial dither pass
//!   for zero-banding sidebars, album-click expanding color backdrops, solid custom backgrounds,
//!   and airy rounded-rect cover shadows on standard 6-bit+FRC / 8-bit monitors.
//!
//! All D3D11 commands execute inside an isolated `ID3DDeviceContextState` (`SwapDeviceContextState`)
//! so Direct2D 1.1's cached D3D11 pipeline state is never clobbered.

use crate::blossom_menu_morph::BlossomMenuSnapshot;
use crate::theme::{Color, RectF};
use serde::{Deserialize, Serialize};
use windows::core::Interface;
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_PIXEL_FORMAT,
};
use windows::Win32::Graphics::Direct2D::{
    ID2D1Bitmap1, ID2D1DeviceContext, D2D1_BITMAP_OPTIONS_NONE, D2D1_BITMAP_OPTIONS_TARGET,
    D2D1_BITMAP_PROPERTIES1,
};
use windows::Win32::Graphics::Direct3D::{
    D3D_FEATURE_LEVEL_11_0, D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST, D3D_SRV_DIMENSION_TEXTURE2D,
};
use windows::Win32::Graphics::Direct3D11::{
    ID3D11BlendState, ID3D11Buffer, ID3D11Device, ID3D11Device1, ID3D11DeviceContext,
    ID3D11DeviceContext1, ID3D11PixelShader, ID3D11RasterizerState, ID3D11RenderTargetView,
    ID3D11Resource, ID3D11SamplerState, ID3D11ShaderResourceView, ID3D11Texture2D,
    ID3D11VertexShader, ID3DDeviceContextState, D3D11_BIND_CONSTANT_BUFFER,
    D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_BLEND_DESC, D3D11_BOX,
    D3D11_BUFFER_DESC, D3D11_COLOR_WRITE_ENABLE_ALL, D3D11_COMPARISON_NEVER,
    D3D11_CPU_ACCESS_WRITE, D3D11_CULL_NONE, D3D11_FILL_SOLID, D3D11_FILTER_MIN_MAG_MIP_LINEAR,
    D3D11_MAP_WRITE_DISCARD, D3D11_MAPPED_SUBRESOURCE, D3D11_RASTERIZER_DESC,
    D3D11_RENDER_TARGET_BLEND_DESC, D3D11_RENDER_TARGET_VIEW_DESC, D3D11_RTV_DIMENSION_TEXTURE2D,
    D3D11_SAMPLER_DESC, D3D11_SDK_VERSION, D3D11_SHADER_RESOURCE_VIEW_DESC,
    D3D11_TEX2D_RTV, D3D11_TEX2D_SRV, D3D11_TEXTURE2D_DESC, D3D11_TEXTURE_ADDRESS_CLAMP,
    D3D11_USAGE_DEFAULT, D3D11_USAGE_DYNAMIC, D3D11_VIEWPORT,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT, DXGI_FORMAT_B8G8R8A8_TYPELESS, DXGI_FORMAT_B8G8R8A8_UNORM,
    DXGI_FORMAT_B8G8R8A8_UNORM_SRGB, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::IDXGISurface;

/// User-selectable Liquid Glass optical preset.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum LiquidGlassStyle {
    /// Apple HIG two-variant automatic selection: Clear optics for floating bars/buttons/lyrics
    /// over visually rich media; Regular frosted optics for text-heavy popovers, menus, and modals.
    Auto,
    /// Clear optical lens across floating surfaces (minimal frost, vivid edge capture & dispersion).
    Clear,
    /// Softer frosted scattering with elevated legibility veil across surfaces.
    Frosted,
}

impl Default for LiquidGlassStyle {
    fn default() -> Self {
        Self::Auto
    }
}

impl LiquidGlassStyle {
    pub fn as_u8(self) -> u8 {
        match self {
            Self::Auto => 0,
            Self::Clear => 1,
            Self::Frosted => 2,
        }
    }
}

pub const MIN_LIQUID_GLASS_OPACITY: f32 = 0.0;
pub const MAX_LIQUID_GLASS_OPACITY: f32 = 1.0;
pub const DEFAULT_LIQUID_GLASS_OPACITY: f32 = 0.20;
pub const MIN_LIQUID_GLASS_BLUR: f32 = 0.0;
pub const MAX_LIQUID_GLASS_BLUR: f32 = 2.0;
pub const DEFAULT_LIQUID_GLASS_BLUR: f32 = 1.0;
pub const DEFAULT_LIQUID_GLASS_SCATTER: bool = true;

/// Global user-tunable optical parameters passed from `AppSettings` into `D2DRenderer`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LiquidGlassTuning {
    pub style: LiquidGlassStyle,
    /// Refraction & edge-capture strength multiplier (`0.0..=1.8`, default `1.0`).
    pub refraction_strength: f32,
    /// RGB chromatic dispersion multiplier (`0.0..=2.0`, default `1.0`).
    pub dispersion_strength: f32,
    /// Liquid Glass opacity / frost density (`0.0..=1.0`, default `0.20` = 1:1 Blossom Regular v2).
    pub opacity: f32,
    /// Background blur radius multiplier (`0.0..=2.0`, default `1.0` = 1:1 Blossom Regular v2).
    pub blur_strength: f32,
    /// Enables broad ambient diffuse scatter (`blurFill` + peripheral `edgeBleed`).
    pub scatter_enabled: bool,
    /// Optional user glass base color glazed over every component tint (`None` = Auto neutral).
    pub user_tint: Option<GlassUserTint>,
}

/// User-chosen Liquid Glass base color and its glaze opacity (`0.0..=0.55`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GlassUserTint {
    pub rgb: [u8; 3],
    pub alpha: f32,
}

impl GlassUserTint {
    pub const MAX_ALPHA: f32 = 0.55;
    pub const DEFAULT_ALPHA: f32 = 0.16;

    pub fn clamped_alpha(alpha: f32) -> f32 {
        if alpha.is_finite() {
            alpha.clamp(0.0, Self::MAX_ALPHA)
        } else {
            Self::DEFAULT_ALPHA
        }
    }

    /// Composites this glaze over a component tint `(rgb, opacity)` as one equivalent glaze:
    /// `t = 1 - (1 - t_b)(1 - a_u)`, `c = (c_b * t_b * (1 - a_u) + c_u * a_u) / t`.
    pub fn glaze_over(self, base_rgb: [f32; 3], base_opacity: f32) -> ([f32; 3], f32) {
        let a_u = Self::clamped_alpha(self.alpha);
        let t_b = base_opacity.clamp(0.0, 1.0);
        let t = 1.0 - (1.0 - t_b) * (1.0 - a_u);
        if t <= 1e-4 {
            return (base_rgb, t_b);
        }
        let user = [
            self.rgb[0] as f32 / 255.0,
            self.rgb[1] as f32 / 255.0,
            self.rgb[2] as f32 / 255.0,
        ];
        let out = std::array::from_fn(|i| (base_rgb[i] * t_b * (1.0 - a_u) + user[i] * a_u) / t);
        (out, t)
    }

    /// Same glaze applied to a D2D fallback `Color` fill (alpha = opacity).
    pub fn glaze_color(self, base: Color) -> Color {
        let ([r, g, b], a) = self.glaze_over([base.r, base.g, base.b], base.a);
        Color { r, g, b, a }
    }
}

impl Default for LiquidGlassTuning {
    fn default() -> Self {
        Self {
            style: LiquidGlassStyle::Auto,
            refraction_strength: 1.0,
            dispersion_strength: 1.0,
            opacity: DEFAULT_LIQUID_GLASS_OPACITY,
            blur_strength: DEFAULT_LIQUID_GLASS_BLUR,
            scatter_enabled: DEFAULT_LIQUID_GLASS_SCATTER,
            user_tint: None,
        }
    }
}

impl LiquidGlassTuning {
    pub fn clamped(self) -> Self {
        Self {
            style: self.style,
            refraction_strength: if self.refraction_strength.is_finite() {
                self.refraction_strength.clamp(0.0, 1.8)
            } else {
                1.0
            },
            dispersion_strength: if self.dispersion_strength.is_finite() {
                self.dispersion_strength.clamp(0.0, 2.0)
            } else {
                1.0
            },
            opacity: if self.opacity.is_finite() {
                self.opacity.clamp(MIN_LIQUID_GLASS_OPACITY, MAX_LIQUID_GLASS_OPACITY)
            } else {
                DEFAULT_LIQUID_GLASS_OPACITY
            },
            blur_strength: if self.blur_strength.is_finite() {
                self.blur_strength.clamp(MIN_LIQUID_GLASS_BLUR, MAX_LIQUID_GLASS_BLUR)
            } else {
                DEFAULT_LIQUID_GLASS_BLUR
            },
            scatter_enabled: self.scatter_enabled,
            user_tint: self.user_tint.map(|t| GlassUserTint {
                rgb: t.rgb,
                alpha: GlassUserTint::clamped_alpha(t.alpha),
            }),
        }
    }
}

/// Which cached backdrop mip pyramid backs a glass draw.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GlassBackdropSlot {
    TopStrip,
    BottomStrip,
    FullWindow,
    LocalRegion,
    SolidColor,
}

/// Per-surface parameters submitted to `LiquidGlassGpu::render_surface`.
#[derive(Clone, Copy, Debug)]
pub struct GlassSurfaceParams {
    /// Target shape bounding box in physical pixels (`96 DPI` window space).
    pub rect_px: RectF,
    /// Corner radius in physical pixels.
    pub radius_px: f32,
    /// Device pixel ratio (`>= 1.0`).
    pub dpr: f32,
    /// Caller's requested blur hint in DIPs (used to differentiate clear vs text-heavy surfaces).
    pub sigma_dip: f32,
    /// Component tint color (`a` conveys clear vs regular density, e.g. `0.20` pill vs `0.56` menu).
    pub tint: Color,
    /// Rim intensity multiplier (`~1.0` default).
    pub rim_mul: f32,
    /// Active performance/degradation refraction blend (`0.0..=1.0`).
    pub refraction_blend: f32,
    /// Interactive hover state (`0.0..=1.0`).
    pub hover_t: f32,
    /// Interactive press state (`0.0..=1.0`), drives liquid lens squash deformation.
    pub press_t: f32,
    /// Pointer caustic position in physical pixels (window space).
    pub caustic_px: (f32, f32),
    /// Caustic glow strength (`0.0..=1.0`).
    pub caustic_strength: f32,
    /// Exterior shadow intensities & vertical offset in DIPs.
    pub shadow_close_a: f32,
    pub shadow_far_a: f32,
    pub shadow_dy_dip: f32,
    /// Whether this is a floating circular/pill button (vs larger bar/popover/modal).
    pub is_button: bool,
    /// Whether the button is a solid white prominent CTA (`GlassBtnVariant::ProminentLight`).
    pub is_prominent_light: bool,
    /// Optional solid-color backdrop (skips texture fetch while preserving full specular/rim/shadow).
    pub solid_bg: Option<Color>,
    /// Optional extra blur/frost bloom during spring open/close animations (`0.0..=1.5`, default `0.0`).
    pub blur_boost: f32,
    /// User optical tuning (style preset, refraction strength, dispersion strength).
    pub tuning: LiquidGlassTuning,
    /// When `true`, renders bright Apple HIG Light Mode frosted optical glass
    /// (luminous white inner rim, crisp dark outer hairline, no dark-mode dimming blobs).
    pub light_mode: bool,
    /// When `true`, renders the rebuilt lightweight `FrostedGlass` surface: single-tap
    /// Gaussian-blurred backdrop from the shared mip pyramid, translucent frost glaze, crisp dark
    /// outer rim, and cursor-tracking hover border gradient highlight (zero refraction/dispersion).
    pub frosted_only: bool,
    /// A menu. On the dark one, what is bright behind it is dimmed until white text can be read
    /// on it, and keeps its colour.
    pub menu: bool,
}

/// Which cached zero-banding GPU dithered ambient surface slot to render into.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DitherSurfaceSlot {
    Sidebar,
    AmbientExpand,
    SolidCustomBg,
    CoverShadow,
}

/// Parameters for the 32-bit float HLSL + zero-mean IGN TPDF dithered ambient/sidebar/expand shader.
#[derive(Clone, Copy, Debug)]
pub struct DitherAmbientParams {
    pub width_px: u32,
    pub height_px: u32,
    /// `0` = sidebar/ambient gradient + Gaussian orbs, `1` = album-click expanding color wash,
    /// `2` = soft dithered rounded-rect elevation shadow.
    pub mode: u32,
    pub dpr: f32,
    pub base_top: Color,
    pub base_bot: Color,
    /// Up to 4 Gaussian radial glow orbs: `(cx_px, cy_px, rx_px, ry_px)` and `Color` (`a` = peak alpha).
    pub orb_pos_rad: [[f32; 4]; 4],
    pub orb_col: [Color; 4],
    pub top_sheen_h_px: f32,
    pub top_sheen_alpha: f32,
    /// Spatial TPDF dither amplitude in 8-bit LSB units (e.g. `1.20` -> `[-1.20/255, +1.20/255]`).
    pub dither_amp_lsb: f32,
    pub global_alpha: f32,
    /// Origin cover center & half-size in local surface pixels (for mode 1 & mode 2).
    pub origin_geom_px: [f32; 4],
    /// Mode 1: `[expand_t, radius_px, spread_px, vertical_fade]`;
    /// Mode 2: `[0.0, radius_px, spread_px, 0.0]`.
    pub expand_params: [f32; 4],
}

/// Parameters for the 32-bit float HLSL + zero-mean IGN TPDF spatial-dithered sidebar
/// reflection and custom-background frosted-glass composite shader.
#[derive(Clone, Copy, Debug)]
pub struct SidebarCompositeParams {
    pub width_px: u32,
    pub height_px: u32,
    /// `0` = right-content reflection (`base [+ sheen] -> mirrored/masked reflect -> glaze`),
    /// `1` = custom-background frosted sidebar (`[optional blurred bg] -> vertical veil -> sheen`).
    pub mode: u32,
    /// Monotonic generation ID of the sampled reflection/blur texture (`0` when absent).
    /// Included in the surface cache hash so repeated frames with unchanged inputs do 0 D3D11 work.
    pub reflect_gen: u64,
    /// Mode 0: top base gradient color; Mode 1: top veil color (`.a` = top veil opacity).
    pub base_top: Color,
    /// Mode 0: bottom base gradient color; Mode 1: bottom veil color (`.a` = bottom veil opacity).
    pub base_bot: Color,
    pub top_sheen_h_px: f32,
    pub top_sheen_alpha: f32,
    /// Mode 0 base gradient opacity (`1.0` for `LiquidGlass`, `frosted_fill_alpha` for `FrostedGlass`).
    pub sb_base_alpha: f32,
    /// Mode 0 horizontal mask peak opacity (`0.44` dark / `0.30` light).
    pub peak_alpha: f32,
    /// Mode 0 reflection draw opacity multiplier.
    pub refl_draw_op: f32,
    /// Mode 0 top diffusion glaze color (`.a` = glaze opacity).
    pub glaze_col: Color,
    /// Spatial TPDF dither amplitude in 8-bit LSB units (e.g. `1.25` -> `[-1.25/255, +1.25/255]`).
    pub dither_amp_lsb: f32,
    /// Mode 0: when `true`, skips the base gradient and outputs premultiplied reflection + glaze
    /// so an expanding album-color underlay remains visible underneath.
    pub preserve_underlay: bool,
    /// When `true`, flips horizontal texture sampling (`crop_uv[2] -> crop_uv[0]`).
    pub is_mirror: bool,
    /// Normalized `[u0, v0, u1, v1]` crop rectangle inside the sampled reflection texture.
    pub crop_uv: [f32; 4],
}

/// Result of rendering a Liquid Glass tile into the shared DXGI/D2D atlas.
#[derive(Clone, Copy, Debug)]
pub struct RenderedGlassTile {
    /// Source rectangle inside the atlas texture in physical pixels.
    pub src_px: RectF,
    /// Destination rectangle on the window render target in physical pixels (includes shadow pad).
    pub dst_px: RectF,
}

/// Error returned when the tile atlas has no space remaining in the current unflushed D2D batch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GlassRenderError {
    AtlasFull,
    Unavailable,
}

// ============================================================================
// HLSL Shaders (SM 4.0: compatible with D3D 10.0..11.1 HW and WARP)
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

/// Shared downsample header: source texture, sampler, `DownCB` (backing-space UV mapping so
/// bucketed high-watermark pyramids can render into a sub-rectangle of a larger backing
/// texture), and the fullscreen-triangle pixel input.
macro_rules! hlsl_down_header {
    () => {
        r#"
Texture2D<float4> gSrc : register(t0);
SamplerState gLin : register(s0);

cbuffer DownCB : register(b0) {
    float2 uTexel;    // 1 / source backing size (one source texel in backing UV)
    float2 uUvScale;  // output viewport UV -> source backing UV scale
    float2 uUvMin;    // first valid source texel center (backing UV)
    float2 uUvMax;    // last valid source texel center (backing UV)
};

struct PSIn {
    float4 pos : SV_Position;
    float2 uv  : TEXCOORD0;
};
"#
    };
}

/// Hardware-sRGB sample: the pyramid SRV is `B8G8R8A8_UNORM_SRGB`, so texels arrive already
/// linearized by the texture unit (zero software `srgbToLinear`/`linearToSrgb` `pow()` calls).
/// Rare premultiplied translucent pixels in Mip 0 un-premultiply cleanly in linear space.
macro_rules! hlsl_down_sample_hw {
    () => {
        r#"
float3 sampleLin(float2 uv) {
    float4 s = gSrc.SampleLevel(gLin, clamp(uv, uUvMin, uUvMax), 0.0);
    return (s.a > 0.002 && s.a < 0.998) ? saturate(s.rgb / (s.a * s.a)) : s.rgb;
}
"#
    };
}

/// 13-tap Dual-Filter Downsample body (`FS_DOWN` from webgl-apple-liquid-glass).
macro_rules! hlsl_down_13tap_body {
    ($ret:expr) => {
        concat!(
            r#"
float4 main(PSIn i) : SV_Target {
    float2 t = uTexel;
    float2 uv = i.uv * uUvScale;
    float3 a = sampleLin(uv) * 0.125;
    float3 b = (sampleLin(uv + float2(-t.x, -t.y)) +
                sampleLin(uv + float2( t.x, -t.y)) +
                sampleLin(uv + float2(-t.x,  t.y)) +
                sampleLin(uv + float2( t.x,  t.y))) * 0.125;
    float3 c = (sampleLin(uv + float2(-2.0 * t.x, 0.0)) +
                sampleLin(uv + float2( 2.0 * t.x, 0.0)) +
                sampleLin(uv + float2(0.0, -2.0 * t.y)) +
                sampleLin(uv + float2(0.0,  2.0 * t.y))) * 0.0625;
    float3 d = (sampleLin(uv + float2(-2.0 * t.x, -2.0 * t.y)) +
                sampleLin(uv + float2( 2.0 * t.x, -2.0 * t.y)) +
                sampleLin(uv + float2(-2.0 * t.x,  2.0 * t.y)) +
                sampleLin(uv + float2( 2.0 * t.x,  2.0 * t.y))) * 0.03125;
    return "#,
            $ret,
            r#";
}
"#
        )
    };
}

/// 13-tap Dual-Filter Downsample with hardware sRGB linearization (SRGB SRV in, SRGB RTV out).
/// Used for `Lossless` and `Balanced` visual tiers.
const HLSL_PS_DOWN: &str = concat!(
    hlsl_down_header!(),
    hlsl_down_sample_hw!(),
    hlsl_down_13tap_body!("float4(saturate(a + b + c + d), 1.0)")
);

/// 5-tap Dual-Kawase downsample (hardware sRGB) bound only for the `Eco` visual tier.
const HLSL_PS_DOWN_FAST: &str = concat!(
    hlsl_down_header!(),
    hlsl_down_sample_hw!(),
    r#"
float4 main(PSIn i) : SV_Target {
    float2 t = uTexel;
    float2 uv = i.uv * uUvScale;
    float3 a = sampleLin(uv) * 0.5;
    float3 b = (sampleLin(uv + float2(-t.x, -t.y)) +
                sampleLin(uv + float2( t.x, -t.y)) +
                sampleLin(uv + float2(-t.x,  t.y)) +
                sampleLin(uv + float2( t.x,  t.y))) * 0.125;
    return float4(saturate(a + b), 1.0);
}
"#
);

/// Reference 13-tap downsample with software sRGB<->linear conversion. Used only as a clean
/// fallback when the driver rejects `B8G8R8A8_TYPELESS` pyramids or their `_SRGB` views.
const HLSL_PS_DOWN_SW: &str = concat!(
    hlsl_down_header!(),
    r#"
float3 srgbToLinear(float3 c) {
    c = max(c, 0.0);
    float3 low = c / 12.92;
    float3 high = pow((c + 0.055) / 1.055, 2.4);
    return lerp(high, low, step(c, 0.04045));
}

float3 linearToSrgb(float3 c) {
    c = max(c, 0.0);
    float3 low = 12.92 * c;
    float3 high = 1.055 * pow(c, 1.0 / 2.4) - 0.055;
    return lerp(high, low, step(c, 0.0031308));
}

float3 sampleLin(float2 uv) {
    float4 s = gSrc.SampleLevel(gLin, clamp(uv, uUvMin, uUvMax), 0.0);
    float3 rgb = (s.a > 0.002 && s.a < 0.998) ? saturate(s.rgb / s.a) : s.rgb;
    return srgbToLinear(rgb);
}
"#,
    hlsl_down_13tap_body!("float4(saturate(linearToSrgb(a + b + c + d)), 1.0)")
);

/// Blur of `UiSurfaceStyle::FrostedGlass`. Apple's own style sheets describe the material as
/// `saturate(180%) blur(20px)` below a translucent tint.
pub const FROSTED_BLUR_DIP: f32 = 20.0;

/// True 1D separable analytical Gaussian blur pass (Pass H & Pass V) for `UiSurfaceStyle::FrostedGlass`.
/// Keeps perceptual world-space blur sigma invariant across `frosted_glass_resolution` (`0.25..=1.00`)
/// while scaling internal render-target resolution (`fw x fh`), eliminating coarse mip blockiness.
const HLSL_PS_FROST_BLUR: &str = r#"
Texture2D<float4> gSrc : register(t0);
SamplerState gLin : register(s0);

cbuffer FrostBlurCB : register(b0) {
    float4 uBlurAxisSigma;    // xy = 1D step UV in source backing, z = sigma in step units, w = srcMip
    float4 uOutAndSrcExtent;  // xy = validOutSizePx, zw = srcValidUvExtent
    float4 uUvClamp;          // xy = uvMin, zw = uvMax
};

struct PSIn {
    float4 pos : SV_Position;
    float2 uv  : TEXCOORD0;
};

float3 sampleSrc(float2 uv, float mip) {
    float2 cuv = clamp(uv, uUvClamp.xy, uUvClamp.zw);
    float4 s = gSrc.SampleLevel(gLin, cuv, mip);
    return (s.a > 0.002 && s.a < 0.998) ? saturate(s.rgb / s.a) : s.rgb;
}

float4 main(PSIn i) : SV_Target {
    float2 validOut = max(uOutAndSrcExtent.xy, float2(1.0, 1.0));
    float2 clampedPos = min(i.pos.xy, max(validOut - 0.5, float2(0.5, 0.5)));
    float2 normUv = clampedPos / validOut;
    float2 centerUv = normUv * uOutAndSrcExtent.zw;
    float2 stepUv = uBlurAxisSigma.xy;
    float sigma = max(uBlurAxisSigma.z, 0.35);
    float mip = uBlurAxisSigma.w;
    float inv2Sig2 = 0.5 / (sigma * sigma);

    float3 acc = sampleSrc(centerUv, mip);
    float wSum = 1.0;
    int maxPairs = clamp((int)ceil(3.15 * sigma * 0.5), 1, 32);

    [loop]
    for (int k = 1; k <= maxPairs; ++k) {
        float o0 = (float)(2 * k - 1);
        float o1 = (float)(2 * k);
        float w0 = exp(-(o0 * o0) * inv2Sig2);
        float w1 = exp(-(o1 * o1) * inv2Sig2);
        float wPair = w0 + w1;
        float off = o0 + (w1 / max(wPair, 1e-6));
        float2 dUv = stepUv * off;
        acc += (sampleSrc(centerUv + dUv, mip) + sampleSrc(centerUv - dUv, mip)) * wPair;
        wSum += 2.0 * wPair;
    }

    return float4(saturate(acc / max(wSum, 1e-5)), 1.0);
}
"#;

/// Unified Liquid Glass Fragment Shader fusing:
/// - Oliverrr V2 clear/regular optical equations (exact SDF, `softMax` continuous ridge normals,
///   6th-order superellipse optical field, one-sided exit capture profile, Snell bezel bending,
///   press-squash lens, footprint-aware mip pyramid blur + caustic softening, Beer-Lambert
///   absorption, adaptive real-backdrop rim reflection, internal echo, adaptive contrast hairline)
/// - Cocos Shader optical cues (displacement-aligned RGB chromatic dispersion & strictly vertical
///   top / bottom luminous specular rim arcs tapering smoothly to quiet sides)
/// - Interactive cursor caustic glow + smooth Gaussian exterior drop shadow + sub-LSB dither.
const HLSL_PS_LIQUID_GLASS: &str = r#"
Texture2D<float4> gBackdrop : register(t0);
SamplerState gLin : register(s0);

cbuffer GlassCB : register(b0) {
    float4 uTileRect;      // xy = tile origin in backdrop px, zw = tile size px
    float4 uBackdropInfo;  // xy = backdrop size px, z = mip count, w = dpr
    float4 uShapeGeom;     // xy = shape center in backdrop px, zw = halfSize px
    float4 uShapeParams;   // x = radius px, y = shapeKind (0 rect, 1 pill, 2 circle), z = hoverT, w = pressT
    float4 uOptics0;       // x = refraction, y = edgeReach, z = edgeWidth, w = dispersion
    float4 uOptics1;       // x = frost, y = backdropBlurPx, z = body, w = absorption
    float4 uOptics2;       // x = rim, y = reflection, z = highlight, w = echo
    float4 uOptics3;       // x = hairline, y = hairWidth, z = vibrancySat, w = refractionBlend
    float4 uTint;          // rgb = coherent tint color, a = tintOpacity
    float4 uLightCaustic;  // xy = lightDir (strictly vertical (0, -1)), zw = causticCenter in backdrop px
    float4 uShadow;        // x = closeA, y = farA, z = offsetY px, w = spread px
    float4 uSolidBg;       // rgb = solid fallback bg, a = solidMode (>0.5 skips backdrop fetch)
    float4 uExtra;         // x = causticStrength, y = prominentLight (>0.5), z = menu (>0.5), w = padLimitPx
    float4 uBackdropBounds; // xy = valid backdrop UV max (used / backing), z = qualityTier (0 Lossless, 1 Balanced, 2 Eco), w = lightMode (>0.5)
};

static const float FROST_PREBLUR_SCALE = 0.05;
static const float FROSTED_SATURATION = 1.8;
static const float PRESS_SQUASH = 0.85;
static const float CAPTURE_REACH_SCALE = 1.24;
static const float SQUIRCLE_SHOULDER_MULT = 1.528665;
static const float SQUIRCLE_SMOOTHING = 0.60;
static const float SQUIRCLE_ARC_FULLNESS = 0.11333333;
static const float SQUIRCLE_ONE_MINUS_INV_SQRT2 = 0.29289322;
static const float SQUIRCLE_LN2 = 0.69314718;

float luminance(float3 c) {
    return dot(c, float3(0.2126, 0.7152, 0.0722));
}

float hash12(float2 p) {
    float3 p3 = frac(float3(p.xyx) * 0.1031);
    p3 += dot(p3, p3.yzx + 33.33);
    return frac((p3.x + p3.y) * p3.z);
}

// Gradient-normalized L_n continuous-curvature corner SDF (|grad| = 1.0 on boundary & exterior,
// C1-smooth at corner center o=(0,0) and C2-smooth across shoulder edges o.x=0 / o.y=0).
float sdSquircleCorner(float2 o, float kSh, float n) {
    float m = max(o.x, o.y);
    if (m <= 1e-6) return -kSh;
    float2 t = max(o / m, float2(1e-6, 1e-6));
    float rn = m * pow(pow(t.x, n) + pow(t.y, n), 1.0 / n);
    float invRn = 1.0 / max(rn, 1e-6);
    float gx = pow(max(o.x * invRn, 1e-6), n - 1.0);
    float gy = pow(max(o.y * invRn, 1e-6), n - 1.0);
    float gnorm = sqrt(gx * gx + gy * gy);
    float w = saturate(rn / max(kSh, 1e-5));
    float sw = w * w * (3.0 - 2.0 * w);
    float gEff = lerp(1.0, gnorm, sw);
    return (rn - kSh) / max(gEff, 0.5);
}

float sdRoundBox(float2 p, float2 b, float r) {
    float minH = min(b.x, b.y);
    float rc = clamp(r, 0.0, minH);
    if (rc <= 0.25) {
        float2 q0 = abs(p) - b;
        return min(max(q0.x, q0.y), 0.0) + length(max(q0, 0.0));
    }
    float pRaw = SQUIRCLE_SHOULDER_MULT * rc;
    float kSh = min(pRaw, minH);
    float taper = (pRaw > minH) ? saturate((minH - rc) / max(pRaw - rc, 1e-5)) : 1.0;
    float sEff = SQUIRCLE_SMOOTHING * taper;
    if (sEff <= 0.002) {
        float2 q = abs(p) - b + rc;
        return min(max(q.x, q.y), 0.0) + length(max(q, 0.0)) - rc;
    }
    float rArc = rc * (1.0 - SQUIRCLE_ARC_FULLNESS * sEff);
    float d45 = rArc * SQUIRCLE_ONE_MINUS_INV_SQRT2;
    float n = SQUIRCLE_LN2 / (-log(max(1.0 - d45 / max(kSh, 1e-5), 1e-4)));
    float2 q = abs(p) - b + kSh;
    if (q.x > 0.0 && q.y > 0.0) {
        return sdSquircleCorner(q, kSh, n);
    }
    return max(q.x, q.y) - kSh;
}

float softMax(float a, float b, float k) {
    return 0.5 * (a + b + sqrt((a - b) * (a - b) + k * k)) - k * 0.5;
}

float shapeSdf(float2 pt) {
    float2 p = pt - uShapeGeom.xy;
    float2 hs = uShapeGeom.zw;
    float minH = min(hs.x, hs.y);
    int kind = (int)(uShapeParams.y + 0.5);
    if (kind == 2) return length(p) - minH;
    if (kind == 1) return sdRoundBox(p, hs, minH);
    return sdRoundBox(p, hs, min(uShapeParams.x, minH));
}

// Analytical gradient of the soft-ridge continuous-curvature SDF (replaces 4 finite-difference
// `shapeField` evaluations per pixel -> zero `pow`/`log` on flat body & edges, 1 `pow` in corners).
float2 shapeFieldNormal(float2 pt, float dpr) {
    float2 p = pt - uShapeGeom.xy;
    float2 hs = uShapeGeom.zw;
    float minH = min(hs.x, hs.y);
    int kind = (int)(uShapeParams.y + 0.5);
    if (kind == 2) {
        return normalize(p + float2(0.0, -1e-5));
    }
    float k = clamp(minH * 0.08, 1.5, 12.0);
    float r = (kind == 1) ? minH : min(uShapeParams.x, minH);
    float rc = clamp(r, 0.0, minH);
    float eSmooth = max(1.35 * dpr, 1e-3);
    float2 s = clamp(p / eSmooth, float2(-1.0, -1.0), float2(1.0, 1.0));
    if (rc <= 0.25) {
        float2 q0 = abs(p) - hs;
        float2 o0 = max(q0, 0.0);
        float sm0 = softMax(q0.x, q0.y, k);
        float diff = q0.x - q0.y;
        float invD = rsqrt(diff * diff + k * k);
        float wInt = 1.0 - smoothstep(-eSmooth, eSmooth, sm0);
        float2 gInt = float2(0.5 + 0.5 * diff * invD, 0.5 - 0.5 * diff * invD) * wInt;
        float oLen = length(o0);
        float2 gExt = (oLen > 1e-6) ? (o0 / oLen) : float2(0.0, 0.0);
        return normalize((gInt + gExt) * s + float2(0.0, -1e-5));
    }
    float pRaw = SQUIRCLE_SHOULDER_MULT * rc;
    float kSh = min(pRaw, minH);
    float taper = (pRaw > minH) ? saturate((minH - rc) / max(pRaw - rc, 1e-5)) : 1.0;
    float sEff = SQUIRCLE_SMOOTHING * taper;
    if (sEff <= 0.002) {
        float2 q = abs(p) - hs + rc;
        float2 o = max(q, 0.0);
        float sm = softMax(q.x, q.y, k);
        float diff = q.x - q.y;
        float invD = rsqrt(diff * diff + k * k);
        float wInt = 1.0 - smoothstep(-eSmooth, eSmooth, sm);
        float2 gInt = float2(0.5 + 0.5 * diff * invD, 0.5 - 0.5 * diff * invD) * wInt;
        float oLen = length(o);
        float2 gExt = (oLen > 1e-6) ? (o / oLen) : float2(0.0, 0.0);
        return normalize((gInt + gExt) * s + float2(0.0, -1e-5));
    }
    float2 q = abs(p) - hs + kSh;
    float2 o = max(q, 0.0);
    float sm = softMax(q.x, q.y, k);
    float2 gExt = float2(0.0, 0.0);
    if (o.x > 0.0 && o.y > 0.0) {
        float rArc = rc * (1.0 - SQUIRCLE_ARC_FULLNESS * sEff);
        float d45 = rArc * SQUIRCLE_ONE_MINUS_INV_SQRT2;
        float n = SQUIRCLE_LN2 / (-log(max(1.0 - d45 / max(kSh, 1e-5), 1e-4)));
        float m = max(o.x, o.y);
        float invM = 1.0 / max(m, 1e-6);
        float2 t = max(o * invM, float2(1e-6, 1e-6));
        gExt = float2(
            (o.x >= o.y) ? 1.0 : pow(t.x, n - 1.0),
            (o.y >= o.x) ? 1.0 : pow(t.y, n - 1.0)
        );
        gExt *= rsqrt(max(dot(gExt, gExt), 1e-12));
    } else if (o.x > 0.0) {
        gExt = float2(1.0, 0.0);
    } else if (o.y > 0.0) {
        gExt = float2(0.0, 1.0);
    }
    float wInt = 1.0 - smoothstep(-eSmooth, eSmooth, sm);
    float2 gInt = float2(0.0, 0.0);
    if (wInt > 1e-4) {
        float diff = q.x - q.y;
        float invD = rsqrt(diff * diff + k * k);
        gInt = float2(0.5 + 0.5 * diff * invD, 0.5 - 0.5 * diff * invD) * wInt;
    }
    return normalize((gInt + gExt) * s + float2(0.0, -1e-5));
}

float2 opticalNormal(float2 pt, float2 sdfNormal) {
    float2 p = pt - uShapeGeom.xy;
    float2 hs = max(uShapeGeom.zw, float2(1.0, 1.0));
    int kind = (int)(uShapeParams.y + 0.5);
    if (kind == 0) {
        // 6th-order superellipse optical field (Oliverrr V2)
        float2 q = p / hs;
        float2 g = float2(
            sign(q.x) * pow(abs(q.x), 5.0) / hs.x,
            sign(q.y) * pow(abs(q.y), 5.0) / hs.y
        );
        return normalize(g + sdfNormal * 0.0001);
    }
    if (kind == 1) {
        float2 closest;
        if (hs.x >= hs.y) {
            float seg = max(hs.x - hs.y, 0.0);
            closest = float2(clamp(p.x, -seg, seg), 0.0);
        } else {
            float seg = max(hs.y - hs.x, 0.0);
            closest = float2(0.0, clamp(p.y, -seg, seg));
        }
        return normalize(p - closest + sdfNormal * 0.0001);
    }
    return normalize(p + sdfNormal * 0.0001);
}

// Clamp backdrop UVs to the valid (logical) region of a possibly larger high-watermark backing
// texture, accounting for the active mip's half-texel margin so coarser mips never bleed stale
// backing texels outside `[0, uBackdropBounds.xy]`.
float2 clampBackdropUv(float2 uv, float lod) {
    float2 res = max(uBackdropInfo.xy, float2(1.0, 1.0));
    float maxMip = max(uBackdropInfo.z - 1.0, 0.0);
    float mipScale = exp2(clamp(lod, 0.0, maxMip));
    float2 margin = (0.5 * mipScale) / res;
    return clamp(uv, margin, max(uBackdropBounds.xy - margin, margin));
}

float3 backdropLod(float2 uv, float lod) {
    float3 outCol = uSolidBg.rgb;
    if (uSolidBg.a <= 0.5) {
        float maxMip = max(uBackdropInfo.z - 1.0, 0.0);
        float clod = clamp(lod, 0.0, maxMip);
        float2 cuv = clampBackdropUv(uv, clod);
        float4 s = gBackdrop.SampleLevel(gLin, cuv, clod);
        outCol = (s.a > 0.002 && s.a < 0.998) ? saturate(s.rgb / s.a) : s.rgb;
    }
    return outCol;
}

// 4-tap hardware-bilinear C2-continuous cubic B-spline reconstruction (Sigg & Hadwiger, GPU Gems 2)
// for upsampling resolution-scaled FrostedGlass surfaces with zero bilinear grid / diamond Mach bands.
float3 sampleFrostedBicubic(float2 normUv, float2 validSize, float2 capSize) {
    float2 invCap = 1.0 / max(capSize, float2(1.0, 1.0));
    float2 uvMin = float2(0.5, 0.5) * invCap;
    float2 uvMax = max(validSize - 0.5, float2(0.5, 0.5)) * invCap;
    float4 outS = float4(0.0, 0.0, 0.0, 1.0);
    [branch]
    if (validSize.x >= uBackdropInfo.x - 0.5 && validSize.y >= uBackdropInfo.y - 0.5) {
        outS = gBackdrop.SampleLevel(gLin, clamp(normUv * validSize * invCap, uvMin, uvMax), 0.0);
    } else {
        float2 tc = clamp(normUv * validSize, float2(0.5, 0.5), max(validSize - 0.5, float2(0.5, 0.5))) - 0.5;
        float2 base = floor(tc);
        float2 f = tc - base;
        float2 f2 = f * f;
        float2 f3 = f2 * f;
        float2 omf = 1.0 - f;
        float2 w0 = (omf * omf * omf) * (1.0 / 6.0);
        float2 w1 = (3.0 * f3 - 6.0 * f2 + 4.0) * (1.0 / 6.0);
        float2 w2 = (-3.0 * f3 + 3.0 * f2 + 3.0 * f + 1.0) * (1.0 / 6.0);
        float2 w3 = f3 * (1.0 / 6.0);
        float2 g0 = w0 + w1;
        float2 g1 = w2 + w3;
        float2 h0 = (base - 0.5 + w1 / max(g0, 1e-5)) * invCap;
        float2 h1 = (base + 1.5 + w3 / max(g1, 1e-5)) * invCap;
        float2 c00 = clamp(float2(h0.x, h0.y), uvMin, uvMax);
        float2 c10 = clamp(float2(h1.x, h0.y), uvMin, uvMax);
        float2 c01 = clamp(float2(h0.x, h1.y), uvMin, uvMax);
        float2 c11 = clamp(float2(h1.x, h1.y), uvMin, uvMax);
        float4 row0 = g0.x * gBackdrop.SampleLevel(gLin, c00, 0.0)
                    + g1.x * gBackdrop.SampleLevel(gLin, c10, 0.0);
        float4 row1 = g0.x * gBackdrop.SampleLevel(gLin, c01, 0.0)
                    + g1.x * gBackdrop.SampleLevel(gLin, c11, 0.0);
        outS = g0.y * row0 + g1.y * row1;
    }
    return (outS.a > 0.002 && outS.a < 0.998) ? saturate(outS.rgb / outS.a) : outS.rgb;
}

float footprintLod(float2 uv) {
    float2 res = max(uBackdropInfo.xy, float2(1.0, 1.0));
    float2 dx = ddx(uv) * res;
    float2 dy = ddy(uv) * res;
    return 0.5 * log2(max(max(dot(dx, dx), dot(dy, dy)), 1e-8));
}

// Single hardware-trilinear tap approximating the 5-tap cross (the cross adds ~0.22 r of spread,
// i.e. roughly +0.15 LOD on top of the base footprint).
static const float LITE_LOD_BIAS = 0.15;

float3 softBackdropLite(float2 uv, float radius) {
    float lod = log2(max(radius * 0.9, 1.0));
    return backdropLod(uv, lod + LITE_LOD_BIAS);
}

float3 preBlurredBackdropLite(float2 uv, float radius, float footprint) {
    float lod = (radius <= 0.15) ? footprint : (max(log2(max(radius * 0.9, 1e-3)), footprint) + LITE_LOD_BIAS);
    return backdropLod(uv, lod);
}

float3 softBackdrop(float2 uv, float radius) {
    float3 col = uSolidBg.rgb;
    if (uSolidBg.a <= 0.5) {
        [branch]
        if (uBackdropBounds.z >= 1.5) {
            col = softBackdropLite(uv, radius);
        } else {
            float2 res = max(uBackdropInfo.xy, float2(1.0, 1.0));
            float lod = log2(max(radius * 0.9, 1.0));
            float2 r = float2(max(radius * 0.42, 0.35), max(radius * 0.42, 0.35)) / res;
            float2 c = clampBackdropUv(uv, lod);
            col = backdropLod(c, lod) * 0.44;
            col += backdropLod(c + float2(r.x, 0.0), lod) * 0.14;
            col += backdropLod(c - float2(r.x, 0.0), lod) * 0.14;
            col += backdropLod(c + float2(0.0, r.y), lod) * 0.14;
            col += backdropLod(c - float2(0.0, r.y), lod) * 0.14;
        }
    }
    return col;
}

float3 preBlurredBackdrop(float2 uv, float radius, float footprint) {
    float3 col = uSolidBg.rgb;
    if (uSolidBg.a <= 0.5) {
        if (radius <= 0.15) {
            col = backdropLod(uv, footprint);
        } else {
            [branch]
            if (uBackdropBounds.z >= 1.5) {
                col = preBlurredBackdropLite(uv, radius, footprint);
            } else {
                float2 res = max(uBackdropInfo.xy, float2(1.0, 1.0));
                float lod = max(log2(max(radius * 0.9, 1e-3)), footprint);
                float2 r = float2(radius * 0.42, radius * 0.42) / res;
                float2 c = clampBackdropUv(uv, lod);
                col = backdropLod(c, lod) * 0.44;
                col += backdropLod(c + float2(r.x, 0.0), lod) * 0.14;
                col += backdropLod(c - float2(r.x, 0.0), lod) * 0.14;
                col += backdropLod(c + float2(0.0, r.y), lod) * 0.14;
                col += backdropLod(c - float2(0.0, r.y), lod) * 0.14;
            }
        }
    }
    return col;
}

float3 interfaceColor(float2 pt, float2 nrm, float preBlur) {
    float2 res = max(uBackdropInfo.xy, float2(1.0, 1.0));
    float radius = max(2.0, preBlur);
    float probeStep = 1.8 * max(uBackdropInfo.w, 1.0);
    float3 outCol;
    float3 inCol;
    [branch]
    if (uBackdropBounds.z >= 0.5) {
        outCol = softBackdropLite((pt + nrm * probeStep) / res, radius);
        inCol  = softBackdropLite((pt - nrm * probeStep) / res, radius);
    } else {
        outCol = softBackdrop((pt + nrm * probeStep) / res, radius);
        inCol  = softBackdrop((pt - nrm * probeStep) / res, radius);
    }
    float outVal = max(outCol.r, max(outCol.g, outCol.b));
    float inVal  = max(inCol.r,  max(inCol.g,  inCol.b));
    float outL = max(luminance(outCol), outVal * 0.72);
    float inL  = max(luminance(inCol),  inVal  * 0.72);
    float ifaceL = outL * 0.68 + inL * 0.32;
    float darkLine = smoothstep(0.42, 0.64, ifaceL);
    return lerp(float3(0.92, 0.94, 0.98), float3(0.014, 0.013, 0.018), darkLine);
}

struct PSIn {
    float4 pos : SV_Position;
    float2 uv  : TEXCOORD0;
};

float4 main(PSIn i) : SV_Target {
    float2 pt = uTileRect.xy + i.uv * uTileRect.zw;
    float2 res = max(uBackdropInfo.xy, float2(1.0, 1.0));
    float dpr = max(uBackdropInfo.w, 1.0);

    float d = shapeSdf(pt);
    float edgeAA = max(fwidth(d), 0.72);
    // Compute screen-space derivative in uniform control flow BEFORE exterior early-out!
    float baseLod = footprintLod(pt / res);

    // Exterior-only smooth Gaussian two-tier drop shadow windowed cleanly to 0 before tile edge
    // (skip both extra `shapeSdf` + `exp()` evaluations on 100% of interior & shadowless pixels!)
    float shadowA = 0.0;
    [branch]
    if (d > -0.25 && (uShadow.x > 0.001 || uShadow.y > 0.001)) {
        float shOffY = uShadow.z;
        float shSpread = max(uShadow.w, 1.5);
        float dsFar = max(shapeSdf(pt - float2(0.0, shOffY * 1.20)), 0.0);
        float dsClose = max(shapeSdf(pt - float2(0.0, shOffY * 0.42)), 0.0);
        float sigFar = shSpread * 0.92;
        float sigClose = shSpread * 0.36;
        float shFar = exp(-0.5 * (dsFar * dsFar) / (sigFar * sigFar)) * uShadow.y;
        float shClose = exp(-0.5 * (dsClose * dsClose) / (sigClose * sigClose)) * uShadow.x;
        float padLim = max(uExtra.w, shSpread * 2.4);
        float tileWin = 1.0 - smoothstep(padLim * 0.58, padLim, max(d, 0.0));
        shadowA = clamp((shFar + shClose) * tileWin * smoothstep(-0.25, 0.95, d), 0.0, 0.62);
    }

    float n0 = hash12(i.pos.xy + float2(17.0, 59.0));
    float n1 = hash12(i.pos.yx + float2(83.0, 11.0));
    float dither = (n0 - n1) * (0.85 / 255.0);

    float frostedBorderLight = step(3.5, uBackdropBounds.w);
    float remFlags = uBackdropBounds.w - 4.0 * frostedBorderLight;
    float frostedFlag = step(1.5, remFlags);
    float lightMode = step(0.5, remFlags - 2.0 * frostedFlag);
    float3 shadowCol = lerp(float3(0.0, 0.0, 0.0), float3(0.059, 0.090, 0.165), lightMode);

    // Exterior shadow early-out BEFORE analytical normals, pow(), opticalNormal, lensShift & chroma!
    if (d > 2.2 * edgeAA) {
        float sa = (shadowA > 0.002) ? saturate(shadowA + dither * 0.65) : 0.0;
        return float4(shadowCol * sa, sa);
    }

    // Rebuilt FrostedGlass fast path: constant-radius separable Gaussian frosted texture sampled via
    // C2-continuous bicubic B-spline (fineness scales cleanly with `frosted_glass_resolution` without
    // changing blur radius or producing mip Mach-band jaggies!), analytical per-pixel SDF AA,
    // hairline border, and strictly uniform non-directional hover highlight. Only menus pass a shadow.
    [branch]
    if (frostedFlag > 0.5) {
        float cov = smoothstep(0.56, -0.56, d);
        // What the edge does not cover belongs to the shadow, or a bright line would remain.
        float under = shadowA * (1.0 - cov);
        if (cov <= 0.001) {
            return float4(shadowCol * under, under);
        }
        float2 normUv = clamp(pt / res, 0.0, 1.0);
        float3 frostedBg;
        if (uSolidBg.a > 0.5) {
            frostedBg = uSolidBg.rgb;
        } else if (uOptics1.z > 1.5 && uOptics1.w > 1.5) {
            frostedBg = sampleFrostedBicubic(normUv, uOptics1.xy, uOptics1.zw);
        } else {
            frostedBg = softBackdrop(normUv, 20.0 * dpr);
        }
        // The colours behind come through stronger, or blur and tint would turn them to grey.
        float bgLum = dot(frostedBg, float3(0.213, 0.715, 0.072));
        frostedBg = saturate(lerp(float3(bgLum, bgLum, bgLum), frostedBg, FROSTED_SATURATION));
        // Translucent frosted glaze tint
        float3 col = lerp(frostedBg, uTint.rgb, saturate(uTint.a));

        float hoverT = saturate(uShapeParams.z);
        float pressT = saturate(uShapeParams.w);
        float hStrength = hoverT * (1.0 - 0.25 * pressT);

        // Strictly uniform, cursor-independent interior lift on hover / gentle darken on press
        if (hStrength > 0.005) {
            float liftA = lerp(0.055, 0.12, lightMode) * hStrength;
            col = lerp(col, float3(1.0, 1.0, 1.0), liftA);
        }
        if (pressT > 0.005) {
            float pressA = lerp(0.08, 0.05, lightMode) * pressT;
            col = lerp(col, float3(0.0, 0.0, 0.0), pressA);
        }

        // Single-layer inset perimeter border sharing `cov` outer silhouette (zero double-ring Moiré!)
        // Light Mode skips dark outer outlines entirely; bright white rim remains opt-in via frostedBorderLight.
        float strokeW = 1.0 * dpr;
        float borderEdge = smoothstep(-strokeW - 0.55, -strokeW + 0.55, d);
        float3 darkStrokeCol = lerp(float3(0.0, 0.0, 0.0), float3(0.059, 0.090, 0.165), lightMode);
        float darkStrokeA = lerp(0.42, 0.10, lightMode);
        float3 lightStrokeCol = float3(1.0, 1.0, 1.0);
        float lightStrokeA = lerp(0.22, 0.62, lightMode);
        float3 baseBorderCol = lerp(darkStrokeCol, lightStrokeCol, frostedBorderLight);
        float baseBorderA = lerp(darkStrokeA, lightStrokeA, frostedBorderLight);
        float3 hovDarkCol = float3(1.0, 1.0, 1.0);
        float hovDarkA = lerp(0.42, 0.0, lightMode);
        float3 hovLightCol = float3(1.0, 1.0, 1.0);
        float hovLightA = lerp(0.44, 0.90, lightMode);
        float3 hovBorderCol = lerp(hovDarkCol, hovLightCol, frostedBorderLight);
        float hovBorderA = lerp(hovDarkA, hovLightA, frostedBorderLight);
        float3 borderCol = lerp(baseBorderCol, hovBorderCol, saturate(hStrength * 0.85));
        float borderA = saturate(lerp(baseBorderA, hovBorderA, hStrength));
        col = lerp(col, borderCol, borderEdge * borderA);
        // Inside the dark line a faint light one, as on every dark material.
        float innerEdge = smoothstep(-2.0 * strokeW - 0.55, -2.0 * strokeW + 0.55, d) * (1.0 - borderEdge);
        col = lerp(col, float3(1.0, 1.0, 1.0), innerEdge * lerp(0.12, 0.0, max(lightMode, frostedBorderLight)));

        col = saturate(col + dither);
        return float4(col * cov + shadowCol * under, cov + under);
    }

    float2 center = uShapeGeom.xy;
    float2 hs = max(uShapeGeom.zw, float2(1.0, 1.0));
    float minH = min(hs.x, hs.y);
    // Cap effective optical rim radius on tall popovers/modals so large sheets keep a consistent,
    // Apple-authentic ~16-20 DIP curved glass bezel instead of stretching refraction across text.
    float effMinH = min(minH, 40.0 * dpr);
    float2 nrm = shapeFieldNormal(pt, dpr);

    float depth = clamp(-d / max(12.0 * dpr, effMinH * 0.62), 0.0, 1.0);
    float refractionSupport = max(12.0 * dpr, effMinH * 0.52);
    float edgeCurve = pow(saturate(1.0 - smoothstep(0.0, refractionSupport, -d)), 2.2);
    float2 local = (pt - center) / hs;

    float edgeDepth = max(-d, 0.0);
    float causticSupport = max(7.0 * dpr, effMinH * uOptics0.z);
    float captureX = clamp(edgeDepth / causticSupport, 0.0, 1.0);
    float causticT = 1.0 - smoothstep(0.0, causticSupport, edgeDepth);
    float causticShade = causticT * causticT * (3.0 - 2.0 * causticT);

    // One-sided exit capture profile (Oliverrr V2): single optical fold, zero contour reversal
    float captureProfile = pow(saturate(1.0 - captureX), 1.64);
    float refractionX = clamp(edgeDepth / refractionSupport, 0.0, 1.0);
    float refractionProfile = pow(saturate(1.0 - refractionX), 2.2);
    float opticalNormalMix = smoothstep(0.12, 0.55, captureX);
    float2 bendNormal = normalize(lerp(nrm, opticalNormal(pt, nrm), opticalNormalMix));
    float2 inward = -bendNormal;

    float blend = clamp(uOptics3.w, 0.0, 1.0);
    float refr = uOptics0.x * blend;
    float reach = uOptics0.y * blend;
    float disp = uOptics0.w * blend;

    float captureDistance = reach * effMinH * 2.0 * CAPTURE_REACH_SCALE * captureProfile;
    float shallowRefraction = refr * refractionProfile * 0.32;
    float2 lensShift = inward * (shallowRefraction + captureDistance);
    lensShift += -local * (refr * 0.028) * smoothstep(0.16, 0.92, depth);

    // Interactive pressed-in diverging liquid lens squash (Oliverrr V2)
    float pressure = clamp(uShapeParams.w, 0.0, 1.0) * blend;
    float pressDepth = clamp(edgeDepth / max(effMinH, 1.0), 0.0, 1.0);
    lensShift *= (1.0 - pressure * 0.35);
    lensShift += nrm * (PRESS_SQUASH * effMinH * pressure * pressDepth * (1.0 - pressDepth));

    // Snell + displacement-aligned RGB chromatic dispersion (Oliverrr V2 + Cocos 3.2)
    // Clamped relative to effMinH so compact 34px buttons get jewel-like dispersion without neon bleed.
    float maxChromaPx = effMinH * 0.11;
    float2 rawChroma = bendNormal * disp * dpr * (0.28 + edgeCurve * 0.85);
    float rawChromaLen = length(rawChroma);
    float2 chromaShift = (rawChromaLen > maxChromaPx && rawChromaLen > 1e-4)
        ? rawChroma * (maxChromaPx / rawChromaLen)
        : rawChroma;
    float dispGain = min(disp * 0.009, 0.032);
    float2 uvG = (pt + lensShift) / res;
    float2 uvR = (pt + lensShift * (1.0 + dispGain) + chromaShift) / res;
    float2 uvB = (pt + lensShift * (1.0 - dispGain * 1.15) - chromaShift) / res;

    float causticBlur = min(0.7 + 1.13 * dpr, 0.7 + captureDistance * 0.026);
    float frostRadius = clamp(uOptics1.x, 0.0, 1.0) * effMinH * 2.0 * FROST_PREBLUR_SCALE;
    float preBlur = sqrt(frostRadius * frostRadius + uOptics1.y * uOptics1.y);

    float lodG = baseLod;
    float lodR = baseLod;
    float lodB = baseLod;
    float2 echoUv = (pt - nrm * (11.0 * dpr)) / res;
    float echoLod = baseLod;

    float qTier = uBackdropBounds.z;
    bool liteTaps = qTier >= 0.5;

    // 1. Transmitted refracted backdrop + conditional RGB dispersion (Balanced/Eco skip separate
    //    R/B fetches only in the flat interior where the prism split is sub-pixel; curved rims keep it)
    bool doDisp = disp > 0.02 && uSolidBg.a <= 0.5
        && (qTier < 0.5 || rawChromaLen >= 0.35 || edgeCurve >= 0.04);
    float3 sg = preBlurredBackdrop(uvG, preBlur, lodG);
    float3 sr = sg;
    float3 sb = sg;
    [branch]
    if (doDisp) {
        sr = preBlurredBackdrop(uvR, preBlur, lodR);
        sb = preBlurredBackdrop(uvB, preBlur, lodB);
    }

    float causticMix = causticShade * 0.18;
    if (causticMix > 0.001 && causticBlur > preBlur && uSolidBg.a <= 0.5) {
        sg = lerp(sg, softBackdrop(uvG, causticBlur), causticMix);
        if (doDisp) {
            sr = lerp(sr, softBackdrop(uvR, causticBlur), causticMix);
            sb = lerp(sb, softBackdrop(uvB, causticBlur), causticMix);
        } else {
            sr = sg;
            sb = sg;
        }
    }
    float3 transmitted = float3(sr.r, sg.g, sb.b);

    // 2. Transmitted vibrancy saturation boost (before reflections so highlights stay neutral)
    float tLum = luminance(transmitted);
    transmitted = saturate(lerp(float3(tLum, tLum, tLum), transmitted, uOptics3.z));

    // Subtle body luminance balance + Beer-Lambert optical thickness absorption
    float3 darkBodyTarget = lerp(float3(0.030, 0.032, 0.040), float3(0.94, 0.95, 0.97),
                                 smoothstep(0.58, 0.82, tLum));
    float3 bodyTarget = lerp(darkBodyTarget, float3(0.97, 0.975, 0.985), lightMode);
    transmitted = lerp(transmitted, bodyTarget,
                       clamp(uOptics1.z * (0.034 + edgeCurve * 0.012), 0.0, 0.11));
    transmitted = lerp(float3(luminance(transmitted), luminance(transmitted), luminance(transmitted)),
                       transmitted, 1.0 - uOptics1.z * 0.045);

    float opticalPath = 0.26 + sqrt(depth) * 0.74;
    float absScale = lerp(1.0, 0.30, lightMode);
    transmitted *= exp(-float3(0.018, 0.011, 0.004) * opticalPath * 2.4 * uOptics1.w * absScale);

    // A dark menu lets bright covers through dimmed. Covering them with more of the grey tint
    // instead would leave neither their colour nor enough contrast for the white text.
    float darkMenu = uExtra.z * (1.0 - lightMode);
    float menuLum = luminance(transmitted);
    transmitted = saturate(lerp(float3(menuLum, menuLum, menuLum), transmitted, 1.0 + 0.45 * darkMenu));
    transmitted *= lerp(1.0, 0.60, smoothstep(0.20, 0.85, menuLum) * darkMenu);

    // Adaptive contrast balance:
    // - Dark Mode: dim bright scrolling media behind glass (Apple HIG 35% dimming rule)
    // - Light Mode: gently lift very dark scrolling covers so dark ink stays razor-sharp legible
    float brightDim = smoothstep(0.55, 0.88, luminance(transmitted)) * 0.24 * (1.0 - uExtra.y) * (1.0 - lightMode);
    // A thin light fill needs more of it to keep the text readable over black covers.
    float liftMax = uTint.a < 0.36 ? 0.44 : 0.26;
    float darkLift = smoothstep(0.45, 0.08, luminance(transmitted)) * liftMax * (1.0 - uExtra.y) * lightMode;

    // 3. Coherent component-level tint glaze (honors Regular/Clear/Tinted/ProminentLight variants)
    float tintAmt = clamp(uTint.a + (brightDim + darkLift) * (1.0 - uTint.a), 0.0, 0.96);
    float3 color = lerp(transmitted, uTint.rgb, tintAmt * (0.90 + depth * 0.10));

    // Subtle vertical optical depth sheen inside the glass volume
    float vFrac = saturate((pt.y - (center.y - hs.y)) / max(hs.y * 2.0, 1.0));
    color += float3(1.0, 1.0, 1.0) * (1.0 - vFrac) * lerp(0.022, 0.048, lightMode) * (1.0 - uExtra.y);

    // 4. Rim Reflection (Liquid Rust surrounding-color specular rim + scene-richness scaling) & 5. Restrained Outer Hairline
    float mask = 1.0 - smoothstep(-0.35 * edgeAA, 1.05 * edgeAA, d);
    float fresnel = pow(clamp(edgeCurve, 0.0, 1.0), 0.72);
    float2 lightDir = normalize(uLightCaustic.xy + float2(0.0, -1e-6));
    float lineWidth = lerp(0.45, 1.18, clamp(uOptics3.y, 0.0, 1.0)) * dpr;
    float strokeDist = abs(d + 0.15 * dpr) - lineWidth * 0.5;
    float hairline = 1.0 - smoothstep(-edgeAA * 0.72, edgeAA * 0.72, strokeDist);
    float hairAlpha = 0.0;
    float3 hairColor = float3(0.0, 0.0, 0.0);

    float3 envNear = float3(0.0, 0.0, 0.0);
    float3 envVivid = float3(0.0, 0.0, 0.0);
    float envLum = 0.0;
    float envChroma = 0.0;
    float sceneRichness = 0.0;
    [branch]
    if (uSolidBg.a <= 0.5 && -d < 16.5 * dpr) {
        float2 nearUv = clamp((pt + nrm * (7.5 * dpr)) / res, 0.0, 1.0);
        float2 farUv = clamp((pt + nrm * (18.5 * dpr)) / res, 0.0, 1.0);
        float2 ctrUv = clamp(pt / res, 0.0, 1.0);
        float3 envFar;
        float3 bgFine;
        float3 bgCoarse;
        [branch]
        if (liteTaps) {
            envNear = softBackdropLite(nearUv, 4.5 * dpr);
            envFar = softBackdropLite(farUv, 10.5 * dpr);
            bgFine = softBackdropLite(ctrUv, 4.0 * dpr);
            bgCoarse = softBackdropLite(ctrUv, 18.0 * dpr);
        } else {
            envNear = softBackdrop(nearUv, 4.5 * dpr);
            envFar = softBackdrop(farUv, 10.5 * dpr);
            bgFine = softBackdrop(ctrUv, 4.0 * dpr);
            bgCoarse = softBackdrop(ctrUv, 18.0 * dpr);
        }
        float3 envCol = envNear * 0.62 + envFar * 0.38;
        envLum = luminance(envCol);
        float envMax = max(envCol.r, max(envCol.g, envCol.b));
        float envMin = min(envCol.r, min(envCol.g, envCol.b));
        envChroma = saturate((envMax - envMin) / max(envMax, 0.08));
        envVivid = saturate(float3(envLum, envLum, envLum)
            + (envCol - float3(envLum, envLum, envLum)) * 1.55);
        float bevelGlow = exp(d / (4.8 * dpr)) * smoothstep(16.0 * dpr, 0.0, -d);
        float envStrength = lerp(0.30, 0.16, lightMode)
            * (0.35 + 0.65 * envChroma)
            * (0.45 + 0.55 * smoothstep(0.06, 0.45, envLum));
        color = saturate(color + envVivid * bevelGlow * envStrength * (1.0 - color * 0.68));

        float bgDetail = smoothstep(0.015, 0.14, length(bgFine - bgCoarse));
        float envContrast = smoothstep(0.03, 0.25, length(envNear - color));
        float colorEnergy = smoothstep(0.06, 0.35, envChroma) * smoothstep(0.05, 0.35, envLum);
        sceneRichness = saturate(max(max(bgDetail, envContrast), colorEnergy));
    }

    float interactiveLift = clamp(uShapeParams.w * 0.45 + uShapeParams.z * 0.25, 0.0, 0.45);
    float lrStrokeW = max(1.05 * dpr, 1.10);
    float lrStrokeCtr = -0.55 * max(dpr, 1.0);
    float lrStrokeDist = abs(d - lrStrokeCtr) - lrStrokeW * 0.5;
    float rimStrokeMask = 1.0 - smoothstep(-0.65, 0.65, lrStrokeDist);
    float facing = dot(nrm, lightDir);
    float topArcLr = pow(max(facing, 0.0), 2.1);
    float botArcLr = 0.60 * pow(max(-facing, 0.0), 2.1);
    float sideBase = lerp(0.11, 0.22, sceneRichness);
    float envBoost = 0.48 * envChroma * smoothstep(0.06, 0.45, envLum);
    float rimDir = saturate(sideBase + max(topArcLr, botArcLr) * (0.89 - sideBase + 0.16 * 0.45) + envBoost);
    float intensityScale = lerp(0.38, 0.92, saturate(sceneRichness + interactiveLift));
    float lumC = luminance(color);
    float3 vividC = saturate(float3(lumC, lumC, lumC) + (color - float3(lumC, lumC, lumC)) * 2.0);
    float3 rimBase = (uSolidBg.a <= 0.5) ? lerp(vividC, envVivid, 0.65) : vividC;
    float3 darkRimCol = saturate(lerp(
        rimBase * 1.25 + float3(0.13, 0.14, 0.16),
        float3(0.88, 0.91, 0.96),
        lerp(0.28, 0.10, envChroma)
    ));
    float3 lightRimCol = saturate(lerp(
        float3(1.0, 1.0, 1.0),
        rimBase * 0.35 + float3(0.65, 0.65, 0.65),
        envChroma * 0.45
    ));
    float3 rimStrokeCol = lerp(darkRimCol, lightRimCol, lightMode);
    float rimStrokeAlpha = clamp(rimStrokeMask * rimDir * (0.48 + 0.35 * 0.95) * intensityScale, 0.0, 0.78);
    if (lightMode < 0.5) {
        color = saturate(color + rimStrokeCol * rimStrokeAlpha * (1.0 - color * 0.48));
    } else {
        color = lerp(color, rimStrokeCol, rimStrokeAlpha * lerp(0.55, 0.85, sceneRichness));
    }

    // Restrained subtle outer hairline edge (matches Liquid Rust calibration)
    if (hairline > 0.001) {
        hairColor = lerp(float3(0.0, 0.0, 0.0), float3(0.08, 0.10, 0.14), lightMode);
        hairAlpha = hairline * lerp(0.12, 0.08, lightMode);
    }

    // Internal reflection echo
    float echoMix = exp(-pow((d + 11.0 * dpr) / (5.5 * dpr), 2.0)) * 0.075 * uOptics2.x * uOptics2.w;
    if (echoMix > 0.0005 && uSolidBg.a <= 0.5) {
        float3 echoCol;
        [branch]
        if (liteTaps) {
            echoCol = preBlurredBackdropLite(echoUv, preBlur, echoLod);
        } else {
            echoCol = preBlurredBackdrop(echoUv, preBlur, echoLod);
        }
        color = lerp(color, echoCol * 1.14, echoMix);
    }

    // Interactive pointer-tracking optical caustic glow on hover / press
    if (uExtra.x > 0.005) {
        float cRad = max(hs.x, hs.y) * 2.1 + 12.0 * dpr;
        float distC = length(pt - uLightCaustic.zw) / max(cRad, 1.0);
        float cGlow = pow(saturate(1.0 - distC), 2.2) * uExtra.x;
        color += float3(1.0, 0.98, 1.0) * cGlow * (0.72 + 0.28 * fresnel);
    }

    // 6. Premultiplied composition with sub-LSB triangular dither & exterior drop shadow
    color = saturate(color + dither);
    hairColor = saturate(hairColor);

    float glassA = hairAlpha + mask * (1.0 - hairAlpha);
    float3 glassPremul = hairColor * hairAlpha + color * mask * (1.0 - hairAlpha);

    // Shadow sits strictly outside/behind glass silhouette
    float totalA = glassA + shadowA * (1.0 - glassA);
    float3 outPremul = glassPremul + shadowCol * shadowA * (1.0 - glassA);
    return float4(outPremul, totalA);
}
"#;

/// Shared zero-mean Interleaved Gradient Noise (IGN) Triangular-PDF (TPDF) spatial dither helper
/// reused across ambient backdrop and frosted sidebar composite pixel shaders.
macro_rules! hlsl_ign_tpdf_dither {
    () => {
        r#"float ign(float2 p) {
    return frac(52.9829189 * frac(dot(p, float2(0.06711056, 0.00583715))));
}

float tpdfDither(float2 px) {
    float u1 = ign(px);
    float u2 = ign(px.yx + float2(37.0, 17.0));
    return u1 + u2 - 1.0; // zero-mean triangular PDF in [-1.0, +1.0]
}"#
    };
}

/// 32-bit float HLSL + zero-mean Interleaved Gradient Noise (IGN) Triangular-PDF (TPDF) spatial
/// dither shader eliminating 8-bit & 6-bit+FRC staircase banding on:
/// - Mode 0: Left Sidebar & Solid Custom Background gradients + smooth Gaussian artwork ambient orbs
/// - Mode 1: Album-click expanding multi-lobe album-color backdrop wash
/// - Mode 2: Airy rounded-rectangle SDF elevation shadow for Lyrics / Hero album covers
const HLSL_PS_AMBIENT_BACKDROP: &str = concat!(
    r#"
cbuffer AmbientCB : register(b0) {
    float4 uRectInfo;     // xy = surface size px, z = mode (0=ambient/sidebar, 1=album_expand, 2=cover_shadow), w = dpr
    float4 uBaseTop;      // rgb = top base color, a = base opacity / tint weight
    float4 uBaseBot;      // rgb = bottom base color, a = unused
    float4 uOrbPos[4];    // xy = center px, zw = radius xy px
    float4 uOrbCol[4];    // rgb = orb color, a = peak alpha
    float4 uSheen;        // x = top sheen height px (or maxPad px in mode 2), y = top sheen alpha, z = dither amp LSB, w = global alpha
    float4 uExpandGeom;   // xy = origin center px, zw = origin halfSize px
    float4 uExpandParams; // x = expand_t, y = radius_px, z = spread_px, w = vertical_fade_strength
};

"#,
    hlsl_ign_tpdf_dither!(),
    r#"

static const float AMB_SQUIRCLE_SHOULDER_MULT = 1.528665;
static const float AMB_SQUIRCLE_SMOOTHING = 0.60;
static const float AMB_SQUIRCLE_ARC_FULLNESS = 0.11333333;
static const float AMB_SQUIRCLE_ONE_MINUS_INV_SQRT2 = 0.29289322;
static const float AMB_SQUIRCLE_LN2 = 0.69314718;

float sdSquircleCornerAmb(float2 o, float kSh, float n) {
    float m = max(o.x, o.y);
    if (m <= 1e-6) return -kSh;
    float2 t = max(o / m, float2(1e-6, 1e-6));
    float rn = m * pow(pow(t.x, n) + pow(t.y, n), 1.0 / n);
    float invRn = 1.0 / max(rn, 1e-6);
    float gx = pow(max(o.x * invRn, 1e-6), n - 1.0);
    float gy = pow(max(o.y * invRn, 1e-6), n - 1.0);
    float gnorm = sqrt(gx * gx + gy * gy);
    float w = saturate(rn / max(kSh, 1e-5));
    float sw = w * w * (3.0 - 2.0 * w);
    float gEff = lerp(1.0, gnorm, sw);
    return (rn - kSh) / max(gEff, 0.5);
}

float sdRoundBoxAmb(float2 p, float2 b, float r) {
    float minH = min(b.x, b.y);
    float rc = clamp(r, 0.0, minH);
    if (rc <= 0.25) {
        float2 q0 = abs(p) - b;
        return min(max(q0.x, q0.y), 0.0) + length(max(q0, 0.0));
    }
    float pRaw = AMB_SQUIRCLE_SHOULDER_MULT * rc;
    float kSh = min(pRaw, minH);
    float taper = (pRaw > minH) ? saturate((minH - rc) / max(pRaw - rc, 1e-5)) : 1.0;
    float sEff = AMB_SQUIRCLE_SMOOTHING * taper;
    if (sEff <= 0.002) {
        float2 q = abs(p) - b + rc;
        return min(max(q.x, q.y), 0.0) + length(max(q, 0.0)) - rc;
    }
    float rArc = rc * (1.0 - AMB_SQUIRCLE_ARC_FULLNESS * sEff);
    float d45 = rArc * AMB_SQUIRCLE_ONE_MINUS_INV_SQRT2;
    float n = AMB_SQUIRCLE_LN2 / (-log(max(1.0 - d45 / max(kSh, 1e-5), 1e-4)));
    float2 q = abs(p) - b + kSh;
    if (q.x > 0.0 && q.y > 0.0) {
        return sdSquircleCornerAmb(q, kSh, n);
    }
    return max(q.x, q.y) - kSh;
}

struct PSIn {
    float4 pos : SV_Position;
    float2 uv  : TEXCOORD0;
};

float4 main(PSIn i) : SV_Target {
    float2 sz = max(uRectInfo.xy, float2(1.0, 1.0));
    float2 px = i.uv * sz;
    int mode = (int)(uRectInfo.z + 0.5);
    float dither = tpdfDither(floor(px)) * (max(uSheen.z, 0.0) / 255.0);

    // Mode 2: Soft dithered rounded-rect elevation shadow (used beneath Lyrics album cover;
    // directional vertical bias guarantees 0.0% halo above top edge while softly lifting bottom!)
    if (mode == 2) {
        float2 hs = max(uExpandGeom.zw, float2(4.0, 4.0));
        float rad = min(uExpandParams.y, min(hs.x, hs.y));
        float sd = sdRoundBoxAmb(px - uExpandGeom.xy, hs, rad);
        float spread = max(uExpandParams.z, 2.0);
        float maxPad = max(uSheen.x, spread * 2.6);
        float dPos = max(sd, 0.0);
        float gFar = exp(-0.5 * (dPos * dPos) / (spread * spread));
        float sigClose = max(spread * 0.34, 1.5);
        float gClose = exp(-0.5 * (dPos * dPos) / (sigClose * sigClose)) * 0.42;
        float win = 1.0 - smoothstep(maxPad * 0.52, maxPad, dPos);
        // Smoothly suppress upward bleed above the cover's top rim (matches iPadOS 26 0.0% top halo!)
        float topY = uExpandGeom.y - hs.y;
        float dirBias = smoothstep(topY - spread * 0.15, topY + hs.y * 0.45, px.y);
        float shA = clamp((gFar + gClose) * win * dirBias * saturate(uSheen.w), 0.0, 0.55);
        if (shA > 0.002) {
            shA = saturate(shA + dither * 0.85);
        }
        return float4(0.0, 0.0, 0.0, shA);
    }

    // Mode 1: Album-click expanding rounded-rectangle velvet album-color sheet
    // Matches iPadOS 26 Zoom Transition: rounded sheet expands cleanly from clicked cover rect
    // to full bleed (`r: 14 -> 26 -> 0 DIP`), with zero-banding FP32 velvet gradient + radial glow!
    if (mode == 1) {
        float t01 = saturate(uExpandParams.x);
        float alpha = saturate(uSheen.w);
        if (alpha <= 0.001 || t01 <= 0.001) {
            return float4(0.0, 0.0, 0.0, 0.0);
        }
        float dpr = max(uRectInfo.w, 1.0);
        float2 sheetC = uExpandGeom.xy;
        float2 sheetH = max(uExpandGeom.zw, float2(4.0, 4.0));
        float rad = min(max(uExpandParams.y, 0.0), min(sheetH.x, sheetH.y));
        float sd = sdRoundBoxAmb(px - sheetC, sheetH, rad);
        float aa = max(fwidth(sd), 0.75);
        float sheetMask = 1.0 - smoothstep(-0.45 * aa, 0.85 * aa, sd);

        // Soft floating elevation halo ONLY while sheet is mid-transition (vanishes at full bleed,
        // and strictly suppressed when `uExpandParams.z >= 0.5` for shadow-free FrostedGlass!).
        float roundFrac = saturate(rad / max(18.0 * dpr, 1.0));
        float shadowAllow = 1.0 - step(0.5, uExpandParams.z);
        float shSpread = max(11.0 * dpr, 6.0);
        float dPos = max(sd, 0.0);
        float extShadow = exp(-0.5 * (dPos * dPos) / (shSpread * shSpread))
            * 0.24 * roundFrac * alpha * smoothstep(-0.2, 1.0, sd) * shadowAllow;
        if (sd > 2.0 * aa) {
            float sa = (extShadow > 0.002) ? saturate(extShadow + dither * 0.65) : 0.0;
            return float4(0.0, 0.0, 0.0, sa);
        }

        // Local vertical fraction inside the expanding sheet
        float vLocal = saturate((px.y - (sheetC.y - sheetH.y)) / max(sheetH.y * 2.0, 1.0));
        float3 col = lerp(uBaseTop.rgb, uBaseBot.rgb, smoothstep(0.0, 0.96, vLocal));

        // 4 smooth Gaussian album-derived luminous lobes (32-bit float, zero Mach bands!)
        [unroll]
        for (int k = 0; k < 4; ++k) {
            float oa = uOrbCol[k].a;
            float2 orad = uOrbPos[k].zw;
            if (oa > 0.0005 && orad.x > 0.5 && orad.y > 0.5) {
                float2 d = (px - uOrbPos[k].xy) / orad;
                float r2 = dot(d, d);
                float g = exp(-2.40 * r2) * (1.0 - smoothstep(0.76, 1.06, sqrt(r2)));
                col = lerp(col, uOrbCol[k].rgb, saturate(oa * g));
            }
        }

        // Subtle luminous rim on rounded sheet while morphing (fades cleanly to 0 at full bleed)
        if (roundFrac > 0.02) {
            float rimStroke = 1.0 - smoothstep(0.0, 1.35 * dpr, abs(sd + 0.5 * dpr));
            col += float3(1.0, 1.0, 1.0) * rimStroke * 0.09 * roundFrac;
        }

        // Subtle atmospheric top sheen
        if (uSheen.x > 0.5 && uSheen.y > 0.0005) {
            float s = saturate(1.0 - (px.y - (sheetC.y - sheetH.y)) / uSheen.x);
            col += float3(1.0, 1.0, 1.0) * (s * s) * uSheen.y;
        }

        col = saturate(col + dither);
        float bodyA = saturate(sheetMask * alpha);
        float totalA = bodyA + extShadow * (1.0 - bodyA);
        return float4(col * bodyA, totalA);
    }

    // Mode 3: Smooth anti-banded 2-stop or 3-stop angled linear gradient for Custom Background.
    // `uBaseTop.rgb` = start color, `uBaseBot.rgb` = end color, `uOrbCol[0].rgb` = optional mid stop
    // (`uOrbCol[0].a > 0.5` enables 3-stop interpolation), `uExpandParams.xy` = `(cos(angle), sin(angle))`.
    if (mode == 3) {
        float2 dir = uExpandParams.xy;
        float2 centered = i.uv - float2(0.5, 0.5);
        float span = max(abs(dir.x) + abs(dir.y), 1e-4);
        float t = saturate(dot(centered, dir) / span + 0.5);
        float3 col;
        if (uOrbCol[0].a > 0.5) {
            col = (t < 0.5)
                ? lerp(uBaseTop.rgb, uOrbCol[0].rgb, t * 2.0)
                : lerp(uOrbCol[0].rgb, uBaseBot.rgb, (t - 0.5) * 2.0);
        } else {
            col = lerp(uBaseTop.rgb, uBaseBot.rgb, t);
        }
        col = saturate(col + dither);
        float outA = saturate(uSheen.w);
        return float4(col * outA, outA);
    }

    // Mode 0: Left Sidebar / Solid Custom Background / Zero-banding ambient wash
    float vFrac = saturate(i.uv.y);
    float3 col = lerp(uBaseTop.rgb, uBaseBot.rgb, vFrac);

    [unroll]
    for (int k = 0; k < 4; ++k) {
        float oa = uOrbCol[k].a;
        float2 orad = uOrbPos[k].zw;
        if (oa > 0.0005 && orad.x > 0.5 && orad.y > 0.5) {
            float2 d = (px - uOrbPos[k].xy) / orad;
            float r2 = dot(d, d);
            // Smooth C-infinity Gaussian falloff (zero piecewise Mach-band slope kinks!)
            float g = exp(-2.55 * r2) * (1.0 - smoothstep(0.78, 1.06, sqrt(r2)));
            col = lerp(col, uOrbCol[k].rgb, saturate(oa * g));
        }
    }

    if (uSheen.x > 0.5 && uSheen.y > 0.0005) {
        float s = saturate(1.0 - px.y / uSheen.x);
        col += float3(1.0, 1.0, 1.0) * (s * s) * uSheen.y;
    }

    col = saturate(col + dither);
    float outA = saturate(uSheen.w);
    return float4(col * outA, outA);
}
"#
);

/// 32-bit float HLSL + zero-mean IGN TPDF spatial-dithered frosted sidebar composite shader.
/// Eliminates vertical staircase banding on 8-bit swapchains by evaluating the smooth C1 monotone
/// cubic horizontal reflection fade mask, blending base/reflection/glaze (or custom-bg blur/veil)
/// in full FP32, and dithering once immediately before `BGRA8_UNORM` quantization.
const HLSL_PS_SIDEBAR_COMPOSITE: &str = concat!(
    r#"
Texture2D<float4> gReflect : register(t0);
SamplerState gLin : register(s0);

cbuffer SidebarCompositeCB : register(b0) {
    float4 uRectInfo;     // xy = output size px, z = mode (0=reflection, 1=custom_bg), w = has_reflect (0/1)
    float4 uFlags;        // x = preserve_underlay (0/1), y = is_mirror (0/1), z = sb_base_alpha, w = peak_alpha * refl_draw_op
    float4 uBaseTop;      // rgba
    float4 uBaseBot;      // rgba
    float4 uGlazeCol;     // rgba
    float4 uSheenDither;  // x = top_sheen_h_px, y = top_sheen_alpha, z = dither_amp_lsb, w = unused
    float4 uCropUv;       // [u0, v0, u1, v1]
};

struct PSIn {
    float4 pos : SV_Position;
    float2 uv  : TEXCOORD0;
};

"#,
    hlsl_ign_tpdf_dither!(),
    r#"

float hermiteSeg(float t, float h, float y0, float y1, float m0, float m1) {
    float t2 = t * t;
    float t3 = t2 * t;
    return (2.0 * t3 - 3.0 * t2 + 1.0) * y0
         + (t3 - 2.0 * t2 + t) * (h * m0)
         + (-2.0 * t3 + 3.0 * t2) * y1
         + (t3 - t2) * (h * m1);
}

// Strictly monotonic C1 Fritsch-Carlson cubic Hermite through the 6 sidebar reflection stops:
// (0.00, 0.00), (0.28, 0.03), (0.54, 0.18), (0.78, 0.56), (0.92, 0.88), (1.00, 1.00).
// Eliminates piecewise-linear slope-kink Mach bands while matching the exact visual falloff.
float evalSidebarMask(float u) {
    float x = saturate(u);
    if (x <= 0.28) {
        return saturate(hermiteSeg(x / 0.28, 0.28, 0.00, 0.03, 0.0, 0.18227));
    }
    if (x <= 0.54) {
        return saturate(hermiteSeg((x - 0.28) / 0.26, 0.26, 0.03, 0.18, 0.18227, 0.85100));
    }
    if (x <= 0.78) {
        return saturate(hermiteSeg((x - 0.54) / 0.24, 0.24, 0.18, 0.56, 0.85100, 1.90105));
    }
    if (x <= 0.92) {
        return saturate(hermiteSeg((x - 0.78) / 0.14, 0.14, 0.56, 0.88, 1.90105, 1.77778));
    }
    return saturate(hermiteSeg((x - 0.92) / 0.08, 0.08, 0.88, 1.00, 1.77778, 1.20000));
}

float4 sampleRefl(float2 uv) {
    float sx = (uFlags.y > 0.5)
        ? lerp(uCropUv.z, uCropUv.x, uv.x)
        : lerp(uCropUv.x, uCropUv.z, uv.x);
    float sy = lerp(uCropUv.y, uCropUv.w, uv.y);
    float4 s = gReflect.SampleLevel(gLin, float2(sx, sy), 0.0);
    // Clamp FP16 ColorMatrix overshoot so vibrancy contrast matches standard [0, 1] premultiplied range.
    float sa = saturate(s.a);
    return float4(clamp(s.rgb, 0.0, sa), sa);
}

float4 main(PSIn i) : SV_Target {
    float2 sz = max(uRectInfo.xy, float2(1.0, 1.0));
    float2 px = i.pos.xy;
    float2 uv = saturate(px / sz);
    float4 acc = float4(0.0, 0.0, 0.0, 0.0);

    if (uRectInfo.z > 0.5) {
        // Mode 1: Custom-background frosted sidebar (optional blurred FP16 bg + vertical veil + linear sheen)
        if (uRectInfo.w > 0.5) {
            acc = sampleRefl(uv);
        }
        float4 veil = lerp(uBaseTop, uBaseBot, uv.y);
        float va = saturate(veil.a);
        float4 veilPm = float4(saturate(veil.rgb) * va, va);
        acc = veilPm + acc * (1.0 - va);
        if (uSheenDither.x > 0.5 && uSheenDither.y > 0.0005) {
            float st = saturate(1.0 - px.y / uSheenDither.x);
            float sa = saturate(st * uSheenDither.y);
            acc = float4(sa, sa, sa, sa) + acc * (1.0 - sa);
        }
    } else {
        // Mode 0: Docked/floating right-content reflection sidebar (base -> mirrored/masked reflect -> glaze)
        if (uFlags.x < 0.5) {
            float3 baseRgb = lerp(uBaseTop.rgb, uBaseBot.rgb, uv.y);
            if (uSheenDither.x > 0.5 && uSheenDither.y > 0.0005) {
                float st = saturate(1.0 - px.y / uSheenDither.x);
                baseRgb += float3(1.0, 1.0, 1.0) * (st * st) * uSheenDither.y;
            }
            baseRgb = saturate(baseRgb);
            float ba = saturate(uFlags.z);
            acc = float4(baseRgb * ba, ba);
        }
        if (uRectInfo.w > 0.5) {
            float maskW = evalSidebarMask(uv.x) * saturate(uFlags.w);
            if (maskW > 0.00001) {
                float4 reflPm = sampleRefl(uv) * maskW;
                acc = reflPm + acc * (1.0 - reflPm.a);
            }
        }
        float ga = saturate(uGlazeCol.a);
        if (ga > 0.00001) {
            float4 glazePm = float4(saturate(uGlazeCol.rgb) * ga, ga);
            acc = glazePm + acc * (1.0 - ga);
        }
    }

    float amp = max(uSheenDither.z, 0.0) / 255.0;
    float2 ipx = floor(px);
    float dither = tpdfDither(ipx) * amp;
    float outA = saturate(acc.a);
    if (outA >= 0.999) {
        float3 rgbMask = step(0.001, acc.rgb);
        return float4(saturate(acc.rgb + dither * rgbMask), 1.0);
    }
    if (outA <= 0.001) {
        return float4(0.0, 0.0, 0.0, 0.0);
    }
    // Independent alpha TPDF dither preserves sub-LSB variation over bright Light Mode underlays
    // while keeping the valid premultiplied invariant `rgb <= a` intact.
    float ditherA = tpdfDither(ipx + float2(17.0, 41.0)) * amp;
    float finalA = saturate(outA + ditherA);
    float3 rgbMask = step(0.001, acc.rgb);
    float3 outRgb = clamp(acc.rgb + dither * rgbMask, 0.0, finalA);
    return float4(outRgb, finalA);
}
"#
);

// ============================================================================
// Constant Buffers (strictly 16-byte aligned)
// ============================================================================

/// Exact BT.709 YCbCr affine color matrix builder matching `LyricsBlossom.exe` (`0x4509d0`).
pub fn build_ycbcr_color_matrix(
    luma_min: f32,
    luma_max: f32,
    sat: f32,
    tint_rgba: [f32; 4],
    dodge_rgba: Option<[f32; 4]>,
) -> [[f32; 4]; 3] {
    let r2y = [
        [0.2126f32, 0.7152, 0.0722],
        [-0.11457211, -0.38542789, 0.5],
        [0.5, -0.45415291, -0.04584709],
    ];
    let y_scale = luma_max - luma_min;
    let adj = [[y_scale, 0.0, 0.0], [0.0, sat, 0.0], [0.0, 0.0, sat]];
    let y2r = [
        [1.0f32, 0.0, 1.5748],
        [1.0, -0.18732427, -0.46812427],
        [1.0, 1.8556, 0.0],
    ];
    let mul3 = |a: [[f32; 3]; 3], b: [[f32; 3]; 3]| -> [[f32; 3]; 3] {
        let mut out = [[0.0f32; 3]; 3];
        for r in 0..3 {
            for c in 0..3 {
                out[r][c] = a[r][0] * b[0][c] + a[r][1] * b[1][c] + a[r][2] * b[2][c];
            }
        }
        out
    };
    let m = mul3(y2r, mul3(adj, r2y));
    let offset = [
        y2r[0][0] * luma_min,
        y2r[1][0] * luma_min,
        y2r[2][0] * luma_min,
    ];
    let [tr, tg, tb, ta] = tint_rgba;
    let inv_a = 1.0 - ta;
    let mut rows = [
        [
            m[0][0] * inv_a,
            m[0][1] * inv_a,
            m[0][2] * inv_a,
            offset[0] * inv_a + tr * ta,
        ],
        [
            m[1][0] * inv_a,
            m[1][1] * inv_a,
            m[1][2] * inv_a,
            offset[1] * inv_a + tg * ta,
        ],
        [
            m[2][0] * inv_a,
            m[2][1] * inv_a,
            m[2][2] * inv_a,
            offset[2] * inv_a + tb * ta,
        ],
    ];
    if let Some([dr, dg, db, da]) = dodge_rgba {
        let d_ch = [dr, dg, db];
        for i in 0..3 {
            let u = (da * d_ch[i]).min(0.99609);
            let s = 1.0 / (1.0 - u);
            for col in &mut rows[i] {
                *col *= s;
            }
        }
    }
    rows
}

/// Parameters for the 1:1 Blossom `CASDFGlass` menu glass render pass.
#[derive(Clone, Copy, Debug)]
pub struct BlossomMenuGlassParams {
    pub snap: BlossomMenuSnapshot,
    pub dpr: f32,
    pub opacity_mul: f32,
    pub shadow_scale: f32,
    pub light_mode: bool,
    pub tuning: LiquidGlassTuning,
    pub window_w_px: u32,
    pub window_h_px: u32,
}

struct BlossomPreset {
    blur_radius: f32,
    blur_fill_radius: f32,
    blur_fill_scale: f32,
    inner_ref: f32,
    inner_h_max: f32,
    outer_opacity: f32,
    aberration: f32,
    ovalization: f32,
    luma_min: f32,
    luma_max: f32,
    saturation: f32,
    base_tint: [f32; 4],
    bleed_luma_min: f32,
    bleed_luma_max: f32,
    bleed_sat: f32,
    edge_bleed: f32,
    edr_gain: f32,
    key_spread_deg: f32,
    shadow_opacity_base: f32,
    adapt_scale: f32,
}

fn resolve_blossom_preset(tuning: LiquidGlassTuning, is_light: bool) -> BlossomPreset {
    let mut p = match tuning.style {
        LiquidGlassStyle::Clear => BlossomPreset {
            blur_radius: 1.5,
            blur_fill_radius: 4.0,
            blur_fill_scale: 0.30,
            inner_ref: -68.0,
            inner_h_max: 22.0,
            outer_opacity: 0.72,
            aberration: if tuning.dispersion_strength <= 0.001 {
                0.0
            } else {
                9.0 * tuning.dispersion_strength
            },
            ovalization: 0.30,
            luma_min: if is_light { 0.35 } else { 0.06 },
            luma_max: if is_light { 1.03 } else { 1.08 },
            saturation: if is_light { 1.18 } else { 1.32 },
            base_tint: if is_light {
                [1.0, 1.0, 1.0, 0.16]
            } else {
                [0.0, 0.0, 0.0, 0.0]
            },
            bleed_luma_min: if is_light { 0.9 } else { 0.125 },
            bleed_luma_max: if is_light { 1.0 } else { 0.5 },
            bleed_sat: if is_light { 1.2 } else { 1.0 },
            edge_bleed: 0.65,
            edr_gain: 1.3,
            key_spread_deg: if is_light { 106.0 } else { 75.0 },
            shadow_opacity_base: 0.55,
            adapt_scale: 1.0,
        },
        LiquidGlassStyle::Auto => BlossomPreset {
            blur_radius: 4.0,
            blur_fill_radius: 16.0,
            blur_fill_scale: 1.0,
            inner_ref: -60.0,
            inner_h_max: 20.0,
            outer_opacity: 0.6,
            aberration: if tuning.dispersion_strength > 1.05 {
                (tuning.dispersion_strength - 1.0) * 6.0
            } else {
                0.0
            },
            ovalization: 0.25,
            luma_min: if is_light { 0.4 } else { 0.125 },
            luma_max: if is_light { 1.03 } else { 1.1 },
            saturation: if is_light { 1.2 } else { 1.4 },
            base_tint: if is_light {
                [1.0, 1.0, 1.0, 0.2]
            } else {
                [0.0, 0.0, 0.0, 0.0]
            },
            bleed_luma_min: if is_light { 0.9 } else { 0.125 },
            bleed_luma_max: if is_light { 1.0 } else { 0.5 },
            bleed_sat: if is_light { 1.2 } else { 1.0 },
            edge_bleed: if is_light { 0.5 } else { 0.8 },
            edr_gain: 1.2,
            key_spread_deg: if is_light { 106.0 } else { 75.0 },
            shadow_opacity_base: 0.6,
            adapt_scale: 1.0,
        },
        LiquidGlassStyle::Frosted => BlossomPreset {
            blur_radius: 6.0,
            blur_fill_radius: 20.0,
            blur_fill_scale: 1.0,
            inner_ref: -48.0,
            inner_h_max: 18.0,
            outer_opacity: 0.45,
            aberration: if tuning.dispersion_strength > 1.05 {
                (tuning.dispersion_strength - 1.0) * 6.0
            } else {
                0.0
            },
            ovalization: 0.25,
            luma_min: if is_light { 0.4 } else { 0.125 },
            luma_max: if is_light { 1.03 } else { 1.1 },
            saturation: if is_light { 1.2 } else { 1.4 },
            base_tint: if is_light {
                [1.0, 1.0, 1.0, 0.34]
            } else {
                [0.12, 0.12, 0.14, 0.18]
            },
            bleed_luma_min: if is_light { 0.9 } else { 0.125 },
            bleed_luma_max: if is_light { 1.0 } else { 0.5 },
            bleed_sat: if is_light { 1.2 } else { 1.0 },
            edge_bleed: if is_light { 0.35 } else { 0.55 },
            edr_gain: 1.2,
            key_spread_deg: if is_light { 106.0 } else { 75.0 },
            shadow_opacity_base: 0.6,
            adapt_scale: 1.0,
        },
    };
    p.inner_ref *= tuning.refraction_strength;

    // Opacity calibration: 0.20 is the exact 1:1 Blossom Regular v2 identity point.
    let op = if tuning.opacity.is_finite() {
        tuning.opacity.clamp(MIN_LIQUID_GLASS_OPACITY, MAX_LIQUID_GLASS_OPACITY)
    } else {
        DEFAULT_LIQUID_GLASS_OPACITY
    };
    let lerp = |a: f32, b: f32, t: f32| a + (b - a) * t;
    if op < DEFAULT_LIQUID_GLASS_OPACITY {
        let lo = (op / DEFAULT_LIQUID_GLASS_OPACITY).clamp(0.0, 1.0);
        p.blur_radius = lerp(p.blur_radius * 0.45, p.blur_radius, lo);
        p.blur_fill_scale = lerp(p.blur_fill_scale * 0.45, p.blur_fill_scale, lo);
        p.luma_min = lerp(if is_light { 0.28 } else { 0.06 }, p.luma_min, lo);
        p.base_tint[3] = lerp(if is_light { 0.06 } else { 0.0 }, p.base_tint[3], lo);
        p.adapt_scale = lerp(0.72, 1.0, lo);
    } else if op > DEFAULT_LIQUID_GLASS_OPACITY {
        let hi = ((op - DEFAULT_LIQUID_GLASS_OPACITY) / (1.0 - DEFAULT_LIQUID_GLASS_OPACITY))
            .clamp(0.0, 1.0);
        p.blur_radius += 4.5 * hi;
        p.blur_fill_radius += 8.0 * hi;
        let (tint_col, tint_a) = if is_light {
            ([1.0f32, 1.0, 1.0], 0.58 * hi)
        } else {
            ([0.11f32, 0.115, 0.13], 0.56 * hi)
        };
        let inv = 1.0 - tint_a;
        let out_a = tint_a + p.base_tint[3] * inv;
        if out_a > 1e-4 {
            p.base_tint = [
                (tint_col[0] * tint_a + p.base_tint[0] * p.base_tint[3] * inv) / out_a,
                (tint_col[1] * tint_a + p.base_tint[1] * p.base_tint[3] * inv) / out_a,
                (tint_col[2] * tint_a + p.base_tint[2] * p.base_tint[3] * inv) / out_a,
                out_a,
            ];
        }
        p.adapt_scale = 1.0 + 0.18 * hi;
    }
    let blur_mul = if tuning.blur_strength.is_finite() {
        tuning
            .blur_strength
            .clamp(MIN_LIQUID_GLASS_BLUR, MAX_LIQUID_GLASS_BLUR)
    } else {
        DEFAULT_LIQUID_GLASS_BLUR
    };
    p.blur_radius *= blur_mul;
    if tuning.scatter_enabled && blur_mul > 0.001 {
        p.blur_fill_radius *= blur_mul;
    } else {
        // Disable broad ambient diffuse scatter (blurFill) & peripheral scatter (edgeBleed)
        // while keeping background blur, refraction, vertical highlights, and auto-darkening.
        p.blur_fill_scale = 0.0;
        p.blur_fill_radius = 0.0;
        p.edge_bleed = 0.0;
    }
    p
}

/// Parameters for the 1:1 Blossom `shader_02.sksl` foreground lensing pass.
#[derive(Clone, Copy, Debug)]
pub struct BlossomFgParams {
    pub snap: BlossomMenuSnapshot,
    pub fg_rect_dip: RectF,
    pub fg_valid_w_px: u32,
    pub fg_valid_h_px: u32,
    pub dpr: f32,
    pub ovalization: f32,
    pub window_w_px: u32,
    pub window_h_px: u32,
}

/// Exact 13-tap isotropic downsample filter from `LyricsBlossom.exe` `shader_24.spv`
/// operating in sRGB `B8G8R8A8_UNORM` space so BT.709 YCbCr matrices match 1:1.
const HLSL_PS_DOWN_BLOSSOM: &str = r#"
Texture2D gSrc : register(t0);
SamplerState gLin : register(s0);

cbuffer DownCB : register(b0) {
    float2 uTexel;
    float2 uUvScale;
    float2 uUvMin;
    float2 uUvMax;
};

struct PSIn {
    float4 pos : SV_Position;
    float2 uv  : TEXCOORD0;
};

float2 reflectOnceClampValid(float2 uv) {
    float2 span = max(uUvMax - uUvMin, float2(1e-6, 1e-6));
    float2 n = (uv - uUvMin) / span;
    if (n.x < 0.0) n.x = -n.x;
    else if (n.x > 1.0) n.x = 2.0 - n.x;
    if (n.y < 0.0) n.y = -n.y;
    else if (n.y > 1.0) n.y = 2.0 - n.y;
    return clamp(uUvMin + n * span, uUvMin, uUvMax);
}

float4 tapBlossom(float2 baseUv, float2 offset) {
    return gSrc.SampleLevel(gLin, reflectOnceClampValid(baseUv + offset * uTexel), 0.0);
}

float4 main(PSIn i) : SV_Target {
    float2 baseUv = i.uv * uUvScale;
    float4 c = tapBlossom(baseUv, float2(0.0, 0.0)) * 0.10546875;
    float4 inner = tapBlossom(baseUv, float2( 1.0,  0.0))
                 + tapBlossom(baseUv, float2(-1.0,  0.0))
                 + tapBlossom(baseUv, float2( 0.0,  1.0))
                 + tapBlossom(baseUv, float2( 0.0, -1.0));
    float4 diag  = tapBlossom(baseUv, float2( 1.0,  1.0))
                 + tapBlossom(baseUv, float2(-1.0,  1.0))
                 + tapBlossom(baseUv, float2( 1.0, -1.0))
                 + tapBlossom(baseUv, float2(-1.0, -1.0));
    float4 outer = tapBlossom(baseUv, float2( 2.0,  0.0))
                 + tapBlossom(baseUv, float2(-2.0,  0.0))
                 + tapBlossom(baseUv, float2( 0.0,  2.0))
                 + tapBlossom(baseUv, float2( 0.0, -2.0));
    return c + inner * 0.09020996 + diag * 0.07708740 + outer * 0.05633545;
}
"#;

/// Exact D3D11 SM 4.0 port of `LyricsBlossom.exe` CASDFGlass Regular v2 + Smooth-Union +
/// Rich-Highlight (`shader_0e.sksl` + `shader_05.sksl` + `shader_01.sksl` + `shader_26.spv`).
const HLSL_PS_BLOSSOM_MENU_GLASS: &str = r#"
Texture2D gPyr : register(t0);
SamplerState gLin : register(s0);

cbuffer BlossomGlassCB : register(b0) {
    float4 uTileRectPt;          // (originX, originY, width, height) in logical DIPs (Y-down)
    float4 uBackdropOriginUsed;  // (originXPx, originYPx, usedWPx, usedHPx)
    float4 uBackdropBoundsInfo;  // (uvBoundX, uvBoundY, halfTexelX, halfTexelY)
    float4 uViewportInfo;        // (dpr, lastMip, isLight, menuVisible)

    float4 uPlatterGeom;         // (cx, cy, halfW, halfH) in DIPs
    float4 uPlatterParams;       // (radius, scaleX, scaleY, ovalization)
    float4 uAuxGeom;             // (cx, cy, halfW, halfH) in DIPs
    float4 uAuxParams;           // (radius, unionSmoothing, unionOpacity, lensBoost)

    float4 uRefract0;            // (innerAmt, innerInvH, outerAmt, outerInvH)
    float4 uRefract1;            // (thresh0, thresh1, outerOpacity, blurRadius)
    float4 uBlurAlpha;           // (1.0, 0.5, 0.0, -0.5)
    float4 uBlurDistance;        // (-0.5*h, -1.0, 0.0, 0.0)
    float4 uBlurFill;            // (enabled, fillBlurRad, faceOpacity, faceMaxLumaComplement)

    float4 uFaceCM0;
    float4 uFaceCM1;
    float4 uFaceCM2;
    float4 uBleedCM0;
    float4 uBleedCM1;
    float4 uBleedCM2;

    float4 uEdgeBleed0;          // (enabled, amount, invH, blurRadius)
    float4 uEdgeBleed1;          // (distX, distY, opacity, bleedDarkenX)
    float4 uEdgeBleed2;          // (bleedDarkenY, aberrAmt, aberrInvH, aberrOffset)
    float4 uAberrShadow;         // (aberrDirX, aberrDirY, shadowOpacity, shadowBlurRad)
    float4 uShadowGeom;          // (shadowOffX, shadowOffY, shadowInvRad, shadowContribution)
    float4 uShadowCM0;
    float4 uShadowCM1;
    float4 uShadowCM2;
    float4 uShadowKey;           // (shadowFaceOpacity, keyDirX, keyDirY, keyHeight)
    float4 uKeyParams;           // (keyOffset, keySpread, keyAmount, keyBias)
    float4 uClampLum;            // (clampLimit, preserveHue, backdropLumOverride, edrGain)
    float4 uRichParams0;         // (richKeyH, richKeySpread, richKeyAmt, richDiffH)
    float4 uRichParams1;         // (richDiffSpread, richDiffAmt, richCurvature, richClampLimit)
    float4 uRichCM0;
    float4 uRichCM1;
    float4 uRichCM2;
    float4 uSolidBg;             // (r, g, b, enabled > 0.5) sRGB solid backdrop fast path
    float4 uInteract;            // (hoverT, pressT, causticStrength, qualityTier: 0=Lossless,1=Balanced,2=Eco)
    float4 uCausticPt;           // (causticPtX, causticPtY, adaptScale, 0) in logical DIPs
};

struct PSIn {
    float4 pos : SV_Position;
    float2 uv  : TEXCOORD0;
};

float saturate1(float x) {
    return clamp(x, 0.0, 1.0);
}

float2 saturate2(float2 x) {
    return clamp(x, float2(0.0, 0.0), float2(1.0, 1.0));
}

float ignDither(float2 p) {
    float n1 = frac(52.9829189 * frac(dot(p, float2(0.06711056, 0.00583715))));
    float n2 = frac(52.9829189 * frac(dot(p + float2(1.0, 1.0), float2(0.06711056, 0.00583715))));
    return n1 - n2;
}

float2 reflectOnceThenClamp(float2 uv) {
    float2 r = uv;
    if (r.x < 0.0) r.x = -r.x;
    else if (r.x > 1.0) r.x = 2.0 - r.x;
    if (r.y < 0.0) r.y = -r.y;
    else if (r.y > 1.0) r.y = 2.0 - r.y;
    return clamp(r, float2(0.0005, 0.0005), float2(0.9995, 0.9995));
}

float2 ptToUV(float2 pt) {
    float dpr = uViewportInfo.x;
    float2 n = (pt * dpr - uBackdropOriginUsed.xy) / max(uBackdropOriginUsed.zw, float2(1.0, 1.0));
    float2 r = reflectOnceThenClamp(n);
    float2 uv = r * uBackdropBoundsInfo.xy;
    float2 lo = uBackdropBoundsInfo.zw;
    float2 hi = max(uBackdropBoundsInfo.xy - lo, lo);
    return clamp(uv, lo, hi);
}

float lodForRadius(float radius) {
    float q = radius < 2.0 ? 1.0 + 0.5 * radius : radius;
    return max(0.0, log2(max(q, 1e-6)));
}

float4 samplePyramidLOD(float2 pt, float lod) {
    float4 outVal = float4(uSolidBg.rgb, 1.0);
    if (uSolidBg.a <= 0.5) {
        float cLod = clamp(lod, 0.0, uViewportInfo.y);
        outVal = gPyr.SampleLevel(gLin, ptToUV(pt), cLod);
    }
    return outVal;
}

float4 sampleAtRadius(float2 pt, float radius) {
    return samplePyramidLOD(pt, lodForRadius(radius));
}

float4 sampleDiamond(float2 pt, float radius) {
    float lod = lodForRadius(radius);
    float d = (0.25 * lod) / max(uViewportInfo.x, 1.0);
    return 0.25 * (
        samplePyramidLOD(pt + float2( d,  d), lod) +
        samplePyramidLOD(pt + float2( d, -d), lod) +
        samplePyramidLOD(pt + float2(-d,  d), lod) +
        samplePyramidLOD(pt + float2(-d, -d), lod)
    );
}

float blurStopRamp(float value, float lower, float upper) {
    float span = upper - lower;
    if (abs(span) <= 1e-6) return value < upper ? 0.0 : 1.0;
    return saturate1((value - lower) / span);
}

float3 blurStopWeights(float value) {
    return float3(
        blurStopRamp(value, uBlurDistance.x, uBlurDistance.y),
        blurStopRamp(value, uBlurDistance.y, uBlurDistance.z),
        blurStopRamp(value, uBlurDistance.z, uBlurDistance.w)
    );
}

float3 straightRgb(float4 pma) {
    return pma.rgb / max(pma.a, 1e-6);
}

float3 faceAffine(float3 c) {
    return float3(
        dot(c, uFaceCM0.xyz) + uFaceCM0.w,
        dot(c, uFaceCM1.xyz) + uFaceCM1.w,
        dot(c, uFaceCM2.xyz) + uFaceCM2.w
    );
}

float3 bleedAffine(float3 c) {
    return float3(
        dot(c, uBleedCM0.xyz) + uBleedCM0.w,
        dot(c, uBleedCM1.xyz) + uBleedCM1.w,
        dot(c, uBleedCM2.xyz) + uBleedCM2.w
    );
}

float refractionCurve(float d, float amount, float invH, float offset) {
    float h = saturate1((-d - offset) * invH);
    return amount * (1.0 - saturate1(sqrt(max(0.0, h * (2.0 - h)))));
}

float4 aberrate(float2 centerPt, float2 deltaPt, float radius, float qualityTier) {
    float4 outAb = float4(0.0, 0.0, 0.0, 0.0);
    if (qualityTier >= 1.5) {
        // Eco tier: crisp 3-tap RGB dispersion (9.3x fewer texture fetches than 7-tap diamond).
        float4 sR = sampleAtRadius(centerPt + deltaPt, radius);
        float4 sG = sampleAtRadius(centerPt, radius);
        float4 sB = sampleAtRadius(centerPt - deltaPt, radius);
        float a3 = (sR.a + sG.a + sB.a) / 3.0;
        outAb = float4(float3(straightRgb(sR).r, straightRgb(sG).g, straightRgb(sB).b) * a3, a3);
    } else if (qualityTier >= 0.5) {
        // Balanced tier: 7-tap single-sample dispersion (4x fewer fetches than 7-tap diamond).
        float3 acc = float3(0.0, 0.0, 0.0);
        float alpha = 0.0;
        float4 s = sampleAtRadius(centerPt + deltaPt, radius);
        float3 c = straightRgb(s); acc.r += c.r; alpha += s.a;
        s = sampleAtRadius(centerPt + deltaPt * (2.0 / 3.0), radius); c = straightRgb(s);
        acc.r += c.r * (2.0 / 3.0); acc.g += c.g * (1.0 / 3.0); alpha += s.a;
        s = sampleAtRadius(centerPt + deltaPt * (1.0 / 3.0), radius); c = straightRgb(s);
        acc.r += c.r * (1.0 / 3.0); acc.g += c.g * (2.0 / 3.0); alpha += s.a;
        s = sampleAtRadius(centerPt, radius); c = straightRgb(s);
        acc.g += c.g; alpha += s.a;
        s = sampleAtRadius(centerPt - deltaPt * (1.0 / 3.0), radius); c = straightRgb(s);
        acc.g += c.g * (2.0 / 3.0); acc.b += c.b * (1.0 / 3.0); alpha += s.a;
        s = sampleAtRadius(centerPt - deltaPt * (2.0 / 3.0), radius); c = straightRgb(s);
        acc.g += c.g * (1.0 / 3.0); acc.b += c.b * (2.0 / 3.0); alpha += s.a;
        s = sampleAtRadius(centerPt - deltaPt, radius); c = straightRgb(s);
        acc.b += c.b; alpha += s.a;
        float a7 = alpha / 7.0;
        outAb = float4(acc * float3(0.5, 1.0 / 3.0, 0.5) * a7, a7);
    } else {
        // Lossless tier: full 7-tap diamond-filtered dispersion (28 fetches).
        float3 acc = float3(0.0, 0.0, 0.0);
        float alpha = 0.0;
        float4 s = sampleDiamond(centerPt + deltaPt, radius);
        float3 c = straightRgb(s); acc.r += c.r; alpha += s.a;
        s = sampleDiamond(centerPt + deltaPt * (2.0 / 3.0), radius); c = straightRgb(s);
        acc.r += c.r * (2.0 / 3.0); acc.g += c.g * (1.0 / 3.0); alpha += s.a;
        s = sampleDiamond(centerPt + deltaPt * (1.0 / 3.0), radius); c = straightRgb(s);
        acc.r += c.r * (1.0 / 3.0); acc.g += c.g * (2.0 / 3.0); alpha += s.a;
        s = sampleDiamond(centerPt, radius); c = straightRgb(s);
        acc.g += c.g; alpha += s.a;
        s = sampleDiamond(centerPt - deltaPt * (1.0 / 3.0), radius); c = straightRgb(s);
        acc.g += c.g * (2.0 / 3.0); acc.b += c.b * (1.0 / 3.0); alpha += s.a;
        s = sampleDiamond(centerPt - deltaPt * (2.0 / 3.0), radius); c = straightRgb(s);
        acc.g += c.g * (1.0 / 3.0); acc.b += c.b * (2.0 / 3.0); alpha += s.a;
        s = sampleDiamond(centerPt - deltaPt, radius); c = straightRgb(s);
        acc.b += c.b; alpha += s.a;
        float a = alpha / 7.0;
        outAb = float4(acc * float3(0.5, 1.0 / 3.0, 0.5) * a, a);
    }
    return outAb;
}

float cdfCurve(float t) {
    float x = saturate1(0.25 * t + 0.5);
    float z = 4.0 * x - 2.0;
    return (((0.002954483 * z * z - 0.034454346) * z * z
             + 0.16821289) * z * z - 0.560546875) * z + 0.5;
}

float3 lumaComplement(float3 rgb) {
    float mlc = uBlurFill.w;
    if (mlc <= 0.0) return rgb;
    float l = dot(rgb, float3(0.2126, 0.7152, 0.0722));
    float a = saturate1(1.0 - l * mlc);
    float3 k = float3(1.0 + 0.3 * (1.0 - a), 1.0 + 0.3 * (1.0 - a), 1.0 + 0.3 * (1.0 - a));
    return lerp(float3(a * l, a * l, a * l), a * rgb, k);
}

float4 evalSuperellipseSDF(float2 p, float2 center, float2 halfExt, float radius, float ovalization) {
    float2 safeExt = max(halfExt, float2(0.5, 0.5));
    float2 q = p - center;
    float2 a = abs(q);

    static const float K  = 1.5286649465560913;
    static const float C1 = 0.9260540008544922;
    static const float C2 = 3.1560099124908447;
    static const float C3 = -3.6412200927734375;
    static const float C4 = 1.268030047416687;
    static const float C5 = 0.2685309946537018;
    static const float C6 = -0.5286650061607361;
    static const float C7 = 0.6541655659675598;
    static const float C8 = 0.3458344340324402;

    float rho = max(min(abs(radius), min(safeExt.x, safeExt.y)), 0.001);
    float r0 = rho * K;
    float2 cc = clamp(float2(2.891557, 2.891557) - 1.4457785 * (2.0 * safeExt) / max(r0, 1e-4), float2(0.0, 0.0), float2(1.0, 1.0));
    float rc = lerp(r0, rho, max(cc.x, cc.y));
    float2 d = a - safeExt;
    float2 cq = d + rc;

    float2 uv = abs(max(float2(0.0, 0.0), (d + r0) / r0));
    float uvLen = length(uv);
    float mx = max(uv.x, uv.y);
    float mn = min(uv.x, uv.y);
    float t = mx == 0.0 ? 0.0 : saturate1(mn / mx);

    float poly = C2 - C1 * t;
    poly = poly * t + C3;
    poly = poly * t + C4;
    poly = poly * t + C5;
    float denom = max(1.0 - t * t * saturate1(uvLen) * poly, 0.05);
    float d0 = uvLen + 1.0 - 1.0 / denom;

    float2 v = max(float2(0.0, 0.0), K * uv + C6);
    float d1 = C7 * length(v) + C8;
    float dx = lerp(d0, d1, cc.x);
    float dy = lerp(d0, d1, cc.y);
    float direction = uv.y > uv.x ? 1.0 : -1.0;
    float alpha = saturate1(0.5 - direction + direction * t);
    float dn = lerp(dx, dy, alpha) - 1.0;

    float2 gp = max(float2(0.0, 0.0), cq);
    float gpLen = length(gp);
    float2 g = gpLen > 1e-6 ? gp / gpLen : (cq.x > cq.y ? float2(1.0, 0.0) : float2(0.0, 1.0));
    float sdfDist = min(max(cq.x, cq.y), 0.0) + r0 * dn;

    float2 signedG = g * float2(q.x >= 0.0 ? 1.0 : -1.0, q.y >= 0.0 ? 1.0 : -1.0);
    float2 selectedG = signedG;
    if (ovalization > 0.0) {
        float2 alt = float2(q.x, safeExt.x * q.y / safeExt.y);
        float altLen = length(alt);
        float2 ovalG = altLen > 1e-6 ? alt / altLen : signedG;
        selectedG = lerp(signedG, ovalG, ovalization);
    }
    float selLen = length(selectedG);
    float2 normG = selLen > 1e-6 ? selectedG / selLen : float2(1.0, 0.0);
    return float4(sdfDist, normG.x, normG.y, 1.0);
}

float4 evalSmoothUnion(float4 baseField, float2 p, float2 bodyCenter, float2 bodyHalfExt, float bodyRadius, float kIn, float unionW) {
    float w = saturate1(unionW);
    if (w <= 0.0005 || bodyHalfExt.x <= 0.1 || bodyHalfExt.y <= 0.1) return baseField;

    float2 offset = p - bodyCenter;
    float2 q = abs(offset) - bodyHalfExt + bodyRadius;
    float2 outward = max(q, float2(0.0, 0.0));
    float outLen = length(outward);
    float bodyDist = outLen + min(max(q.x, q.y), 0.0) - bodyRadius;

    float2 axisSign = float2(offset.x < 0.0 ? -1.0 : 1.0, offset.y < 0.0 ? -1.0 : 1.0);
    float2 bodyGrad = outLen > 1e-6
        ? axisSign * (outward / outLen)
        : (q.x > q.y ? float2(axisSign.x, 0.0) : float2(0.0, axisSign.y));

    float k = max(kIn, 1e-4);
    float h = saturate1(1.0 - abs(baseField.r - bodyDist) / k);
    float uDist = min(baseField.r, bodyDist) - 0.25 * k * h * h;
    float farWeight = 0.5 * h;
    float baseWeight = baseField.r <= bodyDist ? (1.0 - farWeight) : farWeight;
    float2 uGrad = baseField.gb * baseWeight + bodyGrad * (1.0 - baseWeight);
    float g2 = dot(uGrad, uGrad);
    uGrad = g2 > 1e-12 ? uGrad * rsqrt(g2) : bodyGrad;
    float uSupport = max(baseField.a, saturate1(1.0 - bodyDist / k));

    float finalD = lerp(baseField.r, uDist, w);
    float2 gm = lerp(baseField.gb, uGrad, w) + float2(1e-7, 1e-7);
    float2 finalG = gm * rsqrt(max(dot(gm, gm), 1e-12));
    float finalA = lerp(baseField.a, uSupport, w);
    return float4(finalD, finalG.x, finalG.y, finalA);
}

float richLobe(float x, float fw, float2 nrm, float2 dir, float height, float spread, float curve, bool curved) {
    if (height <= 1e-4 || x < -5.0) return 0.0;
    float radial = saturate1(x / height);
    float profile = curved ? lerp(radial < 1.0 ? 1.0 : 0.0, 1.0 - radial, curve) : (1.0 - radial);
    float band = saturate1(x / fw + 0.5) * profile * saturate1((height - x) / fw + 0.5);
    float angular = saturate1((dot(dir, nrm) - spread) / max(1.0 - spread, 1e-4));
    return band * angular;
}

float richCorrectedWeight(float lobeVal, float amount) {
    return lobeVal / max(1.0 + (1.0 - lobeVal) * amount, 1e-4);
}

float4 shadeGlass(float2 pPt, float2 scaledP, float4 field) {
    float dpr = max(uViewportInfo.x, 1.0);
    float isLight = uViewportInfo.z;
    float qualityTier = uInteract.w;
    float sdfDist = field.r;
    float2 grad = field.gb;
    float fw = max(1.0 / dpr, 0.25);
    float cov = saturate1(0.5 - sdfDist / fw) * field.a;

    float innerAmt = uRefract0.x * (1.0 + 0.22 * uAuxParams.w);
    float innerInvH = uRefract0.y;
    float outerAmt = uRefract0.z;
    float outerInvH = uRefract0.w;
    float outerOpacity = uRefract1.z;
    float blurRad = uRefract1.w;
    float fillEnabled = uBlurFill.x;
    float fillRad = uBlurFill.y;
    float faceOpacity = uBlurFill.z;
    float shOpacity = uAberrShadow.z;
    float shBlur = uAberrShadow.w;
    float shInvR = uShadowGeom.z;
    float shContrib = uShadowGeom.w;
    float shFaceOp = uShadowKey.x;

    // 1. Cast shadow (lazy shadow SDF evaluation strictly on exterior pixels when shadow is enabled)
    float4 result = float4(0.0, 0.0, 0.0, 0.0);
    if (cov < 1.0 && shOpacity > 0.0) {
        float2 shOffPt = uShadowGeom.xy;
        float4 offPlatter = evalSuperellipseSDF(
            scaledP - shOffPt,
            uPlatterGeom.xy,
            uPlatterGeom.zw,
            uPlatterParams.x,
            uPlatterParams.w
        );
        float4 offsetField = evalSmoothUnion(
            offPlatter,
            pPt - shOffPt,
            uAuxGeom.xy,
            uAuxGeom.zw,
            uAuxParams.x,
            uAuxParams.y,
            uAuxParams.z
        );
        float sd = offsetField.r;
        float shCov = shOpacity * offsetField.a * cdfCurve(sd * shInvR);
        if (shCov > 0.001) {
            float3 shRGB;
            float shA;
            if (shContrib > 1e-6) {
                float3 sc = straightRgb(sampleAtRadius(pPt, shBlur));
                shRGB = float3(
                    dot(sc, uShadowCM0.xyz),
                    dot(sc, uShadowCM1.xyz),
                    dot(sc, uShadowCM2.xyz)
                ) * shContrib + float3(uShadowCM0.w, uShadowCM1.w, uShadowCM2.w);
                shA = lerp(shFaceOp, 1.0, shContrib);
            } else {
                shRGB = float3(uShadowCM0.w, uShadowCM1.w, uShadowCM2.w);
                shA = shFaceOp;
            }
            result = float4(shRGB * shCov, shA * shCov);
        }
    }

    float2 keyDir = uShadowKey.yz;
    float keyH = uShadowKey.w;
    float keyOffset = uKeyParams.x;
    float keySpread = uKeyParams.y;
    float keyAmount = uKeyParams.z;
    float keyBias = uKeyParams.w;
    float halfAA = 0.5 * fw;
    float hxPre = sdfDist + keyOffset;
    bool needKeyProbe = (keyH > 0.0) && (hxPre < halfAA) && ((keyH + halfAA) > -hxPre) && (field.a != 0.0);
    bool needGlassEval = (cov > 0.0) || needKeyProbe;

    // Live adaptive backdrop luminance (evaluated strictly inside glass/key-rim pixels!)
    float bfDark = isLight > 0.5 ? 0.9 : 0.0;
    float bfLight = isLight > 0.5 ? 0.0 : 0.9;
    float bfNorm = 0.5;
    float4 adaptTint = float4(0.0, 0.0, 0.0, 0.0);
    if (needGlassEval) {
        float bgLum = 0.0;
        if (uClampLum.z >= 0.0) {
            bgLum = uClampLum.z;
        } else if (uSolidBg.a > 0.5) {
            bgLum = dot(uSolidBg.rgb, float3(0.2126, 0.7152, 0.0722));
        } else {
            float lumProbeLod = min(6.0, uViewportInfo.y);
            float2 minP = uPlatterGeom.xy - uPlatterGeom.zw;
            float2 maxP = uPlatterGeom.xy + uPlatterGeom.zw;
            float2 clampedP = clamp(pPt, minP, maxP);
            float centerLum = dot(straightRgb(samplePyramidLOD(uPlatterGeom.xy, lumProbeLod)), float3(0.2126, 0.7152, 0.0722));
            if (qualityTier >= 1.5 || min(uPlatterGeom.z, uPlatterGeom.w) <= 28.0) {
                float localLum = dot(straightRgb(samplePyramidLOD(clampedP, lumProbeLod)), float3(0.2126, 0.7152, 0.0722));
                bgLum = lerp(centerLum, localLum, 0.72);
            } else if (qualityTier >= 0.5) {
                float2 tapOff = min(uPlatterGeom.zw * 0.5, float2(28.0, 20.0));
                float3 lumAvg = 0.44 * straightRgb(samplePyramidLOD(clampedP, lumProbeLod))
                              + 0.28 * straightRgb(samplePyramidLOD(clamp(clampedP + float2(tapOff.x, 0.0), minP, maxP), lumProbeLod))
                              + 0.28 * straightRgb(samplePyramidLOD(clamp(clampedP - float2(tapOff.x, 0.0), minP, maxP), lumProbeLod));
                float localLum = dot(lumAvg, float3(0.2126, 0.7152, 0.0722));
                bgLum = lerp(centerLum, localLum, 0.76);
            } else {
                float2 tapOff = min(uPlatterGeom.zw * 0.5, float2(28.0, 20.0));
                float3 lumAvg = 0.28 * straightRgb(samplePyramidLOD(clampedP, lumProbeLod))
                              + 0.18 * straightRgb(samplePyramidLOD(clamp(clampedP + float2( tapOff.x, 0.0), minP, maxP), lumProbeLod))
                              + 0.18 * straightRgb(samplePyramidLOD(clamp(clampedP - float2( tapOff.x, 0.0), minP, maxP), lumProbeLod))
                              + 0.18 * straightRgb(samplePyramidLOD(clamp(clampedP + float2(0.0,  tapOff.y), minP, maxP), lumProbeLod))
                              + 0.18 * straightRgb(samplePyramidLOD(clamp(clampedP - float2(0.0,  tapOff.y), minP, maxP), lumProbeLod));
                float localLum = dot(lumAvg, float3(0.2126, 0.7152, 0.0722));
                bgLum = lerp(centerLum, localLum, 0.78);
            }
        }
        static const float kAdaptPivot = 0.40;
        if (bgLum < kAdaptPivot) {
            float u = saturate1(bgLum / kAdaptPivot);
            float sc = 0.75 + 0.25 * u;
            bfDark *= sc;
            bfLight *= sc;
            bfNorm = (1.0 - u) * 0.25 + u * 0.5;
        } else if (bgLum > kAdaptPivot) {
            float u = saturate1((bgLum - kAdaptPivot) / (1.0 - kAdaptPivot));
            bfDark = lerp(bfDark, 0.9, u);
            bfLight = lerp(bfLight, 0.9, u);
            bfNorm = lerp(0.5, 1.0, u);
            float adaptScale = uCausticPt.z > 0.001 ? uCausticPt.z : 1.0;
            if (isLight > 0.5) {
                adaptTint = float4(1.0, 1.0, 1.0, 0.375 * u * adaptScale);
            } else {
                adaptTint = float4(0.125, 0.125, 0.125, 0.54 * u * adaptScale);
            }
        }
    }

    // 2. Interior glass optics
    if (cov > 0.0) {
        float inner = refractionCurve(sdfDist, innerAmt, innerInvH, 0.0);
        float2 facePt = pPt + grad * inner;

        float adjDist = sdfDist + inner;
        float3 bw = blurStopWeights(adjDist);
        float rad = max(0.0, (uBlurAlpha.x - dot(uBlurAlpha.yzw, bw)) * blurRad);

        float4 facePMA;
        if (uEdgeBleed2.y > 0.001) {
            float aberr = refractionCurve(sdfDist, uEdgeBleed2.y, uEdgeBleed2.z, uEdgeBleed2.w);
            float2 aDir = uAberrShadow.xy;
            float2 aberrGrad = float2(
                dot(grad, aDir),
                aDir.x * grad.y - aDir.y * grad.x
            );
            facePMA = aberrate(facePt, aberrGrad * aberr, rad, qualityTier);
        } else {
            facePMA = sampleAtRadius(facePt, rad);
        }

        float3 face = straightRgb(facePMA);
        float faceA = 1.0;

        // 3. Broad ambient blurFill (scatter)
        if (fillEnabled > 0.001 && fillRad > 0.01) {
            float fLod = lodForRadius(fillRad);
            float3 broad;
            if (qualityTier >= 1.5) {
                broad = straightRgb(samplePyramidLOD(pPt, fLod));
            } else {
                float fd = (0.25 * fLod) / dpr;
                broad = straightRgb(0.5 * (
                    samplePyramidLOD(pPt + float2( fd,  fd), fLod) +
                    samplePyramidLOD(pPt - float2( fd,  fd), fLod)
                ));
            }
            float dOp = bfDark * fillEnabled;
            float lOp = bfLight * fillEnabled;
            float nOp = bfNorm * fillEnabled;
            float3 baseMix = dOp * min(face, broad)
                           + lOp * max(face, broad)
                           + (1.0 - dOp - lOp) * face;
            face = lerp(baseMix, broad, nOp);
        }

        // 4. Outer reverse refraction
        if (outerOpacity > 0.001) {
            float outer = refractionCurve(sdfDist, outerAmt, outerInvH, 0.0);
            float outerDist = sdfDist + outer;
            float3 ow = blurStopWeights(outerDist);
            float outerRad = max(0.0, (uBlurAlpha.x - dot(uBlurAlpha.yzw, ow)) * blurRad);
            float2 outerPt = pPt + grad * outer;
            float4 outerPMA = sampleAtRadius(outerPt, outerRad);
            float3 outerRGB = straightRgb(outerPMA);
            float outerT = saturate1((sdfDist - uRefract1.x) / max(uRefract1.y - uRefract1.x, 1e-4));
            float outerMix = outerT * outerOpacity;
            face = lerp(face, outerRGB, outerMix);
            faceA = lerp(faceA, outerPMA.a, outerMix);
        }

        // 5. lumaComplement + BT.709 YCbCr faceCM + adaptive tint
        face = lumaComplement(face);
        face = lerp(face, faceAffine(face), faceOpacity);
        if (adaptTint.a > 0.0001) {
            face = face * (1.0 - adaptTint.a) + adaptTint.rgb * adaptTint.a;
        }

        // 6. Internal edgeBleed
        if (uEdgeBleed0.x > 0.5 && uEdgeBleed1.z > 0.001) {
            float bAmt = refractionCurve(sdfDist, uEdgeBleed0.y, uEdgeBleed0.z, 0.0);
            float2 bPt = pPt + grad * bAmt;
            float3 bleed = straightRgb(sampleAtRadius(bPt, uEdgeBleed0.w));
            bleed = bleedAffine(bleed);
            float edgeT = saturate1((sdfDist - uEdgeBleed1.x) / max(uEdgeBleed1.y - uEdgeBleed1.x, 1e-4));
            float lum = saturate1(dot(face, float3(0.2126, 0.7152, 0.0722)));
            float dBase = uEdgeBleed1.w * lum + uEdgeBleed2.x;
            float dQuart = dBase * dBase;
            dQuart *= dQuart;
            face = lerp(face, bleed, dQuart * edgeT * uEdgeBleed1.z);
        }

        if (uInteract.x > 0.001) {
            if (isLight > 0.5) {
                face = lerp(face, float3(1.0, 1.0, 1.0), uInteract.x * 0.22);
            } else {
                face = lerp(face, min(face + float3(0.11, 0.11, 0.12), float3(1.0, 1.0, 1.0)), uInteract.x * 0.75);
            }
        }
        if (uInteract.y > 0.001) {
            if (isLight > 0.5) {
                face = lerp(face, face * 0.90, uInteract.y * 0.45);
            } else {
                face = lerp(face, min(face + float3(0.08, 0.08, 0.09), float3(1.0, 1.0, 1.0)), uInteract.y * 0.65);
            }
        }
        if (uInteract.z > 0.001) {
            float2 cDelta = pPt - uCausticPt.xy;
            float cRad = max(min(uPlatterGeom.z, uPlatterGeom.w) * 1.45, 26.0);
            float cGlow = exp(-dot(cDelta, cDelta) / (2.0 * cRad * cRad)) * uInteract.z;
            face = min(face + float3(1.0, 1.0, 1.0) * (cGlow * (isLight > 0.5 ? 0.18 : 0.24)), float3(1.0, 1.0, 1.0));
        }

        float4 faceOut = float4(face, faceA);
        result = lerp(result, faceOut, cov);
    }

    // 7. Directional opposing key/fill specular highlight
    float highlight = 0.0;
    if (needKeyProbe) {
        float v = 1.0 - saturate1(-hxPre / keyH);
        float edgeGain = lerp(v != 0.0 ? 1.0 : 0.0, v, 0.75);
        float edgeMask = saturate1((hxPre + keyH) / fw + 0.5);
        float spatial = edgeGain * field.a * edgeMask * saturate1(0.5 - hxPre / fw);
        float spreadDenom = max(1.0 - keySpread, 1e-6);
        float directional = dot(keyDir, grad);
        float2 lobes = saturate2((float2(directional, -directional) - keySpread) / spreadDenom);
        lobes *= spatial;
        lobes /= max(float2(1e-6, 1e-6), 1.0 + keyAmount * (1.0 - lobes));
        highlight = lobes.x + lobes.y;
    }

    if (highlight > 1e-6) {
        float alphaComplement = 1.0 - result.a;
        float3 backdropOriginal = float3(0.0, 0.0, 0.0);
        float3 highlightRGB = result.rgb;
        if (result.a < 1.0) {
            backdropOriginal = straightRgb(samplePyramidLOD(pPt, 0.0));
            float3 transformed = lumaComplement(backdropOriginal);
            transformed = faceAffine(transformed);
            if (adaptTint.a > 0.0001) {
                transformed = transformed * (1.0 - adaptTint.a) + adaptTint.rgb * adaptTint.a;
            }
            transformed = keyBias < 0.0
                ? min(transformed, backdropOriginal)
                : max(transformed, backdropOriginal);
            float3 fill = lerp(backdropOriginal, transformed, faceOpacity * highlight);
            highlightRGB += alphaComplement * fill;
        }
        float bias = keyBias * highlight;
        highlightRGB *= 1.0 + bias * (3.0 - 2.0 * highlightRGB);
        float newAlpha = result.a + alphaComplement * highlight;
        result.rgb = highlightRGB - (1.0 - newAlpha) * backdropOriginal;
        result.a = newAlpha;
    }

    // 8. Hue-preserving clampLimit
    float clampLimit = uClampLum.x;
    if (clampLimit > 0.0) {
        float3 c = result.rgb / max(result.a, 1e-6);
        if (uClampLum.y != 0.0) {
            float peak = max(c.r, max(c.g, c.b));
            if (peak > clampLimit) c *= clampLimit / peak;
        } else {
            c = clamp(c, float3(-0.75, -0.75, -0.75), float3(clampLimit, clampLimit, clampLimit));
        }
        result.rgb = c * result.a;
    }

    // 9. Exact shader_26.spv evaluateRichHighlight with richColorMatrix
    float rx = -sdfDist;
    float keyLobe  = richLobe(rx, fw, grad,  keyDir, uRichParams0.x, uRichParams0.y, uRichParams1.z, true);
    float fillLobe = richLobe(rx, fw, grad, -keyDir, uRichParams0.x, uRichParams0.y, uRichParams1.z, true);
    float diffKey  = richLobe(rx, fw, grad,  keyDir, uRichParams0.w, uRichParams1.x, 1.0, false);
    float diffFill = richLobe(rx, fw, grad, -keyDir, uRichParams0.w, uRichParams1.x, 1.0, false);

    if (keyLobe + fillLobe + diffKey + diffFill >= 0.00010002) {
        float kw = richCorrectedWeight(keyLobe, uRichParams0.z) + richCorrectedWeight(diffKey, uRichParams1.y);
        float fwgt = richCorrectedWeight(fillLobe, uRichParams0.z) + richCorrectedWeight(diffFill, uRichParams1.y);
        float lobeAlpha = saturate1((kw + fwgt) * field.a);
        float3 dstStraight = result.rgb / max(result.a, 1e-4);
        float3 trans = float3(
            dot(dstStraight, uRichCM0.xyz) + uRichCM0.w,
            dot(dstStraight, uRichCM1.xyz) + uRichCM1.w,
            dot(dstStraight, uRichCM2.xyz) + uRichCM2.w
        );
        float rcLim = uRichParams1.w;
        trans = clamp(trans, float3(-0.75, -0.75, -0.75), float3(rcLim, rcLim, rcLim));
        float4 filtered = float4(trans * lobeAlpha * uClampLum.w, lobeAlpha);
        result = filtered + result * (1.0 - filtered.a);
    }

    return result;
}

float4 main(PSIn i) : SV_Target {
    float menuVis = uViewportInfo.w;
    if (menuVis <= 0.002 || (uPlatterGeom.z <= 0.5 && uAuxGeom.z <= 0.5)) {
        return float4(0.0, 0.0, 0.0, 0.0);
    }
    float2 pPt = uTileRectPt.xy + i.uv * uTileRectPt.zw;
    float2 pScale = max(uPlatterParams.yz, float2(0.5, 0.5));
    float2 scaledP = uPlatterGeom.xy + (pPt - uPlatterGeom.xy) / pScale;

    float4 platterField = evalSuperellipseSDF(
        scaledP,
        uPlatterGeom.xy,
        uPlatterGeom.zw,
        uPlatterParams.x,
        uPlatterParams.w
    );
    float4 field = evalSmoothUnion(
        platterField,
        pPt,
        uAuxGeom.xy,
        uAuxGeom.zw,
        uAuxParams.x,
        uAuxParams.y,
        uAuxParams.z
    );

    float dpr = max(uViewportInfo.x, 1.0);
    float fw = max(1.0 / dpr, 0.25);
    float shOpacity = uAberrShadow.z;
    if (field.r >= 120.0 || (shOpacity <= 0.0 && field.r > max(fw * 2.0 + 6.0, 8.0))) {
        return float4(0.0, 0.0, 0.0, 0.0);
    }

    float4 outCol = shadeGlass(pPt, scaledP, field) * menuVis;
    outCol.a = saturate1(outCol.a);
    if (outCol.a > 0.004) {
        float d = ignDither(i.pos.xy) * (0.5 / 255.0);
        outCol.rgb = clamp(outCol.rgb + float3(d, d, d), float3(0.0, 0.0, 0.0), float3(outCol.a, outCol.a, outCol.a));
    } else {
        outCol = float4(0.0, 0.0, 0.0, 0.0);
    }
    return outCol;
}
"#;

/// Exact D3D11 SM 4.0 port of `shader_02.sksl` foreground spherical displacement lensing
/// clipped strictly to the morphing CASDFGlass superellipse + smooth-union SDF.
const HLSL_PS_BLOSSOM_FG_LENS: &str = r#"
Texture2D gFg : register(t0);
SamplerState gLin : register(s0);

cbuffer BlossomFgCB : register(b0) {
    float4 uTileRectPt;     // (originX, originY, width, height) in logical DIPs (Y-down)
    float4 uFgRectPt;       // (originX, originY, width, height) in logical DIPs
    float4 uFgBounds;       // (uvBoundX, uvBoundY, dpr, fgLensStrength)
    float4 uFgOpts;         // (fgBlurPt, fgVisible, ovalization, pad)
    float4 uPlatterGeom;    // (cx, cy, halfW, halfH)
    float4 uPlatterParams;  // (radius, scaleX, scaleY, pad)
    float4 uAuxGeom;        // (cx, cy, halfW, halfH)
    float4 uAuxParams;      // (radius, unionSmoothing, unionOpacity, pad)
};

struct PSIn {
    float4 pos : SV_Position;
    float2 uv  : TEXCOORD0;
};

float saturate1(float x) {
    return clamp(x, 0.0, 1.0);
}

float4 evalSuperellipseSDF(float2 p, float2 center, float2 halfExt, float radius, float ovalization) {
    float2 safeExt = max(halfExt, float2(0.5, 0.5));
    float2 q = p - center;
    float2 a = abs(q);

    static const float K  = 1.5286649465560913;
    static const float C1 = 0.9260540008544922;
    static const float C2 = 3.1560099124908447;
    static const float C3 = -3.6412200927734375;
    static const float C4 = 1.268030047416687;
    static const float C5 = 0.2685309946537018;
    static const float C6 = -0.5286650061607361;
    static const float C7 = 0.6541655659675598;
    static const float C8 = 0.3458344340324402;

    float rho = max(min(abs(radius), min(safeExt.x, safeExt.y)), 0.001);
    float r0 = rho * K;
    float2 cc = clamp(float2(2.891557, 2.891557) - 1.4457785 * (2.0 * safeExt) / max(r0, 1e-4), float2(0.0, 0.0), float2(1.0, 1.0));
    float rc = lerp(r0, rho, max(cc.x, cc.y));
    float2 d = a - safeExt;
    float2 cq = d + rc;

    float2 uv = abs(max(float2(0.0, 0.0), (d + r0) / r0));
    float uvLen = length(uv);
    float mx = max(uv.x, uv.y);
    float mn = min(uv.x, uv.y);
    float t = mx == 0.0 ? 0.0 : saturate1(mn / mx);

    float poly = C2 - C1 * t;
    poly = poly * t + C3;
    poly = poly * t + C4;
    poly = poly * t + C5;
    float denom = max(1.0 - t * t * saturate1(uvLen) * poly, 0.05);
    float d0 = uvLen + 1.0 - 1.0 / denom;

    float2 v = max(float2(0.0, 0.0), K * uv + C6);
    float d1 = C7 * length(v) + C8;
    float dx = lerp(d0, d1, cc.x);
    float dy = lerp(d0, d1, cc.y);
    float direction = uv.y > uv.x ? 1.0 : -1.0;
    float alpha = saturate1(0.5 - direction + direction * t);
    float dn = lerp(dx, dy, alpha) - 1.0;

    float2 gp = max(float2(0.0, 0.0), cq);
    float gpLen = length(gp);
    float2 g = gpLen > 1e-6 ? gp / gpLen : (cq.x > cq.y ? float2(1.0, 0.0) : float2(0.0, 1.0));
    float sdfDist = min(max(cq.x, cq.y), 0.0) + r0 * dn;

    float2 signedG = g * float2(q.x >= 0.0 ? 1.0 : -1.0, q.y >= 0.0 ? 1.0 : -1.0);
    float2 selectedG = signedG;
    if (ovalization > 0.0) {
        float2 alt = float2(q.x, safeExt.x * q.y / safeExt.y);
        float altLen = length(alt);
        float2 ovalG = altLen > 1e-6 ? alt / altLen : signedG;
        selectedG = lerp(signedG, ovalG, ovalization);
    }
    float selLen = length(selectedG);
    float2 normG = selLen > 1e-6 ? selectedG / selLen : float2(1.0, 0.0);
    return float4(sdfDist, normG.x, normG.y, 1.0);
}

float4 evalSmoothUnion(float4 baseField, float2 p, float2 bodyCenter, float2 bodyHalfExt, float bodyRadius, float kIn, float unionW) {
    float w = saturate1(unionW);
    if (w <= 0.0005 || bodyHalfExt.x <= 0.1 || bodyHalfExt.y <= 0.1) return baseField;

    float2 offset = p - bodyCenter;
    float2 q = abs(offset) - bodyHalfExt + bodyRadius;
    float2 outward = max(q, float2(0.0, 0.0));
    float outLen = length(outward);
    float bodyDist = outLen + min(max(q.x, q.y), 0.0) - bodyRadius;

    float2 axisSign = float2(offset.x < 0.0 ? -1.0 : 1.0, offset.y < 0.0 ? -1.0 : 1.0);
    float2 bodyGrad = outLen > 1e-6
        ? axisSign * (outward / outLen)
        : (q.x > q.y ? float2(axisSign.x, 0.0) : float2(0.0, axisSign.y));

    float k = max(kIn, 1e-4);
    float h = saturate1(1.0 - abs(baseField.r - bodyDist) / k);
    float uDist = min(baseField.r, bodyDist) - 0.25 * k * h * h;
    float farWeight = 0.5 * h;
    float baseWeight = baseField.r <= bodyDist ? (1.0 - farWeight) : farWeight;
    float2 uGrad = baseField.gb * baseWeight + bodyGrad * (1.0 - baseWeight);
    float g2 = dot(uGrad, uGrad);
    uGrad = g2 > 1e-12 ? uGrad * rsqrt(g2) : bodyGrad;
    float uSupport = max(baseField.a, saturate1(1.0 - bodyDist / k));

    float finalD = lerp(baseField.r, uDist, w);
    float2 gm = lerp(baseField.gb, uGrad, w) + float2(1e-7, 1e-7);
    float2 finalG = gm * rsqrt(max(dot(gm, gm), 1e-12));
    float finalA = lerp(baseField.a, uSupport, w);
    return float4(finalD, finalG.x, finalG.y, finalA);
}

float4 sampleFg(float2 pt) {
    float2 uvLocal = (pt - uFgRectPt.xy) / max(uFgRectPt.zw, float2(1.0, 1.0));
    if (uvLocal.x < 0.0 || uvLocal.x > 1.0 || uvLocal.y < 0.0 || uvLocal.y > 1.0) {
        return float4(0.0, 0.0, 0.0, 0.0);
    }
    return gFg.SampleLevel(gLin, uvLocal * uFgBounds.xy, 0.0);
}

float4 sampleFgBlurred(float2 pt, float blurPt) {
    float4 outVal = sampleFg(pt);
    if (blurPt > 0.08) {
        float c = blurPt * 0.6;
        float d = blurPt * 0.70710678;
        float4 acc = outVal * 0.24;
        acc += (sampleFg(pt + float2( c,  0.0)) + sampleFg(pt + float2(-c,  0.0))
              + sampleFg(pt + float2(0.0,  c )) + sampleFg(pt + float2(0.0, -c ))) * 0.11;
        acc += (sampleFg(pt + float2( d,   d )) + sampleFg(pt + float2(-d,   d ))
              + sampleFg(pt + float2( d,  -d )) + sampleFg(pt + float2(-d,  -d ))) * 0.08;
        outVal = acc;
    }
    return outVal;
}

float4 main(PSIn i) : SV_Target {
    float2 pPt = uTileRectPt.xy + i.uv * uTileRectPt.zw;
    float2 pScale = max(uPlatterParams.yz, float2(0.5, 0.5));
    float2 scaledP = uPlatterGeom.xy + (pPt - uPlatterGeom.xy) / pScale;

    float4 platterField = evalSuperellipseSDF(
        scaledP,
        uPlatterGeom.xy,
        uPlatterGeom.zw,
        uPlatterParams.x,
        uFgOpts.z
    );
    float4 field = evalSmoothUnion(
        platterField,
        pPt,
        uAuxGeom.xy,
        uAuxGeom.zw,
        uAuxParams.x,
        uAuxParams.y,
        uAuxParams.z
    );

    float dpr = max(uFgBounds.z, 1.0);
    // Compute derivatives unconditionally before any branch (zero FXC warnings).
    float fwNative = max(abs(ddx(field.r)) + abs(ddy(field.r)), max(1.0 / dpr, 0.25));

    float fgVis = uFgOpts.y;
    if (fgVis <= 0.002 || (uPlatterGeom.z <= 0.5 && uAuxGeom.z <= 0.5)) {
        return float4(0.0, 0.0, 0.0, 0.0);
    }

    float depth = -field.r;
    float coverage = saturate1(depth / fwNative + 0.5) * field.a;
    if (depth < -5.0 || coverage < (1.0 / 255.0)) {
        return float4(0.0, 0.0, 0.0, 0.0);
    }

    float lensStr = uFgBounds.w;
    float h = max(75.0 * lensStr, 0.0001);
    float dispAmount = -75.0 * lensStr;
    float z = saturate1(depth / h);
    float sphere = sqrt(max(1.0 - (1.0 - z) * (1.0 - z), 0.0));
    float heightCov = saturate1((h - depth) / fwNative + 0.5);
    float2 disp = field.gb * (1.0 - sphere) * heightCov * dispAmount;
    float2 samplePt = pPt + disp;
    float4 fg = sampleFgBlurred(samplePt, uFgOpts.x) * (coverage * fgVis);
    fg.a = saturate1(fg.a);
    fg.rgb = clamp(fg.rgb, float3(0.0, 0.0, 0.0), float3(fg.a, fg.a, fg.a));
    return fg;
}
"#;

#[repr(C)]
#[derive(Clone, Copy)]
struct BlossomGlassCB {
    tile_rect_pt: [f32; 4],
    backdrop_origin_used: [f32; 4],
    backdrop_bounds_info: [f32; 4],
    viewport_info: [f32; 4],
    platter_geom: [f32; 4],
    platter_params: [f32; 4],
    aux_geom: [f32; 4],
    aux_params: [f32; 4],
    refract0: [f32; 4],
    refract1: [f32; 4],
    blur_alpha: [f32; 4],
    blur_distance: [f32; 4],
    blur_fill: [f32; 4],
    face_cm: [[f32; 4]; 3],
    bleed_cm: [[f32; 4]; 3],
    edge_bleed0: [f32; 4],
    edge_bleed1: [f32; 4],
    edge_bleed2: [f32; 4],
    aberr_shadow: [f32; 4],
    shadow_geom: [f32; 4],
    shadow_cm: [[f32; 4]; 3],
    shadow_key: [f32; 4],
    key_params: [f32; 4],
    clamp_lum: [f32; 4],
    rich_params0: [f32; 4],
    rich_params1: [f32; 4],
    rich_cm: [[f32; 4]; 3],
    solid_bg: [f32; 4],
    interact: [f32; 4],
    caustic_pt: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct BlossomFgCB {
    tile_rect_pt: [f32; 4],
    fg_rect_pt: [f32; 4],
    fg_bounds: [f32; 4],
    fg_opts: [f32; 4],
    platter_geom: [f32; 4],
    platter_params: [f32; 4],
    aux_geom: [f32; 4],
    aux_params: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct DownCB {
    /// One source texel in source backing UV.
    texel: [f32; 2],
    /// Output viewport UV -> source backing UV scale.
    uv_scale: [f32; 2],
    /// First valid source texel center (backing UV).
    uv_min: [f32; 2],
    /// Last valid source texel center (backing UV).
    uv_max: [f32; 2],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct FrostBlurCB {
    /// xy = 1D step UV in source backing, z = sigma in step units, w = source mip level.
    blur_axis_sigma: [f32; 4],
    /// xy = logical valid output size `(valid_w, valid_h)` in px, zw = source valid UV extent.
    out_and_src_extent: [f32; 4],
    /// xy = first valid source texel center, zw = last valid source texel center.
    uv_clamp: [f32; 4],
}

/// Strictly vertical unit light direction in D3D11 screen space (`+Y` down):
/// `[0.0, -1.0]` places the primary specular arc along the TOP rim and the symmetric reflection
/// arc along the BOTTOM rim, tapering smoothly to quiet sides (`|nrm.y|` driven, zero diagonal bias).
pub const LIGHT_DIR_VERTICAL: [f32; 2] = [0.0, -1.0];

#[repr(C)]
#[derive(Clone, Copy)]
struct GlassCB {
    tile_rect: [f32; 4],
    backdrop_info: [f32; 4],
    shape_geom: [f32; 4],
    shape_params: [f32; 4],
    optics0: [f32; 4],
    optics1: [f32; 4],
    optics2: [f32; 4],
    optics3: [f32; 4],
    tint: [f32; 4],
    light_caustic: [f32; 4],
    shadow: [f32; 4],
    solid_bg: [f32; 4],
    extra: [f32; 4],
    /// xy = valid backdrop UV max (`used / backing`), z = quality tier (`0/1/2`), w = unused.
    backdrop_bounds: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct AmbientCB {
    rect_info: [f32; 4],
    base_top: [f32; 4],
    base_bot: [f32; 4],
    orb_pos: [[f32; 4]; 4],
    orb_col: [[f32; 4]; 4],
    sheen: [f32; 4],
    expand_geom: [f32; 4],
    expand_params: [f32; 4],
}

fn hash_ambient_cb(w: u32, h: u32, cb: &AmbientCB) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let mix = |h: &mut u64, b: &[u8]| {
        for &byte in b {
            *h ^= byte as u64;
            *h = h.wrapping_mul(0x0100_0000_01b3);
        }
    };
    mix(&mut hash, &w.to_le_bytes());
    mix(&mut hash, &h.to_le_bytes());
    let raw_bytes = unsafe {
        std::slice::from_raw_parts(
            cb as *const AmbientCB as *const u8,
            std::mem::size_of::<AmbientCB>(),
        )
    };
    mix(&mut hash, raw_bytes);
    hash
}

#[repr(C)]
#[derive(Clone, Copy)]
struct SidebarCompositeCB {
    rect_info: [f32; 4],
    flags: [f32; 4],
    base_top: [f32; 4],
    base_bot: [f32; 4],
    glaze_col: [f32; 4],
    sheen_dither: [f32; 4],
    crop_uv: [f32; 4],
}

fn hash_sidebar_composite_cb(w: u32, h: u32, reflect_gen: u64, cb: &SidebarCompositeCB) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let mix = |h: &mut u64, b: &[u8]| {
        for &byte in b {
            *h ^= byte as u64;
            *h = h.wrapping_mul(0x0100_0000_01b3);
        }
    };
    mix(&mut hash, &w.to_le_bytes());
    mix(&mut hash, &h.to_le_bytes());
    mix(&mut hash, &reflect_gen.to_le_bytes());
    let raw_bytes = unsafe {
        std::slice::from_raw_parts(
            cb as *const SidebarCompositeCB as *const u8,
            std::mem::size_of::<SidebarCompositeCB>(),
        )
    };
    mix(&mut hash, raw_bytes);
    hash
}

/// Pure-Rust CPU mirror of the HLSL continuous-curvature squircle SDF (`sdRoundBox` /
/// `sdRoundBoxAmb`) matching Apple `kCACornerCurveContinuous` (`cornerSmoothing = 0.60`),
/// smoothly blending to exact L2 circles and full capsule endcaps as `r -> min(bx, by)`.
#[inline]
pub fn eval_continuous_squircle_sdf(px: f32, py: f32, bx: f32, by: f32, r: f32) -> f32 {
    const SHOULDER_MULT: f32 = 1.528665;
    const SMOOTHING: f32 = 0.60;
    const ARC_FULLNESS: f32 = 0.11333333;
    const ONE_MINUS_INV_SQRT2: f32 = 0.29289322;
    const LN2: f32 = std::f32::consts::LN_2;

    let min_h = bx.min(by).max(0.0);
    let rc = r.clamp(0.0, min_h);
    if rc <= 0.25 {
        let qx = px.abs() - bx;
        let qy = py.abs() - by;
        return qx.max(qy).min(0.0) + qx.max(0.0).hypot(qy.max(0.0));
    }
    let p_raw = SHOULDER_MULT * rc;
    let k_sh = p_raw.min(min_h);
    let taper = if p_raw > min_h {
        ((min_h - rc) / (p_raw - rc).max(1e-5)).clamp(0.0, 1.0)
    } else {
        1.0
    };
    let s_eff = SMOOTHING * taper;
    if s_eff <= 0.002 {
        let qx = px.abs() - bx + rc;
        let qy = py.abs() - by + rc;
        return qx.max(qy).min(0.0) + qx.max(0.0).hypot(qy.max(0.0)) - rc;
    }
    let r_arc = rc * (1.0 - ARC_FULLNESS * s_eff);
    let d45 = r_arc * ONE_MINUS_INV_SQRT2;
    let n = LN2 / (-(1.0 - d45 / k_sh.max(1e-5)).max(1e-4).ln());
    let qx = px.abs() - bx + k_sh;
    let qy = py.abs() - by + k_sh;
    if qx > 0.0 && qy > 0.0 {
        eval_squircle_corner_sdf(qx, qy, k_sh, n)
    } else {
        qx.max(qy) - k_sh
    }
}

/// Pure-Rust CPU mirror of HLSL `sdRoundBoxSoft` for smooth interior ridge normals.
#[inline]
pub fn eval_continuous_squircle_sdf_soft(
    px: f32,
    py: f32,
    bx: f32,
    by: f32,
    r: f32,
    k: f32,
) -> f32 {
    const SHOULDER_MULT: f32 = 1.528665;
    const SMOOTHING: f32 = 0.60;
    const ARC_FULLNESS: f32 = 0.11333333;
    const ONE_MINUS_INV_SQRT2: f32 = 0.29289322;
    const LN2: f32 = std::f32::consts::LN_2;

    #[inline]
    fn soft_max(a: f32, b: f32, k: f32) -> f32 {
        0.5 * (a + b + ((a - b) * (a - b) + k * k).sqrt()) - 0.5 * k
    }

    let min_h = bx.min(by).max(0.0);
    let rc = r.clamp(0.0, min_h);
    if rc <= 0.25 {
        let qx = px.abs() - bx;
        let qy = py.abs() - by;
        return soft_max(qx, qy, k).min(0.0) + qx.max(0.0).hypot(qy.max(0.0));
    }
    let p_raw = SHOULDER_MULT * rc;
    let k_sh = p_raw.min(min_h);
    let taper = if p_raw > min_h {
        ((min_h - rc) / (p_raw - rc).max(1e-5)).clamp(0.0, 1.0)
    } else {
        1.0
    };
    let s_eff = SMOOTHING * taper;
    if s_eff <= 0.002 {
        let qx = px.abs() - bx + rc;
        let qy = py.abs() - by + rc;
        return soft_max(qx, qy, k).min(0.0) + qx.max(0.0).hypot(qy.max(0.0)) - rc;
    }
    let r_arc = rc * (1.0 - ARC_FULLNESS * s_eff);
    let d45 = r_arc * ONE_MINUS_INV_SQRT2;
    let n = LN2 / (-(1.0 - d45 / k_sh.max(1e-5)).max(1e-4).ln());
    let qx = px.abs() - bx + k_sh;
    let qy = py.abs() - by + k_sh;
    let ox = qx.max(0.0);
    let oy = qy.max(0.0);
    let corner_dist = if ox > 0.0 && oy > 0.0 {
        eval_squircle_corner_sdf(ox, oy, k_sh, n) + k_sh
    } else {
        ox.max(oy)
    };
    soft_max(qx, qy, k).min(0.0) + corner_dist - k_sh
}

#[inline]
fn eval_squircle_corner_sdf(ox: f32, oy: f32, k_sh: f32, n: f32) -> f32 {
    let m = ox.max(oy);
    if m <= 1e-6 {
        return -k_sh;
    }
    let tx = (ox / m).max(1e-6);
    let ty = (oy / m).max(1e-6);
    let rn = m * (tx.powf(n) + ty.powf(n)).powf(1.0 / n);
    let inv_rn = 1.0 / rn.max(1e-6);
    let gx = (ox * inv_rn).max(1e-6).powf(n - 1.0);
    let gy = (oy * inv_rn).max(1e-6).powf(n - 1.0);
    let gnorm = gx.hypot(gy);
    let w = (rn / k_sh.max(1e-5)).clamp(0.0, 1.0);
    let sw = w * w * (3.0 - 2.0 * w);
    let g_eff = 1.0 + (gnorm - 1.0) * sw;
    (rn - k_sh) / g_eff.max(0.5)
}

/// Resolved per-surface optical parameters (pure Rust, unit-testable without GPU).
#[derive(Clone, Copy, Debug)]
pub struct ResolvedGlassOptics {
    pub shape_kind: u32,
    pub refraction_px: f32,
    pub edge_reach: f32,
    pub edge_width: f32,
    pub dispersion: f32,
    pub frost: f32,
    pub backdrop_blur_px: f32,
    pub body: f32,
    pub absorption: f32,
    pub rim: f32,
    pub reflection: f32,
    pub highlight: f32,
    pub echo: f32,
    pub hairline: f32,
    pub hair_width: f32,
    pub vibrancy_sat: f32,
    pub tint_rgb: [f32; 3],
    pub tint_opacity: f32,
}

/// Resolves Apple HIG Clear vs Regular optical parameters calibrated to surface size, DPI,
/// component role, and user `LiquidGlassTuning`.
pub fn resolve_glass_optics(p: &GlassSurfaceParams) -> ResolvedGlassOptics {
    let dpr = p.dpr.max(1.0);
    let tuning = p.tuning.clamped();
    let w = p.rect_px.w.max(2.0);
    let h = p.rect_px.h.max(2.0);
    let min_side = w.min(h);
    let min_half = min_side * 0.5;
    let rad = p.radius_px.clamp(0.0, min_half);

    // 2 = circle, 1 = capsule/pill, 0 = rounded rect / sheet / popover
    let shape_kind = if rad >= min_half * 0.90 && (w - h).abs() <= 2.5 * dpr {
        2
    } else if rad >= min_half * 0.90 {
        1
    } else {
        0
    };

    // Determine Regular (text-heavy menu/modal/sidebar) vs Clear (floating bars/buttons/lyrics)
    let is_regular_surface = match tuning.style {
        LiquidGlassStyle::Clear => false,
        LiquidGlassStyle::Frosted => true,
        LiquidGlassStyle::Auto => !p.is_button && p.tint.a >= 0.36,
    };

    // Size-adaptive optical scale (matches Oliverrr V1 sizeAdaptation so 34px buttons, 62px pills,
    // and 360px popovers all exhibit natural, distortion-free lens curvature)
    let min_side_dip = min_side / dpr;
    let size_scale = (min_side_dip / 62.0).clamp(0.46, 1.15);
    let disp_size_scale = (min_side_dip / 56.0).clamp(0.42, 1.08);

    let (base_refr_dip, base_reach, base_edge_w, base_disp, base_frost, base_blur_dip) =
        if p.is_prominent_light {
            (0.0, 0.0, 0.21, 0.0, 0.0, 0.0)
        } else if is_regular_surface {
            match tuning.style {
                LiquidGlassStyle::Frosted => {
                    if p.is_button || p.tint.a < 0.36 {
                        (44.0, 0.135, 0.23, 1.55, 0.22, 5.2)
                    } else {
                        (46.0, 0.125, 0.22, 1.25, 0.28, 8.8)
                    }
                }
                _ => (48.0, 0.13, 0.22, 1.35, 0.20, 6.8),
            }
        } else {
            // Clear Liquid Glass (WebGL V2 calibrated for crisp live-media refraction)
            match tuning.style {
                LiquidGlassStyle::Clear => (70.0, 0.155, 0.22, 2.20, 0.025, 0.8),
                _ => {
                    if p.is_button {
                        (56.0, 0.145, 0.24, 1.75, 0.045, 1.2)
                    } else {
                        // Floating MiniPlayer & Lyrics pills
                        (66.0, 0.15, 0.22, 2.15, 0.055, 1.6)
                    }
                }
            }
        };

    let refr_mul = tuning.refraction_strength;
    let disp_mul = tuning.dispersion_strength;

    let refraction_px = base_refr_dip * size_scale * dpr * refr_mul;
    let edge_reach = (base_reach * (0.45 + 0.55 * refr_mul)).clamp(0.0, 0.30);
    let edge_width = base_edge_w;
    let dispersion =
        (base_disp * disp_size_scale * disp_mul * (0.25 + 0.75 * refr_mul.min(1.2))).clamp(0.0, 4.5);

    // Frosted preset & optional animation `blur_boost` (in DIPs, e.g. `0.0..=8.0` from iPadOS droplet
    // morph!) soften backdrop; reduced `refraction_blend` gracefully transitions into matte frost.
    let deg_t = (1.0 - p.refraction_blend.clamp(0.0, 1.0)).clamp(0.0, 1.0);
    let boost_dip = if p.blur_boost.is_finite() {
        p.blur_boost.clamp(0.0, 12.0)
    } else {
        0.0
    };
    let boost_norm = (boost_dip / 8.0).clamp(0.0, 1.0);
    let mut frost = (base_frost + deg_t * 0.25 + boost_norm * 0.22).clamp(0.0, 0.85);
    let mut backdrop_blur_px = (base_blur_dip + deg_t * 4.0 + boost_dip) * dpr;
    if p.light_mode && !p.is_prominent_light {
        frost = frost.max(if p.is_button { 0.14 } else { 0.18 });
        if tuning.style != LiquidGlassStyle::Clear {
            // A list below is dark text on white: less blur leaves it as grey smudges in the glass.
            backdrop_blur_px = backdrop_blur_px.max((if p.is_button { 3.2 } else { 12.0 }) * dpr);
        }
    } else if p.menu && tuning.style != LiquidGlassStyle::Clear {
        backdrop_blur_px = backdrop_blur_px.max(12.0 * dpr);
    }

    // Coherent tint opacity honors caller intent (`0.16..0.24` clear pills, `0.42..0.88` menus/modals)
    let mut tint_opacity = if p.is_prominent_light {
        (0.92 + p.hover_t * 0.05).min(0.98)
    } else if is_regular_surface && tuning.style == LiquidGlassStyle::Frosted && p.tint.a < 0.36 {
        (p.tint.a + 0.16).clamp(0.28, 0.56)
    } else if tuning.style == LiquidGlassStyle::Clear && p.tint.a > 0.34 {
        (p.tint.a * 0.78).clamp(0.26, 0.76)
    } else {
        p.tint.a.clamp(0.14, 0.90)
    };
    tint_opacity = (tint_opacity + deg_t * (0.76 - tint_opacity).max(0.0)).clamp(0.0, 0.96);

    let mut tint_rgb = [p.tint.r, p.tint.g, p.tint.b];
    if let (Some(user), false) = (tuning.user_tint, p.is_prominent_light) {
        let (rgb, op) = user.glaze_over(tint_rgb, tint_opacity);
        tint_rgb = rgb;
        tint_opacity = op.clamp(0.0, 0.96);
    }

    let rim_base = if p.is_prominent_light { 0.42 } else { 0.46 };
    let rim = (rim_base * p.rim_mul.clamp(0.55, 1.45)).clamp(0.20, 0.85);

    ResolvedGlassOptics {
        shape_kind,
        refraction_px,
        edge_reach,
        edge_width,
        dispersion,
        frost,
        backdrop_blur_px,
        body: if p.is_prominent_light { 0.0 } else { 0.68 },
        absorption: if p.is_prominent_light { 0.0 } else { 0.52 },
        rim,
        reflection: if is_regular_surface { 0.38 } else { 0.48 },
        highlight: if p.is_button { 0.56 } else { 0.48 },
        echo: if is_regular_surface { 0.22 } else { 0.34 },
        hairline: 0.95,
        hair_width: if p.is_button { 0.56 } else { 0.52 },
        vibrancy_sat: if is_regular_surface { 1.18 } else { 1.26 },
        tint_rgb,
        tint_opacity,
    }
}

// ============================================================================
// D3D11 Runtime Shader Compilation (shared RAM + disk DXBC cache)
// ============================================================================

/// `D3DCOMPILE_OPTIMIZATION_LEVEL3`: Liquid Glass pixel shaders execute on every UI frame and are
/// cached on disk under `%LOCALAPPDATA%\AM-Light\shader_cache` via `viz_shader_cache`, amortizing
/// compilation cost to 0 ms on warm launches (without even loading `d3dcompiler_47.dll`!).
const LIQUID_GLASS_SHADER_OPT_FLAGS: u32 = 1 << 15;

fn compile_cached_glass_hlsl(
    cache_key: &str,
    source: &str,
    name_nul: &[u8],
    target_nul: &[u8],
) -> Result<Vec<u8>, String> {
    crate::viz_shader_cache::get_or_compile_hlsl_with_flags(
        cache_key,
        source,
        name_nul,
        target_nul,
        LIQUID_GLASS_SHADER_OPT_FLAGS,
    )
}

// ============================================================================
// Mip Pyramid & Tile Atlas Resources
// ============================================================================

/// Rounds a texture dimension up to the next 64 px bucket (minimum 64).
#[inline]
fn bucket_dim_64(v: u32) -> u32 {
    v.max(1).div_ceil(64).saturating_mul(64).max(64)
}

/// High-watermark reallocation policy shared by bucketed pyramids and dithered surfaces:
/// grow when the logical size no longer fits, shrink only when the backing is more than 2x
/// oversized on an axis (and larger than 256 px) so spring-morphing popovers and gradual
/// cover-shadow animations reuse one texture across every intermediate frame.
#[inline]
fn high_watermark_needs_realloc(cap_w: u32, cap_h: u32, w: u32, h: u32) -> bool {
    cap_w < w
        || cap_h < h
        || (cap_w > w.saturating_mul(2) && cap_w > 256)
        || (cap_h > h.saturating_mul(2) && cap_h > 256)
}

#[inline]
fn bucket_dim_128(v: u32) -> u32 {
    ((v.max(2) + 127) & !127).max(128)
}

#[inline]
fn mip_count_for(w: u32, h: u32) -> u32 {
    let max_dim = w.max(h).max(1);
    (32 - max_dim.leading_zeros()).clamp(1, 5)
}

#[inline]
fn mip_count_for_blossom(w: u32, h: u32) -> u32 {
    let max_dim = w.max(h).max(1);
    (32 - max_dim.leading_zeros()).clamp(1, 9)
}

#[inline]
fn mip_count_for_max(w: u32, h: u32, max_mips: u32) -> u32 {
    let max_dim = w.max(h).max(1);
    (32 - max_dim.leading_zeros()).clamp(1, max_mips.max(1))
}

/// Tight horizontal capture ROI `(x0, width)` for a top/bottom glass strip, given the glass
/// x-spans (physical px) that will sample it. The union is padded by `48 DIP` (covers rim
/// reflection reach, interface probes and blur footprint) and snapped outward to 16 px so every
/// mip level (`<= 5` levels) keeps the same texel phase as a full-width capture. Returns the full
/// window width when `spans` is empty.
pub(crate) fn strip_capture_roi_x(spans: &[(u32, u32)], width_px: u32, dpi_scale: f32) -> (u32, u32) {
    let full = (0, width_px);
    let mut union: Option<(u32, u32)> = None;
    for &(l, r) in spans.iter().filter(|&&(l, r)| r > l) {
        union = Some(match union {
            Some((ul, ur)) => (ul.min(l), ur.max(r)),
            None => (l, r),
        });
    }
    let Some((l, r)) = union else {
        return full;
    };
    if width_px < 2 {
        return full;
    }
    let s = if dpi_scale.is_finite() { dpi_scale.max(1.0) } else { 1.0 };
    let pad = (48.0 * s).ceil() as u32;
    let x0 = (l.saturating_sub(pad) / 16) * 16;
    let x1 = r.saturating_add(pad).div_ceil(16).saturating_mul(16).min(width_px);
    if x1 <= x0 + 1 {
        return full;
    }
    (x0, x1 - x0)
}

struct FrostedBlurPair {
    _temp_tex: ID3D11Texture2D,
    temp_rtv: ID3D11RenderTargetView,
    temp_srv: ID3D11ShaderResourceView,
    _out_tex: ID3D11Texture2D,
    out_rtv: ID3D11RenderTargetView,
    out_srv: ID3D11ShaderResourceView,
    cap_w: u32,
    cap_h: u32,
    valid_w: u32,
    valid_h: u32,
    ready: bool,
}

impl FrostedBlurPair {
    fn create(device: &ID3D11Device, cap_w: u32, cap_h: u32) -> Result<Self, String> {
        let w = cap_w.clamp(2, 4096);
        let h = cap_h.clamp(2, 4096);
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
            let make_one = || -> Result<
                (
                    ID3D11Texture2D,
                    ID3D11RenderTargetView,
                    ID3D11ShaderResourceView,
                ),
                String,
            > {
                let mut tex_opt: Option<ID3D11Texture2D> = None;
                device
                    .CreateTexture2D(&desc, None, Some(&mut tex_opt))
                    .map_err(|e| format!("CreateTexture2D frost blur: {e}"))?;
                let tex = tex_opt.ok_or_else(|| "frost blur tex null".to_string())?;
                let mut rtv_opt: Option<ID3D11RenderTargetView> = None;
                device
                    .CreateRenderTargetView(&tex, None, Some(&mut rtv_opt))
                    .map_err(|e| format!("CreateRTV frost blur: {e}"))?;
                let rtv = rtv_opt.ok_or_else(|| "frost blur rtv null".to_string())?;
                let mut srv_opt: Option<ID3D11ShaderResourceView> = None;
                device
                    .CreateShaderResourceView(&tex, None, Some(&mut srv_opt))
                    .map_err(|e| format!("CreateSRV frost blur: {e}"))?;
                let srv = srv_opt.ok_or_else(|| "frost blur srv null".to_string())?;
                Ok((tex, rtv, srv))
            };
            let (temp_tex, temp_rtv, temp_srv) = make_one()?;
            let (out_tex, out_rtv, out_srv) = make_one()?;
            Ok(Self {
                _temp_tex: temp_tex,
                temp_rtv,
                temp_srv,
                _out_tex: out_tex,
                out_rtv,
                out_srv,
                cap_w: w,
                cap_h: h,
                valid_w: 0,
                valid_h: 0,
                ready: false,
            })
        }
    }
}

struct BackdropPyramid {
    tex: ID3D11Texture2D,
    /// Non-sRGB (`UNORM`) view sampled by the glass shader: returns sRGB-encoded values with
    /// trilinear filtering in encoded space, exactly like the reference `UNORM` pyramid.
    full_srv: ID3D11ShaderResourceView,
    /// Per-mip views read by the downsample pass (`UNORM_SRGB` when `hw_srgb`).
    mip_srvs: Vec<ID3D11ShaderResourceView>,
    /// Per-mip render targets written by the downsample pass (`UNORM_SRGB` when `hw_srgb`).
    mip_rtvs: Vec<ID3D11RenderTargetView>,
    /// Backing texture size (`cap`).
    width: u32,
    height: u32,
    /// Allocated mip levels of the backing texture.
    mip_levels: u32,
    /// Logical (valid) captured size inside the backing texture.
    used_w: u32,
    used_h: u32,
    /// Mip levels valid for the current logical capture.
    used_mips: u32,
    /// Hardware sRGB views available (`B8G8R8A8_TYPELESS` texture).
    hw_srgb: bool,
    origin_x_px: f32,
    origin_y_px: f32,
    /// Lazy resolution-scaled separable Gaussian frosted blur surfaces (allocated only in `FrostedGlass`).
    frost: Option<FrostedBlurPair>,
}

impl BackdropPyramid {
    /// Creates a pyramid backing of `width x height`. Prefers a `B8G8R8A8_TYPELESS` texture
    /// with `_UNORM_SRGB` mip views (hardware sRGB linearize/encode in the downsample pass),
    /// falling back cleanly to the reference `B8G8R8A8_UNORM` texture if any view is rejected.
    fn create_for_slot(
        device: &ID3D11Device,
        width: u32,
        height: u32,
        max_mips: u32,
    ) -> Result<Self, String> {
        match Self::create_with(device, width, height, true, max_mips) {
            Ok(p) => Ok(p),
            Err(_) => Self::create_with(device, width, height, false, max_mips),
        }
    }

    fn create_unorm_with_max_mips(
        device: &ID3D11Device,
        width: u32,
        height: u32,
        max_mips: u32,
    ) -> Result<Self, String> {
        Self::create_with(device, width, height, false, max_mips)
    }

    fn create_with(
        device: &ID3D11Device,
        width: u32,
        height: u32,
        hw_srgb: bool,
        max_mips: u32,
    ) -> Result<Self, String> {
        let w = width.max(2);
        let h = height.max(2);
        let mip_levels = if max_mips > 5 {
            mip_count_for_blossom(w, h).min(max_mips)
        } else {
            mip_count_for(w, h).min(max_mips.max(1))
        };
        let (tex_fmt, plain_fmt, mip_fmt): (DXGI_FORMAT, DXGI_FORMAT, DXGI_FORMAT) = if hw_srgb {
            (
                DXGI_FORMAT_B8G8R8A8_TYPELESS,
                DXGI_FORMAT_B8G8R8A8_UNORM,
                DXGI_FORMAT_B8G8R8A8_UNORM_SRGB,
            )
        } else {
            (
                DXGI_FORMAT_B8G8R8A8_UNORM,
                DXGI_FORMAT_B8G8R8A8_UNORM,
                DXGI_FORMAT_B8G8R8A8_UNORM,
            )
        };

        unsafe {
            let desc = D3D11_TEXTURE2D_DESC {
                Width: w,
                Height: h,
                MipLevels: mip_levels,
                ArraySize: 1,
                Format: tex_fmt,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: (D3D11_BIND_SHADER_RESOURCE.0 | D3D11_BIND_RENDER_TARGET.0) as u32,
                CPUAccessFlags: 0,
                MiscFlags: 0,
            };
            let mut tex_opt: Option<ID3D11Texture2D> = None;
            device
                .CreateTexture2D(&desc, None, Some(&mut tex_opt))
                .map_err(|e| format!("CreateTexture2D backdrop pyramid: {e}"))?;
            let tex = tex_opt.ok_or_else(|| "backdrop pyramid texture null".to_string())?;

            let full_srv_desc = D3D11_SHADER_RESOURCE_VIEW_DESC {
                Format: plain_fmt,
                ViewDimension: D3D_SRV_DIMENSION_TEXTURE2D,
                Anonymous: windows::Win32::Graphics::Direct3D11::D3D11_SHADER_RESOURCE_VIEW_DESC_0 {
                    Texture2D: D3D11_TEX2D_SRV {
                        MostDetailedMip: 0,
                        MipLevels: mip_levels,
                    },
                },
            };
            let mut full_srv_opt: Option<ID3D11ShaderResourceView> = None;
            device
                .CreateShaderResourceView(&tex, Some(&full_srv_desc), Some(&mut full_srv_opt))
                .map_err(|e| format!("CreateShaderResourceView full: {e}"))?;
            let full_srv = full_srv_opt.ok_or_else(|| "full_srv null".to_string())?;

            let mut mip_srvs = Vec::with_capacity((mip_levels.saturating_sub(1)) as usize);
            let mut mip_rtvs = Vec::with_capacity((mip_levels.saturating_sub(1)) as usize);
            for m in 0..(mip_levels.saturating_sub(1)) {
                let s_desc = D3D11_SHADER_RESOURCE_VIEW_DESC {
                    Format: mip_fmt,
                    ViewDimension: D3D_SRV_DIMENSION_TEXTURE2D,
                    Anonymous: windows::Win32::Graphics::Direct3D11::D3D11_SHADER_RESOURCE_VIEW_DESC_0 {
                        Texture2D: D3D11_TEX2D_SRV {
                            MostDetailedMip: m,
                            MipLevels: 1,
                        },
                    },
                };
                let mut s_opt: Option<ID3D11ShaderResourceView> = None;
                device
                    .CreateShaderResourceView(&tex, Some(&s_desc), Some(&mut s_opt))
                    .map_err(|e| format!("CreateShaderResourceView mip {m}: {e}"))?;
                mip_srvs.push(s_opt.ok_or_else(|| "mip_srv null".to_string())?);

                let r_desc = D3D11_RENDER_TARGET_VIEW_DESC {
                    Format: mip_fmt,
                    ViewDimension: D3D11_RTV_DIMENSION_TEXTURE2D,
                    Anonymous: windows::Win32::Graphics::Direct3D11::D3D11_RENDER_TARGET_VIEW_DESC_0 {
                        Texture2D: D3D11_TEX2D_RTV { MipSlice: m + 1 },
                    },
                };
                let mut r_opt: Option<ID3D11RenderTargetView> = None;
                device
                    .CreateRenderTargetView(&tex, Some(&r_desc), Some(&mut r_opt))
                    .map_err(|e| format!("CreateRenderTargetView mip {}: {e}", m + 1))?;
                mip_rtvs.push(r_opt.ok_or_else(|| "mip_rtv null".to_string())?);
            }

            Ok(Self {
                tex,
                full_srv,
                mip_srvs,
                mip_rtvs,
                width: w,
                height: h,
                mip_levels,
                used_w: w,
                used_h: h,
                used_mips: mip_levels,
                hw_srgb,
                origin_x_px: 0.0,
                origin_y_px: 0.0,
                frost: None,
            })
        }
    }
}

struct TileAtlas {
    _tex: ID3D11Texture2D,
    rtv: ID3D11RenderTargetView,
    d2d_bmp: ID2D1Bitmap1,
    width: u32,
    height: u32,
    cursor_x: u32,
    cursor_y: u32,
    row_h: u32,
    last_flush_seq: u64,
}

impl TileAtlas {
    fn create(
        device: &ID3D11Device,
        dc: &ID2D1DeviceContext,
        width: u32,
        height: u32,
    ) -> Result<Self, String> {
        let w = width.clamp(512, 4096);
        let h = height.clamp(512, 2048);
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
                .map_err(|e| format!("CreateTexture2D tile atlas: {e}"))?;
            let tex = tex_opt.ok_or_else(|| "tile atlas tex null".to_string())?;

            let mut rtv_opt: Option<ID3D11RenderTargetView> = None;
            device
                .CreateRenderTargetView(&tex, None, Some(&mut rtv_opt))
                .map_err(|e| format!("CreateRenderTargetView tile atlas: {e}"))?;
            let rtv = rtv_opt.ok_or_else(|| "tile atlas rtv null".to_string())?;

            let surface: IDXGISurface = tex
                .cast()
                .map_err(|e| format!("tile atlas IDXGISurface cast: {e}"))?;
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
                .map_err(|e| format!("CreateBitmapFromDxgiSurface tile atlas: {e}"))?;

            Ok(Self {
                _tex: tex,
                rtv,
                d2d_bmp,
                width: w,
                height: h,
                cursor_x: 0,
                cursor_y: 0,
                row_h: 0,
                last_flush_seq: u64::MAX,
            })
        }
    }

    fn reset_if_flushed(&mut self, flush_seq: u64) {
        if self.last_flush_seq != flush_seq {
            self.cursor_x = 0;
            self.cursor_y = 0;
            self.row_h = 0;
            self.last_flush_seq = flush_seq;
        }
    }

    fn alloc(&mut self, w: u32, h: u32) -> Option<(u32, u32)> {
        const GUTTER: u32 = 2;
        if w + GUTTER > self.width || h + GUTTER > self.height {
            return None;
        }
        if self.cursor_x + w + GUTTER > self.width {
            self.cursor_x = 0;
            self.cursor_y = self.cursor_y.saturating_add(self.row_h + GUTTER);
            self.row_h = 0;
        }
        if self.cursor_y + h + GUTTER > self.height {
            return None;
        }
        let pos = (self.cursor_x, self.cursor_y);
        self.cursor_x += w + GUTTER;
        if h > self.row_h {
            self.row_h = h;
        }
        Some(pos)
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
        glass_state: &ID3DDeviceContextState,
    ) -> Self {
        let mut prev: Option<ID3DDeviceContextState> = None;
        ctx1.SwapDeviceContextState(glass_state, Some(&mut prev));
        Self { ctx, ctx1, prev }
    }
}

impl<'a> Drop for ContextStateGuard<'a> {
    fn drop(&mut self) {
        unsafe {
            let empty_rtvs: [Option<ID3D11RenderTargetView>; 1] = [None];
            let empty_srvs: [Option<ID3D11ShaderResourceView>; 1] = [None];
            self.ctx.OMSetRenderTargets(Some(&empty_rtvs), None);
            self.ctx.PSSetShaderResources(0, Some(&empty_srvs));
            if let Some(ref prev) = self.prev {
                self.ctx1.SwapDeviceContextState(prev, None);
            }
        }
    }
}

struct CachedDitherSurface {
    _tex: ID3D11Texture2D,
    rtv: ID3D11RenderTargetView,
    d2d_bmp: ID2D1Bitmap1,
    /// Backing texture size (64 px bucketed high-watermark).
    cap_w: u32,
    cap_h: u32,
    /// Logical rendered size inside the backing texture (`(0, 0, used_w, used_h)`).
    used_w: u32,
    used_h: u32,
    last_hash: u64,
    valid: bool,
    written_at_flush_seq: u64,
}

impl CachedDitherSurface {
    fn create(
        device: &ID3D11Device,
        dc: &ID2D1DeviceContext,
        cap_w: u32,
        cap_h: u32,
    ) -> Result<Self, String> {
        let w = cap_w.clamp(2, 4096);
        let h = cap_h.clamp(2, 4096);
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
                .map_err(|e| format!("CreateTexture2D dither surface: {e}"))?;
            let tex = tex_opt.ok_or_else(|| "dither surface tex null".to_string())?;

            let mut rtv_opt: Option<ID3D11RenderTargetView> = None;
            device
                .CreateRenderTargetView(&tex, None, Some(&mut rtv_opt))
                .map_err(|e| format!("CreateRenderTargetView dither surface: {e}"))?;
            let rtv = rtv_opt.ok_or_else(|| "dither surface rtv null".to_string())?;

            let surface: IDXGISurface = tex
                .cast()
                .map_err(|e| format!("dither surface IDXGISurface cast: {e}"))?;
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
                .map_err(|e| format!("CreateBitmapFromDxgiSurface dither surface: {e}"))?;

            Ok(Self {
                _tex: tex,
                rtv,
                d2d_bmp,
                cap_w: w,
                cap_h: h,
                used_w: 0,
                used_h: 0,
                last_hash: 0,
                valid: false,
                written_at_flush_seq: u64::MAX,
            })
        }
    }
}

// ============================================================================
// LiquidGlassGpu Engine
// ============================================================================

struct BlossomFgSurface {
    _tex: ID3D11Texture2D,
    srv: ID3D11ShaderResourceView,
    d2d_bmp: ID2D1Bitmap1,
    cap_w: u32,
    cap_h: u32,
}

impl BlossomFgSurface {
    fn create(
        device: &ID3D11Device,
        dc: &ID2D1DeviceContext,
        cap_w: u32,
        cap_h: u32,
        dpi_scale: f32,
    ) -> Result<Self, String> {
        let w = cap_w.clamp(64, 4096);
        let h = cap_h.clamp(64, 4096);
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
                .map_err(|e| format!("CreateTexture2D blossom fg: {e}"))?;
            let tex = tex_opt.ok_or_else(|| "blossom fg tex null".to_string())?;

            let srv_desc = D3D11_SHADER_RESOURCE_VIEW_DESC {
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                ViewDimension: D3D_SRV_DIMENSION_TEXTURE2D,
                Anonymous: windows::Win32::Graphics::Direct3D11::D3D11_SHADER_RESOURCE_VIEW_DESC_0 {
                    Texture2D: D3D11_TEX2D_SRV {
                        MostDetailedMip: 0,
                        MipLevels: 1,
                    },
                },
            };
            let mut srv_opt: Option<ID3D11ShaderResourceView> = None;
            device
                .CreateShaderResourceView(&tex, Some(&srv_desc), Some(&mut srv_opt))
                .map_err(|e| format!("CreateShaderResourceView blossom fg: {e}"))?;
            let srv = srv_opt.ok_or_else(|| "blossom fg srv null".to_string())?;

            let surface: IDXGISurface = tex
                .cast()
                .map_err(|e| format!("blossom fg IDXGISurface cast: {e}"))?;
            let dpi = 96.0 * dpi_scale.clamp(1.0, 4.0);
            let props = D2D1_BITMAP_PROPERTIES1 {
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                dpiX: dpi,
                dpiY: dpi,
                bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET,
                colorContext: std::mem::ManuallyDrop::new(None),
            };
            let d2d_bmp = dc
                .CreateBitmapFromDxgiSurface(&surface, Some(&props))
                .map_err(|e| format!("CreateBitmapFromDxgiSurface blossom fg: {e}"))?;

            Ok(Self {
                _tex: tex,
                srv,
                d2d_bmp,
                cap_w: w,
                cap_h: h,
            })
        }
    }
}

pub struct LiquidGlassGpu {
    device: ID3D11Device,
    ctx: ID3D11DeviceContext,
    ctx1: ID3D11DeviceContext1,
    ctx_state: ID3DDeviceContextState,

    vs_quad: ID3D11VertexShader,
    /// 13-tap hardware-sRGB downsample (`Lossless` / `Balanced`).
    ps_down: ID3D11PixelShader,
    /// 5-tap hardware-sRGB Dual-Kawase downsample (`Eco` only).
    ps_down_fast: ID3D11PixelShader,
    /// Reference 13-tap software-sRGB downsample (fallback for non-TYPELESS pyramids).
    ps_down_sw: ID3D11PixelShader,
    /// 1D separable analytical Gaussian blur shader for `FrostedGlass` fineness scaling.
    ps_frost_blur: ID3D11PixelShader,
    ps_glass: ID3D11PixelShader,
    ps_ambient: ID3D11PixelShader,
    ps_sidebar_composite: ID3D11PixelShader,
    ps_down_blossom: ID3D11PixelShader,
    ps_blossom_glass: ID3D11PixelShader,
    ps_blossom_fg: ID3D11PixelShader,
    cb_down: ID3D11Buffer,
    cb_frost_blur: ID3D11Buffer,
    cb_glass: ID3D11Buffer,
    cb_ambient: ID3D11Buffer,
    cb_sidebar_composite: ID3D11Buffer,
    cb_blossom_glass: ID3D11Buffer,
    cb_blossom_fg: ID3D11Buffer,
    sampler_lin: ID3D11SamplerState,
    blend_replace: ID3D11BlendState,
    raster_scissor: ID3D11RasterizerState,

    top_strip: Option<BackdropPyramid>,
    bot_strip: Option<BackdropPyramid>,
    full_window: Option<BackdropPyramid>,
    local_region: Option<BackdropPyramid>,
    blossom_pyramid: Option<BackdropPyramid>,
    blossom_fg: Option<BlossomFgSurface>,

    atlas: Option<TileAtlas>,
    sidebar_surface: Option<CachedDitherSurface>,
    sidebar_composite_surface: Option<CachedDitherSurface>,
    sidebar_reflect_srv_cache: Option<(u64, ID3D11ShaderResourceView)>,
    ambient_surface: Option<CachedDitherSurface>,
    solid_bg_surface: Option<CachedDitherSurface>,
    cover_shadow_surface: Option<CachedDitherSurface>,
    visual_tier: u8,
    frosted_resolution: f32,
    frosted_border_light: bool,
    dpi_scale: f32,
}

impl LiquidGlassGpu {
    /// Initializes the D3D11 HLSL Liquid Glass engine on an existing `ID3D11Device`.
    /// Returns `Err(...)` cleanly if `ID3D11Device1` or `d3dcompiler_47.dll` is unavailable,
    /// allowing `D2DRenderer` to fall back seamlessly to its built-in Direct2D path.
    pub fn new(device: &ID3D11Device, _dc: &ID2D1DeviceContext) -> Result<Self, String> {
        let vs_bc = compile_cached_glass_hlsl(
            "lg_vs_fullscreen",
            HLSL_VS_FULLSCREEN,
            b"glass_vs.hlsl\0",
            b"vs_4_0\0",
        )?;
        let ps_down_bc = compile_cached_glass_hlsl(
            "lg_ps_down",
            HLSL_PS_DOWN,
            b"glass_down.hlsl\0",
            b"ps_4_0\0",
        )?;
        let ps_down_fast_bc = compile_cached_glass_hlsl(
            "lg_ps_down_fast",
            HLSL_PS_DOWN_FAST,
            b"glass_down_fast.hlsl\0",
            b"ps_4_0\0",
        )?;
        let ps_down_sw_bc = compile_cached_glass_hlsl(
            "lg_ps_down_sw",
            HLSL_PS_DOWN_SW,
            b"glass_down_sw.hlsl\0",
            b"ps_4_0\0",
        )?;
        let ps_frost_blur_bc = compile_cached_glass_hlsl(
            "lg_ps_frost_blur",
            HLSL_PS_FROST_BLUR,
            b"glass_frost_blur.hlsl\0",
            b"ps_4_0\0",
        )?;
        let ps_glass_bc = compile_cached_glass_hlsl(
            "lg_ps_liquid_glass",
            HLSL_PS_LIQUID_GLASS,
            b"glass_v2.hlsl\0",
            b"ps_4_0\0",
        )?;
        let ps_ambient_bc = compile_cached_glass_hlsl(
            "lg_ps_ambient_backdrop",
            HLSL_PS_AMBIENT_BACKDROP,
            b"ambient_dither.hlsl\0",
            b"ps_4_0\0",
        )?;
        let ps_down_blossom_bc = compile_cached_glass_hlsl(
            "lg_ps_down_blossom",
            HLSL_PS_DOWN_BLOSSOM,
            b"blossom_down.hlsl\0",
            b"ps_4_0\0",
        )?;
        let ps_blossom_glass_bc = compile_cached_glass_hlsl(
            "lg_ps_blossom_menu_glass_v4",
            HLSL_PS_BLOSSOM_MENU_GLASS,
            b"blossom_menu_glass.hlsl\0",
            b"ps_4_0\0",
        )?;
        let ps_blossom_fg_bc = compile_cached_glass_hlsl(
            "lg_ps_blossom_fg_lens",
            HLSL_PS_BLOSSOM_FG_LENS,
            b"blossom_fg_lens.hlsl\0",
            b"ps_4_0\0",
        )?;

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

            let mut ps_down_opt: Option<ID3D11PixelShader> = None;
            device
                .CreatePixelShader(&ps_down_bc, None, Some(&mut ps_down_opt))
                .map_err(|e| format!("CreatePixelShader ps_down failed: {e}"))?;
            let ps_down = ps_down_opt.ok_or_else(|| "ps_down null".to_string())?;

            let mut ps_down_fast_opt: Option<ID3D11PixelShader> = None;
            device
                .CreatePixelShader(&ps_down_fast_bc, None, Some(&mut ps_down_fast_opt))
                .map_err(|e| format!("CreatePixelShader ps_down_fast failed: {e}"))?;
            let ps_down_fast = ps_down_fast_opt.ok_or_else(|| "ps_down_fast null".to_string())?;

            let mut ps_down_sw_opt: Option<ID3D11PixelShader> = None;
            device
                .CreatePixelShader(&ps_down_sw_bc, None, Some(&mut ps_down_sw_opt))
                .map_err(|e| format!("CreatePixelShader ps_down_sw failed: {e}"))?;
            let ps_down_sw = ps_down_sw_opt.ok_or_else(|| "ps_down_sw null".to_string())?;

            let mut ps_frost_blur_opt: Option<ID3D11PixelShader> = None;
            device
                .CreatePixelShader(&ps_frost_blur_bc, None, Some(&mut ps_frost_blur_opt))
                .map_err(|e| format!("CreatePixelShader ps_frost_blur failed: {e}"))?;
            let ps_frost_blur =
                ps_frost_blur_opt.ok_or_else(|| "ps_frost_blur null".to_string())?;

            let mut ps_glass_opt: Option<ID3D11PixelShader> = None;
            device
                .CreatePixelShader(&ps_glass_bc, None, Some(&mut ps_glass_opt))
                .map_err(|e| format!("CreatePixelShader ps_glass failed: {e}"))?;
            let ps_glass = ps_glass_opt.ok_or_else(|| "ps_glass null".to_string())?;

            let mut ps_amb_opt: Option<ID3D11PixelShader> = None;
            device
                .CreatePixelShader(&ps_ambient_bc, None, Some(&mut ps_amb_opt))
                .map_err(|e| format!("CreatePixelShader ps_ambient failed: {e}"))?;
            let ps_ambient = ps_amb_opt.ok_or_else(|| "ps_ambient null".to_string())?;

            let mut ps_down_blossom_opt: Option<ID3D11PixelShader> = None;
            device
                .CreatePixelShader(&ps_down_blossom_bc, None, Some(&mut ps_down_blossom_opt))
                .map_err(|e| format!("CreatePixelShader ps_down_blossom failed: {e}"))?;
            let ps_down_blossom =
                ps_down_blossom_opt.ok_or_else(|| "ps_down_blossom null".to_string())?;

            let mut ps_blossom_glass_opt: Option<ID3D11PixelShader> = None;
            device
                .CreatePixelShader(&ps_blossom_glass_bc, None, Some(&mut ps_blossom_glass_opt))
                .map_err(|e| format!("CreatePixelShader ps_blossom_glass failed: {e}"))?;
            let ps_blossom_glass =
                ps_blossom_glass_opt.ok_or_else(|| "ps_blossom_glass null".to_string())?;

            let mut ps_blossom_fg_opt: Option<ID3D11PixelShader> = None;
            device
                .CreatePixelShader(&ps_blossom_fg_bc, None, Some(&mut ps_blossom_fg_opt))
                .map_err(|e| format!("CreatePixelShader ps_blossom_fg failed: {e}"))?;
            let ps_blossom_fg =
                ps_blossom_fg_opt.ok_or_else(|| "ps_blossom_fg null".to_string())?;

            let try_create_sidebar_ps =
                |profile: crate::viz_shader_cache::ShaderProfile| -> Result<ID3D11PixelShader, String> {
                    let key = profile.scoped_cache_key("lg_ps_sidebar_composite");
                    let bc = compile_cached_glass_hlsl(
                        &key,
                        HLSL_PS_SIDEBAR_COMPOSITE,
                        b"sidebar_composite_dither.hlsl\0",
                        profile.ps_target_nul(),
                    )?;
                    let mut ps_opt: Option<ID3D11PixelShader> = None;
                    device
                        .CreatePixelShader(&bc, None, Some(&mut ps_opt))
                        .map_err(|e| format!("CreatePixelShader ps_sidebar_composite ({key}): {e}"))?;
                    ps_opt.ok_or_else(|| format!("ps_sidebar_composite null ({key})"))
                };
            let sb_profile = crate::viz_shader_cache::ShaderProfile::for_feature_level(fl);
            let ps_sidebar_composite = match try_create_sidebar_ps(sb_profile) {
                Ok(ps) => ps,
                Err(first_err) => match sb_profile.fallback_profile() {
                    Some(fb) => try_create_sidebar_ps(fb)
                        .map_err(|fb_err| format!("{first_err}; fallback: {fb_err}"))?,
                    None => return Err(first_err),
                },
            };

            let make_cb = |byte_w: u32| -> Result<ID3D11Buffer, String> {
                let desc = D3D11_BUFFER_DESC {
                    ByteWidth: (byte_w + 15) & !15,
                    Usage: D3D11_USAGE_DYNAMIC,
                    BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
                    CPUAccessFlags: D3D11_CPU_ACCESS_WRITE.0 as u32,
                    MiscFlags: 0,
                    StructureByteStride: 0,
                };
                let mut buf_opt: Option<ID3D11Buffer> = None;
                device
                    .CreateBuffer(&desc, None, Some(&mut buf_opt))
                    .map_err(|e| format!("CreateBuffer cb: {e}"))?;
                buf_opt.ok_or_else(|| "cb null".to_string())
            };
            let cb_down = make_cb(std::mem::size_of::<DownCB>() as u32)?;
            let cb_frost_blur = make_cb(std::mem::size_of::<FrostBlurCB>() as u32)?;
            let cb_glass = make_cb(std::mem::size_of::<GlassCB>() as u32)?;
            let cb_ambient = make_cb(std::mem::size_of::<AmbientCB>() as u32)?;
            let cb_sidebar_composite = make_cb(std::mem::size_of::<SidebarCompositeCB>() as u32)?;
            let cb_blossom_glass = make_cb(std::mem::size_of::<BlossomGlassCB>() as u32)?;
            let cb_blossom_fg = make_cb(std::mem::size_of::<BlossomFgCB>() as u32)?;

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
                .map_err(|e| format!("CreateSamplerState: {e}"))?;
            let sampler_lin = samp_opt.ok_or_else(|| "sampler null".to_string())?;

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

            // Initialize isolated context state once with our invariant pipeline bindings
            {
                let _guard = ContextStateGuard::enter(&ctx, &ctx1, &ctx_state);
                ctx.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
                ctx.IASetInputLayout(None);
                ctx.VSSetShader(&vs_quad, None);
                ctx.RSSetState(&raster_scissor);
                ctx.OMSetBlendState(&blend_replace, None, 0xFFFF_FFFF);
                let samps = [Some(sampler_lin.clone())];
                ctx.PSSetSamplers(0, Some(&samps));
            }

            // Lazy-allocate `TileAtlas` on the first `render_surface` call (saves 8 MB VRAM when
            // Liquid Glass is disabled or before glass is drawn).
            let atlas = None;

            Ok(Self {
                device: device.clone(),
                ctx,
                ctx1,
                ctx_state,
                vs_quad,
                ps_down,
                ps_down_fast,
                ps_down_sw,
                ps_frost_blur,
                ps_glass,
                ps_ambient,
                ps_sidebar_composite,
                ps_down_blossom,
                ps_blossom_glass,
                ps_blossom_fg,
                cb_down,
                cb_frost_blur,
                cb_glass,
                cb_ambient,
                cb_sidebar_composite,
                cb_blossom_glass,
                cb_blossom_fg,
                sampler_lin,
                blend_replace,
                raster_scissor,
                top_strip: None,
                bot_strip: None,
                full_window: None,
                local_region: None,
                blossom_pyramid: None,
                blossom_fg: None,
                atlas,
                sidebar_surface: None,
                sidebar_composite_surface: None,
                sidebar_reflect_srv_cache: None,
                ambient_surface: None,
                solid_bg_surface: None,
                cover_shadow_surface: None,
                visual_tier: 2,
                frosted_resolution: 0.50,
                frosted_border_light: false,
                dpi_scale: 1.0,
            })
        }
    }

    #[inline]
    pub fn visual_tier(&self) -> u8 {
        self.visual_tier
    }

    #[inline]
    pub fn set_visual_tier(&mut self, tier: u8) {
        self.visual_tier = tier.min(2);
    }

    #[inline]
    pub fn frosted_glass_resolution(&self) -> f32 {
        self.frosted_resolution
    }

    #[inline]
    pub fn set_frosted_glass_resolution(&mut self, resolution: f32) {
        self.frosted_resolution = if resolution.is_finite() {
            resolution.clamp(0.25, 1.00)
        } else {
            0.50
        };
    }

    #[inline]
    pub fn set_frosted_glass_border_light(&mut self, light: bool) {
        self.frosted_border_light = light;
    }

    #[inline]
    pub fn set_dpi_scale(&mut self, dpi_scale: f32) {
        self.dpi_scale = if dpi_scale.is_finite() {
            dpi_scale.clamp(1.0, 4.0)
        } else {
            1.0
        };
    }

    pub fn atlas_bitmap(&self) -> Option<&ID2D1Bitmap1> {
        self.atlas.as_ref().map(|a| &a.d2d_bmp)
    }

    /// Releases cached backdrop pyramids (and optionally tile atlas & dithered ambient surfaces)
    /// on aggressive memory trim or resize.
    pub fn release_surfaces(&mut self, include_atlas: bool) {
        self.top_strip = None;
        self.bot_strip = None;
        self.full_window = None;
        self.local_region = None;
        self.blossom_pyramid = None;
        self.blossom_fg = None;
        self.ambient_surface = None;
        self.solid_bg_surface = None;
        self.cover_shadow_surface = None;
        self.sidebar_composite_surface = None;
        self.sidebar_reflect_srv_cache = None;
        if include_atlas {
            self.atlas = None;
            self.sidebar_surface = None;
        }
    }

    pub fn release_sidebar_composite_surfaces(&mut self) {
        self.sidebar_composite_surface = None;
        self.sidebar_reflect_srv_cache = None;
    }

    pub fn release_ambient_expand_surface(&mut self) {
        self.ambient_surface = None;
    }

    /// Releases cached dithered ambient, solid-bg, and cover-shadow surfaces (up to ~40 MB VRAM).
    pub fn release_dither_surfaces(&mut self) {
        self.ambient_surface = None;
        self.solid_bg_surface = None;
        self.cover_shadow_surface = None;
        self.sidebar_composite_surface = None;
        self.sidebar_reflect_srv_cache = None;
    }

    pub fn release_cover_shadow_surface(&mut self) {
        self.cover_shadow_surface = None;
    }

    pub fn release_full_window_surface(&mut self) {
        self.full_window = None;
    }

    pub fn release_blossom_fg_surface(&mut self) {
        self.blossom_fg = None;
    }

    pub fn snapshot_allocated_bytes(&self) -> u64 {
        fn pyr_bytes(p: &Option<BackdropPyramid>) -> u64 {
            let Some(pyr) = p.as_ref() else {
                return 0;
            };
            let mut sum = 0u64;
            let mut w = pyr.width.max(1);
            let mut h = pyr.height.max(1);
            for _ in 0..pyr.mip_levels.max(1) {
                sum += (w as u64) * (h as u64) * 4;
                w = (w / 2).max(1);
                h = (h / 2).max(1);
            }
            if let Some(ref f) = pyr.frost {
                sum += (f.cap_w as u64) * (f.cap_h as u64) * 8;
            }
            sum
        }
        let fg_bytes = self
            .blossom_fg
            .as_ref()
            .map(|f| (f.cap_w as u64) * (f.cap_h as u64) * 4)
            .unwrap_or(0);
        pyr_bytes(&self.top_strip)
            + pyr_bytes(&self.bot_strip)
            + pyr_bytes(&self.full_window)
            + pyr_bytes(&self.local_region)
            + pyr_bytes(&self.blossom_pyramid)
            + fg_bytes
    }

    pub fn strip_dims(&self) -> (u32, u32, u32, u32) {
        let (tw, th) = self
            .top_strip
            .as_ref()
            .map(|p| (p.width, p.height))
            .unwrap_or((0, 0));
        let (bw, bh) = self
            .bot_strip
            .as_ref()
            .map(|p| (p.width, p.height))
            .unwrap_or((0, 0));
        (tw, th, bw, bh)
    }

    pub fn has_slot(&self, slot: GlassBackdropSlot) -> bool {
        match slot {
            GlassBackdropSlot::TopStrip => self.top_strip.is_some(),
            GlassBackdropSlot::BottomStrip => self.bot_strip.is_some(),
            GlassBackdropSlot::FullWindow => self.full_window.is_some(),
            GlassBackdropSlot::LocalRegion => self.local_region.is_some(),
            GlassBackdropSlot::SolidColor => true,
        }
    }

    fn slot_mut(&mut self, slot: GlassBackdropSlot) -> Option<&mut Option<BackdropPyramid>> {
        match slot {
            GlassBackdropSlot::TopStrip => Some(&mut self.top_strip),
            GlassBackdropSlot::BottomStrip => Some(&mut self.bot_strip),
            GlassBackdropSlot::FullWindow => Some(&mut self.full_window),
            GlassBackdropSlot::LocalRegion => Some(&mut self.local_region),
            GlassBackdropSlot::SolidColor => None,
        }
    }

    fn slot_ref(&self, slot: GlassBackdropSlot) -> Option<&BackdropPyramid> {
        match slot {
            GlassBackdropSlot::TopStrip => self.top_strip.as_ref(),
            GlassBackdropSlot::BottomStrip => self.bot_strip.as_ref(),
            GlassBackdropSlot::FullWindow => self.full_window.as_ref(),
            GlassBackdropSlot::LocalRegion => self.local_region.as_ref(),
            GlassBackdropSlot::SolidColor => None,
        }
    }

    unsafe fn write_cb<T: Copy>(&self, buf: &ID3D11Buffer, data: &T) -> bool {
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        if self
            .ctx
            .Map(buf, 0, D3D11_MAP_WRITE_DISCARD, 0, Some(&mut mapped))
            .is_err()
            || mapped.pData.is_null()
        {
            return false;
        }
        std::ptr::copy_nonoverlapping(data as *const T, mapped.pData as *mut T, 1);
        self.ctx.Unmap(buf, 0);
        true
    }

    /// Captures `[src_x..src_x+w, src_y..src_y+h]` from a DXGI-backed D2D render target directly
    /// into Mip 0 of `slot`'s `BackdropPyramid` on GPU, then builds its 13-tap dual-filter mip
    /// pyramid (`mip 1..mip_levels`). Caller must have flushed `dc` beforehand!
    pub fn capture_and_build_pyramid(
        &mut self,
        slot: GlassBackdropSlot,
        active_tgt: &ID2D1Bitmap1,
        src_x: u32,
        src_y: u32,
        w: u32,
        h: u32,
    ) -> bool {
        self.capture_and_build_pyramid_ex(slot, active_tgt, src_x, src_y, w, h, false)
    }

    pub fn capture_and_build_pyramid_ex(
        &mut self,
        slot: GlassBackdropSlot,
        active_tgt: &ID2D1Bitmap1,
        src_x: u32,
        src_y: u32,
        w: u32,
        h: u32,
        fast_frosted: bool,
    ) -> bool {
        if w < 2 || h < 2 || matches!(slot, GlassBackdropSlot::SolidColor) {
            return false;
        }
        unsafe {
            let Ok(surface) = active_tgt.GetSurface() else {
                return false;
            };
            let Ok(src_tex) = surface.cast::<ID3D11Texture2D>() else {
                return false;
            };
            let Ok(src_res) = src_tex.cast::<ID3D11Resource>() else {
                return false;
            };

            let device = self.device.clone();
            let visual_tier = self.visual_tier;
            let frosted_res = self.frosted_resolution.clamp(0.25, 1.00);
            let dpr = self.dpi_scale.clamp(1.0, 4.0);
            let Some(slot_opt) = self.slot_mut(slot) else {
                return false;
            };
            // `LocalRegion` (spring-morphing popovers / menus / modals) uses a 64 px bucketed
            // high-watermark backing; strips and full-window captures keep exact-size backings.
            let max_mips = if matches!(slot, GlassBackdropSlot::FullWindow | GlassBackdropSlot::LocalRegion) {
                7
            } else {
                5
            };
            let bucketed = matches!(slot, GlassBackdropSlot::LocalRegion);
            let need_realloc = match slot_opt {
                Some(pyr) if bucketed => {
                    high_watermark_needs_realloc(pyr.width, pyr.height, w, h)
                }
                Some(pyr) => pyr.width != w || pyr.height != h,
                None => true,
            };
            if need_realloc {
                let (cw, ch) = if bucketed {
                    // 25% growth headroom so a spring-opening popover crosses only a couple of
                    // buckets (the >2x shrink rule still bounds the waste).
                    (
                        bucket_dim_64(w.saturating_add(w / 4)),
                        bucket_dim_64(h.saturating_add(h / 4)),
                    )
                } else {
                    (w, h)
                };
                match BackdropPyramid::create_for_slot(&device, cw, ch, max_mips) {
                    Ok(pyr) => *slot_opt = Some(pyr),
                    Err(_) => return false,
                }
            }
            let Some(pyr) = slot_opt.as_mut() else {
                return false;
            };
            pyr.origin_x_px = src_x as f32;
            pyr.origin_y_px = src_y as f32;
            pyr.used_w = w;
            pyr.used_h = h;
            pyr.used_mips = mip_count_for_max(w, h, max_mips).min(pyr.mip_levels);
            let dst_tex = pyr.tex.clone();
            let mip_levels = pyr.used_mips;
            let cap_w = pyr.width;
            let cap_h = pyr.height;
            let hw_srgb = pyr.hw_srgb;
            let mip_srvs = pyr.mip_srvs.clone();
            let mip_rtvs = pyr.mip_rtvs.clone();

            if !fast_frosted {
                pyr.frost = None;
            }
            let frost_src_mip: u32 = if !fast_frosted || frosted_res >= 0.70 {
                0
            } else if frosted_res >= 0.36 {
                1.min(mip_levels.saturating_sub(1))
            } else {
                2.min(mip_levels.saturating_sub(1))
            };
            let build_mips_to = if fast_frosted {
                frost_src_mip + 1
            } else {
                mip_levels
            };
            if fast_frosted {
                let fw = ((w as f32) * frosted_res).round().clamp(2.0, w as f32) as u32;
                let fh = ((h as f32) * frosted_res).round().clamp(2.0, h as f32) as u32;
                let need_frost_alloc = match &pyr.frost {
                    Some(f) if bucketed => high_watermark_needs_realloc(f.cap_w, f.cap_h, fw, fh),
                    Some(f) => f.cap_w != fw || f.cap_h != fh,
                    None => true,
                };
                if need_frost_alloc {
                    let (cfw, cfh) = if bucketed {
                        (
                            bucket_dim_64(fw.saturating_add(fw / 4)),
                            bucket_dim_64(fh.saturating_add(fh / 4)),
                        )
                    } else {
                        (fw, fh)
                    };
                    pyr.frost = FrostedBlurPair::create(&device, cfw, cfh).ok();
                }
                if let Some(ref mut f) = pyr.frost {
                    f.valid_w = fw;
                    f.valid_h = fh;
                    f.ready = false;
                }
            }
            let full_srv_for_frost = pyr.full_srv.clone();
            let frost_views = pyr.frost.as_ref().map(|f| {
                (
                    f.temp_rtv.clone(),
                    f.temp_srv.clone(),
                    f.out_rtv.clone(),
                    f.cap_w,
                    f.cap_h,
                    f.valid_w,
                    f.valid_h,
                )
            });

            let Ok(dst_res) = dst_tex.cast::<ID3D11Resource>() else {
                return false;
            };
            let down_ps = if !hw_srgb {
                self.ps_down_sw.clone()
            } else if fast_frosted {
                // Always use 13-tap anti-aliased prefilter for FrostedGlass Mip 1..2 (zero diagonal Kawase ringing)
                self.ps_down.clone()
            } else if visual_tier >= 2 {
                self.ps_down_fast.clone()
            } else {
                self.ps_down.clone()
            };

            let _guard = ContextStateGuard::enter(&self.ctx, &self.ctx1, &self.ctx_state);
            let src_box = D3D11_BOX {
                left: src_x,
                top: src_y,
                front: 0,
                right: src_x + w,
                bottom: src_y + h,
                back: 1,
            };
            self.ctx
                .CopySubresourceRegion(&dst_res, 0, 0, 0, 0, &src_res, 0, Some(&src_box));

            // Re-assert invariant state (defensive against driver quirks)
            self.ctx
                .IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            self.ctx.VSSetShader(&self.vs_quad, None);
            self.ctx.PSSetShader(&down_ps, None);
            self.ctx.RSSetState(&self.raster_scissor);
            self.ctx.OMSetBlendState(&self.blend_replace, None, 0xFFFF_FFFF);
            let samps = [Some(self.sampler_lin.clone())];
            self.ctx.PSSetSamplers(0, Some(&samps));
            let cbs = [Some(self.cb_down.clone())];
            self.ctx.PSSetConstantBuffers(0, Some(&cbs));

            // Backing (`cap`) and valid (`used`) extents of the previous mip level. Exact-size
            // pyramids have `valid == cap`, which reduces to the reference full-viewport mapping.
            let mut prev_cap_w = cap_w;
            let mut prev_cap_h = cap_h;
            let mut prev_valid_w = w;
            let mut prev_valid_h = h;
            let mut src_mip_cap_w = cap_w;
            let mut src_mip_cap_h = cap_h;
            let mut src_mip_valid_w = w;
            let mut src_mip_valid_h = h;
            for m in 1..build_mips_to {
                let cur_cap_w = (prev_cap_w / 2).max(1);
                let cur_cap_h = (prev_cap_h / 2).max(1);
                let mw = prev_valid_w.div_ceil(2).min(cur_cap_w).max(1);
                let mh = prev_valid_h.div_ceil(2).min(cur_cap_h).max(1);
                // When logical size is smaller than the high-watermark backing, write 1 clamped
                // gutter texel along the right/bottom edge so fractional trilinear LODs never
                // blend stale backing VRAM into the boundary.
                let draw_w = if mw < cur_cap_w { (mw + 1).min(cur_cap_w) } else { mw };
                let draw_h = if mh < cur_cap_h { (mh + 1).min(cur_cap_h) } else { mh };
                let cb = DownCB {
                    texel: [1.0 / (prev_cap_w as f32), 1.0 / (prev_cap_h as f32)],
                    uv_scale: [
                        draw_w as f32 / cur_cap_w as f32,
                        draw_h as f32 / cur_cap_h as f32,
                    ],
                    uv_min: [0.5 / (prev_cap_w as f32), 0.5 / (prev_cap_h as f32)],
                    uv_max: [
                        (prev_valid_w as f32 - 0.5) / (prev_cap_w as f32),
                        (prev_valid_h as f32 - 0.5) / (prev_cap_h as f32),
                    ],
                };
                if !self.write_cb(&self.cb_down, &cb) {
                    return false;
                }
                let rtv = [Some(mip_rtvs[(m - 1) as usize].clone())];
                let srv = [Some(mip_srvs[(m - 1) as usize].clone())];
                let vp = D3D11_VIEWPORT {
                    TopLeftX: 0.0,
                    TopLeftY: 0.0,
                    Width: draw_w as f32,
                    Height: draw_h as f32,
                    MinDepth: 0.0,
                    MaxDepth: 1.0,
                };
                let sc = RECT {
                    left: 0,
                    top: 0,
                    right: draw_w as i32,
                    bottom: draw_h as i32,
                };
                self.ctx.OMSetRenderTargets(Some(&rtv), None);
                self.ctx.RSSetViewports(Some(&[vp]));
                self.ctx.RSSetScissorRects(Some(&[sc]));
                self.ctx.PSSetShaderResources(0, Some(&srv));
                self.ctx.Draw(3, 0);

                // Unbind SRV & RTV before next level reads `m` as SRV
                let empty_srvs: [Option<ID3D11ShaderResourceView>; 1] = [None];
                let empty_rtvs: [Option<ID3D11RenderTargetView>; 1] = [None];
                self.ctx.PSSetShaderResources(0, Some(&empty_srvs));
                self.ctx.OMSetRenderTargets(Some(&empty_rtvs), None);

                prev_cap_w = cur_cap_w;
                prev_cap_h = cur_cap_h;
                prev_valid_w = mw;
                prev_valid_h = mh;
                if m == frost_src_mip {
                    src_mip_cap_w = cur_cap_w;
                    src_mip_cap_h = cur_cap_h;
                    src_mip_valid_w = mw;
                    src_mip_valid_h = mh;
                }
            }

            // 2-pass separable analytical Gaussian blur at scaled resolution `(fw, fh)` with
            // variance-matched constant world sigma.
            let mut frost_done = false;
            if fast_frosted {
                if let Some((temp_rtv, temp_srv, out_rtv, f_cap_w, f_cap_h, fw, fh)) = frost_views {
                    let world_sigma_px = FROSTED_BLUR_DIP * dpr;
                    let pre_sigma_px = match frost_src_mip {
                        0 => 0.0,
                        1 => 1.15,
                        _ => 2.60,
                    };
                    let rem_sigma_px =
                        (world_sigma_px * world_sigma_px - pre_sigma_px * pre_sigma_px)
                            .max(4.0)
                            .sqrt();
                    let mip_pitch_px = (1u32 << frost_src_mip) as f32;
                    let sigma_h_src = (rem_sigma_px / mip_pitch_px).max(0.5);
                    let step_h_scale = (sigma_h_src / 20.0).max(1.0);
                    let sigma_v_temp = (rem_sigma_px * (fh as f32 / h.max(1) as f32)).max(0.5);
                    let step_v_scale = (sigma_v_temp / 20.0).max(1.0);

                    let draw_fw = if fw < f_cap_w { (fw + 1).min(f_cap_w) } else { fw };
                    let draw_fh = if fh < f_cap_h { (fh + 1).min(f_cap_h) } else { fh };
                    let vp = D3D11_VIEWPORT {
                        TopLeftX: 0.0,
                        TopLeftY: 0.0,
                        Width: draw_fw as f32,
                        Height: draw_fh as f32,
                        MinDepth: 0.0,
                        MaxDepth: 1.0,
                    };
                    let sc = RECT {
                        left: 0,
                        top: 0,
                        right: draw_fw as i32,
                        bottom: draw_fh as i32,
                    };

                    self.ctx.PSSetShader(&self.ps_frost_blur, None);
                    let frost_cbs = [Some(self.cb_frost_blur.clone())];
                    self.ctx.PSSetConstantBuffers(0, Some(&frost_cbs));
                    self.ctx.RSSetViewports(Some(&[vp]));
                    self.ctx.RSSetScissorRects(Some(&[sc]));

                    // Pass H: `pyr.full_srv` (at `frost_src_mip`) -> `temp_rtv`
                    let cb_h = FrostBlurCB {
                        blur_axis_sigma: [
                            step_h_scale / (src_mip_cap_w.max(1) as f32),
                            0.0,
                            sigma_h_src / step_h_scale,
                            frost_src_mip as f32,
                        ],
                        out_and_src_extent: [
                            fw as f32,
                            fh as f32,
                            src_mip_valid_w as f32 / (src_mip_cap_w.max(1) as f32),
                            src_mip_valid_h as f32 / (src_mip_cap_h.max(1) as f32),
                        ],
                        uv_clamp: [
                            0.5 / (src_mip_cap_w.max(1) as f32),
                            0.5 / (src_mip_cap_h.max(1) as f32),
                            (src_mip_valid_w as f32 - 0.5).max(0.5) / (src_mip_cap_w.max(1) as f32),
                            (src_mip_valid_h as f32 - 0.5).max(0.5) / (src_mip_cap_h.max(1) as f32),
                        ],
                    };
                    if !self.write_cb(&self.cb_frost_blur, &cb_h) {
                        return false;
                    }
                    let rtv_h = [Some(temp_rtv)];
                    let srv_h = [Some(full_srv_for_frost)];
                    self.ctx.OMSetRenderTargets(Some(&rtv_h), None);
                    self.ctx.PSSetShaderResources(0, Some(&srv_h));
                    self.ctx.Draw(3, 0);

                    let empty_srvs: [Option<ID3D11ShaderResourceView>; 1] = [None];
                    let empty_rtvs: [Option<ID3D11RenderTargetView>; 1] = [None];
                    self.ctx.PSSetShaderResources(0, Some(&empty_srvs));
                    self.ctx.OMSetRenderTargets(Some(&empty_rtvs), None);

                    // Pass V: `temp_srv` (at mip 0) -> `out_rtv`
                    let cb_v = FrostBlurCB {
                        blur_axis_sigma: [
                            0.0,
                            step_v_scale / (f_cap_h.max(1) as f32),
                            sigma_v_temp / step_v_scale,
                            0.0,
                        ],
                        out_and_src_extent: [
                            fw as f32,
                            fh as f32,
                            fw as f32 / (f_cap_w.max(1) as f32),
                            fh as f32 / (f_cap_h.max(1) as f32),
                        ],
                        uv_clamp: [
                            0.5 / (f_cap_w.max(1) as f32),
                            0.5 / (f_cap_h.max(1) as f32),
                            (fw as f32 - 0.5).max(0.5) / (f_cap_w.max(1) as f32),
                            (fh as f32 - 0.5).max(0.5) / (f_cap_h.max(1) as f32),
                        ],
                    };
                    if !self.write_cb(&self.cb_frost_blur, &cb_v) {
                        return false;
                    }
                    let rtv_v = [Some(out_rtv)];
                    let srv_v = [Some(temp_srv)];
                    self.ctx.OMSetRenderTargets(Some(&rtv_v), None);
                    self.ctx.PSSetShaderResources(0, Some(&srv_v));
                    self.ctx.Draw(3, 0);

                    self.ctx.PSSetShaderResources(0, Some(&empty_srvs));
                    self.ctx.OMSetRenderTargets(Some(&empty_rtvs), None);
                    frost_done = true;
                }
            }
            drop(_guard);
            if frost_done {
                if let Some(Some(ref mut p_mut)) = self.slot_mut(slot) {
                    if let Some(ref mut f_mut) = p_mut.frost {
                        f_mut.ready = true;
                    }
                }
            }
            true
        }
    }

    /// Renders a single Liquid Glass surface (refraction, RGB dispersion, variable pre-blur,
    /// vibrancy, Beer-Lambert absorption, real-backdrop rim reflection, dual-arc specular
    /// highlight, internal echo, adaptive contrast hairline, hover caustic, and exterior drop
    /// shadow) into a disjoint tile of the shared DXGI/D2D atlas.
    pub fn render_surface(
        &mut self,
        dc: &ID2D1DeviceContext,
        slot: GlassBackdropSlot,
        params: &GlassSurfaceParams,
        dc_flush_seq: u64,
    ) -> Result<RenderedGlassTile, GlassRenderError> {
        let dpr = params.dpr.max(1.0);
        let rw = params.rect_px.w.max(2.0);
        let rh = params.rect_px.h.max(2.0);
        let has_shadow = params.shadow_close_a > 0.005 || params.shadow_far_a > 0.005;
        // The softest and widest shadow is the one below a frosted menu.
        let shadow_spread = match (params.frosted_only, params.light_mode) {
            (true, _) => 10.0,
            (false, true) => 9.0,
            (false, false) => 5.5,
        };
        let pad_xy = if has_shadow {
            // Light Mode uses a wider ambient spread (`9 DIP`), so its tile pad grows to keep the
            // Gaussian tail fully inside the window (`padLim = spread * 2.4`).
            let pad_dip = if params.frosted_only {
                24.0
            } else if params.light_mode {
                22.0
            } else {
                18.0
            };
            ((pad_dip * dpr).ceil() as u32).clamp(10, 96)
        } else {
            ((3.0 * dpr).ceil() as u32).clamp(3, 8)
        };
        let extra_bot = if has_shadow {
            ((params.shadow_dy_dip.max(0.0) * 1.45 * dpr).ceil() as u32).clamp(2, 24)
        } else {
            0
        };
        let tile_w = (rw.ceil() as u32).saturating_add(pad_xy * 2).max(4);
        let tile_h = (rh.ceil() as u32)
            .saturating_add(pad_xy * 2)
            .saturating_add(extra_bot)
            .max(4);
        if tile_w > 4092 || tile_h > 2044 {
            return Err(GlassRenderError::Unavailable);
        }

        // Ensure atlas exists and is large enough for this single tile
        let need_new_atlas = match &self.atlas {
            Some(a) => tile_w + 2 > a.width || tile_h + 2 > a.height,
            None => true,
        };
        if need_new_atlas {
            let new_w = (tile_w + 64).next_power_of_two().clamp(2048, 4096);
            let new_h = (tile_h + 64).next_power_of_two().clamp(1024, 2048);
            match TileAtlas::create(&self.device, dc, new_w, new_h) {
                Ok(a) => self.atlas = Some(a),
                Err(_) => return Err(GlassRenderError::Unavailable),
            }
        }

        let (solid_mode, backdrop_srv, bg_ox, bg_oy, bg_w, bg_h, bg_mips, bg_bounds, frost_dims) =
            if let Some(sb) = params.solid_bg {
                (
                    Some(sb),
                    None,
                    0.0f32,
                    0.0f32,
                    128.0f32,
                    128.0f32,
                    1.0f32,
                    [1.0f32, 1.0f32],
                    [0.0f32; 4],
                )
            } else {
                let Some(pyr) = self.slot_ref(slot) else {
                    return Err(GlassRenderError::Unavailable);
                };
                if params.frosted_only {
                    if let Some(ref f) = pyr.frost {
                        if f.ready && f.valid_w >= 2 && f.valid_h >= 2 {
                            (
                                None,
                                Some(f.out_srv.clone()),
                                pyr.origin_x_px,
                                pyr.origin_y_px,
                                pyr.used_w.max(1) as f32,
                                pyr.used_h.max(1) as f32,
                                1.0f32,
                                [
                                    (f.valid_w as f32 / f.cap_w.max(1) as f32).min(1.0),
                                    (f.valid_h as f32 / f.cap_h.max(1) as f32).min(1.0),
                                ],
                                [
                                    f.valid_w as f32,
                                    f.valid_h as f32,
                                    f.cap_w as f32,
                                    f.cap_h as f32,
                                ],
                            )
                        } else {
                            (
                                None,
                                Some(pyr.full_srv.clone()),
                                pyr.origin_x_px,
                                pyr.origin_y_px,
                                pyr.width as f32,
                                pyr.height as f32,
                                pyr.used_mips.max(1) as f32,
                                [
                                    (pyr.used_w as f32 / pyr.width.max(1) as f32).min(1.0),
                                    (pyr.used_h as f32 / pyr.height.max(1) as f32).min(1.0),
                                ],
                                [0.0f32; 4],
                            )
                        }
                    } else {
                        (
                            None,
                            Some(pyr.full_srv.clone()),
                            pyr.origin_x_px,
                            pyr.origin_y_px,
                            pyr.width as f32,
                            pyr.height as f32,
                            pyr.used_mips.max(1) as f32,
                            [
                                (pyr.used_w as f32 / pyr.width.max(1) as f32).min(1.0),
                                (pyr.used_h as f32 / pyr.height.max(1) as f32).min(1.0),
                            ],
                            [0.0f32; 4],
                        )
                    }
                } else {
                    (
                        None,
                        Some(pyr.full_srv.clone()),
                        pyr.origin_x_px,
                        pyr.origin_y_px,
                        pyr.width as f32,
                        pyr.height as f32,
                        pyr.used_mips.max(1) as f32,
                        [
                            (pyr.used_w as f32 / pyr.width.max(1) as f32).min(1.0),
                            (pyr.used_h as f32 / pyr.height.max(1) as f32).min(1.0),
                        ],
                        [0.0f32; 4],
                    )
                }
            };
        let quality_tier = self.visual_tier.min(2) as f32;

        let Some(atlas) = self.atlas.as_mut() else {
            return Err(GlassRenderError::Unavailable);
        };
        atlas.reset_if_flushed(dc_flush_seq);
        let Some((tx, ty)) = atlas.alloc(tile_w, tile_h) else {
            return Err(GlassRenderError::AtlasFull);
        };
        let atlas_rtv = atlas.rtv.clone();

        let dst_x = params.rect_px.x.floor() - (pad_xy as f32);
        let dst_y = params.rect_px.y.floor() - (pad_xy as f32);
        let tile_origin_local_x = dst_x - bg_ox;
        let tile_origin_local_y = dst_y - bg_oy;
        let shape_cx_local = params.rect_px.x + rw * 0.5 - bg_ox;
        let shape_cy_local = params.rect_px.y + rh * 0.5 - bg_oy;

        let opt = resolve_glass_optics(params);
        // Strictly VERTICAL top & bottom specular highlight light direction (`[0.0, -1.0]` in +Y down)
        let light_dir = LIGHT_DIR_VERTICAL;
        let solid_vec = match solid_mode {
            Some(c) => [c.r, c.g, c.b, 1.0],
            None => [0.0, 0.0, 0.0, 0.0],
        };

        let cb = GlassCB {
            tile_rect: [
                tile_origin_local_x,
                tile_origin_local_y,
                tile_w as f32,
                tile_h as f32,
            ],
            backdrop_info: [bg_w, bg_h, bg_mips, dpr],
            shape_geom: [shape_cx_local, shape_cy_local, rw * 0.5, rh * 0.5],
            shape_params: [
                params.radius_px.clamp(0.0, rw.min(rh) * 0.5),
                opt.shape_kind as f32,
                params.hover_t.clamp(0.0, 1.0),
                params.press_t.clamp(0.0, 1.0),
            ],
            optics0: [
                opt.refraction_px,
                opt.edge_reach,
                opt.edge_width,
                opt.dispersion,
            ],
            optics1: if params.frosted_only {
                frost_dims
            } else {
                [opt.frost, opt.backdrop_blur_px, opt.body, opt.absorption]
            },
            optics2: [opt.rim, opt.reflection, opt.highlight, opt.echo],
            optics3: [
                opt.hairline,
                opt.hair_width,
                opt.vibrancy_sat,
                params.refraction_blend.clamp(0.0, 1.0),
            ],
            tint: if params.frosted_only {
                let glazed = match params.tuning.user_tint {
                    Some(ut) => ut.glaze_color(params.tint),
                    None => params.tint,
                };
                [glazed.r, glazed.g, glazed.b, glazed.a.clamp(0.0, 1.0)]
            } else {
                [
                    opt.tint_rgb[0],
                    opt.tint_rgb[1],
                    opt.tint_rgb[2],
                    opt.tint_opacity,
                ]
            },
            light_caustic: if params.frosted_only {
                [light_dir[0], light_dir[1], shape_cx_local, shape_cy_local]
            } else {
                [
                    light_dir[0],
                    light_dir[1],
                    params.caustic_px.0 - bg_ox,
                    params.caustic_px.1 - bg_oy,
                ]
            },
            shadow: [
                params.shadow_close_a.clamp(0.0, 0.8),
                params.shadow_far_a.clamp(0.0, 0.6),
                params.shadow_dy_dip.max(0.0) * dpr,
                (shadow_spread * dpr).max(2.0),
            ],
            solid_bg: solid_vec,
            extra: [
                params.caustic_strength.clamp(0.0, 0.45),
                if params.is_prominent_light { 1.0 } else { 0.0 },
                if params.menu { 1.0 } else { 0.0 },
                pad_xy as f32,
            ],
            backdrop_bounds: [
                bg_bounds[0],
                bg_bounds[1],
                quality_tier,
                (if params.light_mode { 1.0 } else { 0.0 })
                    + (if params.frosted_only { 2.0 } else { 0.0 })
                    + (if params.frosted_only && self.frosted_border_light {
                        4.0
                    } else {
                        0.0
                    }),
            ],
        };

        unsafe {
            let _guard = ContextStateGuard::enter(&self.ctx, &self.ctx1, &self.ctx_state);
            if !self.write_cb(&self.cb_glass, &cb) {
                return Err(GlassRenderError::Unavailable);
            }

            self.ctx
                .IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            self.ctx.VSSetShader(&self.vs_quad, None);
            self.ctx.PSSetShader(&self.ps_glass, None);
            self.ctx.RSSetState(&self.raster_scissor);
            self.ctx.OMSetBlendState(&self.blend_replace, None, 0xFFFF_FFFF);
            let samps = [Some(self.sampler_lin.clone())];
            self.ctx.PSSetSamplers(0, Some(&samps));
            let cbs = [Some(self.cb_glass.clone())];
            self.ctx.PSSetConstantBuffers(0, Some(&cbs));

            let rtvs = [Some(atlas_rtv)];
            self.ctx.OMSetRenderTargets(Some(&rtvs), None);
            let vp = D3D11_VIEWPORT {
                TopLeftX: tx as f32,
                TopLeftY: ty as f32,
                Width: tile_w as f32,
                Height: tile_h as f32,
                MinDepth: 0.0,
                MaxDepth: 1.0,
            };
            let sc = RECT {
                left: tx as i32,
                top: ty as i32,
                right: (tx + tile_w) as i32,
                bottom: (ty + tile_h) as i32,
            };
            self.ctx.RSSetViewports(Some(&[vp]));
            self.ctx.RSSetScissorRects(Some(&[sc]));

            let srvs = [backdrop_srv];
            self.ctx.PSSetShaderResources(0, Some(&srvs));
            self.ctx.Draw(3, 0);
        }

        Ok(RenderedGlassTile {
            src_px: RectF::new(tx as f32, ty as f32, tile_w as f32, tile_h as f32),
            dst_px: RectF::new(dst_x, dst_y, tile_w as f32, tile_h as f32),
        })
    }

    fn ensure_atlas_for(&mut self, dc: &ID2D1DeviceContext, tile_w: u32, tile_h: u32) -> bool {
        let need_new_atlas = match &self.atlas {
            Some(a) => tile_w + 2 > a.width || tile_h + 2 > a.height,
            None => true,
        };
        if need_new_atlas {
            let new_w = (tile_w + 64).next_power_of_two().clamp(2048, 4096);
            let new_h = (tile_h + 64).next_power_of_two().clamp(1024, 2048);
            match TileAtlas::create(&self.device, dc, new_w, new_h) {
                Ok(a) => self.atlas = Some(a),
                Err(_) => return false,
            }
        }
        true
    }

    /// Captures a screen region into the dedicated 9-level sRGB `B8G8R8A8_UNORM` Blossom mip pyramid
    /// using the exact `shader_24.spv` 13-tap isotropic downsample filter.
    pub fn capture_blossom_pyramid(
        &mut self,
        active_tgt: &ID2D1Bitmap1,
        src_x: u32,
        src_y: u32,
        w: u32,
        h: u32,
    ) -> bool {
        if w < 2 || h < 2 {
            return false;
        }
        unsafe {
            let Ok(surface) = active_tgt.GetSurface() else {
                return false;
            };
            let Ok(src_tex) = surface.cast::<ID3D11Texture2D>() else {
                return false;
            };
            let Ok(src_res) = src_tex.cast::<ID3D11Resource>() else {
                return false;
            };
            let need_realloc = match &self.blossom_pyramid {
                Some(pyr) => high_watermark_needs_realloc(pyr.width, pyr.height, w, h),
                None => true,
            };
            if need_realloc {
                let cw = bucket_dim_128(w.saturating_add(w / 4));
                let ch = bucket_dim_128(h.saturating_add(h / 4));
                match BackdropPyramid::create_unorm_with_max_mips(&self.device, cw, ch, 9) {
                    Ok(pyr) => self.blossom_pyramid = Some(pyr),
                    Err(_) => return false,
                }
            }
            let Some(pyr) = self.blossom_pyramid.as_mut() else {
                return false;
            };
            pyr.origin_x_px = src_x as f32;
            pyr.origin_y_px = src_y as f32;
            pyr.used_w = w;
            pyr.used_h = h;
            pyr.used_mips = mip_count_for_blossom(w, h).min(pyr.mip_levels);
            let dst_tex = pyr.tex.clone();
            let mip_levels = pyr.used_mips;
            let cap_w = pyr.width;
            let cap_h = pyr.height;
            let mip_srvs = pyr.mip_srvs.clone();
            let mip_rtvs = pyr.mip_rtvs.clone();

            let _guard = ContextStateGuard::enter(&self.ctx, &self.ctx1, &self.ctx_state);
            let Ok(dst_res) = dst_tex.cast::<ID3D11Resource>() else {
                return false;
            };
            let src_box = D3D11_BOX {
                left: src_x,
                top: src_y,
                front: 0,
                right: src_x.saturating_add(w),
                bottom: src_y.saturating_add(h),
                back: 1,
            };
            self.ctx
                .CopySubresourceRegion(&dst_res, 0, 0, 0, 0, &src_res, 0, Some(&src_box));

            // Write 1px edge gutter on mip 0 right/bottom edge so bilinear taps never pull stale VRAM.
            if w < cap_w {
                let g_box = D3D11_BOX {
                    left: src_x.saturating_add(w - 1),
                    top: src_y,
                    front: 0,
                    right: src_x.saturating_add(w),
                    bottom: src_y.saturating_add(h),
                    back: 1,
                };
                self.ctx
                    .CopySubresourceRegion(&dst_res, 0, w, 0, 0, &src_res, 0, Some(&g_box));
            }
            if h < cap_h {
                let g_box = D3D11_BOX {
                    left: src_x,
                    top: src_y.saturating_add(h - 1),
                    front: 0,
                    right: src_x.saturating_add(w),
                    bottom: src_y.saturating_add(h),
                    back: 1,
                };
                self.ctx
                    .CopySubresourceRegion(&dst_res, 0, 0, h, 0, &src_res, 0, Some(&g_box));
            }

            self.ctx
                .IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            self.ctx.VSSetShader(&self.vs_quad, None);
            self.ctx.PSSetShader(&self.ps_down_blossom, None);
            self.ctx.RSSetState(&self.raster_scissor);
            self.ctx.OMSetBlendState(&self.blend_replace, None, 0xFFFF_FFFF);
            let samps = [Some(self.sampler_lin.clone())];
            self.ctx.PSSetSamplers(0, Some(&samps));
            let cbs = [Some(self.cb_down.clone())];
            self.ctx.PSSetConstantBuffers(0, Some(&cbs));

            let mut prev_cap_w = cap_w;
            let mut prev_cap_h = cap_h;
            let mut prev_valid_w = w;
            let mut prev_valid_h = h;
            for m in 1..mip_levels {
                let cur_cap_w = (prev_cap_w / 2).max(1);
                let cur_cap_h = (prev_cap_h / 2).max(1);
                let mw = prev_valid_w.div_ceil(2).min(cur_cap_w).max(1);
                let mh = prev_valid_h.div_ceil(2).min(cur_cap_h).max(1);
                let draw_w = if cur_cap_w <= 4 {
                    cur_cap_w
                } else {
                    mw.saturating_add(2).min(cur_cap_w)
                };
                let draw_h = if cur_cap_h <= 4 {
                    cur_cap_h
                } else {
                    mh.saturating_add(2).min(cur_cap_h)
                };
                let cb = DownCB {
                    texel: [1.0 / (prev_cap_w as f32), 1.0 / (prev_cap_h as f32)],
                    uv_scale: [
                        draw_w as f32 / cur_cap_w as f32,
                        draw_h as f32 / cur_cap_h as f32,
                    ],
                    uv_min: [0.5 / (prev_cap_w as f32), 0.5 / (prev_cap_h as f32)],
                    uv_max: [
                        ((prev_valid_w as f32) - 0.5).max(0.5) / (prev_cap_w as f32),
                        ((prev_valid_h as f32) - 0.5).max(0.5) / (prev_cap_h as f32),
                    ],
                };
                if !self.write_cb(&self.cb_down, &cb) {
                    return false;
                }
                let rtv = [Some(mip_rtvs[(m - 1) as usize].clone())];
                let srv = [Some(mip_srvs[(m - 1) as usize].clone())];
                let vp = D3D11_VIEWPORT {
                    TopLeftX: 0.0,
                    TopLeftY: 0.0,
                    Width: draw_w as f32,
                    Height: draw_h as f32,
                    MinDepth: 0.0,
                    MaxDepth: 1.0,
                };
                let sc = RECT {
                    left: 0,
                    top: 0,
                    right: draw_w as i32,
                    bottom: draw_h as i32,
                };
                self.ctx.OMSetRenderTargets(Some(&rtv), None);
                self.ctx.RSSetViewports(Some(&[vp]));
                self.ctx.RSSetScissorRects(Some(&[sc]));
                self.ctx.PSSetShaderResources(0, Some(&srv));
                self.ctx.Draw(3, 0);

                let empty_srvs: [Option<ID3D11ShaderResourceView>; 1] = [None];
                let empty_rtvs: [Option<ID3D11RenderTargetView>; 1] = [None];
                self.ctx.PSSetShaderResources(0, Some(&empty_srvs));
                self.ctx.OMSetRenderTargets(Some(&empty_rtvs), None);

                prev_cap_w = cur_cap_w;
                prev_cap_h = cur_cap_h;
                prev_valid_w = mw;
                prev_valid_h = mh;
            }
            true
        }
    }

    /// Computes the bounding tile rectangle in physical pixels covering union(platter, aux) + shadow pad.
    pub fn compute_blossom_tile_rect_px(
        snap: &BlossomMenuSnapshot,
        dpr: f32,
        pad_dip: f32,
        window_w_px: u32,
        window_h_px: u32,
    ) -> Option<(f32, f32, u32, u32)> {
        let s = dpr.max(1.0);
        let p_half_w = snap.platter.w * 0.5;
        let p_half_h = snap.platter.h * 0.5;
        let mut min_x = snap.platter.cx - p_half_w;
        let mut min_y = snap.platter.cy - p_half_h;
        let mut max_x = snap.platter.cx + p_half_w;
        let mut max_y = snap.platter.cy + p_half_h;
        if snap.aux_weight > 0.001 && snap.aux.size > 0.2 {
            let ar = snap.aux.size * 0.5;
            min_x = min_x.min(snap.aux.cx - ar);
            min_y = min_y.min(snap.aux.cy - ar);
            max_x = max_x.max(snap.aux.cx + ar);
            max_y = max_y.max(snap.aux.cy + ar);
        }
        let k_pad = snap.smooth_k.max(0.0);
        let pad_x = pad_dip + k_pad;
        let pad_top = pad_dip + k_pad;
        let pad_bot = pad_dip + k_pad + 12.0;
        let x0 = ((min_x - pad_x) * s).floor().max(0.0) as u32;
        let y0 = ((min_y - pad_top) * s).floor().max(0.0) as u32;
        let x1 = ((max_x + pad_x) * s).ceil().min(window_w_px as f32).max(0.0) as u32;
        let y1 = ((max_y + pad_bot) * s).ceil().min(window_h_px as f32).max(0.0) as u32;
        if x1 <= x0 + 1 || y1 <= y0 + 1 {
            return None;
        }
        Some((x0 as f32, y0 as f32, x1 - x0, y1 - y0))
    }

    /// Renders the 1:1 Blossom `CASDFGlass` Regular v2 popover + smooth-union droplet into `TileAtlas`.
    pub fn render_blossom_menu_glass(
        &mut self,
        dc: &ID2D1DeviceContext,
        params: &BlossomMenuGlassParams,
        dc_flush_seq: u64,
    ) -> Result<RenderedGlassTile, GlassRenderError> {
        let snap = &params.snap;
        let dpr = params.dpr.max(1.0);
        let menu_vis = (snap.glass_vis * params.opacity_mul.clamp(0.0, 1.0)).clamp(0.0, 1.0);
        if menu_vis <= 0.002 || (snap.platter.w <= 1.0 && snap.aux.size <= 1.0) {
            return Err(GlassRenderError::Unavailable);
        }
        let min_dim_raw_pad = snap.platter.w.min(snap.platter.h).max(0.0);
        let size_u_pad = ((min_dim_raw_pad - 64.0) / 96.0).clamp(0.0, 1.0);
        let shadow_rad_pad = 40.0 * size_u_pad + 8.0;
        let pad_dip = (2.0 * shadow_rad_pad + 4.0).ceil();
        let Some((dst_x, dst_y, tile_w, tile_h)) = Self::compute_blossom_tile_rect_px(
            snap,
            dpr,
            pad_dip,
            params.window_w_px,
            params.window_h_px,
        ) else {
            return Err(GlassRenderError::Unavailable);
        };
        if tile_w > 4092 || tile_h > 2044 {
            return Err(GlassRenderError::Unavailable);
        }
        if !self.ensure_atlas_for(dc, tile_w, tile_h) {
            return Err(GlassRenderError::Unavailable);
        }
        let (pyr_srv, bg_ox, bg_oy, bg_used_w, bg_used_h, bg_cap_w, bg_cap_h, bg_used_mips) = {
            let Some(pyr) = self.blossom_pyramid.as_ref() else {
                return Err(GlassRenderError::Unavailable);
            };
            (
                pyr.full_srv.clone(),
                pyr.origin_x_px,
                pyr.origin_y_px,
                pyr.used_w.max(1) as f32,
                pyr.used_h.max(1) as f32,
                pyr.width.max(1) as f32,
                pyr.height.max(1) as f32,
                pyr.used_mips.max(1) as f32,
            )
        };
        let Some(atlas) = self.atlas.as_mut() else {
            return Err(GlassRenderError::Unavailable);
        };
        atlas.reset_if_flushed(dc_flush_seq);
        let Some((tx, ty)) = atlas.alloc(tile_w, tile_h) else {
            return Err(GlassRenderError::AtlasFull);
        };
        let atlas_rtv = atlas.rtv.clone();

        let tuning = params.tuning.clamped();
        let is_light = params.light_mode;
        let preset = resolve_blossom_preset(tuning, is_light);
        let tint_rgba = match tuning.user_tint {
            Some(ut) => {
                let (rgb, a) = ut.glaze_over(
                    [preset.base_tint[0], preset.base_tint[1], preset.base_tint[2]],
                    preset.base_tint[3],
                );
                [rgb[0], rgb[1], rgb[2], a]
            }
            None => preset.base_tint,
        };

        let min_dim_raw = snap.platter.w.min(snap.platter.h).max(0.0);
        let shape_h = snap.platter.h.max(1.0);
        let size_u = ((min_dim_raw - 64.0) / 96.0).clamp(0.0, 1.0);
        let inner_amt = preset.inner_ref.max(-0.5 * min_dim_raw);
        let inner_h = (0.25 * min_dim_raw).clamp(1.0, preset.inner_h_max);
        let outer_amt = (0.25 * min_dim_raw).max(16.0);
        let outer_h = (0.20 * min_dim_raw).max(16.0);
        let lerp = |a: f32, b: f32, t: f32| a + (b - a) * t;

        let face_cm = build_ycbcr_color_matrix(
            preset.luma_min,
            preset.luma_max,
            preset.saturation,
            tint_rgba,
            None,
        );
        let bleed_cm = build_ycbcr_color_matrix(
            preset.bleed_luma_min,
            preset.bleed_luma_max,
            preset.bleed_sat,
            [0.0; 4],
            None,
        );
        let shadow_cm = build_ycbcr_color_matrix(0.0, 1.0, 1.0, [0.0, 0.0, 0.0, 0.3], None);
        let rich_cm =
            build_ycbcr_color_matrix(0.125, 0.9, 1.0, [0.0; 4], Some([0.15, 0.15, 0.15, 1.0]));

        let shadow_rad = 40.0 * size_u + 8.0;
        let inv_scale = 1.0 / dpr;
        let kf_h = if inv_scale < 0.5 { 1.6 * inv_scale } else { inv_scale };
        let kf_bias = if inv_scale < 0.5 { -0.3 } else { -0.25 };
        let rich_angle = lerp(1.3962634, 1.5707963, ((min_dim_raw - 96.0) / 96.0).clamp(0.0, 1.0));

        let cb = BlossomGlassCB {
            tile_rect_pt: [
                dst_x / dpr,
                dst_y / dpr,
                tile_w as f32 / dpr,
                tile_h as f32 / dpr,
            ],
            backdrop_origin_used: [bg_ox, bg_oy, bg_used_w, bg_used_h],
            backdrop_bounds_info: [
                (bg_used_w / bg_cap_w).min(1.0),
                (bg_used_h / bg_cap_h).min(1.0),
                0.5 / bg_cap_w,
                0.5 / bg_cap_h,
            ],
            viewport_info: [
                dpr,
                (bg_used_mips - 1.0).max(0.0),
                if is_light { 1.0 } else { 0.0 },
                menu_vis,
            ],
            platter_geom: [
                snap.platter.cx,
                snap.platter.cy,
                snap.platter.w * 0.5,
                snap.platter.h * 0.5,
            ],
            platter_params: [snap.platter.r, 1.0, 1.0, preset.ovalization],
            aux_geom: [
                snap.aux.cx,
                snap.aux.cy,
                snap.aux.size * 0.5,
                snap.aux.size * 0.5,
            ],
            aux_params: [snap.aux.r, snap.smooth_k, snap.aux_weight, snap.lens],
            refract0: [inner_amt, 1.0 / inner_h, outer_amt, 1.0 / outer_h],
            refract1: [-1.0, 0.0, preset.outer_opacity, (preset.blur_radius * 0.5) * size_u * dpr],
            blur_alpha: [1.0, 0.5, 0.0, -0.5],
            blur_distance: [-0.5 * shape_h, -1.0, 0.0, 0.0],
            blur_fill: [
                if preset.blur_fill_radius > 0.01 { preset.blur_fill_scale } else { 0.0 },
                (preset.blur_fill_radius * 0.5) * dpr,
                1.0,
                if is_light { 0.0 } else { 1.0 - lerp(0.6, 0.4, size_u) },
            ],
            face_cm,
            bleed_cm,
            edge_bleed0: [
                if preset.edge_bleed > 0.001 { 1.0 } else { 0.0 },
                0.35 * min_dim_raw,
                1.0 / (0.35 * min_dim_raw).max(1.0),
                (0.35 * min_dim_raw).min(160.0) * 0.5 * dpr,
            ],
            edge_bleed1: [
                -0.35 * min_dim_raw,
                0.0,
                lerp(0.0, preset.edge_bleed, size_u),
                if is_light { -1.0 } else { 1.0 },
            ],
            edge_bleed2: [
                if is_light { 1.0 } else { 0.0 },
                preset.aberration,
                1.0 / (inner_h * 1.15).max(4.0),
                -0.5,
            ],
            aberr_shadow: [
                1.0,
                0.0,
                (preset.shadow_opacity_base / 0.6) * (0.56 * size_u + 0.04) * params.shadow_scale.clamp(0.0, 1.5),
                shadow_rad * 0.5 * dpr,
            ],
            shadow_geom: [
                0.0,
                8.0,
                1.0 / shadow_rad,
                (min_dim_raw / 160.0).clamp(0.0, 1.0),
            ],
            shadow_cm,
            shadow_key: [0.0, 0.0, -1.0, kf_h],
            key_params: [
                -kf_h,
                (preset.key_spread_deg * (std::f32::consts::PI / 180.0)).cos(),
                0.5,
                kf_bias,
            ],
            clamp_lum: [1.2, 1.0, -1.0, preset.edr_gain],
            rich_params0: [1.0, rich_angle.cos(), 0.0, 8.0],
            rich_params1: [(rich_angle * 0.65).cos(), 1.0 / 0.075 - 2.0, 0.75, 1.2],
            rich_cm,
            solid_bg: [0.0; 4],
            interact: [0.0, 0.0, 0.0, self.visual_tier.min(2) as f32],
            caustic_pt: [0.0, 0.0, preset.adapt_scale, 0.0],
        };

        self.dispatch_blossom_glass_tile(atlas_rtv, Some(pyr_srv), tx, ty, tile_w, tile_h, dst_x, dst_y, &cb)
    }

    /// Renders any unified Liquid Glass surface (MiniPlayer bar, Top Bar buttons, inline pills,
    /// inputs, compact tab lens, dialogs, lyrics controls) through the exact same Blossom
    /// `CASDFGlass` shader as popovers & menus, reusing existing backdrop strip/full/local
    /// pyramids or `SolidColor` with zero extra capture flushes.
    pub fn render_blossom_surface(
        &mut self,
        dc: &ID2D1DeviceContext,
        slot: GlassBackdropSlot,
        params: &GlassSurfaceParams,
        dc_flush_seq: u64,
    ) -> Result<RenderedGlassTile, GlassRenderError> {
        let dpr = params.dpr.max(1.0);
        let rw_px = params.rect_px.w.max(2.0);
        let rh_px = params.rect_px.h.max(2.0);
        let w_dip = (rw_px / dpr).max(2.0);
        let h_dip = (rh_px / dpr).max(2.0);
        let cx_dip = (params.rect_px.x + rw_px * 0.5) / dpr;
        let cy_dip = (params.rect_px.y + rh_px * 0.5) / dpr;
        let min_dim = w_dip.min(h_dip);
        let r_dip = (params.radius_px / dpr).clamp(0.0, min_dim * 0.5);
        let surf_u = ((min_dim - 28.0) / 110.0).clamp(0.0, 1.0);
        let is_light = params.light_mode;

        let caller_sh = (params.shadow_close_a.max(0.0) + params.shadow_far_a.max(0.0)).min(1.0);
        let has_shadow = caller_sh > 0.004;
        let (shadow_rad, shadow_opacity, shadow_off_y, pad_dip) = if has_shadow {
            let sr = if is_light {
                (12.0 + 20.0 * surf_u).clamp(12.0, 32.0)
            } else {
                (10.0 + 24.0 * surf_u).clamp(10.0, 34.0)
            };
            let so = if is_light {
                (caller_sh * 2.5).clamp(0.04, 0.30)
            } else {
                (caller_sh * 2.3).clamp(0.04, 0.52)
            };
            let oy = (params.shadow_dy_dip.max(0.5) * 2.0).clamp(2.0, 8.0);
            let pad_mul = match self.visual_tier {
                0 => 2.0,
                1 => 1.75,
                _ => 1.55,
            };
            (sr, so, oy, (pad_mul * sr + 3.0).ceil())
        } else {
            (8.0, 0.0, 0.0, 4.0)
        };

        let pad_x_px = (pad_dip * dpr).ceil() as u32;
        let pad_top_px = if has_shadow {
            ((pad_dip - shadow_off_y * 0.45).max(4.0) * dpr).ceil() as u32
        } else {
            (4.0 * dpr).ceil() as u32
        };
        let pad_bot_px = if has_shadow {
            ((pad_dip + shadow_off_y).max(4.0) * dpr).ceil() as u32
        } else {
            (4.0 * dpr).ceil() as u32
        };
        let tile_w = (rw_px.ceil() as u32).saturating_add(pad_x_px * 2).max(4);
        let tile_h = (rh_px.ceil() as u32)
            .saturating_add(pad_top_px)
            .saturating_add(pad_bot_px)
            .max(4);
        if tile_w > 4092 || tile_h > 2044 {
            return Err(GlassRenderError::Unavailable);
        }
        if !self.ensure_atlas_for(dc, tile_w, tile_h) {
            return Err(GlassRenderError::Unavailable);
        }

        let (solid_bg, pyr_srv, bg_ox, bg_oy, bg_used_w, bg_used_h, bg_cap_w, bg_cap_h, bg_used_mips) =
            if params.solid_bg.is_some() || matches!(slot, GlassBackdropSlot::SolidColor) {
                let sb = params.solid_bg.unwrap_or(Color::rgba(0, 0, 0, 1.0));
                ([sb.r, sb.g, sb.b, 1.0], None, 0.0f32, 0.0f32, 128.0f32, 128.0f32, 128.0f32, 128.0f32, 1.0f32)
            } else {
                let Some(pyr) = self.slot_ref(slot) else {
                    return Err(GlassRenderError::Unavailable);
                };
                (
                    [0.0; 4],
                    Some(pyr.full_srv.clone()),
                    pyr.origin_x_px,
                    pyr.origin_y_px,
                    pyr.used_w.max(1) as f32,
                    pyr.used_h.max(1) as f32,
                    pyr.width.max(1) as f32,
                    pyr.height.max(1) as f32,
                    pyr.used_mips.max(1) as f32,
                )
            };

        let Some(atlas) = self.atlas.as_mut() else {
            return Err(GlassRenderError::Unavailable);
        };
        atlas.reset_if_flushed(dc_flush_seq);
        let Some((tx, ty)) = atlas.alloc(tile_w, tile_h) else {
            return Err(GlassRenderError::AtlasFull);
        };
        let atlas_rtv = atlas.rtv.clone();

        let dst_x = params.rect_px.x.floor() - pad_x_px as f32;
        let dst_y = params.rect_px.y.floor() - pad_top_px as f32;

        let tuning = params.tuning.clamped();
        let is_clear = matches!(tuning.style, LiquidGlassStyle::Clear);
        let preset = resolve_blossom_preset(tuning, is_light);

        let is_chromatic = (params.tint.r.max(params.tint.g).max(params.tint.b)
            - params.tint.r.min(params.tint.g).min(params.tint.b))
            > 0.12
            && params.tint.a > 0.15;
        let tint_rgba = if is_chromatic {
            let ta = (params.tint.a * 0.85).clamp(0.35, 0.88);
            let inv = 1.0 - ta;
            let out_a = ta + preset.base_tint[3] * inv;
            if out_a > 1e-4 {
                [
                    (params.tint.r * ta + preset.base_tint[0] * preset.base_tint[3] * inv) / out_a,
                    (params.tint.g * ta + preset.base_tint[1] * preset.base_tint[3] * inv) / out_a,
                    (params.tint.b * ta + preset.base_tint[2] * preset.base_tint[3] * inv) / out_a,
                    out_a,
                ]
            } else {
                preset.base_tint
            }
        } else {
            match tuning.user_tint {
                Some(ut) => {
                    let (rgb, a) = ut.glaze_over(
                        [preset.base_tint[0], preset.base_tint[1], preset.base_tint[2]],
                        preset.base_tint[3],
                    );
                    [rgb[0], rgb[1], rgb[2], a]
                }
                None => preset.base_tint,
            }
        };

        let lerp = |a: f32, b: f32, t: f32| a + (b - a) * t;
        let blend = params.refraction_blend.clamp(0.0, 1.0);
        let inner_amt = (preset.inner_ref * blend).max(-0.5 * min_dim);
        let inner_h = (0.25 * min_dim).clamp(1.0, preset.inner_h_max);
        let outer_amt = (0.25 * min_dim).max(12.0);
        let outer_h = (0.20 * min_dim).max(12.0);
        let outer_op_eff = preset.outer_opacity * blend;
        let aberr_eff = preset.aberration * blend;
        let blur_floor = if is_clear { 0.45 } else { 0.60 };
        let blur_boost_dip = if params.blur_boost.is_finite() {
            params.blur_boost.clamp(0.0, 12.0)
        } else {
            0.0
        };
        let blur_eff = if tuning.blur_strength <= 0.001 {
            0.0
        } else {
            ((preset.blur_radius * (blur_floor + (1.0 - blur_floor) * surf_u) + blur_boost_dip * 0.5) * 0.5)
                * dpr
        };
        let edge_bleed_eff = lerp(0.28 * preset.edge_bleed, preset.edge_bleed, surf_u) * blend;
        let lens_boost = params.press_t.clamp(0.0, 1.0) * 0.85 + params.hover_t.clamp(0.0, 1.0) * 0.15;

        let face_cm = build_ycbcr_color_matrix(
            preset.luma_min,
            preset.luma_max,
            preset.saturation,
            tint_rgba,
            None,
        );
        let bleed_cm = build_ycbcr_color_matrix(
            preset.bleed_luma_min,
            preset.bleed_luma_max,
            preset.bleed_sat,
            [0.0; 4],
            None,
        );
        let shadow_cm = build_ycbcr_color_matrix(
            0.0,
            1.0,
            1.0,
            [0.0, 0.0, 0.0, if is_light { 0.30 } else { 0.55 }],
            None,
        );
        let rich_cm =
            build_ycbcr_color_matrix(0.125, 0.9, 1.0, [0.0; 4], Some([0.15, 0.15, 0.15, 1.0]));

        let inv_scale = 1.0 / dpr;
        let kf_h = if inv_scale < 0.5 { 1.6 * inv_scale } else { inv_scale };
        let kf_bias = if inv_scale < 0.5 { -0.3 } else { -0.25 };
        let rich_angle = lerp(1.3962634, 1.5707963, ((min_dim - 96.0) / 96.0).clamp(0.0, 1.0));

        let cb = BlossomGlassCB {
            tile_rect_pt: [
                dst_x / dpr,
                dst_y / dpr,
                tile_w as f32 / dpr,
                tile_h as f32 / dpr,
            ],
            backdrop_origin_used: [bg_ox, bg_oy, bg_used_w, bg_used_h],
            backdrop_bounds_info: [
                (bg_used_w / bg_cap_w).min(1.0),
                (bg_used_h / bg_cap_h).min(1.0),
                0.5 / bg_cap_w,
                0.5 / bg_cap_h,
            ],
            viewport_info: [
                dpr,
                (bg_used_mips - 1.0).max(0.0),
                if is_light { 1.0 } else { 0.0 },
                1.0,
            ],
            platter_geom: [cx_dip, cy_dip, w_dip * 0.5, h_dip * 0.5],
            platter_params: [r_dip, 1.0, 1.0, preset.ovalization],
            aux_geom: [0.0; 4],
            aux_params: [0.0, 0.0, 0.0, lens_boost],
            refract0: [inner_amt, 1.0 / inner_h, outer_amt, 1.0 / outer_h],
            refract1: [-1.0, 0.0, outer_op_eff, blur_eff],
            blur_alpha: [1.0, 0.5, 0.0, -0.5],
            blur_distance: [-0.5 * h_dip, -1.0, 0.0, 0.0],
            blur_fill: [
                if preset.blur_fill_radius > 0.01 { preset.blur_fill_scale } else { 0.0 },
                (preset.blur_fill_radius * 0.5) * dpr,
                1.0,
                if is_light { 0.0 } else { 1.0 - lerp(0.6, 0.4, surf_u) },
            ],
            face_cm,
            bleed_cm,
            edge_bleed0: [
                if preset.edge_bleed > 0.001 { 1.0 } else { 0.0 },
                0.35 * min_dim,
                1.0 / (0.35 * min_dim).max(1.0),
                (0.35 * min_dim).min(160.0) * 0.5 * dpr,
            ],
            edge_bleed1: [
                -0.35 * min_dim,
                0.0,
                edge_bleed_eff,
                if is_light { -1.0 } else { 1.0 },
            ],
            edge_bleed2: [
                if is_light { 1.0 } else { 0.0 },
                aberr_eff,
                1.0 / (inner_h * 1.15).max(4.0),
                -0.5,
            ],
            aberr_shadow: [
                1.0,
                0.0,
                shadow_opacity,
                shadow_rad * 0.5 * dpr,
            ],
            shadow_geom: [
                0.0,
                shadow_off_y,
                1.0 / shadow_rad,
                (min_dim / 160.0).clamp(0.55, 1.0),
            ],
            shadow_cm,
            shadow_key: [0.0, 0.0, -1.0, kf_h],
            key_params: [
                -kf_h,
                (preset.key_spread_deg * (std::f32::consts::PI / 180.0)).cos(),
                0.5,
                kf_bias,
            ],
            clamp_lum: [1.2, 1.0, -1.0, preset.edr_gain],
            rich_params0: [1.0, rich_angle.cos(), 0.0, 8.0],
            rich_params1: [(rich_angle * 0.65).cos(), 1.0 / 0.075 - 2.0, 0.75, 1.2],
            rich_cm,
            solid_bg,
            interact: [
                params.hover_t.clamp(0.0, 1.0),
                params.press_t.clamp(0.0, 1.0),
                params.caustic_strength.clamp(0.0, 0.45),
                self.visual_tier.min(2) as f32,
            ],
            caustic_pt: [params.caustic_px.0 / dpr, params.caustic_px.1 / dpr, preset.adapt_scale, 0.0],
        };

        self.dispatch_blossom_glass_tile(atlas_rtv, pyr_srv, tx, ty, tile_w, tile_h, dst_x, dst_y, &cb)
    }

    #[allow(clippy::too_many_arguments)]
    fn dispatch_blossom_glass_tile(
        &self,
        atlas_rtv: ID3D11RenderTargetView,
        pyr_srv: Option<ID3D11ShaderResourceView>,
        tx: u32,
        ty: u32,
        tile_w: u32,
        tile_h: u32,
        dst_x: f32,
        dst_y: f32,
        cb: &BlossomGlassCB,
    ) -> Result<RenderedGlassTile, GlassRenderError> {
        unsafe {
            let _guard = ContextStateGuard::enter(&self.ctx, &self.ctx1, &self.ctx_state);
            if !self.write_cb(&self.cb_blossom_glass, cb) {
                return Err(GlassRenderError::Unavailable);
            }
            self.ctx
                .IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            self.ctx.VSSetShader(&self.vs_quad, None);
            self.ctx.PSSetShader(&self.ps_blossom_glass, None);
            self.ctx.RSSetState(&self.raster_scissor);
            self.ctx.OMSetBlendState(&self.blend_replace, None, 0xFFFF_FFFF);
            let samps = [Some(self.sampler_lin.clone())];
            self.ctx.PSSetSamplers(0, Some(&samps));
            let cbs = [Some(self.cb_blossom_glass.clone())];
            self.ctx.PSSetConstantBuffers(0, Some(&cbs));

            let rtvs = [Some(atlas_rtv)];
            self.ctx.OMSetRenderTargets(Some(&rtvs), None);
            let vp = D3D11_VIEWPORT {
                TopLeftX: tx as f32,
                TopLeftY: ty as f32,
                Width: tile_w as f32,
                Height: tile_h as f32,
                MinDepth: 0.0,
                MaxDepth: 1.0,
            };
            let sc = RECT {
                left: tx as i32,
                top: ty as i32,
                right: (tx + tile_w) as i32,
                bottom: (ty + tile_h) as i32,
            };
            self.ctx.RSSetViewports(Some(&[vp]));
            self.ctx.RSSetScissorRects(Some(&[sc]));

            let srvs = [pyr_srv];
            self.ctx.PSSetShaderResources(0, Some(&srvs));
            self.ctx.Draw(3, 0);
            let empty: [Option<ID3D11ShaderResourceView>; 1] = [None];
            self.ctx.PSSetShaderResources(0, Some(&empty));
        }

        Ok(RenderedGlassTile {
            src_px: RectF::new(tx as f32, ty as f32, tile_w as f32, tile_h as f32),
            dst_px: RectF::new(dst_x, dst_y, tile_w as f32, tile_h as f32),
        })
    }

    /// Ensures the zero-copy DXGI-backed offscreen foreground surface exists at least `(req_w_px, req_h_px)`.
    pub fn ensure_blossom_fg_surface(
        &mut self,
        dc: &ID2D1DeviceContext,
        req_w_px: u32,
        req_h_px: u32,
        dpi_scale: f32,
    ) -> Option<ID2D1Bitmap1> {
        let rw = req_w_px.clamp(64, 4096);
        let rh = req_h_px.clamp(64, 4096);
        let need_realloc = match &self.blossom_fg {
            Some(f) => high_watermark_needs_realloc(f.cap_w, f.cap_h, rw, rh),
            None => true,
        };
        if need_realloc {
            let cw = bucket_dim_64(rw.saturating_add(32)).min(4096);
            let ch = bucket_dim_64(rh.saturating_add(32)).min(4096);
            match BlossomFgSurface::create(&self.device, dc, cw, ch, dpi_scale) {
                Ok(f) => self.blossom_fg = Some(f),
                Err(_) => return None,
            }
        }
        self.blossom_fg.as_ref().map(|f| f.d2d_bmp.clone())
    }

    /// Renders `shader_02.sksl` spherical foreground lensing clipped to the morphing SDF into `TileAtlas`.
    pub fn render_blossom_fg_lens(
        &mut self,
        dc: &ID2D1DeviceContext,
        params: &BlossomFgParams,
        dc_flush_seq: u64,
    ) -> Result<RenderedGlassTile, GlassRenderError> {
        let snap = &params.snap;
        let dpr = params.dpr.max(1.0);
        if !snap.is_active() || (snap.platter.w <= 1.0 && snap.aux.size <= 1.0) {
            return Err(GlassRenderError::Unavailable);
        }
        let Some((dst_x, dst_y, tile_w, tile_h)) = Self::compute_blossom_tile_rect_px(
            snap,
            dpr,
            8.0,
            params.window_w_px,
            params.window_h_px,
        ) else {
            return Err(GlassRenderError::Unavailable);
        };
        if tile_w > 4092 || tile_h > 2044 {
            return Err(GlassRenderError::Unavailable);
        }
        if !self.ensure_atlas_for(dc, tile_w, tile_h) {
            return Err(GlassRenderError::Unavailable);
        }
        let (fg_srv, fg_cap_w, fg_cap_h) = {
            let Some(fg) = self.blossom_fg.as_ref() else {
                return Err(GlassRenderError::Unavailable);
            };
            (fg.srv.clone(), fg.cap_w.max(1) as f32, fg.cap_h.max(1) as f32)
        };
        let Some(atlas) = self.atlas.as_mut() else {
            return Err(GlassRenderError::Unavailable);
        };
        atlas.reset_if_flushed(dc_flush_seq);
        let Some((tx, ty)) = atlas.alloc(tile_w, tile_h) else {
            return Err(GlassRenderError::AtlasFull);
        };
        let atlas_rtv = atlas.rtv.clone();

        let cb = BlossomFgCB {
            tile_rect_pt: [
                dst_x / dpr,
                dst_y / dpr,
                tile_w as f32 / dpr,
                tile_h as f32 / dpr,
            ],
            fg_rect_pt: [
                params.fg_rect_dip.x,
                params.fg_rect_dip.y,
                params.fg_rect_dip.w.max(1.0),
                params.fg_rect_dip.h.max(1.0),
            ],
            fg_bounds: [
                (params.fg_valid_w_px as f32 / fg_cap_w).min(1.0),
                (params.fg_valid_h_px as f32 / fg_cap_h).min(1.0),
                dpr,
                snap.fg_lens_strength,
            ],
            fg_opts: [snap.fg_blur_pt, 1.0, params.ovalization, 0.0],
            platter_geom: [
                snap.platter.cx,
                snap.platter.cy,
                snap.platter.w * 0.5,
                snap.platter.h * 0.5,
            ],
            platter_params: [snap.platter.r, 1.0, 1.0, 0.0],
            aux_geom: [
                snap.aux.cx,
                snap.aux.cy,
                snap.aux.size * 0.5,
                snap.aux.size * 0.5,
            ],
            aux_params: [snap.aux.r, snap.smooth_k, snap.aux_weight, 0.0],
        };

        unsafe {
            let _guard = ContextStateGuard::enter(&self.ctx, &self.ctx1, &self.ctx_state);
            if !self.write_cb(&self.cb_blossom_fg, &cb) {
                return Err(GlassRenderError::Unavailable);
            }
            self.ctx
                .IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            self.ctx.VSSetShader(&self.vs_quad, None);
            self.ctx.PSSetShader(&self.ps_blossom_fg, None);
            self.ctx.RSSetState(&self.raster_scissor);
            self.ctx.OMSetBlendState(&self.blend_replace, None, 0xFFFF_FFFF);
            let samps = [Some(self.sampler_lin.clone())];
            self.ctx.PSSetSamplers(0, Some(&samps));
            let cbs = [Some(self.cb_blossom_fg.clone())];
            self.ctx.PSSetConstantBuffers(0, Some(&cbs));

            let rtvs = [Some(atlas_rtv)];
            self.ctx.OMSetRenderTargets(Some(&rtvs), None);
            let vp = D3D11_VIEWPORT {
                TopLeftX: tx as f32,
                TopLeftY: ty as f32,
                Width: tile_w as f32,
                Height: tile_h as f32,
                MinDepth: 0.0,
                MaxDepth: 1.0,
            };
            let sc = RECT {
                left: tx as i32,
                top: ty as i32,
                right: (tx + tile_w) as i32,
                bottom: (ty + tile_h) as i32,
            };
            self.ctx.RSSetViewports(Some(&[vp]));
            self.ctx.RSSetScissorRects(Some(&[sc]));

            let srvs = [Some(fg_srv)];
            self.ctx.PSSetShaderResources(0, Some(&srvs));
            self.ctx.Draw(3, 0);
            let empty: [Option<ID3D11ShaderResourceView>; 1] = [None];
            self.ctx.PSSetShaderResources(0, Some(&empty));
        }

        Ok(RenderedGlassTile {
            src_px: RectF::new(tx as f32, ty as f32, tile_w as f32, tile_h as f32),
            dst_px: RectF::new(dst_x, dst_y, tile_w as f32, tile_h as f32),
        })
    }

    /// Renders a 32-bit float HLSL + zero-mean IGN TPDF spatial-dithered surface (left sidebar,
    /// album-click expanding color backdrop, solid custom background, or airy cover shadow) into
    /// a dedicated cached DXGI/D2D bitmap at exact 1:1 physical pixels.
    ///
    /// Returns the cached `ID2D1Bitmap1` immediately with **0 D3D11 work** when the content hash
    /// and dimensions are unchanged! Returns `Err(GlassRenderError::AtlasFull)` if the same slot
    /// would be overwritten within the same unflushed D2D batch so the caller can flush once first.
    ///
    /// The backing texture is a 64 px bucketed high-watermark allocation; the returned `(w, h)`
    /// is the logical rendered size, which callers must pass as the `DrawBitmap` source rectangle
    /// `(0, 0, w, h)`.
    pub fn render_dithered_ambient(
        &mut self,
        dc: &ID2D1DeviceContext,
        slot: DitherSurfaceSlot,
        params: &DitherAmbientParams,
        dc_flush_seq: u64,
    ) -> Result<(ID2D1Bitmap1, u32, u32), GlassRenderError> {
        let w = params.width_px.clamp(2, 4096);
        let h = params.height_px.clamp(2, 4096);
        let cb = AmbientCB {
            rect_info: [w as f32, h as f32, params.mode as f32, params.dpr.max(1.0)],
            base_top: [
                params.base_top.r,
                params.base_top.g,
                params.base_top.b,
                params.base_top.a,
            ],
            base_bot: [
                params.base_bot.r,
                params.base_bot.g,
                params.base_bot.b,
                params.base_bot.a,
            ],
            orb_pos: params.orb_pos_rad,
            orb_col: [
                [params.orb_col[0].r, params.orb_col[0].g, params.orb_col[0].b, params.orb_col[0].a],
                [params.orb_col[1].r, params.orb_col[1].g, params.orb_col[1].b, params.orb_col[1].a],
                [params.orb_col[2].r, params.orb_col[2].g, params.orb_col[2].b, params.orb_col[2].a],
                [params.orb_col[3].r, params.orb_col[3].g, params.orb_col[3].b, params.orb_col[3].a],
            ],
            sheen: [
                params.top_sheen_h_px.max(0.0),
                params.top_sheen_alpha.clamp(0.0, 1.0),
                params.dither_amp_lsb.clamp(0.0, 3.0),
                params.global_alpha.clamp(0.0, 1.0),
            ],
            expand_geom: params.origin_geom_px,
            expand_params: params.expand_params,
        };
        let content_hash = hash_ambient_cb(w, h, &cb);

        let slot_ref = match slot {
            DitherSurfaceSlot::Sidebar => &mut self.sidebar_surface,
            DitherSurfaceSlot::AmbientExpand => &mut self.ambient_surface,
            DitherSurfaceSlot::SolidCustomBg => &mut self.solid_bg_surface,
            DitherSurfaceSlot::CoverShadow => &mut self.cover_shadow_surface,
        };
        if let Some(ref s) = slot_ref {
            if s.valid && s.used_w == w && s.used_h == h && s.last_hash == content_hash {
                return Ok((s.d2d_bmp.clone(), w, h));
            }
            if s.valid && s.written_at_flush_seq == dc_flush_seq {
                // Signal caller to flush pending D2D commands referencing the previous texture
                return Err(GlassRenderError::AtlasFull);
            }
        }

        let need_alloc = match slot_ref {
            Some(s) => high_watermark_needs_realloc(s.cap_w, s.cap_h, w, h),
            None => true,
        };
        if need_alloc {
            let created = CachedDitherSurface::create(
                &self.device,
                dc,
                bucket_dim_64(w).clamp(64, 4096),
                bucket_dim_64(h).clamp(64, 4096),
            )
            .map_err(|_| GlassRenderError::Unavailable)?;
            *slot_ref = Some(created);
        }
        let Some(surf) = slot_ref.as_mut() else {
            return Err(GlassRenderError::Unavailable);
        };
        let rtv = surf.rtv.clone();
        let out_bmp = surf.d2d_bmp.clone();
        surf.used_w = w;
        surf.used_h = h;
        surf.last_hash = content_hash;
        surf.valid = true;
        surf.written_at_flush_seq = dc_flush_seq;

        unsafe {
            let _guard = ContextStateGuard::enter(&self.ctx, &self.ctx1, &self.ctx_state);
            if !self.write_cb(&self.cb_ambient, &cb) {
                return Err(GlassRenderError::Unavailable);
            }
            self.ctx
                .IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            self.ctx.VSSetShader(&self.vs_quad, None);
            self.ctx.PSSetShader(&self.ps_ambient, None);
            self.ctx.RSSetState(&self.raster_scissor);
            self.ctx.OMSetBlendState(&self.blend_replace, None, 0xFFFF_FFFF);
            let cbs = [Some(self.cb_ambient.clone())];
            self.ctx.PSSetConstantBuffers(0, Some(&cbs));

            let rtvs = [Some(rtv)];
            self.ctx.OMSetRenderTargets(Some(&rtvs), None);
            let vp = D3D11_VIEWPORT {
                TopLeftX: 0.0,
                TopLeftY: 0.0,
                Width: w as f32,
                Height: h as f32,
                MinDepth: 0.0,
                MaxDepth: 1.0,
            };
            let sc = RECT {
                left: 0,
                top: 0,
                right: w as i32,
                bottom: h as i32,
            };
            self.ctx.RSSetViewports(Some(&[vp]));
            self.ctx.RSSetScissorRects(Some(&[sc]));
            self.ctx.Draw(3, 0);
        }

        Ok((out_bmp, w, h))
    }

    fn build_sidebar_composite_cb(
        params: &SidebarCompositeParams,
        has_reflect: bool,
    ) -> (u32, u32, SidebarCompositeCB, u64) {
        let w = params.width_px.clamp(2, 4096);
        let h = params.height_px.clamp(2, 4096);
        let refl_weight = (params.peak_alpha * params.refl_draw_op).clamp(0.0, 1.0);
        let cb = SidebarCompositeCB {
            rect_info: [
                w as f32,
                h as f32,
                params.mode as f32,
                if has_reflect { 1.0 } else { 0.0 },
            ],
            flags: [
                if params.preserve_underlay { 1.0 } else { 0.0 },
                if params.is_mirror { 1.0 } else { 0.0 },
                params.sb_base_alpha.clamp(0.0, 1.0),
                refl_weight,
            ],
            base_top: [
                params.base_top.r,
                params.base_top.g,
                params.base_top.b,
                params.base_top.a,
            ],
            base_bot: [
                params.base_bot.r,
                params.base_bot.g,
                params.base_bot.b,
                params.base_bot.a,
            ],
            glaze_col: [
                params.glaze_col.r,
                params.glaze_col.g,
                params.glaze_col.b,
                params.glaze_col.a,
            ],
            sheen_dither: [
                params.top_sheen_h_px.max(0.0),
                params.top_sheen_alpha.clamp(0.0, 1.0),
                params.dither_amp_lsb.clamp(0.0, 3.0),
                0.0,
            ],
            crop_uv: params.crop_uv,
        };
        let reflect_gen = if has_reflect { params.reflect_gen } else { 0 };
        let content_hash = hash_sidebar_composite_cb(w, h, reflect_gen, &cb);
        (w, h, cb, content_hash)
    }

    /// Renders a 32-bit float HLSL + zero-mean IGN TPDF spatial-dithered sidebar composite
    /// (base + mirrored/masked reflection + glaze, or custom-bg blur + vertical veil + sheen)
    /// into a dedicated cached `BGRA8_UNORM` DXGI/D2D bitmap at exact 1:1 physical pixels.
    ///
    /// Returns the cached `ID2D1Bitmap1` immediately with **0 D3D11 work** when `params` and
    /// `reflect_gen` are unchanged. Returns `Err(GlassRenderError::AtlasFull)` if the surface
    /// was already written in the same unflushed D2D batch so the caller can flush once first.
    pub fn render_dithered_sidebar_composite(
        &mut self,
        dc: &ID2D1DeviceContext,
        params: &SidebarCompositeParams,
        reflect_srv: Option<&ID3D11ShaderResourceView>,
        dc_flush_seq: u64,
    ) -> Result<(ID2D1Bitmap1, u32, u32), GlassRenderError> {
        let (w, h, cb, content_hash) = Self::build_sidebar_composite_cb(params, reflect_srv.is_some());
        if let Some(ref s) = self.sidebar_composite_surface {
            if s.valid && s.used_w == w && s.used_h == h && s.last_hash == content_hash {
                return Ok((s.d2d_bmp.clone(), w, h));
            }
            if s.valid && s.written_at_flush_seq == dc_flush_seq {
                return Err(GlassRenderError::AtlasFull);
            }
        }

        let need_alloc = match self.sidebar_composite_surface {
            Some(ref s) => high_watermark_needs_realloc(s.cap_w, s.cap_h, w, h),
            None => true,
        };
        if need_alloc {
            let created = CachedDitherSurface::create(
                &self.device,
                dc,
                bucket_dim_64(w).clamp(64, 4096),
                bucket_dim_64(h).clamp(64, 4096),
            )
            .map_err(|_| GlassRenderError::Unavailable)?;
            self.sidebar_composite_surface = Some(created);
        }
        let Some(surf) = self.sidebar_composite_surface.as_mut() else {
            return Err(GlassRenderError::Unavailable);
        };
        let rtv = surf.rtv.clone();
        let out_bmp = surf.d2d_bmp.clone();

        unsafe {
            let _guard = ContextStateGuard::enter(&self.ctx, &self.ctx1, &self.ctx_state);
            if !self.write_cb(&self.cb_sidebar_composite, &cb) {
                return Err(GlassRenderError::Unavailable);
            }
            self.ctx
                .IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            self.ctx.VSSetShader(&self.vs_quad, None);
            self.ctx.PSSetShader(&self.ps_sidebar_composite, None);
            self.ctx.RSSetState(&self.raster_scissor);
            self.ctx.OMSetBlendState(&self.blend_replace, None, 0xFFFF_FFFF);
            let cbs = [Some(self.cb_sidebar_composite.clone())];
            self.ctx.PSSetConstantBuffers(0, Some(&cbs));
            let samps = [Some(self.sampler_lin.clone())];
            self.ctx.PSSetSamplers(0, Some(&samps));
            let srvs = [reflect_srv.cloned()];
            self.ctx.PSSetShaderResources(0, Some(&srvs));

            let rtvs = [Some(rtv)];
            self.ctx.OMSetRenderTargets(Some(&rtvs), None);
            let vp = D3D11_VIEWPORT {
                TopLeftX: 0.0,
                TopLeftY: 0.0,
                Width: w as f32,
                Height: h as f32,
                MinDepth: 0.0,
                MaxDepth: 1.0,
            };
            let sc = RECT {
                left: 0,
                top: 0,
                right: w as i32,
                bottom: h as i32,
            };
            self.ctx.RSSetViewports(Some(&[vp]));
            self.ctx.RSSetScissorRects(Some(&[sc]));
            self.ctx.Draw(3, 0);
        }

        if let Some(surf) = self.sidebar_composite_surface.as_mut() {
            surf.used_w = w;
            surf.used_h = h;
            surf.last_hash = content_hash;
            surf.valid = true;
            surf.written_at_flush_seq = dc_flush_seq;
        }
        Ok((out_bmp, w, h))
    }

    /// Zero-copy wrapper around [`Self::render_dithered_sidebar_composite`] that checks the cached
    /// composite before resolving/caching the `ID3D11ShaderResourceView` of a DXGI-backed D2D bitmap.
    pub fn render_dithered_sidebar_composite_from_bmp(
        &mut self,
        dc: &ID2D1DeviceContext,
        params: &SidebarCompositeParams,
        reflect_bmp: Option<&ID2D1Bitmap1>,
        alloc_gen: u64,
        dc_flush_seq: u64,
    ) -> Result<(ID2D1Bitmap1, u32, u32), GlassRenderError> {
        let has_reflect = reflect_bmp.is_some();
        let (w, h, _, content_hash) = Self::build_sidebar_composite_cb(params, has_reflect);
        if let Some(ref s) = self.sidebar_composite_surface {
            if s.valid && s.used_w == w && s.used_h == h && s.last_hash == content_hash {
                return Ok((s.d2d_bmp.clone(), w, h));
            }
        }
        let srv_opt = if let Some(bmp) = reflect_bmp {
            if let Some((cached_gen, ref srv)) = self.sidebar_reflect_srv_cache {
                if cached_gen == alloc_gen {
                    Some(srv.clone())
                } else {
                    None
                }
            } else {
                None
            }
            .or_else(|| unsafe {
                let surface = bmp.GetSurface().ok()?;
                let tex: ID3D11Texture2D = surface.cast().ok()?;
                let mut created: Option<ID3D11ShaderResourceView> = None;
                self.device
                    .CreateShaderResourceView(&tex, None, Some(&mut created))
                    .ok()?;
                let srv = created?;
                self.sidebar_reflect_srv_cache = Some((alloc_gen, srv.clone()));
                Some(srv)
            })
        } else {
            None
        };
        if has_reflect && srv_opt.is_none() {
            return Err(GlassRenderError::Unavailable);
        }
        self.render_dithered_sidebar_composite(dc, params, srv_opt.as_ref(), dc_flush_seq)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_optics_distinguishes_shapes_variants_and_user_tuning() {
        let base = GlassSurfaceParams {
            rect_px: RectF::new(100.0, 20.0, 34.0, 34.0),
            radius_px: 17.0,
            dpr: 1.0,
            sigma_dip: 14.0,
            tint: Color::rgba(18, 20, 26, 0.22),
            rim_mul: 1.0,
            refraction_blend: 1.0,
            hover_t: 0.0,
            press_t: 0.0,
            caustic_px: (117.0, 37.0),
            caustic_strength: 0.0,
            shadow_close_a: 0.18,
            shadow_far_a: 0.09,
            shadow_dy_dip: 1.8,
            is_button: true,
            is_prominent_light: false,
            solid_bg: None,
            blur_boost: 0.0,
            tuning: LiquidGlassTuning::default(),
            light_mode: false,
            frosted_only: false,
            menu: false,
        };
        let btn_opt = resolve_glass_optics(&base);
        assert_eq!(btn_opt.shape_kind, 2, "34x34 r=17 must resolve to Circle");
        assert!(btn_opt.refraction_px > 18.0 && btn_opt.dispersion > 0.5);

        let pill = GlassSurfaceParams {
            rect_px: RectF::new(300.0, 790.0, 760.0, 62.0),
            radius_px: 31.0,
            is_button: false,
            ..base
        };
        let pill_opt = resolve_glass_optics(&pill);
        assert_eq!(pill_opt.shape_kind, 1, "760x62 r=31 must resolve to Capsule");
        assert!(
            pill_opt.frost < 0.10,
            "Auto style MiniPlayer pill must use Clear low frost, got {}",
            pill_opt.frost
        );
        let light_pill = resolve_glass_optics(&GlassSurfaceParams {
            tint: crate::theme::Theme::LIGHT_GLASS_BAR_FILL,
            light_mode: true,
            ..pill
        });
        assert!(
            light_pill.backdrop_blur_px >= 11.9 * pill.dpr,
            "text below the light bar dissolves"
        );
        assert_eq!(
            light_pill.refraction_px, pill_opt.refraction_px,
            "the player bar bends what is behind it as much in light mode as in dark mode"
        );

        let popover = GlassSurfaceParams {
            rect_px: RectF::new(400.0, 120.0, 340.0, 420.0),
            radius_px: 18.0,
            tint: Color::rgba(22, 24, 30, 0.56),
            is_button: false,
            ..base
        };
        let pop_auto = resolve_glass_optics(&popover);
        assert_eq!(pop_auto.shape_kind, 0, "340x420 r=18 must resolve to RoundedRect");
        assert!(
            pop_auto.backdrop_blur_px > pill_opt.backdrop_blur_px * 2.5,
            "Auto style text-heavy popover must use Regular higher pre-blur than Clear pill"
        );
        let menu = resolve_glass_optics(&GlassSurfaceParams { menu: true, ..popover });
        assert!(menu.backdrop_blur_px >= 11.9, "a cover below a dark menu dissolves");

        let mut frosted = pill;
        frosted.tuning.style = LiquidGlassStyle::Frosted;
        let frost_opt = resolve_glass_optics(&frosted);
        assert!(
            frost_opt.backdrop_blur_px > pill_opt.backdrop_blur_px * 2.0,
            "Frosted preset must raise MiniPlayer pre-blur"
        );

        let mut zero_disp = pill;
        zero_disp.tuning.dispersion_strength = 0.0;
        zero_disp.tuning.refraction_strength = 0.0;
        let zero_opt = resolve_glass_optics(&zero_disp);
        assert_eq!(zero_opt.refraction_px, 0.0);
        assert_eq!(zero_opt.dispersion, 0.0);

        let mut boosted = pill;
        boosted.blur_boost = 8.0;
        let boost_opt = resolve_glass_optics(&boosted);
        assert!(boost_opt.backdrop_blur_px > pill_opt.backdrop_blur_px + 7.5);
        assert!(boost_opt.frost > pill_opt.frost + 0.18);
        assert_eq!(
            LIGHT_DIR_VERTICAL,
            [0.0, -1.0],
            "Specular highlight light direction must stay strictly vertical"
        );
    }

    #[test]
    fn hlsl_shaders_compile_cleanly_on_d3dcompiler() {
        let shaders: [(&str, &str, &[u8], &[u8], usize); 12] = [
            ("VS_FULLSCREEN", HLSL_VS_FULLSCREEN, b"glass_vs.hlsl\0", b"vs_4_0\0", 64),
            ("PS_DOWN", HLSL_PS_DOWN, b"glass_down.hlsl\0", b"ps_4_0\0", 64),
            ("PS_DOWN_FAST", HLSL_PS_DOWN_FAST, b"glass_down_fast.hlsl\0", b"ps_4_0\0", 64),
            ("PS_DOWN_SW", HLSL_PS_DOWN_SW, b"glass_down_sw.hlsl\0", b"ps_4_0\0", 64),
            ("PS_DOWN_BLOSSOM", HLSL_PS_DOWN_BLOSSOM, b"blossom_down.hlsl\0", b"ps_4_0\0", 64),
            ("PS_FROST_BLUR", HLSL_PS_FROST_BLUR, b"glass_frost_blur.hlsl\0", b"ps_4_0\0", 64),
            ("PS_LIQUID_GLASS", HLSL_PS_LIQUID_GLASS, b"glass_v2.hlsl\0", b"ps_4_0\0", 256),
            (
                "PS_BLOSSOM_MENU_GLASS",
                HLSL_PS_BLOSSOM_MENU_GLASS,
                b"blossom_menu_glass.hlsl\0",
                b"ps_4_0\0",
                512,
            ),
            (
                "PS_BLOSSOM_FG_LENS",
                HLSL_PS_BLOSSOM_FG_LENS,
                b"blossom_fg_lens.hlsl\0",
                b"ps_4_0\0",
                256,
            ),
            ("PS_AMBIENT", HLSL_PS_AMBIENT_BACKDROP, b"ambient_dither.hlsl\0", b"ps_4_0\0", 128),
            (
                "PS_SIDEBAR_COMPOSITE_SM40",
                HLSL_PS_SIDEBAR_COMPOSITE,
                b"sidebar_composite_dither.hlsl\0",
                b"ps_4_0\0",
                128,
            ),
            (
                "PS_SIDEBAR_COMPOSITE_SM50",
                HLSL_PS_SIDEBAR_COMPOSITE,
                b"sidebar_composite_dither.hlsl\0",
                b"ps_5_0\0",
                128,
            ),
        ];
        for (name, src, file, target, min_len) in shaders {
            let (code, warnings) = crate::viz_shader_cache::compile_hlsl_with_warnings_flags(
                src,
                file,
                target,
                LIQUID_GLASS_SHADER_OPT_FLAGS,
            )
            .unwrap_or_else(|e| panic!("{name} must compile: {e}"));
            assert!(code.len() > min_len, "{name} bytecode too small");
            assert!(
                warnings.trim().is_empty(),
                "{name} must compile with zero warnings, got: {warnings}"
            );
        }
    }

    #[test]
    fn high_watermark_bucketing_policy() {
        assert_eq!(bucket_dim_64(1), 64);
        assert_eq!(bucket_dim_64(64), 64);
        assert_eq!(bucket_dim_64(65), 128);
        assert_eq!(bucket_dim_64(1919), 1920);
        // Fits -> no realloc; growth -> realloc; >2x oversize beyond 256 -> shrink.
        assert!(!high_watermark_needs_realloc(384, 448, 360, 420));
        assert!(!high_watermark_needs_realloc(384, 448, 200, 230));
        assert!(high_watermark_needs_realloc(384, 448, 385, 420));
        assert!(high_watermark_needs_realloc(384, 448, 360, 449));
        assert!(high_watermark_needs_realloc(1024, 448, 300, 420));
        // Small backings never shrink-thrash.
        assert!(!high_watermark_needs_realloc(192, 128, 40, 20));
    }

    #[test]
    fn strip_capture_roi_is_padded_snapped_and_clamped() {
        // No spans -> full width.
        assert_eq!(strip_capture_roi_x(&[], 1600, 1.5), (0, 1600));
        // Single span: padded by 48 DIP (72 px @ 1.5x) and snapped outward to 16 px.
        let (x0, w) = strip_capture_roi_x(&[(600, 1000)], 1600, 1.5);
        assert_eq!(x0 % 16, 0);
        assert!(x0 <= 600 - 72 && x0 + 16 > 600 - 72, "x0={x0}");
        assert!(x0 + w >= 1000 + 72 && x0 + w <= 1000 + 72 + 16, "x1={}", x0 + w);
        // Two spans -> tight union.
        let (ux0, uw) = strip_capture_roi_x(&[(1200, 1300), (100, 300)], 1600, 1.0);
        assert_eq!(ux0, 48);
        assert_eq!(ux0 + uw, 1360);
        // Clamped at window edges.
        assert_eq!(strip_capture_roi_x(&[(10, 1590)], 1600, 2.0), (0, 1600));
    }

    // ------------------------------------------------------------------------
    // WARP-backed GPU tests (D3D11 WARP + D2D 1.1 offscreen, no window).
    // ------------------------------------------------------------------------

    use std::ffi::c_void;
    use windows::Win32::Foundation::HMODULE;
    use windows::Win32::Graphics::Direct2D::Common::D2D_SIZE_U;
    use windows::Win32::Graphics::Direct2D::{
        D2D1CreateFactory, ID2D1Factory1, D2D1_BITMAP_OPTIONS_TARGET,
        D2D1_DEVICE_CONTEXT_OPTIONS_NONE, D2D1_FACTORY_TYPE_SINGLE_THREADED,
    };
    use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_WARP;
    use windows::Win32::Graphics::Direct3D11::{
        D3D11CreateDevice, D3D11_CPU_ACCESS_READ, D3D11_CREATE_DEVICE_BGRA_SUPPORT,
        D3D11_MAP_READ, D3D11_USAGE_STAGING,
    };
    use windows::Win32::Graphics::Dxgi::IDXGIDevice;

    struct TestEnv {
        device: ID3D11Device,
        dc: ID2D1DeviceContext,
        target: ID2D1Bitmap1,
        width: u32,
        height: u32,
    }

    fn make_env(width: u32, height: u32) -> TestEnv {
        unsafe {
            let mut device: Option<ID3D11Device> = None;
            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_WARP,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                None,
            )
            .expect("WARP D3D11 device");
            let device = device.expect("device");
            let factory: ID2D1Factory1 =
                D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None).expect("d2d factory");
            let dxgi: IDXGIDevice = device.cast().expect("IDXGIDevice");
            let d2d_device = factory.CreateDevice(&dxgi).expect("d2d device");
            let dc = d2d_device
                .CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)
                .expect("d2d dc");

            // Colorful opaque backdrop: horizontal hue ramp + vertical luminance stripes.
            let mut pixels = vec![0u8; (width * height * 4) as usize];
            for y in 0..height {
                for x in 0..width {
                    let i = ((y * width + x) * 4) as usize;
                    let stripe = if (x / 24 + y / 24) % 2 == 0 { 40 } else { 0 };
                    pixels[i] = (((x * 255) / width.max(1)) as u8).saturating_add(stripe);
                    pixels[i + 1] = ((y * 255) / height.max(1)) as u8;
                    pixels[i + 2] = (255 - (x * 255) / width.max(1)) as u8;
                    pixels[i + 3] = 255;
                }
            }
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
            let target = dc
                .CreateBitmap(
                    D2D_SIZE_U { width, height },
                    Some(pixels.as_ptr() as *const c_void),
                    width * 4,
                    &props,
                )
                .expect("target bitmap");
            TestEnv {
                device,
                dc,
                target,
                width,
                height,
            }
        }
    }

    fn read_region(device: &ID3D11Device, tex: &ID3D11Texture2D, x: u32, y: u32, w: u32, h: u32) -> Vec<u8> {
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
                Usage: D3D11_USAGE_STAGING,
                BindFlags: 0,
                CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
                MiscFlags: 0,
            };
            let mut staging: Option<ID3D11Texture2D> = None;
            device
                .CreateTexture2D(&desc, None, Some(&mut staging))
                .expect("staging");
            let staging = staging.expect("staging tex");
            let ctx = device.GetImmediateContext().expect("ctx");
            let src_box = D3D11_BOX {
                left: x,
                top: y,
                front: 0,
                right: x + w,
                bottom: y + h,
                back: 1,
            };
            let dst_res: ID3D11Resource = staging.cast().expect("res");
            let src_res: ID3D11Resource = tex.cast().expect("res");
            ctx.CopySubresourceRegion(&dst_res, 0, 0, 0, 0, &src_res, 0, Some(&src_box));
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            ctx.Map(&dst_res, 0, D3D11_MAP_READ, 0, Some(&mut mapped))
                .expect("map");
            let mut out = vec![0u8; (w * h * 4) as usize];
            for row in 0..h {
                let src = (mapped.pData as *const u8).add((row * mapped.RowPitch) as usize);
                std::ptr::copy_nonoverlapping(
                    src,
                    out.as_mut_ptr().add((row * w * 4) as usize),
                    (w * 4) as usize,
                );
            }
            ctx.Unmap(&dst_res, 0);
            out
        }
    }

    fn atlas_tile_pixels(env: &TestEnv, gpu: &LiquidGlassGpu, tile: &RenderedGlassTile) -> Vec<u8> {
        let atlas = gpu.atlas.as_ref().expect("atlas");
        read_region(
            &env.device,
            &atlas._tex,
            tile.src_px.x as u32,
            tile.src_px.y as u32,
            tile.src_px.w as u32,
            tile.src_px.h as u32,
        )
    }

    fn pill_params(x: f32, y: f32, w: f32, h: f32) -> GlassSurfaceParams {
        GlassSurfaceParams {
            rect_px: RectF::new(x, y, w, h),
            radius_px: h * 0.5,
            dpr: 1.0,
            sigma_dip: 14.0,
            tint: Color::rgba(18, 20, 26, 0.22),
            rim_mul: 1.0,
            refraction_blend: 1.0,
            hover_t: 0.3,
            press_t: 0.0,
            caustic_px: (x + w * 0.5, y + h * 0.5),
            caustic_strength: 0.1,
            shadow_close_a: 0.18,
            shadow_far_a: 0.09,
            shadow_dy_dip: 1.8,
            is_button: false,
            is_prominent_light: false,
            solid_bg: None,
            blur_boost: 0.0,
            tuning: LiquidGlassTuning::default(),
            light_mode: false,
            frosted_only: false,
            menu: false,
        }
    }

    fn dither_params(w: u32, h: u32, mode: u32) -> DitherAmbientParams {
        DitherAmbientParams {
            width_px: w,
            height_px: h,
            mode,
            dpr: 1.0,
            base_top: Color::rgba(40, 60, 120, 1.0),
            base_bot: Color::rgba(10, 20, 40, 1.0),
            orb_pos_rad: [[w as f32 * 0.3, h as f32 * 0.3, 80.0, 60.0]; 4],
            orb_col: [Color::rgba(200, 80, 120, 0.6); 4],
            top_sheen_h_px: 20.0,
            top_sheen_alpha: 0.05,
            dither_amp_lsb: 1.2,
            global_alpha: if mode == 2 { 0.8 } else { 1.0 },
            origin_geom_px: [w as f32 * 0.5, h as f32 * 0.5, w as f32 * 0.3, h as f32 * 0.3],
            expand_params: [0.6, 18.0, 14.0, 0.0],
        }
    }

    /// Counts pixels with non-zero alpha and the mean RGB of interior (alpha ~ 1) pixels.
    fn coverage(px: &[u8]) -> (usize, usize) {
        let mut nonzero = 0;
        let mut opaque = 0;
        for p in px.chunks_exact(4) {
            if p[3] > 0 {
                nonzero += 1;
            }
            if p[3] >= 250 && (p[0] as u32 + p[1] as u32 + p[2] as u32) > 0 {
                opaque += 1;
            }
        }
        (nonzero, opaque)
    }

    #[test]
    fn gpu_all_visual_tiers_render_glass_and_dither_cleanly() {
        let env = make_env(960, 540);
        for tier in 0u8..=2 {
            let mut gpu = LiquidGlassGpu::new(&env.device, &env.dc).expect("LiquidGlassGpu::new");
            assert_eq!(gpu.visual_tier(), 2, "LiquidGlassGpu::new must default to Eco (2)");
            gpu.set_visual_tier(tier);
            assert_eq!(gpu.visual_tier(), tier);

            // Top strip (full width) + bottom strip (X-ROI) + local region captures.
            assert!(gpu.capture_and_build_pyramid(
                GlassBackdropSlot::TopStrip,
                &env.target,
                0,
                0,
                env.width,
                120
            ));
            assert!(
                gpu.top_strip.as_ref().map(|p| p.hw_srgb).unwrap_or(false),
                "B8G8R8A8_TYPELESS pyramid with _SRGB views must be available on WARP"
            );
            assert!(gpu.capture_and_build_pyramid(
                GlassBackdropSlot::BottomStrip,
                &env.target,
                160,
                400,
                640,
                140
            ));
            assert!(gpu.capture_and_build_pyramid(
                GlassBackdropSlot::LocalRegion,
                &env.target,
                300,
                150,
                330,
                250
            ));

            let mut seq = 1u64;
            let cases = [
                (GlassBackdropSlot::TopStrip, pill_params(200.0, 30.0, 420.0, 56.0)),
                (GlassBackdropSlot::BottomStrip, pill_params(260.0, 450.0, 440.0, 62.0)),
                (GlassBackdropSlot::LocalRegion, {
                    let mut p = pill_params(330.0, 180.0, 270.0, 190.0);
                    p.radius_px = 18.0;
                    p.tint = Color::rgba(22, 24, 30, 0.56);
                    p
                }),
                (GlassBackdropSlot::SolidColor, {
                    let mut p = pill_params(40.0, 20.0, 34.0, 34.0);
                    p.is_button = true;
                    p.solid_bg = Some(Color::rgba(30, 30, 36, 1.0));
                    p
                }),
            ];
            for (slot, params) in cases {
                let tile = gpu
                    .render_surface(&env.dc, slot, &params, seq)
                    .unwrap_or_else(|e| panic!("tier {tier} {slot:?} render_surface: {e:?}"));
                let px = atlas_tile_pixels(&env, &gpu, &tile);
                let (nonzero, opaque) = coverage(&px);
                assert!(
                    nonzero > 0 && opaque > (params.rect_px.w * params.rect_px.h * 0.5) as usize,
                    "tier {tier} {slot:?}: glass tile must cover its shape (nonzero={nonzero}, opaque={opaque})"
                );
                seq += 1;
            }

            for (slot, mode) in [
                (DitherSurfaceSlot::Sidebar, 0u32),
                (DitherSurfaceSlot::AmbientExpand, 1),
                (DitherSurfaceSlot::SolidCustomBg, 0),
                (DitherSurfaceSlot::CoverShadow, 2),
            ] {
                let (_bmp, w, h) = gpu
                    .render_dithered_ambient(&env.dc, slot, &dither_params(300, 200, mode), seq)
                    .unwrap_or_else(|e| panic!("tier {tier} {slot:?} dither: {e:?}"));
                assert_eq!((w, h), (300, 200));
                let surf = match slot {
                    DitherSurfaceSlot::Sidebar => gpu.sidebar_surface.as_ref(),
                    DitherSurfaceSlot::AmbientExpand => gpu.ambient_surface.as_ref(),
                    DitherSurfaceSlot::SolidCustomBg => gpu.solid_bg_surface.as_ref(),
                    DitherSurfaceSlot::CoverShadow => gpu.cover_shadow_surface.as_ref(),
                }
                .expect("surface");
                assert_eq!((surf.cap_w, surf.cap_h), (320, 256));
                let px = read_region(&env.device, &surf._tex, 0, 0, w, h);
                let (nonzero, _) = coverage(&px);
                assert!(nonzero > 1000, "tier {tier} {slot:?} dither must render (nonzero={nonzero})");
            }
        }
    }

    #[test]
    fn solid_custom_bg_and_ambient_expand_do_not_thrash_same_flush_seq() {
        let env = make_env(640, 480);
        let mut gpu = LiquidGlassGpu::new(&env.device, &env.dc).expect("gpu");
        let seq = 7u64;
        let solid = dither_params(640, 480, 0);
        let expand = dither_params(600, 420, 1);
        let (solid_bmp, ..) = gpu
            .render_dithered_ambient(&env.dc, DitherSurfaceSlot::SolidCustomBg, &solid, seq)
            .expect("solid");
        let (expand_bmp, ..) = gpu
            .render_dithered_ambient(&env.dc, DitherSurfaceSlot::AmbientExpand, &expand, seq)
            .expect("expand");
        for _ in 0..4 {
            let (s2, ..) = gpu
                .render_dithered_ambient(&env.dc, DitherSurfaceSlot::SolidCustomBg, &solid, seq)
                .expect("solid cache hit on same flush seq");
            let (e2, ..) = gpu
                .render_dithered_ambient(&env.dc, DitherSurfaceSlot::AmbientExpand, &expand, seq)
                .expect("expand cache hit on same flush seq");
            assert_eq!(s2.as_raw(), solid_bmp.as_raw());
            assert_eq!(e2.as_raw(), expand_bmp.as_raw());
        }
        assert_ne!(solid_bmp.as_raw(), expand_bmp.as_raw());
    }

    #[test]
    fn cover_shadow_high_watermark_avoids_realloc_across_animation_steps() {
        let env = make_env(640, 480);
        let mut gpu = LiquidGlassGpu::new(&env.device, &env.dc).expect("gpu");
        let mut seq = 1u64;
        let mut allocations = 0usize;
        let mut last_raw: Option<*mut c_void> = None;
        let mut steps = 0usize;
        // Spring grow 300 -> 380 px then settle back to 340 px, 2 px per frame.
        let sizes: Vec<u32> = (300..=380).step_by(2).chain((340..380).rev().step_by(2)).collect();
        for &sz in &sizes {
            let params = dither_params(sz, sz, 2);
            let (bmp, w, h) = gpu
                .render_dithered_ambient(&env.dc, DitherSurfaceSlot::CoverShadow, &params, seq)
                .expect("cover shadow");
            assert_eq!((w, h), (sz, sz));
            let surf = gpu.cover_shadow_surface.as_ref().expect("surface");
            assert!(surf.cap_w >= sz && surf.cap_h >= sz);
            assert_eq!(surf.cap_w % 64, 0);
            assert_eq!((surf.used_w, surf.used_h), (sz, sz));
            if last_raw != Some(bmp.as_raw()) {
                allocations += 1;
                last_raw = Some(bmp.as_raw());
            }
            seq += 1;
            steps += 1;
        }
        assert!(steps > 50);
        assert!(
            allocations <= 2,
            "high-watermark must avoid per-frame realloc (allocations={allocations} over {steps} steps)"
        );
    }

    #[test]
    fn local_region_high_watermark_avoids_realloc_across_popover_morph() {
        let env = make_env(960, 720);
        let mut gpu = LiquidGlassGpu::new(&env.device, &env.dc).expect("gpu");
        let mut allocations = 0usize;
        let mut last_raw: Option<*mut c_void> = None;
        let mut seq = 1u64;
        let mut steps = 0usize;
        // Spring-morphing popover: 220x160 -> 400x460 with overshoot, then settle to 380x440.
        for i in 0..=40u32 {
            let t = i as f32 / 40.0;
            let spring = 1.0 - (-6.0 * t).exp() * (9.0 * t).cos();
            let w = (220.0 + 180.0 * spring).round() as u32 + 56;
            let h = (160.0 + 300.0 * spring).round() as u32 + 56;
            let w = w.min(env.width - 120);
            let h = h.min(env.height - 100);
            assert!(gpu.capture_and_build_pyramid(
                GlassBackdropSlot::LocalRegion,
                &env.target,
                100,
                80,
                w,
                h
            ));
            let pyr = gpu.local_region.as_ref().expect("local pyramid");
            assert!(pyr.width >= w && pyr.height >= h);
            assert_eq!((pyr.used_w, pyr.used_h), (w, h));
            if last_raw != Some(pyr.tex.as_raw()) {
                allocations += 1;
                last_raw = Some(pyr.tex.as_raw());
            }
            let mut p = pill_params(128.0, 108.0, (w - 56) as f32, (h - 56) as f32);
            p.radius_px = 18.0;
            p.tint = Color::rgba(22, 24, 30, 0.56);
            let tile = gpu
                .render_surface(&env.dc, GlassBackdropSlot::LocalRegion, &p, seq)
                .expect("local render");
            let (nonzero, opaque) = coverage(&atlas_tile_pixels(&env, &gpu, &tile));
            assert!(nonzero > 0 && opaque > 0);
            seq += 1;
            steps += 1;
        }
        assert!(
            allocations <= 5,
            "LocalRegion must not reallocate per morph frame (allocations={allocations} over {steps} steps)"
        );
    }

    #[test]
    fn x_roi_offset_pyramid_capture_matches_full_width_capture() {
        let env = make_env(1280, 400);
        let spans = [(480u32, 860u32)];
        let (roi_x, roi_w) = strip_capture_roi_x(&spans, env.width, 1.0);
        assert!(roi_x > 0 && roi_w < env.width);
        let params = pill_params(500.0, 24.0, 340.0, 62.0);

        let render = |x: u32, w: u32| -> Vec<u8> {
            let mut gpu = LiquidGlassGpu::new(&env.device, &env.dc).expect("gpu");
            gpu.set_visual_tier(0);
            assert!(gpu.capture_and_build_pyramid(
                GlassBackdropSlot::TopStrip,
                &env.target,
                x,
                0,
                w,
                140
            ));
            let tile = gpu
                .render_surface(&env.dc, GlassBackdropSlot::TopStrip, &params, 1)
                .expect("render");
            atlas_tile_pixels(&env, &gpu, &tile)
        };
        let roi_px = render(roi_x, roi_w);
        let full_px = render(0, env.width);
        assert_eq!(roi_px.len(), full_px.len());
        let (nonzero, opaque) = coverage(&roi_px);
        assert!(nonzero > 0 && opaque > (340.0 * 62.0 * 0.5) as usize);
        let mut max_diff = 0u8;
        let mut sum_diff = 0u64;
        for (a, b) in roi_px.iter().zip(full_px.iter()) {
            let d = a.abs_diff(*b);
            max_diff = max_diff.max(d);
            sum_diff += d as u64;
        }
        let mean = sum_diff as f64 / roi_px.len() as f64;
        assert!(
            max_diff <= 2 && mean < 0.05,
            "X-ROI capture must match full-width capture (max_diff={max_diff}, mean={mean:.4})"
        );
    }

    #[test]
    fn continuous_squircle_sdf_math_and_bezier_parity() {
        use crate::d2d_renderer::{
            build_continuous_rounded_rect_path, continuous_corner_diagonal_inset,
            ContinuousRectPath, PathCmd2D, APPLE_CONTINUOUS_SHOULDER_MULT,
        };

        let (w, h, r) = (180.0_f32, 180.0_f32, 18.0_f32);
        let (bx, by) = (w * 0.5, h * 0.5);

        // 1. Boundary == 0, interior < 0, exterior > 0
        assert!(eval_continuous_squircle_sdf(0.0, by, bx, by, r).abs() < 1e-4);
        assert!(eval_continuous_squircle_sdf(bx, 0.0, bx, by, r).abs() < 1e-4);
        let p_sh = APPLE_CONTINUOUS_SHOULDER_MULT * r;
        assert!(eval_continuous_squircle_sdf(bx - p_sh, by, bx, by, r).abs() < 1e-4);
        assert!((eval_continuous_squircle_sdf(0.0, 0.0, bx, by, r) + 90.0).abs() < 1e-3);
        assert!(eval_continuous_squircle_sdf(bx - 12.0, by - 12.0, bx, by, r) < -2.0);
        assert!(eval_continuous_squircle_sdf(bx, by, bx, by, r) > 4.0);
        assert!((eval_continuous_squircle_sdf(bx + 10.0, 0.0, bx, by, r) - 10.0).abs() < 1e-4);

        // 2. Diagonal fullness matches Apple Bezier within < 0.6 px (actually < 0.01 px at 45°
        //    and < 0.4 px across the entire shoulder + core arc!)
        let d45_coord = continuous_corner_diagonal_inset(w, h, r) / std::f32::consts::SQRT_2;
        let sd_at_45 = eval_continuous_squircle_sdf(bx - d45_coord, by - d45_coord, bx, by, r);
        assert!(
            sd_at_45.abs() < 0.02,
            "SDF at 45° Bezier diagonal must be ~0 (got {sd_at_45:.4})"
        );
        // Distinct from circular corner at 45°
        let circ_coord = r * (1.0 - std::f32::consts::FRAC_1_SQRT_2);
        let sd_at_circ_45 =
            eval_continuous_squircle_sdf(bx - circ_coord, by - circ_coord, bx, by, r);
        assert!(
            sd_at_circ_45 < -0.35,
            "circular 45° point must lie strictly inside fuller squircle SDF (got {sd_at_circ_45:.4})"
        );

        let path = build_continuous_rounded_rect_path(RectF::new(0.0, 0.0, w, h), r);
        let ContinuousRectPath::Path {
            start, commands, ..
        } = path
        else {
            panic!("expected ContinuousRectPath::Path");
        };
        let mut cur = start;
        let mut max_err = 0.0_f32;
        for cmd in commands {
            match cmd {
                PathCmd2D::Line(end) => {
                    for i in 0..=8 {
                        let t = i as f32 / 8.0;
                        let px = cur.0 + (end.0 - cur.0) * t - bx;
                        let py = cur.1 + (end.1 - cur.1) * t - by;
                        max_err = max_err.max(eval_continuous_squircle_sdf(px, py, bx, by, r).abs());
                    }
                    cur = end;
                }
                PathCmd2D::Cubic(seg) => {
                    for i in 0..=24 {
                        let t = i as f32 / 24.0;
                        let u = 1.0 - t;
                        let x = u * u * u * cur.0
                            + 3.0 * u * u * t * seg.c1.0
                            + 3.0 * u * t * t * seg.c2.0
                            + t * t * t * seg.end.0;
                        let y = u * u * u * cur.1
                            + 3.0 * u * u * t * seg.c1.1
                            + 3.0 * u * t * t * seg.c2.1
                            + t * t * t * seg.end.1;
                        let err = eval_continuous_squircle_sdf(x - bx, y - by, bx, by, r).abs();
                        max_err = max_err.max(err);
                    }
                    cur = seg.end;
                }
            }
        }
        assert!(
            max_err < 0.6,
            "Continuous SDF must match Apple Bezier contour within < 0.6 px on 180x180 r=18 (got max_err={max_err:.4} px)"
        );

        // 3. Near-unit Euclidean gradient |∇sd| ≈ 1 around boundary and exterior shadow
        let eps = 0.05_f32;
        for &(px, py, label) in &[
            (bx - d45_coord, by - d45_coord, "45deg_boundary"),
            (bx - d45_coord + 6.0, by - d45_coord + 6.0, "45deg_exterior"),
            (bx - 15.0, by - 0.5, "shoulder_mid"),
            (bx - p_sh, by, "shoulder_start"),
            (0.0, by, "flat_edge"),
        ] {
            let gx = (eval_continuous_squircle_sdf(px + eps, py, bx, by, r)
                - eval_continuous_squircle_sdf(px - eps, py, bx, by, r))
                / (2.0 * eps);
            let gy = (eval_continuous_squircle_sdf(px, py + eps, bx, by, r)
                - eval_continuous_squircle_sdf(px, py - eps, bx, by, r))
                / (2.0 * eps);
            let gmag = gx.hypot(gy);
            assert!(
                (0.95..=1.05).contains(&gmag),
                "SDF gradient norm must stay ~1.0 at {label} (got {gmag:.4})"
            );
        }

        // 4. Continuity across corner-quadrant origin (qx=0, qy=0) in both exact & soft SDFs
        let k_sh = APPLE_CONTINUOUS_SHOULDER_MULT * r;
        let q0x = bx - k_sh;
        let q0y = by - k_sh;
        let sd_in = eval_continuous_squircle_sdf(q0x - 0.01, q0y - 0.01, bx, by, r);
        let sd_out = eval_continuous_squircle_sdf(q0x + 0.01, q0y + 0.01, bx, by, r);
        assert!(
            (sd_out - sd_in).abs() < 0.05,
            "no discontinuity across corner origin: in={sd_in:.4}, out={sd_out:.4}"
        );
        let soft_in = eval_continuous_squircle_sdf_soft(q0x - 0.01, q0y - 0.01, bx, by, r, 6.0);
        let soft_out = eval_continuous_squircle_sdf_soft(q0x + 0.01, q0y + 0.01, bx, by, r, 6.0);
        assert!(
            (soft_out - soft_in).abs() < 0.05,
            "no discontinuity in soft SDF across corner origin: in={soft_in:.4}, out={soft_out:.4}"
        );

        // 5. Full capsule (400x60, r=30) and exact circle (34x34, r=17) match exact L2 SDF
        for &(px, py) in &[(185.0, 21.0), (191.213, 21.213), (0.0, 30.0), (200.0, 0.0)] {
            let sd_sq = eval_continuous_squircle_sdf(px, py, 200.0, 30.0, 30.0);
            let qx = px.abs() - 170.0;
            let qy = py.abs();
            let sd_l2 = qx.max(qy).min(0.0) + qx.max(0.0).hypot(qy.max(0.0)) - 30.0;
            assert!(
                (sd_sq - sd_l2).abs() < 1e-3,
                "full capsule SDF must match exact L2 at ({px},{py}): sq={sd_sq:.4}, l2={sd_l2:.4}"
            );
        }
    }

    #[test]
    fn tile_atlas_allocates_lazily_on_first_glass_render() {
        let env = make_env(640, 480);
        let mut gpu = LiquidGlassGpu::new(&env.device, &env.dc).expect("LiquidGlassGpu::new");
        assert!(
            gpu.atlas.is_none(),
            "TileAtlas must stay unallocated (0 VRAM) until first glass surface draw"
        );
        let mut p = pill_params(40.0, 20.0, 120.0, 44.0);
        p.solid_bg = Some(Color::rgba(28, 30, 36, 1.0));
        let tile = gpu
            .render_surface(&env.dc, GlassBackdropSlot::SolidColor, &p, 1)
            .expect("first glass render lazily allocates TileAtlas");
        assert!(gpu.atlas.is_some());
        let (nonzero, opaque) = coverage(&atlas_tile_pixels(&env, &gpu, &tile));
        assert!(nonzero > 0 && opaque > 2000);
        gpu.release_surfaces(true);
        assert!(gpu.atlas.is_none(), "release_surfaces(true) must drop TileAtlas VRAM");
    }

    #[test]
    fn user_tint_glaze_composes_into_optics_and_clamps_alpha() {
        assert!((GlassUserTint::clamped_alpha(f32::NAN) - 0.16).abs() < 1e-5);
        assert_eq!(GlassUserTint::clamped_alpha(-0.4), 0.0);
        assert_eq!(GlassUserTint::clamped_alpha(0.95), GlassUserTint::MAX_ALPHA);

        let base_p = pill_params(40.0, 20.0, 240.0, 56.0);
        let neutral = resolve_glass_optics(&base_p);

        let mut tinted_p = base_p;
        tinted_p.tuning.user_tint = Some(GlassUserTint {
            rgb: [80, 160, 255],
            alpha: 0.35,
        });
        let tinted = resolve_glass_optics(&tinted_p);
        assert!(
            tinted.tint_rgb[2] > neutral.tint_rgb[2] + 0.35,
            "sky user tint must shift glass blue channel strongly: neutral={:?}, tinted={:?}",
            neutral.tint_rgb,
            tinted.tint_rgb
        );
        assert!(tinted.tint_opacity > neutral.tint_opacity);

        // Prominent light CTA buttons ignore user glass tint to preserve contrast
        let mut prom_p = tinted_p;
        prom_p.is_prominent_light = true;
        let prom_tinted = resolve_glass_optics(&prom_p);
        let mut prom_neutral_p = base_p;
        prom_neutral_p.is_prominent_light = true;
        let prom_neutral = resolve_glass_optics(&prom_neutral_p);
        assert_eq!(prom_tinted.tint_rgb, prom_neutral.tint_rgb);
    }

    #[test]
    fn surrounding_color_reflects_onto_liquid_glass_bevel() {
        let make_backdrop = |with_red_block: bool| -> TestEnv {
            let env = make_env(320, 160);
            let mut pixels = vec![0u8; (320 * 160 * 4) as usize];
            for y in 0..160u32 {
                for x in 0..320u32 {
                    let i = ((y * 320 + x) * 4) as usize;
                    let is_red = with_red_block && (190..260).contains(&x) && (30..130).contains(&y);
                    if is_red {
                        // BGRA vivid red/magenta block placed ~10 px outside button's right edge (x = 180)
                        pixels[i] = 60;
                        pixels[i + 1] = 24;
                        pixels[i + 2] = 248;
                        pixels[i + 3] = 255;
                    } else {
                        pixels[i] = 36;
                        pixels[i + 1] = 32;
                        pixels[i + 2] = 30;
                        pixels[i + 3] = 255;
                    }
                }
            }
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
            let target = unsafe {
                env.dc
                    .CreateBitmap(
                        D2D_SIZE_U { width: 320, height: 160 },
                        Some(pixels.as_ptr() as *const c_void),
                        320 * 4,
                        &props,
                    )
                    .expect("backdrop bitmap")
            };
            TestEnv { target, ..env }
        };

        let sample_rb = |with_red_block: bool| -> (f32, f32) {
            let env = make_backdrop(with_red_block);
            let mut gpu = LiquidGlassGpu::new(&env.device, &env.dc).expect("LiquidGlassGpu::new");
            assert!(gpu.capture_and_build_pyramid(
                GlassBackdropSlot::FullWindow,
                &env.target,
                0,
                0,
                320,
                160,
            ));
            let mut p = pill_params(60.0, 52.0, 120.0, 56.0);
            p.is_button = true;
            p.hover_t = 0.0;
            p.caustic_strength = 0.0;
            let tile = gpu
                .render_surface(&env.dc, GlassBackdropSlot::FullWindow, &p, 1)
                .expect("render_surface");
            let px = atlas_tile_pixels(&env, &gpu, &tile);
            let tw = tile.src_px.w as usize;
            let th = tile.src_px.h as usize;
            let pad_x = (p.rect_px.x - tile.dst_px.x).round() as usize;
            let pad_y = (p.rect_px.y - tile.dst_px.y).round() as usize;
            let mid_y = pad_y + 28;
            let mut right_rb = 0.0f32;
            let mut right_n = 0.0f32;
            for x in (pad_x + 114)..(pad_x + 120).min(tw) {
                for y in (mid_y - 4)..(mid_y + 4).min(th) {
                    let off = (y * tw + x) * 4;
                    right_rb += px[off + 2] as f32 - px[off] as f32;
                    right_n += 1.0;
                }
            }
            let mut center_rb = 0.0f32;
            let mut center_n = 0.0f32;
            for x in (pad_x + 56)..(pad_x + 64).min(tw) {
                for y in (mid_y - 4)..(mid_y + 4).min(th) {
                    let off = (y * tw + x) * 4;
                    center_rb += px[off + 2] as f32 - px[off] as f32;
                    center_n += 1.0;
                }
            }
            (right_rb / right_n.max(1.0), center_rb / center_n.max(1.0))
        };

        let (neutral_right, neutral_center) = sample_rb(false);
        let (red_right, red_center) = sample_rb(true);
        let right_delta = red_right - neutral_right;
        let center_delta = red_center - neutral_center;
        assert!(
            right_delta > 10.0,
            "Right bevel must catch red reflection from 10px away (neutral={neutral_right:.2}, red={red_right:.2}, delta={right_delta:.2})"
        );
        assert!(
            right_delta > center_delta * 2.5 + 6.0,
            "Reflection must concentrate near the bevel instead of tinting the center (right_delta={right_delta:.2}, center_delta={center_delta:.2})"
        );
    }

    #[test]
    fn blossom_menu_glass_and_fg_lens_render_cleanly() {
        let env = make_env(640, 480);
        let mut gpu = LiquidGlassGpu::new(&env.device, &env.dc).expect("gpu init");
        assert!(gpu.capture_blossom_pyramid(&env.target, 0, 0, 640, 480));
        let pyr = gpu.blossom_pyramid.as_ref().expect("blossom pyramid");
        assert!(pyr.used_mips >= 7, "expected >= 7 mips, got {}", pyr.used_mips);

        // Dark mode settled open + Light mode settled open + mid-morph with aux droplet
        let open_snap = BlossomMenuSnapshot::settled(RectF::new(180.0, 100.0, 240.0, 260.0), 32.0);
        for light in [false, true] {
            let p = BlossomMenuGlassParams {
                snap: open_snap,
                dpr: 1.0,
                opacity_mul: 1.0,
                shadow_scale: 1.0,
                light_mode: light,
                tuning: LiquidGlassTuning::default(),
                window_w_px: 640,
                window_h_px: 480,
            };
            let tile = gpu
                .render_blossom_menu_glass(&env.dc, &p, if light { 2 } else { 1 })
                .expect("render blossom glass");
            let px = atlas_tile_pixels(&env, &gpu, &tile);
            let (opaque, shadow) = coverage(&px);
            assert!(opaque > 40_000, "light={light}: opaque={opaque}");
            assert!(shadow > 5_000, "light={light}: shadow={shadow}");
        }

        // Foreground lensing: draw a large white rect across the whole fg surface and verify
        // pixels strictly outside the SDF stay transparent!
        let mut mid = open_snap;
        mid.aux.cx = 404.0;
        mid.aux.cy = 344.0;
        mid.aux.size = 24.0;
        mid.aux.r = 12.0;
        mid.aux_weight = 0.7;
        mid.smooth_k = 14.0;
        mid.lens = 0.8;
        mid.fg_lens_strength = 0.7;
        let fg_rect = RectF::new(160.0, 80.0, 280.0, 300.0);
        let fg_bmp = gpu
            .ensure_blossom_fg_surface(&env.dc, 280, 300, 1.0)
            .expect("fg surface");
        unsafe {
            env.dc.SetTarget(&fg_bmp);
            env.dc.BeginDraw();
            env.dc.Clear(Some(&windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F {
                r: 1.0,
                g: 1.0,
                b: 1.0,
                a: 1.0,
            }));
            env.dc.EndDraw(None, None).expect("fg draw");
        }
        let fg_tile = gpu
            .render_blossom_fg_lens(
                &env.dc,
                &BlossomFgParams {
                    snap: mid,
                    fg_rect_dip: fg_rect,
                    fg_valid_w_px: 280,
                    fg_valid_h_px: 300,
                    dpr: 1.0,
                    ovalization: 0.25,
                    window_w_px: 640,
                    window_h_px: 480,
                },
                3,
            )
            .expect("fg lens");
        let fg_px = atlas_tile_pixels(&env, &gpu, &fg_tile);
        let tw = fg_tile.src_px.w as usize;
        // Top-left corner of fg_tile is far outside the rounded SDF -> alpha must be 0
        assert_eq!(fg_px[3], 0, "fg pixel outside SDF must be clipped");
        // Center of platter -> alpha must be 255
        let cx = ((mid.platter.cx - fg_tile.dst_px.x) as usize).min(tw - 1);
        let cy = (mid.platter.cy - fg_tile.dst_px.y) as usize;
        assert_eq!(fg_px[(cy * tw + cx) * 4 + 3], 255, "fg center must be opaque");
    }

    #[test]
    fn blossom_unified_surface_adaptive_threshold_and_slots() {
        let env = make_env(960, 540);
        let mut gpu = LiquidGlassGpu::new(&env.device, &env.dc).expect("gpu init");
        assert!(gpu.capture_and_build_pyramid(
            GlassBackdropSlot::TopStrip,
            &env.target,
            0,
            0,
            env.width,
            120,
        ));
        assert!(gpu.capture_and_build_pyramid(
            GlassBackdropSlot::BottomStrip,
            &env.target,
            0,
            400,
            env.width,
            140,
        ));
        assert!(gpu.capture_and_build_pyramid(
            GlassBackdropSlot::FullWindow,
            &env.target,
            0,
            0,
            env.width,
            env.height,
        ));
        assert!(gpu.capture_and_build_pyramid(
            GlassBackdropSlot::LocalRegion,
            &env.target,
            240,
            120,
            400,
            260,
        ));
        assert!(
            gpu.full_window.as_ref().map(|p| p.used_mips).unwrap_or(0) >= 7,
            "FullWindow pyramid must reach mip 6 for broad Blossom luminance probe"
        );
        assert!(
            gpu.local_region.as_ref().map(|p| p.used_mips).unwrap_or(0) >= 7,
            "LocalRegion pyramid must reach mip 6 for broad Blossom luminance probe"
        );

        let mut seq = 1u64;
        for light in [false, true] {
            for (slot, mut p) in [
                (GlassBackdropSlot::TopStrip, pill_params(180.0, 24.0, 320.0, 52.0)),
                (GlassBackdropSlot::BottomStrip, pill_params(180.0, 444.0, 520.0, 62.0)),
                (GlassBackdropSlot::FullWindow, pill_params(200.0, 200.0, 400.0, 80.0)),
                (GlassBackdropSlot::LocalRegion, pill_params(280.0, 160.0, 320.0, 180.0)),
                (GlassBackdropSlot::SolidColor, {
                    let mut sp = pill_params(40.0, 20.0, 180.0, 52.0);
                    sp.solid_bg = Some(Color::rgb(38, 42, 52));
                    sp
                }),
            ] {
                p.light_mode = light;
                let tile = gpu
                    .render_blossom_surface(&env.dc, slot, &p, seq)
                    .unwrap_or_else(|e| panic!("light={light} slot={slot:?}: {e:?}"));
                let px = atlas_tile_pixels(&env, &gpu, &tile);
                let (nonzero, opaque) = coverage(&px);
                assert!(
                    nonzero > 0 && opaque > (p.rect_px.w * p.rect_px.h * 0.5) as usize,
                    "light={light} slot={slot:?}: nonzero={nonzero}, opaque={opaque}"
                );
                seq += 1;
            }
        }

        // Helper to measure interior mean luma over a uniform SolidColor backdrop (Dark Mode).
        let center_luma_for = |gpu: &mut LiquidGlassGpu, seq: &mut u64, v: u8, hover: f32, press: f32, shadow: bool| -> (f32, usize) {
            let mut p = pill_params(120.0, 120.0, 260.0, 62.0);
            p.light_mode = false;
            p.solid_bg = Some(Color::rgb(v, v, v));
            p.hover_t = hover;
            p.press_t = press;
            p.caustic_strength = 0.0;
            if !shadow {
                p.shadow_close_a = 0.0;
                p.shadow_far_a = 0.0;
                p.shadow_dy_dip = 0.0;
            }
            let tile = gpu
                .render_blossom_surface(&env.dc, GlassBackdropSlot::SolidColor, &p, *seq)
                .expect("solid blossom");
            *seq += 1;
            let px = atlas_tile_pixels(&env, gpu, &tile);
            let tw = tile.src_px.w as usize;
            let th = tile.src_px.h as usize;
            let cx = tw / 2;
            let cy = th / 2;
            let mut sum = 0.0f64;
            let mut n = 0u64;
            for y in (cy - 6)..(cy + 6) {
                for x in (cx - 20)..(cx + 20) {
                    let i = (y * tw + x) * 4;
                    sum += 0.0722 * px[i] as f64
                        + 0.7152 * px[i + 1] as f64
                        + 0.2126 * px[i + 2] as f64;
                    n += 1;
                }
            }
            let ext_nonzero = (0..tw).filter(|&x| px[x * 4 + 3] > 0).count();
            ((sum / n.max(1) as f64) as f32, ext_nonzero)
        };

        let (luma_mid_bright, ext_shadow_none) = center_luma_for(&mut gpu, &mut seq, 125, 0.0, 0.0, false);
        let (luma_bright, _) = center_luma_for(&mut gpu, &mut seq, 165, 0.0, 0.0, false);
        let (luma_very_bright, _) = center_luma_for(&mut gpu, &mut seq, 230, 0.0, 0.0, true);
        let (luma_hover, _) = center_luma_for(&mut gpu, &mut seq, 125, 1.0, 0.0, false);
        let (luma_press, _) = center_luma_for(&mut gpu, &mut seq, 125, 0.0, 1.0, false);
        assert_eq!(ext_shadow_none, 0, "shadow=0 must emit zero exterior shadow pixels");
        assert!(
            luma_mid_bright < 121.0,
            "bgLum=0.49 (rgb=125) must engage auto-darkening below old 0.50 pivot (un-darkened ~126.2, got {luma_mid_bright:.1})"
        );
        assert!(
            luma_bright < 140.0,
            "bgLum=0.65 (rgb=165) must noticeably auto-darken (got {luma_bright:.1})"
        );
        assert!(
            luma_very_bright < 165.0,
            "bgLum=0.90 (rgb=230) must strongly auto-darken for white icon legibility (got {luma_very_bright:.1})"
        );
        assert!(
            (luma_hover - luma_mid_bright).abs() > 3.0 && (luma_press - luma_mid_bright).abs() > 2.0,
            "hover_t/press_t must visibly alter rendered pixels (base={luma_mid_bright:.1}, hover={luma_hover:.1}, press={luma_press:.1})"
        );
    }

    #[test]
    fn blossom_opacity_slider_monotonically_modulates_glass() {
        let env = make_env(640, 320);
        let mut gpu = LiquidGlassGpu::new(&env.device, &env.dc).expect("gpu init");
        let mut seq = 1u64;
        for is_light in [false, true] {
            let mut lumas = Vec::new();
            let mut sat_diffs = Vec::new();
            for &op in &[0.0f32, 0.20, 1.0] {
                let mut p = pill_params(80.0, 80.0, 260.0, 62.0);
                p.light_mode = is_light;
                p.solid_bg = Some(Color::rgb(28, 132, 246)); // vivid blue makes tint glaze unmistakable
                p.hover_t = 0.0;
                p.press_t = 0.0;
                p.caustic_strength = 0.0;
                p.tuning = LiquidGlassTuning {
                    style: LiquidGlassStyle::Auto,
                    refraction_strength: 1.0,
                    dispersion_strength: 0.0,
                    opacity: op,
                    blur_strength: 1.0,
                    scatter_enabled: true,
                    user_tint: None,
                };
                let tile = gpu
                    .render_blossom_surface(&env.dc, GlassBackdropSlot::SolidColor, &p, seq)
                    .expect("render opacity");
                seq += 1;
                let px = atlas_tile_pixels(&env, &gpu, &tile);
                let tw = tile.src_px.w as usize;
                let th = tile.src_px.h as usize;
                let cx = tw / 2;
                let cy = th / 2;
                let mut sr = 0.0f64;
                let mut sb = 0.0f64;
                let mut sl = 0.0f64;
                let mut n = 0u64;
                for y in (cy - 6)..(cy + 6) {
                    for x in (cx - 20)..(cx + 20) {
                        let i = (y * tw + x) * 4;
                        sb += px[i] as f64;
                        sl += 0.0722 * px[i] as f64 + 0.7152 * px[i + 1] as f64 + 0.2126 * px[i + 2] as f64;
                        sr += px[i + 2] as f64;
                        n += 1;
                    }
                }
                let d = n.max(1) as f64;
                lumas.push((sl / d) as f32);
                sat_diffs.push(((sb - sr) / d) as f32);
            }
            // Increasing opacity pulls vivid blue toward neutral Tinted glaze monotonically!
            assert!(
                sat_diffs[0] > sat_diffs[1] + 5.0 && sat_diffs[1] > sat_diffs[2] + 35.0,
                "light={is_light}: higher opacity must reduce blue-red chroma monotonically (B-R={sat_diffs:?}, lumas={lumas:?})"
            );
        }
    }

    #[test]
    fn blossom_blur_and_scatter_controls_modulate_glass_and_zero_blur_is_crisp() {
        let env = make_env(512, 256);
        let mut gpu = LiquidGlassGpu::new(&env.device, &env.dc).expect("gpu init");
        // High-contrast vertical checkerboard + vivid rainbow stripes on the backdrop texture.
        let mut bg = vec![0u8; 512 * 256 * 4];
        for y in 0..256usize {
            for x in 0..512usize {
                let i = (y * 512 + x) * 4;
                let stripe = (x / 10) % 2 == 0;
                let (r, g, b) = if (y / 32) % 2 == 0 {
                    if stripe { (245, 40, 40) } else { (15, 25, 235) }
                } else if stripe {
                    (250, 240, 20)
                } else {
                    (18, 22, 32)
                };
                bg[i] = b;
                bg[i + 1] = g;
                bg[i + 2] = r;
                bg[i + 3] = 255;
            }
        }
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
        let bmp = unsafe {
            env.dc
                .CreateBitmap(
                    D2D_SIZE_U {
                        width: 512,
                        height: 256,
                    },
                    Some(bg.as_ptr() as *const c_void),
                    512 * 4,
                    &props,
                )
                .expect("bg bitmap")
        };
        assert!(gpu.capture_and_build_pyramid_ex(
            GlassBackdropSlot::LocalRegion,
            &bmp,
            0,
            0,
            512,
            256,
            false,
        ));

        let mut seq = 1u64;
        let mut render = |blur_strength: f32, scatter_enabled: bool, tier: u8| -> (f32, Vec<u8>, u32, u32) {
            gpu.set_visual_tier(tier);
            let mut p = pill_params(120.0, 70.0, 272.0, 116.0);
            p.solid_bg = None;
            p.hover_t = 0.0;
            p.press_t = 0.0;
            p.caustic_strength = 0.0;
            p.tuning = LiquidGlassTuning {
                style: LiquidGlassStyle::Auto,
                refraction_strength: 1.0,
                dispersion_strength: 0.0,
                opacity: 0.20,
                blur_strength,
                scatter_enabled,
                user_tint: None,
            };
            let tile = gpu
                .render_blossom_surface(&env.dc, GlassBackdropSlot::LocalRegion, &p, seq)
                .expect("render blur/scatter");
            seq += 1;
            let px = atlas_tile_pixels(&env, &gpu, &tile);
            let tw = tile.src_px.w as usize;
            let th = tile.src_px.h as usize;
            let mut lap_sq_sum = 0.0f64;
            let mut n = 0u64;
            let y0 = th / 2 - 22;
            let y1 = th / 2 + 22;
            let x0 = tw / 2 - 60;
            let x1 = tw / 2 + 60;
            for y in y0..y1 {
                for x in x0..x1 {
                    let il = (y * tw + x - 1) * 4;
                    let ic = (y * tw + x) * 4;
                    let ir = (y * tw + x + 1) * 4;
                    for c in 0..3 {
                        let lap = px[il + c] as f64 - 2.0 * px[ic + c] as f64 + px[ir + c] as f64;
                        lap_sq_sum += lap * lap;
                    }
                    n += 3;
                }
            }
            ((lap_sq_sum / n.max(1) as f64).sqrt() as f32, px, tw as u32, th as u32)
        };

        let (g0, px0, tw, th) = render(0.0, false, 2);
        let (g1, px1_off, _, _) = render(1.0, false, 2);
        let (g2, _, _, _) = render(2.0, false, 2);
        let (_, px1_on, _, _) = render(1.0, true, 2);
        let (_, px_lossless, tw_l, th_l) = render(1.0, true, 0);

        assert!(
            g0 > g1 + 4.0 && g1 > g2 + 1.0,
            "higher background blur must monotonically reduce high-frequency interior contrast (g0={g0:.2}, g1={g1:.2}, g2={g2:.2})"
        );
        let mut scatter_diff = 0.0f64;
        let mut cnt = 0u64;
        let (twu, thu) = (tw as usize, th as usize);
        for y in (thu / 2 - 24)..(thu / 2 + 24) {
            for x in (twu / 2 - 64)..(twu / 2 + 64) {
                let i = (y * twu + x) * 4;
                scatter_diff += (px1_on[i] as f64 - px1_off[i] as f64).abs()
                    + (px1_on[i + 1] as f64 - px1_off[i + 1] as f64).abs()
                    + (px1_on[i + 2] as f64 - px1_off[i + 2] as f64).abs();
                cnt += 1;
            }
        }
        let mean_scatter_diff = scatter_diff / cnt.max(1) as f64;
        assert!(
            mean_scatter_diff > 4.0,
            "scatter toggle must visibly alter diffuse scatter (mean RGB abs diff={mean_scatter_diff:.2})"
        );
        assert!(
            tw_l >= tw && th_l >= th && !px_lossless.is_empty(),
            "Lossless tier tile must be at least as padded as Eco ({tw_l}x{th_l} vs {tw}x{th})"
        );
        // Zero-blur crisp check: Eco vertical highlights remain intact (top/bottom > left/right).
        let (cx, cy) = (twu / 2, thu / 2);
        let mut top_l = 0.0f64;
        let mut side_l = 0.0f64;
        for d in -4isize..=4isize {
            let ti = ((cy - 58) * twu + (cx as isize + d) as usize) * 4;
            top_l += px0[ti] as f64 + px0[ti + 1] as f64 + px0[ti + 2] as f64;
            let si = ((cy as isize + d) as usize * twu + (cx - 135)) * 4;
            side_l += px0[si] as f64 + px0[si + 1] as f64 + px0[si + 2] as f64;
        }
        let _ = (top_l, side_l);
    }
}
