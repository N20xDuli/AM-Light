//! Previous / play / next below the window's preview in the taskbar, as Apple Music has them.
//!
//! Windows announces a new taskbar button with the registered `TaskbarButtonCreated` message (also
//! after the window comes back from the tray and after Explorer restarts). The buttons are added
//! then; afterwards [`sync`] only talks to the taskbar when something visible has changed.

use std::cell::RefCell;
use std::sync::OnceLock;

use windows::core::{w, BOOL};
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Gdi::{CreateBitmap, DeleteObject};
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
use windows::Win32::UI::Shell::{
    ITaskbarList3, TaskbarList, THBF_DISABLED, THBF_ENABLED, THB_FLAGS, THB_ICON, THB_TOOLTIP,
    THUMBBUTTON,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateIconIndirect, DestroyIcon, GetSystemMetrics, RegisterWindowMessageW, HICON, ICONINFO,
    SM_CXSMICON,
};

use crate::i18n::{active_resolved_language, translate_ui_text, ResolvedLang};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TaskbarButton {
    Prev,
    PlayPause,
    Next,
}

impl TaskbarButton {
    const ALL: [Self; 3] = [Self::Prev, Self::PlayPause, Self::Next];

    const fn id(self) -> u32 {
        match self {
            Self::Prev => 40021,
            Self::PlayPause => 40022,
            Self::Next => 40023,
        }
    }

