//! Win32 FFI bindings and helpers for Windows wallpaper backdrop rendering & host tracking.

use std::ffi::{c_char, c_void};
use std::ptr;

pub(crate) const WS_POPUP: u32 = 0x8000_0000;
pub(super) const WS_CLIPSIBLINGS: u32 = 0x0400_0000;
const WS_CAPTION: u32 = 0x00C0_0000;
pub(crate) const WS_EX_TOOLWINDOW: u32 = 0x0000_0080;
pub(super) const WS_EX_TRANSPARENT: u32 = 0x0000_0020;
pub(crate) const WS_EX_NOACTIVATE: u32 = 0x0800_0000;

pub(crate) const SWP_NOACTIVATE: u32 = 0x0010;
pub(crate) const SWP_SHOWWINDOW: u32 = 0x0040;
pub(crate) const SW_HIDE: i32 = 0;

pub(crate) const WM_DESTROY: u32 = 0x0002;
pub(crate) const WM_PAINT: u32 = 0x000F;
pub(crate) const WM_ERASEBKGND: u32 = 0x0014;
pub(crate) const WM_TIMER: u32 = 0x0113;
pub(super) const WM_APP_SYNC: u32 = 0x8000 + 0x0110;

pub(super) const EVENT_SYSTEM_FOREGROUND: u32 = 0x0003;
pub(super) const EVENT_SYSTEM_MINIMIZESTART: u32 = 0x0016;
pub(super) const EVENT_SYSTEM_MINIMIZEEND: u32 = 0x0017;
pub(super) const EVENT_OBJECT_LOCATIONCHANGE: u32 = 0x800B;
pub(super) const WINEVENT_OUTOFCONTEXT: u32 = 0x0000;
pub(super) const WINEVENT_SKIPOWNTHREAD: u32 = 0x0001;

const GW_OWNER: u32 = 4;
pub(super) const SRCCOPY: u32 = 0x00CC_0020;
const BI_RGB: u32 = 0;
const DIB_RGB_COLORS: u32 = 0;
const DWMWA_EXTENDED_FRAME_BOUNDS: u32 = 9;
const DWMWA_WINDOW_CORNER_PREFERENCE: u32 = 33;
const DWMWCP_ROUND: u32 = 2;
const WCA_ACCENT_POLICY: u32 = 19;
const ACCENT_DISABLED: u32 = 0;
const ACCENT_ENABLE_TRANSPARENTGRADIENT: u32 = 2;

#[repr(C)]
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Rect {
    pub(crate) left: i32,
    pub(crate) top: i32,
    pub(crate) right: i32,
    pub(crate) bottom: i32,
}

impl Rect {
    pub(crate) fn width(self) -> i32 {
        (self.right - self.left).max(0)
    }

    pub(crate) fn height(self) -> i32 {
        (self.bottom - self.top).max(0)
    }
}

#[repr(C)]
#[allow(dead_code)]
pub(crate) struct WndClassExW {
    pub(crate) cb_size: u32,
    pub(crate) style: u32,
    pub(crate) lpfn_wnd_proc: WndProc,
    pub(crate) cb_cls_extra: i32,
    pub(crate) cb_wnd_extra: i32,
    pub(crate) h_instance: *mut c_void,
    pub(crate) h_icon: *mut c_void,
    pub(crate) h_cursor: *mut c_void,
    pub(crate) hbr_background: *mut c_void,
    pub(crate) lpsz_menu_name: *const u16,
    pub(crate) lpsz_class_name: *const u16,
    pub(crate) h_icon_sm: *mut c_void,
}

#[repr(C)]
#[allow(dead_code)]
pub(crate) struct PaintStruct {
    pub(crate) hdc: *mut c_void,
    pub(crate) f_erase: i32,
    pub(crate) rc_paint: Rect,
    pub(crate) f_restore: i32,
    pub(crate) f_inc_update: i32,
    pub(crate) rgb_reserved: [u8; 32],
}

