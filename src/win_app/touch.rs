//! Finger panning. Windows reports it as pan gestures; left alone, a finger would only drag the
//! mouse and no list would scroll. The `windows` crate keeps these calls behind a feature that is
//! not enabled here.
use windows::core::BOOL;
use windows::Win32::Foundation::{HWND, LPARAM, POINTS};

pub(super) const WM_GESTURE: u32 = 0x0119;
const GID_PAN: u32 = 4;
const GF_BEGIN: u32 = 1;
const GF_END: u32 = 4;

/// `GESTUREINFO` of winuser.h.
#[repr(C)]
#[derive(Default)]
struct GestureInfo {
    size: u32,
    flags: u32,
    id: u32,
    target: HWND,
    location: POINTS,
    instance: u32,
    sequence: u32,
    arguments: u64,
    extra_size: u32,
}

#[link(name = "user32")]
extern "system" {
    fn GetGestureInfo(handle: isize, info: *mut GestureInfo) -> BOOL;
    fn CloseGestureInfoHandle(handle: isize) -> BOOL;
}

/// One step of a pan, in screen pixels.
pub(super) struct Pan {
    pub x: i32,
    pub y: i32,
    pub begins: bool,
    pub ends: bool,
}

/// Reads a `WM_GESTURE` message. `None` for other gestures, which belong to `DefWindowProcW`;
/// otherwise the message is used up.
pub(super) unsafe fn read_pan(lparam: LPARAM) -> Option<Pan> {
    let mut info = GestureInfo {
        size: std::mem::size_of::<GestureInfo>() as u32,
        ..Default::default()
    };
    if !GetGestureInfo(lparam.0, &mut info).as_bool() || info.id != GID_PAN {
        return None;
    }
    let _ = CloseGestureInfoHandle(lparam.0);
    Some(Pan {
        x: i32::from(info.location.x),
        y: i32::from(info.location.y),
        begins: info.flags & GF_BEGIN != 0,
        ends: info.flags & GF_END != 0,
    })
}
