//! Supply album art for the Windows taskbar thumbnail, Alt+Tab switcher, and Aero Peek,
//! controlled by `UserSettings::taskbar_album_art_preview` and independent of the thumbnail toolbar.
//!
//! Uses a compact CPU-side BGRA thumbnail (`CpuArtworkThumb`) so no Direct2D/DXGI COM handles
//! are retained in thread-local storage across `WM_DESTROY` and `WM_DWMSENDICONICTHUMBNAIL` never
//! touches `ID2D1DeviceContext` re-entrantly during `BeginDraw`/`EndDraw`.

use std::{
    cell::RefCell,
    mem::size_of,
    sync::Arc,
    time::{Duration, Instant},
};

use windows::Win32::{
    Foundation::{HWND, LPARAM},
    Graphics::{
        Dwm::{
            DwmInvalidateIconicBitmaps, DwmSetIconicLivePreviewBitmap, DwmSetIconicThumbnail,
            DwmSetWindowAttribute, DWMWA_FORCE_ICONIC_REPRESENTATION, DWMWA_HAS_ICONIC_BITMAP,
        },
        Gdi::{CreateDIBSection, DeleteObject, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS},
    },
    UI::WindowsAndMessaging::{GetWindowPlacement, WINDOWPLACEMENT},
};

use crate::d2d_renderer::CpuArtworkThumb;

const HOLD_COVER_DURATION: Duration = Duration::from_secs(2);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SyncAction {
    None,
    Disable,
    EnableAndInvalidate,
    Invalidate,
}

#[derive(Default)]
struct PreviewState {
    enabled: bool,
    cover: Option<Arc<CpuArtworkThumb>>,
    missing_since: Option<Instant>,
}

fn same_cover(a: Option<&Arc<CpuArtworkThumb>>, b: Option<&Arc<CpuArtworkThumb>>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(x), Some(y)) => {
            Arc::ptr_eq(x, y) || (x.stem == y.stem && x.width == y.width && x.height == y.height)
        }
        _ => false,
    }
}

impl PreviewState {
    fn update(
        &mut self,
        want_enabled: bool,
        cover: Option<Arc<CpuArtworkThumb>>,
        now: Instant,
    ) -> SyncAction {
        if !want_enabled {
            self.missing_since = None;
            self.cover = None;
            if self.enabled {
                self.enabled = false;
                return SyncAction::Disable;
            }
            return SyncAction::None;
        }

        // Wait until the first cover loads before switching Explorer out of live window preview,
        // matching PR #37's startup behavior; once active, stay in square iconic mode across track
        // transitions so Explorer never stretches the next cover to the window's aspect ratio.
        if !self.enabled && cover.is_none() {
            return SyncAction::None;
        }

        if cover.is_none() && self.cover.is_some() {
            let since = *self.missing_since.get_or_insert(now);
            if now.saturating_duration_since(since) < HOLD_COVER_DURATION {
                return SyncAction::None;
            }
            self.missing_since = None;
            self.cover = None;
            return SyncAction::Invalidate;
        }

        self.missing_since = None;
        if self.enabled && same_cover(self.cover.as_ref(), cover.as_ref()) {
            return SyncAction::None;
        }
        let first = !self.enabled;
        self.cover = cover;
        self.enabled = true;
        if first {
            SyncAction::EnableAndInvalidate
        } else {
            SyncAction::Invalidate
        }
    }
}

thread_local! {
    static PREVIEW: RefCell<PreviewState> = RefCell::new(PreviewState::default());
}

unsafe fn set_dwm_bool(
    hwnd: HWND,
    attr: windows::Win32::Graphics::Dwm::DWMWINDOWATTRIBUTE,
    on: bool,
) {
    let value: i32 = if on { 1 } else { 0 };
    let _ = DwmSetWindowAttribute(
        hwnd,
        attr,
        std::ptr::from_ref(&value).cast(),
        size_of::<i32>() as u32,
    );
}

unsafe fn apply_enable_and_invalidate(hwnd: HWND) {
    set_dwm_bool(hwnd, DWMWA_HAS_ICONIC_BITMAP, true);
    set_dwm_bool(hwnd, DWMWA_FORCE_ICONIC_REPRESENTATION, true);
    let _ = DwmInvalidateIconicBitmaps(hwnd);
}

unsafe fn apply_disable(hwnd: HWND) {
    set_dwm_bool(hwnd, DWMWA_FORCE_ICONIC_REPRESENTATION, false);
    set_dwm_bool(hwnd, DWMWA_HAS_ICONIC_BITMAP, false);
}

