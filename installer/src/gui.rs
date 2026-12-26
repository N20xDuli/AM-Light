//! The installer's window: native controls (so Tab, Enter, Esc and screen readers work) drawn in
//! the app's style, in light and dark, at any DPI. The installation runs on its own thread.

use super::text::{self, tr, ui_lang};
use super::*;
use std::cell::Cell;
use std::sync::atomic::AtomicBool;

// ---- Win32 ---------------------------------------------------------------------------------

#[repr(C)]
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
struct Rect {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}

#[repr(C)]
struct PaintStruct {
    hdc: *mut c_void,
    erase: i32,
    rc: Rect,
    restore: i32,
    inc_update: i32,
    reserved: [u8; 32],
}

#[repr(C)]
struct NmHdr {
    hwnd_from: *mut c_void,
    id_from: usize,
    code: u32,
}

#[repr(C)]
struct NmCustomDraw {
    hdr: NmHdr,
    stage: u32,
    hdc: *mut c_void,
    rc: Rect,
    item: usize,
    state: u32,
    item_data: isize,
}

#[link(name = "user32")]
extern "system" {
    fn BeginPaint(hwnd: *mut c_void, ps: *mut PaintStruct) -> *mut c_void;
    fn EndPaint(hwnd: *mut c_void, ps: *const PaintStruct) -> i32;
    fn InvalidateRect(hwnd: *mut c_void, rc: *const Rect, erase: i32) -> i32;
    fn GetClientRect(hwnd: *mut c_void, rc: *mut Rect) -> i32;
    fn MoveWindow(hwnd: *mut c_void, x: i32, y: i32, w: i32, h: i32, repaint: i32) -> i32;
    fn SetWindowPos(
        hwnd: *mut c_void,
        after: *mut c_void,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        flags: u32,
    ) -> i32;
    fn AdjustWindowRectExForDpi(rc: *mut Rect, style: u32, menu: i32, ex: u32, dpi: u32) -> i32;
    fn GetDpiForWindow(hwnd: *mut c_void) -> u32;
    fn DrawTextW(hdc: *mut c_void, s: *const u16, n: i32, rc: *mut Rect, format: u32) -> i32;
    fn FillRect(hdc: *mut c_void, rc: *const Rect, brush: *mut c_void) -> i32;
    fn DrawIconEx(
        hdc: *mut c_void,
        x: i32,
        y: i32,
        icon: *mut c_void,
        w: i32,
        h: i32,
        step: u32,
        brush: *mut c_void,
        flags: u32,
    ) -> i32;
    fn LoadImageW(
        inst: *mut c_void,
        name: *const u16,
        kind: u32,
        w: i32,
        h: i32,
        flags: u32,
    ) -> *mut c_void;
    fn DestroyIcon(icon: *mut c_void) -> i32;
    fn IsDialogMessageW(hwnd: *mut c_void, msg: *const MSG) -> i32;
    fn SetFocus(hwnd: *mut c_void) -> *mut c_void;
    fn SetTimer(hwnd: *mut c_void, id: usize, ms: u32, f: *const c_void) -> usize;
    fn KillTimer(hwnd: *mut c_void, id: usize) -> i32;
    fn PostMessageW(hwnd: *mut c_void, msg: u32, w: usize, l: isize) -> i32;
    fn SystemParametersInfoW(action: u32, param: u32, data: *mut c_void, ini: u32) -> i32;
    fn GetSysColor(index: i32) -> u32;
}

#[link(name = "gdi32")]
extern "system" {
    fn CreateSolidBrush(color: u32) -> *mut c_void;
    fn SetBkMode(hdc: *mut c_void, mode: i32) -> i32;
    fn SetBkColor(hdc: *mut c_void, color: u32) -> u32;
    fn SetTextColor(hdc: *mut c_void, color: u32) -> u32;
    fn SelectObject(hdc: *mut c_void, obj: *mut c_void) -> *mut c_void;
    fn CreateCompatibleDC(hdc: *mut c_void) -> *mut c_void;
    fn CreateCompatibleBitmap(hdc: *mut c_void, w: i32, h: i32) -> *mut c_void;
    fn DeleteDC(hdc: *mut c_void) -> i32;
    fn BitBlt(
        dst: *mut c_void,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        src: *mut c_void,
        sx: i32,
        sy: i32,
        rop: u32,
    ) -> i32;
}

#[link(name = "advapi32")]
extern "system" {
    fn RegQueryValueExW(
        key: isize,
        name: *const u16,
        reserved: *mut u32,
        kind: *mut u32,
        data: *mut u8,
        len: *mut u32,
    ) -> i32;
}

#[link(name = "dwmapi")]
extern "system" {
    fn DwmSetWindowAttribute(hwnd: *mut c_void, attr: u32, data: *const c_void, len: u32) -> i32;
}

// GDI+ (part of Windows) for the antialiased shapes that GDI cannot draw.
#[link(name = "gdiplus")]
extern "system" {
    fn GdiplusStartup(token: *mut usize, input: *const GdiplusInput, out: *mut c_void) -> i32;
    fn GdiplusShutdown(token: usize);
    fn GdipCreateFromHDC(hdc: *mut c_void, g: *mut *mut c_void) -> i32;
    fn GdipDeleteGraphics(g: *mut c_void) -> i32;
    fn GdipSetSmoothingMode(g: *mut c_void, mode: i32) -> i32;
    fn GdipSetPixelOffsetMode(g: *mut c_void, mode: i32) -> i32;
    fn GdipCreateSolidFill(argb: u32, brush: *mut *mut c_void) -> i32;
    fn GdipDeleteBrush(brush: *mut c_void) -> i32;
    fn GdipCreatePen1(argb: u32, w: f32, unit: i32, pen: *mut *mut c_void) -> i32;
    fn GdipSetPenLineCap197819(pen: *mut c_void, start: i32, end: i32, dash: i32) -> i32;
    fn GdipSetPenLineJoin(pen: *mut c_void, join: i32) -> i32;
    fn GdipDeletePen(pen: *mut c_void) -> i32;
    fn GdipCreatePath(mode: i32, path: *mut *mut c_void) -> i32;
    fn GdipAddPathArc(p: *mut c_void, x: f32, y: f32, w: f32, h: f32, start: f32, sweep: f32) -> i32;
    fn GdipClosePathFigure(path: *mut c_void) -> i32;
    fn GdipDeletePath(path: *mut c_void) -> i32;
    fn GdipFillPath(g: *mut c_void, brush: *mut c_void, path: *mut c_void) -> i32;
    fn GdipDrawPath(g: *mut c_void, pen: *mut c_void, path: *mut c_void) -> i32;
    fn GdipDrawLines(g: *mut c_void, pen: *mut c_void, pts: *const [f32; 2], n: i32) -> i32;
}

#[repr(C)]
struct GdiplusInput {
    version: u32,
    debug: *const c_void,
    no_background_thread: i32,
    no_external_codecs: i32,
}

