//! Native in-Discord keyboard input capture for Phencord's GPUI text fields.
//!
//! When a Phencord text input (such as FakeNitro's Hyper Link Text, Online Theme URL,
//! or Cloud Backend URL) is focused, intercepts keystrokes directly on the app main thread
//! so typing, Backspace, Enter, Escape, and Cmd/Ctrl+A/C/V/X work 100% natively inside
//! Discord with zero external browser panel and zero keystroke leakage to Discord behind it.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{LazyLock, Mutex, PoisonError};

/// Maximum UTF-8 byte length accepted by any native Phencord text input (prevents OOM / huge `config.json`).
pub const MAX_INPUT_BYTES: usize = 16_384;

fn truncate_utf8_to_max(s: &str, max_bytes: usize) -> String {
    if s.len() <= max_bytes {
        return s.to_owned();
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    s[..end].to_owned()
}

#[cfg_attr(not(any(target_os = "macos", target_os = "windows")), allow(dead_code))]
fn collect_sanitized_capped(src: &str, multiline: bool, strip_pua: bool, max_bytes: usize) -> String {
    if max_bytes == 0 || src.is_empty() {
        return String::new();
    }
    let mut out = String::with_capacity(src.len().min(max_bytes));
    let mut chars = src.chars().peekable();
    while let Some(mut c) = chars.next() {
        if c == '\r' {
            if chars.peek() == Some(&'\n') {
                let _ = chars.next();
            }
            c = '\n';
        }
        if strip_pua && ('\u{F700}'..='\u{F8FF}').contains(&c) {
            continue;
        }
        if c.is_control() && !(multiline && c == '\n') {
            continue;
        }
        if out.len() + c.len_utf8() > max_bytes {
            break;
        }
        out.push(c);
    }
    out
}

/// Decodes a Windows UTF-16 `WM_CHAR` / `WM_IME_CHAR` code unit stream (including surrogate pairs).
#[cfg_attr(not(any(target_os = "windows", test)), allow(dead_code))]
fn decode_win_utf16_unit(unit: u16, pending_high: &mut u16) -> Option<char> {
    if (0xD800..=0xDBFF).contains(&unit) {
        *pending_high = unit;
        return None;
    }
    if (0xDC00..=0xDFFF).contains(&unit) {
        let hi = std::mem::take(pending_high);
        if (0xD800..=0xDBFF).contains(&hi) {
            return char::decode_utf16([hi, unit]).next().and_then(Result::ok);
        }
        return None;
    }
    *pending_high = 0;
    char::from_u32(u32::from(unit))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum InputField {
    PluginSearch,
    FakeNitroHyperlinkText,
    OnlineThemeUrl,
    CloudBackendUrl,
    PluginSettingText,
}

#[derive(Default)]
struct InputState {
    focused: Option<InputField>,
    buffer: String,
    select_all: bool,
    /// Active `(plugin_id, setting_key)` when `InputField::PluginSettingText` is focused.
    active_plugin_setting: Option<(String, String)>,
    /// Persisted live search query for the Plugins page filter bar.
    plugin_search_query: String,
}

static STATE: LazyLock<Mutex<InputState>> = LazyLock::new(|| Mutex::new(InputState::default()));
static HAS_FOCUS: AtomicBool = AtomicBool::new(false);

pub fn is_focused(field: InputField) -> bool {
    HAS_FOCUS.load(Ordering::Acquire)
        && STATE
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .focused
            == Some(field)
}

pub fn has_any_focus() -> bool {
    HAS_FOCUS.load(Ordering::Acquire)
}

pub fn is_select_all(field: InputField) -> bool {
    let st = STATE.lock().unwrap_or_else(PoisonError::into_inner);
    st.focused == Some(field) && st.select_all
}

/// Focuses `field` with `initial` value so subsequent keystrokes edit it live.
pub fn focus(field: InputField, initial: &str) {
    ensure_ui_thread_hook();
    let mut st = STATE.lock().unwrap_or_else(PoisonError::into_inner);
    if st.focused == Some(field) && field != InputField::PluginSettingText {
        st.select_all = false;
        return;
    }
    st.focused = Some(field);
    st.buffer = if field == InputField::PluginSearch {
        truncate_utf8_to_max(&st.plugin_search_query, MAX_INPUT_BYTES)
    } else {
        truncate_utf8_to_max(initial, MAX_INPUT_BYTES)
    };
    if field != InputField::PluginSettingText {
        st.active_plugin_setting = None;
    }
    st.select_all = false;
    HAS_FOCUS.store(true, Ordering::Release);
}

pub fn focus_plugin_setting(plugin_id: &str, setting_key: &str, initial: &str) {
    ensure_ui_thread_hook();
    let mut st = STATE.lock().unwrap_or_else(PoisonError::into_inner);
    let target = (plugin_id.to_owned(), setting_key.to_owned());
    if st.focused == Some(InputField::PluginSettingText)
        && st.active_plugin_setting.as_ref() == Some(&target)
    {
        st.select_all = false;
        return;
    }
    st.focused = Some(InputField::PluginSettingText);
    st.active_plugin_setting = Some(target);
    st.buffer = truncate_utf8_to_max(initial, MAX_INPUT_BYTES);
    st.select_all = false;
    HAS_FOCUS.store(true, Ordering::Release);
}

pub fn is_plugin_setting_focused(plugin_id: &str, setting_key: &str) -> bool {
    if !HAS_FOCUS.load(Ordering::Acquire) {
        return false;
    }
    let st = STATE.lock().unwrap_or_else(PoisonError::into_inner);
    st.focused == Some(InputField::PluginSettingText)
        && st
            .active_plugin_setting
            .as_ref()
            .is_some_and(|(p, k)| p == plugin_id && k == setting_key)
}

#[cfg_attr(test, allow(dead_code))]
pub fn active_plugin_setting() -> Option<(String, String)> {
    STATE
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .active_plugin_setting
        .clone()
}

pub fn display_plugin_setting(plugin_id: &str, setting_key: &str, saved: &str) -> String {
    let st = STATE.lock().unwrap_or_else(PoisonError::into_inner);
    if st.focused == Some(InputField::PluginSettingText)
        && st
            .active_plugin_setting
            .as_ref()
            .is_some_and(|(p, k)| p == plugin_id && k == setting_key)
    {
        st.buffer.clone()
    } else {
        saved.to_owned()
    }
}

pub fn blur() {
    let had_focus = {
        let mut st = STATE.lock().unwrap_or_else(PoisonError::into_inner);
        let was_focused = st.focused.is_some();
        if st.focused == Some(InputField::PluginSearch) {
            st.plugin_search_query = st.buffer.clone();
        }
        st.focused = None;
        st.active_plugin_setting = None;
        st.select_all = false;
        HAS_FOCUS.store(false, Ordering::Release);
        was_focused
    };
    #[cfg(not(test))]
    if had_focus {
        crate::gpui::flush_pending_config_save();
    }
    #[cfg(test)]
    let _ = had_focus;
}

/// Ensures keyboard capture is only active while Phencord Settings is open.
/// If Settings is closed, automatically blurs any lingering focus and returns `false`.
#[cfg_attr(not(any(target_os = "macos", target_os = "windows")), allow(dead_code))]
fn ensure_settings_open_for_key_event() -> bool {
    if !crate::settings::is_open() {
        if has_any_focus() {
            blur();
        }
        return false;
    }
    true
}

/// Returns the current display text for `field` (live buffer while focused, else `saved`).
pub fn display_value(field: InputField, saved: &str) -> String {
    let st = STATE.lock().unwrap_or_else(PoisonError::into_inner);
    if st.focused == Some(field) {
        st.buffer.clone()
    } else if field == InputField::PluginSearch {
        st.plugin_search_query.clone()
    } else {
        saved.to_owned()
    }
}

pub fn plugin_search_query() -> String {
    let st = STATE.lock().unwrap_or_else(PoisonError::into_inner);
    if st.focused == Some(InputField::PluginSearch) {
        st.buffer.clone()
    } else {
        st.plugin_search_query.clone()
    }
}

pub fn clear_field_if_focused(field: InputField, new_val: &str) {
    let mut st = STATE.lock().unwrap_or_else(PoisonError::into_inner);
    if st.focused == Some(field) {
        st.buffer = truncate_utf8_to_max(new_val, MAX_INPUT_BYTES);
        st.select_all = false;
    }
}

#[cfg_attr(not(any(target_os = "macos", target_os = "windows")), allow(dead_code))]
#[derive(Clone, Debug)]
enum KeyEdit {
    Insert(String),
    Backspace { all: bool },
    SelectAll,
    Submit,
    Escape,
    Copy,
    Cut,
    Paste(String),
}

#[cfg_attr(not(any(target_os = "macos", target_os = "windows")), allow(dead_code))]
fn apply_edit(edit: KeyEdit) -> Option<String> {
    let (field, updated, submitted, copied) = {
        let mut st = STATE.lock().unwrap_or_else(PoisonError::into_inner);
        let field = st.focused?;
        let mut changed = false;
        let mut submitted = false;
        let mut copied: Option<String> = None;

        match edit {
            KeyEdit::Insert(text) => {
                let budget = if st.select_all {
                    MAX_INPUT_BYTES
                } else {
                    MAX_INPUT_BYTES.saturating_sub(st.buffer.len())
                };
                let clean = collect_sanitized_capped(&text, false, true, budget);
                if !clean.is_empty() {
                    if st.select_all {
                        st.buffer.clear();
                        st.select_all = false;
                    }
                    st.buffer.push_str(&clean);
                    changed = true;
                }
            }
            KeyEdit::Paste(text) => {
                let multiline = field == InputField::OnlineThemeUrl;
                let budget = if st.select_all {
                    MAX_INPUT_BYTES
                } else {
                    MAX_INPUT_BYTES.saturating_sub(st.buffer.len())
                };
                let clean = collect_sanitized_capped(&text, multiline, false, budget);
                if !clean.is_empty() {
                    if st.select_all {
                        st.buffer.clear();
                        st.select_all = false;
                    }
                    st.buffer.push_str(&clean);
                    changed = true;
                }
            }
            KeyEdit::Backspace { all } => {
                if all || st.select_all {
                    if !st.buffer.is_empty() || st.select_all {
                        st.buffer.clear();
                        st.select_all = false;
                        changed = true;
                    }
                } else if st.buffer.pop().is_some() {
                    changed = true;
                }
            }
            KeyEdit::SelectAll => {
                st.select_all = !st.buffer.is_empty();
            }
            KeyEdit::Copy => {
                copied = Some(st.buffer.clone());
            }
            KeyEdit::Cut => {
                copied = Some(st.buffer.clone());
                if !st.buffer.is_empty() {
                    st.buffer.clear();
                    st.select_all = false;
                    changed = true;
                }
            }
            KeyEdit::Submit => {
                if field == InputField::OnlineThemeUrl {
                    if st.select_all {
                        st.buffer.clear();
                        st.select_all = false;
                        changed = true;
                    }
                    if st.buffer.len() < MAX_INPUT_BYTES {
                        st.buffer.push('\n');
                        changed = true;
                    }
                } else {
                    submitted = true;
                    if field == InputField::PluginSearch {
                        st.plugin_search_query = st.buffer.clone();
                    }
                    st.focused = None;
                    st.select_all = false;
                    HAS_FOCUS.store(false, Ordering::Release);
                }
            }
            KeyEdit::Escape => {
                if field == InputField::PluginSearch {
                    st.plugin_search_query = st.buffer.clone();
                }
                st.focused = None;
                st.active_plugin_setting = None;
                st.select_all = false;
                HAS_FOCUS.store(false, Ordering::Release);
            }
        }

        if field == InputField::PluginSearch && changed {
            st.plugin_search_query = st.buffer.clone();
        }
        let val = if changed || submitted {
            Some(st.buffer.clone())
        } else {
            None
        };
        (field, val, submitted, copied)
    };

    #[cfg(not(test))]
    {
        if let Some(val) = updated {
            crate::gpui::on_native_input_changed(field, &val, submitted);
        }
        if submitted {
            let mut st = STATE.lock().unwrap_or_else(PoisonError::into_inner);
            if st.focused.is_none() {
                st.active_plugin_setting = None;
            }
        } else if !has_any_focus() {
            // Escape blurred the input: flush any pending debounced config save cleanly.
            crate::gpui::flush_pending_config_save();
        }
        crate::settings::refresh_cached_ui();
    }
    #[cfg(test)]
    {
        if submitted {
            let mut st = STATE.lock().unwrap_or_else(PoisonError::into_inner);
            if st.focused.is_none() {
                st.active_plugin_setting = None;
            }
        }
        let _ = (field, updated);
    }
    copied
}

/// Installs the OS-native main-thread keyboard monitor once at loader startup.
pub fn install() {
    #[cfg(target_os = "macos")]
    macos::install();
    #[cfg(target_os = "windows")]
    windows::install();
}

/// Ensures the OS UI-thread keyboard/refresh hook is attached to the live host window.
pub fn ensure_ui_thread_hook() {
    #[cfg(target_os = "windows")]
    windows::ensure_attached_on_ui_thread();
}

/// Fast-path check used on Windows UI hooks to attach the window subclass on the first frame.
#[cfg(target_os = "windows")]
pub fn needs_ui_attach() -> bool {
    windows::needs_attach()
}

/// Reports whether the tracked Windows host `HWND` is still valid and visible.
#[cfg(target_os = "windows")]
pub fn is_hwnd_alive() -> bool {
    windows::is_hwnd_alive()
}

/// Safely dispatches a Settings UI repaint onto the app main thread from any worker thread.
pub fn schedule_ui_refresh() {
    #[cfg(target_os = "macos")]
    macos::schedule_ui_refresh();
    #[cfg(target_os = "windows")]
    windows::schedule_ui_refresh();
}

#[cfg(target_os = "macos")]
mod macos {
    use super::*;
    use std::ffi::{c_char, c_void, CStr, CString};
    use std::ptr;
    use std::sync::atomic::AtomicBool;

    const NSEVENT_MASK_KEY_DOWN: u64 = 1u64 << 10;
    const MOD_CTRL: u64 = 1 << 18;
    const MOD_CMD: u64 = 1 << 20;
    const BLOCK_IS_GLOBAL: i32 = 1 << 28;

    #[repr(C)]
    struct BlockDescriptor {
        reserved: usize,
        size: usize,
    }

    #[repr(C)]
    struct GlobalBlock {
        isa: *const c_void,
        flags: i32,
        reserved: i32,
        invoke: unsafe extern "C" fn(*const c_void, *mut c_void) -> *mut c_void,
        descriptor: *const BlockDescriptor,
    }

    unsafe impl Sync for GlobalBlock {}

    #[link(name = "AppKit", kind = "framework")]
    #[link(name = "objc")]
    unsafe extern "C" {
        static _NSConcreteGlobalBlock: c_void;
        static _dispatch_main_q: c_void;
        fn dispatch_async_f(
            queue: *const c_void,
            context: *mut c_void,
            work: unsafe extern "C" fn(*mut c_void),
        );
        fn objc_getClass(name: *const c_char) -> *mut c_void;
        fn sel_registerName(name: *const c_char) -> *mut c_void;
        fn objc_msgSend();
    }

    static BLOCK_DESC: BlockDescriptor = BlockDescriptor {
        reserved: 0,
        size: std::mem::size_of::<GlobalBlock>(),
    };

    static KEY_DOWN_BLOCK: GlobalBlock = GlobalBlock {
        isa: unsafe { &_NSConcreteGlobalBlock as *const c_void },
        flags: BLOCK_IS_GLOBAL,
        reserved: 0,
        invoke: key_down_monitor_invoke,
        descriptor: &BLOCK_DESC,
    };

    static INSTALLED: AtomicBool = AtomicBool::new(false);

    #[inline]
    unsafe fn sel(name: &CStr) -> *mut c_void {
        unsafe { sel_registerName(name.as_ptr()) }
    }

    #[inline]
    unsafe fn msg0_ptr(obj: *mut c_void, s: &CStr) -> *mut c_void {
        let f: unsafe extern "C" fn(*mut c_void, *mut c_void) -> *mut c_void =
            unsafe { std::mem::transmute(objc_msgSend as *const ()) };
        unsafe { f(obj, sel(s)) }
    }

    #[inline]
    unsafe fn msg0_u16(obj: *mut c_void, s: &CStr) -> u16 {
        let f: unsafe extern "C" fn(*mut c_void, *mut c_void) -> u16 =
            unsafe { std::mem::transmute(objc_msgSend as *const ()) };
        unsafe { f(obj, sel(s)) }
    }

    #[inline]
    unsafe fn msg0_u64(obj: *mut c_void, s: &CStr) -> u64 {
        let f: unsafe extern "C" fn(*mut c_void, *mut c_void) -> u64 =
            unsafe { std::mem::transmute(objc_msgSend as *const ()) };
        unsafe { f(obj, sel(s)) }
    }

    unsafe fn nsstring_to_rust_capped(ns: *mut c_void, max_bytes: usize) -> Option<String> {
        if ns.is_null() {
            return None;
        }
        let f: unsafe extern "C" fn(*mut c_void, *mut c_void) -> *const c_char =
            unsafe { std::mem::transmute(objc_msgSend as *const ()) };
        let cstr = unsafe { f(ns, sel(c"UTF8String")) };
        if cstr.is_null() {
            return None;
        }
        let raw = cstr.cast::<u8>();
        let mut len = 0usize;
        while len < max_bytes && unsafe { *raw.add(len) } != 0 {
            len += 1;
        }
        let bytes = unsafe { std::slice::from_raw_parts(raw, len) };
        Some(String::from_utf8_lossy(bytes).into_owned())
    }

    unsafe fn nsstring_to_rust(ns: *mut c_void) -> Option<String> {
        unsafe { nsstring_to_rust_capped(ns, MAX_INPUT_BYTES * 4) }
    }

    unsafe fn rust_to_nsstring(s: &str) -> *mut c_void {
        let Ok(c) = CString::new(s) else {
            return ptr::null_mut();
        };
        let cls = unsafe { objc_getClass(c"NSString".as_ptr()) };
        if cls.is_null() {
            return ptr::null_mut();
        }
        let f: unsafe extern "C" fn(*mut c_void, *mut c_void, *const c_char) -> *mut c_void =
            unsafe { std::mem::transmute(objc_msgSend as *const ()) };
        unsafe { f(cls, sel(c"stringWithUTF8String:"), c.as_ptr()) }
    }

    unsafe fn read_clipboard() -> Option<String> {
        let cls = unsafe { objc_getClass(c"NSPasteboard".as_ptr()) };
        if cls.is_null() {
            return None;
        }
        let pb = unsafe { msg0_ptr(cls, c"generalPasteboard") };
        if pb.is_null() {
            return None;
        }
        let uti = unsafe { rust_to_nsstring("public.utf8-plain-text") };
        if uti.is_null() {
            return None;
        }
        let f: unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void) -> *mut c_void =
            unsafe { std::mem::transmute(objc_msgSend as *const ()) };
        let ns = unsafe { f(pb, sel(c"stringForType:"), uti) };
        unsafe { nsstring_to_rust(ns) }
    }

    unsafe fn write_clipboard(text: &str) {
        let cls = unsafe { objc_getClass(c"NSPasteboard".as_ptr()) };
        if cls.is_null() {
            return;
        }
        let pb = unsafe { msg0_ptr(cls, c"generalPasteboard") };
        if pb.is_null() {
            return;
        }
        let f_clear: unsafe extern "C" fn(*mut c_void, *mut c_void) -> isize =
            unsafe { std::mem::transmute(objc_msgSend as *const ()) };
        let _ = unsafe { f_clear(pb, sel(c"clearContents")) };
        let uti = unsafe { rust_to_nsstring("public.utf8-plain-text") };
        let val = unsafe { rust_to_nsstring(text) };
        if !uti.is_null() && !val.is_null() {
            let f_set: unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void, *mut c_void) -> u8 =
                unsafe { std::mem::transmute(objc_msgSend as *const ()) };
            let _ = unsafe { f_set(pb, sel(c"setString:forType:"), val, uti) };
        }
    }

    unsafe extern "C" fn key_down_monitor_invoke(
        _block: *const c_void,
        ns_event: *mut c_void,
    ) -> *mut c_void {
        if ns_event.is_null() {
            return ns_event;
        }
        std::panic::catch_unwind(|| unsafe {
            let key_code = msg0_u16(ns_event, c"keyCode");
            // NoF1 plugin: swallow F1 (macOS keyCode 122) across Discord when enabled.
            if key_code == 122 && crate::plugins::is_no_f1_active() {
                return ptr::null_mut();
            }
            // Never capture keystrokes once Phencord Settings is closed; auto-blur any stale focus.
            if !ensure_settings_open_for_key_event() {
                return ns_event;
            }
            // Only intercept key events directed at the active key window.
            let evt_win = msg0_ptr(ns_event, c"window");
            let app_cls = objc_getClass(c"NSApplication".as_ptr());
            let key_win = if !app_cls.is_null() {
                let app = msg0_ptr(app_cls, c"sharedApplication");
                if !app.is_null() {
                    msg0_ptr(app, c"keyWindow")
                } else {
                    ptr::null_mut()
                }
            } else {
                ptr::null_mut()
            };
            if evt_win.is_null() || key_win.is_null() || evt_win != key_win {
                return ns_event;
            }

            if !has_any_focus() {
                // Escape closes an open Phencord plugin modal cleanly without closing Discord User Settings.
                if key_code == 53 && crate::gpui::has_open_modal() {
                    crate::gpui::close_modal();
                    crate::settings::refresh_cached_ui();
                    return ptr::null_mut();
                }
                return ns_event;
            }

            let mods = msg0_u64(ns_event, c"modifierFlags");
            let cmd_or_ctrl = (mods & (MOD_CMD | MOD_CTRL)) != 0;

            match key_code {
                // Escape
                53 => {
                    let _ = apply_edit(KeyEdit::Escape);
                    return ptr::null_mut();
                }
                // Return / Keypad Enter
                36 | 76 => {
                    let _ = apply_edit(KeyEdit::Submit);
                    return ptr::null_mut();
                }
                // Backspace / Forward Delete
                51 | 117 => {
                    let _ = apply_edit(KeyEdit::Backspace { all: cmd_or_ctrl });
                    return ptr::null_mut();
                }
                // Cmd/Ctrl + A (select all)
                0 if cmd_or_ctrl => {
                    let _ = apply_edit(KeyEdit::SelectAll);
                    return ptr::null_mut();
                }
                // Cmd/Ctrl + X (cut)
                7 if cmd_or_ctrl => {
                    if let Some(txt) = apply_edit(KeyEdit::Cut) {
                        write_clipboard(&txt);
                    }
                    return ptr::null_mut();
                }
                // Cmd/Ctrl + C (copy)
                8 if cmd_or_ctrl => {
                    if let Some(txt) = apply_edit(KeyEdit::Copy) {
                        write_clipboard(&txt);
                    }
                    return ptr::null_mut();
                }
                // Cmd/Ctrl + V (paste)
                9 if cmd_or_ctrl => {
                    if let Some(clip) = read_clipboard() {
                        let _ = apply_edit(KeyEdit::Paste(clip));
                    }
                    return ptr::null_mut();
                }
                _ => {}
            }

            if !cmd_or_ctrl {
                let chars_ns = msg0_ptr(ns_event, c"characters");
                if let Some(chars) = nsstring_to_rust(chars_ns) {
                    let _ = apply_edit(KeyEdit::Insert(chars));
                }
            }
            // Consume key event while focused so typing never leaks to Discord behind our input.
            ptr::null_mut()
        })
        .unwrap_or(ns_event)
    }

    unsafe extern "C" fn register_monitor_main(_ctx: *mut c_void) {
        let _ = std::panic::catch_unwind(|| unsafe {
            let cls = objc_getClass(c"NSEvent".as_ptr());
            if cls.is_null() {
                return;
            }
            let f: unsafe extern "C" fn(
                *mut c_void,
                *mut c_void,
                u64,
                *const c_void,
            ) -> *mut c_void = std::mem::transmute(objc_msgSend as *const ());
            let monitor = f(
                cls,
                sel(c"addLocalMonitorForEventsMatchingMask:handler:"),
                NSEVENT_MASK_KEY_DOWN,
                (&raw const KEY_DOWN_BLOCK).cast(),
            );
            if !monitor.is_null() {
                log::info!("native_input: installed macOS NSEvent KeyDown monitor for in-Discord text inputs");
            }
        });
    }

    unsafe extern "C" fn refresh_ui_main(_ctx: *mut c_void) {
        let _ = std::panic::catch_unwind(|| {
            crate::settings::refresh_cached_ui();
        });
    }

    pub fn schedule_ui_refresh() {
        unsafe {
            dispatch_async_f(
                &_dispatch_main_q as *const c_void,
                ptr::null_mut(),
                refresh_ui_main,
            );
        }
    }

    pub fn install() {
        if INSTALLED.swap(true, Ordering::AcqRel) {
            return;
        }
        unsafe {
            dispatch_async_f(
                &_dispatch_main_q as *const c_void,
                ptr::null_mut(),
                register_monitor_main,
            );
        }
    }
}

