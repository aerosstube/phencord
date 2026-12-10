//! OS-native external URL launcher hook for `OpenInApp` (`openInApp`).
//!
//! Strictly lazy: attaches zero hooks until `OpenInApp` is enabled.
//! - macOS: swizzles `-[NSWorkspace openURL:]` and transparently falls back to the original
//!   HTTPS URL if the target desktop app scheme is not installed.
//! - Windows: hooks `shell32!ShellExecuteW` and `shell32!ShellExecuteExW` via
//!   `InlineHook::attach_into` with automatic browser fallback when the native app is absent.

/// Synchronizes native URL rewriting hooks with the current `OpenInApp` enabled state.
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
    use std::ffi::{c_char, c_void, CStr, CString};
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    type OpenUrlFn = unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void) -> u8;

    static HOOKED: AtomicBool = AtomicBool::new(false);
    static ORIG_OPEN_URL: AtomicUsize = AtomicUsize::new(0);

    #[link(name = "AppKit", kind = "framework")]
    #[link(name = "objc")]
    unsafe extern "C" {
        fn objc_getClass(name: *const c_char) -> *mut c_void;
        fn sel_registerName(name: *const c_char) -> *mut c_void;
        fn class_getInstanceMethod(cls: *mut c_void, sel: *mut c_void) -> *mut c_void;
        fn method_getImplementation(method: *mut c_void) -> *const c_void;
        fn method_setImplementation(method: *mut c_void, imp: *const c_void) -> *const c_void;
        fn objc_msgSend();
    }

    #[inline]
    unsafe fn sel(name: &CStr) -> *mut c_void {
        unsafe { sel_registerName(name.as_ptr()) }
    }

    unsafe fn nsurl_to_rust(ns_url: *mut c_void) -> Option<String> {
        if ns_url.is_null() {
            return None;
        }
        let msg0: unsafe extern "C" fn(*mut c_void, *mut c_void) -> *mut c_void =
            unsafe { std::mem::transmute(objc_msgSend as *const ()) };
        let abs = unsafe { msg0(ns_url, sel(c"absoluteString")) };
        if abs.is_null() {
            return None;
        }
        let utf8: unsafe extern "C" fn(*mut c_void, *mut c_void) -> *const c_char =
            unsafe { std::mem::transmute(objc_msgSend as *const ()) };
        let cstr = unsafe { utf8(abs, sel(c"UTF8String")) };
        if cstr.is_null() {
            return None;
        }
        let raw = cstr.cast::<u8>();
        let mut len = 0usize;
        while len < 4096 && unsafe { *raw.add(len) } != 0 {
            len += 1;
        }
        std::str::from_utf8(unsafe { std::slice::from_raw_parts(raw, len) })
            .ok()
            .map(str::to_owned)
    }

    unsafe fn rust_to_nsurl(url: &str) -> *mut c_void {
        let Ok(cstr) = CString::new(url) else {
            return std::ptr::null_mut();
        };
        let ns_str_cls = unsafe { objc_getClass(c"NSString".as_ptr()) };
        let ns_url_cls = unsafe { objc_getClass(c"NSURL".as_ptr()) };
        if ns_str_cls.is_null() || ns_url_cls.is_null() {
            return std::ptr::null_mut();
        }
        let mk_str: unsafe extern "C" fn(*mut c_void, *mut c_void, *const c_char) -> *mut c_void =
            unsafe { std::mem::transmute(objc_msgSend as *const ()) };
        let ns_str = unsafe { mk_str(ns_str_cls, sel(c"stringWithUTF8String:"), cstr.as_ptr()) };
        if ns_str.is_null() {
            return std::ptr::null_mut();
        }
        let mk_url: unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void) -> *mut c_void =
            unsafe { std::mem::transmute(objc_msgSend as *const ()) };
        unsafe { mk_url(ns_url_cls, sel(c"URLWithString:"), ns_str) }
    }

    unsafe extern "C" fn swizzled_open_url(
        this: *mut c_void,
        cmd: *mut c_void,
        ns_url: *mut c_void,
    ) -> u8 {
        let orig_raw = ORIG_OPEN_URL.load(Ordering::Acquire);
        if orig_raw == 0 {
            return 0;
        }
        let orig: OpenUrlFn = unsafe { std::mem::transmute(orig_raw) };

        let rewritten = std::panic::catch_unwind(|| {
            let raw = unsafe { nsurl_to_rust(ns_url) }?;
            crate::plugins::network_urls::rewrite_external_url_if_active(&raw)
        })
        .ok()
        .flatten();

        if let Some(target_uri) = rewritten {
            let native_url = unsafe { rust_to_nsurl(&target_uri) };
            if !native_url.is_null() {
                let ok = unsafe { orig(this, cmd, native_url) };
                if ok != 0 {
                    return ok;
                }
            }
        }
        unsafe { orig(this, cmd, ns_url) }
    }

    pub fn sync_active(enabled: bool) {
        if !enabled || HOOKED.swap(true, Ordering::AcqRel) {
            return;
        }
        unsafe {
            let cls = objc_getClass(c"NSWorkspace".as_ptr());
            if cls.is_null() {
                return;
            }
            let method = class_getInstanceMethod(cls, sel(c"openURL:"));
            if method.is_null() {
                return;
            }
            let orig = method_getImplementation(method);
            if orig.is_null() {
                return;
            }
            ORIG_OPEN_URL.store(orig as usize, Ordering::Release);
            let _ = method_setImplementation(method, swizzled_open_url as *const c_void);
            log::info!("open_in_app: lazily swizzled -[NSWorkspace openURL:]");
        }
    }
}