const WM_PAINT: u32 = 0x000F;
const WM_CLOSE: u32 = 0x0010;
const WM_ERASEBKGND: u32 = 0x0014;
const WM_SETTINGCHANGE: u32 = 0x001A;
const WM_NOTIFY: u32 = 0x004E;
const WM_TIMER: u32 = 0x0113;
const WM_CHANGEUISTATE: u32 = 0x0127;
const UIS_INITIALIZE: usize = 3;
const WM_QUERYUISTATE: u32 = 0x0129;
const WM_CTLCOLOREDIT: u32 = 0x0133;
const WM_CTLCOLORBTN: u32 = 0x0135;
const WM_CTLCOLORSTATIC: u32 = 0x0138;
const WM_DPICHANGED: u32 = 0x02E0;
/// Sent by `IsDialogMessageW` to learn which button Enter presses.
const DM_GETDEFID: u32 = 0x0400;
const DC_HASDEFID: isize = 0x534B;
const IDOK: usize = 1;
const IDCANCEL: usize = 2;
const NM_CUSTOMDRAW: u32 = -12i32 as u32;
const CDDS_PREPAINT: u32 = 1;
const CDRF_SKIPDEFAULT: isize = 4;
const CDIS_SELECTED: u32 = 0x0001;
const CDIS_DISABLED: u32 = 0x0004;
const CDIS_FOCUS: u32 = 0x0010;
const CDIS_HOT: u32 = 0x0040;
const UISF_HIDEFOCUS: isize = 0x1;
const WS_CLIPCHILDREN: u32 = 0x0200_0000;
const SS_ENDELLIPSIS: u32 = 0x0000_4000;
const DT_CENTER: u32 = 0x0001;
const DT_VCENTER: u32 = 0x0004;
const DT_WORDBREAK: u32 = 0x0010;
const DT_SINGLELINE: u32 = 0x0020;
const DT_CALCRECT: u32 = 0x0400;
const DT_NOPREFIX: u32 = 0x0800;
const DT_END_ELLIPSIS: u32 = 0x8000;

/// `wparam` = percent reached, `lparam` = percent the next step ends at.
const WM_APP_PROGRESS: u32 = 0x8001;
/// `wparam` = `Box<Result<PathBuf, String>>` as a raw pointer.
const WM_APP_DONE: u32 = 0x8002;
const PROGRESS_TIMER: usize = 1;
const PROGRESS_TICK_MS: u32 = 15;

// ---- Look ----------------------------------------------------------------------------------

#[derive(Clone, Copy)]
struct Palette {
    bg: [u8; 3],
    card: [u8; 3],
    border: [u8; 3],
    text: [u8; 3],
    text_2: [u8; 3],
    button: [u8; 3],
    button_hot: [u8; 3],
    button_down: [u8; 3],
    track: [u8; 3],
}

const LIGHT: Palette = Palette {
    bg: [246, 246, 248],
    card: [255, 255, 255],
    border: [214, 214, 219],
    text: [29, 29, 31],
    text_2: [104, 104, 110],
    button: [230, 230, 235],
    button_hot: [222, 222, 228],
    button_down: [208, 208, 214],
    track: [224, 224, 229],
};
const DARK: Palette = Palette {
    bg: [28, 28, 30],
    card: [44, 44, 46],
    border: [72, 72, 76],
    text: [245, 245, 247],
    text_2: [164, 164, 170],
    button: [58, 58, 61],
    button_hot: [70, 70, 74],
    button_down: [50, 50, 53],
    track: [58, 58, 61],
};
/// The app's accent colour.
const ACCENT: [u8; 3] = [250, 45, 72];
const ACCENT_HOT: [u8; 3] = [252, 70, 94];
const ACCENT_DOWN: [u8; 3] = [222, 32, 58];
const ERROR_LIGHT: [u8; 3] = [196, 22, 44];
const ERROR_DARK: [u8; 3] = [255, 105, 120];

fn colorref(c: [u8; 3]) -> u32 {
    c[0] as u32 | (c[1] as u32) << 8 | (c[2] as u32) << 16
}

fn argb(c: [u8; 3]) -> u32 {
    0xFF00_0000 | (c[0] as u32) << 16 | (c[1] as u32) << 8 | c[2] as u32
}

fn mix(a: [u8; 3], b: [u8; 3], t: f32) -> [u8; 3] {
    std::array::from_fn(|i| (a[i] as f32 + (b[i] as f32 - a[i] as f32) * t).round() as u8)
}

fn system_uses_dark_apps() -> bool {
    unsafe {
        let sub = to_w("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize");
        let mut key = 0isize;
        if RegOpenKeyExW(HKEY_CURRENT_USER, sub.as_ptr(), 0, KEY_READ, &mut key) != 0 {
            return false;
        }
        let (mut value, mut len) = (1u32, 4u32);
        let rc = RegQueryValueExW(
            key,
            to_w("AppsUseLightTheme").as_ptr(),
            null_mut(),
            null_mut(),
            &mut value as *mut u32 as *mut u8,
            &mut len,
        );
        let _ = RegCloseKey(key);
        rc == 0 && value == 0
    }
}

fn high_contrast() -> bool {
    #[repr(C)]
    struct HighContrast {
        size: u32,
        flags: u32,
        scheme: *mut u16,
    }
    let mut hc = HighContrast {
        size: size_of::<HighContrast>() as u32,
        flags: 0,
        scheme: null_mut(),
    };
    let ok = unsafe {
        SystemParametersInfoW(0x0042, hc.size, &mut hc as *mut HighContrast as *mut c_void, 0)
    };
    ok != 0 && hc.flags & 1 != 0
}

fn animations_enabled() -> bool {
    let mut on = 1i32;
    unsafe { SystemParametersInfoW(0x1042, 0, &mut on as *mut i32 as *mut c_void, 0) };
    on != 0
}

/// Child windows and the state that painting needs. `Copy`, so no message sent from inside a
/// handler can meet a borrowed state.
#[derive(Clone, Copy)]
struct Gui {
    scale: f32,
    dark: bool,
    contrast: bool,
    font_title: *mut c_void,
    font_body: *mut c_void,
    font_small: *mut c_void,
    brush_bg: *mut c_void,
    brush_card: *mut c_void,
    icon: *mut c_void,
    title: *mut c_void,
    version: *mut c_void,
    dir_label: *mut c_void,
    dir_edit: *mut c_void,
    browse: *mut c_void,
    checks: [*mut c_void; 4],
    notice: *mut c_void,
    store: *mut c_void,
    status: *mut c_void,
    install: *mut c_void,
    cancel: *mut c_void,
    field_rc: Rect,
    card_rc: Rect,
    bar_rc: Rect,
    /// Percent shown, reached and end of the running step.
    shown: f32,
    reached: f32,
    next: f32,
    status_is_error: bool,
}

thread_local! {
    static GUI: Cell<Option<Gui>> = const { Cell::new(None) };
    static FINISHED: Cell<Option<PathBuf>> = const { Cell::new(None) };
}
static INSTALLING: AtomicBool = AtomicBool::new(false);

impl Gui {
    fn palette(&self) -> Palette {
        if self.contrast {
            let sys = |i: i32| {
                let c = unsafe { GetSysColor(i) };
                [c as u8, (c >> 8) as u8, (c >> 16) as u8]
            };
            let (window, text, face) = (sys(5), sys(8), sys(15));
            return Palette {
                bg: window,
                card: window,
                border: text,
                text,
                text_2: text,
                button: face,
                button_hot: face,
                button_down: face,
                track: face,
            };
        }
        if self.dark {
            DARK
        } else {
            LIGHT
        }
    }

    fn px(&self, v: f32) -> i32 {
        (v * self.scale).round() as i32
    }
}

