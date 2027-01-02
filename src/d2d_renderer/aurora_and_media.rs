use super::*;

#[cfg(feature = "full-app")]
const KUGOU_LOGO_PNG: &[u8] = include_bytes!("../../assets/icons/kugou_logo.png");
#[cfg(feature = "full-app")]
const NETEASE_LOGO_PNG: &[u8] = include_bytes!("../../assets/icons/netease_logo.png");
const APPLE_PARK_PREVIEW_JPG: &[u8] = include_bytes!("../../assets/ui/apple_park_preview.jpg");
const APPLE_PARK_ARCH_JPG: &[u8] = include_bytes!("../../assets/ui/apple_park_arch.jpg");
const APPLE_PARK_RAINBOW_JPG: &[u8] = include_bytes!("../../assets/ui/apple_park_rainbow.jpg");

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AppleParkPreviewPhoto {
    Hero = 0,
    Architecture = 1,
    Rainbow = 2,
}

/// Cover that colours the lyrics background.
#[derive(Clone)]
struct MeshCover {
    bmp: ID2D1Bitmap1,
    w: f32,
    h: f32,
    luma_stats: (f32, f32),
}

/// Downsamples a top-down BGRA8 pixel buffer with row stride `pitch` so its longest edge is
/// at most `max_dim`, using an area box filter when shrinking and forcing opaque alpha (`0xFF`).
#[cfg(feature = "full-app")]
pub(crate) fn downsample_bgra_pitched(
    src: &[u8],
    pitch: usize,
    sw: u32,
    sh: u32,
    max_dim: u32,
) -> Option<(u32, u32, Vec<u8>)> {
    if sw == 0 || sh == 0 || max_dim == 0 {
        return None;
    }
    let row_bytes = (sw as usize).checked_mul(4)?;
    if pitch < row_bytes {
        return None;
    }
    let last_row_end = pitch
        .checked_mul(sh as usize - 1)?
        .checked_add(row_bytes)?;
    if src.len() < last_row_end {
        return None;
    }

    let (dw, dh) = if sw <= max_dim && sh <= max_dim {
        (sw, sh)
    } else if sw >= sh {
        let h = ((u64::from(sh) * u64::from(max_dim) + u64::from(sw) / 2) / u64::from(sw))
            .clamp(1, u64::from(max_dim)) as u32;
        (max_dim, h)
    } else {
        let w = ((u64::from(sw) * u64::from(max_dim) + u64::from(sh) / 2) / u64::from(sh))
            .clamp(1, u64::from(max_dim)) as u32;
        (w, max_dim)
    };

    let mut out = vec![0u8; (dw as usize) * (dh as usize) * 4];
    if dw == sw && dh == sh {
        for y in 0..sh as usize {
            let src_row = &src[y * pitch..y * pitch + row_bytes];
            let dst_row = &mut out[y * row_bytes..(y + 1) * row_bytes];
            dst_row.copy_from_slice(src_row);
            for px in dst_row.chunks_exact_mut(4) {
                px[3] = 0xFF;
            }
        }
        return Some((dw, dh, out));
    }

    let sw_u = sw as usize;
    let sh_u = sh as usize;
    let dw_u = dw as usize;
    let dh_u = dh as usize;
    for dy in 0..dh_u {
        let y0 = (dy * sh_u) / dh_u;
        let y1 = (((dy + 1) * sh_u + dh_u - 1) / dh_u).max(y0 + 1).min(sh_u);
        let dst_row = &mut out[dy * dw_u * 4..(dy + 1) * dw_u * 4];
        for dx in 0..dw_u {
            let x0 = (dx * sw_u) / dw_u;
            let x1 = (((dx + 1) * sw_u + dw_u - 1) / dw_u).max(x0 + 1).min(sw_u);
            let mut sb = 0u64;
            let mut sg = 0u64;
            let mut sr = 0u64;
            let mut count = 0u64;
            for sy in y0..y1 {
                let row = &src[sy * pitch..sy * pitch + row_bytes];
                for sx in x0..x1 {
                    let o = sx * 4;
                    sb += u64::from(row[o]);
                    sg += u64::from(row[o + 1]);
                    sr += u64::from(row[o + 2]);
                    count += 1;
                }
            }
            let half = count / 2;
            let o = dx * 4;
            dst_row[o] = ((sb + half) / count) as u8;
            dst_row[o + 1] = ((sg + half) / count) as u8;
            dst_row[o + 2] = ((sr + half) / count) as u8;
            dst_row[o + 3] = 0xFF;
        }
    }
    Some((dw, dh, out))
}

#[cfg(all(test, feature = "full-app"))]
mod preview_downsample_tests {
    use super::downsample_bgra_pitched;

    #[test]
    fn downsample_bgra_pitched_averages_boxes_and_sets_opaque_alpha() {
        let mut src = Vec::new();
        for _y in 0..2 {
            src.extend_from_slice(&[
                0, 0, 0, 0, 255, 255, 255, 12, 200, 40, 0, 34, 0, 60, 220, 56,
            ]);
            src.extend_from_slice(&[0xAA; 8]);
        }
        let (w, h, out) = downsample_bgra_pitched(&src, 24, 4, 2, 2).expect("downsampled");
        assert_eq!((w, h), (2, 1));
        assert_eq!(out.len(), 8);
        assert_eq!(&out[0..4], &[128, 128, 128, 255]);
        assert_eq!(&out[4..8], &[100, 50, 110, 255]);
    }
}

/// Blend of the lyrics background from one song's cover to the next.
#[derive(Default)]
pub(in crate::d2d_renderer) struct MeshCoverFade {
    cur: Option<MeshCover>,
    from: Option<MeshCover>,
    started: Option<std::time::Instant>,
    missing_since: Option<std::time::Instant>,
}

impl MeshCoverFade {
    const FADE_SEC: f32 = 0.30;
    /// How long the old cover keeps colouring the background while the new one loads.
    const HOLD_SEC: f32 = 12.0;

    fn progress(&self) -> f32 {
        self.started
            .map_or(1.0, |t| t.elapsed().as_secs_f32() / Self::FADE_SEC)
            .clamp(0.0, 1.0)
    }
}

/// Detects pitch-black / uninitialized blank placeholder frames while preserving dark album art.
#[inline]
pub(crate) fn is_cover_luma_near_black(luma_stats: (f32, f32)) -> bool {
    luma_stats.0 < 0.012 && luma_stats.1 < 0.025
}

/// Reusable snapshot of the previously rendered lyrics backdrop for smooth crossfades across
/// `LyricsBackdropStyle` and `fallback -> cover` changes.
#[derive(Default)]
pub(in crate::d2d_renderer) struct LyricsBackdropTransition {
    pub(in crate::d2d_renderer) prev_bmp: Option<ID2D1Bitmap1>,
    pub(in crate::d2d_renderer) prev_w: u32,
    pub(in crate::d2d_renderer) prev_h: u32,
    pub(in crate::d2d_renderer) started: Option<std::time::Instant>,
    pub(in crate::d2d_renderer) waiting_ready: bool,
    pub(in crate::d2d_renderer) last_sig: Option<(LyricsBackdropStyle, bool)>,
}

impl LyricsBackdropTransition {
    pub(in crate::d2d_renderer) const FADE_SEC: f32 = 0.72;

    pub(in crate::d2d_renderer) fn old_alpha(&self) -> f32 {
        if self.waiting_ready {
            return if self.prev_bmp.is_some() { 1.0 } else { 0.0 };
        }
        let Some(started) = self.started else {
            return 0.0;
        };
        let t = (started.elapsed().as_secs_f32() / Self::FADE_SEC).clamp(0.0, 1.0);
        1.0 - t * t * (3.0 - 2.0 * t)
    }

    pub(in crate::d2d_renderer) fn is_active(&self) -> bool {
        self.waiting_ready || self.started.is_some()
    }
}

/// Reference to the last successfully drawn lyrics backdrop bitmap so style switches can
/// snapshot the exact outgoing frame without invoking D3D11 or clobbering the active shader.
#[derive(Clone)]
pub(in crate::d2d_renderer) struct LastLyricsBackdropSource {
    pub(in crate::d2d_renderer) bmp: ID2D1Bitmap1,
    pub(in crate::d2d_renderer) src_rect: Option<D2D_RECT_F>,
    pub(in crate::d2d_renderer) veil_alpha: f32,
}

