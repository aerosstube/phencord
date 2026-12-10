//! Bottom-right floating update toast anchored to Discord Phoenix's active window
//! (Vencord-style update notification that still works even when a Discord update breaks GPUI hooks).

#[cfg(target_os = "macos")]
mod os {
    use std::ffi::{c_char, c_void, CStr, CString};
    use std::ptr;
    use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
    use std::sync::{Arc, Condvar, Mutex, OnceLock, PoisonError};
    use std::time::{Duration, Instant};

    type Id = *mut c_void;
    type Sel = *mut c_void;

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct CGPoint {
        x: f64,
        y: f64,
    }
    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct CGSize {
        width: f64,
        height: f64,
    }
    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct CGRect {
        origin: CGPoint,
        size: CGSize,
    }

    extern "C" {
        fn objc_getClass(name: *const c_char) -> Id;
        fn sel_registerName(name: *const c_char) -> Sel;
        fn objc_msgSend();
        #[cfg(target_arch = "x86_64")]
        fn objc_msgSend_stret();
        fn objc_autoreleasePoolPush() -> *mut c_void;
        fn objc_autoreleasePoolPop(pool: *mut c_void);
        static _dispatch_main_q: c_void;
        fn dispatch_async_f(
            queue: *const c_void,
            context: *mut c_void,
            work: extern "C" fn(*mut c_void),
        );
    }

    #[inline]
    unsafe fn sel(name: &CStr) -> Sel {
        unsafe { sel_registerName(name.as_ptr()) }
    }
    #[inline]
    unsafe fn cls(name: &CStr) -> Id {
        unsafe { objc_getClass(name.as_ptr()) }
    }

    #[inline]
    unsafe fn msg_send_rect(obj: Id, selector: Sel) -> CGRect {
        #[cfg(target_arch = "aarch64")]
        {
            let f: unsafe extern "C" fn(Id, Sel) -> CGRect =
                std::mem::transmute(objc_msgSend as *const ());
            f(obj, selector)
        }
        #[cfg(target_arch = "x86_64")]
        {
            let mut out = CGRect::default();
            let f: unsafe extern "C" fn(*mut CGRect, Id, Sel) =
                std::mem::transmute(objc_msgSend_stret as *const ());
            f(&mut out, obj, selector);
            out
        }
    }

    macro_rules! msg_send {
        ($obj:expr, $sel:expr => $ret:ty) => {{
            let f: unsafe extern "C" fn(Id, Sel) -> $ret =
                std::mem::transmute(objc_msgSend as *const ());
            f($obj, $sel)
        }};
        ($obj:expr, $sel:expr; $(($arg:expr, $ty:ty)),+ => $ret:ty) => {{
            let f: unsafe extern "C" fn(Id, Sel, $($ty),+) -> $ret =
                std::mem::transmute(objc_msgSend as *const ());
            f($obj, $sel, $($arg),+)
        }};
    }

    struct AutoreleasePool(*mut c_void);

    impl AutoreleasePool {
        #[inline]
        unsafe fn new() -> Self {
            Self(unsafe { objc_autoreleasePoolPush() })
        }
    }

    impl Drop for AutoreleasePool {
        fn drop(&mut self) {
            unsafe { objc_autoreleasePoolPop(self.0) };
        }
    }

    static ACTIVE_TOAST: AtomicUsize = AtomicUsize::new(0);
    static ACTIVE_HOST: AtomicUsize = AtomicUsize::new(0);
    static TOAST_GEN: AtomicU64 = AtomicU64::new(0);

    struct DismissTimerState {
        mu: Mutex<Option<(Instant, u64)>>,
        cv: Condvar,
    }

    static DISMISS_TIMER: OnceLock<Arc<DismissTimerState>> = OnceLock::new();