const WIN_W: f32 = 480.0;
const MARGIN: f32 = 28.0;
const CONTENT_W: f32 = WIN_W - MARGIN * 2.0;

unsafe fn make_font(size_px: i32, weight: i32) -> *mut c_void {
    let face = to_w(ui_lang().font_face());
    CreateFontW(-size_px, 0, 0, 0, weight, 0, 0, 0, 1, 0, 0, 5, 0, face.as_ptr())
}

/// (Re)creates everything that depends on the DPI or on the colours.
unsafe fn refresh_resources(g: &mut Gui) {
    release_resources(g);
    let p = g.palette();
    g.font_title = make_font(g.px(22.0), 600);
    g.font_body = make_font(g.px(13.0), 400);
    g.font_small = make_font(g.px(12.0), 400);
    g.brush_bg = CreateSolidBrush(colorref(p.bg));
    g.brush_card = CreateSolidBrush(colorref(p.card));
    let side = g.px(60.0);
    g.icon = LoadImageW(GetModuleHandleW(null()), 1usize as *const u16, 1, side, side, 0);
}

unsafe fn release_resources(g: &mut Gui) {
    for obj in [
        &mut g.font_title,
        &mut g.font_body,
        &mut g.font_small,
        &mut g.brush_bg,
        &mut g.brush_card,
    ] {
        if !obj.is_null() {
            let _ = DeleteObject(std::mem::replace(obj, null_mut()));
        }
    }
    if !g.icon.is_null() {
        let _ = DestroyIcon(std::mem::replace(&mut g.icon, null_mut()));
    }
}

unsafe fn text_height(hwnd_text: *mut c_void, font: *mut c_void, width: i32) -> i32 {
    let hdc = CreateCompatibleDC(null_mut());
    let old = SelectObject(hdc, font);
    let s = to_w(&read_control_text(hwnd_text));
    let mut rc = Rect {
        right: width,
        ..Default::default()
    };
    DrawTextW(hdc, s.as_ptr(), -1, &mut rc, DT_WORDBREAK | DT_CALCRECT | DT_NOPREFIX);
    SelectObject(hdc, old);
    let _ = DeleteDC(hdc);
    rc.bottom
}

/// Places every control for the current scale and returns the client height in pixels.
unsafe fn layout(g: &mut Gui) -> i32 {
    let px = |v: f32| (v * g.scale).round() as i32;
    let place = |h: *mut c_void, font: *mut c_void, x: f32, y: f32, w: f32, hh: f32| {
        if !h.is_null() {
            SendMessageW(h, WM_SETFONT, font as usize, 1);
            let _ = MoveWindow(h, px(x), px(y), px(w), px(hh), 1);
        }
    };
    let rect = |x: f32, y: f32, w: f32, h: f32| Rect {
        left: px(x),
        top: px(y),
        right: px(x + w),
        bottom: px(y + h),
    };
    place(g.title, g.font_title, 104.0, 28.0, WIN_W - 104.0 - MARGIN, 32.0);
    place(g.version, g.font_small, 104.0, 61.0, WIN_W - 104.0 - MARGIN, 18.0);

    let mut y = 112.0;
    place(g.dir_label, g.font_body, MARGIN, y, CONTENT_W, 20.0);
    y += 24.0;
    let browse_w = 92.0;
    let field_w = CONTENT_W - browse_w - 8.0;
    g.field_rc = rect(MARGIN, y, field_w, 32.0);
    place(g.dir_edit, g.font_body, MARGIN + 10.0, y + 7.0, field_w - 20.0, 19.0);
    place(g.browse, g.font_body, MARGIN + field_w + 8.0, y, browse_w, 32.0);

    y += 46.0;
    for chk in g.checks {
        place(chk, g.font_body, MARGIN - 4.0, y, CONTENT_W + 8.0, 28.0);
        y += 28.0;
    }
    y += 10.0;
    if g.notice.is_null() {
        g.card_rc = Rect::default();
    } else {
        let inner_w = CONTENT_W - 28.0;
        let text_h = text_height(g.notice, g.font_small, px(inner_w)) as f32 / g.scale + 2.0;
        g.card_rc = rect(MARGIN, y, CONTENT_W, 12.0 + text_h + 10.0 + 30.0 + 12.0);
        place(g.notice, g.font_small, MARGIN + 14.0, y + 12.0, inner_w, text_h);
        place(g.store, g.font_small, MARGIN + 14.0, y + 22.0 + text_h, 168.0, 30.0);
        y += 12.0 + text_h + 10.0 + 30.0 + 12.0 + 14.0;
    }
    place(g.status, g.font_small, MARGIN, y, CONTENT_W, 18.0);
    g.bar_rc = rect(MARGIN, y + 26.0, CONTENT_W, 6.0);
    y += 48.0;
    let (main_w, side_w) = (120.0, 96.0);
    place(g.install, g.font_body, WIN_W - MARGIN - main_w, y, main_w, 34.0);
    place(g.cancel, g.font_body, WIN_W - MARGIN - main_w - 10.0 - side_w, y, side_w, 34.0);
    px(y + 34.0 + 24.0)
}

// ---- Drawing -------------------------------------------------------------------------------

/// Paints into a bitmap first, so that hovering never flickers.
unsafe fn buffered(hdc: *mut c_void, rc: Rect, draw: impl FnOnce(*mut c_void)) {
    let (w, h) = (rc.right, rc.bottom);
    let mem = CreateCompatibleDC(hdc);
    let bmp = CreateCompatibleBitmap(hdc, w.max(1), h.max(1));
    let old = SelectObject(mem, bmp);
    draw(mem);
    let _ = BitBlt(hdc, 0, 0, w, h, mem, 0, 0, 0x00CC_0020 /* SRCCOPY */);
    SelectObject(mem, old);
    let _ = DeleteObject(bmp);
    let _ = DeleteDC(mem);
}

struct Canvas(*mut c_void);

impl Canvas {
    unsafe fn new(hdc: *mut c_void) -> Self {
        let mut g = null_mut();
        GdipCreateFromHDC(hdc, &mut g);
        GdipSetSmoothingMode(g, 4); // antialias
        GdipSetPixelOffsetMode(g, 4); // half
        Self(g)
    }

    unsafe fn round_path(rc: [f32; 4], radius: f32) -> *mut c_void {
        let [x, y, w, h] = rc;
        let d = (radius * 2.0).min(w).min(h).max(0.1);
        let mut path = null_mut();
        GdipCreatePath(0, &mut path);
        GdipAddPathArc(path, x, y, d, d, 180.0, 90.0);
        GdipAddPathArc(path, x + w - d, y, d, d, 270.0, 90.0);
        GdipAddPathArc(path, x + w - d, y + h - d, d, d, 0.0, 90.0);
        GdipAddPathArc(path, x, y + h - d, d, d, 90.0, 90.0);
        GdipClosePathFigure(path);
        path
    }

    unsafe fn fill(&self, rc: [f32; 4], radius: f32, c: [u8; 3]) {
        let path = Self::round_path(rc, radius);
        let mut brush = null_mut();
        GdipCreateSolidFill(argb(c), &mut brush);
        GdipFillPath(self.0, brush, path);
        GdipDeleteBrush(brush);
        GdipDeletePath(path);
    }