#[cfg(all(target_os = "windows", not(test)))]
mod windows {
    use std::ffi::{c_char, c_void};
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    use phencord_hook::InlineHook;

    type ShellExecuteWFn = unsafe extern "system" fn(
        *mut c_void,
        *const u16,
        *const u16,
        *const u16,
        *const u16,
        i32,
    ) -> isize;
    type ShellExecuteExWFn = unsafe extern "system" fn(*mut u8) -> i32;

    static HOOKED: AtomicBool = AtomicBool::new(false);
    static ORIG_SHELL_EXECUTE_W: AtomicUsize = AtomicUsize::new(0);
    static ORIG_SHELL_EXECUTE_EX_W: AtomicUsize = AtomicUsize::new(0);

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetModuleHandleA(lp_module_name: *const c_char) -> *mut c_void;
        fn GetProcAddress(h_module: *mut c_void, lp_proc_name: *const c_char) -> *const c_void;
    }

    unsafe fn wide_to_rust_capped(ptr: *const u16, max_units: usize) -> Option<String> {
        if ptr.is_null() {
            return None;
        }
        let mut len = 0usize;
        while len < max_units && unsafe { *ptr.add(len) } != 0 {
            len += 1;
        }
        if len == 0 {
            return None;
        }
        let slice = unsafe { std::slice::from_raw_parts(ptr, len) };
        String::from_utf16(slice).ok()
    }

    unsafe extern "system" fn detour_shell_execute_w(
        hwnd: *mut c_void,
        lp_operation: *const u16,
        lp_file: *const u16,
        lp_parameters: *const u16,
        lp_directory: *const u16,
        n_show_cmd: i32,
    ) -> isize {
        let tramp = ORIG_SHELL_EXECUTE_W.load(Ordering::Acquire);
        if tramp == 0 {
            return 0;
        }
        let orig: ShellExecuteWFn = unsafe { std::mem::transmute(tramp) };

        let rewritten = std::panic::catch_unwind(|| {
            let raw = unsafe { wide_to_rust_capped(lp_file, 4096) }?;
            if !(raw.starts_with("https://") || raw.starts_with("http://")) {
                return None;
            }
            crate::plugins::network_urls::rewrite_external_url_if_active(&raw)
        })
        .ok()
        .flatten();

        if let Some(uri) = rewritten {
            let wide: Vec<u16> = uri.encode_utf16().chain(Some(0)).collect();
            let res = unsafe {
                orig(
                    hwnd,
                    lp_operation,
                    wide.as_ptr(),
                    lp_parameters,
                    lp_directory,
                    n_show_cmd,
                )
            };
            if res > 32 {
                return res;
            }
        }
        unsafe {
            orig(
                hwnd,
                lp_operation,
                lp_file,
                lp_parameters,
                lp_directory,
                n_show_cmd,
            )
        }
    }

    unsafe extern "system" fn detour_shell_execute_ex_w(info_ptr: *mut u8) -> i32 {
        let tramp = ORIG_SHELL_EXECUTE_EX_W.load(Ordering::Acquire);
        if tramp == 0 {
            return 0;
        }
        let orig: ShellExecuteExWFn = unsafe { std::mem::transmute(tramp) };
        if info_ptr.is_null() {
            return unsafe { orig(info_ptr) };
        }

        // `SHELLEXECUTEINFOW` on 64-bit Windows: `cbSize@0`, `lpFile@24`.
        let cb_size = unsafe { info_ptr.cast::<u32>().read_unaligned() } as usize;
        if !(48..=256).contains(&cb_size) {
            return unsafe { orig(info_ptr) };
        }
        let orig_lp_file = unsafe { info_ptr.add(24).cast::<*const u16>().read_unaligned() };

        let rewritten = std::panic::catch_unwind(|| {
            let raw = unsafe { wide_to_rust_capped(orig_lp_file, 4096) }?;
            if !(raw.starts_with("https://") || raw.starts_with("http://")) {
                return None;
            }
            crate::plugins::network_urls::rewrite_external_url_if_active(&raw)
        })
        .ok()
        .flatten();

        if let Some(uri) = rewritten {
            let wide: Vec<u16> = uri.encode_utf16().chain(Some(0)).collect();
            let mut copy = [0u8; 256];
            unsafe {
                std::ptr::copy_nonoverlapping(info_ptr, copy.as_mut_ptr(), cb_size);
                copy.as_mut_ptr()
                    .add(24)
                    .cast::<*const u16>()
                    .write_unaligned(wide.as_ptr());
                let ok = orig(copy.as_mut_ptr());
                if ok != 0 {
                    // Copy output fields (`hInstApp`, `hProcess`, etc.) back while preserving caller's `lpFile`.
                    copy.as_mut_ptr()
                        .add(24)
                        .cast::<*const u16>()
                        .write_unaligned(orig_lp_file);
                    std::ptr::copy_nonoverlapping(copy.as_ptr(), info_ptr, cb_size);
                    return ok;
                }
            }
        }
        unsafe { orig(info_ptr) }
    }

    pub fn sync_active(enabled: bool) {
        if !enabled || HOOKED.swap(true, Ordering::AcqRel) {
            return;
        }
        unsafe {
            let shell32 = GetModuleHandleA(c"shell32.dll".as_ptr());
            if shell32.is_null() {
                return;
            }
            let mut hooked = 0usize;
            let addr_w = GetProcAddress(shell32, c"ShellExecuteW".as_ptr()) as usize;
            if addr_w != 0 {
                if let Ok(h) = InlineHook::attach_into(
                    addr_w,
                    detour_shell_execute_w as *const () as usize,
                    &ORIG_SHELL_EXECUTE_W,
                ) {
                    let _ = h.leak();
                    hooked += 1;
                }
            }
            let addr_ex = GetProcAddress(shell32, c"ShellExecuteExW".as_ptr()) as usize;
            if addr_ex != 0 {
                if let Ok(h) = InlineHook::attach_into(
                    addr_ex,
                    detour_shell_execute_ex_w as *const () as usize,
                    &ORIG_SHELL_EXECUTE_EX_W,
                ) {
                    let _ = h.leak();
                    hooked += 1;
                }
            }
            if hooked > 0 {
                log::info!("open_in_app: lazily hooked {hooked} shell32 URL launcher(s)");
            }
        }
    }
}
