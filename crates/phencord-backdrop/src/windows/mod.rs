//! Native event-driven Windows wallpaper backdrop backend (`WS_POPUP` behind Discord's
//! DirectComposition `HWND`, synced via `SetWinEventHook`, ~0% idle CPU).

pub(crate) mod win32;

use std::ffi::c_void;
use std::ptr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use anyhow::Result;
use phencord_common::BackdropConfig;

use crate::picture::DecodedImage;
use crate::render_cpu::render_backdrop_bgra;

use win32::{
    apply_rounded_corners, create_dib_from_bgra, find_discord_host_hwnd, set_window_transparent,
    visible_window_rect, BeginPaint, BitBlt, CreateCompatibleDC, CreateWindowExW, DefWindowProcW,
    DeleteDC, DeleteObject, DispatchMessageW, EndPaint, GetCurrentProcessId, GetMessageW,
    GetModuleHandleW, InvalidateRect, IsIconic, IsWindow, IsWindowVisible, KillTimer, Msg,
    PaintStruct, PostMessageW, RegisterClassExW, SelectObject, SetTimer, SetWinEventHook,
    SetWindowPos, ShowWindow, WndClassExW, EVENT_OBJECT_LOCATIONCHANGE, EVENT_SYSTEM_FOREGROUND,
    EVENT_SYSTEM_MINIMIZEEND, EVENT_SYSTEM_MINIMIZESTART, SRCCOPY, SWP_NOACTIVATE, SWP_SHOWWINDOW,
    SW_HIDE, WINEVENT_OUTOFCONTEXT, WINEVENT_SKIPOWNTHREAD, WM_APP_SYNC, WM_DESTROY,
    WM_ERASEBKGND, WM_PAINT, WM_TIMER, WS_CLIPSIBLINGS, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
    WS_EX_TRANSPARENT, WS_POPUP,
};

const TIMER_POLL_ID: usize = 1;
const TIMER_POLL_MS: u32 = 300;

struct SharedJob {
    image: Option<Arc<DecodedImage>>,
    config: BackdropConfig,
    generation: u64,
    enabled: bool,
}

static SHARED: OnceLock<Mutex<SharedJob>> = OnceLock::new();
static BACKDROP_HWND: AtomicUsize = AtomicUsize::new(0);
static WORKER_STARTED: OnceLock<()> = OnceLock::new();

struct LocalState {
    bitmap: *mut c_void,
    bmp_w: u32,
    bmp_h: u32,
    drawn_gen: u64,
    host_hwnd: *mut c_void,
    host_transparent: bool,
    timer_active: bool,
    visible: bool,
}

impl LocalState {
    const fn new() -> Self {
        Self {
            bitmap: ptr::null_mut(),
            bmp_w: 0,
            bmp_h: 0,
            drawn_gen: 0,
            host_hwnd: ptr::null_mut(),
            host_transparent: false,
            timer_active: false,
            visible: false,
        }
    }

    unsafe fn free_bitmap(&mut self) {
        if !self.bitmap.is_null() {
            unsafe { DeleteObject(self.bitmap) };
            self.bitmap = ptr::null_mut();
            self.bmp_w = 0;
            self.bmp_h = 0;
        }
    }
}

thread_local! {
    static LOCAL: std::cell::RefCell<LocalState> = const { std::cell::RefCell::new(LocalState::new()) };
}

fn shared_state() -> &'static Mutex<SharedJob> {
    SHARED.get_or_init(|| {
        Mutex::new(SharedJob {
            image: None,
            config: BackdropConfig::default(),
            generation: 0,
            enabled: false,
        })
    })
}

fn ensure_worker_started() {
    WORKER_STARTED.get_or_init(|| {
        let _ = std::thread::Builder::new()
            .name("phencord-backdrop-win32".to_owned())
            .spawn(worker_main);
    });
}

fn post_sync() {
    let hwnd = BACKDROP_HWND.load(Ordering::Acquire) as *mut c_void;
    if !hwnd.is_null() {
        unsafe {
            let _ = PostMessageW(hwnd, WM_APP_SYNC, 0, 0);
        }
    }
}