    unsafe fn stroke(&self, rc: [f32; 4], radius: f32, c: [u8; 3], w: f32) {
        let half = w * 0.5;
        let inner = [rc[0] + half, rc[1] + half, rc[2] - w, rc[3] - w];
        let path = Self::round_path(inner, (radius - half).max(0.0));
        let mut pen = null_mut();
        GdipCreatePen1(argb(c), w, 2, &mut pen);
        GdipDrawPath(self.0, pen, path);
        GdipDeletePen(pen);
        GdipDeletePath(path);
    }

    unsafe fn lines(&self, pts: &[[f32; 2]], c: [u8; 3], w: f32) {
        let mut pen = null_mut();
        GdipCreatePen1(argb(c), w, 2, &mut pen);
        GdipSetPenLineCap197819(pen, 2, 2, 0);
        GdipSetPenLineJoin(pen, 2);
        GdipDrawLines(self.0, pen, pts.as_ptr(), pts.len() as i32);
        GdipDeletePen(pen);
    }
}

impl Drop for Canvas {
    fn drop(&mut self) {
        unsafe { GdipDeleteGraphics(self.0) };
    }
}

fn to_f(rc: Rect) -> [f32; 4] {
    [
        rc.left as f32,
        rc.top as f32,
        (rc.right - rc.left) as f32,
        (rc.bottom - rc.top) as f32,
    ]
}

unsafe fn paint_window(hwnd: *mut c_void, g: &Gui) {
    let mut ps: PaintStruct = zeroed();
    let hdc = BeginPaint(hwnd, &mut ps);
    let mut rc = Rect::default();
    GetClientRect(hwnd, &mut rc);
    let p = g.palette();
    let s = g.scale;
    buffered(hdc, rc, |mem| {
        FillRect(mem, &rc, g.brush_bg);
        if !g.icon.is_null() {
            let side = g.px(60.0);
            DrawIconEx(mem, g.px(MARGIN), g.px(26.0), g.icon, side, side, 0, null_mut(), 3);
        }
        let cv = Canvas::new(mem);
        cv.fill(to_f(g.field_rc), 8.0 * s, p.card);
        cv.stroke(to_f(g.field_rc), 8.0 * s, p.border, s.max(1.0));
        if g.card_rc.right > 0 {
            cv.fill(to_f(g.card_rc), 12.0 * s, p.card);
            if g.contrast {
                cv.stroke(to_f(g.card_rc), 12.0 * s, p.border, s.max(1.0));
            }
        }
        if INSTALLING.load(Ordering::Acquire) {
            let [x, y, w, h] = to_f(g.bar_rc);
            cv.fill([x, y, w, h], h * 0.5, p.track);
            let fill_w = (w * g.shown / 100.0).clamp(h, w);
            cv.fill([x, y, fill_w, h], h * 0.5, ACCENT);
        }
    });
    EndPaint(hwnd, &ps);
}

/// Draws a push button or a check box. Returns false to leave it to Windows.
unsafe fn draw_button(g: &Gui, cd: &NmCustomDraw) -> bool {
    if g.contrast {
        return false;
    }
    let p = g.palette();
    let s = g.scale;
    let ctl = cd.hdr.hwnd_from;
    let hot = cd.state & CDIS_HOT != 0;
    let down = cd.state & CDIS_SELECTED != 0;
    let disabled = cd.state & CDIS_DISABLED != 0;
    let focus = cd.state & CDIS_FOCUS != 0
        && SendMessageW(ctl, WM_QUERYUISTATE, 0, 0) & UISF_HIDEFOCUS == 0;
    let mut rc = Rect::default();
    GetClientRect(ctl, &mut rc);
    let label = to_w(&read_control_text(ctl));
    let on_card = ctl == g.store;
    let is_check = g.checks.contains(&ctl);
    buffered(cd.hdc, rc, |mem| {
        FillRect(mem, &rc, if on_card { g.brush_card } else { g.brush_bg });
        SetBkMode(mem, 1);
        let font = if on_card { g.font_small } else { g.font_body };
        let old = SelectObject(mem, font);
        let backdrop = if on_card { p.card } else { p.bg };
        let mut text_rc = rc;
        let mut format = DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS;
        let mut text_color = p.text;
        {
            let cv = Canvas::new(mem);
            let all = to_f(rc);
            if is_check {
                let side = (18.0 * s).round();
                let bx = [(4.0 * s).round(), ((all[3] - side) * 0.5).round(), side, side];
                let checked = SendMessageW(ctl, BM_GETCHECK, 0, 0) == BST_CHECKED as isize;
                if checked {
                    let c = if down { ACCENT_DOWN } else if hot { ACCENT_HOT } else { ACCENT };
                    let c = if disabled { mix(c, p.bg, 0.5) } else { c };
                    cv.fill(bx, 5.0 * s, c);
                    let at = |x: f32, y: f32| [bx[0] + side * x, bx[1] + side * y];
                    cv.lines(&[at(0.27, 0.53), at(0.43, 0.69), at(0.74, 0.33)], [255; 3], 1.8 * s);
                } else {
                    cv.fill(bx, 5.0 * s, if down { p.button_down } else { p.card });
                    let edge = if hot { p.text_2 } else { mix(p.border, p.text_2, 0.35) };
                    cv.stroke(bx, 5.0 * s, edge, s.max(1.0) * 1.2);
                }
                if focus {
                    cv.stroke(all, 7.0 * s, ACCENT, 1.5 * s);
                }
                text_rc.left = (bx[0] + side + 10.0 * s) as i32;
            } else {
                let primary = ctl == g.install;
                let [base, base_hot, base_down] = if primary {
                    [ACCENT, ACCENT_HOT, ACCENT_DOWN]
                } else {
                    [p.button, p.button_hot, p.button_down]
                };
                let mut c = if down { base_down } else if hot { base_hot } else { base };
                if disabled {
                    c = mix(c, backdrop, 0.5);
                }
                if focus {
                    let ring = if primary { p.text } else { ACCENT };
                    cv.stroke(all, 9.0 * s, ring, 1.5 * s);
                    let gap = 3.0 * s;
                    let inner = [gap, gap, all[2] - gap * 2.0, all[3] - gap * 2.0];
                    cv.fill(inner, 6.5 * s, c);
                } else {
                    cv.fill(all, 8.0 * s, c);
                }
                if primary {
                    text_color = [255; 3];
                }
                format |= DT_CENTER;
            }
        }
        if disabled {
            text_color = mix(text_color, backdrop, 0.55);
        }
        SetTextColor(mem, colorref(text_color));
        DrawTextW(mem, label.as_ptr(), -1, &mut text_rc, format);
        SelectObject(mem, old);
    });
    true
}

// ---- Behaviour -----------------------------------------------------------------------------

unsafe fn child(
    parent: *mut c_void,
    class: &str,
    label: &str,
    style: u32,
    id: usize,
) -> *mut c_void {
    CreateWindowExW(
        0,
        to_w(class).as_ptr(),
        to_w(label).as_ptr(),
        WS_CHILD | WS_VISIBLE | style,
        0,
        0,
        10,
        10,
        parent,
        id as *mut c_void,
        GetModuleHandleW(null()),
        null_mut(),
    )
}

fn apple_music_card_text(ver: Option<(u16, u16, u16, u16)>) -> Option<String> {
    evaluate_apple_music_upgrade_notice(ver)?;
    Some(apple_music_notice(ui_lang(), ver))
}