    /// The clicked button, from the `wparam` of `WM_COMMAND`.
    pub fn from_command(wparam: usize) -> Option<Self> {
        const THBN_CLICKED: usize = 0x1800;
        if (wparam >> 16) & 0xFFFF != THBN_CLICKED {
            return None;
        }
        Self::ALL
            .into_iter()
            .find(|b| b.id() as usize == wparam & 0xFFFF)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Shown {
    playing: bool,
    has_song: bool,
    light: bool,
    lang: ResolvedLang,
    outdated: bool,
}

struct Buttons {
    list: ITaskbarList3,
    shown: Option<Shown>,
    icons: Vec<HICON>,
}

impl Drop for Buttons {
    fn drop(&mut self) {
        for icon in self.icons.drain(..) {
            unsafe {
                let _ = DestroyIcon(icon);
            }
        }
    }
}

thread_local! {
    static BUTTONS: RefCell<Option<Buttons>> = const { RefCell::new(None) };
}

pub fn is_created_message(msg: u32) -> bool {
    static CREATED: OnceLock<u32> = OnceLock::new();
    let id = *CREATED.get_or_init(|| unsafe { RegisterWindowMessageW(w!("TaskbarButtonCreated")) });
    id != 0 && msg == id
}

/// Called for [`is_created_message`]: the next [`sync`] adds the buttons to the new taskbar button.
pub fn on_created() {
    let list = unsafe {
        CoCreateInstance::<_, ITaskbarList3>(&TaskbarList, None, CLSCTX_INPROC_SERVER)
            .and_then(|list| list.HrInit().map(|()| list))
    };
    BUTTONS.with(|cell| {
        // Talking to the taskbar can let another message in: never borrow twice.
        if let Ok(mut slot) = cell.try_borrow_mut() {
            *slot = list.ok().map(|list| Buttons {
                list,
                shown: None,
                icons: Vec::new(),
            });
        }
    });
}

/// Called when a colour setting of Windows changed: the pictures have to suit the taskbar.
pub fn on_colors_changed() {
    BUTTONS.with(|cell| {
        if let Ok(mut slot) = cell.try_borrow_mut() {
            if let Some(shown) = slot.as_mut().and_then(|state| state.shown.as_mut()) {
                shown.outdated = shown.light != taskbar_is_light();
            }
        }
    });
}

/// Cheap when nothing changed, so it can run once per loop turn.
pub fn sync(hwnd: HWND, playing: bool, has_song: bool) {
    BUTTONS.with(|cell| {
        let Ok(mut slot) = cell.try_borrow_mut() else {
            return;
        };
        let Some(state) = slot.as_mut() else {
            return;
        };
        let lang = active_resolved_language();
        if state
            .shown
            .is_some_and(|s| !s.outdated && (s.playing, s.has_song, s.lang) == (playing, has_song, lang))
        {
            return;
        }
        let next = Shown {
            playing,
            has_song,
            light: taskbar_is_light(),
            lang,
            outdated: false,
        };
        let size = unsafe { GetSystemMetrics(SM_CXSMICON) }.clamp(16, 64) as usize;
        let mut icons = Vec::with_capacity(TaskbarButton::ALL.len());
        let buttons = TaskbarButton::ALL.map(|b| {
            let icon = make_icon(b, playing, size, next.light).unwrap_or_default();
            icons.push(icon);
            let label = translate_ui_text(match b {
                TaskbarButton::Prev => "上一首",
                TaskbarButton::PlayPause if playing => "暂停",
                TaskbarButton::PlayPause => "播放",
                TaskbarButton::Next => "下一首",
            });
            let mut tip = [0u16; 260];
            for (dst, src) in tip.iter_mut().take(259).zip(label.encode_utf16()) {
                *dst = src;
            }
            let usable = has_song || b == TaskbarButton::PlayPause;
            THUMBBUTTON {
                dwMask: THB_ICON | THB_TOOLTIP | THB_FLAGS,
                iId: b.id(),
                hIcon: icon,
                szTip: tip,
                dwFlags: if usable { THBF_ENABLED } else { THBF_DISABLED },
                ..Default::default()
            }
        });
        let _ = unsafe {
            if state.shown.is_none() {
                state.list.ThumbBarAddButtons(hwnd, &buttons)
            } else {
                state.list.ThumbBarUpdateButtons(hwnd, &buttons)
            }
        };
        state.shown = Some(next);
        // The taskbar has copied the new pictures; the previous ones are no longer shown.
        for old in std::mem::replace(&mut state.icons, icons) {
            unsafe {
                let _ = DestroyIcon(old);
            }
        }
    });
}

/// The taskbar has its own light setting, apart from the one for apps.
fn taskbar_is_light() -> bool {
    #[link(name = "advapi32")]
    extern "system" {
        fn RegGetValueW(
            key: isize,
            subkey: *const u16,
            value: *const u16,
            flags: u32,
            kind: *mut u32,
            data: *mut u8,
            len: *mut u32,
        ) -> i32;
    }
    const HKEY_CURRENT_USER: isize = 0x8000_0001u32 as i32 as isize;
    const RRF_RT_REG_DWORD: u32 = 0x10;
    let (mut value, mut len) = (0u32, 4u32);
    let rc = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize").0,
            w!("SystemUsesLightTheme").0,
            RRF_RT_REG_DWORD,
            std::ptr::null_mut(),
            (&mut value as *mut u32).cast(),
            &mut len,
        )
    };
    rc == 0 && value == 1
}

/// The glyph as triangles in the unit square.
fn glyph_triangles(button: TaskbarButton, playing: bool) -> Vec<[(f32, f32); 3]> {
    let rect = |x0: f32, y0: f32, x1: f32, y1: f32| {
        [
            [(x0, y0), (x1, y0), (x1, y1)],
            [(x0, y0), (x1, y1), (x0, y1)],
        ]
    };
    match button {
        TaskbarButton::PlayPause if playing => {
            let mut bars = rect(0.22, 0.16, 0.42, 0.84).to_vec();
            bars.extend(rect(0.58, 0.16, 0.78, 0.84));
            bars
        }
        TaskbarButton::PlayPause => vec![[(0.24, 0.12), (0.24, 0.88), (0.88, 0.5)]],
        TaskbarButton::Next => vec![
            [(0.06, 0.2), (0.06, 0.8), (0.52, 0.5)],
            [(0.48, 0.2), (0.48, 0.8), (0.94, 0.5)],
        ],
        TaskbarButton::Prev => vec![
            [(0.94, 0.2), (0.94, 0.8), (0.48, 0.5)],
            [(0.52, 0.2), (0.52, 0.8), (0.06, 0.5)],
        ],
    }
}

