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
    use std::sync::{Mutex, PoisonError};

    type OpenUrlFn = unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void) -> u8;

    static HOOKED: AtomicBool = AtomicBool::new(false);
    static ATTACH_LOCK: Mutex<()> = Mutex::new(());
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
        // SAFETY: `name` is a NUL-terminated static selector name.
        unsafe { sel_registerName(name.as_ptr()) }
    }

    unsafe fn nsurl_to_rust(ns_url: *mut c_void) -> Option<String> {
        if ns_url.is_null() {
            return None;
        }
        // SAFETY: Sending `-[NSURL absoluteString]` and `-[NSString UTF8String]` on a valid `NSURL*`.
        let cstr = unsafe {
            let msg0: unsafe extern "C" fn(*mut c_void, *mut c_void) -> *mut c_void =
                std::mem::transmute(objc_msgSend as *const ());
            let abs = msg0(ns_url, sel(c"absoluteString"));
            if abs.is_null() {
                return None;
            }
            let utf8: unsafe extern "C" fn(*mut c_void, *mut c_void) -> *const c_char =
                std::mem::transmute(objc_msgSend as *const ());
            utf8(abs, sel(c"UTF8String"))
        };
        if cstr.is_null() {
            return None;
        }
        let raw = cstr.cast::<u8>();
        let mut len = 0usize;
        // SAFETY: `cstr` is a NUL-terminated UTF-8 buffer bounded to 4096 bytes.
        unsafe {
            while len < 4096 && *raw.add(len) != 0 {
                len += 1;
            }
            std::str::from_utf8(std::slice::from_raw_parts(raw, len))
                .ok()
                .map(str::to_owned)
        }
    }

    unsafe fn rust_to_nsurl(url: &str) -> *mut c_void {
        let Ok(cstr) = CString::new(url) else {
            return std::ptr::null_mut();
        };
        // SAFETY: Calling `+[NSString stringWithUTF8String:]` and `+[NSURL URLWithString:]` with valid NUL-terminated C string.
        unsafe {
            let ns_str_cls = objc_getClass(c"NSString".as_ptr());
            let ns_url_cls = objc_getClass(c"NSURL".as_ptr());
            if ns_str_cls.is_null() || ns_url_cls.is_null() {
                return std::ptr::null_mut();
            }
            let mk_str: unsafe extern "C" fn(*mut c_void, *mut c_void, *const c_char) -> *mut c_void =
                std::mem::transmute(objc_msgSend as *const ());
            let ns_str = mk_str(ns_str_cls, sel(c"stringWithUTF8String:"), cstr.as_ptr());
            if ns_str.is_null() {
                return std::ptr::null_mut();
            }
            let mk_url: unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void) -> *mut c_void =
                std::mem::transmute(objc_msgSend as *const ());
            mk_url(ns_url_cls, sel(c"URLWithString:"), ns_str)
        }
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
        // SAFETY: `ORIG_OPEN_URL` was stored with Release ordering before `method_setImplementation`.
        let orig: OpenUrlFn = unsafe { std::mem::transmute(orig_raw) };

        let rewritten = std::panic::catch_unwind(|| {
            // SAFETY: `ns_url` is the `NSURL*` argument passed to `-[NSWorkspace openURL:]`.
            let raw = unsafe { nsurl_to_rust(ns_url) }?;
            crate::plugins::network_urls::rewrite_external_url_if_active(&raw)
        })
        .ok()
        .flatten();

        if let Some(target_uri) = rewritten {
            // SAFETY: `target_uri` is a validated native app URI; forwarding to original IMP.
            let native_url = unsafe { rust_to_nsurl(&target_uri) };
            if !native_url.is_null() {
                // SAFETY: Calling original `-[NSWorkspace openURL:]` IMP with valid `NSURL*`.
                let ok = unsafe { orig(this, cmd, native_url) };
                if ok != 0 {
                    return ok;
                }
            }
        }
        // SAFETY: Falling back to original `-[NSWorkspace openURL:]` IMP with original arguments.
        unsafe { orig(this, cmd, ns_url) }
    }

    pub fn sync_active(enabled: bool) {
        if !enabled || HOOKED.load(Ordering::Acquire) {
            return;
        }
        let _guard = ATTACH_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
        if HOOKED.load(Ordering::Acquire) {
            return;
        }
        // SAFETY: Swizzling `-[NSWorkspace openURL:]` after publishing original IMP into `ORIG_OPEN_URL`.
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
            HOOKED.store(true, Ordering::Release);
            log::info!("open_in_app: lazily swizzled -[NSWorkspace openURL:]");
        }
    }
}

