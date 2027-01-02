//! Supply album art on demand, independently of the thumbnail toolbar.
use std::{cell::RefCell, mem::size_of};
use windows::Win32::{
    Foundation::{HWND, LPARAM},
    Graphics::{
        Direct2D::{
            ID2D1Bitmap1, ID2D1DeviceContext, D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
            D2D1_BITMAP_OPTIONS_CPU_READ, D2D1_BITMAP_PROPERTIES1, D2D1_MAP_OPTIONS_READ,
        },
        Dwm::{
            DwmInvalidateIconicBitmaps, DwmSetIconicThumbnail, DwmSetWindowAttribute,
            DWMWA_FORCE_ICONIC_REPRESENTATION, DWMWA_HAS_ICONIC_BITMAP,
        },
        Gdi::{CreateDIBSection, DeleteObject, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS},
    },
};

type Cover = (ID2D1DeviceContext, ID2D1Bitmap1);

#[derive(Default)]
struct Preview {
    enabled: bool,
    cover: Option<Cover>,
    missing_since: Option<std::time::Instant>,
}

thread_local! {
    static PREVIEW: RefCell<Preview> = RefCell::new(Preview::default());
}

// Never switch back to the window surface during a track transition. Explorer
// can otherwise keep the window's aspect ratio for the next album bitmap.
pub(super) fn sync(hwnd: HWND, cover: Option<Cover>) {
    let change = PREVIEW.with(|slot| {
        let mut state = slot.borrow_mut();
        if cover.is_none() && state.cover.is_some() {
            let since = state.missing_since.get_or_insert_with(std::time::Instant::now);
            if since.elapsed() < std::time::Duration::from_secs(2) {
                return None;
            }
        } else {
            state.missing_since = None;
        }
        if state.cover == cover {
            return None;
        }
        state.cover = cover;
        let first = !state.enabled;
        state.enabled = true;
        Some(first)
    });
    // Release the borrow before calling DWM, which can call back synchronously.
    let Some(first) = change else { return };
    unsafe {
        if first {
            let value = 1i32;
            for attr in [DWMWA_HAS_ICONIC_BITMAP, DWMWA_FORCE_ICONIC_REPRESENTATION] {
                let _ = DwmSetWindowAttribute(
                    hwnd,
                    attr,
                    std::ptr::from_ref(&value).cast(),
                    size_of::<i32>() as u32,
                );
            }
        }
        let _ = DwmInvalidateIconicBitmaps(hwnd);
    }
}

fn canvas_side(bounds: usize) -> usize {
    ((bounds >> 16) & 0xffff).min(bounds & 0xffff).min(1024)
}

fn fit(width: usize, height: usize, bounds: usize) -> Option<(usize, usize)> {
    let max_w = canvas_side(bounds);
    let max_h = max_w;
    if width == 0 || height == 0 || max_w == 0 || max_h == 0 {
        return None;
    }
    Some(if max_w * height <= max_h * width {
        (max_w, (height * max_w / width).max(1))
    } else {
        ((width * max_h / height).max(1), max_h)
    })
}

// DWM sends the maximum width in HIWORD and height in LOWORD.
// Only read GPU pixels when Explorer actually requests a preview.
pub(super) fn show(hwnd: HWND, bounds: LPARAM) -> Option<()> {
    let cover = PREVIEW.with(|slot| slot.borrow().cover.clone());
    let bounds = bounds.0 as usize;
    let side = canvas_side(bounds);
    if side == 0 {
        return None;
    }
    unsafe {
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
        let dst = std::slice::from_raw_parts_mut(bits.cast::<u32>(), side * side);
        dst.fill(0xff22_2224);
        if let Some((dc, bitmap)) = cover {
            // Keep the square placeholder even if GPU readback fails.
            let _ = draw_cover(&dc, &bitmap, bounds, dst);
        }
        let result = DwmSetIconicThumbnail(hwnd, dib, 0).ok();
        let _ = DeleteObject(dib.into());
        result
    }
}

fn draw_cover(
    dc: &ID2D1DeviceContext,
    bitmap: &ID2D1Bitmap1,
    bounds: usize,
    dst: &mut [u32],
) -> Option<()> {
    let side = canvas_side(bounds);
    unsafe {
        let size = bitmap.GetPixelSize();
        let (sw, sh) = (size.width as usize, size.height as usize);
        let (w, h) = fit(sw, sh, bounds)?;
        if bitmap.GetPixelFormat().format
            != windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM
        {
            return None;
        }
        let props = D2D1_BITMAP_PROPERTIES1 {
            pixelFormat: bitmap.GetPixelFormat(),
            bitmapOptions: D2D1_BITMAP_OPTIONS_CPU_READ | D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
            dpiX: 96.0,
            dpiY: 96.0,
            ..Default::default()
        };
        let staging = dc.CreateBitmap(size, None, 0, &props).ok()?;
        staging.CopyFromBitmap(None, bitmap, None).ok()?;
        let map = staging.Map(D2D1_MAP_OPTIONS_READ).ok()?;
        let left = (side - w) / 2;
        let top = (side - h) / 2;
        // The renderer uses BGRA8 with ignored alpha. DWM needs opaque pixels.
        for (y, row) in dst.chunks_exact_mut(side).skip(top).take(h).enumerate() {
            let sy = (2 * y + 1) * sh / (2 * h);
            let src = map.bits.add(sy * map.pitch as usize).cast::<u32>();
            for (x, pixel) in row[left..left + w].iter_mut().enumerate() {
                let sx = (2 * x + 1) * sw / (2 * w);
                *pixel = src.add(sx).read_unaligned() | 0xff00_0000;
            }
        }
        let _ = staging.Unmap();
        Some(())
    }
}

#[cfg(test)]
mod tests {
    use super::{canvas_side, fit};

    #[test]
    fn fits_dwm_bounds_without_distorting_artwork() {
        let bounds = (240 << 16) | 160;
        assert_eq!(canvas_side(bounds), 160);
        assert_eq!(canvas_side((160 << 16) | 240), 160);
        assert_eq!(fit(600, 600, bounds), Some((160, 160)));
        assert_eq!(fit(800, 400, bounds), Some((160, 80)));
        assert_eq!(fit(400, 800, bounds), Some((80, 160)));
        assert_eq!(fit(400, 800, 0), None);
    }
}