#[cfg(target_os = "windows")]
mod windows {
    use super::*;
    use std::cell::Cell;
    use std::ffi::c_void;
    use std::ptr;
    use std::sync::atomic::AtomicUsize;

    const SUBCLASS_ID: usize = 0x5048_454E; // "PHEN"
    const WM_NCDESTROY: u32 = 0x0082;
    const WM_KEYDOWN: u32 = 0x0100;
    const WM_CHAR: u32 = 0x0102;
    const WM_DEADCHAR: u32 = 0x0103;
    const WM_IME_CHAR: u32 = 0x0286;
    const WM_PHENCORD_REFRESH: u32 = 0x8000 + 0x0417; // WM_APP + 0x417

    const PM_NOREMOVE: u32 = 0x0000;
    const GW_OWNER: u32 = 4;

    const VK_BACK: usize = 0x08;
    const VK_RETURN: usize = 0x0D;
    const VK_CONTROL: i32 = 0x11;
    const VK_MENU: i32 = 0x12;
    const VK_ESCAPE: usize = 0x1B;
    const VK_DELETE: usize = 0x2E;
    const VK_A: usize = 0x41;
    const VK_C: usize = 0x43;
    const VK_V: usize = 0x56;
    const VK_X: usize = 0x58;
    const VK_F1: usize = 0x70;