pub(super) fn sync(hwnd: HWND, enabled: bool, cover: Option<Arc<CpuArtworkThumb>>) {
    let action = PREVIEW.with(|slot| {
        let Ok(mut state) = slot.try_borrow_mut() else {
            return SyncAction::None;
        };
        state.update(enabled, cover, Instant::now())
    });
    // Release the borrow before calling DWM, which can send WM_DWMSENDICONICTHUMBNAIL synchronously.
    unsafe {
        match action {
            SyncAction::None => {}
            SyncAction::Disable => apply_disable(hwnd),
            SyncAction::EnableAndInvalidate => apply_enable_and_invalidate(hwnd),
            SyncAction::Invalidate => {
                let _ = DwmInvalidateIconicBitmaps(hwnd);
            }
        }
    }
}

pub(super) fn on_taskbar_created(hwnd: HWND) {
    let enabled = PREVIEW.with(|slot| slot.try_borrow().is_ok_and(|s| s.enabled));
    if enabled {
        unsafe {
            apply_enable_and_invalidate(hwnd);
        }
    }
}

pub(super) fn shutdown() {
    PREVIEW.with(|slot| {
        if let Ok(mut state) = slot.try_borrow_mut() {
            *state = PreviewState::default();
        }
    });
}

fn canvas_side(bounds: usize) -> usize {
    ((bounds >> 16) & 0xFFFF).min(bounds & 0xFFFF).min(1024)
}

fn fit(width: usize, height: usize, side: usize) -> Option<(usize, usize)> {
    if width == 0 || height == 0 || side == 0 {
        return None;
    }
    Some(if side * height <= side * width {
        (side, (height * side / width).max(1))
    } else {
        ((width * side / height).max(1), side)
    })
}

fn bg_color_from_cover(cover: Option<&CpuArtworkThumb>) -> u32 {
    let Some(c) = cover else {
        return 0xFF22_2224;
    };
    let p = c.palette[0];
    let blend = |ch: f32, base: f32| -> u32 {
        let v = if ch.is_finite() { ch.clamp(0.0, 1.0) } else { 0.0 };
        ((base + (v * 255.0 - base) * 0.22).round().clamp(0.0, 255.0)) as u32
    };
    let r = blend(p.r, 0x16 as f32);
    let g = blend(p.g, 0x16 as f32);
    let b = blend(p.b, 0x1A as f32);
    0xFF00_0000 | (r << 16) | (g << 8) | b
}

fn render_cover_to_square_buf(cover: Option<&CpuArtworkThumb>, side: usize, dst: &mut [u32]) {
    dst.fill(bg_color_from_cover(cover));
    let Some(c) = cover else {
        return;
    };
    let (sw, sh) = (c.width as usize, c.height as usize);
    let Some(need) = sw.checked_mul(sh).and_then(|n| n.checked_mul(4)) else {
        return;
    };
    if c.bgra.len() < need {
        return;
    }
    let Some((w, h)) = fit(sw, sh, side) else {
        return;
    };
    let left = (side - w) / 2;
    let top = (side - h) / 2;
    let src = &c.bgra;

    if sw >= w && sh >= h {
        // Area box filter when shrinking to keep album typography smooth and anti-aliased.
        for dy in 0..h {
            let y0 = (dy * sh) / h;
            let y1 = (((dy + 1) * sh + h - 1) / h).max(y0 + 1).min(sh);
            let row = &mut dst[(top + dy) * side + left..(top + dy) * side + left + w];
            for (dx, px) in row.iter_mut().enumerate() {
                let x0 = (dx * sw) / w;
                let x1 = (((dx + 1) * sw + w - 1) / w).max(x0 + 1).min(sw);
                let mut sb = 0u64;
                let mut sg = 0u64;
                let mut sr = 0u64;
                let mut count = 0u64;
                for sy in y0..y1 {
                    let row_off = sy * sw * 4;
                    for sx in x0..x1 {
                        let o = row_off + sx * 4;
                        sb += u64::from(src[o]);
                        sg += u64::from(src[o + 1]);
                        sr += u64::from(src[o + 2]);
                        count += 1;
                    }
                }
                let half = count / 2;
                let b = ((sb + half) / count) as u32;
                let g = ((sg + half) / count) as u32;
                let r = ((sr + half) / count) as u32;
                *px = 0xFF00_0000 | (r << 16) | (g << 8) | b;
            }
        }
    } else {
        // Fixed-point bilinear interpolation with exact right/bottom edges when upsampling.
        let max_x = sw.saturating_sub(1);
        let max_y = sh.saturating_sub(1);
        let mut x_lut: Vec<(usize, usize, u32)> = Vec::with_capacity(w);
        for dx in 0..w {
            let fx = if w > 1 {
                ((dx as u64 * max_x as u64) << 16) / ((w - 1) as u64)
            } else {
                0
            };
            let x0 = ((fx >> 16) as usize).min(max_x);
            let x1 = (x0 + 1).min(max_x);
            let wx = ((fx >> 8) & 0xFF) as u32;
            x_lut.push((x0 * 4, x1 * 4, wx));
        }
        for dy in 0..h {
            let fy = if h > 1 {
                ((dy as u64 * max_y as u64) << 16) / ((h - 1) as u64)
            } else {
                0
            };
            let y0 = ((fy >> 16) as usize).min(max_y);
            let y1 = (y0 + 1).min(max_y);
            let wy = ((fy >> 8) & 0xFF) as u32;
            let iwy = 256 - wy;
            let row0 = &src[y0 * sw * 4..(y0 + 1) * sw * 4];
            let row1 = &src[y1 * sw * 4..(y1 + 1) * sw * 4];
            let row = &mut dst[(top + dy) * side + left..(top + dy) * side + left + w];
            for (px, &(o0, o1, wx)) in row.iter_mut().zip(x_lut.iter()) {
                let iwx = 256 - wx;
                let sample = |ch: usize| -> u32 {
                    let top_v = u32::from(row0[o0 + ch]) * iwx + u32::from(row0[o1 + ch]) * wx;
                    let bot_v = u32::from(row1[o0 + ch]) * iwx + u32::from(row1[o1 + ch]) * wx;
                    ((top_v * iwy + bot_v * wy + 32768) >> 16).min(255)
                };
                let b = sample(0);
                let g = sample(1);
                let r = sample(2);
                *px = 0xFF00_0000 | (r << 16) | (g << 8) | b;
            }
        }
    }
}

