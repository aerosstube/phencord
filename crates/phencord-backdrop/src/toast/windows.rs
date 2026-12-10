//! Native Windows floating bottom-right update toast anchored to Discord Phoenix's window.
//!
//! Strictly lazy: zero threads or windows are created until `show_update_toast` is called.

use std::ffi::c_void;
use std::ptr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock, PoisonError};

use crate::windows::win32::{
    apply_rounded_corners, find_discord_host_hwnd, visible_window_rect, BeginPaint,
    CreateWindowExW, DefWindowProcW, DeleteObject, DispatchMessageW, EndPaint, GetMessageW,
    GetModuleHandleW, InvalidateRect, KillTimer, Msg, PaintStruct, PostMessageW, Rect,
    RegisterClassExW, SelectObject, SetTimer, SetWindowPos, ShowWindow, WndClassExW,
    SWP_NOACTIVATE, SWP_SHOWWINDOW, SW_HIDE, WM_DESTROY, WM_ERASEBKGND, WM_PAINT, WM_TIMER,
    WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_POPUP,
};

const WS_EX_TOPMOST: u32 = 0x0000_0008;
const HWND_TOPMOST: *mut c_void = -1isize as *mut c_void;
const WM_LBUTTONDOWN: u32 = 0x0201;
const WM_APP_SHOW: u32 = 0x8000 + 0x0112;
const TIMER_DISMISS_ID: usize = 1;
const TOAST_DISMISS_MS: u32 = 7_000;

const TRANSPARENT_BK: i32 = 1;
const DT_LEFT: u32 = 0x0000;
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

#[link(name = "user32")]
unsafe extern "system" {
    fn DrawTextW(hdc: *mut c_void, text: *const u16, len: i32, rect: *mut Rect, fmt: u32) -> i32;
    fn GetClientRect(hwnd: *mut c_void, rect: *mut Rect) -> i32;
    fn GetSystemMetrics(index: i32) -> i32;
}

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
        unsafe {
            let _ = PostMessageW(hwnd, WM_APP_SHOW, 0, 0);
        }
    }
}

unsafe fn show_on_worker(hwnd: *mut c_void) {
    let w = 380i32;
    let h = 92i32;
    let margin = 18i32;

    let host = unsafe { find_discord_host_hwnd(hwnd) };
    let (x, y) = if let Some(r) = (!host.is_null())
        .then(|| unsafe { visible_window_rect(host) })
        .flatten()
    {
        ((r.right - w - margin).max(r.left + 8), (r.bottom - h - margin).max(r.top + 8))
    } else {
        let sw = unsafe { GetSystemMetrics(0) }.max(w + margin);
        let sh = unsafe { GetSystemMetrics(1) }.max(h + margin + 48);
        (sw - w - margin, sh - h - margin - 48)
    };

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

unsafe fn paint_toast(hwnd: *mut c_void, hdc: *mut c_void) {
    let mut rc = Rect::default();
    if unsafe { GetClientRect(hwnd, &mut rc) } == 0 {
        return;
    }

    let (title, body) = {
        let g = content_slot()
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        (g.title.clone(), g.body.clone())
    };

    unsafe {
        let brush = CreateSolidBrush(COLOR_BG);
        let pen = CreatePen(PS_SOLID, 2, COLOR_BORDER);
        let old_brush = SelectObject(hdc, brush);
        let old_pen = SelectObject(hdc, pen);
        let _ = Rectangle(hdc, rc.left, rc.top, rc.right, rc.bottom);
        SelectObject(hdc, old_brush);
        SelectObject(hdc, old_pen);
        DeleteObject(brush);
        DeleteObject(pen);

        SetBkMode(hdc, TRANSPARENT_BK);
        let face: Vec<u16> = "Segoe UI".encode_utf16().chain(Some(0)).collect();

        let title_font = CreateFontW(
            -16,
            0,
            0,
            0,
            FW_BOLD,
            0,
            0,
            0,
            DEFAULT_CHARSET,
            OUT_DEFAULT_PRECIS,
            CLIP_DEFAULT_PRECIS,
            CLEARTYPE_QUALITY,
            DEFAULT_PITCH,
            face.as_ptr(),
        );
        let old_font = SelectObject(hdc, title_font);
        SetTextColor(hdc, COLOR_TITLE);
        let title_w: Vec<u16> = title.encode_utf16().collect();
        let mut title_rc = Rect {
            left: 14,
            top: 12,
            right: (rc.right - 14).max(20),
            bottom: 36,
        };
        let _ = DrawTextW(
            hdc,
            title_w.as_ptr(),
            title_w.len() as i32,
            &mut title_rc,
            DT_LEFT | DT_NOPREFIX | DT_END_ELLIPSIS,
        );

        let body_font = CreateFontW(
            -13,
            0,
            0,
            0,
            FW_NORMAL,
            0,
            0,
            0,
            DEFAULT_CHARSET,
            OUT_DEFAULT_PRECIS,
            CLIP_DEFAULT_PRECIS,
            CLEARTYPE_QUALITY,
            DEFAULT_PITCH,
            face.as_ptr(),
        );
        SelectObject(hdc, body_font);
        SetTextColor(hdc, COLOR_BODY);
        let body_w: Vec<u16> = body.encode_utf16().collect();
        let mut body_rc = Rect {
            left: 14,
            top: 38,
            right: (rc.right - 14).max(20),
            bottom: (rc.bottom - 10).max(40),
        };
        let _ = DrawTextW(
            hdc,
            body_w.as_ptr(),
            body_w.len() as i32,
            &mut body_rc,
            DT_LEFT | DT_NOPREFIX | DT_WORDBREAK | DT_END_ELLIPSIS,
        );

        SelectObject(hdc, old_font);
        DeleteObject(title_font);
        DeleteObject(body_font);
    }
}

unsafe extern "system" fn wnd_proc(
    hwnd: *mut c_void,
    msg: u32,
    wparam: usize,
    lparam: isize,
) -> isize {
    match msg {
        WM_APP_SHOW => {
            unsafe { show_on_worker(hwnd) };
            0
        }
        WM_TIMER | WM_LBUTTONDOWN => {
            unsafe {
                let _ = KillTimer(hwnd, TIMER_DISMISS_ID);
                ShowWindow(hwnd, SW_HIDE);
            }
            0
        }
        WM_ERASEBKGND => 1,
        WM_PAINT => {
            let mut ps: PaintStruct = unsafe { std::mem::zeroed() };
            let hdc = unsafe { BeginPaint(hwnd, &mut ps) };
            if !hdc.is_null() {
                unsafe {
                    paint_toast(hwnd, hdc);
                    EndPaint(hwnd, &ps);
                }
            }
            0
        }
        WM_DESTROY => 0,
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

fn worker_main() {
    let class_name: Vec<u16> = "PhencordToastWnd".encode_utf16().chain(Some(0)).collect();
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
    unsafe { RegisterClassExW(&wc) };

    let hwnd = unsafe {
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

    unsafe { apply_rounded_corners(hwnd) };
    TOAST_HWND.store(hwnd as usize, Ordering::Release);
    unsafe { show_on_worker(hwnd) };

    let mut msg: Msg = unsafe { std::mem::zeroed() };
    while unsafe { GetMessageW(&mut msg, ptr::null_mut(), 0, 0) } > 0 {
        unsafe { DispatchMessageW(&msg) };
    }
}