    const CF_UNICODETEXT: u32 = 13;
    const GMEM_MOVEABLE: u32 = 0x0002;

    #[repr(C)]
    struct Msg {
        hwnd: *mut c_void,
        message: u32,
        _pad0: u32,
        wparam: usize,
        lparam: isize,
        time: u32,
        pt_x: i32,
        pt_y: i32,
        _pad1: u32,
    }

    impl Msg {
        const fn zeroed() -> Self {
            Self {
                hwnd: ptr::null_mut(),
                message: 0,
                _pad0: 0,
                wparam: 0,
                lparam: 0,
                time: 0,
                pt_x: 0,
                pt_y: 0,
                _pad1: 0,
            }
        }
    }

    type SubclassProc = unsafe extern "system" fn(
        hwnd: *mut c_void,
        msg: u32,
        wparam: usize,
        lparam: isize,
        uid_subclass: usize,
        ref_data: usize,
    ) -> isize;

    type EnumWndProc = unsafe extern "system" fn(hwnd: *mut c_void, lparam: isize) -> i32;

    #[link(name = "user32")]
    unsafe extern "system" {
        fn GetActiveWindow() -> *mut c_void;
        fn GetFocus() -> *mut c_void;
        fn GetForegroundWindow() -> *mut c_void;
        fn GetWindowThreadProcessId(hwnd: *mut c_void, lpdw_process_id: *mut u32) -> u32;
        fn EnumThreadWindows(dw_thread_id: u32, lpfn: EnumWndProc, lparam: isize) -> i32;
        fn GetWindow(hwnd: *mut c_void, u_cmd: u32) -> *mut c_void;
        fn IsWindow(hwnd: *mut c_void) -> i32;
        fn IsWindowVisible(hwnd: *mut c_void) -> i32;
        fn PostMessageW(hwnd: *mut c_void, msg: u32, wparam: usize, lparam: isize) -> i32;
        fn PeekMessageW(
            lp_msg: *mut Msg,
            hwnd: *mut c_void,
            w_msg_filter_min: u32,
            w_msg_filter_max: u32,
            w_remove_msg: u32,
        ) -> i32;
        fn TranslateMessage(lp_msg: *const Msg) -> i32;
        fn GetKeyState(n_virt_key: i32) -> i16;
        fn OpenClipboard(hwnd_new_owner: *mut c_void) -> i32;
        fn CloseClipboard() -> i32;
        fn EmptyClipboard() -> i32;
        fn GetClipboardData(u_format: u32) -> *mut c_void;
        fn SetClipboardData(u_format: u32, h_mem: *mut c_void) -> *mut c_void;
    }