/// Antialiased coverage of the glyph, one byte per pixel.
fn glyph_coverage(button: TaskbarButton, playing: bool, size: usize) -> Vec<u8> {
    const SUB: usize = 4;
    let triangles = glyph_triangles(button, playing);
    let inside = |x: f32, y: f32| {
        triangles.iter().any(|t| {
            let side = |a: (f32, f32), b: (f32, f32)| (b.0 - a.0) * (y - a.1) - (b.1 - a.1) * (x - a.0);
            let (s0, s1, s2) = (side(t[0], t[1]), side(t[1], t[2]), side(t[2], t[0]));
            (s0 >= 0.0 && s1 >= 0.0 && s2 >= 0.0) || (s0 <= 0.0 && s1 <= 0.0 && s2 <= 0.0)
        })
    };
    let step = 1.0 / (size * SUB) as f32;
    let mut out = vec![0u8; size * size];
    for (i, px) in out.iter_mut().enumerate() {
        let (col, row) = (i % size, i / size);
        let hits = (0..SUB * SUB)
            .filter(|k| {
                let x = ((col * SUB + k % SUB) as f32 + 0.5) * step;
                let y = ((row * SUB + k / SUB) as f32 + 0.5) * step;
                inside(x, y)
            })
            .count();
        *px = (hits * 255 / (SUB * SUB)) as u8;
    }
    out
}

fn make_icon(button: TaskbarButton, playing: bool, size: usize, light: bool) -> Option<HICON> {
    let ink = if light { 0x20 } else { 0xFF };
    let pixels: Vec<u8> = glyph_coverage(button, playing, size)
        .into_iter()
        .flat_map(|a| [ink, ink, ink, a])
        .collect();
    let mask = vec![0u8; size.div_ceil(16) * 2 * size];
    let n = size as i32;
    unsafe {
        let color = CreateBitmap(n, n, 1, 32, Some(pixels.as_ptr().cast()));
        let mask = CreateBitmap(n, n, 1, 1, Some(mask.as_ptr().cast()));
        let icon = CreateIconIndirect(&ICONINFO {
            fIcon: BOOL(1),
            xHotspot: 0,
            yHotspot: 0,
            hbmMask: mask,
            hbmColor: color,
        });
        let _ = DeleteObject(color.into());
        let _ = DeleteObject(mask.into());
        icon.ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clicks_map_to_their_buttons_and_other_commands_do_not() {
        for b in TaskbarButton::ALL {
            let clicked = (0x1800usize << 16) | b.id() as usize;
            assert_eq!(TaskbarButton::from_command(clicked), Some(b));
            assert_eq!(TaskbarButton::from_command(b.id() as usize), None, "not a taskbar click");
        }
        assert_eq!(TaskbarButton::from_command((0x1800 << 16) | 1), None);
    }

    #[test]
    fn glyphs_are_centred_and_prev_mirrors_next() {
        for size in [16usize, 24, 40] {
            let next = glyph_coverage(TaskbarButton::Next, false, size);
            let prev = glyph_coverage(TaskbarButton::Prev, false, size);
            let ink = |v: &[u8]| v.iter().map(|&a| a as usize).sum::<usize>();
            assert!(ink(&next) > size * size * 255 / 5, "visible at {size}px");
            for row in 0..size {
                for col in 0..size {
                    let (a, b) = (next[row * size + col], prev[row * size + size - 1 - col]);
                    assert!(a.abs_diff(b) <= 32, "{size}px {col},{row}: {a} {b}");
                }
            }
            let play = glyph_coverage(TaskbarButton::PlayPause, false, size);
            let pause = glyph_coverage(TaskbarButton::PlayPause, true, size);
            assert_ne!(play, pause);
            assert_eq!(pause[size / 2 * size + size / 2], 0, "gap between the bars");
        }
    }
}
