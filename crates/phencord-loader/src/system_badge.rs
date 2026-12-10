//! OS-native dock & taskbar badge suppression for `NoSystemBadge` (`noSystemBadge.discordDesktop`).
//!
//! Strictly lazy: attaches zero runtime hooks until `NoSystemBadge` is actually enabled.
//! - macOS: swizzles `-[NSDockTile setBadgeLabel:]` and clears the current dock tile badge.
//! - Windows: hooks `user32!FlashWindowEx` via `InlineHook::attach_into` to suppress taskbar
//!   notification flashes and clears any active flash immediately.

/// Synchronizes native system-badge suppression with the current `NoSystemBadge` enabled state.
#[cfg_attr(test, allow(dead_code))]
pub fn sync_active(enabled: bool) {
    #[cfg(all(target_os = "macos", not(test)))]
    macos::sync_active(enabled);
    #[cfg(all(target_os = "windows", not(test)))]
    windows::sync_active(enabled);
    #[cfg(not(all(any(target_os = "macos", target_os = "windows"), not(test))))]
    let _ = enabled;
}

#[cfg(all(target_os = "macos", not(test)))]
mod macos {
    use std::ffi::{c_char, c_void, CStr};
    use std::ptr;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::{Mutex, PoisonError};

    type SetBadgeLabelFn = unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void);

    static HOOKED: AtomicBool = AtomicBool::new(false);
    static ATTACH_LOCK: Mutex<()> = Mutex::new(());
    static ORIG_SET_BADGE_LABEL: AtomicUsize = AtomicUsize::new(0);

    #[link(name = "AppKit", kind = "framework")]
    #[link(name = "objc")]
    unsafe extern "C" {
        static _dispatch_main_q: c_void;
        fn dispatch_async_f(
            queue: *const c_void,
            context: *mut c_void,
            work: unsafe extern "C" fn(*mut c_void),
        );
        fn objc_getClass(name: *const c_char) -> *mut c_void;
        fn sel_registerName(name: *const c_char) -> *mut c_void;
        fn class_getInstanceMethod(cls: *mut c_void, sel: *mut c_void) -> *mut c_void;
        fn method_getImplementation(method: *mut c_void) -> *const c_void;
        fn method_setImplementation(method: *mut c_void, imp: *const c_void) -> *const c_void;
        fn objc_msgSend();
    }

    #[inline]
    unsafe fn sel(name: &CStr) -> *mut c_void {
        // SAFETY: `name` is a NUL-terminated static ObjC selector name.
        unsafe { sel_registerName(name.as_ptr()) }
    }

    unsafe extern "C" fn swizzled_set_badge_label(
        this: *mut c_void,
        cmd: *mut c_void,
        label: *mut c_void,
    ) {
        let orig_raw = ORIG_SET_BADGE_LABEL.load(Ordering::Acquire);
        if orig_raw == 0 {
            return;
        }
        // SAFETY: `ORIG_SET_BADGE_LABEL` was stored with Release ordering before swizzling.
        let orig: SetBadgeLabelFn = unsafe { std::mem::transmute(orig_raw) };
        let effective = if crate::plugins::notifications_state::should_suppress_system_badge() {
            ptr::null_mut()
        } else {
            label
        };
        // SAFETY: Calling original `-[NSDockTile setBadgeLabel:]` IMP with valid receiver/selector/label.
        unsafe { orig(this, cmd, effective) };
    }

    fn ensure_swizzled() {
        if HOOKED.load(Ordering::Acquire) {
            return;
        }
        let _guard = ATTACH_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
        if HOOKED.load(Ordering::Acquire) {
            return;
        }
        // SAFETY: Swizzling `-[NSDockTile setBadgeLabel:]` after publishing original IMP into `ORIG_SET_BADGE_LABEL`.
        unsafe {
            let cls = objc_getClass(c"NSDockTile".as_ptr());
            if cls.is_null() {
                return;
            }
            let s = sel(c"setBadgeLabel:");
            let method = class_getInstanceMethod(cls, s);
            if method.is_null() {
                return;
            }
            let orig = method_getImplementation(method);
            if orig.is_null() {
                return;
            }
            // Publish original IMP before swapping method implementation.
            ORIG_SET_BADGE_LABEL.store(orig as usize, Ordering::Release);
            let _ = method_setImplementation(method, swizzled_set_badge_label as *const c_void);
            HOOKED.store(true, Ordering::Release);
            log::info!("system_badge: lazily swizzled -[NSDockTile setBadgeLabel:]");
        }
    }

    unsafe extern "C" fn clear_dock_badge_main(_ctx: *mut c_void) {
        // SAFETY: Dispatched onto `_dispatch_main_q`; clears `NSApp.dockTile.badgeLabel = nil`.
        let _ = std::panic::catch_unwind(|| unsafe {
            let app_cls = objc_getClass(c"NSApplication".as_ptr());
            if app_cls.is_null() {
                return;
            }
            let msg0: unsafe extern "C" fn(*mut c_void, *mut c_void) -> *mut c_void =
                std::mem::transmute(objc_msgSend as *const ());
            let app = msg0(app_cls, sel(c"sharedApplication"));
            if app.is_null() {
                return;
            }
            let tile = msg0(app, sel(c"dockTile"));
            if tile.is_null() {
                return;
            }
            let msg1: unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void) =
                std::mem::transmute(objc_msgSend as *const ());
            msg1(tile, sel(c"setBadgeLabel:"), ptr::null_mut());
        });
    }

    pub fn sync_active(enabled: bool) {
        if !enabled {
            return;
        }
        ensure_swizzled();
        // SAFETY: `_dispatch_main_q` is GCD's static main queue and `clear_dock_badge_main` is a valid C callback.
        unsafe {
            dispatch_async_f(
                &_dispatch_main_q as *const c_void,
                ptr::null_mut(),
                clear_dock_badge_main,
            );
        }
    }
}