    #[link(name = "comctl32")]
    unsafe extern "system" {
        fn SetWindowSubclass(
            hwnd: *mut c_void,
            pfn_subclass: SubclassProc,
            u_id_subclass: usize,
            dw_ref_data: usize,
        ) -> i32;
        fn RemoveWindowSubclass(
            hwnd: *mut c_void,
            pfn_subclass: SubclassProc,
            u_id_subclass: usize,
        ) -> i32;
        fn DefSubclassProc(hwnd: *mut c_void, msg: u32, wparam: usize, lparam: isize) -> isize;
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentThreadId() -> u32;
        fn GlobalAlloc(u_flags: u32, dw_bytes: usize) -> *mut c_void;
        fn GlobalLock(h_mem: *mut c_void) -> *mut c_void;
        fn GlobalUnlock(h_mem: *mut c_void) -> i32;
        fn GlobalFree(h_mem: *mut c_void) -> *mut c_void;
    }

    static ATTACHED_HWND: AtomicUsize = AtomicUsize::new(0);
    static LOGGED_INIT: AtomicBool = AtomicBool::new(false);

    thread_local! {
        static PENDING_HIGH_SURROGATE: Cell<u16> = const { Cell::new(0) };
    }

    struct EnumState {
        top_level: *mut c_void,
        fallback: *mut c_void,
    }