pub fn update(image: DecodedImage, config: BackdropConfig) -> Result<()> {
    if !config.dim.is_finite() || !config.blur.is_finite() || !config.surface_opacity.is_finite() {
        anyhow::bail!("backdrop config contains non-finite float value");
    }
    let st = shared_state();
    {
        let mut g = st.lock().unwrap_or_else(PoisonError::into_inner);
        g.image = Some(Arc::new(image));
        g.config = config;
        g.enabled = true;
        g.generation = g.generation.wrapping_add(1);
    }
    ensure_worker_started();
    post_sync();
    Ok(())
}

pub fn disable() {
    if let Some(st) = SHARED.get() {
        let mut g = st.lock().unwrap_or_else(PoisonError::into_inner);
        g.enabled = false;
        g.image = None;
        g.generation = g.generation.wrapping_add(1);
    }
    post_sync();
    crate::set_drawn(false);
}

unsafe extern "system" fn win_event_cb(
    _hook: *mut c_void,
    _event: u32,
    hwnd: *mut c_void,
    _id_obj: i32,
    _id_child: i32,
    _tid: u32,
    _time: u32,
) {
    let wp = BACKDROP_HWND.load(Ordering::Acquire) as *mut c_void;
    if wp.is_null() || hwnd == wp {
        return;
    }
    unsafe {
        let _ = PostMessageW(wp, WM_APP_SYNC, 0, 0);
    }
}

