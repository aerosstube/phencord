//! Shared lazy native hook bus for Discord Phoenix's message JSON pipeline.
//!
//! Owns the 6 allocator-safe Discord message serialization/deserialization hooks:
//! - Outgoing messages (`create_msg`, `sched_msg`, `parse_json`)
//! - Edited messages (`edit_msg`, `json_str`)
//! - Incoming messages (`from_str_message`)
//!
//! **Strict lazy loading invariant:** calling [`init`] only stores resolved RVAs and attaches
//! **zero** inline hooks. Individual hook pairs are attached on demand via [`ensure_caps`] only
//! when at least one enabled plugin (including `FakeNitro`) requires that capability.

use std::cell::Cell;
use std::ffi::c_void;
use std::panic::{self, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::sync::{LazyLock, Mutex, PoisonError};

use phencord_hook::InlineHook;
use phencord_sigscan::FakeNitroSigs;

use crate::plugins::api::HookCaps;

struct BusTargets {
    base_live: usize,
    sigs: FakeNitroSigs,
}

static TARGETS: LazyLock<Mutex<Option<BusTargets>>> = LazyLock::new(|| Mutex::new(None));
static ATTACH_LOCK: LazyLock<Mutex<()>> = LazyLock::new(|| Mutex::new(()));
static ATTACHED_CAPS: AtomicU32 = AtomicU32::new(0);

// Fast-path subscriber presence flags so unhooked/unsubscribed paths cost one relaxed atomic load.
static ACTIVE_OUTGOING: AtomicBool = AtomicBool::new(false);
static ACTIVE_EDIT: AtomicBool = AtomicBool::new(false);
static ACTIVE_INCOMING: AtomicBool = AtomicBool::new(false);
static ACTIVE_TYPING: AtomicBool = AtomicBool::new(false);

// Shared message pipeline trampolines.
static ORIG_CREATE_MSG_TO_VALUE: AtomicUsize = AtomicUsize::new(0);
static ORIG_SCHED_MSG_TO_VALUE: AtomicUsize = AtomicUsize::new(0);
static ORIG_PARSE_JSON_VALUE: AtomicUsize = AtomicUsize::new(0);
static ORIG_EDIT_MSG_POLL: AtomicUsize = AtomicUsize::new(0);
static ORIG_JSON_STR_TO_VALUE: AtomicUsize = AtomicUsize::new(0);
static ORIG_FROM_STR_MESSAGE: AtomicUsize = AtomicUsize::new(0);
static ORIG_TRIGGER_TYPING: AtomicUsize = AtomicUsize::new(0);

thread_local! {
    static IN_MESSAGE_JSON: Cell<bool> = const { Cell::new(false) };
    static IN_EDIT_POLL: Cell<bool> = const { Cell::new(false) };
}

struct ThreadFlagGuard {
    cell: &'static std::thread::LocalKey<Cell<bool>>,
    prev: bool,
}

impl ThreadFlagGuard {
    fn enter(cell: &'static std::thread::LocalKey<Cell<bool>>) -> Self {
        let prev = cell.with(|c| {
            let old = c.get();
            c.set(true);
            old
        });
        Self { cell, prev }
    }
}

impl Drop for ThreadFlagGuard {
    fn drop(&mut self) {
        self.cell.with(|c| c.set(self.prev));
    }
}

/// Records the live process base and located RVAs without attaching any hooks yet.
pub fn init(base_live: usize, sigs: &FakeNitroSigs) {
    let mut guard = TARGETS.lock().unwrap_or_else(PoisonError::into_inner);
    *guard = Some(BusTargets {
        base_live,
        sigs: sigs.clone(),
    });
}

/// Returns the bitmask of native hook capabilities currently attached in RAM.
#[cfg_attr(not(test), allow(dead_code))]
pub fn attached_caps() -> HookCaps {
    HookCaps(ATTACHED_CAPS.load(Ordering::Acquire))
}

/// Updates fast-path subscriber booleans whenever the active plugin set changes.
pub fn set_active_caps(caps: HookCaps) {
    ACTIVE_OUTGOING.store(caps.contains(HookCaps::OUTGOING_MESSAGE), Ordering::Release);
    ACTIVE_EDIT.store(caps.contains(HookCaps::EDIT_MESSAGE), Ordering::Release);
    ACTIVE_INCOMING.store(caps.contains(HookCaps::INCOMING_MESSAGE), Ordering::Release);
    ACTIVE_TYPING.store(caps.contains(HookCaps::TYPING), Ordering::Release);
}

/// Lazily attaches ONLY the native hooks requested by `needed` that are not already attached.
///
/// # Safety
/// Must only attach hooks on valid Discord Phoenix RVAs recorded via [`init`].
pub unsafe fn ensure_caps(needed: HookCaps) {
    set_active_caps(needed);
    let _attach_guard = ATTACH_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    let already = HookCaps(ATTACHED_CAPS.load(Ordering::Acquire));
    let missing = HookCaps(needed.0 & !already.0);
    if missing.is_empty() {
        return;
    }

    let targets = {
        let guard = TARGETS.lock().unwrap_or_else(PoisonError::into_inner);
        guard.as_ref().map(|t| (t.base_live, t.sigs.clone()))
    };
    let Some((base_live, sigs)) = targets else {
        return;
    };

    let mut newly_attached = HookCaps::NONE;

    if missing.contains(HookCaps::OUTGOING_MESSAGE)
        && sigs.parse_json_value_rva.is_some()
        && (sigs.create_message_to_value_rva.is_some() || sigs.sched_message_to_value_rva.is_some())
    {
        if ORIG_PARSE_JSON_VALUE.load(Ordering::Acquire) == 0 {
            if let Some(rva) = sigs.parse_json_value_rva {
                let addr = base_live.wrapping_add(rva as usize);
                if let Ok(h) = unsafe {
                    InlineHook::attach_sret_into(
                        addr,
                        detour_parse_json_value as *const () as usize,
                        &ORIG_PARSE_JSON_VALUE,
                    )
                } {
                    let _ = h.leak();
                }
            }
        }
        if ORIG_PARSE_JSON_VALUE.load(Ordering::Acquire) != 0 {
            if ORIG_CREATE_MSG_TO_VALUE.load(Ordering::Acquire) == 0 {
                if let Some(rva) = sigs.create_message_to_value_rva {
                    let addr = base_live.wrapping_add(rva as usize);
                    if let Ok(h) = unsafe {
                        InlineHook::attach_sret_into(
                            addr,
                            detour_create_message_to_value as *const () as usize,
                            &ORIG_CREATE_MSG_TO_VALUE,
                        )
                    } {
                        let _ = h.leak();
                    }
                }
            }
            if ORIG_SCHED_MSG_TO_VALUE.load(Ordering::Acquire) == 0 {
                if let Some(rva) = sigs.sched_message_to_value_rva {
                    let addr = base_live.wrapping_add(rva as usize);
                    if let Ok(h) = unsafe {
                        InlineHook::attach_sret_into(
                            addr,
                            detour_sched_message_to_value as *const () as usize,
                            &ORIG_SCHED_MSG_TO_VALUE,
                        )
                    } {
                        let _ = h.leak();
                    }
                }
            }
            let create_ok = sigs.create_message_to_value_rva.is_none()
                || ORIG_CREATE_MSG_TO_VALUE.load(Ordering::Acquire) != 0;
            let sched_ok = sigs.sched_message_to_value_rva.is_none()
                || ORIG_SCHED_MSG_TO_VALUE.load(Ordering::Acquire) != 0;
            let any_sender = ORIG_CREATE_MSG_TO_VALUE.load(Ordering::Acquire) != 0
                || ORIG_SCHED_MSG_TO_VALUE.load(Ordering::Acquire) != 0;
            if create_ok && sched_ok && any_sender {
                newly_attached = newly_attached.union(HookCaps::OUTGOING_MESSAGE);
                log::info!(
                    "plugin_bus: lazily attached OUTGOING_MESSAGE hooks (parse_json, create_msg, sched_msg)"
                );
            } else {
                log::warn!(
                    "plugin_bus: OUTGOING_MESSAGE hooks partially failed (create_ok={create_ok}, sched_ok={sched_ok})"
                );
            }
        }
    }

    if missing.contains(HookCaps::EDIT_MESSAGE)
        && sigs.edit_message_poll_rva.is_some()
        && sigs.json_str_to_value_rva.is_some()
    {
        if ORIG_JSON_STR_TO_VALUE.load(Ordering::Acquire) == 0 {
            if let Some(rva) = sigs.json_str_to_value_rva {
                let addr = base_live.wrapping_add(rva as usize);
                if let Ok(h) = unsafe {
                    InlineHook::attach_sret_into(
                        addr,
                        detour_json_str_to_value as *const () as usize,
                        &ORIG_JSON_STR_TO_VALUE,
                    )
                } {
                    let _ = h.leak();
                }
            }
        }
        if ORIG_JSON_STR_TO_VALUE.load(Ordering::Acquire) != 0 {
            if ORIG_EDIT_MSG_POLL.load(Ordering::Acquire) == 0 {
                if let Some(rva) = sigs.edit_message_poll_rva {
                    let addr = base_live.wrapping_add(rva as usize);
                    if let Ok(h) = unsafe {
                        InlineHook::attach_into(
                            addr,
                            detour_edit_message_poll as *const () as usize,
                            &ORIG_EDIT_MSG_POLL,
                        )
                    } {
                        let _ = h.leak();
                    }
                }
            }
            if ORIG_EDIT_MSG_POLL.load(Ordering::Acquire) != 0 {
                newly_attached = newly_attached.union(HookCaps::EDIT_MESSAGE);
                log::info!("plugin_bus: lazily attached EDIT_MESSAGE hooks (json_str, edit_msg)");
            } else {
                log::warn!("plugin_bus: EDIT_MESSAGE hook attach failed for edit_message_poll");
            }
        }
    }

    if missing.contains(HookCaps::INCOMING_MESSAGE) {
        if ORIG_FROM_STR_MESSAGE.load(Ordering::Acquire) == 0 {
            if let Some(rva) = sigs.from_str_message_rva {
                let addr = base_live.wrapping_add(rva as usize);
                if let Ok(h) = unsafe {
                    InlineHook::attach_sret_into(
                        addr,
                        detour_from_str_message as *const () as usize,
                        &ORIG_FROM_STR_MESSAGE,
                    )
                } {
                    let _ = h.leak();
                }
            }
        }
        if ORIG_FROM_STR_MESSAGE.load(Ordering::Acquire) != 0 {
            newly_attached = newly_attached.union(HookCaps::INCOMING_MESSAGE);
            log::info!("plugin_bus: lazily attached INCOMING_MESSAGE hook (msg_in)");
        }
    }

    if missing.contains(HookCaps::TYPING) {
        if ORIG_TRIGGER_TYPING.load(Ordering::Acquire) == 0 {
            if let Some(rva) = sigs.trigger_typing_rva {
                let addr = base_live.wrapping_add(rva as usize);
                if let Ok(h) = unsafe {
                    InlineHook::attach_into(
                        addr,
                        detour_trigger_typing as *const () as usize,
                        &ORIG_TRIGGER_TYPING,
                    )
                } {
                    let _ = h.leak();
                }
            }
        }
        if ORIG_TRIGGER_TYPING.load(Ordering::Acquire) != 0 {
            newly_attached = newly_attached.union(HookCaps::TYPING);
            log::info!("plugin_bus: lazily attached TYPING hook (trigger_typing)");
        }
    }

    if !newly_attached.is_empty() {
        ATTACHED_CAPS.fetch_or(newly_attached.0, Ordering::AcqRel);
    }
}

// ---------------------------------------------------------------------------
// Shared Allocator-Safe Detours
// ---------------------------------------------------------------------------

unsafe extern "C" fn detour_create_message_to_value(
    sret: *mut c_void,
    req: *const c_void,
) -> *mut c_void {
    let tramp = ORIG_CREATE_MSG_TO_VALUE.load(Ordering::Acquire);
    if tramp == 0 {
        return sret;
    }
    let orig: unsafe extern "C" fn(*mut c_void, *const c_void) -> *mut c_void =
        unsafe { std::mem::transmute(tramp) };
    let _guard = if ACTIVE_OUTGOING.load(Ordering::Relaxed) {
        Some(ThreadFlagGuard::enter(&IN_MESSAGE_JSON))
    } else {
        None
    };
    unsafe { orig(sret, req) };
    sret
}

unsafe extern "C" fn detour_sched_message_to_value(
    sret: *mut c_void,
    req: *const c_void,
) -> *mut c_void {
    let tramp = ORIG_SCHED_MSG_TO_VALUE.load(Ordering::Acquire);
    if tramp == 0 {
        return sret;
    }
    let orig: unsafe extern "C" fn(*mut c_void, *const c_void) -> *mut c_void =
        unsafe { std::mem::transmute(tramp) };
    let _guard = if ACTIVE_OUTGOING.load(Ordering::Relaxed) {
        Some(ThreadFlagGuard::enter(&IN_MESSAGE_JSON))
    } else {
        None
    };
    unsafe { orig(sret, req) };
    sret
}

unsafe extern "C" fn detour_parse_json_value(
    sret: *mut c_void,
    ptr: *const u8,
    len: usize,
) -> *mut c_void {
    let tramp = ORIG_PARSE_JSON_VALUE.load(Ordering::Acquire);
    if tramp == 0 {
        return sret;
    }
    let orig: unsafe extern "C" fn(*mut c_void, *const u8, usize) -> *mut c_void =
        unsafe { std::mem::transmute(tramp) };

    if !IN_MESSAGE_JSON.with(Cell::get) || ptr.is_null() || len == 0 {
        unsafe { orig(sret, ptr, len) };
        return sret;
    }

    let rewritten = panic::catch_unwind(AssertUnwindSafe(|| {
        let raw = unsafe { std::slice::from_raw_parts(ptr, len) };
        dispatch_outgoing_json(raw)
    }))
    .ok()
    .flatten();

    if let Some(ref buf) = rewritten {
        unsafe { orig(sret, buf.as_ptr(), buf.len()) };
    } else {
        unsafe { orig(sret, ptr, len) };
    }
    sret
}

// Forwards all 3 register arguments and the full 64-bit return register so this detour
// works identically for both 2-arg `-> u8` (`Poll<()>`, macOS ARM64) and 3-arg `sret`
// `-> *mut c_void` (`Poll<Result<...>>`, Windows x64 MSVC ABI).
unsafe extern "C" fn detour_edit_message_poll(
    a0: *mut c_void,
    a1: *mut c_void,
    a2: *mut c_void,
) -> usize {
    let tramp = ORIG_EDIT_MSG_POLL.load(Ordering::Acquire);
    if tramp == 0 {
        return 0;
    }
    let orig: unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void) -> usize =
        unsafe { std::mem::transmute(tramp) };
    let _guard = if ACTIVE_EDIT.load(Ordering::Relaxed) {
        Some(ThreadFlagGuard::enter(&IN_EDIT_POLL))
    } else {
        None
    };
    unsafe { orig(a0, a1, a2) }
}