    unsafe extern "system" fn enum_thread_wnd(hwnd: *mut c_void, lparam: isize) -> i32 {
        if hwnd.is_null() || lparam == 0 {
            return 1;
        }
        unsafe {
            if IsWindowVisible(hwnd) == 0 {
                return 1;
            }
            let st = &mut *(lparam as *mut EnumState);
            if st.fallback.is_null() {
                st.fallback = hwnd;
            }
            if GetWindow(hwnd, GW_OWNER).is_null() {
                st.top_level = hwnd;
                return 0;
            }
        }
        1
    }

    unsafe fn find_ui_thread_hwnd() -> *mut c_void {
        unsafe {
            let active = GetActiveWindow();
            if !active.is_null() && IsWindow(active) != 0 {
                return active;
            }
            let focused = GetFocus();
            if !focused.is_null() && IsWindow(focused) != 0 {
                return focused;
            }
            let tid = GetCurrentThreadId();
            let fg = GetForegroundWindow();
            if !fg.is_null()
                && IsWindow(fg) != 0
                && GetWindowThreadProcessId(fg, ptr::null_mut()) == tid
            {
                return fg;
            }
            let mut st = EnumState {
                top_level: ptr::null_mut(),
                fallback: ptr::null_mut(),
            };
            let _ = EnumThreadWindows(tid, enum_thread_wnd, (&raw mut st) as isize);
            if !st.top_level.is_null() {
                st.top_level
            } else {
                st.fallback
            }
        }
    }