unsafe fn create_square_dib_and_send<F>(
    side: usize,
    cover: Option<&CpuArtworkThumb>,
    send: F,
) -> Option<()>
where
    F: FnOnce(windows::Win32::Graphics::Gdi::HBITMAP) -> windows::core::Result<()>,
{
    if side == 0 {
        return None;
    }
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: side as i32,
            biHeight: -(side as i32),
            biPlanes: 1,
            biBitCount: 32,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut bits = std::ptr::null_mut();
    let dib = CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut bits, None, 0).ok()?;
    let ok = if !bits.is_null() {
        let dst = std::slice::from_raw_parts_mut(bits.cast::<u32>(), side * side);
        render_cover_to_square_buf(cover, side, dst);
        send(dib).ok()
    } else {
        None
    };
    let _ = DeleteObject(dib.into());
    ok
}

/// Handles `WM_DWMSENDICONICTHUMBNAIL` (Taskbar hover thumbnail & Alt+Tab switcher).
pub(super) fn show(hwnd: HWND, bounds: LPARAM) -> Option<()> {
    let cover = PREVIEW.with(|slot| slot.try_borrow().ok().and_then(|s| s.cover.clone()));
    let side = canvas_side(bounds.0 as usize);
    unsafe {
        create_square_dib_and_send(side, cover.as_deref(), |dib| {
            DwmSetIconicThumbnail(hwnd, dib, 0)
        })
    }
}

