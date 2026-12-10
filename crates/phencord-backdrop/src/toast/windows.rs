//! Native Windows floating bottom-right update toast anchored to Discord Phoenix's window.
//!
//! Strictly lazy: zero threads or windows are created until `show_update_toast` is called.

use std::ffi::c_void;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::ptr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock, PoisonError};

use crate::windows::win32::{
    apply_rounded_corners, find_discord_host_hwnd, scale_px, visible_window_rect, window_dpi,
    BeginPaint, CreateWindowExW, DefWindowProcW, DeleteObject, DispatchMessageW, EndPaint,
    GetClientRect, GetMessageW, GetModuleHandleW, InvalidateRect, KillTimer, Msg, PaintStruct,
    PostMessageW, PostQuitMessage, Rect, RegisterClassExW, SelectObject, SetTimer, SetWindowPos,
    ShowWindow, WndClassExW, SWP_NOACTIVATE, SWP_SHOWWINDOW, SW_HIDE, WM_DESTROY, WM_ERASEBKGND,
    WM_PAINT, WM_TIMER, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_POPUP,
};

const WS_EX_TOPMOST: u32 = 0x0000_0008;
const HWND_TOPMOST: *mut c_void = -1isize as *mut c_void;
const WM_LBUTTONDOWN: u32 = 0x0201;
const WM_APP_SHOW: u32 = 0x8000 + 0x0112;
const TIMER_DISMISS_ID: usize = 1;
const TOAST_DISMISS_MS: u32 = 7_000;

const TRANSPARENT_BK: i32 = 1;
const DT_LEFT: u32 = 0x0000;
const DT_SINGLELINE: u32 = 0x0020;
const DT_NOPREFIX: u32 = 0x0800;
const DT_WORDBREAK: u32 = 0x0010;
const DT_END_ELLIPSIS: u32 = 0x8000;
const FW_NORMAL: i32 = 400;
const FW_BOLD: i32 = 700;
const DEFAULT_CHARSET: u32 = 1;
const OUT_DEFAULT_PRECIS: u32 = 0;
const CLIP_DEFAULT_PRECIS: u32 = 0;
const CLEARTYPE_QUALITY: u32 = 5;
const DEFAULT_PITCH: u32 = 0;
const PS_SOLID: i32 = 0;

// COLORREF is 0x00BBGGRR.
const COLOR_BG: u32 = 0x0029_1A17;
const COLOR_BORDER: u32 = 0x00FF_5C7D;
const COLOR_TITLE: u32 = 0x00FF_FFFF;
const COLOR_BODY: u32 = 0x00CC_B0A6;

// SAFETY: Standard Windows SDK `user32.dll` symbol declarations matching Win32 ABI.
#[link(name = "user32")]
unsafe extern "system" {
    fn DrawTextW(hdc: *mut c_void, text: *const u16, len: i32, rect: *mut Rect, fmt: u32) -> i32;
    fn GetSystemMetrics(index: i32) -> i32;
}

// SAFETY: Standard Windows SDK `gdi32.dll` symbol declarations matching Win32 ABI.
#[link(name = "gdi32")]
unsafe extern "system" {
    fn CreateSolidBrush(color: u32) -> *mut c_void;
    fn CreatePen(style: i32, width: i32, color: u32) -> *mut c_void;
    fn Rectangle(hdc: *mut c_void, left: i32, top: i32, right: i32, bottom: i32) -> i32;
    fn SetBkMode(hdc: *mut c_void, mode: i32) -> i32;
    fn SetTextColor(hdc: *mut c_void, color: u32) -> u32;
    fn CreateFontW(
        height: i32,
        width: i32,
        escapement: i32,
        orientation: i32,
        weight: i32,
        italic: u32,
        underline: u32,
        strikeout: u32,
        charset: u32,
        out_prec: u32,
        clip_prec: u32,
        quality: u32,
        pitch: u32,
        face: *const u16,
    ) -> *mut c_void;
}

struct ToastContent {
    title: String,
    body: String,
}

static CONTENT: OnceLock<Mutex<ToastContent>> = OnceLock::new();
static TOAST_HWND: AtomicUsize = AtomicUsize::new(0);
static WORKER_STARTED: OnceLock<()> = OnceLock::new();

fn content_slot() -> &'static Mutex<ToastContent> {
    CONTENT.get_or_init(|| {
        Mutex::new(ToastContent {
            title: String::new(),
            body: String::new(),
        })
    })
}

pub fn show_update_toast(title: &str, body: &str) {
    {
        let mut g = content_slot()
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        g.title = title.to_owned();
        g.body = body.to_owned();
    }
    WORKER_STARTED.get_or_init(|| {
        let _ = std::thread::Builder::new()
            .name("phencord-toast-win32".to_owned())
            .spawn(worker_main);
    });
    let hwnd = TOAST_HWND.load(Ordering::Acquire) as *mut c_void;
    if !hwnd.is_null() {
        // SAFETY: `PostMessageW` safely rejects invalid handles; `WM_APP_SHOW` has no pointer payload.
        unsafe {
            let _ = PostMessageW(hwnd, WM_APP_SHOW, 0, 0);
        }
    }
}