    unsafe fn read_clipboard(hwnd: *mut c_void) -> Option<String> {
        unsafe {
            if OpenClipboard(hwnd) == 0 {
                return None;
            }
            let out = (|| {
                let h = GetClipboardData(CF_UNICODETEXT);
                if h.is_null() {
                    return None;
                }
                let p = GlobalLock(h).cast::<u16>();
                if p.is_null() {
                    return None;
                }
                let max_units = MAX_INPUT_BYTES * 2;
                let mut len = 0usize;
                while len < max_units && *p.add(len) != 0 {
                    len += 1;
                }
                let slice = std::slice::from_raw_parts(p, len);
                let text = String::from_utf16_lossy(slice);
                let _ = GlobalUnlock(h);
                Some(text)
            })();
            let _ = CloseClipboard();
            out
        }
    }

    unsafe fn write_clipboard(hwnd: *mut c_void, text: &str) {
        let wide: Vec<u16> = text.encode_utf16().chain(Some(0)).collect();
        let bytes = wide.len().saturating_mul(2);
        unsafe {
            if OpenClipboard(hwnd) == 0 {
                return;
            }
            let hmem = GlobalAlloc(GMEM_MOVEABLE, bytes);
            if !hmem.is_null() {
                let dst = GlobalLock(hmem).cast::<u16>();
                if !dst.is_null() {
                    ptr::copy_nonoverlapping(wide.as_ptr(), dst, wide.len());
                    let _ = GlobalUnlock(hmem);
                    let _ = EmptyClipboard();
                    if SetClipboardData(CF_UNICODETEXT, hmem).is_null() {
                        let _ = GlobalFree(hmem);
                    }
                } else {
                    let _ = GlobalFree(hmem);
                }
            }
            let _ = CloseClipboard();
        }
    }