    fn schedule_coalesced_dismiss(gen: u64) {
        let timer = DISMISS_TIMER
            .get_or_init(|| {
                let st = Arc::new(DismissTimerState {
                    mu: Mutex::new(None),
                    cv: Condvar::new(),
                });
                let worker_st = Arc::clone(&st);
                let _ = std::thread::Builder::new()
                    .name("phencord-toast-dismiss".to_owned())
                    .spawn(move || loop {
                        let fire_gen = {
                            let mut guard = worker_st
                                .mu
                                .lock()
                                .unwrap_or_else(PoisonError::into_inner);
                            loop {
                                match *guard {
                                    None => {
                                        guard = worker_st
                                            .cv
                                            .wait(guard)
                                            .unwrap_or_else(PoisonError::into_inner);
                                    }
                                    Some((deadline, target_gen)) => {
                                        let now = Instant::now();
                                        if now >= deadline {
                                            *guard = None;
                                            break target_gen;
                                        }
                                        let rem = deadline.saturating_duration_since(now);
                                        guard = worker_st
                                            .cv
                                            .wait_timeout(guard, rem)
                                            .unwrap_or_else(PoisonError::into_inner)
                                            .0;
                                    }
                                }
                            }
                        };
                        unsafe {
                            dispatch_async_f(
                                &_dispatch_main_q as *const c_void,
                                fire_gen as usize as *mut c_void,
                                dismiss_if_matching,
                            );
                        }
                    });
                st
            })
            .clone();

        let mut guard = timer.mu.lock().unwrap_or_else(PoisonError::into_inner);
        *guard = Some((Instant::now() + Duration::from_secs(7), gen));
        timer.cv.notify_one();
    }

    struct ToastPayload {
        title: CString,
        body: CString,
        gen: u64,
    }

    /// Checks by raw pointer identity whether `target` is still an active window in `NSApp.windows`.
    unsafe fn is_window_in_app(app: Id, target: Id) -> bool {
        if app.is_null() || target.is_null() {
            return false;
        }
        let windows: Id = unsafe { msg_send!(app, sel(c"windows") => Id) };
        if windows.is_null() {
            return false;
        }
        let count: usize = unsafe { msg_send!(windows, sel(c"count") => usize) };
        for i in 0..count {
            let w: Id = unsafe { msg_send!(windows, sel(c"objectAtIndex:"); (i, usize) => Id) };
            if w == target {
                return true;
            }
        }
        false
    }

    /// Detaches, closes, and releases any active toast and releases our retained host reference.
    unsafe fn dismiss_active_toast(app: Id) {
        let win = ACTIVE_TOAST.swap(0, Ordering::AcqRel) as Id;
        let host = ACTIVE_HOST.swap(0, Ordering::AcqRel) as Id;
        if !win.is_null() {
            unsafe {
                if !host.is_null() && is_window_in_app(app, host) {
                    msg_send!(host, sel(c"removeChildWindow:"); (win, Id) => ());
                }
                msg_send!(win, sel(c"orderOut:"); (ptr::null_mut(), Id) => ());
                msg_send!(win, sel(c"close") => ());
                msg_send!(win, sel(c"release") => ());
            }
        }
        if !host.is_null() {
            unsafe { msg_send!(host, sel(c"release") => ()) };
        }
    }

    extern "C" fn dismiss_if_matching(raw_gen: *mut c_void) {
        let target_gen = raw_gen as usize as u64;
        if TOAST_GEN.load(Ordering::Acquire) != target_gen {
            return;
        }
        unsafe {
            let _pool = AutoreleasePool::new();
            let app: Id = msg_send!(cls(c"NSApplication"), sel(c"sharedApplication") => Id);
            dismiss_active_toast(app);
        }
    }

    unsafe fn ns_str(s: &CStr) -> Id {
        let cls_str = unsafe { cls(c"NSString") };
        unsafe { msg_send!(cls_str, sel(c"stringWithUTF8String:"); (s.as_ptr(), *const c_char) => Id) }
    }