/// Handles `WM_DWMSENDICONICLIVEPREVIEWBITMAP` (Aero Peek hover on the taskbar thumbnail card).
pub(super) fn show_live_preview(hwnd: HWND) -> Option<()> {
    let cover = PREVIEW.with(|slot| slot.try_borrow().ok().and_then(|s| s.cover.clone()));
    let (rw, rh) = unsafe {
        let mut wp = WINDOWPLACEMENT {
            length: size_of::<WINDOWPLACEMENT>() as u32,
            ..Default::default()
        };
        if GetWindowPlacement(hwnd, &mut wp).is_ok() {
            let w = (wp.rcNormalPosition.right - wp.rcNormalPosition.left).max(1) as usize;
            let h = (wp.rcNormalPosition.bottom - wp.rcNormalPosition.top).max(1) as usize;
            (w, h)
        } else {
            (640, 480)
        }
    };
    let side = rw.min(rh).clamp(160, 480).min(rw.min(rh));
    unsafe {
        create_square_dib_and_send(side, cover.as_deref(), |dib| {
            DwmSetIconicLivePreviewBitmap(hwnd, dib, None, 0)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::Color;

    fn sample_thumb(stem: &str, w: u32, h: u32, bgra: Vec<u8>, p0: Color) -> Arc<CpuArtworkThumb> {
        Arc::new(CpuArtworkThumb {
            stem: stem.to_string(),
            width: w,
            height: h,
            bgra,
            palette: [p0, p0, p0, p0],
        })
    }

    #[test]
    fn fits_dwm_bounds_without_distorting_artwork() {
        let bounds = (240 << 16) | 160;
        let side = canvas_side(bounds);
        assert_eq!(side, 160);
        assert_eq!(canvas_side((160 << 16) | 240), 160);
        assert_eq!(fit(600, 600, side), Some((160, 160)));
        assert_eq!(fit(800, 400, side), Some((160, 80)));
        assert_eq!(fit(400, 800, side), Some((80, 160)));
        assert_eq!(fit(400, 800, 0), None);
    }

    #[test]
    fn smooth_resample_averages_boxes_and_keeps_opaque_edges() {
        let mut src = Vec::with_capacity(4 * 4 * 4);
        for y in 0..4u32 {
            for x in 0..4u32 {
                let v = if (x + y) % 2 == 0 { 0u8 } else { 255u8 };
                src.extend_from_slice(&[v, v, v, 0]);
            }
        }
        let thumb = sample_thumb("check", 4, 4, src, Color::rgb(200, 80, 40));
        let mut dst = vec![0u32; 4];
        render_cover_to_square_buf(Some(&thumb), 2, &mut dst);
        for px in dst {
            assert_eq!(px >> 24, 0xFF);
            assert_eq!(((px >> 16) & 0xFF, (px >> 8) & 0xFF, px & 0xFF), (128, 128, 128));
        }

        // Upsampling 2x2 -> 4x4 keeps bottom-right exact white
        let up_src = vec![
            0, 0, 0, 255, 0, 0, 200, 255,
            0, 100, 0, 255, 255, 255, 255, 255,
        ];
        let up_thumb = sample_thumb("up", 2, 2, up_src, Color::rgb(10, 10, 10));
        let mut up_dst = vec![0u32; 16];
        render_cover_to_square_buf(Some(&up_thumb), 4, &mut up_dst);
        assert_eq!(up_dst[0], 0xFF00_0000);
        assert_eq!(up_dst[15], 0xFFFF_FFFF);
    }

    #[test]
    fn preview_state_machine_respects_setting_toggle_and_holds_cover_for_2s() {
        let mut st = PreviewState::default();
        let t0 = Instant::now();
        let c1 = sample_thumb("s1", 1, 1, vec![10, 20, 30, 255], Color::rgb(30, 20, 10));
        let c2 = sample_thumb("s2", 1, 1, vec![40, 50, 60, 255], Color::rgb(60, 50, 40));

        // Startup with toggle ON but no cover yet waits until the first cover arrives.
        assert_eq!(st.update(true, None, t0), SyncAction::None);
        assert!(!st.enabled);

        // First cover enables iconic mode.
        assert_eq!(
            st.update(true, Some(Arc::clone(&c1)), t0),
            SyncAction::EnableAndInvalidate
        );
        assert!(st.enabled);
        assert_eq!(st.update(true, Some(Arc::clone(&c1)), t0), SyncAction::None);

        // Cover temporarily missing during track switch holds c1 for < 2s.
        assert_eq!(
            st.update(true, None, t0 + Duration::from_millis(500)),
            SyncAction::None
        );
        assert_eq!(st.cover.as_deref().map(|c| c.stem.as_str()), Some("s1"));
        assert_eq!(
            st.update(true, None, t0 + Duration::from_millis(2499)),
            SyncAction::None
        );
        // Past 2s, drops to dark placeholder and invalidates.
        assert_eq!(
            st.update(true, None, t0 + Duration::from_millis(2500)),
            SyncAction::Invalidate
        );
        assert!(st.cover.is_none());

        // New cover arrives -> invalidates.
        assert_eq!(
            st.update(true, Some(Arc::clone(&c2)), t0 + Duration::from_secs(3)),
            SyncAction::Invalidate
        );

        // User turns setting OFF -> disables immediately and clears cover.
        assert_eq!(
            st.update(false, Some(Arc::clone(&c2)), t0 + Duration::from_secs(4)),
            SyncAction::Disable
        );
        assert!(!st.enabled && st.cover.is_none());
        assert_eq!(
            st.update(false, Some(Arc::clone(&c2)), t0 + Duration::from_secs(5)),
            SyncAction::None
        );

        // User turns setting ON again -> immediately re-enables with active cover.
        assert_eq!(
            st.update(true, Some(Arc::clone(&c2)), t0 + Duration::from_secs(6)),
            SyncAction::EnableAndInvalidate
        );
        assert!(st.enabled);
    }
}