unsafe extern "C" fn detour_json_str_to_value(
    sret: *mut c_void,
    ptr: *const u8,
    len: usize,
) -> *mut c_void {
    let tramp = ORIG_JSON_STR_TO_VALUE.load(Ordering::Acquire);
    if tramp == 0 {
        return sret;
    }
    let orig: unsafe extern "C" fn(*mut c_void, *const u8, usize) -> *mut c_void =
        unsafe { std::mem::transmute(tramp) };

    if !IN_EDIT_POLL.with(Cell::get) || ptr.is_null() || len == 0 {
        unsafe { orig(sret, ptr, len) };
        return sret;
    }

    let rewritten = panic::catch_unwind(AssertUnwindSafe(|| {
        let raw = unsafe { std::slice::from_raw_parts(ptr, len) };
        let text = std::str::from_utf8(raw).ok()?;
        dispatch_edit_content(text)
    }))
    .ok()
    .flatten();

    if let Some(ref buf) = rewritten {
        unsafe { orig(sret, buf.as_ptr(), buf.len()) };
    } else {
        unsafe { orig(sret, ptr, len) };
    }
    sret
}

unsafe extern "C" fn detour_from_str_message(
    sret: *mut c_void,
    ptr: *const u8,
    len: usize,
    a2: usize,
    a3: usize,
    a4: usize,
) -> *mut c_void {
    let tramp = ORIG_FROM_STR_MESSAGE.load(Ordering::Acquire);
    if tramp == 0 {
        return sret;
    }
    let orig: unsafe extern "C" fn(*mut c_void, *const u8, usize, usize, usize, usize) -> *mut c_void =
        unsafe { std::mem::transmute(tramp) };

    if !ACTIVE_INCOMING.load(Ordering::Relaxed) || ptr.is_null() || len < 24 {
        unsafe { orig(sret, ptr, len, a2, a3, a4) };
        return sret;
    }

    let rewritten = panic::catch_unwind(AssertUnwindSafe(|| {
        let raw = unsafe { std::slice::from_raw_parts(ptr, len) };
        dispatch_incoming_json(raw)
    }))
    .ok()
    .flatten();

    if let Some(ref buf) = rewritten {
        unsafe { orig(sret, buf.as_ptr(), buf.len(), a2, a3, a4) };
    } else {
        unsafe { orig(sret, ptr, len, a2, a3, a4) };
    }
    sret
}