#[cfg(all(target_os = "windows", not(test)))]
mod windows {
    use std::cell::Cell;
    use std::ffi::{c_char, c_void};
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::{Mutex, PoisonError};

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

    #[repr(C, align(8))]
    struct AlignedExecInfo([u8; 256]);

    static HOOKED: AtomicBool = AtomicBool::new(false);
    static ATTACH_LOCK: Mutex<()> = Mutex::new(());
    static ORIG_SHELL_EXECUTE_W: AtomicUsize = AtomicUsize::new(0);
    static ORIG_SHELL_EXECUTE_EX_W: AtomicUsize = AtomicUsize::new(0);

    thread_local! {
        static IN_SHELL_EXEC: Cell<bool> = const { Cell::new(false) };
    }

    struct ExecReentrancyGuard;

    impl ExecReentrancyGuard {
        fn enter() -> Option<Self> {
            IN_SHELL_EXEC.with(|flag| {
                if flag.get() {
                    None
                } else {
                    flag.set(true);
                    Some(Self)
                }
            })
        }
    }

    impl Drop for ExecReentrancyGuard {
        fn drop(&mut self) {
            IN_SHELL_EXEC.with(|flag| flag.set(false));
        }
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetModuleHandleA(lp_module_name: *const c_char) -> *mut c_void;
        fn LoadLibraryA(lp_lib_file_name: *const c_char) -> *mut c_void;
        fn GetProcAddress(h_module: *mut c_void, lp_proc_name: *const c_char) -> *const c_void;
    }