#[repr(C)]
#[allow(dead_code)]
pub(crate) struct Msg {
    pub(crate) hwnd: *mut c_void,
    pub(crate) message: u32,
    pub(crate) _pad0: u32,
    pub(crate) wparam: usize,
    pub(crate) lparam: isize,
    pub(crate) time: u32,
    pub(crate) pt_x: i32,
    pub(crate) pt_y: i32,
    pub(crate) _pad1: u32,
}

#[repr(C)]
#[allow(dead_code)]
struct BitmapInfoHeader {
    bi_size: u32,
    bi_width: i32,
    bi_height: i32,
    bi_planes: u16,
    bi_bit_count: u16,
    bi_compression: u32,
    bi_size_image: u32,
    bi_x_pels_per_meter: i32,
    bi_y_pels_per_meter: i32,
    bi_clr_used: u32,
    bi_clr_important: u32,
}

#[repr(C)]
#[allow(dead_code)]
struct BitmapInfo {
    bmi_header: BitmapInfoHeader,
    bmi_colors: [u32; 1],
}

#[repr(C)]
#[allow(dead_code)]
struct AccentPolicy {
    accent_state: u32,
    accent_flags: u32,
    gradient_color: u32,
    animation_id: u32,
}

#[repr(C)]
#[allow(dead_code)]
struct WindowCompositionAttribData {
    attrib: u32,
    pv_data: *mut c_void,
    cb_data: usize,
}

pub(crate) type WndProc =
    unsafe extern "system" fn(*mut c_void, u32, usize, isize) -> isize;
type EnumWndProc = unsafe extern "system" fn(*mut c_void, isize) -> i32;
pub(super) type WinEventProc =
    unsafe extern "system" fn(*mut c_void, u32, *mut c_void, i32, i32, u32, u32);
type SetWindowCompositionAttributeFn =
    unsafe extern "system" fn(*mut c_void, *mut WindowCompositionAttribData) -> i32;

#[link(name = "kernel32")]
unsafe extern "system" {
    pub(crate) fn GetModuleHandleW(name: *const u16) -> *mut c_void;
    fn GetModuleHandleA(name: *const c_char) -> *mut c_void;
    fn GetProcAddress(module: *mut c_void, name: *const c_char) -> *const c_void;
    pub(super) fn GetCurrentProcessId() -> u32;
}

#[link(name = "user32")]
unsafe extern "system" {
    pub(crate) fn RegisterClassExW(wc: *const WndClassExW) -> u16;
    pub(crate) fn CreateWindowExW(
        ex_style: u32,
        class_name: *const u16,
        window_name: *const u16,
        style: u32,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        parent: *mut c_void,
        menu: *mut c_void,
        instance: *mut c_void,
        param: *mut c_void,
    ) -> *mut c_void;
    pub(crate) fn DefWindowProcW(
        hwnd: *mut c_void,
        msg: u32,
        wparam: usize,
        lparam: isize,
    ) -> isize;
    pub(crate) fn GetMessageW(msg: *mut Msg, hwnd: *mut c_void, min: u32, max: u32) -> i32;
    pub(crate) fn DispatchMessageW(msg: *const Msg) -> isize;
    pub(crate) fn PostMessageW(
        hwnd: *mut c_void,
        msg: u32,
        wparam: usize,
        lparam: isize,
    ) -> i32;
    pub(crate) fn SetWindowPos(
        hwnd: *mut c_void,
        insert_after: *mut c_void,
        x: i32,
        y: i32,
        cx: i32,
        cy: i32,
        flags: u32,
    ) -> i32;
    pub(crate) fn ShowWindow(hwnd: *mut c_void, cmd: i32) -> i32;
    pub(crate) fn InvalidateRect(hwnd: *mut c_void, rect: *const Rect, erase: i32) -> i32;
    pub(crate) fn BeginPaint(hwnd: *mut c_void, ps: *mut PaintStruct) -> *mut c_void;
    pub(crate) fn EndPaint(hwnd: *mut c_void, ps: *const PaintStruct) -> i32;
    pub(crate) fn SetTimer(
        hwnd: *mut c_void,
        id: usize,
        elapse: u32,
        func: *const c_void,
    ) -> usize;
    pub(crate) fn KillTimer(hwnd: *mut c_void, id: usize) -> i32;
    pub(super) fn IsWindow(hwnd: *mut c_void) -> i32;
    pub(super) fn IsWindowVisible(hwnd: *mut c_void) -> i32;
    pub(super) fn IsIconic(hwnd: *mut c_void) -> i32;
    fn GetWindowRect(hwnd: *mut c_void, rect: *mut Rect) -> i32;
    fn GetWindow(hwnd: *mut c_void, cmd: u32) -> *mut c_void;
    fn GetWindowLongW(hwnd: *mut c_void, index: i32) -> i32;
    fn GetWindowThreadProcessId(hwnd: *mut c_void, pid: *mut u32) -> u32;
    fn EnumWindows(cb: EnumWndProc, lparam: isize) -> i32;
    pub(super) fn SetWinEventHook(
        min: u32,
        max: u32,
        hmod: *mut c_void,
        cb: WinEventProc,
        pid: u32,
        tid: u32,
        flags: u32,
    ) -> *mut c_void;
}