unsafe fn sync_on_worker(wp_hwnd: *mut c_void) {
    let (enabled, image, cfg, gen) = {
        let g = shared_state()
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        (g.enabled, g.image.clone(), g.config.clone(), g.generation)
    };

    LOCAL.with(|cell| {
        let mut st = cell.borrow_mut();

        if !enabled || image.is_none() {
            if st.timer_active {
                unsafe { KillTimer(wp_hwnd, TIMER_POLL_ID) };
                st.timer_active = false;
            }
            if st.visible {
                unsafe { ShowWindow(wp_hwnd, SW_HIDE) };
                st.visible = false;
            }
            if st.host_transparent && !st.host_hwnd.is_null() && unsafe { IsWindow(st.host_hwnd) } != 0 {
                unsafe {
                    set_window_transparent(st.host_hwnd, false);
                    let _ = InvalidateRect(st.host_hwnd, ptr::null(), 0);
                }
            }
            st.host_transparent = false;
            unsafe { st.free_bitmap() };
            st.drawn_gen = gen;
            crate::set_drawn(false);
            return;
        }

        if !st.timer_active {
            unsafe { SetTimer(wp_hwnd, TIMER_POLL_ID, TIMER_POLL_MS, ptr::null()) };
            st.timer_active = true;
        }

        if st.host_hwnd.is_null() || unsafe { IsWindow(st.host_hwnd) } == 0 {
            st.host_hwnd = unsafe { find_discord_host_hwnd(wp_hwnd) };
            st.host_transparent = false;
        }
        let host = st.host_hwnd;
        if host.is_null() {
            return;
        }

        if unsafe { IsIconic(host) } != 0 || unsafe { IsWindowVisible(host) } == 0 {
            if st.visible {
                unsafe { ShowWindow(wp_hwnd, SW_HIDE) };
                st.visible = false;
            }
            return;
        }

        let Some(rect) = (unsafe { visible_window_rect(host) }) else {
            return;
        };
        let w = rect.width() as u32;
        let h = rect.height() as u32;
        if w < 16 || h < 16 {
            return;
        }

        let need_render = st.bitmap.is_null() || st.drawn_gen != gen || st.bmp_w != w || st.bmp_h != h;
        if need_render {
            if let Some(ref img) = image {
                if let Some(bgra) = render_backdrop_bgra(img, w, h, &cfg) {
                    let next_bmp = unsafe { create_dib_from_bgra(&bgra, w, h) };
                    if !next_bmp.is_null() {
                        unsafe { st.free_bitmap() };
                        st.bitmap = next_bmp;
                        st.bmp_w = w;
                        st.bmp_h = h;
                        st.drawn_gen = gen;
                        unsafe {
                            let _ = InvalidateRect(wp_hwnd, ptr::null(), 0);
                        }
                    }
                }
            }
        }

        if st.bitmap.is_null() {
            return;
        }

        let just_enabled_transparency = !st.host_transparent;
        if just_enabled_transparency {
            unsafe { set_window_transparent(host, true) };
            st.host_transparent = true;
        }

        unsafe {
            let _ = SetWindowPos(
                wp_hwnd,
                host,
                rect.left,
                rect.top,
                w as i32,
                h as i32,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
        }
        st.visible = true;

        let was_drawn = crate::is_drawn();
        crate::set_drawn(true);
        if !was_drawn || just_enabled_transparency {
            unsafe {
                let _ = InvalidateRect(host, ptr::null(), 0);
            }
        }
    });
}

unsafe extern "system" fn wnd_proc(
    hwnd: *mut c_void,
    msg: u32,
    wparam: usize,
    lparam: isize,
) -> isize {
    match msg {
        WM_APP_SYNC | WM_TIMER => {
            unsafe { sync_on_worker(hwnd) };
            0
        }
        WM_ERASEBKGND => 1,
        WM_PAINT => {
            let mut ps: PaintStruct = unsafe { std::mem::zeroed() };
            let hdc = unsafe { BeginPaint(hwnd, &mut ps) };
            if !hdc.is_null() {
                LOCAL.with(|cell| {
                    let st = cell.borrow();
                    if !st.bitmap.is_null() && st.bmp_w > 0 && st.bmp_h > 0 {
                        let mem_dc = unsafe { CreateCompatibleDC(hdc) };
                        if !mem_dc.is_null() {
                            let old = unsafe { SelectObject(mem_dc, st.bitmap) };
                            let _ = unsafe {
                                BitBlt(
                                    hdc,
                                    0,
                                    0,
                                    st.bmp_w as i32,
                                    st.bmp_h as i32,
                                    mem_dc,
                                    0,
                                    0,
                                    SRCCOPY,
                                )
                            };
                            unsafe {
                                SelectObject(mem_dc, old);
                                DeleteDC(mem_dc);
                            }
                        }
                    }
                });
                unsafe { EndPaint(hwnd, &ps) };
            }
            0
        }
        WM_DESTROY => {
            LOCAL.with(|cell| unsafe { cell.borrow_mut().free_bitmap() });
            0
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

fn worker_main() {
    let class_name: Vec<u16> = "PhencordBackdropWnd".encode_utf16().chain(Some(0)).collect();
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
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT,
            class_name.as_ptr(),
            ptr::null(),
            WS_POPUP | WS_CLIPSIBLINGS,
            0,
            0,
            1,
            1,
            ptr::null_mut(),
            ptr::null_mut(),
            hinst,
            ptr::null_mut(),
        )
    };
    if hwnd.is_null() {
        log::warn!("backdrop(windows): CreateWindowExW failed");
        crate::set_drawn(false);
        return;
    }

    unsafe { apply_rounded_corners(hwnd) };
    BACKDROP_HWND.store(hwnd as usize, Ordering::Release);

    let pid = unsafe { GetCurrentProcessId() };
    let flags = WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNTHREAD;
    unsafe {
        let _ = SetWinEventHook(
            EVENT_SYSTEM_FOREGROUND,
            EVENT_SYSTEM_FOREGROUND,
            ptr::null_mut(),
            win_event_cb,
            pid,
            0,
            flags,
        );
        let _ = SetWinEventHook(
            EVENT_SYSTEM_MINIMIZESTART,
            EVENT_SYSTEM_MINIMIZEEND,
            ptr::null_mut(),
            win_event_cb,
            pid,
            0,
            flags,
        );
        let _ = SetWinEventHook(
            EVENT_OBJECT_LOCATIONCHANGE,
            EVENT_OBJECT_LOCATIONCHANGE,
            ptr::null_mut(),
            win_event_cb,
            pid,
            0,
            flags,
        );
        sync_on_worker(hwnd);
    }

    let mut msg: Msg = unsafe { std::mem::zeroed() };
    while unsafe { GetMessageW(&mut msg, ptr::null_mut(), 0, 0) } > 0 {
        unsafe { DispatchMessageW(&msg) };
    }
}