    unsafe fn wide_to_rust_capped(ptr: *const u16, max_units: usize) -> Option<String> {
        if ptr.is_null() {
            return None;
        }
        let mut len = 0usize;
        // SAFETY: `ptr` is a NUL-terminated Win32 UTF-16 string bounded by `max_units`.
        let slice = unsafe {
            while len < max_units && *ptr.add(len) != 0 {
                len += 1;
            }
            if len == 0 {
                return None;
            }
            std::slice::from_raw_parts(ptr, len)
        };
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
        // SAFETY: `ORIG_SHELL_EXECUTE_W` was published by `attach_into` for `ShellExecuteW`.
        let orig: ShellExecuteWFn = unsafe { std::mem::transmute(tramp) };

        let Some(_reentrancy) = ExecReentrancyGuard::enter() else {
            // SAFETY: Re-entrant call forwards directly to original `ShellExecuteW`.
            return unsafe {
                orig(hwnd, lp_operation, lp_file, lp_parameters, lp_directory, n_show_cmd)
            };
        };

        let rewritten = std::panic::catch_unwind(|| {
            // SAFETY: `lp_file` is the NUL-terminated UTF-16 target passed to `ShellExecuteW`.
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
            // SAFETY: `wide` is NUL-terminated UTF-16 and lives across the trampoline call.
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
        // SAFETY: `_reentrancy` stays held so `ShellExecuteW -> ShellExecuteExW` fallback will not double-rewrite.
        unsafe { orig(hwnd, lp_operation, lp_file, lp_parameters, lp_directory, n_show_cmd) }
    }

    unsafe extern "system" fn detour_shell_execute_ex_w(info_ptr: *mut u8) -> i32 {
        let tramp = ORIG_SHELL_EXECUTE_EX_W.load(Ordering::Acquire);
        if tramp == 0 {
            return 0;
        }
        // SAFETY: `ORIG_SHELL_EXECUTE_EX_W` was published by `attach_into` for `ShellExecuteExW`.
        let orig: ShellExecuteExWFn = unsafe { std::mem::transmute(tramp) };
        if info_ptr.is_null() {
            // SAFETY: Forwarding null argument unchanged to original `ShellExecuteExW`.
            return unsafe { orig(info_ptr) };
        }
        let Some(_reentrancy) = ExecReentrancyGuard::enter() else {
            // SAFETY: Re-entrant call (e.g. from `ShellExecuteW` fallback) passes straight through.
            return unsafe { orig(info_ptr) };
        };

        // `SHELLEXECUTEINFOW` on 64-bit Windows: `cbSize@0`, `lpFile@24`.
        // SAFETY: `info_ptr` is a non-null `LPSHELLEXECUTEINFOW`; checking `cbSize` before reading `lpFile`.
        let cb_size = unsafe { info_ptr.cast::<u32>().read_unaligned() } as usize;
        if !(48..=256).contains(&cb_size) {
            // SAFETY: Forwarding unchanged `info_ptr` to original `ShellExecuteExW`.
            return unsafe { orig(info_ptr) };
        }
        // SAFETY: `cb_size >= 48` guarantees offset 24 (`lpFile`) is in bounds.
        let orig_lp_file = unsafe { info_ptr.add(24).cast::<*const u16>().read_unaligned() };

        let rewritten = std::panic::catch_unwind(|| {
            // SAFETY: `orig_lp_file` is the NUL-terminated UTF-16 `lpFile` field.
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
            let mut copy = AlignedExecInfo([0u8; 256]);
            // SAFETY: `copy` is 8-byte aligned, `cb_size <= 256`, and `wide` stays live during `orig`.
            unsafe {
                std::ptr::copy_nonoverlapping(info_ptr, copy.0.as_mut_ptr(), cb_size);
                copy.0
                    .as_mut_ptr()
                    .add(24)
                    .cast::<*const u16>()
                    .write_unaligned(wide.as_ptr());
                let ok = orig(copy.0.as_mut_ptr());
                if ok != 0 {
                    // Copy output fields (`hInstApp`, `hProcess`, etc.) back while preserving caller's `lpFile`.
                    copy.0
                        .as_mut_ptr()
                        .add(24)
                        .cast::<*const u16>()
                        .write_unaligned(orig_lp_file);
                    std::ptr::copy_nonoverlapping(copy.0.as_ptr(), info_ptr, cb_size);
                    return ok;
                }
            }
        }
        // SAFETY: Forwarding original `info_ptr` to `ShellExecuteExW`.
        unsafe { orig(info_ptr) }
    }

    pub fn sync_active(enabled: bool) {
        if !enabled || HOOKED.load(Ordering::Acquire) {
            return;
        }
        let _guard = ATTACH_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
        if HOOKED.load(Ordering::Acquire) {
            return;
        }
        // SAFETY: Resolving `shell32.dll` exports and installing atomic `attach_into` inline detours.
        unsafe {
            let mut shell32 = GetModuleHandleA(c"shell32.dll".as_ptr());
            if shell32.is_null() {
                shell32 = LoadLibraryA(c"shell32.dll".as_ptr());
            }
            if shell32.is_null() {
                return;
            }
            let mut hooked = 0usize;
            if ORIG_SHELL_EXECUTE_W.load(Ordering::Acquire) == 0 {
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
            } else {
                hooked += 1;
            }
            if ORIG_SHELL_EXECUTE_EX_W.load(Ordering::Acquire) == 0 {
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
            } else {
                hooked += 1;
            }
            if hooked > 0 {
                HOOKED.store(true, Ordering::Release);
                log::info!("open_in_app: lazily hooked {hooked} shell32 URL launcher(s)");
            }
        }
    }
}