unsafe fn create_controls(hwnd: *mut c_void) -> Gui {
    let version = format!("{} · {}", current_display_version(), tr(text::TAGLINE));
    let card = apple_music_card_text(detect_installed_apple_music_version());
    let label = |s: &str, style: u32, id: usize| child(hwnd, "STATIC", s, SS_LEFT | SS_NOPREFIX | style, id);
    let button = |s: &str, style: u32, id: usize| child(hwnd, "BUTTON", s, WS_TABSTOP | style, id);
    let title = label(APP_NAME, 0, 0);
    let version = label(&version, SS_ENDELLIPSIS, 0);
    let dir_label = label(tr(text::INSTALL_DIR), 0, 0);
    let dir = default_install_dir().to_string_lossy().into_owned();
    let dir_edit = child(hwnd, "EDIT", &dir, WS_TABSTOP | ES_AUTOHSCROLL, IDC_DIR_EDIT);
    let browse = button(tr(text::BROWSE), BS_PUSHBUTTON, IDC_BROWSE_BTN);
    let checks = [
        (text::DESKTOP_SHORTCUT, IDC_CHK_DESKTOP, true),
        (text::START_MENU_SHORTCUT, IDC_CHK_STARTMENU, true),
        (text::LAUNCH_AFTER, IDC_CHK_LAUNCH, true),
        (text::AUTO_UPDATE, IDC_CHK_AUTO_UPDATE, read_existing_auto_update_pref()),
    ]
    .map(|(s, id, on)| {
        let h = button(tr(s), BS_AUTOCHECKBOX, id);
        SendMessageW(h, BM_SETCHECK, if on { BST_CHECKED } else { BST_UNCHECKED }, 0);
        h
    });
    let (notice, store) = match card {
        Some(s) => (
            label(&s, 0, IDC_AM_NOTICE_LBL),
            button(tr(text::OPEN_STORE), BS_PUSHBUTTON, IDC_OPEN_AM_STORE_BTN),
        ),
        None => (null_mut(), null_mut()),
    };
    Gui {
        scale: (GetDpiForWindow(hwnd).max(96) as f32) / 96.0,
        dark: system_uses_dark_apps(),
        contrast: high_contrast(),
        font_title: null_mut(),
        font_body: null_mut(),
        font_small: null_mut(),
        brush_bg: null_mut(),
        brush_card: null_mut(),
        icon: null_mut(),
        title,
        version,
        dir_label,
        dir_edit,
        browse,
        checks,
        notice,
        store,
        status: label(tr(ready_text(Path::new(&dir))), SS_ENDELLIPSIS, IDC_STATUS_LBL),
        cancel: button(tr(text::CANCEL), BS_PUSHBUTTON, IDC_CANCEL_BTN),
        install: button(tr(text::INSTALL), BS_DEFPUSHBUTTON, IDC_INSTALL_BTN),
        field_rc: Rect::default(),
        card_rc: Rect::default(),
        bar_rc: Rect::default(),
        shown: 0.0,
        reached: 0.0,
        next: 0.0,
        status_is_error: false,
    }
}

unsafe fn apply_title_bar_theme(hwnd: *mut c_void, dark: bool) {
    let on = dark as i32;
    // DWMWA_USE_IMMERSIVE_DARK_MODE; Windows versions without it ignore the call.
    let _ = DwmSetWindowAttribute(hwnd, 20, &on as *const i32 as *const c_void, 4);
}

const EN_KILLFOCUS: usize = 0x0200;
const WINDOW_STYLE: u32 = (WS_OVERLAPPEDWINDOW & !(WS_MAXIMIZEBOX | WS_THICKFRAME)) | WS_CLIPCHILDREN;

unsafe fn outer_size(client_h: i32, scale: f32) -> (i32, i32) {
    let mut rc = Rect {
        left: 0,
        top: 0,
        right: (WIN_W * scale).round() as i32,
        bottom: client_h,
    };
    AdjustWindowRectExForDpi(&mut rc, WINDOW_STYLE, 0, 0, (scale * 96.0).round() as u32);
    (rc.right - rc.left, rc.bottom - rc.top)
}

/// The main screen without the taskbar.
unsafe fn work_area() -> Rect {
    const SPI_GETWORKAREA: u32 = 0x0030;
    let mut area = Rect::default();
    let found = SystemParametersInfoW(SPI_GETWORKAREA, 0, &mut area as *mut Rect as *mut c_void, 0);
    if found == 0 || area.bottom <= area.top {
        area = Rect {
            right: GetSystemMetrics(SM_CXSCREEN),
            bottom: GetSystemMetrics(SM_CYSCREEN),
            ..Default::default()
        };
    }
    area
}

unsafe fn set_status(g: &mut Gui, s: &str, is_error: bool) {
    g.status_is_error = is_error;
    GUI.set(Some(*g));
    let _ = SetWindowTextW(g.status, to_w(s).as_ptr());
    InvalidateRect(g.status, null(), 1);
}

fn ready_text(dir: &Path) -> [&'static str; 5] {
    if folder_needs_admin(dir) {
        text::READY_ADMIN
    } else {
        text::READY
    }
}

/// Says what the folder in the field needs, once it is chosen or typed.
unsafe fn on_dir_changed(g: &mut Gui) {
    if INSTALLING.load(Ordering::Acquire) {
        return;
    }
    let dir = PathBuf::from(read_control_text(g.dir_edit));
    if dir.is_absolute() {
        set_status(g, tr(ready_text(&dir)), false);
    }
}

unsafe fn set_inputs_enabled(g: &Gui, on: bool) {
    for h in [g.dir_edit, g.browse, g.store, g.install, g.cancel]
        .into_iter()
        .chain(g.checks)
        .filter(|h| !h.is_null())
    {
        let _ = EnableWindow(h, on as i32);
    }
}

unsafe fn start_install(hwnd: *mut c_void, mut g: Gui) {
    if INSTALLING.load(Ordering::Acquire) {
        return;
    }
    let typed = read_control_text(g.dir_edit);
    let dir = if typed.is_empty() {
        default_install_dir()
    } else {
        PathBuf::from(typed)
    };
    if !dir.is_absolute() {
        set_status(&mut g, tr(text::NEED_FULL_PATH), true);
        SetFocus(g.dir_edit);
        return;
    }
    let [desktop, startmenu, _, auto_update] =
        g.checks.map(|h| SendMessageW(h, BM_GETCHECK, 0, 0) == BST_CHECKED as isize);
    let opts = InstallOpts {
        dir,
        desktop_shortcut: desktop,
        startmenu_shortcut: startmenu,
        register_app: true,
        auto_download_silent_install: Some(auto_update),
        write_summary: true,
    };
    INSTALLING.store(true, Ordering::Release);
    (g.shown, g.reached, g.next) = (0.0, 0.0, 5.0);
    set_status(&mut g, tr(text::INSTALLING), false);
    set_inputs_enabled(&g, false);
    SetTimer(hwnd, PROGRESS_TIMER, PROGRESS_TICK_MS, null());
    InvalidateRect(hwnd, &g.bar_rc, 0);

    let target = hwnd as usize;
    std::thread::spawn(move || {
        let result = perform_install_with(&opts, &mut |reached, next| {
            let _ = PostMessageW(
                target as *mut c_void,
                WM_APP_PROGRESS,
                reached as usize,
                next as isize,
            );
        });
        let raw = Box::into_raw(Box::new(result));
        if PostMessageW(target as *mut c_void, WM_APP_DONE, raw as usize, 0) == 0 {
            drop(Box::from_raw(raw));
        }
    });
}