#[cfg(all(target_os = "windows", not(test)))]
mod windows {
    use std::ffi::{c_char, c_void};
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::{Mutex, PoisonError};

    use phencord_hook::InlineHook;

    const FLASHW_STOP: u32 = 0;

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct FlashwInfo {
        cb_size: u32,
        hwnd: *mut c_void,
        dw_flags: u32,
        u_count: u32,
        dw_timeout: u32,
    }

    type FlashWindowExFn = unsafe extern "system" fn(*const FlashwInfo) -> i32;

    static HOOKED: AtomicBool = AtomicBool::new(false);
    static ATTACH_LOCK: Mutex<()> = Mutex::new(());
    static ORIG_FLASH_WINDOW_EX: AtomicUsize = AtomicUsize::new(0);

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetModuleHandleA(lp_module_name: *const c_char) -> *mut c_void;
        fn GetProcAddress(h_module: *mut c_void, lp_proc_name: *const c_char) -> *const c_void;
    }

    unsafe extern "system" fn detour_flash_window_ex(pfwi: *const FlashwInfo) -> i32 {
        let tramp = ORIG_FLASH_WINDOW_EX.load(Ordering::Acquire);
        if tramp == 0 {
            return 0;
        }
        // SAFETY: `ORIG_FLASH_WINDOW_EX` was published by `attach_into` for `user32!FlashWindowEx`.
        let orig: FlashWindowExFn = unsafe { std::mem::transmute(tramp) };
        if !pfwi.is_null()
            && crate::plugins::notifications_state::should_suppress_system_badge()
        {
            // SAFETY: `pfwi` is a valid non-null `PFLASHWINFO` passed by the caller.
            let info = unsafe { *pfwi };
            if info.dw_flags != FLASHW_STOP {
                let stop = FlashwInfo {
                    cb_size: std::mem::size_of::<FlashwInfo>() as u32,
                    hwnd: info.hwnd,
                    dw_flags: FLASHW_STOP,
                    u_count: 0,
                    dw_timeout: 0,
                };
                // SAFETY: Calling original `FlashWindowEx` with a valid stack `FlashwInfo`.
                return unsafe { orig(&stop) };
            }
        }
        // SAFETY: Forwarding original `pfwi` to `FlashWindowEx`.
        unsafe { orig(pfwi) }
    }

    fn ensure_hooked() {
        if HOOKED.load(Ordering::Acquire) {
            return;
        }
        let _guard = ATTACH_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
        if HOOKED.load(Ordering::Acquire) {
            return;
        }
        // SAFETY: Resolving `user32!FlashWindowEx` and installing an atomic `attach_into` detour.
        unsafe {
            let user32 = GetModuleHandleA(c"user32.dll".as_ptr());
            if user32.is_null() {
                return;
            }
            let addr = GetProcAddress(user32, c"FlashWindowEx".as_ptr()) as usize;
            if addr == 0 {
                return;
            }
            match InlineHook::attach_into(
                addr,
                detour_flash_window_ex as *const () as usize,
                &ORIG_FLASH_WINDOW_EX,
            ) {
                Ok(h) => {
                    let _ = h.leak();
                    HOOKED.store(true, Ordering::Release);
                    log::info!("system_badge: lazily hooked user32!FlashWindowEx");
                }
                Err(e) => log::warn!("system_badge: failed to hook FlashWindowEx: {e}"),
            }
        }
    }

    pub fn sync_active(enabled: bool) {
        if !enabled {
            return;
        }
        ensure_hooked();
        let hwnd = crate::native_input::attached_hwnd();
        let tramp = ORIG_FLASH_WINDOW_EX.load(Ordering::Acquire);
        if !hwnd.is_null() && tramp != 0 {
            // SAFETY: `tramp` is the published `FlashWindowEx` trampoline and `stop` is initialized.
            let orig: FlashWindowExFn = unsafe { std::mem::transmute(tramp) };
            let stop = FlashwInfo {
                cb_size: std::mem::size_of::<FlashwInfo>() as u32,
                hwnd,
                dw_flags: FLASHW_STOP,
                u_count: 0,
                dw_timeout: 0,
            };
            // SAFETY: Invoking `FlashWindowEx` trampoline with valid stack `FlashwInfo`.
            let _ = unsafe { orig(&stop) };
        }
    }
}