    unsafe extern "system" fn subclass_proc(
        hwnd: *mut c_void,
        msg: u32,
        wparam: usize,
        lparam: isize,
        uid_subclass: usize,
        _ref_data: usize,
    ) -> isize {
        if msg == WM_NCDESTROY {
            unsafe {
                let _ = RemoveWindowSubclass(hwnd, subclass_proc, uid_subclass);
            }
            let cur = hwnd as usize;
            let _ = ATTACHED_HWND.compare_exchange(cur, 0, Ordering::AcqRel, Ordering::Acquire);
            PENDING_HIGH_SURROGATE.with(|c| c.set(0));
            blur();
            return unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) };
        }

        if msg == WM_PHENCORD_REFRESH {
            let _ = std::panic::catch_unwind(|| {
                crate::settings::refresh_cached_ui();
            });
            return 0;
        }

        let handled = std::panic::catch_unwind(|| unsafe {
            match msg {
                WM_KEYDOWN => {
                    // NoF1 plugin: swallow F1 globally across Discord when enabled.
                    if wparam == VK_F1 && crate::plugins::is_no_f1_active() {
                        return true;
                    }
                    if !ensure_settings_open_for_key_event() {
                        return false;
                    }
                    if !has_any_focus() {
                        if wparam == VK_ESCAPE && crate::gpui::has_open_modal() {
                            crate::gpui::close_modal();
                            crate::settings::refresh_cached_ui();
                            return true;
                        }
                        return false;
                    }

                    let ctrl = (GetKeyState(VK_CONTROL) as u16 & 0x8000) != 0;
                    let alt = (GetKeyState(VK_MENU) as u16 & 0x8000) != 0;
                    // Preserve AltGr (Ctrl+Alt on European layouts) for printable text.
                    let ctrl_shortcut = ctrl && !alt;

                    match wparam {
                        VK_ESCAPE => {
                            PENDING_HIGH_SURROGATE.with(|c| c.set(0));
                            let _ = apply_edit(KeyEdit::Escape);
                            return true;
                        }
                        VK_RETURN => {
                            PENDING_HIGH_SURROGATE.with(|c| c.set(0));
                            let _ = apply_edit(KeyEdit::Submit);
                            return true;
                        }
                        VK_BACK | VK_DELETE => {
                            PENDING_HIGH_SURROGATE.with(|c| c.set(0));
                            let _ = apply_edit(KeyEdit::Backspace { all: ctrl_shortcut });
                            return true;
                        }
                        VK_A if ctrl_shortcut => {
                            let _ = apply_edit(KeyEdit::SelectAll);
                            return true;
                        }
                        VK_X if ctrl_shortcut => {
                            if let Some(txt) = apply_edit(KeyEdit::Cut) {
                                write_clipboard(hwnd, &txt);
                            }
                            return true;
                        }
                        VK_C if ctrl_shortcut => {
                            if let Some(txt) = apply_edit(KeyEdit::Copy) {
                                write_clipboard(hwnd, &txt);
                            }
                            return true;
                        }
                        VK_V if ctrl_shortcut => {
                            if let Some(clip) = read_clipboard(hwnd) {
                                let _ = apply_edit(KeyEdit::Paste(clip));
                            }
                            return true;
                        }
                        _ if ctrl_shortcut => {
                            // Swallow other Ctrl shortcuts (e.g. Ctrl+K) while focused.
                            return true;
                        }
                        _ => {}
                    }

                    // GPUI's main GetMessageW loop dispatches WM_KEYDOWN directly without calling
                    // TranslateMessage first; translate here unless WM_CHAR is already queued.
                    let mut peek = Msg::zeroed();
                    if PeekMessageW(&mut peek, hwnd, WM_CHAR, WM_CHAR, PM_NOREMOVE) == 0 {
                        let raw_msg = Msg {
                            hwnd,
                            message: WM_KEYDOWN,
                            _pad0: 0,
                            wparam,
                            lparam,
                            time: 0,
                            pt_x: 0,
                            pt_y: 0,
                            _pad1: 0,
                        };
                        let _ = TranslateMessage(&raw_msg);
                    }
                    true
                }
                WM_CHAR | WM_IME_CHAR => {
                    if !ensure_settings_open_for_key_event() || !has_any_focus() {
                        return false;
                    }
                    let unit = (wparam & 0xFFFF) as u16;
                    let decoded = PENDING_HIGH_SURROGATE.with(|cell| {
                        let mut hi = cell.get();
                        let ch = decode_win_utf16_unit(unit, &mut hi);
                        cell.set(hi);
                        ch
                    });
                    if let Some(ch) = decoded.filter(|c| !c.is_control()) {
                        let mut buf = [0u8; 4];
                        let s = ch.encode_utf8(&mut buf);
                        let _ = apply_edit(KeyEdit::Insert(s.to_owned()));
                    }
                    true
                }
                WM_DEADCHAR => ensure_settings_open_for_key_event() && has_any_focus(),
                _ => false,
            }
        })
        .unwrap_or(false);

        if handled {
            0
        } else {
            unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) }
        }
    }

    pub fn needs_attach() -> bool {
        ATTACHED_HWND.load(Ordering::Relaxed) == 0
    }

    pub fn ensure_attached_on_ui_thread() {
        unsafe {
            let hwnd = find_ui_thread_hwnd();
            if hwnd.is_null() {
                return;
            }
            let prev = ATTACHED_HWND.load(Ordering::Acquire);
            if prev == hwnd as usize {
                return;
            }
            if prev != 0 && IsWindow(prev as *mut c_void) != 0 {
                let _ = RemoveWindowSubclass(prev as *mut c_void, subclass_proc, SUBCLASS_ID);
            }
            if SetWindowSubclass(hwnd, subclass_proc, SUBCLASS_ID, 0) != 0 {
                ATTACHED_HWND.store(hwnd as usize, Ordering::Release);
                log::info!(
                    "native_input: attached Win32 window subclass (hwnd={:#x}) for in-Discord text inputs",
                    hwnd as usize
                );
            }
        }
    }

    pub fn is_hwnd_alive() -> bool {
        let raw = ATTACHED_HWND.load(Ordering::Acquire);
        if raw == 0 {
            return true;
        }
        let hwnd = raw as *mut c_void;
        unsafe { IsWindow(hwnd) != 0 && IsWindowVisible(hwnd) != 0 }
    }

    pub fn schedule_ui_refresh() {
        let raw = ATTACHED_HWND.load(Ordering::Acquire);
        if raw == 0 {
            return;
        }
        let hwnd = raw as *mut c_void;
        unsafe {
            if IsWindow(hwnd) != 0 {
                let _ = PostMessageW(hwnd, WM_PHENCORD_REFRESH, 0, 0);
            }
        }
    }

    pub fn install() {
        if !LOGGED_INIT.swap(true, Ordering::AcqRel) {
            log::info!(
                "native_input: Win32 keyboard subclass ready (attaches lazily on UI thread)"
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    static INPUT_TEST_LOCK: Mutex<()> = Mutex::new(());

    #[test]
    fn editing_utf8_select_all_paste_and_blur() {
        let _guard = INPUT_TEST_LOCK
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        blur();
        focus(InputField::PluginSearch, "");
        assert!(is_focused(InputField::PluginSearch));

        // Insert English + Russian UTF-8, strip macOS PUA function-key chars and control chars.
        let _ = apply_edit(KeyEdit::Insert("https://ex.io/\u{F700}тест\n".into()));
        assert_eq!(
            display_value(InputField::PluginSearch, ""),
            "https://ex.io/тест"
        );

        // Backspace pops one UTF-8 scalar cleanly.
        let _ = apply_edit(KeyEdit::Backspace { all: false });
        assert_eq!(
            display_value(InputField::PluginSearch, ""),
            "https://ex.io/тес"
        );

        // SelectAll + Paste replaces entire buffer and strips newlines for single-line fields.
        let _ = apply_edit(KeyEdit::SelectAll);
        assert!(is_select_all(InputField::PluginSearch));
        let _ = apply_edit(KeyEdit::Paste("https://raw.example/a.theme.css\r\n".into()));
        assert!(!is_select_all(InputField::PluginSearch));
        assert_eq!(
            display_value(InputField::PluginSearch, ""),
            "https://raw.example/a.theme.css"
        );

        // Copy returns buffer without clearing; Cut returns buffer and clears.
        assert_eq!(
            apply_edit(KeyEdit::Copy).as_deref(),
            Some("https://raw.example/a.theme.css")
        );
        assert_eq!(
            apply_edit(KeyEdit::Cut).as_deref(),
            Some("https://raw.example/a.theme.css")
        );
        assert_eq!(display_value(InputField::PluginSearch, ""), "");

        // Escape blurs while persisting plugin search query.
        let _ = apply_edit(KeyEdit::Insert("fakenitro".into()));
        let _ = apply_edit(KeyEdit::Escape);
        assert!(!has_any_focus());
        assert_eq!(plugin_search_query(), "fakenitro");

        // OnlineThemeUrl is multi-line: Paste & Submit preserve newlines.
        focus(InputField::OnlineThemeUrl, "https://a.css");
        let _ = apply_edit(KeyEdit::Submit);
        let _ = apply_edit(KeyEdit::Paste("https://b.css\r\nhttps://c.css".into()));
        assert_eq!(
            display_value(InputField::OnlineThemeUrl, ""),
            "https://a.css\nhttps://b.css\nhttps://c.css"
        );
        blur();

        // PluginSettingText isolates per-(plugin_id, setting_key) state.
        focus_plugin_setting("demo", "template", "{{NAME}}");
        assert!(is_plugin_setting_focused("demo", "template"));
        assert!(!is_plugin_setting_focused("demo", "other"));
        let _ = apply_edit(KeyEdit::Insert("!".into()));
        assert_eq!(display_plugin_setting("demo", "template", ""), "{{NAME}}!");
        assert_eq!(display_plugin_setting("demo", "other", "saved"), "saved");
        blur();
    }

    #[test]
    fn length_cap_bounds_insert_and_paste_on_utf8_boundaries() {
        let _guard = INPUT_TEST_LOCK
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        blur();
        focus(InputField::CloudBackendUrl, "");

        // Paste 3x MAX_INPUT_BYTES of 3-byte UTF-8 chars (`€`) -> capped cleanly <= MAX_INPUT_BYTES.
        let huge_paste = "€".repeat(MAX_INPUT_BYTES);
        let _ = apply_edit(KeyEdit::Paste(huge_paste));
        let val = display_value(InputField::CloudBackendUrl, "");
        assert!(val.len() <= MAX_INPUT_BYTES);
        assert_eq!(val.len(), (MAX_INPUT_BYTES / 3) * 3);

        // Additional Insert at cap must not exceed MAX_INPUT_BYTES.
        let _ = apply_edit(KeyEdit::Insert("abcdef".into()));
        let val2 = display_value(InputField::CloudBackendUrl, "");
        assert!(val2.len() <= MAX_INPUT_BYTES);

        // SelectAll + Insert replaces buffer up to MAX_INPUT_BYTES cleanly.
        let _ = apply_edit(KeyEdit::SelectAll);
        let _ = apply_edit(KeyEdit::Insert("x".repeat(MAX_INPUT_BYTES + 500)));
        assert_eq!(
            display_value(InputField::CloudBackendUrl, "").len(),
            MAX_INPUT_BYTES
        );
        blur();
    }

    #[test]
    fn auto_blurs_when_settings_is_closed() {
        let _guard = INPUT_TEST_LOCK
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        blur();
        crate::settings::set_open_for_tests(true);
        focus(InputField::FakeNitroHyperlinkText, "{{NAME}}");
        assert!(has_any_focus());
        assert!(ensure_settings_open_for_key_event());
        assert!(has_any_focus());

        // Simulate User Settings closing: key-event gate must auto-blur and pass event through.
        crate::settings::set_open_for_tests(false);
        assert!(!ensure_settings_open_for_key_event());
        assert!(!has_any_focus());
        assert!(!is_focused(InputField::FakeNitroHyperlinkText));
    }

    #[test]
    fn win_utf16_decoder_handles_bmp_cyrillic_and_surrogate_pairs() {
        let mut pending = 0u16;
        assert_eq!(decode_win_utf16_unit('f' as u16, &mut pending), Some('f'));
        assert_eq!(decode_win_utf16_unit('п' as u16, &mut pending), Some('п'));
        assert_eq!(decode_win_utf16_unit('Ё' as u16, &mut pending), Some('Ё'));
        // UTF-16 surrogate pair for '🔥' (U+1F525 -> 0xD83D, 0xDD25)
        assert_eq!(decode_win_utf16_unit(0xD83D, &mut pending), None);
        assert_eq!(pending, 0xD83D);
        assert_eq!(decode_win_utf16_unit(0xDD25, &mut pending), Some('🔥'));
        assert_eq!(pending, 0);
        // Orphan low surrogate is ignored cleanly.
        assert_eq!(decode_win_utf16_unit(0xDD25, &mut pending), None);
        // Control chars still decode so caller can filter with `!c.is_control()`.
        assert_eq!(decode_win_utf16_unit(0x0008, &mut pending), Some('\u{0008}'));
    }
}