unsafe fn on_install_failed(hwnd: *mut c_void, mut g: Gui, error: &str) {
    let _ = KillTimer(hwnd, PROGRESS_TIMER);
    INSTALLING.store(false, Ordering::Release);
    set_status(&mut g, tr(text::INSTALL_FAILED), true);
    set_inputs_enabled(&g, true);
    SetFocus(g.install);
    InvalidateRect(hwnd, &g.bar_rc, 0);
    MessageBoxW(
        hwnd,
        to_w(error).as_ptr(),
        to_w(tr(text::INSTALL_FAILED)).as_ptr(),
        MB_OK | MB_ICONERROR,
    );
}

unsafe fn on_install_finished(hwnd: *mut c_void, g: Gui, target_exe: PathBuf) {
    let _ = KillTimer(hwnd, PROGRESS_TIMER);
    INSTALLING.store(false, Ordering::Release);
    let launch_after = SendMessageW(g.checks[2], BM_GETCHECK, 0, 0) == BST_CHECKED as isize;
    let am_ver = if launch_after {
        None
    } else {
        detect_installed_apple_music_version()
    };
    let dir = target_exe.parent().map(Path::to_path_buf).unwrap_or_default();
    complete_gui_install_on_window(
        hwnd,
        g.status,
        launch_after,
        target_exe,
        &dir,
        am_ver,
        |owner, message| {
            MessageBoxW(
                owner,
                to_w(message).as_ptr(),
                to_w(tr(text::INSTALLED)).as_ptr(),
                MB_OK | MB_ICONINFORMATION,
            );
        },
    );
}

/// Moves the bar toward the step that was reached, then creeps on inside the running step, so
/// that a long step does not look stuck.
fn step_progress(shown: f32, reached: f32, next: f32) -> f32 {
    if shown < reached {
        (shown + ((reached - shown) * 0.16).max(0.6)).min(reached)
    } else {
        shown + (next - 1.0 - shown).max(0.0) * 0.012
    }
}

unsafe fn on_timer(hwnd: *mut c_void, mut g: Gui) {
    g.shown = if animations_enabled() {
        step_progress(g.shown, g.reached, g.next)
    } else {
        g.reached
    };
    GUI.set(Some(g));
    InvalidateRect(hwnd, &g.bar_rc, 0);
    if g.shown >= 100.0 {
        if let Some(target_exe) = FINISHED.take() {
            on_install_finished(hwnd, g, target_exe);
        }
    }
}

unsafe fn browse_for_dir(hwnd: *mut c_void, g: &Gui) {
    let Some(chosen) = pick_folder(hwnd) else {
        return;
    };
    let is_app_dir = chosen
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.eq_ignore_ascii_case("AM-Light"));
    let dir = if is_app_dir { chosen } else { chosen.join("AM-Light") };
    let _ = SetWindowTextW(g.dir_edit, to_w(&dir.to_string_lossy()).as_ptr());
    // The window may have got other fonts and sizes while the dialog was open.
    if let Some(mut now) = GUI.get() {
        on_dir_changed(&mut now);
    }
}

/// The Explorer-style folder dialog, or the classic tree where that one is missing.
unsafe fn pick_folder(owner: *mut c_void) -> Option<PathBuf> {
    const CLSID_FILE_OPEN_DIALOG: GUID = GUID {
        data1: 0xDC1C_5A9C,
        data2: 0xE88A,
        data3: 0x4DDE,
        data4: [0xA5, 0xA1, 0x60, 0xF8, 0x2A, 0x20, 0xAE, 0xF7],
    };
    const IID_IFILE_OPEN_DIALOG: GUID = GUID {
        data1: 0xD57C_7288,
        data2: 0xD4AD,
        data3: 0x4768,
        data4: [0xBE, 0x02, 0x9D, 0x96, 0x95, 0x32, 0xD9, 0x60],
    };
    const PICK_FOLDERS_FROM_DISK: u32 = 0x20 | 0x40;
    const SIGDN_FILESYSPATH: u32 = 0x8005_8000;
    type Method<A> = unsafe extern "system" fn(*mut c_void, A) -> i32;

    let title = to_w(tr(text::PICK_DIR));
    let mut dialog: *mut c_void = null_mut();
    if CoCreateInstance(
        &CLSID_FILE_OPEN_DIALOG,
        null_mut(),
        1,
        &IID_IFILE_OPEN_DIALOG,
        &mut dialog,
    ) < 0
        || dialog.is_null()
    {
        return pick_folder_classic(owner, &title);
    }
    // Method numbers from ShObjIdl_core.h.
    let method = |obj: *mut c_void, n: usize| *(*(obj as *mut *mut *const c_void)).add(n);
    let release = |obj: *mut c_void| {
        let f: unsafe extern "system" fn(*mut c_void) -> u32 = std::mem::transmute(method(obj, 2));
        f(obj);
    };
    let show: Method<*mut c_void> = std::mem::transmute(method(dialog, 3));
    let set_options: Method<u32> = std::mem::transmute(method(dialog, 9));
    let set_title: Method<*const u16> = std::mem::transmute(method(dialog, 17));
    let get_result: Method<*mut *mut c_void> = std::mem::transmute(method(dialog, 20));
    set_options(dialog, PICK_FOLDERS_FROM_DISK);
    set_title(dialog, title.as_ptr());
    let mut chosen = None;
    let mut item: *mut c_void = null_mut();
    if show(dialog, owner) >= 0 && get_result(dialog, &mut item) >= 0 && !item.is_null() {
        let display_name: unsafe extern "system" fn(*mut c_void, u32, *mut *mut u16) -> i32 =
            std::mem::transmute(method(item, 5));
        let mut name: *mut u16 = null_mut();
        if display_name(item, SIGDN_FILESYSPATH, &mut name) >= 0 && !name.is_null() {
            let len = (0..).take_while(|&i| *name.add(i) != 0).count();
            chosen = Some(PathBuf::from(String::from_utf16_lossy(
                std::slice::from_raw_parts(name, len),
            )));
            CoTaskMemFree(name as *mut c_void);
        }
        release(item);
    }
    release(dialog);
    chosen
}

unsafe fn pick_folder_classic(owner: *mut c_void, title: &[u16]) -> Option<PathBuf> {
    let mut disp = [0u16; MAX_PATH_W];
    let mut bi = BROWSEINFOW {
        hwnd_owner: owner,
        pidl_root: null(),
        psz_display_name: disp.as_mut_ptr(),
        lpsz_title: title.as_ptr(),
        ul_flags: BIF_RETURNONLYFSDIRS | BIF_NEWDIALOGSTYLE,
        lpfn: null(),
        l_param: 0,
        i_image: 0,
    };
    let pidl = SHBrowseForFolderW(&mut bi);
    if pidl.is_null() {
        return None;
    }
    let mut path = [0u16; MAX_PATH_W];
    let ok = SHGetPathFromIDListW(pidl, path.as_mut_ptr()) != 0;
    CoTaskMemFree(pidl);
    let end = path.iter().position(|&c| c == 0).unwrap_or(path.len());
    ok.then(|| PathBuf::from(String::from_utf16_lossy(&path[..end])))
}

