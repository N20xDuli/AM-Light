//! Remembers where the main window was and keeps restored windows on a connected monitor.

use serde::{Deserialize, Serialize};

/// Normal (not maximised) window rectangle in physical pixels, plus the state it was left in.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct WindowPlacement {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
    #[serde(default)]
    pub maximized: bool,
    /// DPI scale of the monitor the rectangle was measured on.
    #[serde(default = "default_scale")]
    pub scale: f32,
}

fn default_scale() -> f32 {
    1.0
}

impl WindowPlacement {
    /// Rejects sizes that only a damaged settings file could hold.
    pub fn is_sane(&self) -> bool {
        (200..=32_000).contains(&self.w)
            && (200..=32_000).contains(&self.h)
            && self.x.abs() <= 100_000
            && self.y.abs() <= 100_000
            && (0.5..=8.0).contains(&self.scale)
    }

    /// Size in pixels once the window is on a monitor with `scale`.
    pub fn size_at(&self, scale: f32) -> (i32, i32) {
        let k = scale / self.scale;
        (
            (self.w as f32 * k).round() as i32,
            (self.h as f32 * k).round() as i32,
        )
    }

    /// The same size in the middle of `work` on a monitor with `scale`, for a maximised window.
    pub fn centred_in(&self, work: (i32, i32, i32, i32), scale: f32) -> Self {
        let (left, top, right, bottom) = work;
        let (w, h) = self.size_at(scale);
        let at = ((left + right - w) / 2, (top + bottom - h) / 2);
        let (x, y, w, h) = clamp_into((at.0, at.1, w, h), work);
        Self { x, y, w, h, maximized: true, scale }
    }
}

/// Moves `(x, y, w, h)` inside `work` (`left, top, right, bottom`), shrinking it if it is larger.
pub fn clamp_into(rect: (i32, i32, i32, i32), work: (i32, i32, i32, i32)) -> (i32, i32, i32, i32) {
    let (x, y, w, h) = rect;
    let (left, top, right, bottom) = work;
    let w = w.min(right - left);
    let h = h.min(bottom - top);
    (
        x.clamp(left, (right - w).max(left)),
        y.clamp(top, (bottom - h).max(top)),
        w,
        h,
    )
}

/// Returns `rect` unchanged while its title bar is on some monitor, else a copy moved onto the
/// nearest one.
#[cfg(target_os = "windows")]
pub fn onto_a_monitor(rect: (i32, i32, i32, i32)) -> (i32, i32, i32, i32) {
    use windows::Win32::Foundation::RECT;
    use windows::Win32::Graphics::Gdi::{
        GetMonitorInfoW, MonitorFromRect, MONITORINFO, MONITOR_DEFAULTTONEAREST,
        MONITOR_DEFAULTTONULL,
    };
    let (x, y, w, h) = rect;
    // Ignore the window's edges, so a sliver on screen does not count as reachable.
    let inset = (w / 4).max(0);
    let title = RECT {
        left: x + inset,
        top: y + 8,
        right: x + w - inset,
        bottom: y + 40,
    };
    let full = RECT {
        left: x,
        top: y,
        right: x + w,
        bottom: y + h,
    };
    unsafe {
        if !MonitorFromRect(&title, MONITOR_DEFAULTTONULL).is_invalid() {
            return rect;
        }
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if !GetMonitorInfoW(MonitorFromRect(&full, MONITOR_DEFAULTTONEAREST), &mut info).as_bool() {
            return rect;
        }
        let work = info.rcWork;
        clamp_into(rect, (work.left, work.top, work.right, work.bottom))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WORK: (i32, i32, i32, i32) = (0, 0, 1920, 1040);

    #[test]
    fn clamp_into_moves_and_shrinks_only_as_needed() {
        assert_eq!(clamp_into((100, 80, 1200, 800), WORK), (100, 80, 1200, 800));
        assert_eq!(clamp_into((3000, -900, 1200, 800), WORK), (720, 0, 1200, 800));
        assert_eq!(clamp_into((-50, 10, 4000, 3000), WORK), (0, 0, 1920, 1040));
    }

    #[test]
    fn size_follows_a_dpi_change_and_bad_values_are_rejected() {
        let p = WindowPlacement {
            x: 0,
            y: 0,
            w: 1200,
            h: 800,
            maximized: false,
            scale: 1.0,
        };
        assert_eq!(p.size_at(1.5), (1800, 1200));
        assert!(p.is_sane());
        let moved = p.centred_in((1920, 0, 5760, 2100), 1.5);
        assert_eq!((moved.x, moved.y, moved.w, moved.h), (2940, 450, 1800, 1200));
        assert!(moved.maximized);
        assert_eq!(moved.size_at(1.0), (1200, 800));
        let small = p.centred_in((-1000, 0, 0, 700), 1.0);
        assert_eq!((small.x, small.y, small.w, small.h), (-1000, 0, 1000, 700));
        assert!(!WindowPlacement { w: 0, ..p }.is_sane());
        assert!(!WindowPlacement { scale: f32::NAN, ..p }.is_sane());
        assert!(!WindowPlacement { x: i32::MIN + 1, ..p }.is_sane());
    }

    #[test]
    #[cfg(target_os = "windows")]
    fn a_window_far_from_every_monitor_is_brought_back() {
        let lost = (90_000, 90_000, 900, 700);
        let back = onto_a_monitor(lost);
        assert_ne!(back, lost);
        assert_eq!(onto_a_monitor(back), back);
    }
}