/// # Safety
/// Must be called on the toast worker thread for its live `hwnd`.
unsafe fn show_on_worker(hwnd: *mut c_void) {
    // SAFETY: Queries Discord's host HWND and monitor DPI on the toast worker thread.
    let (host, dpi) = unsafe {
        let host = find_discord_host_hwnd(hwnd);
        let dpi = window_dpi(if !host.is_null() { host } else { hwnd });
        (host, dpi)
    };
    let w = scale_px(380, dpi);
    let h = scale_px(92, dpi);
    let margin = scale_px(18, dpi);
    let pad = scale_px(8, dpi);

    let (x, y) = if let Some(r) = (!host.is_null())
        .then(|| {
            // SAFETY: `host` is a non-null window handle discovered in this process.
            unsafe { visible_window_rect(host) }
        })
        .flatten()
    {
        (
            (r.right - w - margin).max(r.left + pad),
            (r.bottom - h - margin).max(r.top + pad),
        )
    } else {
        let taskbar = scale_px(48, dpi);
        // SAFETY: `GetSystemMetrics` (`SM_CXSCREEN`/`SM_CYSCREEN`) has no safety preconditions.
        let (sw, sh) = unsafe {
            (
                GetSystemMetrics(0).max(w + margin),
                GetSystemMetrics(1).max(h + margin + taskbar),
            )
        };
        (sw - w - margin, sh - h - margin - taskbar)
    };

    // SAFETY: `hwnd` is owned by the current worker thread.
    unsafe {
        let _ = KillTimer(hwnd, TIMER_DISMISS_ID);
        let _ = SetWindowPos(
            hwnd,
            HWND_TOPMOST,
            x,
            y,
            w,
            h,
            SWP_NOACTIVATE | SWP_SHOWWINDOW,
        );
        let _ = InvalidateRect(hwnd, ptr::null(), 1);
        let _ = SetTimer(hwnd, TIMER_DISMISS_ID, TOAST_DISMISS_MS, ptr::null());
    }
}

struct LabelStyle {
    font_px: i32,
    weight: i32,
    color: u32,
    fmt: u32,
}

/// # Safety
/// `hdc` must be a valid paint device context and `face_w` must be NUL-terminated UTF-16.
unsafe fn draw_label_with_font(
    hdc: *mut c_void,
    text: &str,
    face_w: &[u16],
    rect: &mut Rect,
    style: LabelStyle,
) {
    if text.is_empty() {
        return;
    }
    let text_w: Vec<u16> = text.encode_utf16().chain(Some(0)).collect();
    let len = i32::try_from(text_w.len().saturating_sub(1)).unwrap_or(i32::MAX);
    if len == 0 {
        return;
    }
    // SAFETY: `hdc` is valid during `WM_PAINT`, `face_w` and `text_w` are NUL-terminated UTF-16,
    // and any created `HFONT` is deselected from `hdc` before calling `DeleteObject`.
    unsafe {
        let font = CreateFontW(
            -style.font_px,
            0,
            0,
            0,
            style.weight,
            0,
            0,
            0,
            DEFAULT_CHARSET,
            OUT_DEFAULT_PRECIS,
            CLIP_DEFAULT_PRECIS,
            CLEARTYPE_QUALITY,
            DEFAULT_PITCH,
            face_w.as_ptr(),
        );
        let old_font = if !font.is_null() {
            SelectObject(hdc, font)
        } else {
            ptr::null_mut()
        };
        SetTextColor(hdc, style.color);
        let _ = DrawTextW(hdc, text_w.as_ptr(), len, rect, style.fmt);
        if !old_font.is_null() {
            SelectObject(hdc, old_font);
        }
        if !font.is_null() {
            DeleteObject(font);
        }
    }
}