unsafe extern "C" fn detour_trigger_typing(
    a0: *mut c_void,
    a1: usize,
    channel_id: u64,
    a3: usize,
    a4: usize,
    a5: usize,
) {
    let tramp = ORIG_TRIGGER_TYPING.load(Ordering::Acquire);
    if tramp == 0 {
        return;
    }
    if ACTIVE_TYPING.load(Ordering::Relaxed) {
        let suppress = panic::catch_unwind(|| {
            let cid = channel_id.to_string();
            crate::plugins::notifications_state::should_suppress_typing(&cid, None)
        })
        .unwrap_or(false);
        if suppress {
            return;
        }
    }
    let orig: unsafe extern "C" fn(*mut c_void, usize, u64, usize, usize, usize) =
        unsafe { std::mem::transmute(tramp) };
    unsafe { orig(a0, a1, channel_id, a3, a4, a5) };
}

/// Runs `FakeNitro` + all enabled native outgoing-message plugins on `raw` JSON bytes.
/// Parses JSON at most once across all enabled plugins.
pub fn dispatch_outgoing_json(raw: &[u8]) -> Option<Vec<u8>> {
    let mut current: Option<Vec<u8>> = crate::fakenitro::rewrite_outgoing_bytes(raw);
    let has_other = crate::plugins::has_active_cap(HookCaps::OUTGOING_MESSAGE);
    if !has_other {
        return current;
    }
    let slice = current.as_deref().unwrap_or(raw);
    let Ok(mut val) = serde_json::from_slice::<serde_json::Value>(slice) else {
        return current;
    };
    if crate::plugins::dispatch_outgoing_message(&mut val) {
        if let Ok(bytes) = serde_json::to_vec(&val) {
            current = Some(bytes);
        }
    }
    current
}