#[link(name = "gdi32")]
unsafe extern "system" {
    pub(super) fn CreateCompatibleDC(hdc: *mut c_void) -> *mut c_void;
    pub(super) fn DeleteDC(hdc: *mut c_void) -> i32;
    fn CreateDIBSection(
        hdc: *mut c_void,
        bmi: *const BitmapInfo,
        usage: u32,
        bits: *mut *mut c_void,
        section: *mut c_void,
        offset: u32,
    ) -> *mut c_void;
    pub(crate) fn SelectObject(hdc: *mut c_void, obj: *mut c_void) -> *mut c_void;
    pub(crate) fn DeleteObject(obj: *mut c_void) -> i32;
    pub(super) fn BitBlt(
        dst: *mut c_void,
        x: i32,
        y: i32,
        cx: i32,
        cy: i32,
        src: *mut c_void,
        x1: i32,
        y1: i32,
        rop: u32,
    ) -> i32;
}

#[link(name = "dwmapi")]
unsafe extern "system" {
    fn DwmGetWindowAttribute(
        hwnd: *mut c_void,
        attr: u32,
        pv_attr: *mut c_void,
        cb_attr: u32,
    ) -> i32;
    fn DwmSetWindowAttribute(
        hwnd: *mut c_void,
        attr: u32,
        pv_attr: *const c_void,
        cb_attr: u32,
    ) -> i32;
}

/// Applies or clears GPUI's exact `SetWindowCompositionAttribute` transparent policy on `hwnd`.
pub(super) unsafe fn set_window_transparent(hwnd: *mut c_void, enable: bool) {
    if hwnd.is_null() {
        return;
    }
    let user32 = unsafe { GetModuleHandleA(c"user32.dll".as_ptr()) };
    if user32.is_null() {
        return;
    }
    let proc = unsafe { GetProcAddress(user32, c"SetWindowCompositionAttribute".as_ptr()) };
    if proc.is_null() {
        return;
    }
    let func: SetWindowCompositionAttributeFn = unsafe { std::mem::transmute(proc) };
    let mut policy = if enable {
        AccentPolicy {
            accent_state: ACCENT_ENABLE_TRANSPARENTGRADIENT,
            accent_flags: 2,
            gradient_color: 0,
            animation_id: 0,
        }
    } else {
        AccentPolicy {
            accent_state: ACCENT_DISABLED,
            accent_flags: 0,
            gradient_color: 0,
            animation_id: 0,
        }
    };
    let mut data = WindowCompositionAttribData {
        attrib: WCA_ACCENT_POLICY,
        pv_data: (&mut policy as *mut AccentPolicy).cast(),
        cb_data: std::mem::size_of::<AccentPolicy>(),
    };
    let _ = unsafe { func(hwnd, &mut data) };
}

/// Queries the visible pixel bounds of `hwnd` excluding invisible DWM resize borders.
pub(crate) unsafe fn visible_window_rect(hwnd: *mut c_void) -> Option<Rect> {
    let mut r = Rect::default();
    let hr = unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            (&mut r as *mut Rect).cast(),
            std::mem::size_of::<Rect>() as u32,
        )
    };
    if hr == 0 && r.width() > 0 && r.height() > 0 {
        return Some(r);
    }
    if unsafe { GetWindowRect(hwnd, &mut r) } != 0 && r.width() > 0 && r.height() > 0 {
        return Some(r);
    }
    None
}