unsafe fn open_store(hwnd: *mut c_void) {
    for uri in [APPLE_MUSIC_MS_STORE_URI, APPLE_MUSIC_MS_STORE_WEB_URL] {
        let opened = ShellExecuteW(
            hwnd,
            to_w("open").as_ptr(),
            to_w(uri).as_ptr(),
            null(),
            null(),
            SW_SHOWNORMAL,
        );
        if opened > 32 {
            return;
        }
    }
}

fn read_control_text(hwnd: *mut c_void) -> String {
    unsafe {
        let len = GetWindowTextLengthW(hwnd);
        if len <= 0 {
            return String::new();
        }
        let mut buf = vec![0u16; (len as usize) + 1];
        let got = GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32);
        String::from_utf16_lossy(&buf[..got.max(0) as usize]).trim().to_string()
    }
}

unsafe extern "system" fn setup_wnd_proc(
    hwnd: *mut c_void,
    msg: u32,
    w_param: usize,
    l_param: isize,
) -> isize {
    if msg == WM_CREATE {
        let mut g = create_controls(hwnd);
        refresh_resources(&mut g);
        let (mut w, mut h) = outer_size(layout(&mut g), g.scale);
        // The buttons must not end up behind the taskbar of a small screen with a large scale.
        let area = work_area();
        while h > area.bottom - area.top && g.scale > 1.0 {
            g.scale = (g.scale - 0.05).max(1.0);
            refresh_resources(&mut g);
            (w, h) = outer_size(layout(&mut g), g.scale);
        }
        GUI.set(Some(g));
        apply_title_bar_theme(hwnd, g.dark && !g.contrast);
        let x = ((area.left + area.right - w) / 2).max(area.left);
        let y = ((area.top + area.bottom - h) / 2).max(area.top);
        SetWindowPos(hwnd, null_mut(), x, y, w, h, 0x0014 /* NOZORDER | NOACTIVATE */);
        // Shows focus rings only once the keyboard is used, as dialogs do.
        SendMessageW(hwnd, WM_CHANGEUISTATE, UIS_INITIALIZE, 0);
        SetFocus(g.install);
        return 0;
    }
    let Some(mut g) = GUI.get() else {
        return DefWindowProcW(hwnd, msg, w_param, l_param);
    };
    match msg {
        WM_ERASEBKGND => 1,
        WM_PAINT => {
            paint_window(hwnd, &g);
            0
        }
        WM_CTLCOLORSTATIC | WM_CTLCOLOREDIT | WM_CTLCOLORBTN => {
            let (hdc, ctl) = (w_param as *mut c_void, l_param as *mut c_void);
            let p = g.palette();
            let on_card = ctl == g.notice || ctl == g.store || ctl == g.dir_edit;
            let color = if ctl == g.status && g.status_is_error && !g.contrast {
                if g.dark { ERROR_DARK } else { ERROR_LIGHT }
            } else if ctl == g.version || ctl == g.status {
                p.text_2
            } else {
                p.text
            };
            SetTextColor(hdc, colorref(color));
            SetBkColor(hdc, colorref(if on_card { p.card } else { p.bg }));
            (if on_card { g.brush_card } else { g.brush_bg }) as isize
        }
        WM_NOTIFY => {
            // The longer structure is only there when the code says so.
            if (*(l_param as *const NmHdr)).code == NM_CUSTOMDRAW {
                let cd = &*(l_param as *const NmCustomDraw);
                if cd.stage == CDDS_PREPAINT && draw_button(&g, cd) {
                    return CDRF_SKIPDEFAULT;
                }
            }
            0
        }
        DM_GETDEFID => (DC_HASDEFID << 16) | IDC_INSTALL_BTN as isize,
        WM_COMMAND => {
            match w_param & 0xFFFF {
                IDC_BROWSE_BTN => browse_for_dir(hwnd, &g),
                IDC_DIR_EDIT if (w_param >> 16) & 0xFFFF == EN_KILLFOCUS => on_dir_changed(&mut g),
                IDC_INSTALL_BTN | IDOK => start_install(hwnd, g),
                IDC_OPEN_AM_STORE_BTN => open_store(hwnd),
                IDC_CANCEL_BTN | IDCANCEL => {
                    if !INSTALLING.load(Ordering::Acquire) {
                        let _ = DestroyWindow(hwnd);
                    }
                }
                _ => {}
            }
            0
        }
        WM_APP_PROGRESS => {
            (g.reached, g.next) = (w_param as f32, l_param as f32);
            GUI.set(Some(g));
            0
        }
        WM_APP_DONE => {
            match *Box::from_raw(w_param as *mut Result<PathBuf, String>) {
                Ok(target_exe) => {
                    // The bar runs to its end first; the timer then finishes the installation.
                    FINISHED.set(Some(target_exe));
                    (g.reached, g.next) = (100.0, 100.0);
                    GUI.set(Some(g));
                }
                Err(e) => on_install_failed(hwnd, g, &e),
            }
            0
        }
        WM_TIMER => {
            on_timer(hwnd, g);
            0
        }
        WM_CLOSE if INSTALLING.load(Ordering::Acquire) => 0,
        WM_DPICHANGED => {
            g.scale = ((w_param & 0xFFFF) as f32 / 96.0).max(0.5);
            refresh_resources(&mut g);
            let client_h = layout(&mut g);
            GUI.set(Some(g));
            let at = &*(l_param as *const Rect);
            let (w, h) = outer_size(client_h, g.scale);
            SetWindowPos(hwnd, null_mut(), at.left, at.top, w, h, 0x0014);
            InvalidateRect(hwnd, null(), 1);
            0
        }
        WM_SETTINGCHANGE => {
            let (dark, contrast) = (system_uses_dark_apps(), high_contrast());
            if (dark, contrast) != (g.dark, g.contrast) {
                (g.dark, g.contrast) = (dark, contrast);
                refresh_resources(&mut g);
                layout(&mut g);
                GUI.set(Some(g));
                apply_title_bar_theme(hwnd, dark && !contrast);
                InvalidateRect(hwnd, null(), 1);
                for h in g.checks.into_iter().chain([g.browse, g.store, g.install, g.cancel]) {
                    if !h.is_null() {
                        InvalidateRect(h, null(), 1);
                    }
                }
            }
            0
        }
        WM_DESTROY => {
            GUI.set(None);
            release_resources(&mut g);
            PostQuitMessage(0);
            0
        }
        _ => DefWindowProcW(hwnd, msg, w_param, l_param),
    }
}