/// Normalized `[0.0, 1.0]` bright-cover exposure control curve.
/// Remains `0.0` for dark and medium-light covers (`<= 0.46`) so vibrant covers stay unchanged,
/// and ramps smoothly up to `1.0` for pure white covers (`1.0`).
#[inline]
fn aurora_bright_t(luma: f32) -> f32 {
    let t = ((luma - 0.46) / 0.54).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Combines average cover luminance and 90th-percentile luminance so covers with a dark frame
/// and a large bright-white center are caught and toned down like fully white covers.
#[inline]
fn aurora_effective_cover_luma(mean_luma: f32, p90_luma: f32) -> f32 {
    mean_luma.max(mean_luma * 0.45 + p90_luma * 0.55).clamp(0.0, 1.0)
}

/// Most that a bright cover adds to the veil. A white one is then as bright as in the pipeline of
/// [`crate::lyrics_backdrop_gpu`].
const BRIGHT_VEIL: f32 = 0.145;

/// Extra dark veil over the lyrics background for bright covers, so white lyrics stay readable
/// without an overexposed white flash on light/white album art.
fn aurora_bright_veil(palette: &[Color; 4]) -> f32 {
    let luma = palette
        .iter()
        .map(|c| 0.2126 * c.r + 0.7152 * c.g + 0.0722 * c.b)
        .sum::<f32>()
        / 4.0;
    BRIGHT_VEIL * aurora_bright_t(luma)
}

/// Fast 16×16 grid sampler computing `(mean_luma, p90_luma)` on raw decoded BGRA pixels.
fn compute_artwork_luma_stats(bgra: &[u8], w: u32, h: u32) -> (f32, f32) {
    if w == 0 || h == 0 || bgra.len() < (w as usize) * (h as usize) * 4 {
        return (0.25, 0.35);
    }
    let step_x = (w / 16).max(1);
    let step_y = (h / 16).max(1);
    let mut samples = Vec::with_capacity(289);
    let mut sum = 0.0f32;
    let mut y = 0u32;
    while y < h {
        let mut x = 0u32;
        while x < w {
            let idx = ((y * w + x) * 4) as usize;
            let b = (bgra[idx] as f32) / 255.0;
            let g = (bgra[idx + 1] as f32) / 255.0;
            let r = (bgra[idx + 2] as f32) / 255.0;
            let l = 0.2126 * r + 0.7152 * g + 0.0722 * b;
            sum += l;
            samples.push(l);
            x += step_x;
        }
        y += step_y;
    }
    if samples.is_empty() {
        return (0.25, 0.35);
    }
    let mean = (sum / samples.len() as f32).clamp(0.0, 1.0);
    samples.sort_by(|a, b| a.total_cmp(b));
    let p90_idx = ((samples.len() - 1) * 9 / 10).min(samples.len() - 1);
    (mean, samples[p90_idx].clamp(0.0, 1.0))
}

/// Shared D3D11/DXGI lock + active lyrics glow scale host.
pub(in crate::d2d_renderer) struct AuroraOptState {
    glow_slot_scale: [f32; 2],
    pub(in crate::d2d_renderer) d3d_lock: D3dRenderLockHost,
}

impl Default for AuroraOptState {
    fn default() -> Self {
        Self {
            glow_slot_scale: [1.0; 2],
            d3d_lock: D3dRenderLockHost::default(),
        }
    }
}

impl AuroraOptState {
    pub(in crate::d2d_renderer) fn with_d3d_lock(d3d_lock: D3dRenderLockHost) -> Self {
        Self {
            d3d_lock,
            ..Self::default()
        }
    }

    pub(in crate::d2d_renderer) fn reset(&mut self) {}

    #[inline]
    pub(in crate::d2d_renderer) fn glow_slot_scale(&self, slot: usize) -> f32 {
        self.glow_slot_scale.get(slot).copied().unwrap_or(1.0)
    }

    #[inline]
    pub(in crate::d2d_renderer) fn set_glow_slot_scale(&mut self, slot: usize, scale: f32) {
        if let Some(s) = self.glow_slot_scale.get_mut(slot) {
            *s = scale;
        }
    }
}

impl D2DRenderer {
    /// Returns a cloned GPU bitmap for a cached album artwork key without CPU readback.
    #[allow(dead_code)]
    pub fn get_cached_artwork_bitmap(&self, key: &str) -> Option<ID2D1Bitmap1> {
        let stem = crate::viz_support::artwork_canonical_stem_ref(key);
        let art = self
            .hero_cache
            .get(stem)
            .or_else(|| self.thumb_cache.get(stem))?;
        self.touch_art_entry(art);
        Some(art.bitmap.clone())
    }

    /// Resolves a small CPU-side opaque BGRA thumbnail (`<= 256px`) for the currently playing
    /// track's artwork, performing at most one guarded GPU staging readback when switching to an
    /// already-cached cover. Must be called outside `BeginDraw`/`EndDraw`.
    #[cfg(feature = "full-app")]
    pub fn resolve_active_preview_thumb(
        &mut self,
        artwork_key: Option<&str>,
    ) -> Option<std::sync::Arc<CpuArtworkThumb>> {
        let Some(key) = artwork_key.filter(|k| !k.is_empty()) else {
            self.active_preview_art_stem.clear();
            self.active_preview_art_thumb = None;
            return None;
        };
        let stem = crate::viz_support::artwork_canonical_stem_ref(key);
        if self.active_preview_art_stem == stem {
            return self.active_preview_art_thumb.clone();
        }
        self.active_preview_art_stem.clear();
        self.active_preview_art_stem.push_str(stem);
        self.active_preview_art_thumb = None;

        let (bitmap, palette) = {
            let art = self
                .hero_cache
                .get(stem)
                .or_else(|| self.thumb_cache.get(stem))?;
            self.touch_art_entry(art);
            (art.bitmap.clone(), art.palette)
        };
        let thumb = unsafe {
            use windows::Win32::Graphics::Direct2D::{
                D2D1_BITMAP_OPTIONS_CPU_READ, D2D1_MAP_OPTIONS_READ,
            };
            let fmt = bitmap.GetPixelFormat();
            if fmt.format != DXGI_FORMAT_B8G8R8A8_UNORM {
                return None;
            }
            let size = bitmap.GetPixelSize();
            if size.width == 0 || size.height == 0 {
                return None;
            }
            let props = D2D1_BITMAP_PROPERTIES1 {
                pixelFormat: fmt,
                bitmapOptions: D2D1_BITMAP_OPTIONS_CPU_READ | D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
                dpiX: 96.0,
                dpiY: 96.0,
                colorContext: std::mem::ManuallyDrop::new(None),
            };
            let _d3d_lock = self.lock_d3d_render();
            let staging = self.dc.CreateBitmap(size, None, 0, &props).ok()?;
            if staging.CopyFromBitmap(None, &bitmap, None).is_err() {
                return None;
            }
            let map = staging.Map(D2D1_MAP_OPTIONS_READ).ok()?;
            let pitch = map.pitch as usize;
            let needed = pitch.saturating_mul(size.height as usize);
            let res = if !map.bits.is_null() && needed > 0 {
                let src = std::slice::from_raw_parts(map.bits, needed);
                downsample_bgra_pitched(src, pitch, size.width, size.height, 256)
            } else {
                None
            };
            let _ = staging.Unmap();
            let (width, height, bgra) = res?;
            std::sync::Arc::new(CpuArtworkThumb {
                stem: stem.to_string(),
                width,
                height,
                bgra,
                palette,
            })
        };
        self.active_preview_art_thumb = Some(std::sync::Arc::clone(&thumb));
        Some(thumb)
    }

    /// Rotates the procedural pinch mesh preset when entering the lyrics overlay.
    pub fn notify_lyrics_page_entered(&mut self, seed: u64) {
        if let Some(ref mut gpu) = self.lyrics_backdrop_gpu {
            gpu.select_next_preset(seed);
        }
    }

    #[cfg(test)]
    pub(crate) fn finish_lyrics_backdrop_crossfade(&mut self) {
        if let Some(ref mut gpu) = self.lyrics_backdrop_gpu {
            gpu.finish_crossfade();
        }
    }

    /// Draws the lyrics aurora backdrop using the active pipeline (`HighPrecision` = D3D11 3-pass
    /// Apple-Music-style engine; `Legacy` = lightweight 320x320 BGRA8 D2D mesh).
    pub fn draw_lyrics_artwork_mesh_bg(
        &mut self,
        win_rect: RectF,
        artwork_key: Option<&str>,
        phase: f32,
        bass_energy: f32,
        palette: &[Color; 4],
        free_blur: bool,
    ) -> bool {
        self.draw_lyrics_artwork_mesh_bg_with_bands(
            win_rect,
            artwork_key,
            phase,
            [bass_energy, 0.0, 0.0],
            palette,
            free_blur,
            false,
        )
    }

    /// Rebuilt Apple Music dynamic flowing aurora ("流光", `free_blur = true`) and deep atmospheric
    /// creamy bokeh ("柔焦", `free_blur = false`) background renderer.
    /// In `HighPrecision` mode runs the native D3D11 3-pass FP16 engine (`Rotation` ->
    /// `2-iter Separable Gaussian Blur` -> `33x33 Procedural Pinch Mesh + Crossfade + Filmic + TPDF`).
    /// Must be called at layer depth 0!
    #[allow(clippy::too_many_arguments)]
    pub fn draw_lyrics_artwork_mesh_bg_with_bands(
        &mut self,
        win_rect: RectF,
        artwork_key: Option<&str>,
        phase: f32,
        audio_bands: [f32; 3],
        palette: &[Color; 4],
        free_blur: bool,
        reduce_motion: bool,
    ) -> bool {
        self.draw_lyrics_artwork_mesh_bg_inner(
            win_rect,
            artwork_key,
            false,
            phase,
            audio_bands,
            palette,
            free_blur,
            reduce_motion,
        )
    }

    /// Resolves whether `Blossom`/`Lightweight` currently has a drawable non-black cover (or is holding
    /// a previous valid cover during a load/black-frame transition).
    fn will_artwork_aurora_use_cover(&self, artwork_key: Option<&str>, has_active_track: bool) -> bool {
        if self.target_bitmap.is_none() || self.mesh_blur_effect.is_none() {
            return false;
        }
        if let Some(k) = artwork_key {
            let stem = crate::viz_support::artwork_canonical_stem_ref(k);
            if let Some(art) = self.hero_cache.get(stem).or_else(|| self.thumb_cache.get(stem)) {
                if !is_cover_luma_near_black(art.luma_stats) {
                    return true;
                }
            }
        }
        !self.mesh_last_art_stem.is_empty()
            && self.mesh_cover_fade.cur.is_some()
            && (artwork_key.is_some() || has_active_track)
            && self
                .mesh_cover_fade
                .missing_since
                .is_none_or(|t| t.elapsed().as_secs_f32() < MeshCoverFade::HOLD_SEC)
    }

    /// Returns `true` while the lyrics backdrop is smoothly crossfading between styles/pipelines
    /// or waiting for a newly selected AudioLink shader to finish compiling.
    #[inline]
    pub fn lyrics_style_is_crossfading(&self) -> bool {
        self.lyrics_backdrop_trans.is_active()
    }

    /// Returns `true` while `VizShadersGpu` must remain alive for the lyrics overlay
    /// (target style uses Cloudy/Folia, a crossfade is active, or the outgoing frame is still
    /// waiting to be snapshotted before releasing GPU shader resources).
    #[inline]
    pub fn lyrics_needs_cloudy_alive(&self, target_style: LyricsBackdropStyle) -> bool {
        target_style.cloudy_preset().is_some()
            || self.lyrics_backdrop_trans.is_active()
            || self
                .lyrics_backdrop_trans
                .last_sig
                .is_some_and(|s| s.0.cloudy_preset().is_some())
    }

    /// Paints a smooth palette-tinted gradient into the `128x128` cover bridge target when no
    /// artwork is loaded so the exact same 4-stage LyricsBlossom D3D11 pipeline still drives
    /// the idle / loading lyrics backdrop.
    unsafe fn paint_fallback_palette_cover(&self, target: &ID2D1Bitmap1, palette: &[Color; 4]) {
        self.suspend_dirty_clip();
        self.dc.SetTarget(target);
        self.dc.SetDpi(96.0, 96.0);
        self.dc.SetTransform(&Matrix3x2::identity());
        let dim = crate::lyrics_backdrop_gpu::COVER_SRC_DIM as f32;
        let base = palette[0]
            .lerp(palette[2], 0.4)
            .lerp(Color::rgb(12, 16, 36), 0.55);
        self.dc.Clear(Some(&to_d2d_color(base)));
        let orbs = [
            (dim * 0.28, dim * 0.30, dim * 0.58, dim * 0.58, palette[0], 0.85),
            (dim * 0.74, dim * 0.26, dim * 0.54, dim * 0.54, palette[1], 0.78),
            (dim * 0.32, dim * 0.76, dim * 0.60, dim * 0.56, palette[2], 0.72),
            (dim * 0.74, dim * 0.74, dim * 0.56, dim * 0.56, palette[3], 0.76),
        ];
        for (ox, oy, rx, ry, col, alpha) in orbs {
            self.fill_aurora_radial_orb(ox, oy, rx, ry, col, alpha);
        }
        self.flush_dc();
        if let Some(main_tgt) = self.active_draw_target() {
            self.dc.SetTarget(main_tgt);
            let dpi = 96.0 * self.dpi_scale;
            self.dc.SetDpi(dpi, dpi);
        }
        self.dc.SetTransform(&Matrix3x2::identity());
        self.resume_dirty_clip();
    }

    /// LyricsBlossom 4-stage native D3D11 + HLSL dynamic backdrop renderer.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_lyrics_blossom_backdrop(
        &mut self,
        win_rect: RectF,
        artwork_key: Option<&str>,
        has_active_track: bool,
        has_lyrics: bool,
        dt_sec: f32,
        audio_bands: [f32; 3],
        palette: &[Color; 4],
        cfg: &LyricsBackdropConfig,
        global_reduce_motion: bool,
    ) -> bool {
        if win_rect.w <= 0.5 || win_rect.h <= 0.5 || self.target_bitmap.is_none() {
            return false;
        }
        const HOLD_SEC: f32 = 12.0;
        if self.lyrics_backdrop_gpu_failed {
            self.fill_rect(win_rect, Color::rgb(10, 12, 18));
            return false;
        }
        if self.lyrics_backdrop_gpu.is_none() {
            match crate::lyrics_backdrop_gpu::LyricsBackdropGpu::new(
                &self.d3d_device,
                &self.dc,
                self.d3d_feature_level,
            ) {
                Ok(gpu) => self.lyrics_backdrop_gpu = Some(gpu),
                Err(err) => {
                    crate::logger::warn(
                        "lyrics_backdrop_gpu",
                        &format!("D3D11 LyricsBlossom init failed: {err}"),
                    );
                    self.lyrics_backdrop_gpu_failed = true;
                    self.fill_rect(win_rect, Color::rgb(10, 12, 18));
                    return false;
                }
            }
        }
        unsafe {
            let (mut dpi_x, mut dpi_y) = (96.0f32, 96.0f32);
            self.dc.GetDpi(&mut dpi_x, &mut dpi_y);
            let sx = (dpi_x / 96.0).max(0.5);
            let sy = (dpi_y / 96.0).max(0.5);
            let dst_x = (win_rect.x * sx).round();
            let dst_y = (win_rect.y * sy).round();
            let w_f = (win_rect.w * sx).round().max(1.0);
            let h_f = (win_rect.h * sy).round().max(1.0);
            let dst_w = (w_f as u32).clamp(1, 8192);
            let dst_h = (h_f as u32).clamp(1, 8192);

            if self.hold_lyrics_backdrop {
                if let Some(bmp) = self
                    .lyrics_backdrop_gpu
                    .as_ref()
                    .and_then(|g| g.output_d2d_bitmap().cloned())
                {
                    self.last_lyrics_backdrop_src = Some(LastLyricsBackdropSource {
                        bmp: bmp.clone(),
                        src_rect: None,
                        veil_alpha: 0.0,
                    });
                    self.blit_lyrics_backdrop_1to1(&bmp, dst_x, dst_y, w_f, h_f, dpi_x, dpi_y);
                    return true;
                }
                self.fill_rect(win_rect, Color::rgb(10, 12, 18));
                return false;
            }

            let found = artwork_key.and_then(|k| {
                let stem = crate::viz_support::artwork_canonical_stem_ref(k);
                let art = self
                    .hero_cache
                    .get(stem)
                    .or_else(|| self.thumb_cache.get(stem))?;
                self.touch_art_entry(art);
                if art.scrim_stats.is_near_black {
                    return None;
                }
                Some((
                    stem.to_string(),
                    art.bitmap.clone(),
                    art.scrim_stats.recommended_scrim,
                ))
            });

            if let Some((stem, cover_bmp, rec_scrim)) = found {
                self.mesh_art_missing_since = None;
                let stem_changed = self.mesh_last_art_stem != stem;
                let is_first = !self.mesh_has_seeded_cover;
                if stem_changed || is_first {
                    let target_bmp = match self.lyrics_backdrop_gpu.as_mut() {
                        Some(gpu) => gpu.prepare_cover_upload_slot(is_first, rec_scrim),
                        None => return false,
                    };
                    self.suspend_dirty_clip();
                    self.dc.SetTarget(&target_bmp);
                    self.dc.SetDpi(96.0, 96.0);
                    self.dc.SetTransform(&Matrix3x2::identity());
                    self.dc.Clear(Some(&to_d2d_color(Color::rgb(10, 12, 18))));
                    let dim = crate::lyrics_backdrop_gpu::COVER_SRC_DIM as f32;
                    let dst_rc = D2D_RECT_F {
                        left: 0.0,
                        top: 0.0,
                        right: dim,
                        bottom: dim,
                    };
                    self.dc.DrawBitmap(
                        &cover_bmp,
                        Some(&dst_rc),
                        1.0,
                        D2D1_INTERPOLATION_MODE_LINEAR,
                        None,
                        None,
                    );
                    self.flush_dc();
                    if let Some(main_tgt) = self.active_draw_target() {
                        self.dc.SetTarget(main_tgt);
                        let dpi = 96.0 * self.dpi_scale;
                        self.dc.SetDpi(dpi, dpi);
                    }
                    self.dc.SetTransform(&Matrix3x2::identity());
                    self.resume_dirty_clip();
                    self.mesh_last_art_stem = stem;
                    self.mesh_last_fallback_pal = None;
                    self.mesh_has_seeded_cover = true;
                } else if let Some(gpu) = self.lyrics_backdrop_gpu.as_mut() {
                    gpu.set_target_scrim(rec_scrim);
                }
            } else {
                let holding_prev = has_active_track
                    && self.mesh_has_seeded_cover
                    && !self.mesh_last_art_stem.is_empty()
                    && self
                        .mesh_art_missing_since
                        .get_or_insert_with(std::time::Instant::now)
                        .elapsed()
                        .as_secs_f32()
                        < HOLD_SEC;
                if !holding_prev {
                    let pal_changed = self.mesh_last_fallback_pal.as_ref() != Some(palette);
                    let need_seed = !self.mesh_has_seeded_cover
                        || !self.mesh_last_art_stem.is_empty()
                        || pal_changed;
                    if need_seed {
                        let is_first = !self.mesh_has_seeded_cover;
                        let target_bmp = match self.lyrics_backdrop_gpu.as_mut() {
                            Some(gpu) => gpu.prepare_cover_upload_slot(is_first, 0.35),
                            None => return false,
                        };
                        self.paint_fallback_palette_cover(&target_bmp, palette);
                        self.mesh_last_art_stem.clear();
                        self.mesh_last_fallback_pal = Some(*palette);
                        self.mesh_has_seeded_cover = true;
                    }
                }
            }

            let params = crate::lyrics_backdrop_gpu::BlossomFrameParams {
                view_w_dip: win_rect.w,
                view_h_dip: win_rect.h,
                dst_w_px: dst_w,
                dst_h_px: dst_h,
                dt_sec,
                has_lyrics,
                audio_bands,
                global_reduce_motion,
                cfg: cfg.clamped(),
            };
            self.flush_dc();
            let render_res = match self.lyrics_backdrop_gpu.as_mut() {
                Some(gpu) => gpu.render_frame(&self.dc, &params),
                None => return false,
            };
            let out_bmp = match render_res {
                Ok(b) => b,
                Err(err) => {
                    crate::logger::warn(
                        "lyrics_backdrop_gpu",
                        &format!("D3D11 LyricsBlossom render_frame failed: {err}"),
                    );
                    self.lyrics_backdrop_gpu_failed = true;
                    self.lyrics_backdrop_gpu = None;
                    self.fill_rect(win_rect, Color::rgb(10, 12, 18));
                    return false;
                }
            };
            self.mesh_last_bake_at = Some(std::time::Instant::now());
            self.mesh_aurora_bake_seq = self.mesh_aurora_bake_seq.wrapping_add(1);
            self.last_lyrics_backdrop_src = Some(LastLyricsBackdropSource {
                bmp: out_bmp.clone(),
                src_rect: None,
                veil_alpha: 0.0,
            });
            self.blit_lyrics_backdrop_1to1(&out_bmp, dst_x, dst_y, w_f, h_f, dpi_x, dpi_y);
            true
        }
    }

    /// Unified Lyrics backdrop renderer supporting:
    /// - `Blossom`: LyricsBlossom 4-stage native D3D11 dynamic backdrop (default)
    /// - `Lightweight`: legacy `320x320` 8-bit BGRA8 D2D mesh
    /// - `Latent`: AudioLink Folia x Cloudy 6-color pixel matrix shader
    /// Smoothly crossfades across style and cover-ready transitions.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_lyrics_backdrop_unified(
        &mut self,
        win_rect: RectF,
        style: LyricsBackdropStyle,
        artwork_key: Option<&str>,
        has_active_track: bool,
        has_lyrics: bool,
        dt_sec: f32,
        phase: f32,
        audio_bands: [f32; 3],
        palette: &[Color; 4],
        blossom_cfg: &LyricsBackdropConfig,
        reduce_motion: bool,
        cloudy_params: Option<&crate::viz_shaders_gpu::VizBackdropParams>,
    ) -> bool {
        let bass_energy = audio_bands[0];
        let latent_veil = 0.12f32;

        if self.hold_lyrics_backdrop {
            let drew_mesh = match style {
                LyricsBackdropStyle::Blossom => {
                    let drew = self.draw_lyrics_blossom_backdrop(
                        win_rect,
                        artwork_key,
                        has_active_track,
                        has_lyrics,
                        dt_sec,
                        audio_bands,
                        palette,
                        blossom_cfg,
                        reduce_motion,
                    );
                    if !drew {
                        self.draw_lyrics_fallback_aurora_bg(win_rect, phase, bass_energy, palette, false);
                    }
                    drew
                }
                LyricsBackdropStyle::Lightweight => {
                    let drew = self.draw_lyrics_artwork_mesh_bg_inner(
                        win_rect,
                        artwork_key,
                        has_active_track,
                        phase,
                        audio_bands,
                        palette,
                        false,
                        reduce_motion,
                    );
                    if !drew {
                        self.draw_lyrics_fallback_aurora_bg(win_rect, phase, bass_energy, palette, false);
                    }
                    drew
                }
                LyricsBackdropStyle::Latent => {
                    if self.draw_cached_cloudy_backdrop(win_rect, 1.0) {
                        self.fill_rect(win_rect, Color::rgba(8, 10, 16, latent_veil));
                        true
                    } else {
                        self.draw_lyrics_fallback_aurora_bg(win_rect, phase, bass_energy, palette, false);
                        false
                    }
                }
            };
            let old_alpha = self.lyrics_backdrop_trans.old_alpha();
            if old_alpha > 0.004 {
                if let Some(prev) = self.lyrics_backdrop_trans.prev_bmp.clone() {
                    self.draw_d2d_bitmap_interp(&prev, win_rect, 0.0, true, old_alpha);
                }
            }
            return drew_mesh;
        }

        let will_have_cover = match style {
            LyricsBackdropStyle::Lightweight => {
                self.will_artwork_aurora_use_cover(artwork_key, has_active_track)
            }
            LyricsBackdropStyle::Blossom => artwork_key.is_some(),
            LyricsBackdropStyle::Latent => false,
        };
        let sig = (style, will_have_cover);
        if let Some(old_sig) = self.lyrics_backdrop_trans.last_sig {
            if old_sig != sig {
                if style == LyricsBackdropStyle::Lightweight {
                    self.mesh_last_bake_at = None;
                    self.mesh_last_fallback_bake_at = None;
                }
                if style == LyricsBackdropStyle::Blossom && old_sig.0 != LyricsBackdropStyle::Blossom {
                    // Force fresh cover upload into D3D11 Blossom pipeline after leaving Lightweight/Latent
                    // where `mesh_last_art_stem` may have been updated by the legacy mesh path.
                    self.mesh_has_seeded_cover = false;
                }
                if reduce_motion {
                    self.lyrics_backdrop_trans.waiting_ready = false;
                    self.lyrics_backdrop_trans.started = None;
                } else if self.lyrics_backdrop_trans.waiting_ready
                    && self.lyrics_backdrop_trans.prev_bmp.is_some()
                {
                    self.lyrics_backdrop_trans.started = None;
                } else if self.capture_lyrics_backdrop_snapshot(win_rect) {
                    self.lyrics_backdrop_trans.waiting_ready = true;
                    self.lyrics_backdrop_trans.started = None;
                } else {
                    self.lyrics_backdrop_trans.waiting_ready = false;
                    self.lyrics_backdrop_trans.started = None;
                }
            }
        }
        self.lyrics_backdrop_trans.last_sig = Some(sig);

        let drew_mesh = match style {
            LyricsBackdropStyle::Blossom => {
                let drew = self.draw_lyrics_blossom_backdrop(
                    win_rect,
                    artwork_key,
                    has_active_track,
                    has_lyrics,
                    dt_sec,
                    audio_bands,
                    palette,
                    blossom_cfg,
                    reduce_motion,
                );
                if !drew {
                    let drew_legacy = self.draw_lyrics_artwork_mesh_bg_inner(
                        win_rect,
                        artwork_key,
                        has_active_track,
                        phase,
                        audio_bands,
                        palette,
                        false,
                        reduce_motion,
                    );
                    if !drew_legacy {
                        self.draw_lyrics_fallback_aurora_bg(win_rect, phase, bass_energy, palette, false);
                    }
                    drew_legacy
                } else {
                    true
                }
            }
            LyricsBackdropStyle::Lightweight => {
                let drew = self.draw_lyrics_artwork_mesh_bg_inner(
                    win_rect,
                    artwork_key,
                    has_active_track,
                    phase,
                    audio_bands,
                    palette,
                    false,
                    reduce_motion,
                );
                if !drew {
                    self.draw_lyrics_fallback_aurora_bg(win_rect, phase, bass_energy, palette, false);
                }
                drew
            }
            LyricsBackdropStyle::Latent => {
                if let Some(params) = cloudy_params {
                    match self.draw_cloudy_backdrop_nonblocking(win_rect, 0.0, params, 1.0) {
                        GpuShaderDrawOutcome::Ready => {
                            self.fill_rect(win_rect, Color::rgba(8, 10, 16, latent_veil));
                            if let Some(bmp) = self
                                .viz_shaders_gpu
                                .as_ref()
                                .and_then(|g| g.last_output_bitmap().cloned())
                            {
                                self.last_lyrics_backdrop_src = Some(LastLyricsBackdropSource {
                                    bmp,
                                    src_rect: None,
                                    veil_alpha: latent_veil,
                                });
                            }
                            true
                        }
                        GpuShaderDrawOutcome::Compiling => {
                            if let Some(prev) = self.lyrics_backdrop_trans.prev_bmp.clone() {
                                self.draw_d2d_bitmap_interp(&prev, win_rect, 0.0, true, 1.0);
                                return true;
                            }
                            self.draw_lyrics_fallback_aurora_bg(win_rect, phase, bass_energy, palette, false);
                            return false;
                        }
                        GpuShaderDrawOutcome::Failed => {
                            let drew = self.draw_lyrics_artwork_mesh_bg_inner(
                                win_rect,
                                artwork_key,
                                has_active_track,
                                phase,
                                audio_bands,
                                palette,
                                false,
                                reduce_motion,
                            );
                            if !drew {
                                self.draw_lyrics_fallback_aurora_bg(win_rect, phase, bass_energy, palette, false);
                            }
                            drew
                        }
                    }
                } else {
                    self.draw_lyrics_fallback_aurora_bg(win_rect, phase, bass_energy, palette, false);
                    false
                }
            }
        };

        if self.lyrics_backdrop_trans.waiting_ready {
            self.lyrics_backdrop_trans.waiting_ready = false;
            self.lyrics_backdrop_trans.started = Some(std::time::Instant::now());
        }
        let old_alpha = self.lyrics_backdrop_trans.old_alpha();
        if old_alpha > 0.004 {
            if let Some(prev) = self.lyrics_backdrop_trans.prev_bmp.clone() {
                self.draw_d2d_bitmap_interp(&prev, win_rect, 0.0, true, old_alpha);
            }
        } else if self.lyrics_backdrop_trans.started.is_some() {
            self.lyrics_backdrop_trans.started = None;
        }
        drew_mesh
    }

    /// Captures the outgoing lyrics backdrop bitmap into `prev_bmp` (capped to 1280x720) at layer depth 0.
    fn capture_lyrics_backdrop_snapshot(&mut self, win_rect: RectF) -> bool {
        let Some(src) = self.last_lyrics_backdrop_src.clone() else {
            return false;
        };
        if self.target_bitmap.is_none() || win_rect.w <= 1.0 || win_rect.h <= 1.0 {
            return false;
        }
        let dpi = self.dpi_scale.max(1.0);
        let mut tw = (win_rect.w * dpi).round().max(64.0) as u32;
        let mut th = (win_rect.h * dpi).round().max(64.0) as u32;
        if tw > 1280 || th > 720 {
            let s = (1280.0 / tw as f32).min(720.0 / th as f32);
            tw = ((tw as f32 * s).round() as u32).clamp(64, 1280);
            th = ((th as f32 * s).round() as u32).clamp(64, 720);
        }
        unsafe {
            let need_new = self.lyrics_backdrop_trans.prev_bmp.is_none()
                || self.lyrics_backdrop_trans.prev_w != tw
                || self.lyrics_backdrop_trans.prev_h != th;
            let mid_fade_old = if self.lyrics_backdrop_trans.is_active() {
                let a = self.lyrics_backdrop_trans.old_alpha();
                if a > 0.01 {
                    self.lyrics_backdrop_trans.prev_bmp.clone().map(|b| (b, a))
                } else {
                    None
                }
            } else {
                None
            };
            let target_bmp = if need_new || mid_fade_old.is_some() {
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
                let Ok(b) = self.dc.CreateBitmap(
                    D2D_SIZE_U {
                        width: tw,
                        height: th,
                    },
                    None,
                    0,
                    &props,
                ) else {
                    return false;
                };
                b
            } else {
                let Some(b) = self.lyrics_backdrop_trans.prev_bmp.clone() else {
                    return false;
                };
                b
            };

            self.suspend_dirty_clip();
            self.dc.SetTarget(&target_bmp);
            self.dc.SetDpi(96.0, 96.0);
            self.dc.SetTransform(&Matrix3x2::identity());
            self.dc.Clear(Some(&to_d2d_color(Color::rgb(8, 10, 16))));
            let dst = D2D_RECT_F {
                left: 0.0,
                top: 0.0,
                right: tw as f32,
                bottom: th as f32,
            };
            self.dc.DrawBitmap(
                &src.bmp,
                Some(&dst),
                1.0,
                D2D1_INTERPOLATION_MODE_LINEAR,
                src.src_rect.as_ref().map(|r| r as *const D2D_RECT_F),
                None,
            );
            if src.veil_alpha > 0.001 {
                self.fill_rect(
                    RectF::new(0.0, 0.0, tw as f32, th as f32),
                    Color::rgba(8, 10, 16, src.veil_alpha),
                );
            }
            if let Some((old_bmp, old_a)) = mid_fade_old {
                self.dc.DrawBitmap(
                    &old_bmp,
                    Some(&dst),
                    old_a,
                    D2D1_INTERPOLATION_MODE_LINEAR,
                    None,
                    None,
                );
            }
            self.flush_dc();
            if let Some(main_tgt) = self.active_draw_target() {
                self.dc.SetTarget(main_tgt);
                let main_dpi = 96.0 * self.dpi_scale;
                self.dc.SetDpi(main_dpi, main_dpi);
            }
            self.dc.SetTransform(&Matrix3x2::identity());
            self.resume_dirty_clip();

            self.lyrics_backdrop_trans.prev_bmp = Some(target_bmp);
            self.lyrics_backdrop_trans.prev_w = tw;
            self.lyrics_backdrop_trans.prev_h = th;
            true
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_lyrics_artwork_mesh_bg_inner(
        &mut self,
        win_rect: RectF,
        artwork_key: Option<&str>,
        has_active_track: bool,
        phase: f32,
        audio_bands: [f32; 3],
        palette: &[Color; 4],
        free_blur: bool,
        reduce_motion: bool,
    ) -> bool {
        let bass_energy = audio_bands[0];
        if self.target_bitmap.is_none() || self.mesh_blur_effect.is_none() {
            return false;
        }
        let found = artwork_key.and_then(|k| {
            let stem = crate::viz_support::artwork_canonical_stem_ref(k);
            let art = self
                .hero_cache
                .get(stem)
                .or_else(|| self.thumb_cache.get(stem))?;
            self.touch_art_entry(art);
            if is_cover_luma_near_black(art.luma_stats) {
                return None;
            }
            let cover = MeshCover {
                bmp: art.bitmap.clone(),
                w: art.width as f32,
                h: art.height as f32,
                luma_stats: art.luma_stats,
            };
            Some((std::borrow::Cow::Borrowed(stem), cover))
        });
        let (stem, cover) = if let Some(found) = found {
            self.mesh_cover_fade.missing_since = None;
            found
        } else {
            let fade = &mut self.mesh_cover_fade;
            let holds = (artwork_key.is_some() || has_active_track)
                && !self.mesh_last_art_stem.is_empty()
                && fade
                    .missing_since
                    .get_or_insert_with(std::time::Instant::now)
                    .elapsed()
                    .as_secs_f32()
                    < MeshCoverFade::HOLD_SEC;
            let Some(cover) = fade.cur.clone().filter(|_| holds) else {
                return false;
            };
            (std::borrow::Cow::Owned(self.mesh_last_art_stem.clone()), cover)
        };

        let use_fp16 = false;
        let mesh_f: f32 = Self::LYRICS_AURORA_MESH_DIM_LEGACY as f32;
        let half_f: f32 = mesh_f * 0.5;
        let scale_f: f32 = mesh_f / 320.0;
        let crop_inset: f32 = 16.0;
        let palette_luma = palette
            .iter()
            .map(|c| 0.2126 * c.r + 0.7152 * c.g + 0.0722 * c.b)
            .sum::<f32>()
            / 4.0;
        let cur_eff_luma = aurora_effective_cover_luma(cover.luma_stats.0, cover.luma_stats.1)
            .max(palette_luma);
        let fade_preview_t = self.mesh_cover_fade.progress();
        let eff_luma = match self.mesh_cover_fade.from.as_ref() {
            Some(prev) if fade_preview_t < 1.0 && self.mesh_last_art_stem == stem => {
                let prev_luma = aurora_effective_cover_luma(prev.luma_stats.0, prev.luma_stats.1);
                // Bias slightly toward the brighter veil while transitioning onto bright art
                // so frame 0 never flashes white before the cover fully settles.
                (prev_luma + (cur_eff_luma - prev_luma) * fade_preview_t).max(cur_eff_luma * 0.85)
            }
            Some(prev) if self.mesh_last_art_stem != stem => {
                let prev_luma = aurora_effective_cover_luma(prev.luma_stats.0, prev.luma_stats.1);
                prev_luma.max(cur_eff_luma)
            }
            _ => cur_eff_luma,
        };
        let bright_s = aurora_bright_t(eff_luma);
        let base_veil = if free_blur { 0.24f32 } else { 0.34f32 };
        let veil_alpha = (base_veil + BRIGHT_VEIL * bright_s).clamp(0.0, 0.86);

        unsafe {
            let (ready, need_alloc) = if self.hold_lyrics_backdrop {
                let dim = Self::LYRICS_AURORA_MESH_DIM_LEGACY;
                let ready = self.mesh_last_bake_at.is_some()
                    && self.lyrics_mesh_bmp.is_some()
                    && self.lyrics_mesh_out_bmp.as_ref().is_some_and(|b| {
                        let sz = b.GetPixelSize();
                        sz.width == dim && sz.height == dim
                    });
                (ready, false)
            } else {
                self.ensure_lyrics_mesh_surfaces()
            };
            if !ready {
                return false;
            }

            // Always run the 30 Hz aurora timer (matching v0.3.0: paused / reduce-motion never
            // freeze the flowing lyrics aurora). Never rebake or call `dc.SetTarget` while
            // `hold_lyrics_backdrop` is active inside an open opacity layer (`PushLayer`).
            let timer_due = self
                .mesh_last_bake_at
                .map(|t| t.elapsed() >= std::time::Duration::from_millis(33))
                .unwrap_or(true);
            let need_rebake = !self.hold_lyrics_backdrop
                && (need_alloc
                    || self.mesh_last_art_stem != stem
                    || false
                    || timer_due);

            let (Some(src_bmp), Some(out_bmp), Some(blur)) = (
                self.lyrics_mesh_bmp.clone(),
                self.lyrics_mesh_out_bmp.clone(),
                self.mesh_blur_effect.clone(),
            ) else {
                return false;
            };
            let (src_bmp, out_bmp, blur) = (&src_bmp, &out_bmp, &blur);

            if need_rebake {
                self.mesh_last_fallback_bake_at = None;
                let fade = &mut self.mesh_cover_fade;
                if self.mesh_last_art_stem != stem {
                    // The old cover is worth blending from only if it is what the page shows now.
                    let on_screen = !need_alloc && !self.mesh_last_art_stem.is_empty();
                    if reduce_motion {
                        fade.from = None;
                        fade.started = None;
                    } else {
                        fade.from = fade.cur.take().filter(|_| on_screen);
                        fade.started = fade.from.is_some().then(std::time::Instant::now);
                    }
                }
                fade.cur = Some(cover.clone());
                let fade_t = if reduce_motion { 1.0 } else { fade.progress() };
                let fade_from = fade.from.clone();
                if fade_t >= 1.0 {
                    fade.from = None;
                    fade.started = None;
                }
                self.suspend_dirty_clip();
                self.dc.SetTarget(src_bmp);
                self.dc.SetDpi(96.0, 96.0);
                self.dc.SetTransform(&Matrix3x2::identity());

                let base = palette[0]
                    .lerp(palette[2], 0.40)
                    .lerp(Color::rgb(10, 10, 16), 0.44);
                self.dc.Clear(Some(&to_d2d_color(base)));

                let full_mesh_rc = D2D_RECT_F {
                    left: 0.0,
                    top: 0.0,
                    right: mesh_f,
                    bottom: mesh_f,
                };
                let breath = 1.0 + bass_energy * (0.10 * (1.0 - 0.65 * bright_s));
                match fade_from.filter(|_| fade_t < 1.0) {
                    Some(from) => {
                        self.paint_mesh_cover(&from, phase, breath, mesh_f, use_fp16, free_blur);
                        self.dc.SetTransform(&Matrix3x2::identity());
                        let lp = D2D1_LAYER_PARAMETERS1 {
                            contentBounds: full_mesh_rc,
                            geometricMask: std::mem::ManuallyDrop::new(None),
                            maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
                            maskTransform: Matrix3x2::identity(),
                            opacity: fade_t,
                            opacityBrush: std::mem::ManuallyDrop::new(None),
                            layerOptions: D2D1_LAYER_OPTIONS1_NONE,
                        };
                        self.dc.PushLayer(&lp, None);
                        self.paint_mesh_cover(&cover, phase, breath, mesh_f, use_fp16, free_blur);
                        self.dc.SetTransform(&Matrix3x2::identity());
                        self.dc.PopLayer();
                    }
                    None => {
                        self.paint_mesh_cover(&cover, phase, breath, mesh_f, use_fp16, free_blur);
                    }
                }

                // Layer 3: 4 organic drifting palette color orbs
                self.dc.SetTransform(&Matrix3x2::identity());
                let orb_a = if free_blur { 0.46f32 } else { 0.38f32 };
                let orbs = [
                    (
                        half_f + (phase * 0.31).sin() * (112.0 * scale_f),
                        half_f + (phase * 0.23).cos() * (98.0 * scale_f),
                        182.0 * scale_f * breath,
                        152.0 * scale_f,
                        palette[0],
                        orb_a,
                    ),
                    (
                        half_f + (phase * 0.27 + 1.8).cos() * (118.0 * scale_f),
                        half_f + (phase * 0.34 + 0.9).sin() * (104.0 * scale_f),
                        164.0 * scale_f,
                        190.0 * scale_f * breath,
                        palette[1],
                        orb_a * 0.92,
                    ),
                    (
                        half_f + (phase * 0.21 + 3.4).sin() * (106.0 * scale_f),
                        half_f + (phase * 0.29 + 2.5).cos() * (114.0 * scale_f),
                        196.0 * scale_f,
                        162.0 * scale_f,
                        palette[2],
                        orb_a * 0.88,
                    ),
                    (
                        half_f + (phase * 0.35 + 4.9).cos() * (96.0 * scale_f),
                        half_f + (phase * 0.19 + 4.1).sin() * (108.0 * scale_f),
                        174.0 * scale_f * breath,
                        178.0 * scale_f,
                        palette[3],
                        orb_a * 0.84,
                    ),
                ];
                for (ox, oy, rx, ry, col, a) in orbs {
                    self.fill_aurora_radial_orb(ox, oy, rx, ry, col, a);
                }

                // Step B: Commit `src_bmp` (30 Hz only) before vibrancy + BALANCED GaussianBlur
                self.flush_dc();
                let clear_bg = if use_fp16 {
                    base.lerp(Color::rgb(7, 7, 12), veil_alpha)
                } else {
                    base
                };
                self.dc.SetTarget(out_bmp);
                self.dc.SetDpi(96.0, 96.0);
                self.dc.SetTransform(&Matrix3x2::identity());
                self.dc.Clear(Some(&to_d2d_color(clear_bg)));

                let mut veil_folded = false;
                let blur_input_opt: Option<ID2D1Image> = if let Some(ref vib) =
                    self.mesh_vibrancy_effect
                {
                    vib.SetInput(0, src_bmp, true);
                    let mb = if use_fp16 {
                        if free_blur {
                            mat5x4_bytes(Self::build_aurora_vibrancy_veil_matrix(
                                1.44 - 0.20 * bright_s,
                                1.06 - 0.18 * bright_s,
                                0.010 * (1.0 - bright_s),
                                veil_alpha,
                            ))
                        } else {
                            mat5x4_bytes(Self::build_aurora_vibrancy_veil_matrix(
                                1.38 - 0.18 * bright_s,
                                1.03 - 0.17 * bright_s,
                                0.005 * (1.0 - bright_s),
                                veil_alpha,
                            ))
                        }
                    } else if free_blur {
                        mat5x4_bytes(Self::build_glass_vibrancy_matrix(
                            1.44 - 0.20 * bright_s,
                            1.06 - 0.18 * bright_s,
                            0.010 * (1.0 - bright_s),
                        ))
                    } else {
                        mat5x4_bytes(Self::build_glass_vibrancy_matrix(
                            1.38 - 0.18 * bright_s,
                            1.03 - 0.17 * bright_s,
                            0.005 * (1.0 - bright_s),
                        ))
                    };
                    let set_res = vib.SetValue(
                        D2D1_COLORMATRIX_PROP_COLOR_MATRIX.0 as u32,
                        windows::Win32::Graphics::Direct2D::D2D1_PROPERTY_TYPE_MATRIX_5X4,
                        &mb,
                    );
                    if let Ok(out) = vib.GetOutput() {
                        veil_folded = use_fp16 && set_res.is_ok();
                        Some(out)
                    } else {
                        src_bmp.cast().ok()
                    }
                } else {
                    src_bmp.cast().ok()
                };
                let Some(blur_input) = blur_input_opt else {
                    if let Some(main_tgt) = self.active_draw_target() {
                        self.dc.SetTarget(main_tgt);
                        let dpi = 96.0 * self.dpi_scale;
                        self.dc.SetDpi(dpi, dpi);
                    }
                    self.dc.SetTransform(&Matrix3x2::identity());
                    self.resume_dirty_clip();
                    return false;
                };

                // Use BALANCED optimization in both pipelines: keeps full FP16 precision in
                // HighPrecision (zero banding) while cutting 30 Hz blur ALU ~15x-40x on iGPUs.
                let sigma = if free_blur {
                    18.0f32 * scale_f
                } else {
                    38.0f32 * scale_f
                };
                blur.SetInput(0, &blur_input, true);
                let _ = blur.SetValue(
                    D2D1_GAUSSIANBLUR_PROP_STANDARD_DEVIATION.0 as u32,
                    D2D1_PROPERTY_TYPE_FLOAT,
                    &sigma.to_le_bytes(),
                );
                let opt = D2D1_GAUSSIANBLUR_OPTIMIZATION_BALANCED.0 as u32;
                let _ = blur.SetValue(
                    D2D1_GAUSSIANBLUR_PROP_OPTIMIZATION.0 as u32,
                    D2D1_PROPERTY_TYPE_ENUM,
                    &opt.to_le_bytes(),
                );
                let border = D2D1_BORDER_MODE_HARD.0 as u32;
                let _ = blur.SetValue(
                    D2D1_GAUSSIANBLUR_PROP_BORDER_MODE.0 as u32,
                    D2D1_PROPERTY_TYPE_ENUM,
                    &border.to_le_bytes(),
                );
                if let Ok(blurred_img) = blur.GetOutput() {
                    self.dc.DrawImage(
                        &blurred_img,
                        Some(&pt2(0.0, 0.0)),
                        Some(&full_mesh_rc),
                        D2D1_INTERPOLATION_MODE_LINEAR,
                        D2D1_COMPOSITE_MODE_SOURCE_OVER,
                    );
                }
                if use_fp16 {
                    if !veil_folded {
                        self.fill_rect(
                            RectF::new(0.0, 0.0, mesh_f, mesh_f),
                            Color::rgba(7, 7, 12, veil_alpha),
                        );
                    }
                    self.flush_dc();
                }

                // Restore active draw target (main backbuffer or lyrics transition sheet)
                if let Some(main_tgt) = self.active_draw_target() {
                    self.dc.SetTarget(main_tgt);
                    let dpi = 96.0 * self.dpi_scale;
                    self.dc.SetDpi(dpi, dpi);
                }
                self.dc.SetTransform(&Matrix3x2::identity());
                self.resume_dirty_clip();
                self.mesh_last_bake_at = Some(std::time::Instant::now());
                if self.mesh_last_art_stem != stem {
                    self.mesh_last_art_stem.clear();
                    self.mesh_last_art_stem.push_str(&stem);
                }
                self.mesh_aurora_bake_seq = self.mesh_aurora_bake_seq.wrapping_add(1);
            }

            // Step C: HighPrecision = FP16 linear upscale + 1:1 TPDF dither;
            //         Legacy        = zero-effect direct DrawBitmap(LINEAR) + dark veil.
            let crop_src = D2D_RECT_F {
                left: crop_inset,
                top: crop_inset,
                right: mesh_f - crop_inset,
                bottom: mesh_f - crop_inset,
            };
            {
                self.dc.DrawBitmap(
                    out_bmp,
                    Some(&to_d2d_rect(win_rect)),
                    1.0,
                    D2D1_INTERPOLATION_MODE_LINEAR,
                    Some(&crop_src),
                    None,
                );
                self.fill_rect(win_rect, Color::rgba(7, 7, 12, veil_alpha));
                self.last_lyrics_backdrop_src = Some(LastLyricsBackdropSource {
                    bmp: out_bmp.clone(),
                    src_rect: Some(crop_src),
                    veil_alpha,
                });
            }
        }
        true
    }

    unsafe fn blit_lyrics_backdrop_1to1(
        &self,
        bmp: &ID2D1Bitmap1,
        dst_x: f32,
        dst_y: f32,
        w_f: f32,
        h_f: f32,
        dpi_x: f32,
        dpi_y: f32,
    ) {
        let mut orig_xform = Matrix3x2::identity();
        self.dc.GetTransform(&mut orig_xform);
        let orig_blend = self.dc.GetPrimitiveBlend();
        self.dc.SetDpi(96.0, 96.0);
        self.dc.SetTransform(&Matrix3x2::identity());
        if !self.hold_lyrics_backdrop {
            self.dc.SetPrimitiveBlend(D2D1_PRIMITIVE_BLEND_COPY);
        }
        let dst_rc = D2D_RECT_F {
            left: dst_x,
            top: dst_y,
            right: dst_x + w_f,
            bottom: dst_y + h_f,
        };
        self.dc.DrawBitmap(
            bmp,
            Some(&dst_rc),
            1.0,
            D2D1_INTERPOLATION_MODE_NEAREST_NEIGHBOR,
            None,
            None,
        );
        if !self.hold_lyrics_backdrop {
            self.dc.SetPrimitiveBlend(orig_blend);
        }
        self.dc.SetDpi(dpi_x, dpi_y);
        self.dc.SetTransform(&orig_xform);
    }

    /// Paints one cover as the ground of the lyrics background: a full-bleed anchor and three
    /// slowly orbiting, feathered copies. The caller has set the mesh surface as target.
    unsafe fn paint_mesh_cover(
        &self,
        cover: &MeshCover,
        phase: f32,
        breath: f32,
        mesh_f: f32,
        _use_fp16: bool,
        free_blur: bool,
    ) {
        unsafe {
            let (aw, ah) = (cover.w, cover.h);
            let half_f = mesh_f * 0.5;
            let scale_f = mesh_f / 320.0;
            let full_mesh_rc = D2D_RECT_F {
                left: 0.0,
                top: 0.0,
                right: mesh_f,
                bottom: mesh_f,
            };
            let cov_dst = D2D_RECT_F {
                left: 0.0,
                top: 0.0,
                right: aw,
                bottom: ah,
            };
            let hw = aw * 0.5;
            let hh = ah * 0.5;
            // Layer 1: Full-bleed overscaled anchor cover so all 4 edges stay outside canvas
            {
                let ang = phase * 0.14;
                let (sa, ca) = ang.sin_cos();
                let draw_sz = 560.0 * scale_f * breath;
                let sx = draw_sz / aw.max(1.0);
                let sy = draw_sz / ah.max(1.0);
                let m11 = sx * ca;
                let m12 = sx * sa;
                let m21 = -sy * sa;
                let m22 = sy * ca;
                let cx = half_f + (phase * 0.21).sin() * (24.0 * scale_f);
                let cy = half_f + (phase * 0.17).cos() * (20.0 * scale_f);
                self.dc.SetTransform(&Matrix3x2 {
                    M11: m11,
                    M12: m12,
                    M21: m21,
                    M22: m22,
                    M31: cx - hw * m11 - hh * m21,
                    M32: cy - hw * m12 - hh * m22,
                });
                self.dc.DrawBitmap(
                    &cover.bmp,
                    Some(&cov_dst),
                    0.92,
                    D2D1_INTERPOLATION_MODE_LINEAR,
                    None,
                    None,
                );
            }

            // Layer 2: 3 counter-orbiting cover currents masked by radial opacity gradient
            let feather_opt = self.mesh_feather_brush_legacy.as_ref();
            if let Some(feather) = feather_opt {
                let currents = [
                    (
                        half_f + (phase * 0.28).cos() * (76.0 * scale_f),
                        half_f + (phase * 0.22).sin() * (68.0 * scale_f),
                        -phase * 0.25 + 1.1,
                        370.0 * scale_f * breath,
                        148.0 * scale_f,
                        132.0 * scale_f,
                        if free_blur { 0.86f32 } else { 0.78f32 },
                    ),
                    (
                        half_f + (phase * 0.23 + 2.1).sin() * (82.0 * scale_f),
                        half_f + (phase * 0.31 + 0.8).cos() * (74.0 * scale_f),
                        phase * 0.21 + 2.6,
                        356.0 * scale_f,
                        142.0 * scale_f,
                        154.0 * scale_f,
                        if free_blur { 0.80 } else { 0.72 },
                    ),
                    (
                        half_f + (phase * 0.19 + 4.2).cos() * (68.0 * scale_f),
                        half_f + (phase * 0.26 + 3.4).sin() * (76.0 * scale_f),
                        -phase * 0.18 + 4.3,
                        384.0 * scale_f * breath,
                        152.0 * scale_f,
                        138.0 * scale_f,
                        if free_blur { 0.74 } else { 0.66 },
                    ),
                ];
                for (ox, oy, ang, draw_sz, rx, ry, alpha) in currents {
                    self.dc.SetTransform(&Matrix3x2::identity());
                    feather.SetOpacity(alpha);
                    feather.SetTransform(&Matrix3x2 {
                        M11: rx,
                        M12: 0.0,
                        M21: 0.0,
                        M22: ry,
                        M31: ox,
                        M32: oy,
                    });
                    if let Ok(opacity_brush) = feather.cast() {
                        let lp = D2D1_LAYER_PARAMETERS1 {
                            contentBounds: full_mesh_rc,
                            geometricMask: std::mem::ManuallyDrop::new(None),
                            maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
                            maskTransform: Matrix3x2::identity(),
                            opacity: 1.0,
                            opacityBrush: std::mem::ManuallyDrop::new(Some(opacity_brush)),
                            layerOptions: D2D1_LAYER_OPTIONS1_NONE,
                        };
                        self.dc.PushLayer(&lp, None);

                        let (sa, ca) = ang.sin_cos();
                        let sx = draw_sz / aw.max(1.0);
                        let sy = draw_sz / ah.max(1.0);
                        let m11 = sx * ca;
                        let m12 = sx * sa;
                        let m21 = -sy * sa;
                        let m22 = sy * ca;
                        self.dc.SetTransform(&Matrix3x2 {
                            M11: m11,
                            M12: m12,
                            M21: m21,
                            M22: m22,
                            M31: ox - hw * m11 - hh * m21,
                            M32: oy - hw * m12 - hh * m22,
                        });
                        self.dc.DrawBitmap(
                            &cover.bmp,
                            Some(&cov_dst),
                            1.0,
                            D2D1_INTERPOLATION_MODE_LINEAR,
                            None,
                            None,
                        );
                        self.dc.SetTransform(&Matrix3x2::identity());
                        self.dc.PopLayer();
                        let _ = std::mem::ManuallyDrop::into_inner(lp.opacityBrush);
                    }
                }
            }
        }
    }

    /// How bright the cover behind the lyrics is, from 0 for dark and medium covers to 1 for a
    /// white one. Follows the blend from one cover to the next.
    pub fn lyrics_cover_brightness(&self) -> f32 {
        let of = |c: &Option<MeshCover>| {
            c.as_ref().map(|c| {
                aurora_bright_t(aurora_effective_cover_luma(c.luma_stats.0, c.luma_stats.1))
            })
        };
        let fade = &self.mesh_cover_fade;
        let cur = of(&fade.cur).unwrap_or(0.0);
        of(&fade.from).map_or(cur, |from| from + (cur - from) * fade.progress())
    }

    /// `true` while the lyrics background still blends over to a new cover.
    pub fn lyrics_aurora_is_fading(&self) -> bool {
        self.lyrics_backdrop_gpu
            .as_ref()
            .is_some_and(|g| g.is_crossfading())
            || self.mesh_cover_fade.started.is_some()
    }

    /// Renders the fallback Lyrics aurora background (used while artwork is missing/loading).
    /// HighPrecision uses 30 Hz gated FP16 offscreen + 1:1 TPDF dither; Legacy draws directly
    /// onto the active target with zero offscreen effects.
    pub fn draw_lyrics_fallback_aurora_bg(
        &mut self,
        win_rect: RectF,
        phase: f32,
        bass_energy: f32,
        palette: &[Color; 4],
        free_blur: bool,
    ) {
        let base_bg = palette[0].lerp(Color::rgb(8, 8, 12), 0.72);
        let veil_alpha =
            (if free_blur { 0.24f32 } else { 0.34f32 } + aurora_bright_veil(palette)).clamp(0.0, 0.86);
        let w = win_rect.w.max(1.0);
        let h = win_rect.h.max(1.0);
        let max_wh = w.max(h);
        let p = phase;
        let breath = 1.0 + bass_energy * 0.18;
        let radius_mul = if free_blur { 0.56f32 } else { 0.88f32 };

        let orbs = [
            (
                0.24 + 0.16 * (p * 0.7).cos(),
                0.28 + 0.18 * (p * 0.5).sin(),
                0.62 * radius_mul * breath,
                palette[0],
                0.76f32,
            ),
            (
                0.76 + 0.15 * (p * 0.55 + 1.4).sin(),
                0.24 + 0.16 * (p * 0.8 + 0.7).cos(),
                0.58 * radius_mul,
                palette[1],
                0.68f32,
            ),
            (
                0.32 + 0.18 * (p * 0.45 + 2.3).sin(),
                0.78 + 0.14 * (p * 0.65).cos(),
                0.64 * radius_mul * breath,
                palette[2],
                0.64f32,
            ),
            (
                0.74 + 0.14 * (p * 0.6 + 3.8).cos(),
                0.76 + 0.16 * (p * 0.5 + 1.9).sin(),
                0.56 * radius_mul,
                palette[3],
                0.62f32,
            ),
        ];

        // Legacy / non-FP16 direct backbuffer path (zero offscreen effect overhead)
        // The old cover is no longer on the page, so the next one must not blend from it.
        if !self.hold_lyrics_backdrop {
            self.mesh_last_art_stem.clear();
            self.last_lyrics_backdrop_src = None;
        }
        self.fill_rect(win_rect, base_bg);
        for (nx, ny, r_mul, col, alpha) in orbs {
            let ox = win_rect.x + w * nx;
            let oy = win_rect.y + h * ny;
            let orad = max_wh * r_mul;
            self.fill_aurora_radial_orb(ox, oy, orad, orad * 0.92, col, alpha);
        }
        self.fill_rect(win_rect, Color::rgba(7, 7, 12, veil_alpha));
    }

    // ========================================================================
    // Bounded Off-Thread WIC Artwork Decoder, Canonical Stem Cache & Fade-In
    // ========================================================================

    /// Right-sized decode ceiling for an artwork usage tier (`SmallThumb=128`, `Card=384/256`,
    /// `Hero=720/512`, `LyricsUncompressed=1400`). Using `720` for Hero matches Apple Music's
    /// native `720x720bb.jpg` 1:1 so WIC skips the Fant scaler completely!
    #[inline]
    pub fn decode_dim_for_tier(tier: ArtworkSizeTier, aggressive_mem: bool) -> u32 {
        match tier {
            ArtworkSizeTier::SmallThumb => 128,
            ArtworkSizeTier::Card => {
                if aggressive_mem {
                    256
                } else {
                    384
                }
            }
            ArtworkSizeTier::Hero => {
                if aggressive_mem {
                    512
                } else {
                    720
                }
            }
            ArtworkSizeTier::LyricsUncompressed => MAX_UNCOMPRESSED_HERO_DECODE_DIM,
        }
    }

    /// Resolves the hero decode pixel ceiling, honoring an explicit `max_dim_override` (clamped up
    /// to [`MAX_UNCOMPRESSED_HERO_DECODE_DIM`] = `1400`) for uncompressed Lyrics covers while
    /// keeping the default `Hero` ceiling at `720` (`512` in aggressive mode) for all other callers.
    #[inline]
    pub fn resolve_hero_decode_dim(&self, max_dim_override: Option<u32>) -> u32 {
        match max_dim_override {
            Some(dim) if dim > 0 => dim.clamp(256, MAX_UNCOMPRESSED_HERO_DECODE_DIM),
            _ => Self::decode_dim_for_tier(ArtworkSizeTier::Hero, self.aggressive_memory_release),
        }
    }

    /// Computes a right-sized physical decode dimension (`128` / `256` / `384` / `512` / `720`)
    /// from the logical DIP slot size and current monitor DPI scale.
    #[inline]
    pub fn recommended_artwork_decode_dim(&self, target_dip: f32, hero_res: bool) -> u32 {
        if hero_res {
            Self::decode_dim_for_tier(ArtworkSizeTier::Hero, self.aggressive_memory_release)
        } else {
            let px = (target_dip.max(16.0) * self.dpi_scale.max(1.0)).ceil() as u32;
            if px <= 128 {
                128
            } else if px <= 256 || self.aggressive_memory_release {
                256
            } else {
                384
            }
        }
    }

    /// Thread-safe background CPU WIC decode using a named [`ArtworkSizeTier`].
    pub fn decode_artwork_pixels_for_tier(
        bytes: &[u8],
        tier: ArtworkSizeTier,
        aggressive_mem: bool,
    ) -> Option<DecodedArtworkCpu> {
        Self::decode_artwork_pixels_cpu(bytes, Self::decode_dim_for_tier(tier, aggressive_mem))
    }

    /// Thread-safe background CPU WIC decode + palette extraction (keeps UI thread 100% stutter-free!).
    /// Reuses a per-worker `thread_local!` `IWICImagingFactory` paired with an RAII `WicComGuard`
    /// that balances `CoInitializeEx` with `CoUninitialize` cleanly on worker thread exit (after
    /// `IWICImagingFactory` releases), skips Fant scaler when dimensions already fit, and omits
    /// dead alpha overwrite (`D2D1_ALPHA_MODE_IGNORE` ignores alpha on upload).
    pub fn decode_artwork_pixels_cpu(bytes: &[u8], max_dim: u32) -> Option<DecodedArtworkCpu> {
        if bytes.len() < 16 {
            return None;
        }
        struct WicComGuard {
            should_uninit: bool,
        }
        impl Drop for WicComGuard {
            fn drop(&mut self) {
                if self.should_uninit {
                    unsafe {
                        CoUninitialize();
                    }
                }
            }
        }
        struct ThreadLocalWic {
            factory: std::mem::ManuallyDrop<IWICImagingFactory>,
            com_guard: WicComGuard,
        }
        impl Drop for ThreadLocalWic {
            fn drop(&mut self) {
                // Released before `com_guard` calls `CoUninitialize()`. On a thread whose apartment
                // belongs to someone else, COM may be gone by now, and releasing would crash.
                if self.com_guard.should_uninit {
                    unsafe { std::mem::ManuallyDrop::drop(&mut self.factory) };
                }
            }
        }
        thread_local! {
            static WORKER_WIC: std::cell::RefCell<Option<ThreadLocalWic>> =
                const { std::cell::RefCell::new(None) };
        }
        unsafe {
            let wic: IWICImagingFactory = WORKER_WIC.with(|cell| {
                if let Some(ref existing) = *cell.borrow() {
                    return Some(IWICImagingFactory::clone(&existing.factory));
                }
                let hr = CoInitializeEx(None, COINIT_MULTITHREADED);
                let guard = WicComGuard {
                    should_uninit: hr.is_ok(),
                };
                let created: IWICImagingFactory =
                    CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok()?;
                let cloned = created.clone();
                *cell.borrow_mut() = Some(ThreadLocalWic {
                    factory: std::mem::ManuallyDrop::new(created),
                    com_guard: guard,
                });
                Some(cloned)
            })?;
            let stream = SHCreateMemStream(Some(bytes))?;
            let decoder = wic
                .CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnDemand)
                .ok()?;
            let frame = decoder.GetFrame(0).ok()?;
            let mut src_w = 0u32;
            let mut src_h = 0u32;
            frame.GetSize(&mut src_w, &mut src_h).ok()?;
            if src_w == 0 || src_h == 0 {
                return None;
            }

            let effective_max = max_dim.max(1);
            let scale = ((effective_max as f32) / (src_w.max(src_h) as f32)).min(1.0);
            let dst_w = ((src_w as f32 * scale).round() as u32).max(1);
            let dst_h = ((src_h as f32 * scale).round() as u32).max(1);

            let conv = wic.CreateFormatConverter().ok()?;
            conv.Initialize(
                &frame,
                &GUID_WICPixelFormat32bppBGRA,
                WICBitmapDitherTypeNone,
                None,
                0.0,
                WICBitmapPaletteTypeCustom,
            )
            .ok()?;

            let stride = dst_w * 4;
            let mut pixels = vec![0u8; (stride * dst_h) as usize];
            if dst_w == src_w && dst_h == src_h {
                conv.CopyPixels(std::ptr::null(), stride, &mut pixels).ok()?;
            } else {
                let scaler = wic.CreateBitmapScaler().ok()?;
                scaler
                    .Initialize(&conv, dst_w, dst_h, WICBitmapInterpolationModeFant)
                    .ok()?;
                scaler
                    .CopyPixels(std::ptr::null(), stride, &mut pixels)
                    .ok()?;
            }
            let palette = extract_quadrant_palette(&pixels, dst_w, dst_h);

            Some(DecodedArtworkCpu {
                pixels,
                width: dst_w,
                height: dst_h,
                palette,
            })
        }
    }

    #[inline]
    pub(in crate::d2d_renderer) fn touch_art_entry(&self, art: &CachedArtwork) {
        let next = self.art_lru_clock.get().wrapping_add(1);
        self.art_lru_clock.set(next);
        art.last_used.set(next);
    }

    pub fn has_artwork(&self, key: &str, hero_res: bool) -> bool {
        let stem = crate::viz_support::artwork_canonical_stem_ref(key);
        if hero_res {
            self.hero_cache.contains_key(stem)
        } else {
            self.thumb_cache.contains_key(stem) || self.hero_cache.contains_key(stem)
        }
    }

    /// Returns `true` when `key` is already cached with decoded dimension `>= min_dim` pixels.
    pub fn has_artwork_min_dim(&self, key: &str, hero_res: bool, min_dim: u32) -> bool {
        self.cached_artwork_max_dim(key, hero_res)
            .is_some_and(|dim| dim >= min_dim)
    }

    /// Alias of [`Self::has_artwork_min_dim`] for clarity when checking hero/uncompressed upgrades.
    #[inline]
    pub fn has_artwork_with_min_dim(&self, key: &str, hero: bool, min_dim: u32) -> bool {
        self.has_artwork_min_dim(key, hero, min_dim)
    }

    /// Returns the cached decoded `max(width, height)` pixel dimension for `key` (by canonical stem),
    /// or `None` if not present in the requested cache tier.
    pub fn cached_artwork_max_dim(&self, key: &str, hero_res: bool) -> Option<u32> {
        let stem = crate::viz_support::artwork_canonical_stem_ref(key);
        let entry = if hero_res {
            self.hero_cache.get(stem)
        } else {
            self.hero_cache
                .get(stem)
                .or_else(|| self.thumb_cache.get(stem))
        };
        entry.map(|c| c.decoded_max_dim)
    }

    pub fn has_fading_artwork(&self) -> bool {
        self.last_art_fade_at
            .is_some_and(|t| t.elapsed() < std::time::Duration::from_millis(200))
    }

    #[cfg(test)]
    pub fn remove_cached_thumb_for_test(&mut self, key: &str) -> bool {
        let stem = crate::viz_support::artwork_canonical_stem(key);
        self.thumb_cache.remove(&stem).is_some()
    }

    #[cfg(test)]
    pub fn is_thumb_fading_for_test(&self, key: &str) -> bool {
        let stem = crate::viz_support::artwork_canonical_stem(key);
        self.thumb_cache
            .get(&stem)
            .and_then(|c| c.fade_in_start)
            .is_some()
    }

    #[inline]
    pub fn artwork_upload_gen(&self) -> u64 {
        self.art_upload_gen
    }

    #[inline]
    pub fn has_active_motion_textures(&self) -> bool {
        !self.motion_textures.is_empty()
    }

    pub fn get_artwork_palette(&self, key: &str) -> Option<[Color; 4]> {
        let stem = crate::viz_support::artwork_canonical_stem_ref(key);
        self.hero_cache
            .get(stem)
            .or_else(|| self.thumb_cache.get(stem))
            .map(|c| c.palette)
    }

    pub fn upload_decoded_artwork(
        &mut self,
        key: String,
        decoded_cpu: DecodedArtworkCpu,
        hero_res: bool,
    ) -> bool {
        let stem = crate::viz_support::artwork_canonical_stem(&key);
        let incoming_dim = decoded_cpu.width.max(decoded_cpu.height);

        // No-downgrade guard: never replace a sharper already-cached bitmap (e.g. 384px card or
        // 1400px uncompressed hero) with a smaller tier decode (e.g. 128px list thumb or 720px
        // standard hero) for the same canonical artwork stem!
        if !hero_res {
            if let Some(existing) = self.thumb_cache.get(&stem) {
                if existing.decoded_max_dim > incoming_dim {
                    self.touch_art_entry(existing);
                    return true;
                }
            }
        } else if let Some(existing) = self.hero_cache.get(&stem) {
            if existing.decoded_max_dim > incoming_dim {
                self.touch_art_entry(existing);
                return true;
            }
        }

        let already_visible =
            self.thumb_cache.contains_key(&stem) || self.hero_cache.contains_key(&stem);
        self.art_upload_gen = self.art_upload_gen.wrapping_add(1);
        let is_brand_new = self.seen_art_stems.insert(stem.clone()) && !already_visible;
        if self.seen_art_stems.len() > 4096 {
            let tc = &self.thumb_cache;
            let hc = &self.hero_cache;
            self.seen_art_stems
                .retain(|s| tc.contains_key(s) || hc.contains_key(s));
        }

        let stride = decoded_cpu.width * 4;
        let (bitmap, brush) = unsafe {
            let props = D2D1_BITMAP_PROPERTIES1 {
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_IGNORE,
                },
                dpiX: 96.0,
                dpiY: 96.0,
                bitmapOptions: D2D1_BITMAP_OPTIONS_NONE,
                colorContext: std::mem::ManuallyDrop::new(None),
            };
            let Ok(bmp) = self.dc.CreateBitmap(
                D2D_SIZE_U {
                    width: decoded_cpu.width,
                    height: decoded_cpu.height,
                },
                Some(decoded_cpu.pixels.as_ptr() as *const c_void),
                stride,
                &props,
            ) else {
                return false;
            };
            let b_props = D2D1_BITMAP_BRUSH_PROPERTIES1 {
                extendModeX: D2D1_EXTEND_MODE_CLAMP,
                extendModeY: D2D1_EXTEND_MODE_CLAMP,
                interpolationMode: D2D1_INTERPOLATION_MODE_LINEAR,
            };
            let Ok(bbrush) = self.dc.CreateBitmapBrush(&bmp, Some(&b_props), None) else {
                return false;
            };
            (bmp, bbrush)
        };

        let now = std::time::Instant::now();
        if is_brand_new {
            self.last_art_fade_at = Some(now);
        }
        let stamp = self.art_lru_clock.get().wrapping_add(1);
        self.art_lru_clock.set(stamp);
        let luma_stats = compute_artwork_luma_stats(
            &decoded_cpu.pixels,
            decoded_cpu.width,
            decoded_cpu.height,
        );
        let scrim_stats = crate::lyrics_backdrop_gpu::analyze_cover_bgra(
            &decoded_cpu.pixels,
            decoded_cpu.width,
            decoded_cpu.height,
        );
        #[cfg(feature = "full-app")]
        if !self.active_preview_art_stem.is_empty() && self.active_preview_art_stem == stem {
            if let Some((tw, th, bgra)) = downsample_bgra_pitched(
                &decoded_cpu.pixels,
                stride as usize,
                decoded_cpu.width,
                decoded_cpu.height,
                256,
            ) {
                self.active_preview_art_thumb = Some(std::sync::Arc::new(CpuArtworkThumb {
                    stem: stem.clone(),
                    width: tw,
                    height: th,
                    bgra,
                    palette: decoded_cpu.palette,
                }));
            }
        }
        let cached = CachedArtwork {
            bitmap,
            brush,
            width: decoded_cpu.width,
            height: decoded_cpu.height,
            decoded_max_dim: incoming_dim,
            palette: decoded_cpu.palette,
            luma_stats,
            scrim_stats,
            fade_in_start: is_brand_new.then_some(now),
            last_used: Cell::new(stamp),
        };

        if hero_res {
            let max_heroes = if self.aggressive_memory_release { 8 } else { 24 };
            if !self.hero_cache.contains_key(&stem) {
                while self.hero_cache.len() >= max_heroes {
                    if let Some(old) = self
                        .hero_cache
                        .iter()
                        .min_by_key(|(_, v)| v.last_used.get())
                        .map(|(k, _)| k.clone())
                    {
                        self.hero_cache.remove(&old);
                    } else {
                        break;
                    }
                }
            }
            if self.mesh_last_art_stem == stem && !is_cover_luma_near_black(luma_stats) {
                self.mesh_last_bake_at = None;
            }
            self.hero_cache.insert(stem, cached);
        } else {
            let max_thumbs = if self.aggressive_memory_release { 84 } else { 220 };
            if !self.thumb_cache.contains_key(&stem) {
                while self.thumb_cache.len() >= max_thumbs {
                    if let Some(old) = self
                        .thumb_cache
                        .iter()
                        .min_by_key(|(_, v)| v.last_used.get())
                        .map(|(k, _)| k.clone())
                    {
                        self.thumb_cache.remove(&old);
                    } else {
                        break;
                    }
                }
            }
            if self.mesh_last_art_stem == stem && !is_cover_luma_near_black(luma_stats) {
                self.mesh_last_bake_at = None;
            }
            self.thumb_cache.insert(stem, cached);
        }
        self.gpu_staging_dirty = true;
        true
    }

    pub fn insert_artwork_bytes(&mut self, key: String, bytes: &[u8], hero_res: bool) -> bool {
        self.insert_artwork_bytes_with_override(key, bytes, hero_res, None)
    }

    /// Decodes and uploads artwork bytes, honoring an optional `max_dim_override` (up to
    /// [`MAX_UNCOMPRESSED_HERO_DECODE_DIM`] = `1400` for uncompressed Lyrics covers) while keeping
    /// default `Hero` (`720`/`512`) and `Card` (`384`/`256`) ceilings unchanged when `None`.
    pub fn insert_artwork_bytes_with_override(
        &mut self,
        key: String,
        bytes: &[u8],
        hero_res: bool,
        max_dim_override: Option<u32>,
    ) -> bool {
        let max_dim = if hero_res {
            self.resolve_hero_decode_dim(max_dim_override)
        } else {
            match max_dim_override {
                Some(dim) if dim > 0 => dim.clamp(64, MAX_UNCOMPRESSED_HERO_DECODE_DIM),
                _ => Self::decode_dim_for_tier(ArtworkSizeTier::Card, self.aggressive_memory_release),
            }
        };
        self.insert_artwork_bytes_for_dim(key, bytes, hero_res, max_dim)
    }

    pub fn insert_artwork_bytes_for_dim(
        &mut self,
        key: String,
        bytes: &[u8],
        hero_res: bool,
        max_dim: u32,
    ) -> bool {
        let Some(decoded) =
            Self::decode_artwork_pixels_cpu(bytes, max_dim.clamp(64, MAX_UNCOMPRESSED_HERO_DECODE_DIM))
        else {
            return false;
        };
        self.upload_decoded_artwork(key, decoded, hero_res)
    }

    /// Returns a cached vertical alpha-fade linear gradient brush (`1.0 -> 0.0` with smooth
    /// falloff in `D2D1_GAMMA_1_0` + `CLAMP`) used as a `PushLayer` `opacityBrush` for Cover Flow
    /// mirror reflections (`0` COM allocations per frame after warm-up).
    pub(in crate::d2d_renderer) fn get_or_create_cover_flow_refl_mask(
        &self,
        x0: f32,
        y0: f32,
        x1: f32,
        y1: f32,
    ) -> Option<ID2D1LinearGradientBrush> {
        const KEY: (u8, u64) = (2u8, 0);
        unsafe {
            if let Some(brush) = self.linear_grad_cache.borrow_mut().get_touch(&KEY).cloned() {
                brush.SetStartPoint(pt2(x0, y0));
                brush.SetEndPoint(pt2(x1, y1));
                brush.SetOpacity(1.0);
                brush.SetTransform(&Matrix3x2::identity());
                return Some(brush);
            }
            let stop = |position: f32, a: f32| D2D1_GRADIENT_STOP {
                position,
                color: D2D1_COLOR_F {
                    r: 1.0,
                    g: 1.0,
                    b: 1.0,
                    a,
                },
            };
            let stops = [
                stop(0.00, 1.00),
                stop(0.24, 0.56),
                stop(0.54, 0.20),
                stop(0.82, 0.04),
                stop(1.00, 0.00),
            ];
            let coll = ID2D1RenderTarget::CreateGradientStopCollection(
                &self.dc,
                &stops,
                D2D1_GAMMA_1_0,
                D2D1_EXTEND_MODE_CLAMP,
            )
            .ok()?;
            let props = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
                startPoint: pt2(x0, y0),
                endPoint: pt2(x1, y1),
            };
            let grad = self.dc.CreateLinearGradientBrush(&props, None, &coll).ok()?;
            self.linear_grad_cache
                .borrow_mut()
                .insert(KEY, grad.clone(), LINEAR_GRAD_CACHE_CAP);
            Some(grad)
        }
    }

    #[inline]
    fn cover_flow_sleeve_transform(rect: RectF, tilt_skew_y: f32, scale_x: f32) -> Matrix3x2 {
        let cx = rect.center_x();
        let sx = scale_x.clamp(0.35, 1.25);
        let sk = tilt_skew_y.clamp(-0.42, 0.42);
        Matrix3x2 {
            M11: sx,
            M12: sk,
            M21: 0.0,
            M22: 1.0,
            M31: cx * (1.0 - sx),
            M32: -cx * sk,
        }
    }

    /// Draws only the glossy inverted mirror reflection of a Cover Flow sleeve (Pass 1 of 2-pass
    /// Cover Flow rendering so translucent reflections never paint over adjacent opaque sleeves).
    /// Fades strictly to true transparency (`alpha -> 0.0`) via a `PushLayer` `opacityBrush` tilted
    /// parallel to the sleeve's bottom edge — zero opaque background-colored fade rectangles.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_cover_flow_sleeve_reflection(
        &self,
        art_url: Option<&str>,
        rect: RectF,
        tilt_skew_y: f32,
        scale_x: f32,
        dim_alpha: f32,
        reflection_alpha: f32,
        is_center: bool,
    ) {
        if rect.w <= 2.0 || rect.h <= 2.0 {
            return;
        }
        let refl_peak =
            (reflection_alpha * if self.light_mode { 0.34 } else { 0.46 }).clamp(0.0, 0.58);
        if refl_peak <= 0.015 {
            return;
        }
        let radius = if is_center { 12.0 } else { 9.0 };
        let sleeve_xf = Self::cover_flow_sleeve_transform(rect, tilt_skew_y, scale_x);
        let mut saved_xf = Matrix3x2::identity();
        unsafe {
            self.dc.GetTransform(&mut saved_xf);
        }
        let composed_sleeve_xf = mat3x2_mul(&sleeve_xf, &saved_xf);

        let refl_gap = 1.5;
        let refl_top = rect.bottom() + refl_gap;
        let refl_h = (rect.h * 0.42).clamp(24.0, rect.h);
        let refl_full_rect = RectF::new(rect.x, refl_top, rect.w, rect.h);
        let refl_bounds = RectF::new(rect.x - 1.0, refl_top - 1.0, rect.w + 2.0, refl_h + 2.0);
        unsafe {
            self.dc.SetTransform(&composed_sleeve_xf);
        }
        if let Some(mask_brush) = self.get_or_create_cover_flow_refl_mask(
            rect.x,
            refl_top,
            rect.x,
            refl_top + refl_h,
        ) {
            if let Ok(opacity_brush) = mask_brush.cast() {
                let cached_art = art_url
                    .filter(|u| !u.is_empty())
                    .and_then(|u| self.lookup_cached_artwork(u, is_center));
                let art_fade_mul = cached_art
                    .as_ref()
                    .and_then(|(_, art)| Self::artwork_fade_mul(art))
                    .unwrap_or(1.0);
                let layer_opacity = (refl_peak * art_fade_mul).clamp(0.0, 1.0);
                if layer_opacity > 0.005 {
                    unsafe {
                        let lp = D2D1_LAYER_PARAMETERS1 {
                            contentBounds: to_d2d_rect(refl_bounds),
                            geometricMask: std::mem::ManuallyDrop::new(None),
                            maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
                            maskTransform: Matrix3x2::identity(),
                            opacity: layer_opacity,
                            opacityBrush: std::mem::ManuallyDrop::new(Some(opacity_brush)),
                            layerOptions: D2D1_LAYER_OPTIONS1_NONE,
                        };
                        self.dc.PushLayer(&lp, None);

                        if let Some((_, art)) = cached_art {
                            self.touch_art_entry(art);
                            let fw = (art.width as f32).max(1.0);
                            let fh = (art.height as f32).max(1.0);
                            let scale = (rect.w / fw).max(rect.h / fh);
                            let draw_w = fw * scale;
                            let draw_h = fh * scale;
                            let tx = rect.x + (rect.w - draw_w) * 0.5;
                            // Flip vertically so the exact bottom of the center-cropped cover
                            // aligns flush at `refl_top` right below the sleeve bottom edge.
                            let ty_refl = refl_top + (rect.h + draw_h) * 0.5;
                            art.brush.SetOpacity(1.0);
                            art.brush.SetTransform(&Matrix3x2 {
                                M11: scale,
                                M12: 0.0,
                                M21: 0.0,
                                M22: -scale,
                                M31: tx,
                                M32: ty_refl,
                            });
                            self.fill_continuous_rounded_rect_with_brush(
                                refl_full_rect,
                                radius,
                                &art.brush,
                            );
                        } else {
                            self.fill_rounded_rect(refl_full_rect, radius, Theme::bg_elevated());
                        }
                        if dim_alpha > 0.01 {
                            self.fill_rounded_rect(
                                refl_full_rect,
                                radius,
                                if self.light_mode {
                                    Color::rgba(
                                        255,
                                        255,
                                        255,
                                        (dim_alpha * 0.45).clamp(0.0, 0.50),
                                    )
                                } else {
                                    Color::rgba(6, 6, 10, (dim_alpha * 0.85).clamp(0.0, 0.80))
                                },
                            );
                        }
                        self.dc.PopLayer();
                        let _ = std::mem::ManuallyDrop::into_inner(lp.opacityBrush);
                    }
                }
            }
        }
        unsafe {
            self.dc.SetTransform(&saved_xf);
        }
    }

    /// Draws only the opaque 2.5D tilted album sleeve body (Pass 2 of 2-pass Cover Flow rendering).
    #[allow(clippy::too_many_arguments)]
    pub fn draw_cover_flow_sleeve_body(
        &self,
        art_url: Option<&str>,
        rect: RectF,
        tilt_skew_y: f32,
        scale_x: f32,
        dim_alpha: f32,
        is_center: bool,
    ) {
        if rect.w <= 2.0 || rect.h <= 2.0 {
            return;
        }
        let radius = if is_center { 12.0 } else { 9.0 };
        let sleeve_xf = Self::cover_flow_sleeve_transform(rect, tilt_skew_y, scale_x);
        let mut saved_xf = Matrix3x2::identity();
        unsafe {
            self.dc.GetTransform(&mut saved_xf);
            let composed_sleeve_xf = mat3x2_mul(&sleeve_xf, &saved_xf);
            self.dc.SetTransform(&composed_sleeve_xf);
        }
        let shadow_dx = if tilt_skew_y.abs() < 0.02 {
            0.0
        } else if tilt_skew_y > 0.0 {
            3.0
        } else {
            -3.0
        };
        let shadow_off = if is_center { 3.0 } else { 2.0 };
        self.fill_rounded_rect(
            RectF::new(
                rect.x + shadow_dx - if is_center { 2.0 } else { 1.0 },
                rect.y + shadow_off,
                rect.w + if is_center { 4.0 } else { 2.0 },
                rect.h,
            ),
            radius + 1.0,
            Color::rgba(
                0,
                0,
                0,
                if self.light_mode {
                    if is_center { 0.16 } else { 0.10 }
                } else if is_center {
                    0.42
                } else {
                    0.28
                },
            ),
        );
        let drew = art_url
            .filter(|u| !u.is_empty())
            .is_some_and(|u| self.draw_rounded_artwork(u, is_center, rect, radius, 1.0));
        if !drew {
            self.fill_rounded_rect(rect, radius, Theme::bg_elevated());
            self.draw_icon(
                SfIcon::Albums,
                rect.inset(rect.w * 0.32, rect.h * 0.32),
                Theme::text_muted(),
            );
        }
        if dim_alpha > 0.01 {
            self.fill_rounded_rect(
                rect,
                radius,
                if self.light_mode {
                    Color::rgba(255, 255, 255, (dim_alpha * 0.55).clamp(0.0, 0.55))
                } else {
                    Color::rgba(6, 6, 10, dim_alpha.clamp(0.0, 0.85))
                },
            );
        }
        self.stroke_rounded_rect(
            rect,
            radius,
            if self.light_mode {
                if is_center {
                    Color::rgba(0, 0, 0, 0.18)
                } else {
                    Color::rgba(0, 0, 0, 0.10)
                }
            } else if is_center {
                Color::rgba(255, 255, 255, 0.28)
            } else {
                Color::rgba(255, 255, 255, 0.12)
            },
            if is_center { 1.3 } else { 1.0 },
        );
        unsafe {
            self.dc.SetTransform(&saved_xf);
        }
    }

    /// Draws a classic Apple Cover Flow 2.5D tilted album sleeve with subtle side shading
    /// and a glossy inverted mirror reflection fading cleanly to true transparency (`alpha -> 0.0`).
    #[allow(clippy::too_many_arguments)]
    pub fn draw_cover_flow_sleeve(
        &self,
        art_url: Option<&str>,
        rect: RectF,
        tilt_skew_y: f32,
        scale_x: f32,
        dim_alpha: f32,
        reflection_alpha: f32,
        is_center: bool,
    ) {
        self.custom_bg_static_frame_fp.set(None);
        self.draw_cover_flow_sleeve_reflection(
            art_url,
            rect,
            tilt_skew_y,
            scale_x,
            dim_alpha,
            reflection_alpha,
            is_center,
        );
        self.draw_cover_flow_sleeve_body(art_url, rect, tilt_skew_y, scale_x, dim_alpha, is_center);
    }

    pub(in crate::d2d_renderer) fn lookup_cached_artwork<'a, 'b>(
        &'a self,
        key: &'b str,
        hero_res: bool,
    ) -> Option<(&'b str, &'a CachedArtwork)> {
        let key = key.trim();
        if key.is_empty() {
            return None;
        }
        let stem = crate::viz_support::artwork_canonical_stem_ref(key);
        let art = if hero_res {
            self.hero_cache
                .get(stem)
                .or_else(|| self.thumb_cache.get(stem))
        } else {
            self.thumb_cache
                .get(stem)
                .or_else(|| self.hero_cache.get(stem))
        }?;
        Some((stem, art))
    }

    #[inline]
    pub(in crate::d2d_renderer) fn artwork_fade_mul(art: &CachedArtwork) -> Option<f32> {
        let t0 = art.fade_in_start?;
        let u = (t0.elapsed().as_secs_f32() / 0.18).clamp(0.0, 1.0);
        if u < 0.999 {
            let inv = 1.0 - u;
            Some(0.08 + 0.92 * (1.0 - inv * inv * inv))
        } else {
            None
        }
    }

    pub(in crate::d2d_renderer) fn paint_cached_artwork_entry(
        &self,
        art: &CachedArtwork,
        rect: RectF,
        radius: f32,
        final_opacity: f32,
    ) {
        let final_opacity = final_opacity.clamp(0.0, 1.0);
        unsafe {
            // Uniform aspect-preserving center-crop cover fill (prevents stretching 1:1 covers into 16:9 heroes!)
            let fw = (art.width as f32).max(1.0);
            let fh = (art.height as f32).max(1.0);
            let scale = (rect.w / fw).max(rect.h / fh);
            let draw_w = fw * scale;
            let draw_h = fh * scale;
            let tx = rect.x + (rect.w - draw_w) * 0.5;
            let ty = rect.y + (rect.h - draw_h) * 0.5;
            art.brush.SetOpacity(final_opacity);
            art.brush.SetTransform(&Matrix3x2 {
                M11: scale,
                M12: 0.0,
                M21: 0.0,
                M22: scale,
                M31: tx,
                M32: ty,
            });

            self.fill_continuous_rounded_rect_with_brush(rect, radius, &art.brush);
        }
    }

    /// One-pixel line just inside a list-sized cover, so white artwork does not run into a white
    /// page and black artwork does not vanish on a black one. Cards and hero covers get theirs
    /// from the page that draws them.
    fn draw_artwork_edge(&self, rect: RectF, radius: f32, opacity: f32) {
        if !(24.0..=64.0).contains(&rect.w.max(rect.h)) {
            return;
        }
        let px = 1.0 / self.dpi_scale;
        let col = Theme::ink(if Theme::is_light() { 0.08 } else { 0.10 } * opacity.clamp(0.0, 1.0));
        self.stroke_rounded_rect_inset(rect, radius, col, px);
    }

    /// Returns `true` when the cached artwork for `key` is pitch-black / uninitialized placeholder.
    pub fn is_artwork_near_black(&self, key: &str, hero_res: bool) -> bool {
        self.lookup_cached_artwork(key, hero_res)
            .is_some_and(|(_, art)| is_cover_luma_near_black(art.luma_stats))
    }

    pub fn draw_rounded_artwork(
        &self,
        key: &str,
        hero_res: bool,
        rect: RectF,
        radius: f32,
        opacity: f32,
    ) -> bool {
        let Some((_, art)) = self.lookup_cached_artwork(key, hero_res) else {
            return false;
        };
        self.touch_art_entry(art);
        if rect.w <= 1.0 || rect.h <= 1.0 || opacity <= 0.001 {
            return true;
        }

        // Smooth 180ms cubic ease-out fade-in ONLY on brand-new unseen covers;
        // already-cached or resolution-upgraded covers render at full opacity with ZERO black frame!
        let fade_mul = if let Some(fm) = Self::artwork_fade_mul(art) {
            let placeholder_bg = Theme::bg_elevated();
            self.fill_rounded_rect(rect, radius, placeholder_bg);
            fm
        } else {
            1.0
        };
        self.paint_cached_artwork_entry(art, rect, radius, opacity * fade_mul);
        self.draw_artwork_edge(rect, radius, opacity);
        true
    }

    /// Variant of [`Self::draw_rounded_artwork`] for floating glass / aurora surfaces (Lyrics page):
    /// uses a soft translucent frosted veil instead of opaque dark `Theme::bg_elevated()` during
    /// brand-new cover fade-in so covers never flash black while appearing.
    pub fn draw_rounded_artwork_over_glass(
        &self,
        key: &str,
        hero_res: bool,
        rect: RectF,
        radius: f32,
        opacity: f32,
    ) -> bool {
        let Some((_, art)) = self.lookup_cached_artwork(key, hero_res) else {
            return false;
        };
        self.touch_art_entry(art);
        if rect.w <= 1.0 || rect.h <= 1.0 || opacity <= 0.001 {
            return true;
        }
        let fade_mul = if let Some(fm) = Self::artwork_fade_mul(art) {
            let glass_a = 0.10 * (1.0 - fm) * opacity.clamp(0.0, 1.0);
            if glass_a > 0.002 {
                self.fill_rounded_rect(rect, radius, Color::rgba(255, 255, 255, glass_a));
            }
            fm
        } else {
            1.0
        };
        self.paint_cached_artwork_entry(art, rect, radius, opacity * fade_mul);
        self.draw_artwork_edge(rect, radius, opacity);
        true
    }

    /// Paints a cached cover at exactly `opacity`, without the plate and fade-in that
    /// [`Self::draw_rounded_artwork`] gives a cover seen for the first time. For callers that run a
    /// crossfade of their own.
    pub fn draw_rounded_artwork_flat(
        &self,
        key: &str,
        hero_res: bool,
        rect: RectF,
        radius: f32,
        opacity: f32,
    ) -> bool {
        let Some((_, art)) = self.lookup_cached_artwork(key, hero_res) else {
            return false;
        };
        self.touch_art_entry(art);
        if rect.w > 1.0 && rect.h > 1.0 && opacity > 0.001 {
            self.paint_cached_artwork_entry(art, rect, radius, opacity);
        }
        true
    }

    /// Underlay-aware artwork renderer eliminating dark `Theme::BG_ELEVATED` flashes during
    /// non-AM album/playlist hero transitions (where card thumbnail and detail hero URLs have
    /// distinct CDN hosts or canonical stems).
    ///
    /// - If `primary` is cached and currently inside its 180ms `fade_in_start` window AND a
    ///   different-stem `fallback` is cached: draws `fallback` at full `opacity` underneath (with
    ///   NO dark `Theme::BG_ELEVATED` dip!) and crossfades `primary` smoothly on top.
    /// - If `primary` is not yet cached, falls back seamlessly to `fallback` at full `opacity`.
    /// - Returns `true` if either `primary` or `fallback` drew; returns `false` only when neither
    ///   is cached so the caller can render its placeholder.
    pub fn draw_rounded_artwork_with_underlay(
        &self,
        primary: Option<&str>,
        fallback: Option<&str>,
        hero_res: bool,
        rect: RectF,
        radius: f32,
        opacity: f32,
    ) -> bool {
        let prim_hit = primary.and_then(|p| self.lookup_cached_artwork(p, hero_res));
        let fb_hit = fallback.and_then(|fb| self.lookup_cached_artwork(fb, hero_res));

        if let Some((p_stem, p_art)) = prim_hit {
            self.touch_art_entry(p_art);
            if rect.w <= 1.0 || rect.h <= 1.0 || opacity <= 0.001 {
                return true;
            }
            if let Some(fade_mul) = Self::artwork_fade_mul(p_art) {
                if let Some((fb_stem, fb_art)) = fb_hit {
                    if fb_stem != p_stem {
                        self.touch_art_entry(fb_art);
                        // Paint cached fallback underlay at full opacity (skipping dark BG_ELEVATED!)
                        // and crossfade the newly-uploaded high-res primary seamlessly on top.
                        self.paint_cached_artwork_entry(fb_art, rect, radius, opacity);
                        self.paint_cached_artwork_entry(p_art, rect, radius, opacity * fade_mul);
                        self.draw_artwork_edge(rect, radius, opacity);
                        return true;
                    }
                }
                let placeholder_bg = Theme::bg_elevated();
                self.fill_rounded_rect(rect, radius, placeholder_bg);
                self.paint_cached_artwork_entry(p_art, rect, radius, opacity * fade_mul);
            } else {
                self.paint_cached_artwork_entry(p_art, rect, radius, opacity);
            }
            self.draw_artwork_edge(rect, radius, opacity);
            return true;
        }

        if let Some((_, fb_art)) = fb_hit {
            self.touch_art_entry(fb_art);
            if rect.w <= 1.0 || rect.h <= 1.0 || opacity <= 0.001 {
                return true;
            }
            let fade_mul = if let Some(fm) = Self::artwork_fade_mul(fb_art) {
                let placeholder_bg = Theme::bg_elevated();
                self.fill_rounded_rect(rect, radius, placeholder_bg);
                fm
            } else {
                1.0
            };
            self.paint_cached_artwork_entry(fb_art, rect, radius, opacity * fade_mul);
            self.draw_artwork_edge(rect, radius, opacity);
            return true;
        }

        false
    }

    pub fn invalidate_motion_texture(&mut self, key: &str) {
        if self.motion_textures.remove(key).is_some() {
            self.gpu_staging_dirty = true;
        }
    }

    #[cfg(feature = "full-app")]
    pub(in crate::d2d_renderer) fn evict_motion_textures_if_full(&mut self, incoming_key: &str) {
        if self.motion_textures.contains_key(incoming_key) {
            return;
        }
        while self.motion_textures.len() >= MOTION_TEXTURE_LRU_CAP {
            if let Some(evict_k) = self
                .motion_textures
                .iter()
                .min_by_key(|(_, v)| v.last_used_frame)
                .map(|(k, _)| k.clone())
            {
                self.motion_textures.remove(&evict_k);
            } else {
                break;
            }
        }
    }

    /// Opacity-aware alias for [`D2DRenderer::draw_motion_artwork`] for smooth static-to-motion
    /// crossfades.
    #[cfg(feature = "full-app")]
    pub fn draw_motion_artwork_alpha(
        &mut self,
        frame: &crate::motion_art::MotionFrameSnapshot,
        rect: RectF,
        radius: f32,
        opacity: f32,
    ) -> bool {
        self.draw_motion_artwork(frame, rect, radius, opacity)
    }

    /// Returns how many DXVA ring surface slots (0..=4) are currently cached for `key`.
    pub fn motion_dxgi_cached_slot_count(&self, key: &str) -> usize {
        self.motion_textures
            .get(key)
            .map(|e| e.dxgi_slots.iter().filter(|s| s.is_some()).count())
            .unwrap_or(0)
    }

    /// Zero-copy DXGI (`CreateBitmapFromDxgiSurface`, 4-slot ring cache matching the 4-slot
    /// lease-guarded DXVA `out_tex` ring) or target-resolution CPU-fallback (`CopyFromMemory`)
    /// renderer for `MotionFrameSnapshot` with a bounded 28-entry LRU cache, `LINEAR` aspect-fill
    /// scaling, and zero `PushLayer`.
    #[cfg(feature = "full-app")]
    pub fn draw_motion_artwork(
        &mut self,
        frame: &crate::motion_art::MotionFrameSnapshot,
        rect: RectF,
        radius: f32,
        opacity: f32,
    ) -> bool {
        let a = opacity.clamp(0.0, 1.0);
        if a <= 0.005 || rect.w <= 1.0 || rect.h <= 1.0 || frame.width == 0 || frame.height == 0 {
            return false;
        }

        self.motion_lru_clock = self.motion_lru_clock.wrapping_add(1);
        let touch_stamp = self.motion_lru_clock;
        let mut used_dxva = false;

        // 1. Zero-copy DXVA GPU surface path (check BEFORE `frame.bgra.len()` because DXVA frames
        //    intentionally leave `bgra` empty to avoid CPU RAM waste!).
        if let Some(ref dxgi_tex) = frame.dxgi_texture {
            let tex_ptr = dxgi_tex.as_raw() as usize;
            let mut hit_new_seq = false;
            let cache_hit = if let Some(entry) = self.motion_textures.get_mut(&frame.key) {
                let matched_idx = entry.dxgi_slots.iter().position(|slot_opt| {
                    slot_opt.as_ref().is_some_and(|s| {
                        s.dxgi_tex_ptr == tex_ptr
                            && s.width == frame.width
                            && s.height == frame.height
                    })
                });
                if let Some(idx) = matched_idx {
                    entry.active_dxgi_slot = Some(idx);
                    if entry.dxgi_next_replace == idx {
                        entry.dxgi_next_replace = (idx + 1) % MOTION_DXGI_SLOTS;
                    }
                    entry.last_used_frame = touch_stamp;
                    if entry.cached_seq != frame.frame_seq {
                        entry.cached_seq = frame.frame_seq;
                        hit_new_seq = true;
                    }
                    true
                } else {
                    false
                }
            } else {
                false
            };

            if cache_hit {
                if hit_new_seq {
                    self.bump_stat(|st| st.motion_dxva_frames += 1);
                }
                used_dxva = true;
            } else {
                let wrapped = {
                    let _d3d_lock = self.lock_d3d_render();
                    unsafe {
                        dxgi_tex.cast::<IDXGISurface>().ok().and_then(|surface| {
                            let make_props = |alpha_mode| D2D1_BITMAP_PROPERTIES1 {
                                pixelFormat: D2D1_PIXEL_FORMAT {
                                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                                    alphaMode: alpha_mode,
                                },
                                dpiX: 96.0,
                                dpiY: 96.0,
                                bitmapOptions: D2D1_BITMAP_OPTIONS_NONE,
                                colorContext: std::mem::ManuallyDrop::new(None),
                            };
                            let bmp = self
                                .dc
                                .CreateBitmapFromDxgiSurface(
                                    &surface,
                                    Some(&make_props(D2D1_ALPHA_MODE_IGNORE)),
                                )
                                .or_else(|_| {
                                    self.dc.CreateBitmapFromDxgiSurface(
                                        &surface,
                                        Some(&make_props(D2D1_ALPHA_MODE_PREMULTIPLIED)),
                                    )
                                })
                                .ok()?;
                            let b_props = D2D1_BITMAP_BRUSH_PROPERTIES1 {
                                extendModeX: D2D1_EXTEND_MODE_CLAMP,
                                extendModeY: D2D1_EXTEND_MODE_CLAMP,
                                interpolationMode: D2D1_INTERPOLATION_MODE_LINEAR,
                            };
                            let bbrush =
                                self.dc.CreateBitmapBrush(&bmp, Some(&b_props), None).ok()?;
                            Some((bmp, bbrush))
                        })
                    }
                };
                if let Some((bmp, bbrush)) = wrapped {
                    let new_slot = MotionDxgiSlot {
                        dxgi_tex_ptr: tex_ptr,
                        width: frame.width,
                        height: frame.height,
                        _bitmap: bmp,
                        brush: bbrush,
                        _dxgi_tex_keepalive: dxgi_tex.clone(),
                    };
                    if let Some(entry) = self.motion_textures.get_mut(&frame.key) {
                        // Prefer an empty slot first (for 4-slot ring warmup), else replace the oldest non-active slot.
                        let target_idx = if let Some(empty_idx) =
                            entry.dxgi_slots.iter().position(Option::is_none)
                        {
                            empty_idx
                        } else {
                            let mut cand = entry.dxgi_next_replace % MOTION_DXGI_SLOTS;
                            if entry.active_dxgi_slot == Some(cand) {
                                cand = (cand + 1) % MOTION_DXGI_SLOTS;
                            }
                            cand
                        };
                        entry.dxgi_slots[target_idx] = Some(new_slot);
                        entry.active_dxgi_slot = Some(target_idx);
                        entry.dxgi_next_replace = (target_idx + 1) % MOTION_DXGI_SLOTS;
                        entry.cpu_surface = None;
                        entry.cached_seq = frame.frame_seq;
                        entry.last_used_frame = touch_stamp;
                        entry.last_bgra_arc = None;
                        entry.last_bgra_ptr = 0;
                        entry.last_bgra_sample = 0;
                    } else {
                        self.evict_motion_textures_if_full(&frame.key);
                        self.motion_textures.insert(
                            frame.key.clone(),
                            MotionTextureEntry {
                                dxgi_slots: [Some(new_slot), None, None, None],
                                dxgi_next_replace: 1,
                                active_dxgi_slot: Some(0),
                                cpu_surface: None,
                                cached_seq: frame.frame_seq,
                                last_used_frame: touch_stamp,
                                last_bgra_arc: None,
                                last_bgra_ptr: 0,
                                last_bgra_sample: 0,
                            },
                        );
                    }
                    self.gpu_staging_dirty = true;
                    self.bump_stat(|st| st.motion_dxva_frames += 1);
                    used_dxva = true;
                }
            }
        }

        // 2. Target-resolution CPU fallback path (`CopyFromMemory` / initial `CreateBitmap` upload).
        if !used_dxva {
            let need_bytes = (frame.width as usize)
                .saturating_mul(frame.height as usize)
                .saturating_mul(4);
            if frame.bgra.len() < need_bytes {
                return false;
            }

            let need_recreate = self
                .motion_textures
                .get(&frame.key)
                .map(|entry| match entry.cpu_surface {
                    Some((_, _, w, h)) => w != frame.width || h != frame.height,
                    None => true,
                })
                .unwrap_or(true);

            if need_recreate {
                self.evict_motion_textures_if_full(&frame.key);
                unsafe {
                    let props = D2D1_BITMAP_PROPERTIES1 {
                        pixelFormat: D2D1_PIXEL_FORMAT {
                            format: DXGI_FORMAT_B8G8R8A8_UNORM,
                            alphaMode: D2D1_ALPHA_MODE_IGNORE,
                        },
                        dpiX: 96.0,
                        dpiY: 96.0,
                        bitmapOptions: D2D1_BITMAP_OPTIONS_NONE,
                        colorContext: std::mem::ManuallyDrop::new(None),
                    };
                    let Ok(bmp) = self.dc.CreateBitmap(
                        D2D_SIZE_U {
                            width: frame.width,
                            height: frame.height,
                        },
                        Some(frame.bgra.as_ptr() as *const c_void),
                        frame.width * 4,
                        &props,
                    ) else {
                        return false;
                    };
                    let b_props = D2D1_BITMAP_BRUSH_PROPERTIES1 {
                        extendModeX: D2D1_EXTEND_MODE_CLAMP,
                        extendModeY: D2D1_EXTEND_MODE_CLAMP,
                        interpolationMode: D2D1_INTERPOLATION_MODE_LINEAR,
                    };
                    let Ok(bbrush) = self.dc.CreateBitmapBrush(&bmp, Some(&b_props), None) else {
                        return false;
                    };
                    self.motion_textures.insert(
                        frame.key.clone(),
                        MotionTextureEntry {
                            dxgi_slots: [None, None, None, None],
                            dxgi_next_replace: 0,
                            active_dxgi_slot: None,
                            cpu_surface: Some((bmp, bbrush, frame.width, frame.height)),
                            cached_seq: frame.frame_seq,
                            last_used_frame: touch_stamp,
                            last_bgra_arc: Some(std::sync::Arc::clone(&frame.bgra)),
                            last_bgra_ptr: frame.bgra.as_ptr() as usize,
                            last_bgra_sample: 0,
                        },
                    );
                    self.gpu_staging_dirty = true;
                    self.bump_stat(|st| {
                        st.motion_copy_from_memory_bytes += need_bytes as u64;
                        st.motion_cpu_fallback_frames += 1;
                    });
                }
            } else if let Some(entry) = self.motion_textures.get_mut(&frame.key) {
                entry.last_used_frame = touch_stamp;
                entry.dxgi_slots = [None, None, None, None];
                entry.active_dxgi_slot = None;
                let bgra_changed = !entry
                    .last_bgra_arc
                    .as_ref()
                    .is_some_and(|prev| std::sync::Arc::ptr_eq(prev, &frame.bgra));
                if entry.cached_seq != frame.frame_seq || bgra_changed {
                    if let Some((ref bmp, _, _, _)) = entry.cpu_surface {
                        unsafe {
                            let dst_u = D2D_RECT_U {
                                left: 0,
                                top: 0,
                                right: frame.width,
                                bottom: frame.height,
                            };
                            let _ = bmp.CopyFromMemory(
                                Some(&dst_u),
                                frame.bgra.as_ptr() as *const c_void,
                                frame.width * 4,
                            );
                        }
                    }
                    entry.cached_seq = frame.frame_seq;
                    entry.last_bgra_arc = Some(std::sync::Arc::clone(&frame.bgra));
                    self.bump_stat(|st| {
                        st.motion_copy_from_memory_bytes += need_bytes as u64;
                        st.motion_cpu_fallback_frames += 1;
                    });
                }
            }
        }

        let Some(entry) = self.motion_textures.get(&frame.key) else {
            return false;
        };
        let Some((brush, fw, fh)) = entry
            .active_dxgi_slot
            .and_then(|idx| entry.dxgi_slots.get(idx).and_then(|s| s.as_ref()))
            .map(|s| (&s.brush, (s.width as f32).max(1.0), (s.height as f32).max(1.0)))
            .or_else(|| {
                entry
                    .cpu_surface
                    .as_ref()
                    .map(|(_, b, w, h)| (b, (*w as f32).max(1.0), (*h as f32).max(1.0)))
            })
        else {
            return false;
        };
        let scale = (rect.w / fw).max(rect.h / fh);
        let draw_w = fw * scale;
        let draw_h = fh * scale;
        let tx = rect.x + (rect.w - draw_w) * 0.5;
        let ty = rect.y + (rect.h - draw_h) * 0.5;

        unsafe {
            brush.SetOpacity(a);
            brush.SetTransform(&Matrix3x2 {
                M11: scale,
                M12: 0.0,
                M21: 0.0,
                M22: scale,
                M31: tx,
                M32: ty,
            });
            self.fill_continuous_rounded_rect_with_brush(rect, radius, brush);
        }
        self.draw_artwork_edge(rect, radius, a);
        true
    }

    /// Draws a zero-copy DXGI `ID3D11Texture2D` (BGRA8) video frame aspect-fit (letterboxed) inside
    /// `rect`, reusing `motion_textures`'s 4-slot ring `CreateBitmapFromDxgiSurface` cache.
    #[cfg(feature = "full-app")]
    #[allow(clippy::too_many_arguments)]
    pub fn draw_dxgi_video_frame(
        &mut self,
        cache_key: &str,
        width: u32,
        height: u32,
        frame_seq: u64,
        dxgi_tex: &ID3D11Texture2D,
        rect: RectF,
        radius: f32,
        opacity: f32,
    ) -> Option<RectF> {
        self.draw_dxgi_video_frame_ex(
            cache_key,
            width,
            height,
            frame_seq,
            dxgi_tex,
            rect,
            radius,
            opacity,
            false,
        )
    }

    /// Draws a zero-copy DXGI `ID3D11Texture2D` (BGRA8) video frame either aspect-fit (`cover = false`)
    /// or aspect-fill center-cropped edge-to-edge (`cover = true`, zero black bars, continuous squircle
    /// rounding with zero `PushLayer`).
    #[cfg(feature = "full-app")]
    #[allow(clippy::too_many_arguments)]
    pub fn draw_dxgi_video_frame_ex(
        &mut self,
        cache_key: &str,
        width: u32,
        height: u32,
        frame_seq: u64,
        dxgi_tex: &ID3D11Texture2D,
        rect: RectF,
        radius: f32,
        opacity: f32,
        cover: bool,
    ) -> Option<RectF> {
        let a = opacity.clamp(0.0, 1.0);
        if a <= 0.005 || rect.w <= 1.0 || rect.h <= 1.0 || width == 0 || height == 0 {
            return None;
        }
        self.motion_lru_clock = self.motion_lru_clock.wrapping_add(1);
        let touch_stamp = self.motion_lru_clock;
        let tex_ptr = dxgi_tex.as_raw() as usize;
        let cache_hit = if let Some(entry) = self.motion_textures.get_mut(cache_key) {
            let matched = entry.dxgi_slots.iter().position(|slot_opt| {
                slot_opt
                    .as_ref()
                    .is_some_and(|s| s.dxgi_tex_ptr == tex_ptr && s.width == width && s.height == height)
            });
            if let Some(idx) = matched {
                entry.active_dxgi_slot = Some(idx);
                if entry.dxgi_next_replace == idx {
                    entry.dxgi_next_replace = (idx + 1) % MOTION_DXGI_SLOTS;
                }
                entry.cached_seq = frame_seq;
                entry.last_used_frame = touch_stamp;
                true
            } else {
                false
            }
        } else {
            false
        };
        if !cache_hit {
            let (bmp, bbrush) = {
                let _d3d_lock = self.lock_d3d_render();
                unsafe {
                    let surface = dxgi_tex.cast::<IDXGISurface>().ok()?;
                    let make_props = |alpha_mode| D2D1_BITMAP_PROPERTIES1 {
                        pixelFormat: D2D1_PIXEL_FORMAT {
                            format: DXGI_FORMAT_B8G8R8A8_UNORM,
                            alphaMode: alpha_mode,
                        },
                        dpiX: 96.0,
                        dpiY: 96.0,
                        bitmapOptions: D2D1_BITMAP_OPTIONS_NONE,
                        colorContext: std::mem::ManuallyDrop::new(None),
                    };
                    let bmp = self
                        .dc
                        .CreateBitmapFromDxgiSurface(
                            &surface,
                            Some(&make_props(D2D1_ALPHA_MODE_IGNORE)),
                        )
                        .or_else(|_| {
                            self.dc.CreateBitmapFromDxgiSurface(
                                &surface,
                                Some(&make_props(D2D1_ALPHA_MODE_PREMULTIPLIED)),
                            )
                        })
                        .ok()?;
                    let b_props = D2D1_BITMAP_BRUSH_PROPERTIES1 {
                        extendModeX: D2D1_EXTEND_MODE_CLAMP,
                        extendModeY: D2D1_EXTEND_MODE_CLAMP,
                        interpolationMode: D2D1_INTERPOLATION_MODE_LINEAR,
                    };
                    let bbrush = self.dc.CreateBitmapBrush(&bmp, Some(&b_props), None).ok()?;
                    (bmp, bbrush)
                }
            };
            let new_slot = MotionDxgiSlot {
                dxgi_tex_ptr: tex_ptr,
                width,
                height,
                _bitmap: bmp,
                brush: bbrush,
                _dxgi_tex_keepalive: dxgi_tex.clone(),
            };
            if let Some(entry) = self.motion_textures.get_mut(cache_key) {
                let target_idx = if let Some(empty_idx) =
                    entry.dxgi_slots.iter().position(Option::is_none)
                {
                    empty_idx
                } else {
                    let mut cand = entry.dxgi_next_replace % MOTION_DXGI_SLOTS;
                    if entry.active_dxgi_slot == Some(cand) {
                        cand = (cand + 1) % MOTION_DXGI_SLOTS;
                    }
                    cand
                };
                entry.dxgi_slots[target_idx] = Some(new_slot);
                entry.active_dxgi_slot = Some(target_idx);
                entry.dxgi_next_replace = (target_idx + 1) % MOTION_DXGI_SLOTS;
                entry.cpu_surface = None;
                entry.cached_seq = frame_seq;
                entry.last_used_frame = touch_stamp;
                entry.last_bgra_arc = None;
                entry.last_bgra_ptr = 0;
                entry.last_bgra_sample = 0;
            } else {
                self.evict_motion_textures_if_full(cache_key);
                self.motion_textures.insert(
                    cache_key.to_string(),
                    MotionTextureEntry {
                        dxgi_slots: [Some(new_slot), None, None, None],
                        dxgi_next_replace: 1,
                        active_dxgi_slot: Some(0),
                        cpu_surface: None,
                        cached_seq: frame_seq,
                        last_used_frame: touch_stamp,
                        last_bgra_arc: None,
                        last_bgra_ptr: 0,
                        last_bgra_sample: 0,
                    },
                );
            }
            self.gpu_staging_dirty = true;
        }
        let entry = self.motion_textures.get(cache_key)?;
        let slot = entry.dxgi_slots.get(entry.active_dxgi_slot?)?.as_ref()?;
        let fw = (slot.width as f32).max(1.0);
        let fh = (slot.height as f32).max(1.0);
        let scale = if cover {
            (rect.w / fw).max(rect.h / fh)
        } else {
            (rect.w / fw).min(rect.h / fh)
        };
        let draw_w = fw * scale;
        let draw_h = fh * scale;
        let tx = rect.x + (rect.w - draw_w) * 0.5;
        let ty = rect.y + (rect.h - draw_h) * 0.5;
        let fill_rect = if cover {
            rect
        } else {
            RectF::new(tx, ty, draw_w, draw_h)
        };
        unsafe {
            slot.brush.SetOpacity(a);
            slot.brush.SetTransform(&Matrix3x2 {
                M11: scale,
                M12: 0.0,
                M21: 0.0,
                M22: scale,
                M31: tx,
                M32: ty,
            });
            if radius > 0.5 {
                self.fill_continuous_rounded_rect_with_brush(fill_rect, radius, &slot.brush);
            } else {
                let d2d_r = D2D_RECT_F {
                    left: fill_rect.x,
                    top: fill_rect.y,
                    right: fill_rect.right(),
                    bottom: fill_rect.bottom(),
                };
                self.dc.FillRectangle(&d2d_r, &slot.brush);
            }
        }
        Some(fill_rect)
    }

    #[cfg(feature = "full-app")]
    #[inline]
    fn bgra_quick_sample(bgra: &[u8]) -> u64 {
        let n = bgra.len();
        if n < 8 {
            return n as u64;
        }
        let a = u32::from_le_bytes([bgra[0], bgra[1], bgra[2], bgra[3]]) as u64;
        let mid = (n / 2) & !3;
        let b = u32::from_le_bytes([bgra[mid], bgra[mid + 1], bgra[mid + 2], bgra[mid + 3]]) as u64;
        a | (b << 32)
    }

    /// Uploads (or updates in-place via `CopyFromMemory`) a decoded BGRA8 video frame and draws it
    /// aspect-fit (letterboxed) inside `rect` using continuous-curvature squircle rounding (or crisp
    /// edges when `radius <= 0.0`). Returns the exact fitted video rectangle on screen.
    #[cfg(feature = "full-app")]
    #[allow(clippy::too_many_arguments)]
    pub fn draw_bgra_video_frame(
        &mut self,
        cache_key: &str,
        width: u32,
        height: u32,
        frame_seq: u64,
        bgra: &std::sync::Arc<Vec<u8>>,
        rect: RectF,
        radius: f32,
        opacity: f32,
    ) -> Option<RectF> {
        self.draw_bgra_video_frame_ex(
            cache_key,
            width,
            height,
            frame_seq,
            bgra.as_slice(),
            rect,
            radius,
            opacity,
            false,
        )
    }

    /// Uploads (or updates in-place via `CopyFromMemory`) a decoded BGRA8 video frame and draws it
    /// either aspect-fit (`cover = false`) or aspect-fill center-cropped (`cover = true`, zero black
    /// bars, continuous squircle rounding with zero `PushLayer`).
    #[cfg(feature = "full-app")]
    #[allow(clippy::too_many_arguments)]
    pub fn draw_bgra_video_frame_ex(
        &mut self,
        cache_key: &str,
        width: u32,
        height: u32,
        frame_seq: u64,
        bgra: &[u8],
        rect: RectF,
        radius: f32,
        opacity: f32,
        cover: bool,
    ) -> Option<RectF> {
        let a = opacity.clamp(0.0, 1.0);
        if a <= 0.005 || rect.w <= 1.0 || rect.h <= 1.0 || width == 0 || height == 0 {
            return None;
        }
        let need_bytes = (width as usize)
            .saturating_mul(height as usize)
            .saturating_mul(4);
        if bgra.len() < need_bytes {
            return None;
        }

        self.motion_lru_clock = self.motion_lru_clock.wrapping_add(1);
        let touch_stamp = self.motion_lru_clock;
        let bgra_ptr = bgra.as_ptr() as usize;
        let bgra_sample = Self::bgra_quick_sample(&bgra[..need_bytes]);

        let need_recreate = self
            .motion_textures
            .get(cache_key)
            .map(|entry| match entry.cpu_surface {
                Some((_, _, w, h)) => w != width || h != height,
                None => true,
            })
            .unwrap_or(true);

        if need_recreate {
            self.evict_motion_textures_if_full(cache_key);
            unsafe {
                let props = D2D1_BITMAP_PROPERTIES1 {
                    pixelFormat: D2D1_PIXEL_FORMAT {
                        format: DXGI_FORMAT_B8G8R8A8_UNORM,
                        alphaMode: D2D1_ALPHA_MODE_IGNORE,
                    },
                    dpiX: 96.0,
                    dpiY: 96.0,
                    bitmapOptions: D2D1_BITMAP_OPTIONS_NONE,
                    colorContext: std::mem::ManuallyDrop::new(None),
                };
                let Ok(bmp) = self.dc.CreateBitmap(
                    D2D_SIZE_U { width, height },
                    Some(bgra.as_ptr() as *const c_void),
                    width * 4,
                    &props,
                ) else {
                    return None;
                };
                let b_props = D2D1_BITMAP_BRUSH_PROPERTIES1 {
                    extendModeX: D2D1_EXTEND_MODE_CLAMP,
                    extendModeY: D2D1_EXTEND_MODE_CLAMP,
                    interpolationMode: D2D1_INTERPOLATION_MODE_LINEAR,
                };
                let Ok(bbrush) = self.dc.CreateBitmapBrush(&bmp, Some(&b_props), None) else {
                    return None;
                };
                self.motion_textures.insert(
                    cache_key.to_string(),
                    MotionTextureEntry {
                        dxgi_slots: [None, None, None, None],
                        dxgi_next_replace: 0,
                        active_dxgi_slot: None,
                        cpu_surface: Some((bmp, bbrush, width, height)),
                        cached_seq: frame_seq,
                        last_used_frame: touch_stamp,
                        last_bgra_arc: None,
                        last_bgra_ptr: bgra_ptr,
                        last_bgra_sample: bgra_sample,
                    },
                );
            }
        } else if let Some(entry) = self.motion_textures.get_mut(cache_key) {
            entry.last_used_frame = touch_stamp;
            entry.dxgi_slots = [None, None, None, None];
            entry.active_dxgi_slot = None;
            let bgra_changed =
                entry.last_bgra_ptr != bgra_ptr || entry.last_bgra_sample != bgra_sample;
            if entry.cached_seq != frame_seq || bgra_changed {
                if let Some((ref bmp, _, _, _)) = entry.cpu_surface {
                    unsafe {
                        let dst_u = D2D_RECT_U {
                            left: 0,
                            top: 0,
                            right: width,
                            bottom: height,
                        };
                        let _ = bmp.CopyFromMemory(
                            Some(&dst_u),
                            bgra.as_ptr() as *const c_void,
                            width * 4,
                        );
                    }
                }
                entry.cached_seq = frame_seq;
                entry.last_bgra_arc = None;
                entry.last_bgra_ptr = bgra_ptr;
                entry.last_bgra_sample = bgra_sample;
            }
        }

        let Some(entry) = self.motion_textures.get(cache_key) else {
            return None;
        };
        let Some((_, ref brush, fw_u, fh_u)) = entry.cpu_surface else {
            return None;
        };
        let fw = (fw_u as f32).max(1.0);
        let fh = (fh_u as f32).max(1.0);
        let scale = if cover {
            (rect.w / fw).max(rect.h / fh)
        } else {
            (rect.w / fw).min(rect.h / fh)
        };
        let draw_w = fw * scale;
        let draw_h = fh * scale;
        let tx = rect.x + (rect.w - draw_w) * 0.5;
        let ty = rect.y + (rect.h - draw_h) * 0.5;
        let fill_rect = if cover {
            rect
        } else {
            RectF::new(tx, ty, draw_w, draw_h)
        };

        unsafe {
            brush.SetOpacity(a);
            brush.SetTransform(&Matrix3x2 {
                M11: scale,
                M12: 0.0,
                M21: 0.0,
                M22: scale,
                M31: tx,
                M32: ty,
            });
            if radius > 0.5 {
                self.fill_continuous_rounded_rect_with_brush(fill_rect, radius, brush);
            } else {
                let d2d_r = D2D_RECT_F {
                    left: fill_rect.x,
                    top: fill_rect.y,
                    right: fill_rect.right(),
                    bottom: fill_rect.bottom(),
                };
                self.dc.FillRectangle(&d2d_r, brush);
            }
        }
        Some(fill_rect)
    }

    /// Immediately releases a cached BGRA video frame GPU bitmap to reclaim VRAM on stage close.
    #[cfg(feature = "full-app")]
    pub fn release_video_frame_texture(&mut self, cache_key: &str) {
        self.invalidate_motion_texture(cache_key);
        self.video_ambient_bmp = None;
        self.video_ambient_baked_bmp = None;
        self.video_ambient_mask_brush = None;
        self.video_ambient_last_seq = 0;
        self.video_ambient_last_bake = None;
        self.video_ambient_last_art_stem.clear();
        self.video_ambient_seeded = false;
        self.release_danmaku_sprite_cache();
    }

    /// Renders a subtle horizontal bottom Ambient Light strip hugging the bottom edge of `player_r`,
    /// dynamically sampling the bottom 18% of the active live video frame (both zero-copy DXGI and
    /// CPU BGRA) — or cover art while buffering — into a `96×16` smoothed GPU bitmap, pre-baking
    /// blur + wide shallow mask at 96 DPI into a `192×32` bitmap at <= 15 Hz, and compositing with
    /// a single `DrawBitmap` per frame (0 COM allocs, 0 `PushLayer`, 0 per-frame blur, HiDPI-invariant).
    #[cfg(feature = "full-app")]
    pub fn draw_video_bottom_ambient_glow(
        &mut self,
        cache_key: &str,
        artwork_key: Option<&str>,
        player_r: RectF,
        intensity: f32,
        reduce_motion: bool,
    ) {
        let strength = intensity.clamp(0.0, 1.0);
        if strength <= 0.01 || player_r.w < 40.0 || player_r.h < 40.0 {
            return;
        }
        // Resolve live video bitmap (DXGI or CPU) first, falling back to cover artwork via canonical stem.
        let (live_bmp_opt, src_seq) = if let Some(entry) = self.motion_textures.get(cache_key) {
            let bmp = entry
                .active_dxgi_slot
                .and_then(|idx| entry.dxgi_slots.get(idx).and_then(|s| s.as_ref()))
                .map(|s| s._bitmap.clone())
                .or_else(|| entry.cpu_surface.as_ref().map(|(b, _, _, _)| b.clone()));
            (bmp, entry.cached_seq)
        } else {
            (None, 0)
        };
        let is_live_video = live_bmp_opt.is_some();
        let art_stem = if is_live_video {
            ""
        } else {
            artwork_key
                .map(crate::viz_support::artwork_canonical_stem_ref)
                .unwrap_or("")
        };
        let src_bmp_opt = live_bmp_opt.or_else(|| {
            if art_stem.is_empty() {
                return None;
            }
            self.hero_cache
                .get(art_stem)
                .or_else(|| self.thumb_cache.get(art_stem))
                .map(|c| c.bitmap.clone())
        });

        let Some(src_bmp) = src_bmp_opt else {
            // Subtle palette-based fallback while neither video nor artwork has loaded yet.
            let pal = artwork_key
                .and_then(|k| self.get_artwork_palette(k))
                .unwrap_or([
                    Color::rgb(251, 114, 153),
                    Color::rgb(0, 174, 236),
                    Color::rgb(120, 90, 210),
                    Color::rgb(251, 114, 153),
                ]);
            let rx = player_r.w * 0.48;
            let ry = 22.0f32.min(player_r.h * 0.16).max(14.0);
            self.fill_radial_glow(
                player_r.x + player_r.w * 0.34,
                player_r.bottom() + 4.0,
                rx,
                ry,
                pal[0].with_alpha(0.11 * strength),
                pal[0].with_alpha(0.0),
            );
            self.fill_radial_glow(
                player_r.x + player_r.w * 0.68,
                player_r.bottom() + 4.0,
                rx,
                ry,
                pal[1].with_alpha(0.10 * strength),
                pal[1].with_alpha(0.0),
            );
            return;
        };

        const AMB_W: u32 = 96;
        const AMB_H: u32 = 16;
        const BAKED_W: u32 = 192;
        const BAKED_H: u32 = 32;
        unsafe {
            if self.video_ambient_bmp.is_none() {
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
                self.video_ambient_bmp = self
                    .dc
                    .CreateBitmap(D2D_SIZE_U { width: AMB_W, height: AMB_H }, None, 0, &props)
                    .ok();
                self.video_ambient_seeded = false;
            }
            if self.video_ambient_baked_bmp.is_none() {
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
                self.video_ambient_baked_bmp = self
                    .dc
                    .CreateBitmap(
                        D2D_SIZE_U {
                            width: BAKED_W,
                            height: BAKED_H,
                        },
                        None,
                        0,
                        &props,
                    )
                    .ok();
                self.video_ambient_seeded = false;
            }
            if self.video_ambient_mask_brush.is_none() {
                const MASK_STOPS: [(f32, f32); 5] = [
                    (0.00, 0.28),
                    (0.30, 0.22),
                    (0.62, 0.10),
                    (0.85, 0.025),
                    (1.00, 0.00),
                ];
                let stops: [D2D1_GRADIENT_STOP; 5] =
                    std::array::from_fn(|i| D2D1_GRADIENT_STOP {
                        position: MASK_STOPS[i].0,
                        color: D2D1_COLOR_F {
                            r: 1.0,
                            g: 1.0,
                            b: 1.0,
                            a: MASK_STOPS[i].1,
                        },
                    });
                self.video_ambient_mask_brush =
                    ID2D1RenderTarget::CreateGradientStopCollection(
                        &self.dc,
                        &stops,
                        D2D1_GAMMA_2_2,
                        D2D1_EXTEND_MODE_CLAMP,
                    )
                    .ok()
                    .and_then(|coll| {
                        let props = D2D1_RADIAL_GRADIENT_BRUSH_PROPERTIES {
                            center: pt2(96.0, 6.0),
                            gradientOriginOffset: pt2(0.0, 0.0),
                            radiusX: 98.0,
                            radiusY: 24.0,
                        };
                        self.dc.CreateRadialGradientBrush(&props, None, &coll).ok()
                    });
            }
            if self.video_ambient_blur_effect.is_none() {
                self.video_ambient_blur_effect =
                    self.dc.CreateEffect(&CLSID_D2D1GaussianBlur).ok();
                if let Some(ref eff) = self.video_ambient_blur_effect {
                    let bmode = (D2D1_BORDER_MODE_HARD.0 as u32).to_le_bytes();
                    let opt = (D2D1_GAUSSIANBLUR_OPTIMIZATION_SPEED.0 as u32).to_le_bytes();
                    let _ = eff.SetValue(
                        D2D1_GAUSSIANBLUR_PROP_BORDER_MODE.0 as u32,
                        D2D1_PROPERTY_TYPE_ENUM,
                        &bmode,
                    );
                    let _ = eff.SetValue(
                        D2D1_GAUSSIANBLUR_PROP_OPTIMIZATION.0 as u32,
                        D2D1_PROPERTY_TYPE_ENUM,
                        &opt,
                    );
                }
            }

            let (Some(amb_bmp), Some(baked_bmp), Some(mask_brush)) = (
                self.video_ambient_bmp.clone(),
                self.video_ambient_baked_bmp.clone(),
                self.video_ambient_mask_brush.clone(),
            ) else {
                return;
            };
            let now = std::time::Instant::now();
            let cadence_due = self
                .video_ambient_last_bake
                .is_none_or(|t| t.elapsed() >= std::time::Duration::from_millis(66));
            let art_changed =
                !is_live_video && art_stem != self.video_ambient_last_art_stem.as_str();
            let live_changed = is_live_video
                && (src_seq != self.video_ambient_last_seq
                    || !self.video_ambient_last_art_stem.is_empty());
            let need_bake =
                !self.video_ambient_seeded || art_changed || (cadence_due && live_changed);

            if need_bake {
                let sz = src_bmp.GetSize();
                if sz.width > 2.0 && sz.height > 2.0 {
                    let mut dpi_x = 96.0f32;
                    let mut dpi_y = 96.0f32;
                    self.dc.GetDpi(&mut dpi_x, &mut dpi_y);
                    let mut orig_xform = Matrix3x2::identity();
                    self.dc.GetTransform(&mut orig_xform);
                    self.suspend_dirty_clip();

                    if let Some(ref eff) = self.video_ambient_blur_effect {
                        eff.SetInput(0, None::<&ID2D1Image>, true);
                    }
                    self.dc.SetTarget(&amb_bmp);
                    self.dc.SetDpi(96.0, 96.0);
                    self.dc.SetTransform(&Matrix3x2::identity());
                    let blend_a = if !self.video_ambient_seeded || reduce_motion || art_changed {
                        self.dc.Clear(Some(&D2D1_COLOR_F {
                            r: 0.0,
                            g: 0.0,
                            b: 0.0,
                            a: 1.0,
                        }));
                        1.0f32
                    } else {
                        0.26f32
                    };
                    // Sample bottom 18% of the frame for a subtle edge-hugging horizontal ambient bar.
                    let src_rc = D2D_RECT_F {
                        left: 0.0,
                        top: sz.height * 0.82,
                        right: sz.width,
                        bottom: sz.height,
                    };
                    let amb_rc = D2D_RECT_F {
                        left: 0.0,
                        top: 0.0,
                        right: AMB_W as f32,
                        bottom: AMB_H as f32,
                    };
                    self.dc.DrawBitmap(
                        &src_bmp,
                        Some(&amb_rc),
                        blend_a,
                        D2D1_INTERPOLATION_MODE_LINEAR,
                        Some(&src_rc),
                        None,
                    );
                    self.flush_dc();

                    // Pre-bake blurred + shallow wide masked 192×32 ambient strip strictly at 96.0 DPI!
                    self.dc.SetTarget(&baked_bmp);
                    self.dc.SetDpi(96.0, 96.0);
                    self.dc.SetTransform(&Matrix3x2::identity());
                    self.dc.Clear(Some(&D2D1_COLOR_F {
                        r: 0.0,
                        g: 0.0,
                        b: 0.0,
                        a: 0.0,
                    }));
                    let baked_rc = D2D_RECT_F {
                        left: 0.0,
                        top: 0.0,
                        right: BAKED_W as f32,
                        bottom: BAKED_H as f32,
                    };
                    let mask_brush_base: ID2D1Brush = mask_brush.into();
                    let layer_params = D2D1_LAYER_PARAMETERS1 {
                        contentBounds: baked_rc,
                        geometricMask: std::mem::ManuallyDrop::new(None),
                        maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
                        maskTransform: Matrix3x2::identity(),
                        opacity: 1.0,
                        opacityBrush: std::mem::ManuallyDrop::new(Some(mask_brush_base)),
                        layerOptions: D2D1_LAYER_OPTIONS1_NONE,
                    };
                    self.dc.PushLayer(&layer_params, None);
                    let scale_2x = Matrix3x2 {
                        M11: (BAKED_W as f32) / (AMB_W as f32),
                        M12: 0.0,
                        M21: 0.0,
                        M22: (BAKED_H as f32) / (AMB_H as f32),
                        M31: 0.0,
                        M32: 0.0,
                    };
                    self.dc.SetTransform(&scale_2x);
                    if let Some(ref eff) = self.video_ambient_blur_effect {
                        eff.SetInput(0, &amb_bmp, true);
                        let sigma = 3.5f32.to_le_bytes();
                        let _ = eff.SetValue(
                            D2D1_GAUSSIANBLUR_PROP_STANDARD_DEVIATION.0 as u32,
                            D2D1_PROPERTY_TYPE_FLOAT,
                            &sigma,
                        );
                        if let Ok(blurred_img) = eff.GetOutput() {
                            self.dc.DrawImage(
                                &blurred_img,
                                Some(&pt2(0.0, 0.0)),
                                Some(&amb_rc),
                                D2D1_INTERPOLATION_MODE_LINEAR,
                                D2D1_COMPOSITE_MODE_SOURCE_OVER,
                            );
                        }
                    } else {
                        self.dc.DrawBitmap(
                            &amb_bmp,
                            Some(&amb_rc),
                            1.0,
                            D2D1_INTERPOLATION_MODE_LINEAR,
                            None,
                            None,
                        );
                    }
                    self.dc.SetTransform(&Matrix3x2::identity());
                    self.dc.PopLayer();
                    let _ = std::mem::ManuallyDrop::into_inner(layer_params.opacityBrush);
                    self.flush_dc();
                    if let Some(ref eff) = self.video_ambient_blur_effect {
                        eff.SetInput(0, None::<&ID2D1Image>, true);
                    }

                    if let Some(main_tgt) = self.active_draw_target() {
                        self.dc.SetTarget(main_tgt);
                    }
                    self.dc.SetDpi(dpi_x, dpi_y);
                    self.dc.SetTransform(&Matrix3x2::identity());
                    self.resume_dirty_clip();
                    self.dc.SetDpi(dpi_x, dpi_y);
                    self.dc.SetTransform(&orig_xform);

                    self.video_ambient_seeded = true;
                    if is_live_video {
                        self.video_ambient_last_seq = src_seq;
                        self.video_ambient_last_art_stem.clear();
                    } else {
                        self.video_ambient_last_seq = 0;
                        self.video_ambient_last_art_stem.clear();
                        self.video_ambient_last_art_stem.push_str(art_stem);
                    }
                    self.video_ambient_last_bake = Some(now);
                }
            }

            if !self.video_ambient_seeded {
                return;
            }
            let bleed_x = (player_r.w * 0.03).clamp(10.0, 26.0);
            let bleed_top = 8.0f32;
            let bleed_bot = (player_r.h * 0.075).clamp(20.0, 34.0);
            let glow_r = RectF::new(
                player_r.x - bleed_x,
                player_r.bottom() - bleed_top,
                player_r.w + bleed_x * 2.0,
                bleed_top + bleed_bot,
            );
            self.dc.DrawBitmap(
                &baked_bmp,
                Some(&to_d2d_rect(glow_r)),
                strength,
                D2D1_INTERPOLATION_MODE_LINEAR,
                None,
                None,
            );
        }
    }

    /// Real-time audio-reactive vertical equalizer bars (unified 5-bar symmetric style)
    /// for playing track covers and left sidebar `可视化` icon. Settles cleanly when silent/paused!
    pub fn draw_live_equalizer_bars(
        &self,
        rect: RectF,
        color: Color,
        levels: &[f32],
        symmetric_waveform: bool,
    ) {
        let n = levels.len();
        if n == 0
            || rect.w <= 2.0
            || rect.h <= 2.0
            || self.live.defer_bars(rect, color, symmetric_waveform)
        {
            return;
        }
        let cx = rect.center_x();
        let cy = rect.center_y();
        let s = rect.w.min(rect.h) * 0.5;
        let sw = (s * if n <= 4 { 0.28 } else { 0.21 }).clamp(1.5, 2.7);
        let span = s * if n <= 4 { 1.32 } else { 1.38 };
        let x0 = cx - span * 0.5;
        let step = if n > 1 { span / ((n - 1) as f32) } else { 0.0 };

        for (i, &lvl) in levels.iter().enumerate() {
            let bx = x0 + (i as f32) * step;
            let v = lvl.clamp(0.14, 1.0);
            if symmetric_waveform {
                // Sidebar `可视化` waveform glyph: symmetric around vertical center
                let hh = (s * 0.84 * v).max(1.1);
                self.draw_line(bx, cy - hh, bx, cy + hh, color, sw);
            } else {
                // Track cover playing indicator: anchored at bottom baseline, bouncing upward!
                let base_y = cy + s * 0.72;
                let bar_h = (s * 1.44 * v).max(2.2);
                self.draw_line(bx, base_y, bx, base_y - bar_h, color, sw);
            }
        }
    }

    // ========================================================================
    // Crisp Apple SF-Symbol-Inspired Vector Icon Primitives
    // ========================================================================

    /// Smoothly rotates a crisp disclosure chevron between right-pointing (`open_t = 0.0`)
    /// and down-pointing (`open_t = 1.0`) with zero COM geometry allocations!
    pub fn draw_chevron_morph(&self, rect: RectF, open_t: f32, color: Color) {
        let s = rect.w.min(rect.h) * 0.5;
        if s <= 0.1 {
            return;
        }
        let (cx, cy) = (rect.center_x(), rect.center_y());
        let (sa, ca) = (open_t.clamp(0.0, 1.0) * (PI * 0.5)).sin_cos();
        unsafe {
            let mut saved = Matrix3x2::identity();
            self.dc.GetTransform(&mut saved);
            // Quarter turn around the icon centre, then whatever transform is active.
            let (tx, ty) = (cx - cx * ca + cy * sa, cy - cx * sa - cy * ca);
            self.dc.SetTransform(&Matrix3x2 {
                M11: ca * saved.M11 + sa * saved.M21,
                M12: ca * saved.M12 + sa * saved.M22,
                M21: -sa * saved.M11 + ca * saved.M21,
                M22: -sa * saved.M12 + ca * saved.M22,
                M31: tx * saved.M11 + ty * saved.M21 + saved.M31,
                M32: tx * saved.M12 + ty * saved.M22 + saved.M32,
            });
            self.stroke_cached_icon_geom(
                IconGeomKind::ArtStroke(SfIcon::ChevronRight),
                cx,
                cy,
                s * 0.86,
                color,
                (s * 0.175).clamp(1.3, 2.0),
            );
            self.dc.SetTransform(&saved);
        }
    }

    pub fn draw_icon(&self, icon: SfIcon, rect: RectF, color: Color) {
        // Subtle 1px optical drop shadow behind bright glyphs over crystal-clear Liquid Glass
        // keeps icons sharp even over pure white album covers without muddying the glass!
        if color.a > 0.45
            && (color.r + color.g + color.b) > 1.75
            && self.is_point_on_live_glass(rect.center_x(), rect.center_y())
        {
            self.draw_icon_geom(
                icon,
                RectF::new(rect.x, rect.y + 1.0, rect.w, rect.h),
                Color::rgba(0, 0, 0, 0.45 * color.a),
            );
        }
        self.draw_icon_geom(icon, rect, color);
    }

    pub(in crate::d2d_renderer) fn build_icon_geom(&self, kind: IconGeomKind) -> Option<ID2D1PathGeometry> {
        unsafe {
            let geom = self.d2d_factory.CreatePathGeometry().ok()?;
            let sink = geom.Open().ok()?;
            let add_poly = |pts: &[(f32, f32)], filled: bool, closed: bool| {
                if pts.len() < 2 {
                    return;
                }
                sink.BeginFigure(
                    pt2(pts[0].0, pts[0].1),
                    if filled {
                        D2D1_FIGURE_BEGIN_FILLED
                    } else {
                        D2D1_FIGURE_BEGIN_HOLLOW
                    },
                );
                for &(x, y) in &pts[1..] {
                    sink.AddLine(pt2(x, y));
                }
                sink.EndFigure(if closed {
                    D2D1_FIGURE_END_CLOSED
                } else {
                    D2D1_FIGURE_END_OPEN
                });
            };

            match kind {
                IconGeomKind::ArtStroke(icon) | IconGeomKind::ArtFill(icon) => {
                    let art = icon_art::icon_art(icon)?;
                    let filled = matches!(kind, IconGeomKind::ArtFill(_));
                    let (data, begin) = if filled {
                        (art.fill, D2D1_FIGURE_BEGIN_FILLED)
                    } else {
                        (art.stroke, D2D1_FIGURE_BEGIN_HOLLOW)
                    };
                    sink.SetFillMode(D2D1_FILL_MODE_WINDING);
                    let mut open = false;
                    icon_art::walk_path(data, |op| match op {
                        icon_art::PathOp::Move(x, y) => {
                            if open {
                                sink.EndFigure(D2D1_FIGURE_END_OPEN);
                            }
                            sink.BeginFigure(pt2(x, y), begin);
                            open = true;
                        }
                        icon_art::PathOp::Line(x, y) => sink.AddLine(pt2(x, y)),
                        icon_art::PathOp::Cubic([x1, y1, x2, y2, x, y]) => {
                            sink.AddBezier(&D2D1_BEZIER_SEGMENT {
                                point1: pt2(x1, y1),
                                point2: pt2(x2, y2),
                                point3: pt2(x, y),
                            });
                        }
                        icon_art::PathOp::Close => {
                            sink.EndFigure(D2D1_FIGURE_END_CLOSED);
                            open = false;
                        }
                    });
                    if open {
                        sink.EndFigure(D2D1_FIGURE_END_OPEN);
                    }
                }
                IconGeomKind::RadioArcs => {
                    for r in [0.46f32, 0.78f32] {
                        for side in [-1.0f32, 1.0f32] {
                            let mut pts = [(0.0f32, 0.0f32); 9];
                            for (k, slot) in pts.iter_mut().enumerate() {
                                let ang = -0.68 + (k as f32 / 8.0) * 1.36;
                                let a = if side < 0.0 { PI - ang } else { ang };
                                *slot = (r * a.cos(), r * a.sin());
                            }
                            add_poly(&pts, false, false);
                        }
                    }
                }
                IconGeomKind::PersonShoulders => {
                    let mut pts = [(0.0f32, 0.0f32); 7];
                    for (k, slot) in pts.iter_mut().enumerate() {
                        let a = PI + (k as f32 / 6.0) * PI;
                        *slot = (0.42 * a.cos(), 0.54 + 0.34 * a.sin());
                    }
                    add_poly(&pts, false, false);
                }
                IconGeomKind::TranslateStrokes => {
                    add_poly(&[(-0.36, -0.74), (-0.36, -0.56)], false, false);
                    add_poly(&[(-0.72, -0.50), (0.02, -0.50)], false, false);
                    add_poly(&[(-0.14, -0.48), (-0.34, -0.14), (-0.68, 0.10)], false, false);
                    add_poly(&[(-0.54, -0.38), (-0.32, -0.12), (-0.06, 0.06)], false, false);
                    add_poly(&[(0.02, 0.70), (0.36, -0.08), (0.70, 0.70)], false, false);
                    add_poly(&[(0.15, 0.42), (0.57, 0.42)], false, false);
                }
                IconGeomKind::SpeakerBodyFill => {
                    add_poly(&player_glyphs::SPEAKER_BODY, true, true);
                }
                IconGeomKind::SpeakerCutFill => {
                    for above in [true, false] {
                        add_poly(&player_glyphs::speaker_beside_slash(above), true, true);
                    }
                }
                IconGeomKind::HeadphonesBand => {
                    let mut pts = [(-0.62f32, 0.16f32); 15];
                    for (k, slot) in pts[1..14].iter_mut().enumerate() {
                        let a = PI + (k as f32 / 12.0) * PI;
                        *slot = (0.62 * a.cos(), -0.02 + 0.62 * a.sin());
                    }
                    pts[14] = (0.62, 0.16);
                    add_poly(&pts, false, false);
                }
                IconGeomKind::SkipArrow(forward) => {
                    add_poly(&player_glyphs::skip_arrow(forward), true, true);
                }
                IconGeomKind::SpeakerWaveStroke => {
                    let mut pts = [(0.0f32, 0.0f32); 7];
                    for (k, slot) in pts.iter_mut().enumerate() {
                        let a = -0.65 + (k as f32 / 6.0) * 1.30;
                        *slot = (0.16 + 0.42 * a.cos(), 0.42 * a.sin());
                    }
                    add_poly(&pts, false, false);
                }
                IconGeomKind::NetEaseSwirl => {
                    // Signature NetEase Cloud Music treble-clef / vinyl swirl centered inside circular badge
                    let mut pts = Vec::with_capacity(28);
                    // Outer C-spiral around bottom/left/right
                    for i in 0..=16 {
                        let a = -0.32 * PI + (i as f32 / 16.0) * (1.42 * PI);
                        pts.push((0.50 * a.cos(), 0.08 + 0.48 * a.sin()));
                    }
                    // Sweep up into treble stem + top hook
                    pts.push((0.12, -0.56));
                    pts.push((0.36, -0.44));
                    pts.push((0.16, -0.18));
                    pts.push((0.02, 0.14));
                    pts.push((-0.14, 0.24));
                    pts.push((-0.24, 0.08));
                    pts.push((-0.10, -0.06));
                    add_poly(&pts, false, false);
                }
                IconGeomKind::ListenTogetherPeople => {
                    // Foreground person rounded shoulder arch closed cleanly across the bottom
                    // (centered at x = +0.11, matching foreground head circle at (+0.11, -0.36), r = 0.30)
                    sink.BeginFigure(pt2(-0.53, 0.66), D2D1_FIGURE_BEGIN_HOLLOW);
                    sink.AddLine(pt2(-0.53, 0.44));
                    sink.AddBezier(&D2D1_BEZIER_SEGMENT {
                        point1: pt2(-0.53, 0.08),
                        point2: pt2(-0.26, -0.05),
                        point3: pt2(0.11, -0.05),
                    });
                    sink.AddBezier(&D2D1_BEZIER_SEGMENT {
                        point1: pt2(0.48, -0.05),
                        point2: pt2(0.75, 0.08),
                        point3: pt2(0.75, 0.44),
                    });
                    sink.AddLine(pt2(0.75, 0.66));
                    sink.EndFigure(D2D1_FIGURE_END_CLOSED);

                    // Background (left-rear) person: continuous open head C-arc -> neck pinch -> curved left shoulder
                    let bh_cx = -0.29f32;
                    let bh_cy = -0.36f32;
                    let bh_r = 0.265f32;
                    let a_start = -0.58 * PI;
                    let a_end = -1.42 * PI; // sweeps counter-clockwise through -PI (leftmost) to +0.58*PI
                    let steps = 14usize;
                    let p0 = (bh_cx + bh_r * a_start.cos(), bh_cy + bh_r * a_start.sin());
                    sink.BeginFigure(pt2(p0.0, p0.1), D2D1_FIGURE_BEGIN_HOLLOW);
                    for k in 1..=steps {
                        let a = a_start + (k as f32 / steps as f32) * (a_end - a_start);
                        sink.AddLine(pt2(bh_cx + bh_r * a.cos(), bh_cy + bh_r * a.sin()));
                    }
                    // Smooth left shoulder arc descending from the neck pinch, stopping slightly above front baseline
                    sink.AddBezier(&D2D1_BEZIER_SEGMENT {
                        point1: pt2(-0.64, -0.09),
                        point2: pt2(-0.80, 0.05),
                        point3: pt2(-0.80, 0.25),
                    });
                    sink.AddLine(pt2(-0.80, 0.48));
                    sink.EndFigure(D2D1_FIGURE_END_OPEN);
                }
                IconGeomKind::HeartOutline => {
                    // Clean SF Symbols-style symmetric heart outline
                    sink.BeginFigure(pt2(0.0, -0.34), D2D1_FIGURE_BEGIN_HOLLOW);
                    sink.AddBezier(&D2D1_BEZIER_SEGMENT {
                        point1: pt2(0.16, -0.76),
                        point2: pt2(0.74, -0.72),
                        point3: pt2(0.74, -0.18),
                    });
                    sink.AddBezier(&D2D1_BEZIER_SEGMENT {
                        point1: pt2(0.74, 0.26),
                        point2: pt2(0.32, 0.50),
                        point3: pt2(0.0, 0.68),
                    });
                    sink.AddBezier(&D2D1_BEZIER_SEGMENT {
                        point1: pt2(-0.32, 0.50),
                        point2: pt2(-0.74, 0.26),
                        point3: pt2(-0.74, -0.18),
                    });
                    sink.AddBezier(&D2D1_BEZIER_SEGMENT {
                        point1: pt2(-0.74, -0.72),
                        point2: pt2(-0.16, -0.76),
                        point3: pt2(0.0, -0.34),
                    });
                    sink.EndFigure(D2D1_FIGURE_END_CLOSED);
                }
                IconGeomKind::HeartFill => {
                    sink.BeginFigure(pt2(0.0, -0.34), D2D1_FIGURE_BEGIN_FILLED);
                    sink.AddBezier(&D2D1_BEZIER_SEGMENT {
                        point1: pt2(0.16, -0.76),
                        point2: pt2(0.74, -0.72),
                        point3: pt2(0.74, -0.18),
                    });
                    sink.AddBezier(&D2D1_BEZIER_SEGMENT {
                        point1: pt2(0.74, 0.26),
                        point2: pt2(0.32, 0.50),
                        point3: pt2(0.0, 0.68),
                    });
                    sink.AddBezier(&D2D1_BEZIER_SEGMENT {
                        point1: pt2(-0.32, 0.50),
                        point2: pt2(-0.74, 0.26),
                        point3: pt2(-0.74, -0.18),
                    });
                    sink.AddBezier(&D2D1_BEZIER_SEGMENT {
                        point1: pt2(-0.74, -0.72),
                        point2: pt2(-0.16, -0.76),
                        point3: pt2(0.0, -0.34),
                    });
                    sink.EndFigure(D2D1_FIGURE_END_CLOSED);
                }
                IconGeomKind::HeartbeatPulse => {
                    // Crisp inner ECG pulse waveform centered inside HeartOutline
                    add_poly(
                        &[
                            (-0.44, 0.02),
                            (-0.21, 0.02),
                            (-0.08, -0.22),
                            (0.08, 0.26),
                            (0.21, 0.02),
                            (0.44, 0.02),
                        ],
                        false,
                        false,
                    );
                }
                IconGeomKind::MusicNoteFill => {
                    // Single closed, non-self-intersecting beamed double eighth-note silhouette
                    // centered in `[-0.60, +0.60] x [-0.69, +0.69]` so translucent placeholder
                    // covers rasterize with uniform alpha and zero stem/notehead overlap.
                    sink.BeginFigure(pt2(-0.245, 0.3085), D2D1_FIGURE_BEGIN_FILLED);
                    // Left stem outer edge up to rounded top-left beam corner
                    sink.AddLine(pt2(-0.245, -0.45));
                    sink.AddBezier(&D2D1_BEZIER_SEGMENT {
                        point1: pt2(-0.245, -0.495),
                        point2: pt2(-0.228, -0.515),
                        point3: pt2(-0.195, -0.521),
                    });
                    // Top slanted beam up to rounded top-right beam corner
                    sink.AddLine(pt2(0.550, -0.680));
                    sink.AddBezier(&D2D1_BEZIER_SEGMENT {
                        point1: pt2(0.585, -0.687),
                        point2: pt2(0.600, -0.668),
                        point3: pt2(0.600, -0.630),
                    });
                    // Right stem outer edge straight down to right notehead rightmost tangent
                    sink.AddLine(pt2(0.600, 0.35));
                    // Right elliptical notehead clockwise (`cx=+0.35, cy=+0.35, rx=0.25, ry=0.20`)
                    sink.AddBezier(&D2D1_BEZIER_SEGMENT {
                        point1: pt2(0.600, 0.460),
                        point2: pt2(0.488, 0.550),
                        point3: pt2(0.350, 0.550),
                    });
                    sink.AddBezier(&D2D1_BEZIER_SEGMENT {
                        point1: pt2(0.212, 0.550),
                        point2: pt2(0.100, 0.460),
                        point3: pt2(0.100, 0.350),
                    });
                    sink.AddBezier(&D2D1_BEZIER_SEGMENT {
                        point1: pt2(0.100, 0.240),
                        point2: pt2(0.212, 0.150),
                        point3: pt2(0.350, 0.150),
                    });
                    sink.AddBezier(&D2D1_BEZIER_SEGMENT {
                        point1: pt2(0.390, 0.150),
                        point2: pt2(0.428, 0.156),
                        point3: pt2(0.455, 0.1685),
                    });
                    // Right stem inner edge up to underside of beam
                    sink.AddLine(pt2(0.455, -0.439));
                    // Underside of beam left to left stem inner edge
                    sink.AddLine(pt2(-0.100, -0.321));
                    // Left stem inner edge straight down to left notehead rightmost tangent
                    sink.AddLine(pt2(-0.100, 0.49));
                    // Left elliptical notehead clockwise (`cx=-0.35, cy=+0.49, rx=0.25, ry=0.20`)
                    sink.AddBezier(&D2D1_BEZIER_SEGMENT {
                        point1: pt2(-0.100, 0.600),
                        point2: pt2(-0.212, 0.690),
                        point3: pt2(-0.350, 0.690),
                    });
                    sink.AddBezier(&D2D1_BEZIER_SEGMENT {
                        point1: pt2(-0.488, 0.690),
                        point2: pt2(-0.600, 0.600),
                        point3: pt2(-0.600, 0.490),
                    });
                    sink.AddBezier(&D2D1_BEZIER_SEGMENT {
                        point1: pt2(-0.600, 0.380),
                        point2: pt2(-0.488, 0.290),
                        point3: pt2(-0.350, 0.290),
                    });
                    sink.AddBezier(&D2D1_BEZIER_SEGMENT {
                        point1: pt2(-0.310, 0.290),
                        point2: pt2(-0.272, 0.296),
                        point3: pt2(-0.245, 0.3085),
                    });
                    sink.EndFigure(D2D1_FIGURE_END_CLOSED);
                }
                IconGeomKind::FullscreenEnter => {
                    // Opposing outward diagonal arrows (Apple SF Symbol `arrow.down.left.and.arrow.up.right`)
                    add_poly(&[(0.14, -0.56), (0.56, -0.56), (0.56, -0.14)], false, false);
                    add_poly(&[(0.12, -0.12), (0.54, -0.54)], false, false);
                    add_poly(&[(-0.14, 0.56), (-0.56, 0.56), (-0.56, 0.14)], false, false);
                    add_poly(&[(-0.12, 0.12), (-0.54, 0.54)], false, false);
                }
                IconGeomKind::FullscreenExit => {
                    // Opposing inward diagonal arrows (Apple SF Symbol `arrow.up.right.and.arrow.down.left`)
                    add_poly(&[(0.52, -0.14), (0.14, -0.14), (0.14, -0.52)], false, false);
                    add_poly(&[(0.60, -0.60), (0.16, -0.16)], false, false);
                    add_poly(&[(-0.52, 0.14), (-0.14, 0.14), (-0.14, 0.52)], false, false);
                    add_poly(&[(-0.60, 0.60), (-0.16, 0.16)], false, false);
                }
                IconGeomKind::HiResWaveMark => {
                    // 3 parallel calligraphic sine-wave ribbons matching the reference Hi-Res mark:
                    // wide graceful arches (`width : height ~= 1.46 : 1`), thin rising outer legs,
                    // bold sweeping ~55° descending S-ribbons, `WINDING` fill for crisp crossings.
                    sink.SetFillMode(D2D1_FILL_MODE_WINDING);
                    const SAMPLES: usize = 32;
                    for ox in [-0.38f32, 0.0f32, 0.38f32] {
                        let mut outer = [(0.0f32, 0.0f32); SAMPLES + 1];
                        let mut inner = [(0.0f32, 0.0f32); SAMPLES + 1];
                        let eval = |u: f32| -> (f32, f32, f32, f32, f32) {
                            let phase = 2.0 * PI * u;
                            let cx = -0.82 + 1.64 * u + ox;
                            let cy = -0.80 * phase.sin();
                            let tx = 1.64;
                            let ty = -0.80 * 2.0 * PI * phase.cos();
                            let inv_len = 1.0 / (tx * tx + ty * ty).sqrt().max(1e-4);
                            let nx = -ty * inv_len;
                            let ny = tx * inv_len;
                            let bell = (PI * u).sin().clamp(0.0, 1.0).powf(1.30);
                            let hw = 0.028 + 0.076 * bell;
                            (cx, cy, nx, ny, hw)
                        };
                        for k in 0..=SAMPLES {
                            let u = k as f32 / SAMPLES as f32;
                            let (cx, cy, nx, ny, hw) = eval(u);
                            outer[k] = (cx + nx * hw, cy + ny * hw);
                            inner[k] = (cx - nx * hw, cy - ny * hw);
                        }
                        let mut ribbon = Vec::with_capacity((SAMPLES + 1) * 2 + 4);
                        ribbon.extend_from_slice(&outer);
                        let (rx, ry, _, _, rhw) = eval(1.0);
                        ribbon.push((rx + rhw * 0.50, ry - rhw * 0.72));
                        for k in (0..=SAMPLES).rev() {
                            ribbon.push(inner[k]);
                        }
                        let (lx, ly, _, _, lhw) = eval(0.0);
                        ribbon.push((lx - lhw * 0.50, ly + lhw * 0.72));
                        add_poly(&ribbon, true, true);
                    }
                }
                IconGeomKind::MoonCrescent => {
                    // Clean outlined crescent moon opening toward top-right (matches Reference Image 1)
                    let r = 0.72f32;
                    let a_start = -0.54 * PI;
                    let a_end = -1.94 * PI;
                    let steps = 18usize;
                    let p0 = (r * a_start.cos(), r * a_start.sin());
                    sink.BeginFigure(pt2(p0.0, p0.1), D2D1_FIGURE_BEGIN_HOLLOW);
                    for k in 1..=steps {
                        let a = a_start + (k as f32 / steps as f32) * (a_end - a_start);
                        sink.AddLine(pt2(r * a.cos(), r * a.sin()));
                    }
                    sink.AddBezier(&D2D1_BEZIER_SEGMENT {
                        point1: pt2(0.14, 0.28),
                        point2: pt2(-0.24, -0.10),
                        point3: pt2(p0.0, p0.1),
                    });
                    sink.EndFigure(D2D1_FIGURE_END_CLOSED);
                }
                IconGeomKind::SparklesOutlineStar => {
                    // Hollow 4-point rounded sparkle star + top-right '+' glint (matches Reference Image 1)
                    let cx0 = -0.06f32;
                    let cy0 = 0.06f32;
                    sink.BeginFigure(pt2(cx0, -0.66), D2D1_FIGURE_BEGIN_HOLLOW);
                    sink.AddBezier(&D2D1_BEZIER_SEGMENT {
                        point1: pt2(cx0 + 0.08, -0.14),
                        point2: pt2(cx0 + 0.14, cy0 - 0.08),
                        point3: pt2(0.58, cy0),
                    });
                    sink.AddBezier(&D2D1_BEZIER_SEGMENT {
                        point1: pt2(cx0 + 0.14, cy0 + 0.08),
                        point2: pt2(cx0 + 0.08, 0.24),
                        point3: pt2(cx0, 0.74),
                    });
                    sink.AddBezier(&D2D1_BEZIER_SEGMENT {
                        point1: pt2(cx0 - 0.08, 0.24),
                        point2: pt2(cx0 - 0.14, cy0 + 0.08),
                        point3: pt2(-0.70, cy0),
                    });
                    sink.AddBezier(&D2D1_BEZIER_SEGMENT {
                        point1: pt2(cx0 - 0.14, cy0 - 0.08),
                        point2: pt2(cx0 - 0.08, -0.14),
                        point3: pt2(cx0, -0.66),
                    });
                    sink.EndFigure(D2D1_FIGURE_END_CLOSED);
                    // Small top-right '+' glint
                    add_poly(&[(0.54, -0.72), (0.54, -0.36)], false, false);
                    add_poly(&[(0.36, -0.54), (0.72, -0.54)], false, false);
                }
                IconGeomKind::LayersStrokes => {
                    // 3 stacked frosted planes
                    add_poly(
                        &[(0.0, -0.68), (0.72, -0.32), (0.0, 0.04), (-0.72, -0.32)],
                        false,
                        true,
                    );
                    add_poly(&[(-0.72, 0.04), (0.0, 0.38), (0.72, 0.04)], false, false);
                    add_poly(&[(-0.72, 0.36), (0.0, 0.70), (0.72, 0.36)], false, false);
                }
                IconGeomKind::SpotifyWaves => {
                    // Three stacked arcs of the Spotify mark, slightly tilted and rounded.
                    for (sx, sy, c1x, c1y, c2x, c2y, ex, ey) in [
                        (-0.62f32, -0.24f32, -0.18f32, -0.46f32, 0.28f32, -0.44f32, 0.68f32, -0.20f32),
                        (-0.52, 0.08, -0.14, -0.10, 0.24, -0.06, 0.56, 0.14),
                        (-0.40, 0.40, -0.10, 0.28, 0.16, 0.30, 0.42, 0.46),
                    ] {
                        sink.BeginFigure(pt2(sx, sy), D2D1_FIGURE_BEGIN_HOLLOW);
                        sink.AddBezier(&D2D1_BEZIER_SEGMENT {
                            point1: pt2(c1x, c1y),
                            point2: pt2(c2x, c2y),
                            point3: pt2(ex, ey),
                        });
                        sink.EndFigure(D2D1_FIGURE_END_OPEN);
                    }
                }
                IconGeomKind::QqMusicNote => {
                    // Curved flag at the top of the QQ Music eighth note.
                    sink.BeginFigure(pt2(0.06, -0.74), D2D1_FIGURE_BEGIN_HOLLOW);
                    sink.AddBezier(&D2D1_BEZIER_SEGMENT {
                        point1: pt2(0.18, -0.50),
                        point2: pt2(0.40, -0.44),
                        point3: pt2(0.45, -0.10),
                    });
                    sink.EndFigure(D2D1_FIGURE_END_OPEN);
                }
                IconGeomKind::KuGouEmblem => {
                    // Bold geometric K mark
                    add_poly(&[(-0.34, -0.60), (-0.34, 0.60)], false, false);
                    add_poly(&[(0.44, -0.56), (-0.28, 0.02), (0.48, 0.58)], false, false);
                }
                IconGeomKind::CodePluginMark => {
                    // Crisp `</>` custom-source vector mark with rounded stroke joins.
                    add_poly(&[(-0.28, -0.42), (-0.68, 0.0), (-0.28, 0.42)], false, false);
                    add_poly(&[(0.28, -0.42), (0.68, 0.0), (0.28, 0.42)], false, false);
                    add_poly(&[(0.14, -0.56), (-0.14, 0.56)], false, false);
                }
            }

            sink.Close().ok()?;
            Some(geom.into())
        }
    }

    pub(in crate::d2d_renderer) fn get_or_create_icon_geom(&self, kind: IconGeomKind) -> Option<ID2D1PathGeometry> {
        if let Some(cached) = self.icon_geom_cache.borrow().get(&kind) {
            return Some(cached.clone());
        }
        let created = self.build_icon_geom(kind)?;
        self.icon_geom_cache
            .borrow_mut()
            .insert(kind, created.clone());
        Some(created)
    }

    pub(in crate::d2d_renderer) fn fill_cached_icon_geom(&self, kind: IconGeomKind, cx: f32, cy: f32, s: f32, color: Color) {
        if s <= 0.1 || color.a <= 0.001 {
            return;
        }
        let Some(geom) = self.get_or_create_icon_geom(kind) else {
            return;
        };
        unsafe {
            let mut saved_xf = Matrix3x2::identity();
            self.dc.GetTransform(&mut saved_xf);
            let xf = Matrix3x2 {
                M11: s * saved_xf.M11,
                M12: s * saved_xf.M12,
                M21: s * saved_xf.M21,
                M22: s * saved_xf.M22,
                M31: cx * saved_xf.M11 + cy * saved_xf.M21 + saved_xf.M31,
                M32: cx * saved_xf.M12 + cy * saved_xf.M22 + saved_xf.M32,
            };
            self.dc.SetTransform(&xf);
            self.dc.FillGeometry(&geom, self.brush(color), None);
            self.dc.SetTransform(&saved_xf);
        }
    }

    pub(in crate::d2d_renderer) fn stroke_cached_icon_geom(
        &self,
        kind: IconGeomKind,
        cx: f32,
        cy: f32,
        s: f32,
        color: Color,
        width: f32,
    ) {
        if s <= 0.1 || color.a <= 0.001 {
            return;
        }
        let Some(geom) = self.get_or_create_icon_geom(kind) else {
            return;
        };
        let unit_w = width / s.max(0.5);
        unsafe {
            let mut saved_xf = Matrix3x2::identity();
            self.dc.GetTransform(&mut saved_xf);
            let xf = Matrix3x2 {
                M11: s * saved_xf.M11,
                M12: s * saved_xf.M12,
                M21: s * saved_xf.M21,
                M22: s * saved_xf.M22,
                M31: cx * saved_xf.M11 + cy * saved_xf.M21 + saved_xf.M31,
                M32: cx * saved_xf.M12 + cy * saved_xf.M22 + saved_xf.M32,
            };
            self.dc.SetTransform(&xf);
            self.dc
                .DrawGeometry(&geom, self.brush(color), unit_w, &self.round_stroke);
            self.dc.SetTransform(&saved_xf);
        }
    }

    pub(in crate::d2d_renderer) fn draw_icon_geom(&self, icon: SfIcon, rect: RectF, color: Color) {
        let cx = rect.center_x();
        let cy = rect.center_y();
        let s = rect.w.min(rect.h) * 0.5;
        let sw = (s * 0.17).clamp(1.35, 2.1);

        if let Some(art) = icon_art::icon_art(icon) {
            if !art.fill.is_empty() {
                self.fill_cached_icon_geom(IconGeomKind::ArtFill(icon), cx, cy, s, color);
            }
            if !art.stroke.is_empty() {
                let kind = IconGeomKind::ArtStroke(icon);
                self.stroke_cached_icon_geom(kind, cx, cy, s, color, sw * art.weight);
            }
            return;
        }

        match icon {
            SfIcon::PlaylistGrid => {
                // Three by three, so that it is told apart from `Grid` at a glance. Whole pixels:
                // cells this small would turn into a grey patch.
                let (cell, gap) = (self.snap_len(s * 0.37), self.snap_len(s * 0.20));
                let half = cell * 1.5 + gap;
                let (x0, y0) = (self.snap_pos(cx - half), self.snap_pos(cy - half));
                for i in 0..9 {
                    let (col, row) = ((i % 3) as f32, (i / 3) as f32);
                    let at = RectF::new(x0 + col * (cell + gap), y0 + row * (cell + gap), cell, cell);
                    self.fill_rounded_rect(at, cell * 0.28, color);
                }
            }
            SfIcon::Grid => {

                let g = s * 0.68;
                let pad = s * 0.13;
                let cell = g - pad;
                for &(ox, oy) in &[
                    (cx - g, cy - g),
                    (cx + pad, cy - g),
                    (cx - g, cy + pad),
                    (cx + pad, cy + pad),
                ] {
                    self.stroke_rounded_rect(RectF::new(ox, oy, cell, cell), cell * 0.25, color, sw);
                }
            }
            SfIcon::Radio => {
                self.fill_circle(cx, cy, s * 0.18, color);
                self.stroke_cached_icon_geom(IconGeomKind::RadioArcs, cx, cy, s, color, sw);
            }
            SfIcon::Visualizer => {
                // Unified 5-bar symmetric Apple Music waveform glyph
                let bars = [0.38f32, 0.76, 1.0, 0.72, 0.42];
                let span = s * 1.38;
                let x0 = cx - span * 0.5;
                for (i, &h_mul) in bars.iter().enumerate() {
                    let bx = x0 + (i as f32 / 4.0) * span;
                    let hh = s * 0.78 * h_mul;
                    self.draw_line(bx, cy - hh, bx, cy + hh, color, sw * 1.15);
                }
            }
            SfIcon::MusicNote => {
                self.fill_cached_icon_geom(IconGeomKind::MusicNoteFill, cx, cy, s, color);
            }
            SfIcon::PersonSquare => {
                self.stroke_rounded_rect(
                    RectF::new(cx - s * 0.68, cy - s * 0.68, s * 1.36, s * 1.36),
                    s * 0.26,
                    color,
                    sw,
                );
                self.fill_circle(cx, cy - s * 0.16, s * 0.24, color);
                self.stroke_cached_icon_geom(IconGeomKind::PersonShoulders, cx, cy, s, color, sw);
            }
            SfIcon::Pause => {
                // Whole-pixel bars: a play/pause glyph is on screen all the time, and soft edges
                // show most on two upright bars.
                let bw = self.snap_len(s * 0.34);
                let bh = s * 1.28;
                let left = self.snap_pos(cx - s * 0.31 - bw * 0.5);
                let right = 2.0 * cx - left - bw;
                for x in [left, right] {
                    let bar = RectF::new(x, cy - bh * 0.5, bw, bh);
                    self.fill_rounded_rect(bar, bw * 0.32, color);
                }
            }
            SfIcon::Translate => {
                // Crisp Apple SF Symbols-style dual `文 / A` translation glyph (cached PathGeometry!)
                let sw_t = (sw * 0.92).clamp(1.25, 1.85);
                self.stroke_cached_icon_geom(IconGeomKind::TranslateStrokes, cx, cy, s, color, sw_t);
            }
            SfIcon::MoreDots => {
                for x_off in [-0.52f32, 0.0, 0.52] {
                    self.fill_circle(cx + s * x_off, cy, s * 0.15, color);
                }
            }
            SfIcon::Headphones => {
                self.stroke_cached_icon_geom(IconGeomKind::HeadphonesBand, cx, cy, s, color, sw);
                for x in [-0.72f32, 0.42] {
                    self.fill_rounded_rect(
                        RectF::new(cx + s * x, cy + s * 0.08, s * 0.30, s * 0.60),
                        s * 0.13,
                        color,
                    );
                }
            }
            // Caption glyphs are hairlines on the pixel grid, like the ones Windows draws itself.
            SfIcon::WinMinimize => {
                let t = self.snap_len(1.0);
                let x = self.snap_pos(cx - s * 0.52);
                let len = 2.0 * (cx - x);
                self.fill_rect(RectF::new(x, self.snap_pos(cy - t * 0.5), len, t), color);
            }
            SfIcon::WinMaximize => {
                let t = self.snap_len(1.0);
                let side = self.snap_len(s);
                let x = self.snap_pos(cx - side * 0.5);
                let y = self.snap_pos(cy - side * 0.5);
                self.stroke_rounded_rect_inset(RectF::new(x, y, side, side), 1.8, color, t);
            }
            SfIcon::WinRestore => {
                let t = self.snap_len(1.0);
                let step = self.snap_len(s * 0.24);
                let side = self.snap_len(s * 0.84);
                let x = self.snap_pos(cx - (side + step) * 0.5);
                let y = self.snap_pos(cy - (side - step) * 0.5);
                let front = RectF::new(x, y, side, side);
                self.stroke_rounded_rect_inset(front, 1.6, color, t);
                // Visible top and right edge of the window behind it.
                let (bx, by) = (x + step, y - step);
                self.fill_rect(RectF::new(bx, by, side, t), color);
                self.fill_rect(RectF::new(bx + side - t, by + t, t, side - t), color);
            }
            SfIcon::FullscreenEnter => {
                let sw_fs = (s * 0.165).clamp(1.25, 1.85);
                self.stroke_cached_icon_geom(
                    IconGeomKind::FullscreenEnter,
                    cx,
                    cy,
                    s,
                    color,
                    sw_fs,
                );
            }
            SfIcon::FullscreenExit => {
                let sw_fs = (s * 0.165).clamp(1.25, 1.85);
                self.stroke_cached_icon_geom(
                    IconGeomKind::FullscreenExit,
                    cx,
                    cy,
                    s,
                    color,
                    sw_fs,
                );
            }
            SfIcon::NetEaseCloud => {
                // Iconic NetEase Cloud Music circular badge (Red = free, Gold = VIP, Gray = unavailable)
                // with crisp white treble-swirl glyph inside!
                let rad = s * 0.90;
                self.fill_circle(cx, cy, rad, color);
                self.stroke_circle(cx, cy, rad, Color::rgba(255, 255, 255, 0.22 * color.a), 0.75);
                let glyph_col = Color::rgba(255, 255, 255, (color.a * 0.96).clamp(0.0, 1.0));
                let sw_ne = (s * 0.165).clamp(1.15, 1.85);
                self.stroke_cached_icon_geom(IconGeomKind::NetEaseSwirl, cx, cy, s, glyph_col, sw_ne);
            }
            SfIcon::ListenTogetherPeople => {
                // Crisp dual-person outline icon: foreground head circle + rounded shoulder arch
                // paired with tucked left-rear open head arc & curved shoulder.
                let sw_p = (s * 0.165).clamp(1.30, 2.05);
                self.stroke_circle(cx + s * 0.11, cy - s * 0.36, s * 0.30, color, sw_p);
                self.stroke_cached_icon_geom(
                    IconGeomKind::ListenTogetherPeople,
                    cx,
                    cy,
                    s,
                    color,
                    sw_p,
                );
            }
            SfIcon::Heart => {
                let sw_h = (s * 0.165).clamp(1.30, 2.05);
                self.stroke_cached_icon_geom(IconGeomKind::HeartOutline, cx, cy, s, color, sw_h);
            }
            SfIcon::HeartFilled => {
                self.fill_cached_icon_geom(IconGeomKind::HeartFill, cx, cy, s, color);
            }
            SfIcon::Heartbeat => {
                // Heart outline with subtle internal ECG waveform (NetEase 心动模式)
                let sw_h = (s * 0.165).clamp(1.30, 2.05);
                let sw_ecg = (sw_h * 0.86).clamp(1.15, 1.80);
                self.stroke_cached_icon_geom(IconGeomKind::HeartOutline, cx, cy, s, color, sw_h);
                self.stroke_cached_icon_geom(
                    IconGeomKind::HeartbeatPulse,
                    cx,
                    cy,
                    s,
                    color,
                    sw_ecg,
                );
            }
            SfIcon::Sun => {
                let sw_s = (s * 0.165).clamp(1.25, 1.95);
                self.stroke_circle(cx, cy, s * 0.32, color, sw_s);
                for i in 0..8 {
                    let a = (i as f32) * (PI * 0.25);
                    self.draw_line(
                        cx + s * 0.56 * a.cos(),
                        cy + s * 0.56 * a.sin(),
                        cx + s * 0.78 * a.cos(),
                        cy + s * 0.78 * a.sin(),
                        color,
                        sw_s,
                    );
                }
            }
            SfIcon::Moon => {
                let sw_m = (s * 0.165).clamp(1.25, 1.95);
                self.stroke_cached_icon_geom(IconGeomKind::MoonCrescent, cx, cy, s, color, sw_m);
            }
            SfIcon::SparklesOutline => {
                let sw_sp = (s * 0.155).clamp(1.20, 1.85);
                self.stroke_cached_icon_geom(
                    IconGeomKind::SparklesOutlineStar,
                    cx,
                    cy,
                    s,
                    color,
                    sw_sp,
                );
                self.stroke_circle(cx - s * 0.54, cy + s * 0.56, s * 0.12, color, sw_sp * 0.9);
            }
            SfIcon::Monitor => {
                let sw_mon = (s * 0.165).clamp(1.25, 1.90);
                let screen = RectF::new(cx - s * 0.74, cy - s * 0.58, s * 1.48, s * 0.96);
                self.stroke_rounded_rect(screen, s * 0.18, color, sw_mon);
                self.draw_line(cx, cy + s * 0.38, cx, cy + s * 0.66, color, sw_mon);
                self.draw_line(
                    cx - s * 0.36,
                    cy + s * 0.66,
                    cx + s * 0.36,
                    cy + s * 0.66,
                    color,
                    sw_mon,
                );
            }
            SfIcon::Layers => {
                let sw_l = (s * 0.155).clamp(1.20, 1.85);
                self.stroke_cached_icon_geom(IconGeomKind::LayersStrokes, cx, cy, s, color, sw_l);
            }
            SfIcon::SquareBox => {
                let sw_sq = (s * 0.165).clamp(1.25, 1.90);
                let box_r = RectF::new(cx - s * 0.62, cy - s * 0.62, s * 1.24, s * 1.24);
                self.stroke_rounded_rect(box_r, s * 0.28, color, sw_sq);
            }
            SfIcon::AlignLeft => {
                let sw_a = (s * 0.165).clamp(1.25, 1.90);
                self.draw_line(cx - s * 0.66, cy - s * 0.44, cx + s * 0.66, cy - s * 0.44, color, sw_a);
                self.draw_line(cx - s * 0.66, cy, cx + s * 0.24, cy, color, sw_a);
                self.draw_line(cx - s * 0.66, cy + s * 0.44, cx + s * 0.48, cy + s * 0.44, color, sw_a);
            }
            SfIcon::AlignCenter => {
                let sw_a = (s * 0.165).clamp(1.25, 1.90);
                self.draw_line(cx - s * 0.66, cy - s * 0.44, cx + s * 0.66, cy - s * 0.44, color, sw_a);
                self.draw_line(cx - s * 0.42, cy, cx + s * 0.42, cy, color, sw_a);
                self.draw_line(cx - s * 0.54, cy + s * 0.44, cx + s * 0.54, cy + s * 0.44, color, sw_a);
            }
            SfIcon::AlignRight => {
                let sw_a = (s * 0.165).clamp(1.25, 1.90);
                self.draw_line(cx - s * 0.66, cy - s * 0.44, cx + s * 0.66, cy - s * 0.44, color, sw_a);
                self.draw_line(cx - s * 0.24, cy, cx + s * 0.66, cy, color, sw_a);
                self.draw_line(cx - s * 0.48, cy + s * 0.44, cx + s * 0.66, cy + s * 0.44, color, sw_a);
            }
            SfIcon::BiliTv => {
                let sw_tv = (s * 0.175).clamp(1.35, 2.15);
                let body = RectF::new(cx - s * 0.78, cy - s * 0.40, s * 1.56, s * 1.06);
                self.stroke_rounded_rect(body, s * 0.26, color, sw_tv);
                self.draw_line(cx - s * 0.44, cy - s * 0.78, cx - s * 0.16, cy - s * 0.40, color, sw_tv);
                self.draw_line(cx + s * 0.44, cy - s * 0.78, cx + s * 0.16, cy - s * 0.40, color, sw_tv);
                self.draw_line(cx - s * 0.40, cy + s * 0.04, cx - s * 0.20, cy + s * 0.18, color, sw_tv);
                self.draw_line(cx + s * 0.40, cy + s * 0.04, cx + s * 0.20, cy + s * 0.18, color, sw_tv);
            }
            SfIcon::Info => {
                self.stroke_circle(cx, cy, s * 0.76, color, sw);
                self.fill_circle(cx, cy - s * 0.34, (sw * 0.68).max(0.9), color);
                self.draw_line(cx, cy - s * 0.04, cx, cy + s * 0.38, color, sw * 1.1);
            }
            SfIcon::Mail => {
                let sw_m = (s * 0.155).clamp(1.2, 1.85);
                let body = RectF::new(cx - s * 0.78, cy - s * 0.56, s * 1.56, s * 1.12);
                self.stroke_rounded_rect(body, s * 0.20, color, sw_m);
                self.draw_line(cx - s * 0.68, cy - s * 0.42, cx, cy + s * 0.10, color, sw_m);
                self.draw_line(cx + s * 0.68, cy - s * 0.42, cx, cy + s * 0.10, color, sw_m);
            }
            // The rest have outlines in `icon_art`.
            _ => {}
        }
        let _ = D2D_SIZE_F::default();
    }

    // ========================================================================
    // GPU-Uploaded Dynamic Waterfall Bitmap (Spek Spectrogram)
    // ========================================================================

    #[allow(clippy::too_many_arguments)]
    pub fn update_and_draw_waterfall(
        &mut self,
        plot_rect: RectF,
        bins_db: &[f32],
        low24_bins_db: Option<&[f32]>,
        nyquist_hz: f32,
        display_max_hz: f32,
        advance_col: bool,
        dt_sec: f32,
    ) {
        let w = (plot_rect.w.round() as u32).clamp(120, 960);
        let h = 256u32;
        let nyq = nyquist_hz.max(8_000.0);
        let disp_max = display_max_hz.clamp(8_000.0, nyq);

        if self.waterfall_bmp.is_none() || self.waterfall_w != w || self.waterfall_h != h {
            self.waterfall_w = w;
            self.waterfall_h = h;
            self.waterfall_head_col = 0;
            self.waterfall_scroll_acc = 0.0;
            self.waterfall_display_max_hz = disp_max;
            self.waterfall_pixels = vec![0u8; (w * h * 4) as usize];
            self.waterfall_col_buf = vec![0u8; (h * 4) as usize];
            // Initialize dark background `#06070C`
            for px in self.waterfall_pixels.chunks_exact_mut(4) {
                px[0] = 12; // B
                px[1] = 7;  // G
                px[2] = 6;  // R
                px[3] = 255;
            }
            unsafe {
                let props = D2D1_BITMAP_PROPERTIES1 {
                    pixelFormat: D2D1_PIXEL_FORMAT {
                        format: DXGI_FORMAT_B8G8R8A8_UNORM,
                        alphaMode: D2D1_ALPHA_MODE_IGNORE,
                    },
                    dpiX: 96.0,
                    dpiY: 96.0,
                    bitmapOptions: D2D1_BITMAP_OPTIONS_NONE,
                    colorContext: std::mem::ManuallyDrop::new(None),
                };
                self.waterfall_bmp = self
                    .dc
                    .CreateBitmap(
                        D2D_SIZE_U { width: w, height: h },
                        Some(self.waterfall_pixels.as_ptr() as *const c_void),
                        w * 4,
                        &props,
                    )
                    .ok();
            }
        } else if (self.waterfall_display_max_hz - disp_max).abs() > 120.0 {
            // Smoothly remap existing ring-buffer waterfall rows when frequency axis auto-expands (24k -> 48k -> 96k)
            let old_max = self.waterfall_display_max_hz.max(8_000.0);
            let stride = (w * 4) as usize;
            let mut remapped = vec![0u8; (w * h * 4) as usize];
            for px in remapped.chunks_exact_mut(4) {
                px[0] = 12;
                px[1] = 7;
                px[2] = 6;
                px[3] = 255;
            }
            if disp_max > old_max {
                let ratio = (old_max / disp_max).clamp(0.05, 1.0);
                for new_row in 0..(h as usize) {
                    let freq_norm_new = 1.0 - (new_row as f32) / ((h - 1) as f32);
                    if freq_norm_new <= ratio {
                        let freq_norm_old = (freq_norm_new / ratio).clamp(0.0, 1.0);
                        let old_row =
                            (((1.0 - freq_norm_old) * ((h - 1) as f32)).round() as usize)
                                .min((h - 1) as usize);
                        let src0 = old_row * stride;
                        let dst0 = new_row * stride;
                        remapped[dst0..dst0 + stride]
                            .copy_from_slice(&self.waterfall_pixels[src0..src0 + stride]);
                    }
                }
            }
            self.waterfall_pixels = remapped;
            self.waterfall_display_max_hz = disp_max;
            if let Some(ref bmp) = self.waterfall_bmp {
                unsafe {
                    let dst = D2D_RECT_U {
                        left: 0,
                        top: 0,
                        right: w,
                        bottom: h,
                    };
                    let _ = bmp.CopyFromMemory(
                        Some(&dst),
                        self.waterfall_pixels.as_ptr() as *const c_void,
                        w * 4,
                    );
                }
            }
        }

        if advance_col && !bins_db.is_empty() {
            // O(1) Ring-buffer column upload (~1 KB per column instead of 983 KB full-frame upload = 960x lighter!)
            self.waterfall_scroll_acc += dt_sec.clamp(0.001, 0.05) * 92.0;
            let shift_cols = (self.waterfall_scroll_acc.floor() as usize)
                .min(6)
                .min(w as usize - 1);
            if shift_cols >= 1 {
                self.waterfall_scroll_acc -= shift_cols as f32;
                let stride = (w * 4) as usize;
                let use_low24 = disp_max <= 24_050.0
                    && low24_bins_db.is_some_and(|l| l.len() >= 64);
                let low_cap_hz = nyq.min(24_000.0);
                if self.waterfall_col_buf.len() != (h * 4) as usize {
                    self.waterfall_col_buf.resize((h * 4) as usize, 0);
                }
                for row in 0..(h as usize) {
                    let freq_hz = (1.0 - (row as f32) / ((h - 1) as f32)) * disp_max;
                    let db = if let Some(low) = low24_bins_db.filter(|_| use_low24) {
                        let pos = ((freq_hz / low_cap_hz.max(1.0)) * ((low.len() - 1) as f32))
                            .clamp(0.0, (low.len() - 1) as f32);
                        let i0 = pos.floor() as usize;
                        let i1 = (i0 + 1).min(low.len() - 1);
                        let frac = pos - (i0 as f32);
                        low[i0] + (low[i1] - low[i0]) * frac
                    } else {
                        let pos = ((freq_hz / nyq) * ((bins_db.len() - 1) as f32))
                            .clamp(0.0, (bins_db.len() - 1) as f32);
                        let i0 = pos.floor() as usize;
                        let i1 = (i0 + 1).min(bins_db.len() - 1);
                        let frac = pos - (i0 as f32);
                        bins_db[i0] + (bins_db[i1] - bins_db[i0]) * frac
                    };
                    let (r, g, b) = spek_thermal_rgb(db);
                    let cp = row * 4;
                    self.waterfall_col_buf[cp] = b;
                    self.waterfall_col_buf[cp + 1] = g;
                    self.waterfall_col_buf[cp + 2] = r;
                    self.waterfall_col_buf[cp + 3] = 255;
                }
                for _ in 0..shift_cols {
                    let col = self.waterfall_head_col % w;
                    let col_off = (col * 4) as usize;
                    for row in 0..(h as usize) {
                        let cp = row * 4;
                        let p = row * stride + col_off;
                        self.waterfall_pixels[p..p + 4]
                            .copy_from_slice(&self.waterfall_col_buf[cp..cp + 4]);
                    }
                    if let Some(ref bmp) = self.waterfall_bmp {
                        unsafe {
                            let dst = D2D_RECT_U {
                                left: col,
                                top: 0,
                                right: col + 1,
                                bottom: h,
                            };
                            let _ = bmp.CopyFromMemory(
                                Some(&dst),
                                self.waterfall_col_buf.as_ptr() as *const c_void,
                                4,
                            );
                        }
                    }
                    self.waterfall_head_col = (col + 1) % w;
                }
            }
        }

        if let Some(ref bmp) = self.waterfall_bmp {
            let head = self.waterfall_head_col % w;
            unsafe {
                if head == 0 {
                    self.dc.DrawBitmap(
                        bmp,
                        Some(&to_d2d_rect(plot_rect)),
                        1.0,
                        D2D1_INTERPOLATION_MODE_LINEAR,
                        None,
                        None,
                    );
                } else {
                    // Draw ring buffer in 2 seamless slices: oldest `[head..w]` on the left, newest `[0..head]` on the right!
                    let right_cols = (w - head) as f32;
                    let split_x = plot_rect.x + plot_rect.w * (right_cols / (w as f32));
                    let dst_l = D2D_RECT_F {
                        left: plot_rect.x,
                        top: plot_rect.y,
                        right: split_x,
                        bottom: plot_rect.bottom(),
                    };
                    let src_l = D2D_RECT_F {
                        left: head as f32,
                        top: 0.0,
                        right: w as f32,
                        bottom: h as f32,
                    };
                    let dst_r = D2D_RECT_F {
                        left: split_x,
                        top: plot_rect.y,
                        right: plot_rect.right(),
                        bottom: plot_rect.bottom(),
                    };
                    let src_r = D2D_RECT_F {
                        left: 0.0,
                        top: 0.0,
                        right: head as f32,
                        bottom: h as f32,
                    };
                    self.dc.DrawBitmap(
                        bmp,
                        Some(&dst_l),
                        1.0,
                        D2D1_INTERPOLATION_MODE_LINEAR,
                        Some(&src_l),
                        None,
                    );
                    self.dc.DrawBitmap(
                        bmp,
                        Some(&dst_r),
                        1.0,
                        D2D1_INTERPOLATION_MODE_LINEAR,
                        Some(&src_r),
                        None,
                    );
                }
            }
        }
    }

    /// Draws the folder outline with two phase-offset downward arrows scrolling smoothly inside
    /// (or a single static downward arrow when `reduce_motion` is enabled).
    pub fn draw_downloading_folder_icon(
        &self,
        rect: RectF,
        color: Color,
        phase: f32,
        reduce_motion: bool,
    ) {
        self.draw_icon(SfIcon::Folder, rect, color);
        let inner = RectF::new(
            rect.x + rect.w * 0.24,
            rect.y + rect.h * 0.34,
            rect.w * 0.52,
            rect.h * 0.42,
        );
        self.push_clip(inner);
        let sw = (rect.w * 0.09).clamp(1.1, 1.8);
        let cx = inner.center_x();
        let half_w = inner.w * 0.28;
        let shaft_h = inner.h * 0.52;
        let draw_arrow = |cy: f32, alpha: f32| {
            if alpha <= 0.01 {
                return;
            }
            let c = color.with_alpha(color.a * alpha.clamp(0.0, 1.0));
            let top_y = cy - shaft_h * 0.5;
            let bot_y = cy + shaft_h * 0.5;
            self.draw_line(cx, top_y, cx, bot_y, c, sw);
            self.draw_line(cx - half_w, bot_y - half_w * 0.85, cx, bot_y, c, sw);
            self.draw_line(cx + half_w, bot_y - half_w * 0.85, cx, bot_y, c, sw);
        };
        if reduce_motion {
            draw_arrow(inner.center_y(), 1.0);
        } else {
            let p0 = phase.rem_euclid(1.0);
            let p1 = (phase + 0.5).rem_euclid(1.0);
            for p in [p0, p1] {
                let cy = inner.y + p * inner.h;
                let fade = (p * std::f32::consts::PI).sin().clamp(0.0, 1.0);
                draw_arrow(cy, fade);
            }
        }
        self.pop_clip();
    }

    /// Draws the split concentric Light/Dark contrast disc icon with true transparent cutouts:
    /// solid outer half with transparent inner cutout on one side, outlined outer ring with
    /// transparent gap and solid inner dot on the opposite side (mirrors cleanly between Light and Dark).
    pub fn draw_theme_contrast_disc(&self, cx: f32, cy: f32, radius: f32, light_mode: bool) {
        let r = radius.max(5.0);
        let r_in = r * 0.42;
        let ring_sw = (r * 0.15).clamp(1.25, 2.4);
        let fg = if light_mode {
            Color::rgb(18, 20, 24)
        } else {
            Color::rgb(245, 246, 250)
        };

        let left_clip = RectF::new(cx - r - 2.0, cy - r - 2.0, r + 2.0, (r + 2.0) * 2.0);
        let right_clip = RectF::new(cx, cy - r - 2.0, r + 2.0, (r + 2.0) * 2.0);
        let (solid_clip, ring_clip) = if light_mode {
            (left_clip, right_clip)
        } else {
            (right_clip, left_clip)
        };

        // Filled half: annular stroke covering [r_in, r], leaving < r_in transparent.
        self.push_clip(solid_clip);
        self.stroke_circle(cx, cy, (r + r_in) * 0.5, fg, (r - r_in).max(1.0));
        self.pop_clip();

        // Outlined half: outer ring + solid inner dot, leaving the ring gap transparent.
        self.push_clip(ring_clip);
        self.stroke_circle(cx, cy, (r - ring_sw * 0.5).max(1.0), fg, ring_sw);
        self.fill_circle(cx, cy, r_in, fg);
        self.pop_clip();
    }

    /// Lazily decodes and draws the embedded sunlit Apple Park hero photograph center-cropped
    /// (`object-fit: cover`) into `dest` for the live Liquid Glass opacity preview card.
    pub fn draw_apple_park_preview_photo(&self, dest: RectF) -> bool {
        self.draw_apple_park_preview_photo_kind(AppleParkPreviewPhoto::Hero, dest)
    }

    pub fn draw_apple_park_preview_photo_kind(
        &self,
        kind: AppleParkPreviewPhoto,
        dest: RectF,
    ) -> bool {
        if dest.w <= 1.0 || dest.h <= 1.0 {
            return false;
        }
        let idx = kind as usize;
        let cached = self.apple_park_preview_bmps.borrow()[idx].clone();
        let (bmp, bw, bh) = if let Some(hit) = cached {
            hit
        } else {
            let (bytes, max_dim) = match kind {
                AppleParkPreviewPhoto::Hero => (APPLE_PARK_PREVIEW_JPG, 960),
                AppleParkPreviewPhoto::Architecture => (APPLE_PARK_ARCH_JPG, 800),
                AppleParkPreviewPhoto::Rainbow => (APPLE_PARK_RAINBOW_JPG, 800),
            };
            let Some(mut decoded) = Self::decode_artwork_pixels_cpu(bytes, max_dim) else {
                return false;
            };
            for px in decoded.pixels.chunks_exact_mut(4) {
                let a = px[3] as u32;
                if a < 255 {
                    px[0] = ((px[0] as u32 * a + 127) / 255) as u8;
                    px[1] = ((px[1] as u32 * a + 127) / 255) as u8;
                    px[2] = ((px[2] as u32 * a + 127) / 255) as u8;
                }
            }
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
            let Ok(bmp) = (unsafe {
                self.dc.CreateBitmap(
                    D2D_SIZE_U {
                        width: decoded.width,
                        height: decoded.height,
                    },
                    Some(decoded.pixels.as_ptr() as *const c_void),
                    decoded.width * 4,
                    &props,
                )
            }) else {
                return false;
            };
            let entry = (bmp, decoded.width, decoded.height);
            self.apple_park_preview_bmps.borrow_mut()[idx] = Some(entry.clone());
            entry
        };
        let src_aspect = bw.max(1) as f32 / bh.max(1) as f32;
        let dst_aspect = dest.w / dest.h.max(1.0);
        let (sx, sy, sw, sh) = if src_aspect > dst_aspect {
            let sw = bh as f32 * dst_aspect;
            ((bw as f32 - sw) * 0.5, 0.0, sw, bh as f32)
        } else {
            let sh = bw as f32 / dst_aspect.max(0.01);
            (0.0, (bh as f32 - sh) * 0.5, bw as f32, sh)
        };
        let src_rc = RectF::new(sx, sy, sw, sh);
        unsafe {
            self.dc.DrawBitmap(
                &bmp,
                Some(&to_d2d_rect(dest)),
                1.0,
                D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC,
                Some(&to_d2d_rect(src_rc)),
                None,
            );
        }
        true
    }

    pub fn release_apple_park_preview_rt(&mut self) {
        self.apple_park_preview_rt = None;
        self.apple_park_preview_rt_size = (0, 0);
        self.apple_park_preview_rt_fp = 0;
        self.apple_park_preview_rt_valid = false;
        self.apple_park_preview_target_active = false;
        self.glass_local_shared_ready = false;
    }

    pub fn has_cached_apple_park_preview(&self, dip_w: f32, dip_h: f32, fp: u64) -> bool {
        let s = self.dpi_scale.max(1.0);
        let w_px = (dip_w * s).round().clamp(64.0, 2048.0) as u32;
        let h_px = (dip_h * s).round().clamp(64.0, 1024.0) as u32;
        self.apple_park_preview_rt_valid
            && self.apple_park_preview_rt.is_some()
            && self.apple_park_preview_rt_size == (w_px, h_px)
            && self.apple_park_preview_rt_fp == fp
    }

    /// Begins baking the scrollable Apple Park preview card into a dedicated DXGI-backed
    /// offscreen render target. **Must only be called at clip/layer depth == 0.**
    pub fn begin_apple_park_preview_bake(&mut self, dip_w: f32, dip_h: f32) -> bool {
        if self.target_bitmap.is_none() || self.in_lyrics_transition_sheet {
            return false;
        }
        let s = self.dpi_scale.max(1.0);
        let w_px = (dip_w * s).round().clamp(64.0, 2048.0) as u32;
        let h_px = (dip_h * s).round().clamp(64.0, 1024.0) as u32;
        if self.apple_park_preview_rt.is_none() || self.apple_park_preview_rt_size != (w_px, h_px) {
            use windows::Win32::Graphics::Direct3D11::{
                D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_TEXTURE2D_DESC,
                D3D11_USAGE_DEFAULT,
            };
            let desc = D3D11_TEXTURE2D_DESC {
                Width: w_px,
                Height: h_px,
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
            let Ok(()) = (unsafe { self.d3d_device.CreateTexture2D(&desc, None, Some(&mut tex_opt)) })
            else {
                return false;
            };
            let Some(tex) = tex_opt else {
                return false;
            };
            let Ok(surface) = tex.cast::<IDXGISurface>() else {
                return false;
            };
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
            let Ok(bmp) = (unsafe { self.dc.CreateBitmapFromDxgiSurface(&surface, Some(&props)) })
            else {
                return false;
            };
            self.apple_park_preview_rt = Some(bmp);
            self.apple_park_preview_rt_size = (w_px, h_px);
            self.apple_park_preview_rt_valid = false;
            self.gpu_staging_dirty = true;
        }
        let Some(rt) = self.apple_park_preview_rt.clone() else {
            return false;
        };
        self.apple_park_preview_saved_snap = (
            self.glass_snapshot_active,
            self.glass_snapshot_strip_mode,
            self.glass_gpu_snapshot_ready,
        );
        self.glass_snapshot_active = false;
        self.glass_snapshot_strip_mode = false;
        self.glass_gpu_snapshot_ready = false;
        self.glass_local_shared_ready = false;
        self.apple_park_preview_target_active = true;
        unsafe {
            self.suspend_dirty_clip();
            self.dc.SetTarget(&rt);
            self.dc.SetDpi(96.0 * s, 96.0 * s);
            self.dc.SetTransform(&Matrix3x2::identity());
            self.dc.Clear(Some(&D2D1_COLOR_F {
                r: 0.0,
                g: 0.0,
                b: 0.0,
                a: 0.0,
            }));
        }
        self.restore_default_dc_aa_state();
        true
    }

    /// Captures the baked Apple Park preview background ONCE into `GlassBackdropSlot::LocalRegion`
    /// so every pinned floating Liquid Glass control inside the preview shares 1 pyramid capture.
    pub fn snapshot_apple_park_preview_backdrop(&mut self) -> bool {
        if !self.apple_park_preview_target_active {
            return false;
        }
        let Some(rt) = self.apple_park_preview_rt.clone() else {
            return false;
        };
        let (w_px, h_px) = self.apple_park_preview_rt_size;
        if w_px < 2 || h_px < 2 {
            return false;
        }
        let s = self.dpi_scale.max(1.0);
        self.flush_dc();
        self.glass_local_fallback_pending_flush.set(false);
        self.bump_stat(|st| st.glass_snapshot_flushes += 1);
        let ok = if let Some(ref mut gpu) = self.liquid_glass_gpu {
            gpu.set_dpi_scale(s);
            gpu.capture_and_build_pyramid_ex(
                GlassBackdropSlot::LocalRegion,
                &rt,
                0,
                0,
                w_px,
                h_px,
                self.surface_style == UiSurfaceStyle::FrostedGlass,
            )
        } else {
            false
        };
        if ok {
            self.glass_local_shared_ready = true;
            self.bump_stat(|st| st.glass_snapshot_blurs += 1);
        }
        ok
    }

    pub fn end_apple_park_preview_bake(&mut self, fp: u64) {
        self.glass_local_shared_ready = false;
        self.apple_park_preview_target_active = false;
        let (sa, sm, gr) = self.apple_park_preview_saved_snap;
        self.glass_snapshot_active = sa;
        self.glass_snapshot_strip_mode = sm;
        self.glass_gpu_snapshot_ready = gr;
        self.flush_dc();
        self.apple_park_preview_rt_fp = fp;
        self.apple_park_preview_rt_valid = true;
        self.apple_park_preview_bake_count = self.apple_park_preview_bake_count.wrapping_add(1);
        self.restore_active_target_with_aa(false);
    }

    #[cfg(test)]
    pub fn apple_park_preview_bake_count(&self) -> u64 {
        self.apple_park_preview_bake_count
    }

    /// Composites the cached Apple Park preview texture with Apple continuous squircle corners
    /// via `ID2D1ImageBrush` (0 `PushLayer`s, preserving active D2D parent translation).
    pub fn draw_cached_apple_park_preview(&mut self, card: RectF, radius: f32) -> bool {
        if !self.apple_park_preview_rt_valid || card.w <= 2.0 || card.h <= 2.0 {
            return false;
        }
        let Some(rt_bmp) = self.apple_park_preview_rt.clone() else {
            return false;
        };
        let (bw, bh) = self.apple_park_preview_rt_size;
        if bw < 2 || bh < 2 {
            return false;
        }
        let s = self.dpi_scale.max(1.0);
        let rx_px = card.x * s;
        let ry_px = card.y * s;
        let rw_px = card.w * s;
        let rh_px = card.h * s;
        let rad_px = radius.min(card.w * 0.5).min(card.h * 0.5).max(0.0) * s;
        let src_rc = D2D_RECT_F {
            left: 0.0,
            top: 0.0,
            right: bw as f32,
            bottom: bh as f32,
        };
        unsafe {
            if self.glass_image_brush.is_none() {
                let ib_props = D2D1_IMAGE_BRUSH_PROPERTIES {
                    sourceRectangle: src_rc,
                    extendModeX: D2D1_EXTEND_MODE_CLAMP,
                    extendModeY: D2D1_EXTEND_MODE_CLAMP,
                    interpolationMode: D2D1_INTERPOLATION_MODE_LINEAR,
                };
                if let Ok(ib) = self.dc.CreateImageBrush(&rt_bmp, &ib_props, None) {
                    self.glass_image_brush = Some(ib);
                }
            }
            let Some(img_brush) = self.glass_image_brush.clone() else {
                return false;
            };
            let mut saved_xf = Matrix3x2::identity();
            self.dc.GetTransform(&mut saved_xf);
            let xf_px = Matrix3x2 {
                M11: saved_xf.M11,
                M12: saved_xf.M12,
                M21: saved_xf.M21,
                M22: saved_xf.M22,
                M31: saved_xf.M31 * s,
                M32: saved_xf.M32 * s,
            };
            self.dc.SetDpi(96.0, 96.0);
            self.dc.SetTransform(&xf_px);
            img_brush.SetImage(&rt_bmp);
            img_brush.SetSourceRectangle(&src_rc);
            img_brush.SetExtendModeX(D2D1_EXTEND_MODE_CLAMP);
            img_brush.SetExtendModeY(D2D1_EXTEND_MODE_CLAMP);
            img_brush.SetInterpolationMode(D2D1_INTERPOLATION_MODE_LINEAR);
            img_brush.SetOpacity(1.0);
            img_brush.SetTransform(&Matrix3x2 {
                M11: rw_px / (bw as f32),
                M12: 0.0,
                M21: 0.0,
                M22: rh_px / (bh as f32),
                M31: rx_px,
                M32: ry_px,
            });
            self.fill_continuous_rounded_rect_with_brush(
                RectF::new(rx_px, ry_px, rw_px, rh_px),
                rad_px,
                &img_brush,
            );
            let main_dpi = 96.0 * s;
            self.dc.SetDpi(main_dpi, main_dpi);
            self.dc.SetTransform(&saved_xf);
        }
        true
    }

    #[cfg(feature = "full-app")]
    fn ensure_embedded_platform_icon_bmp(
        &self,
        slot: &std::cell::RefCell<Option<ID2D1Bitmap1>>,
        png_bytes: &[u8],
    ) -> Option<ID2D1Bitmap1> {
        if let Some(existing) = slot.borrow().as_ref() {
            return Some(existing.clone());
        }
        let mut decoded = Self::decode_artwork_pixels_cpu(png_bytes, 160)?;
        for px in decoded.pixels.chunks_exact_mut(4) {
            let a = px[3] as u32;
            if a < 255 {
                px[0] = ((px[0] as u32 * a + 127) / 255) as u8;
                px[1] = ((px[1] as u32 * a + 127) / 255) as u8;
                px[2] = ((px[2] as u32 * a + 127) / 255) as u8;
            }
        }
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
        let bmp = unsafe {
            self.dc
                .CreateBitmap(
                    D2D_SIZE_U {
                        width: decoded.width,
                        height: decoded.height,
                    },
                    Some(decoded.pixels.as_ptr() as *const c_void),
                    decoded.width * 4,
                    &props,
                )
                .ok()?
        };
        *slot.borrow_mut() = Some(bmp.clone());
        Some(bmp)
    }

    #[cfg(feature = "full-app")]
    fn draw_embedded_platform_icon_badge(
        &self,
        cx: f32,
        cy: f32,
        r: f32,
        bmp: &ID2D1Bitmap1,
        inset_frac: f32,
    ) {
        let pad = r * inset_frac;
        let dest = RectF::new(cx - r + pad, cy - r + pad, (r - pad) * 2.0, (r - pad) * 2.0);
        unsafe {
            self.dc.DrawBitmap(
                bmp,
                Some(&to_d2d_rect(dest)),
                1.0,
                D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC,
                None,
                None,
            );
        }
    }

    #[cfg(all(test, feature = "full-app"))]
    pub fn has_embedded_platform_icon_bmp(
        &self,
        backend: crate::backends::PlaybackBackend,
    ) -> bool {
        match backend {
            crate::backends::PlaybackBackend::KuGou => {
                self.platform_icon_kugou_bmp.borrow().is_some()
            }
            crate::backends::PlaybackBackend::NetEase => {
                self.platform_icon_netease_bmp.borrow().is_some()
            }
            _ => false,
        }
    }

    /// Draws a circular brand vector emblem for any `PlaybackBackend` when a user avatar
    /// cannot be fetched (zero single-letter text fallbacks).
    #[cfg(feature = "full-app")]
    pub fn draw_platform_avatar_icon(
        &self,
        cx: f32,
        cy: f32,
        radius: f32,
        backend: crate::backends::PlaybackBackend,
    ) {
        use crate::backends::PlaybackBackend;
        let r = radius.max(6.0);
        match backend {
            PlaybackBackend::KuGou => {
                if let Some(bmp) = self.ensure_embedded_platform_icon_bmp(
                    &self.platform_icon_kugou_bmp,
                    KUGOU_LOGO_PNG,
                ) {
                    self.draw_embedded_platform_icon_badge(cx, cy, r, &bmp, 0.02);
                    return;
                }
            }
            PlaybackBackend::NetEase => {
                if let Some(bmp) = self.ensure_embedded_platform_icon_bmp(
                    &self.platform_icon_netease_bmp,
                    NETEASE_LOGO_PNG,
                ) {
                    self.draw_embedded_platform_icon_badge(cx, cy, r, &bmp, 0.04);
                    return;
                }
            }
            _ => {}
        }
        let fg = match backend {
            PlaybackBackend::AppleMusicNative => Color::rgb(250, 45, 72),
            PlaybackBackend::AppleMusicWeb => Color::rgb(228, 52, 82),
            PlaybackBackend::NetEase => Color::rgb(214, 48, 49),
            PlaybackBackend::QQMusic => Color::rgb(24, 178, 92),
            PlaybackBackend::KuGou => Color::rgb(14, 138, 255),
            PlaybackBackend::Local => Color::rgb(20, 176, 158),
            PlaybackBackend::Bilibili => Color::rgb(251, 114, 153),
            PlaybackBackend::Spotify => Color::rgb(29, 185, 84),
            PlaybackBackend::CustomSource => Color::rgb(124, 58, 237),
            PlaybackBackend::ApplePodcasts => Color::rgb(153, 51, 255),
            PlaybackBackend::ExternalSmtc => Color::rgb(36, 138, 198),
        };
        // Transparent brand mark, matching the official NetEase / KuGou transparent logos.

        let s = r * 0.58;
        let sw = (r * 0.125).clamp(1.25, 2.0);
        match backend {
            PlaybackBackend::AppleMusicNative => {
                self.fill_cached_icon_geom(IconGeomKind::MusicNoteFill, cx - r * 0.04, cy, s * 1.06, fg);
            }
            PlaybackBackend::AppleMusicWeb => {
                let gr = r * 0.54;
                self.stroke_circle(cx, cy, gr, fg, sw * 0.88);
                self.draw_line(cx - gr, cy, cx + gr, cy, fg, sw * 0.72);
                unsafe {
                    let ell = D2D1_ELLIPSE {
                        point: pt2(cx, cy),
                        radiusX: gr * 0.46,
                        radiusY: gr,
                    };
                    self.dc
                        .DrawEllipse(&ell, self.brush(fg), sw * 0.72, None);
                }
            }
            PlaybackBackend::NetEase => {
                self.stroke_cached_icon_geom(
                    IconGeomKind::NetEaseSwirl,
                    cx,
                    cy,
                    r * 0.64,
                    fg,
                    (sw * 0.92).clamp(1.2, 1.9),
                );
            }
            PlaybackBackend::QQMusic => {
                // Eighth-note "Q": filled note head, upright stem, curved flag.
                let nx = cx - r * 0.16;
                let ny = cy + r * 0.28;
                self.fill_circle(nx, ny, r * 0.24, fg);
                let sx = nx + r * 0.20;
                self.draw_line(sx, ny - r * 0.02, sx, cy - r * 0.46, fg, sw * 1.25);
                self.stroke_cached_icon_geom(
                    IconGeomKind::QqMusicNote,
                    cx,
                    cy,
                    s * 1.08,
                    fg,
                    sw * 1.15,
                );
            }
            PlaybackBackend::KuGou => {
                self.stroke_cached_icon_geom(
                    IconGeomKind::KuGouEmblem,
                    cx + r * 0.02,
                    cy,
                    s * 0.95,
                    fg,
                    sw * 1.18,
                );
            }
            PlaybackBackend::Local => {
                // SF Symbols-style filled folder: tab behind a rounded body.
                self.fill_rounded_rect(
                    RectF::new(cx - r * 0.50, cy - r * 0.30, r * 0.46, r * 0.28),
                    r * 0.11,
                    fg,
                );
                self.fill_rounded_rect(
                    RectF::new(cx - r * 0.50, cy - r * 0.17, r * 1.00, r * 0.62),
                    r * 0.15,
                    fg,
                );
            }
            PlaybackBackend::Bilibili => {
                // Little-TV silhouette: rounded screen, two antennae, slanted eyes.
                let tw = r * 1.04;
                let th = r * 0.72;
                let tv = RectF::new(cx - tw * 0.5, cy - th * 0.32, tw, th);
                self.stroke_rounded_rect(tv, r * 0.20, fg, sw * 0.92);
                self.draw_line(
                    cx - tw * 0.30,
                    tv.y - r * 0.24,
                    cx - tw * 0.12,
                    tv.y + 0.5,
                    fg,
                    sw * 0.86,
                );
                self.draw_line(
                    cx + tw * 0.30,
                    tv.y - r * 0.24,
                    cx + tw * 0.12,
                    tv.y + 0.5,
                    fg,
                    sw * 0.86,
                );
                let ey = tv.y + th * 0.48;
                self.draw_line(
                    cx - tw * 0.28,
                    ey - r * 0.04,
                    cx - tw * 0.14,
                    ey + r * 0.06,
                    fg,
                    sw * 1.12,
                );
                self.draw_line(
                    cx + tw * 0.28,
                    ey - r * 0.04,
                    cx + tw * 0.14,
                    ey + r * 0.06,
                    fg,
                    sw * 1.12,
                );
            }
            PlaybackBackend::Spotify => {
                self.stroke_cached_icon_geom(
                    IconGeomKind::SpotifyWaves,
                    cx,
                    cy - r * 0.02,
                    s * 1.02,
                    fg,
                    sw * 1.22,
                );
            }
            PlaybackBackend::CustomSource => {
                self.stroke_cached_icon_geom(
                    IconGeomKind::CodePluginMark,
                    cx,
                    cy,
                    s * 1.02,
                    fg,
                    sw * 1.10,
                );
            }
            PlaybackBackend::ApplePodcasts => {
                // Purple broadcast waves mark (transparent background for light & dark modes).
                self.stroke_circle(cx, cy - r * 0.04, r * 0.54, fg, sw * 0.85);
                self.stroke_circle(cx, cy - r * 0.04, r * 0.34, fg, sw * 0.82);
                self.fill_circle(cx, cy - r * 0.14, r * 0.15, fg);
                self.fill_rounded_rect(
                    RectF::new(cx - r * 0.10, cy + r * 0.04, r * 0.20, r * 0.42),
                    r * 0.08,
                    fg,
                );
            }
            PlaybackBackend::ExternalSmtc => {
                // Rounded media screen with three equalizer bars.
                let mw = r * 1.06;
                let mh = r * 0.74;
                let screen = RectF::new(cx - mw * 0.5, cy - mh * 0.5, mw, mh);
                self.stroke_rounded_rect(screen, r * 0.17, fg, sw * 0.92);
                let bar_w = (sw * 0.95).max(1.2);
                for (dx, h) in [(-0.20f32, 0.22f32), (0.0, 0.36), (0.20, 0.26)] {
                    self.draw_line(
                        cx + r * dx,
                        cy + r * h * 0.5,
                        cx + r * dx,
                        cy - r * h * 0.5,
                        fg,
                        bar_w,
                    );
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn draw_bgra_surface(
        &mut self,
        slot: usize,
        width: u32,
        height: u32,
        bgra_premul: &[u8],
        dest: RectF,
        radius: f32,
        linear: bool,
        opacity: f32,
    ) {
        let a = if opacity.is_finite() {
            opacity.clamp(0.0, 1.0)
        } else {
            1.0
        };
        if width == 0 || height == 0 || dest.w <= 0.0 || dest.h <= 0.0 || a <= 0.001 {
            return;
        }
        let Some(row_bytes) = width.checked_mul(4) else {
            return;
        };
        let Some(total_bytes) = (row_bytes as usize).checked_mul(height as usize) else {
            return;
        };
        if bgra_premul.len() < total_bytes {
            return;
        }
        if self.viz_surfaces.len() <= slot {
            self.viz_surfaces.resize_with(slot + 1, || None);
        }
        let need_create = !matches!(
            self.viz_surfaces[slot],
            Some((w, h, _)) if w == width && h == height
        );
        if need_create {
            unsafe {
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
                self.viz_surfaces[slot] = self
                    .dc
                    .CreateBitmap(
                        D2D_SIZE_U { width, height },
                        Some(bgra_premul.as_ptr() as *const c_void),
                        row_bytes,
                        &props,
                    )
                    .ok()
                    .map(|bmp| (width, height, bmp));
            }
        } else if let Some((_, _, ref bmp)) = self.viz_surfaces[slot] {
            unsafe {
                let _ = bmp.CopyFromMemory(
                    None,
                    bgra_premul.as_ptr() as *const c_void,
                    row_bytes,
                );
            }
        }
        let Some((_, _, ref bmp)) = self.viz_surfaces[slot] else {
            return;
        };
        self.draw_d2d_bitmap_interp(bmp, dest, radius, linear, a);
    }

    /// Draws what `draw_bgra_surface` last sent to `slot`; `false` when nothing is there.
    pub fn redraw_bgra_surface(&self, slot: usize, dest: RectF) -> bool {
        let Some(Some((_, _, bmp))) = self.viz_surfaces.get(slot) else {
            return false;
        };
        self.draw_d2d_bitmap_interp(bmp, dest, 0.0, true, 1.0);
        true
    }

    pub fn draw_d2d_bitmap(
        &mut self,
        bmp: &ID2D1Bitmap1,
        dest: RectF,
        radius: f32,
        opacity: f32,
    ) {
        self.draw_d2d_bitmap_interp(bmp, dest, radius, true, opacity);
    }

    pub fn draw_cloudy_backdrop(
        &mut self,
        dest: RectF,
        radius: f32,
        params: &crate::viz_shaders_gpu::VizBackdropParams,
    ) -> bool {
        if !dest.w.is_finite() || !dest.h.is_finite() || dest.w <= 1.0 || dest.h <= 1.0 {
            return false;
        }
        if self.viz_shaders_gpu.is_none() && !self.viz_shaders_gpu_failed {
            match crate::viz_shaders_gpu::VizShadersGpu::new(&self.d3d_device, &self.dc) {
                Ok(gpu) => self.viz_shaders_gpu = Some(gpu),
                Err(err) => {
                    crate::logger::warn("viz_gpu", &format!("VizShadersGpu init failed: {err}"));
                    self.viz_shaders_gpu_failed = true;
                    return false;
                }
            }
        }
        let dpi = if self.dpi_scale.is_finite() {
            self.dpi_scale.max(1.0)
        } else {
            1.0
        };
        let mut phys_w = (dest.w * dpi).round().max(64.0);
        let mut phys_h = (dest.h * dpi).round().max(64.0);
        let max_w = match params.preset {
            crate::viz_shaders_gpu::CloudyBackdropPreset::Silk
            | crate::viz_shaders_gpu::CloudyBackdropPreset::Pool => 960.0_f32,
            crate::viz_shaders_gpu::CloudyBackdropPreset::Latent => 1920.0_f32,
        };
        if phys_w > max_w {
            let scale = max_w / phys_w;
            phys_w = max_w;
            phys_h = (phys_h * scale).max(64.0);
        }
        let w_px = (phys_w.round() as u32).clamp(64, 1920);
        let h_px = (phys_h.round() as u32).clamp(64, 1080);

        let bmp_opt = {
            let Some(ref mut gpu) = self.viz_shaders_gpu else {
                return false;
            };
            gpu.render(&self.dc, w_px, h_px, params).cloned()
        };
        let Some(bmp) = bmp_opt else {
            return false;
        };
        self.draw_d2d_bitmap(&bmp, dest, radius, 1.0);
        true
    }

    pub(crate) fn resolve_audiolink_target_px(
        dest_w_dip: f32,
        dest_h_dip: f32,
        dpi_scale: f32,
        tier: VisualRenderTier,
        feature_level: D3D_FEATURE_LEVEL,
        is_warp: bool,
    ) -> (u32, u32) {
        let (max_w, max_h): (f32, f32) = if is_warp {
            (640.0, 360.0)
        } else if feature_level.0 < D3D_FEATURE_LEVEL_11_0.0 {
            match tier {
                VisualRenderTier::Eco => (720.0, 405.0),
                VisualRenderTier::Balanced | VisualRenderTier::Lossless => (854.0, 480.0),
            }
        } else {
            match tier {
                VisualRenderTier::Lossless => (1280.0, 720.0),
                VisualRenderTier::Balanced => (1024.0, 576.0),
                VisualRenderTier::Eco => (854.0, 480.0),
            }
        };
        let dpi = if dpi_scale.is_finite() {
            dpi_scale.max(1.0)
        } else {
            1.0
        };
        let phys_w = (dest_w_dip * dpi).round();
        let phys_h = (dest_h_dip * dpi).round();
        if !phys_w.is_finite() || !phys_h.is_finite() {
            return (max_w.round() as u32, max_h.round() as u32);
        }
        let raw_w = phys_w.max(64.0);
        let raw_h = phys_h.max(64.0);
        let scale = (max_w / raw_w).min(max_h / raw_h).min(1.0);
        let w_px = (raw_w * scale).round().clamp(64.0, max_w) as u32;
        let h_px = (raw_h * scale).round().clamp(64.0, max_h) as u32;
        (w_px, h_px)
    }

    /// Size at which an AudioLink shader is drawn for `dest` on this machine.
    #[cfg_attr(not(feature = "full-app"), allow(dead_code))]
    pub(crate) fn audiolink_target_px(&self, dest: RectF) -> (u32, u32) {
        Self::resolve_audiolink_target_px(
            dest.w,
            dest.h,
            self.dpi_scale,
            self.visual_render_tier,
            self.d3d_feature_level,
            self.d3d_is_warp,
        )
    }

    #[inline]
    fn is_low_power_viz_gpu(&self) -> bool {
        self.visual_render_tier == VisualRenderTier::Eco
            || self.d3d_is_warp
            || self.d3d_feature_level.0 < D3D_FEATURE_LEVEL_11_0.0
    }

    fn capped_gpu_target_px(&self, dest: RectF, max_w: f32, max_h: f32) -> (u32, u32) {
        let dpi = if self.dpi_scale.is_finite() {
            self.dpi_scale.max(1.0)
        } else {
            1.0
        };
        let phys_w = (dest.w * dpi).round();
        let phys_h = (dest.h * dpi).round();
        if !phys_w.is_finite() || !phys_h.is_finite() {
            return (max_w.round() as u32, max_h.round() as u32);
        }
        let raw_w = phys_w.max(64.0);
        let raw_h = phys_h.max(64.0);
        let scale = (max_w / raw_w).min(max_h / raw_h).min(1.0);
        let w_px = (raw_w * scale).round().clamp(64.0, max_w) as u32;
        let h_px = (raw_h * scale).round().clamp(64.0, max_h) as u32;
        (w_px, h_px)
    }

    fn ensure_audiolink_gpu_nonblocking(
        &mut self,
        demo: crate::viz_audiolink_gpu::AudioLinkDemo,
    ) -> GpuShaderDrawOutcome {
        if self.audiolink_gpu.is_some() {
            return GpuShaderDrawOutcome::Ready;
        }
        if self.audiolink_gpu_failed {
            return GpuShaderDrawOutcome::Failed;
        }
        if !crate::viz_shader_cache::ShaderProfile::supports_sm4(self.d3d_feature_level) {
            crate::logger::warn(
                "viz_gpu",
                &format!(
                    "D3D11 feature level 0x{:X} < 10_0; AudioLink GPU shaders unavailable, using D2D fallback",
                    self.d3d_feature_level.0
                ),
            );
            self.audiolink_gpu_failed = true;
            return GpuShaderDrawOutcome::Failed;
        }

        let profile = self.audiolink_shader_profile;
        match crate::viz_audiolink_gpu::AudioLinkGpu::try_get_vs_bytecode_nonblocking_for_profile(
            profile,
        ) {
            crate::viz_shader_cache::ShaderCacheStatus::Ready(vs_bc) => {
                match crate::viz_audiolink_gpu::AudioLinkGpu::new_with_vs_bytecode_and_profile(
                    &self.d3d_device,
                    &self.dc,
                    &vs_bc,
                    profile,
                ) {
                    Ok(gpu) => {
                        self.audiolink_gpu = Some(gpu);
                        GpuShaderDrawOutcome::Ready
                    }
                    Err(err) => {
                        if let Some(fb) = profile.fallback_profile() {
                            crate::logger::warn(
                                "viz_gpu",
                                &format!(
                                    "AudioLinkGpu init failed with {profile:?} ({err}); downgrading to {fb:?}"
                                ),
                            );
                            self.audiolink_shader_profile = fb;
                            crate::viz_audiolink_gpu::AudioLinkGpu::enqueue_ps_compile_nonblocking_for_profile(demo, fb);
                            match crate::viz_audiolink_gpu::AudioLinkGpu::try_get_vs_bytecode_nonblocking_for_profile(fb) {
                                crate::viz_shader_cache::ShaderCacheStatus::Ready(fb_bc) => {
                                    match crate::viz_audiolink_gpu::AudioLinkGpu::new_with_vs_bytecode_and_profile(
                                        &self.d3d_device,
                                        &self.dc,
                                        &fb_bc,
                                        fb,
                                    ) {
                                        Ok(gpu) => {
                                            self.audiolink_gpu = Some(gpu);
                                            return GpuShaderDrawOutcome::Ready;
                                        }
                                        Err(fb_err) => {
                                            crate::logger::warn(
                                                "viz_gpu",
                                                &format!("AudioLinkGpu {fb:?} fallback init failed: {fb_err}"),
                                            );
                                        }
                                    }
                                }
                                crate::viz_shader_cache::ShaderCacheStatus::Compiling => {
                                    return GpuShaderDrawOutcome::Compiling;
                                }
                                crate::viz_shader_cache::ShaderCacheStatus::Failed(fb_err) => {
                                    crate::logger::warn(
                                        "viz_gpu",
                                        &format!("AudioLinkGpu {fb:?} VS compile failed: {fb_err}"),
                                    );
                                }
                            }
                        } else {
                            crate::logger::warn(
                                "viz_gpu",
                                &format!("AudioLinkGpu init failed: {err}"),
                            );
                        }
                        self.audiolink_gpu_failed = true;
                        GpuShaderDrawOutcome::Failed
                    }
                }
            }
            crate::viz_shader_cache::ShaderCacheStatus::Compiling => {
                crate::viz_audiolink_gpu::AudioLinkGpu::enqueue_ps_compile_nonblocking_for_profile(
                    demo, profile,
                );
                GpuShaderDrawOutcome::Compiling
            }
            crate::viz_shader_cache::ShaderCacheStatus::Failed(err) => {
                if let Some(fb) = profile.fallback_profile() {
                    crate::logger::warn(
                        "viz_gpu",
                        &format!(
                            "AudioLinkGpu VS compile failed with {profile:?} ({err}); downgrading to {fb:?}"
                        ),
                    );
                    self.audiolink_shader_profile = fb;
                    let _ = crate::viz_audiolink_gpu::AudioLinkGpu::try_get_vs_bytecode_nonblocking_for_profile(fb);
                    crate::viz_audiolink_gpu::AudioLinkGpu::enqueue_ps_compile_nonblocking_for_profile(demo, fb);
                    return GpuShaderDrawOutcome::Compiling;
                }
                crate::logger::warn(
                    "viz_gpu",
                    &format!("AudioLinkGpu VS compile failed: {err}"),
                );
                self.audiolink_gpu_failed = true;
                GpuShaderDrawOutcome::Failed
            }
        }
    }

    fn ensure_viz_shaders_gpu_nonblocking(
        &mut self,
        enqueue_backdrop: Option<crate::viz_shaders_gpu::CloudyBackdropPreset>,
    ) -> GpuShaderDrawOutcome {
        if self.viz_shaders_gpu.is_some() {
            return GpuShaderDrawOutcome::Ready;
        }
        if self.viz_shaders_gpu_failed {
            return GpuShaderDrawOutcome::Failed;
        }
        if !crate::viz_shader_cache::ShaderProfile::supports_sm4(self.d3d_feature_level) {
            crate::logger::warn(
                "viz_gpu",
                &format!(
                    "D3D11 feature level 0x{:X} < 10_0; VizShadersGpu unavailable",
                    self.d3d_feature_level.0
                ),
            );
            self.viz_shaders_gpu_failed = true;
            return GpuShaderDrawOutcome::Failed;
        }
        let enqueue_ps = |prof| {
            if let Some(preset) = enqueue_backdrop {
                crate::viz_shaders_gpu::VizShadersGpu::enqueue_backdrop_ps_nonblocking_for_profile(
                    preset, prof,
                );
            } else {
                crate::viz_shaders_gpu::VizShadersGpu::enqueue_osu_lazer_ps_nonblocking_for_profile(
                    prof,
                );
            }
        };

        let profile = self.viz_shaders_profile;
        match crate::viz_shaders_gpu::VizShadersGpu::try_get_vs_bytecode_nonblocking_for_profile(
            profile,
        ) {
            crate::viz_shader_cache::ShaderCacheStatus::Ready(vs_bc) => {
                match crate::viz_shaders_gpu::VizShadersGpu::new_with_vs_bytecode_and_profile(
                    &self.d3d_device,
                    &self.dc,
                    &vs_bc,
                    profile,
                ) {
                    Ok(gpu) => {
                        self.viz_shaders_gpu = Some(gpu);
                        GpuShaderDrawOutcome::Ready
                    }
                    Err(err) => {
                        if let Some(fb) = profile.fallback_profile() {
                            crate::logger::warn(
                                "viz_gpu",
                                &format!(
                                    "VizShadersGpu init failed with {profile:?} ({err}); downgrading to {fb:?}"
                                ),
                            );
                            self.viz_shaders_profile = fb;
                            enqueue_ps(fb);
                            match crate::viz_shaders_gpu::VizShadersGpu::try_get_vs_bytecode_nonblocking_for_profile(fb) {
                                crate::viz_shader_cache::ShaderCacheStatus::Ready(fb_bc) => {
                                    if let Ok(gpu) = crate::viz_shaders_gpu::VizShadersGpu::new_with_vs_bytecode_and_profile(
                                        &self.d3d_device,
                                        &self.dc,
                                        &fb_bc,
                                        fb,
                                    ) {
                                        self.viz_shaders_gpu = Some(gpu);
                                        return GpuShaderDrawOutcome::Ready;
                                    }
                                }
                                crate::viz_shader_cache::ShaderCacheStatus::Compiling => {
                                    return GpuShaderDrawOutcome::Compiling;
                                }
                                crate::viz_shader_cache::ShaderCacheStatus::Failed(_) => {}
                            }
                        } else {
                            crate::logger::warn("viz_gpu", &format!("VizShadersGpu init failed: {err}"));
                        }
                        self.viz_shaders_gpu_failed = true;
                        GpuShaderDrawOutcome::Failed
                    }
                }
            }
            crate::viz_shader_cache::ShaderCacheStatus::Compiling => {
                enqueue_ps(profile);
                GpuShaderDrawOutcome::Compiling
            }
            crate::viz_shader_cache::ShaderCacheStatus::Failed(err) => {
                if let Some(fb) = profile.fallback_profile() {
                    crate::logger::warn(
                        "viz_gpu",
                        &format!(
                            "VizShadersGpu VS compile failed with {profile:?} ({err}); downgrading to {fb:?}"
                        ),
                    );
                    self.viz_shaders_profile = fb;
                    let _ = crate::viz_shaders_gpu::VizShadersGpu::try_get_vs_bytecode_nonblocking_for_profile(fb);
                    enqueue_ps(fb);
                    return GpuShaderDrawOutcome::Compiling;
                }
                crate::logger::warn("viz_gpu", &format!("VizShadersGpu VS compile failed: {err}"));
                self.viz_shaders_gpu_failed = true;
                GpuShaderDrawOutcome::Failed
            }
        }
    }

    pub fn draw_osu_lazer_stage(
        &mut self,
        dest: RectF,
        radius: f32,
        params: &crate::viz_shaders_gpu::OsuLazerParams,
    ) -> bool {
        if !dest.w.is_finite() || !dest.h.is_finite() || dest.w <= 1.0 || dest.h <= 1.0 {
            return false;
        }
        if self.viz_shaders_gpu.is_none() && !self.viz_shaders_gpu_failed {
            match crate::viz_shaders_gpu::VizShadersGpu::new(&self.d3d_device, &self.dc) {
                Ok(gpu) => self.viz_shaders_gpu = Some(gpu),
                Err(err) => {
                    crate::logger::warn("viz_gpu", &format!("VizShadersGpu init failed: {err}"));
                    self.viz_shaders_gpu_failed = true;
                    return false;
                }
            }
        }
        let (max_w, max_h) = if self.d3d_is_warp {
            (720.0, 450.0)
        } else if self.is_low_power_viz_gpu() {
            (960.0, 600.0)
        } else {
            (1440.0, 900.0)
        };
        let (w_px, h_px) = self.capped_gpu_target_px(dest, max_w, max_h);
        let bmp_opt = {
            let Some(ref mut gpu) = self.viz_shaders_gpu else {
                return false;
            };
            gpu.render_osu_lazer(&self.dc, w_px, h_px, params).cloned()
        };
        if self.viz_shaders_gpu.as_ref().is_some_and(|g| g.is_device_lost()) {
            self.viz_shaders_gpu = None;
            self.viz_shaders_gpu_failed = true;
            return false;
        }
        let Some(bmp) = bmp_opt else {
            return false;
        };
        self.draw_d2d_bitmap(&bmp, dest, radius, 1.0);
        true
    }

    pub fn draw_audiolink_demo(
        &mut self,
        dest: RectF,
        radius: f32,
        demo: crate::viz_audiolink_gpu::AudioLinkDemo,
        bus: &crate::viz_audiolink_gpu::AudioLinkBus,
        time_sec: f32,
    ) -> bool {
        if !dest.w.is_finite() || !dest.h.is_finite() || dest.w <= 1.0 || dest.h <= 1.0 {
            return false;
        }
        if demo == crate::viz_audiolink_gpu::AudioLinkDemo::CurvedStage
            && self.audiolink_curved_stage_unavailable
        {
            return false;
        }
        if self.audiolink_gpu.is_none() && !self.audiolink_gpu_failed {
            match crate::viz_audiolink_gpu::AudioLinkGpu::new(&self.d3d_device, &self.dc) {
                Ok(gpu) => self.audiolink_gpu = Some(gpu),
                Err(err) => {
                    crate::logger::warn("viz_gpu", &format!("AudioLinkGpu init failed: {err}"));
                    self.audiolink_gpu_failed = true;
                    return false;
                }
            }
        }
        let (w_px, h_px) = Self::resolve_audiolink_target_px(
            dest.w,
            dest.h,
            self.dpi_scale,
            self.visual_render_tier,
            self.d3d_feature_level,
            self.d3d_is_warp,
        );
        let bmp_opt = {
            let Some(ref mut gpu) = self.audiolink_gpu else {
                return false;
            };
            gpu.render(&self.dc, w_px, h_px, demo, bus, time_sec).cloned()
        };
        if self.audiolink_gpu.as_ref().is_some_and(|g| g.is_device_lost()) {
            self.audiolink_gpu = None;
            self.audiolink_gpu_failed = true;
            return false;
        }
        let Some(bmp) = bmp_opt else {
            if demo == crate::viz_audiolink_gpu::AudioLinkDemo::CurvedStage {
                self.audiolink_curved_stage_unavailable = true;
            }
            return false;
        };
        self.draw_d2d_bitmap(&bmp, dest, radius, 1.0);
        true
    }

    /// Non-blocking AudioLink GPU draw: never runs `D3DCompile` on the UI thread.
    /// Returns [`GpuShaderDrawOutcome::Compiling`] while cold HLSL compiles asynchronously on the
    /// background shader worker, or [`GpuShaderDrawOutcome::Ready`] once composited at `opacity`.
    pub fn draw_audiolink_demo_nonblocking(
        &mut self,
        dest: RectF,
        radius: f32,
        demo: crate::viz_audiolink_gpu::AudioLinkDemo,
        bus: &crate::viz_audiolink_gpu::AudioLinkBus,
        time_sec: f32,
        opacity: f32,
    ) -> GpuShaderDrawOutcome {
        if !dest.w.is_finite() || !dest.h.is_finite() || dest.w <= 1.0 || dest.h <= 1.0 {
            return GpuShaderDrawOutcome::Failed;
        }
        if demo == crate::viz_audiolink_gpu::AudioLinkDemo::CurvedStage
            && self.audiolink_curved_stage_unavailable
        {
            return GpuShaderDrawOutcome::Failed;
        }
        let init_outcome = self.ensure_audiolink_gpu_nonblocking(demo);
        if init_outcome != GpuShaderDrawOutcome::Ready {
            return init_outcome;
        }
        let (w_px, h_px) = Self::resolve_audiolink_target_px(
            dest.w,
            dest.h,
            self.dpi_scale,
            self.visual_render_tier,
            self.d3d_feature_level,
            self.d3d_is_warp,
        );
        let low_power = self.is_low_power_viz_gpu();
        let status = {
            let Some(ref mut gpu) = self.audiolink_gpu else {
                return GpuShaderDrawOutcome::Failed;
            };
            gpu.render_nonblocking_with_quality(&self.dc, w_px, h_px, demo, bus, time_sec, low_power)
        };
        match status {
            crate::viz_audiolink_gpu::AudioLinkGpuRenderStatus::Ready(bmp) => {
                self.draw_d2d_bitmap(&bmp, dest, radius, opacity);
                GpuShaderDrawOutcome::Ready
            }
            crate::viz_audiolink_gpu::AudioLinkGpuRenderStatus::Compiling => {
                GpuShaderDrawOutcome::Compiling
            }
            crate::viz_audiolink_gpu::AudioLinkGpuRenderStatus::Failed => {
                if self.audiolink_gpu.as_ref().is_some_and(|g| g.is_device_lost()) {
                    self.audiolink_gpu = None;
                    self.audiolink_gpu_failed = true;
                }
                if demo == crate::viz_audiolink_gpu::AudioLinkDemo::CurvedStage {
                    self.audiolink_curved_stage_unavailable = true;
                }
                GpuShaderDrawOutcome::Failed
            }
        }
    }

    /// Non-blocking Cloudy/Folia backdrop draw (used by AudioLink `SilkBackdrop` demo).
    pub fn draw_cloudy_backdrop_nonblocking(
        &mut self,
        dest: RectF,
        radius: f32,
        params: &crate::viz_shaders_gpu::VizBackdropParams,
        opacity: f32,
    ) -> GpuShaderDrawOutcome {
        if !dest.w.is_finite() || !dest.h.is_finite() || dest.w <= 1.0 || dest.h <= 1.0 {
            return GpuShaderDrawOutcome::Failed;
        }
        let init_outcome = self.ensure_viz_shaders_gpu_nonblocking(Some(params.preset));
        if init_outcome != GpuShaderDrawOutcome::Ready {
            return init_outcome;
        }
        let dpi = if self.dpi_scale.is_finite() {
            self.dpi_scale.max(1.0)
        } else {
            1.0
        };
        let mut phys_w = (dest.w * dpi).round().max(64.0);
        let mut phys_h = (dest.h * dpi).round().max(64.0);
        let max_w = if self.d3d_is_warp {
            640.0_f32
        } else {
            match params.preset {
                crate::viz_shaders_gpu::CloudyBackdropPreset::Silk
                | crate::viz_shaders_gpu::CloudyBackdropPreset::Pool => {
                    if self.is_low_power_viz_gpu() {
                        768.0_f32
                    } else {
                        960.0_f32
                    }
                }
                crate::viz_shaders_gpu::CloudyBackdropPreset::Latent => {
                    if self.is_low_power_viz_gpu() {
                        1280.0_f32
                    } else {
                        1920.0_f32
                    }
                }
            }
        };
        if phys_w > max_w {
            let scale = max_w / phys_w;
            phys_w = max_w;
            phys_h = (phys_h * scale).max(64.0);
        }
        let w_px = (phys_w.round() as u32).clamp(64, 1920);
        let h_px = (phys_h.round() as u32).clamp(64, 1080);

        let status = {
            let Some(ref mut gpu) = self.viz_shaders_gpu else {
                return GpuShaderDrawOutcome::Failed;
            };
            gpu.render_nonblocking(&self.dc, w_px, h_px, params)
        };
        match status {
            crate::viz_shaders_gpu::VizShaderRenderStatus::Ready(bmp) => {
                self.draw_d2d_bitmap(&bmp, dest, radius, opacity);
                GpuShaderDrawOutcome::Ready
            }
            crate::viz_shaders_gpu::VizShaderRenderStatus::Compiling => {
                GpuShaderDrawOutcome::Compiling
            }
            crate::viz_shaders_gpu::VizShaderRenderStatus::Failed => {
                if self.viz_shaders_gpu.as_ref().is_some_and(|g| g.is_device_lost()) {
                    self.viz_shaders_gpu = None;
                    self.viz_shaders_gpu_failed = true;
                }
                GpuShaderDrawOutcome::Failed
            }
        }
    }

    /// Non-blocking osu!lazer stage draw.
    pub fn draw_osu_lazer_stage_nonblocking(
        &mut self,
        dest: RectF,
        radius: f32,
        params: &crate::viz_shaders_gpu::OsuLazerParams,
        opacity: f32,
    ) -> GpuShaderDrawOutcome {
        if !dest.w.is_finite() || !dest.h.is_finite() || dest.w <= 1.0 || dest.h <= 1.0 {
            return GpuShaderDrawOutcome::Failed;
        }
        let init_outcome = self.ensure_viz_shaders_gpu_nonblocking(None);
        if init_outcome != GpuShaderDrawOutcome::Ready {
            return init_outcome;
        }
        let (max_w, max_h) = if self.d3d_is_warp {
            (720.0, 450.0)
        } else if self.is_low_power_viz_gpu() {
            (960.0, 600.0)
        } else {
            (1440.0, 900.0)
        };
        let (w_px, h_px) = self.capped_gpu_target_px(dest, max_w, max_h);
        let status = {
            let Some(ref mut gpu) = self.viz_shaders_gpu else {
                return GpuShaderDrawOutcome::Failed;
            };
            gpu.render_osu_lazer_nonblocking(&self.dc, w_px, h_px, params)
        };
        match status {
            crate::viz_shaders_gpu::VizShaderRenderStatus::Ready(bmp) => {
                self.draw_d2d_bitmap(&bmp, dest, radius, opacity);
                GpuShaderDrawOutcome::Ready
            }
            crate::viz_shaders_gpu::VizShaderRenderStatus::Compiling => {
                GpuShaderDrawOutcome::Compiling
            }
            crate::viz_shaders_gpu::VizShaderRenderStatus::Failed => {
                if self.viz_shaders_gpu.as_ref().is_some_and(|g| g.is_device_lost()) {
                    self.viz_shaders_gpu = None;
                    self.viz_shaders_gpu_failed = true;
                }
                GpuShaderDrawOutcome::Failed
            }
        }
    }

    /// Drops `AudioLinkGpu` (DXGI render surface, `_AudioTexture`, pixel shaders) without touching
    /// `VizShadersGpu` or other visualizer bitmaps. Session-level `audiolink_curved_stage_unavailable`
    /// remains latched if the 3D stage failed earlier in this session.
    pub fn release_audiolink_gpu_only(&mut self) {
        if self.audiolink_gpu.take().is_some() {
            self.gpu_staging_dirty = true;
        }
    }

    /// Drops `VizShadersGpu` (Cloudy/Folia backdrop & osu!lazer shader engine + render surface).
    pub fn release_viz_shaders_gpu(&mut self) {
        if self.viz_shaders_gpu.take().is_some() {
            self.gpu_staging_dirty = true;
        }
    }

    #[inline]
    pub fn is_audiolink_curved_stage_unavailable(&self) -> bool {
        self.audiolink_curved_stage_unavailable
    }

    #[cfg(test)]
    pub fn force_audiolink_curved_stage_failed_for_test(&mut self) {
        self.audiolink_curved_stage_unavailable = true;
        if let Some(ref mut gpu) = self.audiolink_gpu {
            gpu.force_slot_failed_for_test(crate::viz_audiolink_gpu::AudioLinkDemo::CurvedStage);
        }
    }

    #[cfg(test)]
    pub fn force_audiolink_gpu_failed_for_test(&mut self) {
        self.audiolink_gpu = None;
        self.audiolink_gpu_failed = true;
        self.audiolink_curved_stage_unavailable = true;
    }

    /// Releases a specific CPU-uploaded visualizer BGRA bitmap slot (e.g. `SLOT_WMP_ALCHEMY`).
    pub fn release_viz_surface_slot(&mut self, slot: usize) {
        if let Some(entry) = self.viz_surfaces.get_mut(slot) {
            if entry.take().is_some() {
                self.gpu_staging_dirty = true;
            }
        }
    }

    /// Fully releases all AudioLink GPU/VRAM resources (`AudioLinkGpu`, WMP Alchemy surface,
    /// and in-RAM DXBC blob copies while preserving the persistent disk shader cache).
    pub fn release_audiolink_gpu_resources(&mut self) {
        self.release_audiolink_gpu_only();
        self.release_viz_surface_slot(2);
        crate::viz_shader_cache::clear_ram_cache();
    }

    /// Blits the last cached Cloudy/Folia backdrop bitmap without touching D3D11 or D2D targets.
    /// Safe to invoke inside `PushLayer` (`hold_lyrics_backdrop == true`).
    pub fn draw_cached_cloudy_backdrop(&self, dest: RectF, opacity: f32) -> bool {
        let Some(bmp) = self
            .viz_shaders_gpu
            .as_ref()
            .and_then(|g| g.last_output_bitmap())
        else {
            return false;
        };
        self.draw_d2d_bitmap_interp(bmp, dest, 0.0, true, opacity);
        true
    }

    /// Releases non-Cloudy visualizer GPU/VRAM resources while keeping `VizShadersGpu` and the
    /// shader RAM cache alive so an active Lyrics page using Silk/Pool/Latent stays smooth.
    pub fn release_visualizer_gpu_resources_keeping_cloudy(&mut self) {
        self.release_audiolink_gpu_only();
        if self.viz_surfaces.iter().any(|s| s.is_some()) {
            self.gpu_staging_dirty = true;
        }
        self.viz_surfaces.clear();
        self.viz_surfaces.shrink_to_fit();
        if self.waterfall_bmp.take().is_some() {
            self.gpu_staging_dirty = true;
        }
        self.waterfall_pixels.clear();
        self.waterfall_pixels.shrink_to_fit();
        self.waterfall_col_buf.clear();
        self.waterfall_col_buf.shrink_to_fit();
        self.waterfall_w = 0;
        self.waterfall_h = 0;
    }

    /// Fully releases all Visualizer GPU/VRAM & staging resources on page leave, Lyrics overlay,
    /// Minimal Mode, or minimize (`AudioLinkGpu`, `VizShadersGpu`, `viz_surfaces`, `waterfall_bmp`,
    /// and RAM DXBC blob copies).
    pub fn release_visualizer_gpu_resources(&mut self) {
        self.release_viz_shaders_gpu();
        self.release_visualizer_gpu_resources_keeping_cloudy();
        crate::viz_shader_cache::clear_ram_cache();
    }

    #[inline]
    pub fn has_audiolink_gpu(&self) -> bool {
        self.audiolink_gpu.is_some()
    }

    #[inline]
    pub fn has_viz_shaders_gpu(&self) -> bool {
        self.viz_shaders_gpu.is_some()
    }

    #[inline]
    pub fn viz_surface_count(&self) -> usize {
        self.viz_surfaces.iter().filter(|s| s.is_some()).count()
    }

    fn draw_d2d_bitmap_interp(
        &self,
        bmp: &ID2D1Bitmap1,
        dest: RectF,
        radius: f32,
        linear: bool,
        opacity: f32,
    ) {
        let a = if opacity.is_finite() {
            opacity.clamp(0.0, 1.0)
        } else {
            1.0
        };
        if dest.w <= 0.0 || dest.h <= 0.0 || a <= 0.001 {
            return;
        }
        let clipped = if radius.is_finite() && radius > 0.5 {
            self.push_rounded_clip(dest, radius)
        } else {
            false
        };
        let interp = if linear {
            D2D1_INTERPOLATION_MODE_LINEAR
        } else {
            D2D1_INTERPOLATION_MODE_NEAREST_NEIGHBOR
        };
        unsafe {
            self.dc.DrawBitmap(
                bmp,
                Some(&to_d2d_rect(dest)),
                a,
                interp,
                None,
                None,
            );
        }
        if clipped {
            self.pop_layer();
        }
    }
}

/// Spek high-contrast thermal LUT (-108 dBFS -> 0 dBFS)
pub(in crate::d2d_renderer) fn spek_thermal_rgb(db: f32) -> (u8, u8, u8) {
    pub(in crate::d2d_renderer) const STOPS: &[(f32, f32, f32, f32)] = &[
        (0.00, 6.0, 7.0, 12.0),
        (0.16, 24.0, 14.0, 58.0),
        (0.34, 88.0, 19.0, 112.0),
        (0.54, 190.0, 34.0, 76.0),
        (0.74, 246.0, 126.0, 29.0),
        (0.90, 253.0, 224.0, 72.0),
        (1.00, 255.0, 255.0, 255.0),
    ];
    let x = ((db + 106.0) / 104.0).clamp(0.0, 1.0);
    for k in 0..(STOPS.len() - 1) {
        let s0 = STOPS[k];
        let s1 = STOPS[k + 1];
        if x >= s0.0 && x <= s1.0 {
            let u = (x - s0.0) / (s1.0 - s0.0).max(1e-5);
            return (
                (s0.1 + (s1.1 - s0.1) * u) as u8,
                (s0.2 + (s1.2 - s0.2) * u) as u8,
                (s0.3 + (s1.3 - s0.3) * u) as u8,
            );
        }
    }
    (255, 255, 255)
}

/// Extracts 4 rich, vibrant colors from the 4 quadrants of an album cover for LyricsBlossom's flowing mesh!
pub(in crate::d2d_renderer) fn extract_quadrant_palette(bgra: &[u8], w: u32, h: u32) -> [Color; 4] {
    let default_pal = [
        Color::rgb(138, 36, 68),
        Color::rgb(42, 66, 128),
        Color::rgb(96, 38, 114),
        Color::rgb(28, 78, 96),
    ];
    if w < 4 || h < 4 || bgra.len() < (w * h * 4) as usize {
        return default_pal;
    }

    let hw = w / 2;
    let hh = h / 2;
    let quads = [(0, 0, hw, hh), (hw, 0, w, hh), (0, hh, hw, h), (hw, hh, w, h)];
    let mut out = default_pal;

    for (qi, &(x0, y0, x1, y1)) in quads.iter().enumerate() {
        let mut r_sum = 0.0f32;
        let mut g_sum = 0.0f32;
        let mut b_sum = 0.0f32;
        let mut w_sum = 0.0f32;

        let step_x = ((x1 - x0) / 8).max(1);
        let step_y = ((y1 - y0) / 8).max(1);
        let mut y = y0;
        while y < y1 {
            let mut x = x0;
            while x < x1 {
                let idx = ((y * w + x) * 4) as usize;
                let b = (bgra[idx] as f32) / 255.0;
                let g = (bgra[idx + 1] as f32) / 255.0;
                let r = (bgra[idx + 2] as f32) / 255.0;
                let mx = r.max(g).max(b);
                let mn = r.min(g).min(b);
                let sat = if mx > 0.02 { (mx - mn) / mx } else { 0.0 };
                let weight = 0.25 + sat * 2.2 + (1.0 - (mx - 0.55).abs()) * 0.5;
                r_sum += r * weight;
                g_sum += g * weight;
                b_sum += b * weight;
                w_sum += weight;
                x += step_x;
            }
            y += step_y;
        }
        if w_sum > 0.01 {
            let mut r = r_sum / w_sum;
            let mut g = g_sum / w_sum;
            let mut b = b_sum / w_sum;
            // Boost saturation mildly and keep luminance comfortable for white lyrics legibility (4.5:1+)
            let avg = (r + g + b) / 3.0;
            r = (avg + (r - avg) * 1.32).clamp(0.06, 0.72);
            g = (avg + (g - avg) * 1.32).clamp(0.06, 0.72);
            b = (avg + (b - avg) * 1.32).clamp(0.06, 0.72);
            out[qi] = Color { r, g, b, a: 1.0 };
        }
    }
    out
}

#[cfg(test)]
mod aurora_veil_tests {
    use super::*;

    #[test]
    fn only_bright_covers_get_a_darker_veil() {
        let flat = |v: f32| [Color { r: v, g: v, b: v, a: 1.0 }; 4];
        assert_eq!(aurora_bright_veil(&flat(0.10)), 0.0);
        assert_eq!(aurora_bright_veil(&flat(0.45)), 0.0);
        let light = aurora_bright_veil(&flat(0.60));
        let capped = aurora_bright_veil(&flat(0.72));
        let white = aurora_bright_veil(&flat(1.0));
        assert!(light > 0.1 * BRIGHT_VEIL && light < capped, "{light} {capped}");
        assert!(capped > 0.45 * BRIGHT_VEIL && capped < 0.52 * BRIGHT_VEIL, "{capped}");
        assert_eq!(white, BRIGHT_VEIL);
        // Dark border + bright white center must still darken aggressively.
        let eff = aurora_effective_cover_luma(0.44, 1.0);
        assert!(eff > 0.72, "eff={eff}");
    }
}

#[cfg(test)]
mod aurora_opt_tests {
    use super::*;
    use windows::core::{w, PCWSTR};
    use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
    use windows::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, RegisterClassW, CS_HREDRAW, CS_VREDRAW,
        WNDCLASSW, WS_EX_NOREDIRECTIONBITMAP, WS_POPUP,
    };

    const ART_URL: &str = "https://example.com/aurora-tier-test-cover.jpg";

    fn make_host_window() -> HWND {
        unsafe extern "system" fn test_wnd_proc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
            DefWindowProcW(h, m, w, l)
        }
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            let hinst: HINSTANCE = GetModuleHandleW(None).unwrap_or_default().into();
            let cls = w!("AMLightAuroraTierUnitTestHost");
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
                PCWSTR(w!("AM Light Aurora Tier Test").as_ptr()),
                WS_POPUP,
                0,
                0,
                480,
                360,
                None,
                None,
                Some(hinst),
                None,
            )
            .expect("CreateWindowExW for aurora tier test")
        }
    }

    fn palette() -> [Color; 4] {
        [
            Color::rgb(122, 32, 62),
            Color::rgb(36, 58, 118),
            Color::rgb(88, 34, 108),
            Color::rgb(24, 72, 92),
        ]
    }

    fn upload_art(renderer: &mut D2DRenderer) {
        let mut pixels = vec![0u8; 64 * 64 * 4];
        for y in 0..64u32 {
            for x in 0..64u32 {
                let idx = ((y * 64 + x) * 4) as usize;
                pixels[idx] = (x * 4) as u8;
                pixels[idx + 1] = (y * 4) as u8;
                pixels[idx + 2] = 180;
                pixels[idx + 3] = 255;
            }
        }
        assert!(renderer.upload_decoded_artwork(
            ART_URL.to_string(),
            DecodedArtworkCpu {
                pixels,
                width: 64,
                height: 64,
                palette: palette(),
            },
            true,
        ));
    }

    fn upload_solid(renderer: &mut D2DRenderer, url: &str, bgr: [u8; 3]) {
        let pixels = [bgr[0], bgr[1], bgr[2], 255].repeat(64 * 64);
        assert!(renderer.upload_decoded_artwork(
            url.to_string(),
            DecodedArtworkCpu { pixels, width: 64, height: 64, palette: palette() },
            true,
        ));
    }

    /// Bakes and draws `url` (or the coverless colours) over the whole page; mean BGR.
    fn draw_page(renderer: &mut D2DRenderer, url: Option<&str>) -> [f64; 3] {
        let page = RectF::new(0.0, 0.0, 480.0, 360.0);
        renderer.mesh_last_bake_at = None;
        renderer.begin_draw(Color::rgb(10, 10, 14));
        if url.is_some() {
            assert!(renderer.draw_lyrics_artwork_mesh_bg(page, url, 0.0, 0.0, &palette(), true));
        } else {
            renderer.draw_lyrics_fallback_aurora_bg(page, 0.0, 0.0, &palette(), true);
        }
        assert!(unsafe { renderer.dc.EndDraw(None, None) }.is_ok(), "{url:?}");
        let (_, _, px) = renderer.readback_backbuffer_bgra().expect("readback");
        let mut sum = [0f64; 3];
        for p in px.chunks_exact(4) {
            for c in 0..3 {
                sum[c] += p[c] as f64;
            }
        }
        sum.map(|v| v / (px.len() / 4) as f64)
    }

    #[test]
    fn fast_song_changes_and_missing_covers_keep_the_backdrop_continuous() {
        const RED: &str = "https://example.com/red.png";
        const GREEN: &str = "https://example.com/green.png";
        const BLUE: &str = "https://example.com/blue.png";
        let hwnd = make_host_window();
        let mut renderer = D2DRenderer::new(hwnd, 480, 360, 1.0).expect("D2DRenderer::new");
        upload_solid(&mut renderer, RED, [30, 30, 120]);
        upload_solid(&mut renderer, GREEN, [30, 120, 30]);
        upload_solid(&mut renderer, BLUE, [120, 30, 30]);
        let far = |a: [f64; 3], b: [f64; 3]| {
            (0..3).map(|c| (a[c] - b[c]).abs()).fold(0.0, f64::max)
        };

        let red = draw_page(&mut renderer, Some(RED));
        if renderer.lyrics_backdrop_gpu.is_some() {
            let start = draw_page(&mut renderer, Some(GREEN));
            assert!(far(red, start) < 8.0, "red={red:?} start={start:?}");
            renderer.lyrics_backdrop_gpu.as_mut().unwrap().age_crossfade(0.15);
            let half = draw_page(&mut renderer, Some(GREEN));
            assert!(far(red, half) > 20.0, "red={red:?} half={half:?}");
            // The third cover starts from what was on screen, not from a full-strength second one.
            let third = draw_page(&mut renderer, Some(BLUE));
            assert!(far(half, third) < 14.0, "half={half:?} third={third:?}");
            assert!(renderer.lyrics_aurora_is_fading());

            // Once both blends are over nothing asks for more frames and the old cover is let go.
            renderer.lyrics_backdrop_gpu.as_mut().unwrap().age_crossfade(3.0);
            renderer.mesh_cover_fade.started = std::time::Instant::now()
                .checked_sub(std::time::Duration::from_secs(3));
            let blue = draw_page(&mut renderer, Some(BLUE));
            assert!(blue[0] > blue[1] + 20.0 && blue[0] > blue[2] + 20.0, "{blue:?}");
            assert!(!renderer.lyrics_aurora_is_fading());
            assert!(renderer.mesh_cover_fade.from.is_none());
        }

        // No cover at the same page size, then a cover again.
        draw_page(&mut renderer, None);
        draw_page(&mut renderer, None);
        draw_page(&mut renderer, Some(RED));
        assert_eq!(renderer.total_d2d_end_draw_errors(), 0);
        drop(renderer);
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
    }

    /// Average colours behind the full-screen player of Apple Music 1.5.6 on macOS 15 for plain
    /// covers, as far as they are not held back here for the lyrics.
    #[test]
    fn plain_covers_give_the_colours_of_apple_music() {
        let hwnd = make_host_window();
        let mut renderer = D2DRenderer::new(hwnd, 480, 360, 1.0).expect("D2DRenderer::new");
        let mut shown = |rgb: [u8; 3]| {
            let url = format!("https://example.com/{rgb:?}.png");
            upload_solid(&mut renderer, &url, [rgb[2], rgb[1], rgb[0]]);
            draw_page(&mut renderer, Some(&url));
            if let Some(gpu) = renderer.lyrics_backdrop_gpu.as_mut() {
                gpu.finish_crossfade();
            }
            renderer.mesh_cover_fade.started = None;
            let [b, g, r] = draw_page(&mut renderer, Some(&url));
            renderer.lyrics_backdrop_gpu.is_some().then_some([r, g, b])
        };
        for (cover, apple) in [
            ([128, 128, 128], [84.0, 84.0, 84.0]),
            ([64, 64, 64], [42.0, 42.0, 42.0]),
            ([224, 48, 48], [185.0, 18.0, 18.0]),
            ([48, 160, 80], [18.0, 152.0, 18.0]),
            ([48, 80, 208], [18.0, 46.0, 185.0]),
        ] {
            let Some(ours) = shown(cover) else { return };
            for c in 0..3 {
                assert!((ours[c] - apple[c]).abs() < 5.0, "{cover:?}: {ours:?}, not {apple:?}");
            }
        }
        // The brighter the cover, the brighter the page, and white text stays readable on it.
        let linear = |v: f64| ((v / 255.0 + 0.055) / 1.055).powf(2.4);
        let mut last = 0.0;
        for cover in [[128; 3], [191; 3], [221; 3], [255; 3], [255, 255, 0], [0, 255, 255]] {
            let [r, g, b] = shown(cover).unwrap();
            let luminance = 0.2126 * linear(r) + 0.7152 * linear(g) + 0.0722 * linear(b);
            assert!(1.05 / (luminance + 0.05) >= 2.5, "{cover:?}: {r} {g} {b}");
            if cover[0] == cover[2] {
                assert!(r > last, "{cover:?}: {r} after {last}");
                last = r;
            }
        }
        drop(renderer);
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
    }

    #[test]
    fn lyrics_blossom_backdrop_modes_antiflash_and_png_proofs() {
        let hwnd = make_host_window();
        let mut renderer = D2DRenderer::new(hwnd, 960, 600, 1.5).expect("D2DRenderer::new");
        let proof_dir = std::env::var("AM_LIGHT_PROOF_DIR")
            .ok()
            .map(std::path::PathBuf::from);
        if let Some(ref d) = proof_dir {
            let _ = std::fs::create_dir_all(d);
        }

        upload_art(&mut renderer);
        let pal = palette();
        let win_rect = RectF::new(0.0, 0.0, 640.0, 400.0);

        let draw_cfg = |r: &mut D2DRenderer,
                        wr: RectF,
                        key: Option<&str>,
                        has_lyr: bool,
                        bands: [f32; 3],
                        cfg: &LyricsBackdropConfig,
                        png: Option<&str>| {
            r.begin_draw(Color::rgb(10, 10, 14));
            assert!(r.draw_lyrics_blossom_backdrop(
                wr,
                key,
                key.is_some(),
                has_lyr,
                1.0 / 60.0,
                bands,
                &pal,
                cfg,
                false,
            ));
            unsafe {
                assert!(r.dc.EndDraw(None, None).is_ok());
            }
            if let (Some(d), Some(name)) = (&proof_dir, png) {
                r.save_backbuffer_to_png(&d.join(name)).expect("save proof png");
            }
        };

        let mut cfg = LyricsBackdropConfig {
            mesh_preset: 1,
            ..Default::default()
        };
        draw_cfg(&mut renderer, win_rect, Some(ART_URL), true, [0.55, 0.35, 0.40], &cfg, Some("01_blossom_land_9x9_p1.png"));
        assert_eq!(renderer.lyrics_aurora_bake_seq(), 1);

        if let Some(ref gpu) = renderer.lyrics_backdrop_gpu {
            let p0 = gpu.active_preset();
            renderer.notify_lyrics_page_entered(42);
            let p1 = renderer.lyrics_backdrop_gpu.as_ref().unwrap().active_preset();
            assert_ne!(p0, p1, "preset must rotate on lyrics page entry");
        }

        cfg.stage = BackdropStageView::Raw3Layer;
        draw_cfg(&mut renderer, win_rect, Some(ART_URL), true, [0.2, 0.2, 0.2], &cfg, Some("02_blossom_raw3layer.png"));
        cfg.stage = BackdropStageView::Blur;
        draw_cfg(&mut renderer, win_rect, Some(ART_URL), true, [0.2, 0.2, 0.2], &cfg, Some("03_blossom_blurred.png"));
        cfg.stage = BackdropStageView::Split;
        cfg.wireframe = true;
        draw_cfg(&mut renderer, win_rect, Some(ART_URL), true, [0.2, 0.2, 0.2], &cfg, Some("04_blossom_split_wire.png"));

        cfg.stage = BackdropStageView::Final;
        cfg.wireframe = false;
        cfg.retro_style = true;
        draw_cfg(&mut renderer, win_rect, Some(ART_URL), true, [0.6, 0.5, 0.4], &cfg, Some("05_blossom_retro.png"));

        cfg.retro_style = false;
        cfg.portrait_scrim = true;
        cfg.mesh_preset = 1;
        renderer.resize(405, 810, 1.5);
        draw_cfg(&mut renderer, RectF::new(0.0, 0.0, 270.0, 540.0), Some(ART_URL), true, [0.2, 0.2, 0.2], &cfg, Some("06_blossom_portrait_6x6_p1.png"));

        renderer.resize(960, 600, 1.5);
        cfg.portrait_scrim = false;
        const WHITE_URL: &str = "https://example.com/pure-white-cover.png";
        let white_px = vec![255u8; 64 * 64 * 4];
        assert!(renderer.upload_decoded_artwork(
            WHITE_URL.to_string(),
            DecodedArtworkCpu {
                pixels: white_px,
                width: 64,
                height: 64,
                palette: [Color::rgb(255, 255, 255); 4],
            },
            true,
        ));
        draw_cfg(&mut renderer, win_rect, Some(WHITE_URL), true, [0.0; 3], &cfg, None);
        renderer.finish_lyrics_backdrop_crossfade();
        draw_cfg(&mut renderer, win_rect, Some(WHITE_URL), true, [0.0; 3], &cfg, Some("07_blossom_white_scrim50.png"));

        let (bw, bh, px) = renderer.readback_backbuffer_bgra().expect("readback white");
        let mut luma_sum = 0.0f64;
        let mut n = 0.0f64;
        for y in (16..bh.saturating_sub(16)).step_by(4) {
            for x in (16..bw.saturating_sub(16)).step_by(4) {
                let i = ((y * bw + x) * 4) as usize;
                luma_sum += 0.2126 * (px[i + 2] as f64 / 255.0)
                    + 0.7152 * (px[i + 1] as f64 / 255.0)
                    + 0.0722 * (px[i] as f64 / 255.0);
                n += 1.0;
            }
        }
        let mean_luma = luma_sum / n.max(1.0);
        assert!(mean_luma < 0.65, "white cover overexposed: mean_luma={mean_luma:.3}");

        // Legacy lightweight 8-bit mesh still draws cleanly alongside Blossom.
        renderer.begin_draw(Color::rgb(10, 10, 14));
        assert!(renderer.draw_lyrics_backdrop_unified(
            win_rect,
            LyricsBackdropStyle::Lightweight,
            Some(ART_URL),
            true,
            true,
            1.0 / 60.0,
            1.2,
            [0.3, 0.2, 0.1],
            &pal,
            &cfg,
            false,
            None,
        ));
        unsafe {
            assert!(renderer.dc.EndDraw(None, None).is_ok());
        }

        assert_eq!(renderer.total_d2d_end_draw_errors(), 0);
        drop(renderer);
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
    }
}