/// Applies Windows 11 rounded corners to `hwnd` (silently ignored on Windows 10).
pub(crate) unsafe fn apply_rounded_corners(hwnd: *mut c_void) {
    let pref = DWMWCP_ROUND;
    let _ = unsafe {
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            (&pref as *const u32).cast(),
            std::mem::size_of::<u32>() as u32,
        )
    };
}

/// Creates a top-down 32-bit BGRA `HBITMAP` copied from `bgra`.
pub(super) unsafe fn create_dib_from_bgra(bgra: &[u8], w: u32, h: u32) -> *mut c_void {
    let expected = (w as usize).saturating_mul(h as usize).saturating_mul(4);
    if expected == 0 || bgra.len() < expected {
        return ptr::null_mut();
    }
    let bmi = BitmapInfo {
        bmi_header: BitmapInfoHeader {
            bi_size: std::mem::size_of::<BitmapInfoHeader>() as u32,
            bi_width: w as i32,
            bi_height: -(h as i32),
            bi_planes: 1,
            bi_bit_count: 32,
            bi_compression: BI_RGB,
            bi_size_image: 0,
            bi_x_pels_per_meter: 0,
            bi_y_pels_per_meter: 0,
            bi_clr_used: 0,
            bi_clr_important: 0,
        },
        bmi_colors: [0],
    };
    let mut bits: *mut c_void = ptr::null_mut();
    let hbm = unsafe {
        CreateDIBSection(
            ptr::null_mut(),
            &bmi,
            DIB_RGB_COLORS,
            &mut bits,
            ptr::null_mut(),
            0,
        )
    };
    if hbm.is_null() || bits.is_null() {
        if !hbm.is_null() {
            unsafe { DeleteObject(hbm) };
        }
        return ptr::null_mut();
    }
    unsafe {
        ptr::copy_nonoverlapping(bgra.as_ptr(), bits.cast::<u8>(), expected);
    }
    hbm
}

struct FindCtx {
    pid: u32,
    exclude: *mut c_void,
    best: *mut c_void,
    best_area: i64,
}

unsafe extern "system" fn enum_host_cb(hwnd: *mut c_void, lparam: isize) -> i32 {
    if hwnd.is_null() || lparam == 0 {
        return 1;
    }
    let ctx = unsafe { &mut *(lparam as *mut FindCtx) };
    if hwnd == ctx.exclude {
        return 1;
    }
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
    if pid != ctx.pid {
        return 1;
    }
    if unsafe { IsWindowVisible(hwnd) } == 0 || !unsafe { GetWindow(hwnd, GW_OWNER) }.is_null() {
        return 1;
    }
    const GWL_STYLE: i32 = -16;
    const GWL_EXSTYLE: i32 = -20;
    let style = unsafe { GetWindowLongW(hwnd, GWL_STYLE) } as u32;
    let ex = unsafe { GetWindowLongW(hwnd, GWL_EXSTYLE) } as u32;
    if (ex & WS_EX_TOOLWINDOW) != 0 || (style & WS_CAPTION) == 0 {
        return 1;
    }
    let mut r = Rect::default();
    if unsafe { GetWindowRect(hwnd, &mut r) } != 0 {
        let area = i64::from(r.width()) * i64::from(r.height());
        if r.width() >= 200 && r.height() >= 150 && area > ctx.best_area {
            ctx.best = hwnd;
            ctx.best_area = area;
        }
    }
    1
}

/// Finds the main top-level Discord Phoenix host `HWND` in the current process.
pub(crate) unsafe fn find_discord_host_hwnd(exclude: *mut c_void) -> *mut c_void {
    let mut ctx = FindCtx {
        pid: unsafe { GetCurrentProcessId() },
        exclude,
        best: ptr::null_mut(),
        best_area: 0,
    };
    unsafe { EnumWindows(enum_host_cb, (&mut ctx as *mut FindCtx) as isize) };
    ctx.best
}