pub fn run_gui_installer() {
    set_pending_gui_launch(None);
    unsafe {
        let _ = CoInitializeEx(null_mut(), 2);
        let icc = INITCOMMONCONTROLSEX {
            dw_size: size_of::<INITCOMMONCONTROLSEX>() as u32,
            dw_icc: 0x0000_4000, // ICC_STANDARD_CLASSES
        };
        let _ = InitCommonControlsEx(&icc);
        let mut gdiplus = 0usize;
        GdiplusStartup(
            &mut gdiplus,
            &GdiplusInput {
                version: 1,
                debug: null(),
                no_background_thread: 0,
                no_external_codecs: 0,
            },
            null_mut(),
        );

        let hinst = GetModuleHandleW(null());
        let cls_name = to_w("AMLightInstallerWnd");
        let h_icon = LoadIconW(hinst, 1usize as *const u16);
        let wc = WNDCLASSEXW {
            cb_size: size_of::<WNDCLASSEXW>() as u32,
            style: 0,
            lpfn_wnd_proc: setup_wnd_proc,
            cb_cls_extra: 0,
            cb_wnd_extra: 0,
            h_instance: hinst,
            h_icon,
            h_cursor: LoadCursorW(null_mut(), 32512usize as *const u16),
            hbr_background: null_mut(),
            lpsz_menu_name: null(),
            lpsz_class_name: cls_name.as_ptr(),
            h_icon_sm: h_icon,
        };
        if RegisterClassExW(&wc) == 0 {
            return;
        }
        // `WM_CREATE` gives the window its size and place.
        let hwnd = CreateWindowExW(
            0,
            cls_name.as_ptr(),
            to_w(tr(text::WINDOW_TITLE)).as_ptr(),
            WINDOW_STYLE,
            100,
            100,
            480,
            400,
            null_mut(),
            null_mut(),
            hinst,
            null_mut(),
        );
        if hwnd.is_null() {
            return;
        }
        let _ = ShowWindow(hwnd, SW_SHOWNORMAL);
        let _ = UpdateWindow(hwnd);

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            if IsDialogMessageW(hwnd, &msg) == 0 {
                let _ = TranslateMessage(&msg);
                let _ = DispatchMessageW(&msg);
            }
        }
        GdiplusShutdown(gdiplus);
        CoUninitialize();

        let _ = finish_pending_gui_launch(|err| {
            MessageBoxW(
                null_mut(),
                to_w(err).as_ptr(),
                to_w(tr(text::LAUNCH_FAILED)).as_ptr(),
                MB_OK | MB_ICONERROR,
            );
        });
    }
}

// ---- Uninstaller dialog --------------------------------------------------------------------

/// One dialog with a check box for the data, in place of a chain of yes/no questions.
/// Returns `None` when cancelled, otherwise whether to delete the data as well.
pub fn ask_uninstall(target_dir: &Path, data_label: Option<&str>) -> Option<bool> {
    let dir = target_dir.display().to_string();
    if let Some(answer) = unsafe { ask_uninstall_task_dialog(&dir, data_label) } {
        return answer;
    }
    // Classic questions where the common controls have no task dialog.
    let ask = |s: String, flags: u32| unsafe {
        MessageBoxW(
            null_mut(),
            to_w(&s).as_ptr(),
            to_w(tr(text::UNINSTALL_TITLE)).as_ptr(),
            MB_YESNO | MB_ICONQUESTION | flags,
        ) == IDYES
    };
    if !ask(format!("{}\n{dir}", tr(text::UNINSTALL_QUESTION)), MB_DEFBUTTON2) {
        return None;
    }
    Some(data_label.is_some_and(|label| {
        ask(format!("{label}?\n\n{}", tr(text::DELETE_DATA_NOTE)), MB_DEFBUTTON2)
    }))
}

/// `None` when the dialog could not be shown.
unsafe fn ask_uninstall_task_dialog(dir: &str, data_label: Option<&str>) -> Option<Option<bool>> {
    #[repr(C, packed)]
    struct Button {
        id: i32,
        label: *const u16,
    }
    #[repr(C, packed)]
    struct Config {
        size: u32,
        parent: *mut c_void,
        instance: *mut c_void,
        flags: u32,
        common_buttons: u32,
        title: *const u16,
        icon: *const u16,
        instruction: *const u16,
        content: *const u16,
        button_count: u32,
        buttons: *const Button,
        default_button: i32,
        radio_count: u32,
        radios: *const c_void,
        default_radio: i32,
        verification: *const u16,
        expanded: *const u16,
        expanded_label: *const u16,
        collapsed_label: *const u16,
        footer_icon: *const u16,
        footer: *const u16,
        callback: *const c_void,
        callback_data: isize,
        width: u32,
    }
    type TaskDialogIndirect =
        unsafe extern "system" fn(*const Config, *mut i32, *mut i32, *mut i32) -> i32;
    const ALLOW_CANCEL: u32 = 0x0008;
    const CANCEL_BUTTON: u32 = 0x0008;
    const BTN_UNINSTALL: i32 = 100;

    let lib = LoadLibraryA(b"comctl32.dll\0".as_ptr());
    if lib.is_null() {
        return None;
    }
    let proc = GetProcAddress(lib, b"TaskDialogIndirect\0".as_ptr());
    if proc.is_null() {
        return None;
    }
    let show: TaskDialogIndirect = std::mem::transmute(proc);
    let title = to_w(tr(text::UNINSTALL_TITLE));
    let question = to_w(tr(text::UNINSTALL_QUESTION));
    let content = to_w(dir);
    let uninstall = to_w(tr(text::UNINSTALL));
    let check = data_label.map(to_w);
    let note = to_w(tr(text::DELETE_DATA_NOTE));
    let buttons = [Button {
        id: BTN_UNINSTALL,
        label: uninstall.as_ptr(),
    }];
    let config = Config {
        size: size_of::<Config>() as u32,
        parent: null_mut(),
        instance: GetModuleHandleW(null()),
        flags: ALLOW_CANCEL,
        common_buttons: CANCEL_BUTTON,
        title: title.as_ptr(),
        icon: 1usize as *const u16,
        instruction: question.as_ptr(),
        content: content.as_ptr(),
        button_count: buttons.len() as u32,
        buttons: buttons.as_ptr(),
        default_button: IDCANCEL as i32,
        radio_count: 0,
        radios: null(),
        default_radio: 0,
        verification: check.as_ref().map_or(null(), |s| s.as_ptr()),
        expanded: null(),
        expanded_label: null(),
        collapsed_label: null(),
        footer_icon: null(),
        footer: if check.is_some() { note.as_ptr() } else { null() },
        callback: null(),
        callback_data: 0,
        width: 0,
    };
    let (mut pressed, mut delete_data) = (0i32, 0i32);
    if show(&config, &mut pressed, null_mut(), &mut delete_data) < 0 {
        return None;
    }
    Some((pressed == BTN_UNINSTALL).then_some(delete_data != 0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn progress_bar_never_passes_the_running_step_and_reaches_the_end() {
        let mut shown = 0.0;
        for _ in 0..5_000 {
            let next = step_progress(shown, 5.0, 45.0);
            assert!(next >= shown);
            shown = next;
        }
        assert!((40.0..45.0).contains(&shown), "{shown}");
        for _ in 0..200 {
            shown = step_progress(shown, 100.0, 100.0);
        }
        assert_eq!(shown, 100.0);
    }

    #[test]
    fn every_language_has_its_own_text_and_version_placeholder() {
        use super::text::Lang;
        for lang in Lang::ALL {
            assert!(lang.pick(text::AM_OLD).contains("{}"));
            assert!(lang.pick(text::AM_MISSING).contains("Microsoft Store"));
            assert_eq!(Lang::from_setting(&format!("{lang:?}")), Some(lang));
        }
        assert_eq!(Lang::from_setting("Auto"), None);
        assert_eq!(Lang::from_langid(0x0804), Lang::ZhCn);
        assert_eq!(Lang::from_langid(0x0404), Lang::ZhTw);
        assert_eq!(Lang::from_langid(0x0C04), Lang::ZhTw);
        assert_eq!(Lang::from_langid(0x0411), Lang::Ja);
        assert_eq!(Lang::from_langid(0x0412), Lang::Ko);
        assert_eq!(Lang::from_langid(0x0409), Lang::En);
        assert_eq!(Lang::from_langid(0x0407), Lang::En);
    }
}