/// # Safety
/// Must be called during `WM_PAINT` with a valid toast `hwnd` and paint `hdc`.
unsafe fn paint_toast(hwnd: *mut c_void, hdc: *mut c_void) {
    let mut rc = Rect::default();
    // SAFETY: Queries client rect and DPI for the live toast `hwnd`.
    let dpi = unsafe {
        if GetClientRect(hwnd, &mut rc) == 0 {
            return;
        }
        window_dpi(hwnd)
    };

    let (title, body) = {
        let g = content_slot()
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        (g.title.clone(), g.body.clone())
    };

    let border_w = scale_px(2, dpi).max(1);
    let pad_x = scale_px(14, dpi);
    // SAFETY: Each created GDI brush/pen is deselected before `DeleteObject` (guarding null returns).
    unsafe {
        let brush = CreateSolidBrush(COLOR_BG);
        let pen = CreatePen(PS_SOLID, border_w, COLOR_BORDER);
        let old_brush = if !brush.is_null() {
            SelectObject(hdc, brush)
        } else {
            ptr::null_mut()
        };
        let old_pen = if !pen.is_null() {
            SelectObject(hdc, pen)
        } else {
            ptr::null_mut()
        };
        let _ = Rectangle(hdc, rc.left, rc.top, rc.right, rc.bottom);
        if !old_brush.is_null() {
            SelectObject(hdc, old_brush);
        }
        if !old_pen.is_null() {
            SelectObject(hdc, old_pen);
        }
        if !brush.is_null() {
            DeleteObject(brush);
        }
        if !pen.is_null() {
            DeleteObject(pen);
        }

        SetBkMode(hdc, TRANSPARENT_BK);
        let face: Vec<u16> = "Segoe UI".encode_utf16().chain(Some(0)).collect();

        let mut title_rc = Rect {
            left: pad_x,
            top: scale_px(12, dpi),
            right: (rc.right - pad_x).max(pad_x + 8),
            bottom: scale_px(36, dpi),
        };
        draw_label_with_font(
            hdc,
            &title,
            &face,
            &mut title_rc,
            LabelStyle {
                font_px: scale_px(16, dpi).max(10),
                weight: FW_BOLD,
                color: COLOR_TITLE,
                fmt: DT_LEFT | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS,
            },
        );

        let mut body_rc = Rect {
            left: pad_x,
            top: scale_px(38, dpi),
            right: (rc.right - pad_x).max(pad_x + 8),
            bottom: (rc.bottom - scale_px(10, dpi)).max(scale_px(40, dpi)),
        };
        draw_label_with_font(
            hdc,
            &body,
            &face,
            &mut body_rc,
            LabelStyle {
                font_px: scale_px(13, dpi).max(9),
                weight: FW_NORMAL,
                color: COLOR_BODY,
                fmt: DT_LEFT | DT_NOPREFIX | DT_WORDBREAK | DT_END_ELLIPSIS,
            },
        );
    }
}

unsafe extern "system" fn wnd_proc(
    hwnd: *mut c_void,
    msg: u32,
    wparam: usize,
    lparam: isize,
) -> isize {
    catch_unwind(AssertUnwindSafe(|| match msg {
        WM_APP_SHOW => {
            // SAFETY: Dispatched on the toast worker thread for our owned `hwnd`.
            unsafe { show_on_worker(hwnd) };
            0
        }
        WM_TIMER | WM_LBUTTONDOWN => {
            // SAFETY: Stops auto-dismiss timer and hides our owned toast window.
            unsafe {
                let _ = KillTimer(hwnd, TIMER_DISMISS_ID);
                ShowWindow(hwnd, SW_HIDE);
            }
            0
        }
        WM_ERASEBKGND => 1,
        WM_PAINT => {
            // SAFETY: Zero-initialized `PAINTSTRUCT` paired across `BeginPaint`/`EndPaint`.
            unsafe {
                let mut ps: PaintStruct = std::mem::zeroed();
                let hdc = BeginPaint(hwnd, &mut ps);
                if !hdc.is_null() {
                    paint_toast(hwnd, hdc);
                    EndPaint(hwnd, &ps);
                }
            }
            0
        }
        WM_DESTROY => {
            TOAST_HWND.store(0, Ordering::Release);
            // SAFETY: Signals this worker thread's `GetMessageW` loop to exit cleanly.
            unsafe { PostQuitMessage(0) };
            0
        }
        // SAFETY: Delegates unhandled messages to Win32's default window procedure.
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }))
    .unwrap_or(0)
}

fn worker_main() {
    let class_name: Vec<u16> = "PhencordToastWnd".encode_utf16().chain(Some(0)).collect();
    // SAFETY: Null module name returns the host process `HINSTANCE`.
    let hinst = unsafe { GetModuleHandleW(ptr::null()) };
    let wc = WndClassExW {
        cb_size: std::mem::size_of::<WndClassExW>() as u32,
        style: 0,
        lpfn_wnd_proc: wnd_proc,
        cb_cls_extra: 0,
        cb_wnd_extra: 0,
        h_instance: hinst,
        h_icon: ptr::null_mut(),
        h_cursor: ptr::null_mut(),
        hbr_background: ptr::null_mut(),
        lpsz_menu_name: ptr::null(),
        lpsz_class_name: class_name.as_ptr(),
        h_icon_sm: ptr::null_mut(),
    };
    // SAFETY: `class_name` is NUL-terminated UTF-16 alive across class registration and window creation.
    let hwnd = unsafe {
        RegisterClassExW(&wc);
        CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            class_name.as_ptr(),
            ptr::null(),
            WS_POPUP,
            0,
            0,
            380,
            92,
            ptr::null_mut(),
            ptr::null_mut(),
            hinst,
            ptr::null_mut(),
        )
    };
    if hwnd.is_null() {
        log::warn!("toast(windows): CreateWindowExW failed");
        return;
    }

    // SAFETY: `hwnd` was just created on this worker thread.
    unsafe { apply_rounded_corners(hwnd) };
    TOAST_HWND.store(hwnd as usize, Ordering::Release);
    // SAFETY: Shows the initial toast and runs the Win32 message loop until `WM_QUIT`.
    unsafe {
        show_on_worker(hwnd);
        let mut msg: Msg = std::mem::zeroed();
        while GetMessageW(&mut msg, ptr::null_mut(), 0, 0) > 0 {
            DispatchMessageW(&msg);
        }
    }
    TOAST_HWND.store(0, Ordering::Release);
}