/// Runs `FakeNitro` + all enabled native edit-message plugins on edited message text.
pub fn dispatch_edit_content(text: &str) -> Option<String> {
    let mut buf = crate::fakenitro::rewrite_edit_text(text);
    if !crate::plugins::has_active_cap(HookCaps::EDIT_MESSAGE) {
        return buf;
    }
    let mut s = buf.take().unwrap_or_else(|| text.to_owned());
    let modified = crate::plugins::dispatch_edit_message(&mut s);
    if modified || s != text {
        Some(s)
    } else {
        None
    }
}

/// Runs `FakeNitro` + all enabled native incoming-message plugins on `raw` Message JSON bytes.
pub fn dispatch_incoming_json(raw: &[u8]) -> Option<Vec<u8>> {
    let mut current: Option<Vec<u8>> = crate::fakenitro::rewrite_incoming_bytes(raw);
    if !crate::plugins::has_active_cap(HookCaps::INCOMING_MESSAGE) {
        return current;
    }
    let slice = current.as_deref().unwrap_or(raw);
    let Ok(mut val) = serde_json::from_slice::<serde_json::Value>(slice) else {
        return current;
    };
    if crate::plugins::dispatch_incoming_message(&mut val) {
        if let Ok(bytes) = serde_json::to_vec(&val) {
            current = Some(bytes);
        }
    }
    current
}