    extern "C" fn show_on_main(raw: *mut c_void) {
        let payload = unsafe { Box::from_raw(raw as *mut ToastPayload) };
        // Coalesce burst notifications: skip superseded payloads before creating any NSWindow.
        if TOAST_GEN.load(Ordering::Acquire) != payload.gen {
            return;
        }
        unsafe {
            let _pool = AutoreleasePool::new();
            let app: Id = msg_send!(cls(c"NSApplication"), sel(c"sharedApplication") => Id);
            if app.is_null() {
                return;
            }
            let windows: Id = msg_send!(app, sel(c"windows") => Id);
            if windows.is_null() {
                return;
            }
            let count: usize = msg_send!(windows, sel(c"count") => usize);
            let mut host_win: Id = ptr::null_mut();
            for i in 0..count {
                let w: Id = msg_send!(windows, sel(c"objectAtIndex:"); (i, usize) => Id);
                if w.is_null() {
                    continue;
                }
                let visible: i8 = msg_send!(w, sel(c"isVisible") => i8);
                let style: usize = msg_send!(w, sel(c"styleMask") => usize);
                if visible != 0 && (style & 1) != 0 {
                    host_win = w;
                    break;
                }
            }
            if host_win.is_null() {
                return;
            }

            let host_frame = msg_send_rect(host_win, sel(c"frame"));
            let toast_w = 370.0_f64;
            let toast_h = 84.0_f64;
            let margin = 18.0_f64;
            let frame = CGRect {
                origin: CGPoint {
                    x: host_frame.origin.x + host_frame.size.width - toast_w - margin,
                    y: host_frame.origin.y + margin,
                },
                size: CGSize {
                    width: toast_w,
                    height: toast_h,
                },
            };

            // Borderless non-activating child NSWindow anchored to bottom-right of Discord.
            let win_alloc: Id = msg_send!(cls(c"NSWindow"), sel(c"alloc") => Id);
            let toast_win: Id = msg_send!(
                win_alloc,
                sel(c"initWithContentRect:styleMask:backing:defer:");
                (frame, CGRect),
                (0usize, usize),
                (2usize, usize),
                (0i8, i8)
                => Id
            );
            if toast_win.is_null() {
                return;
            }
            // Keep explicit +1 ownership across `close` so `dismiss_active_toast` can safely release.
            msg_send!(toast_win, sel(c"setReleasedWhenClosed:"); (0i8, i8) => ());
            msg_send!(toast_win, sel(c"setOpaque:"); (0i8, i8) => ());
            let clear: Id = msg_send!(cls(c"NSColor"), sel(c"clearColor") => Id);
            msg_send!(toast_win, sel(c"setBackgroundColor:"); (clear, Id) => ());
            msg_send!(toast_win, sel(c"setHasShadow:"); (1i8, i8) => ());

            let content: Id = msg_send!(toast_win, sel(c"contentView") => Id);
            if content.is_null() {
                msg_send!(toast_win, sel(c"close") => ());
                msg_send!(toast_win, sel(c"release") => ());
                return;
            }
            msg_send!(content, sel(c"setWantsLayer:"); (1i8, i8) => ());
            let layer: Id = msg_send!(content, sel(c"layer") => Id);
            if !layer.is_null() {
                let bg: Id = msg_send!(
                    cls(c"NSColor"),
                    sel(c"colorWithRed:green:blue:alpha:");
                    (0.09f64, f64), (0.10f64, f64), (0.16f64, f64), (0.96f64, f64)
                    => Id
                );
                let cg_bg: Id = msg_send!(bg, sel(c"CGColor") => Id);
                msg_send!(layer, sel(c"setBackgroundColor:"); (cg_bg, Id) => ());
                msg_send!(layer, sel(c"setCornerRadius:"); (12.0f64, f64) => ());
                let border: Id = msg_send!(
                    cls(c"NSColor"),
                    sel(c"colorWithRed:green:blue:alpha:");
                    (0.49f64, f64), (0.36f64, f64), (1.0f64, f64), (0.65f64, f64)
                    => Id
                );
                let cg_border: Id = msg_send!(border, sel(c"CGColor") => Id);
                msg_send!(layer, sel(c"setBorderColor:"); (cg_border, Id) => ());
                msg_send!(layer, sel(c"setBorderWidth:"); (1.2f64, f64) => ());
            }

            // Title and message labels.
            let title_lbl: Id = msg_send!(
                cls(c"NSTextField"),
                sel(c"labelWithString:");
                (ns_str(&payload.title), Id)
                => Id
            );
            let white: Id = msg_send!(cls(c"NSColor"), sel(c"whiteColor") => Id);
            let bold_font: Id =
                msg_send!(cls(c"NSFont"), sel(c"boldSystemFontOfSize:"); (13.0f64, f64) => Id);
            msg_send!(title_lbl, sel(c"setTextColor:"); (white, Id) => ());
            msg_send!(title_lbl, sel(c"setFont:"); (bold_font, Id) => ());
            msg_send!(
                title_lbl,
                sel(c"setFrame:");
                (CGRect { origin: CGPoint { x: 14.0, y: 50.0 }, size: CGSize { width: toast_w - 28.0, height: 22.0 } }, CGRect)
                => ()
            );
            msg_send!(content, sel(c"addSubview:"); (title_lbl, Id) => ());

            let body_lbl: Id = msg_send!(
                cls(c"NSTextField"),
                sel(c"wrappingLabelWithString:");
                (ns_str(&payload.body), Id)
                => Id
            );
            let muted: Id = msg_send!(
                cls(c"NSColor"),
                sel(c"colorWithRed:green:blue:alpha:");
                (0.65f64, f64), (0.69f64, f64), (0.80f64, f64), (1.0f64, f64)
                => Id
            );
            let reg_font: Id =
                msg_send!(cls(c"NSFont"), sel(c"systemFontOfSize:"); (11.5f64, f64) => Id);
            msg_send!(body_lbl, sel(c"setTextColor:"); (muted, Id) => ());
            msg_send!(body_lbl, sel(c"setFont:"); (reg_font, Id) => ());
            msg_send!(
                body_lbl,
                sel(c"setFrame:");
                (CGRect { origin: CGPoint { x: 14.0, y: 10.0 }, size: CGSize { width: toast_w - 28.0, height: 38.0 } }, CGRect)
                => ()
            );
            msg_send!(content, sel(c"addSubview:"); (body_lbl, Id) => ());

            // Dismiss any existing toast before showing the new one.
            dismiss_active_toast(app);

            // Retain host window so `ACTIVE_HOST` can never become a dangling pointer.
            let retained_host: Id = msg_send!(host_win, sel(c"retain") => Id);

            // Attach above Discord's window (NSWindowAbove = 1).
            msg_send!(
                host_win,
                sel(c"addChildWindow:ordered:");
                (toast_win, Id),
                (1isize, isize)
                => ()
            );
            msg_send!(toast_win, sel(c"orderFront:"); (ptr::null_mut(), Id) => ());
            ACTIVE_TOAST.store(toast_win as usize, Ordering::Release);
            ACTIVE_HOST.store(retained_host as usize, Ordering::Release);

            // Auto-dismiss after 7 seconds via a single coalescing timer thread.
            schedule_coalesced_dismiss(payload.gen);
        }
    }

    pub fn show_update_toast(title: &str, body: &str) {
        let Ok(c_title) = CString::new(title) else {
            return;
        };
        let Ok(c_body) = CString::new(body) else {
            return;
        };
        let gen = TOAST_GEN.fetch_add(1, Ordering::AcqRel).wrapping_add(1);
        let boxed = Box::new(ToastPayload {
            title: c_title,
            body: c_body,
            gen,
        });
        unsafe {
            dispatch_async_f(
                &_dispatch_main_q as *const c_void,
                Box::into_raw(boxed).cast(),
                show_on_main,
            );
        }
    }
}

#[cfg(not(target_os = "macos"))]
mod os {
    pub fn show_update_toast(title: &str, body: &str) {
        log::info!("toast: {title} - {body}");
    }
}

pub use os::show_update_toast;
