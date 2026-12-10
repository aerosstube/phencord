//! Native Discord Phoenix User Settings integration.
//!
//! Adds a Vencord-style **Phencord Settings** category with 6 native sidebar rows
//! (`Phencord`, `Plugins`, `Themes`, `Updater`, `Cloud`, `Backup & Restore`) right after
//! Experience, renders native GPUI controls in `host::section`, sets native pane
//! header titles, and lowers `is_page_visible` so page 24 (`Phoenix`) stays visible.

use std::cell::Cell;
use std::ffi::{c_void, CStr};
use std::ptr;
use std::sync::atomic::{AtomicBool, AtomicU16, AtomicU32, AtomicUsize, Ordering};
use std::sync::OnceLock;

use phencord_hook::InlineHook;
use phencord_sigscan::{GpuiSigs, SettingsSigs};

use crate::gpui::{self, RawAnyElement, RcFnVtbl, Scratch, SharedString, Tab};

const PHOENIX_PAGE: u8 = 24;
const NO_PAGE: u8 = 0xff;
const UNTITLED: u16 = u16::MAX;
const MAX_ENTRY: usize = 0x200;
const MAX_CLOSURE: usize = 0x40;

const SECTION_KEY: &CStr = c"PHENCORD_SETTINGS_SECTION";
const SECTION_TEXT: &CStr = c"Phencord Settings";

type RenderFn = unsafe extern "C" fn(
    sret: *mut RawAnyElement,
    host_state: *mut c_void,
    host_data: *mut c_void,
    host_vtable: *const c_void,
    window: *mut c_void,
    cx: *mut c_void,
) -> *mut RawAnyElement;

type SidebarFn = unsafe extern "C" fn(
    sret: *mut RawAnyElement,
    host_state: *mut c_void,
    host_data: *mut c_void,
    window: *mut c_void,
    cx: *mut c_void,
) -> *mut RawAnyElement;

#[repr(C)]
struct RawVecAnyElement {
    cap: usize,
    ptr: *mut RawAnyElement,
    len: usize,
}

type OverlayRenderFn = unsafe extern "C" fn(
    sret: *mut RawVecAnyElement,
    self_ptr: *mut c_void,
    viewport: *const c_void,
    layer_mask: u32,
    window: *mut c_void,
    cx: *mut c_void,
) -> *mut RawVecAnyElement;

#[repr(C)]
struct RawDeferred {
    child: RawAnyElement,
    priority: usize,
}

/// Standard Discord Layer 1 modal priority (`0x0800_0400`): strictly above User Settings'
/// Layer 0 overlay (`0x0000_0400`) and strictly below Layer 2 Popovers (`0x1000_0400`),
/// Layer 3 Tooltips (`0x1000_0800`), and Layer 4 WindowToasts (`0x2000_0000`).
const MODAL_DEFERRED_PRIORITY: usize = 0x0800_0400;

type VecPushAnyFn = unsafe extern "C" fn(vec: *mut RawVecAnyElement, elem: *mut RawAnyElement);
type DeferredIntoAnyFn =
    unsafe extern "C" fn(sret: *mut RawAnyElement, deferred: *mut RawDeferred) -> *mut RawAnyElement;
type WithLayerPriorityFn = unsafe extern "C" fn(
    sret: *mut RawAnyElement,
    priority: usize,
    child: *mut RawAnyElement,
) -> *mut RawAnyElement;
type MarkModalLayerFn = unsafe extern "C" fn(
    sret: *mut RawAnyElement,
    is_modal: u8,
    child: *mut RawAnyElement,
) -> *mut RawAnyElement;

type WindowSetDirtyFn = unsafe extern "C" fn(inv: *mut c_void, dirty: u8);

struct WindowRefresh {
    set_dirty: WindowSetDirtyFn,
    invalidator_off: usize,
    refreshing_off: usize,
}

type PushFn = unsafe extern "C" fn(list: *mut c_void, entry: *mut u8);
type PageChangedFn = unsafe extern "C" fn(state: *mut c_void, cx: *mut c_void) -> usize;
type SetterFn = unsafe extern "C" fn(state: *mut c_void, page: u8, cx: *mut c_void);
type SelectFn = unsafe extern "C" fn(*mut c_void, usize, *mut c_void, usize) -> usize;
type SelectedFn = unsafe extern "C" fn(page: u8) -> u8;
type AppNotifyFn = unsafe extern "C" fn(app: *mut c_void, generation: u32, idx: u32);

type RowFn = unsafe extern "C" fn(
    out: *mut u8,
    id: *const u8,
    id_len: usize,
    label: *const SharedString,
    icon: u16,
    selected: bool,
    danger: bool,
    closure: *const u8,
) -> *mut u8;

#[repr(C)]
struct Heading {
    kind: usize,
    key: *const u8,
    key_len: usize,
    text: *const u8,
    text_len: usize,
    hash: u64,
}

type HeadingFn = unsafe extern "C" fn(*mut u8, *const Heading) -> *mut u8;

#[repr(C)]
struct Untranslated {
    text: *const u8,
    len: usize,
    one: usize,
    zero: usize,
}

type PageNameFn = unsafe extern "C" fn(*mut c_void, u8) -> *mut c_void;
type TranslateFn = unsafe extern "C" fn(
    *mut c_void,
    *const u8,
    usize,
    u64,
    *const Untranslated,
) -> *mut c_void;
type TitleHelperFn = unsafe extern "C" fn(*mut c_void, usize, usize, usize, usize) -> *mut c_void;

struct Group {
    heading: HeadingFn,
    after: usize,
    kind: usize,
    separator: u32,
    icons: [u16; 6],
    clicks: [RcFnVtbl; 6],
}

struct Rows {
    row: RowFn,
    click_vtable: usize,
    click_offset: usize,
    icon: u16,
    click: RcFnVtbl,
    group: Option<Group>,
}

struct TitleHooks {
    page_name: PageNameFn,
    translate: TranslateFn,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Entry,
    TakeOver,
}

static MODE: OnceLock<Mode> = OnceLock::new();
static OPEN: AtomicBool = AtomicBool::new(false);
static PENDING: AtomicBool = AtomicBool::new(false);
static UNSELECT: AtomicBool = AtomicBool::new(false);
static PAGE_OFFSET: AtomicUsize = AtomicUsize::new(0);
static TITLE_PAGE: AtomicU16 = AtomicU16::new(UNTITLED);

/// Captured `EntityId { generation, idx }`, `*mut gpui::App`, and `*mut gpui::Window`.
static SETTINGS_ENTITY_GEN: AtomicU32 = AtomicU32::new(0);
static SETTINGS_ENTITY_IDX: AtomicU32 = AtomicU32::new(u32::MAX);
static SETTINGS_APP_PTR: AtomicUsize = AtomicUsize::new(0);
static SETTINGS_WINDOW_PTR: AtomicUsize = AtomicUsize::new(0);
static APP_NOTIFY: OnceLock<AppNotifyFn> = OnceLock::new();
static WINDOW_REFRESH: OnceLock<WindowRefresh> = OnceLock::new();

static ORIG_SECTION: OnceLock<RenderFn> = OnceLock::new();
static ORIG_SIDEBAR: OnceLock<SidebarFn> = OnceLock::new();
static ORIG_OVERLAY: OnceLock<OverlayRenderFn> = OnceLock::new();
static OVERLAY_VEC_PUSH: OnceLock<VecPushAnyFn> = OnceLock::new();
static OVERLAY_DEFERRED_INTO_ANY: OnceLock<DeferredIntoAnyFn> = OnceLock::new();
static OVERLAY_WITH_LAYER_PRIORITY: OnceLock<WithLayerPriorityFn> = OnceLock::new();
static OVERLAY_MARK_MODAL: OnceLock<MarkModalLayerFn> = OnceLock::new();
static ORIG_PUSH: OnceLock<PushFn> = OnceLock::new();
static ORIG_HEADING: OnceLock<HeadingFn> = OnceLock::new();
static ORIG_SELECTED: OnceLock<SelectedFn> = OnceLock::new();
static ORIG_PAGE_CHANGED: OnceLock<PageChangedFn> = OnceLock::new();
static ORIG_SELECT: OnceLock<SelectFn> = OnceLock::new();
static SETTER: OnceLock<SetterFn> = OnceLock::new();
static ROWS: OnceLock<Rows> = OnceLock::new();
static TITLE: OnceLock<TitleHooks> = OnceLock::new();
static ORIG_TITLE_HELPER: OnceLock<TitleHelperFn> = OnceLock::new();

thread_local! {
    static AFTER_EXPERIENCE: Cell<bool> = const { Cell::new(false) };
    static NEXT_CATEGORY: Cell<*mut u8> = const { Cell::new(ptr::null_mut()) };
    static SELECTING: Cell<bool> = const { Cell::new(false) };
}

/// Captures `*mut gpui::App` (`[cx + 0]`) and `HostState`'s `EntityId` (`[cx + 8]`) from `cx: &mut Context<HostState>`.
unsafe fn capture_entity(cx: *mut c_void) {
    if cx.is_null() {
        return;
    }
    let app = unsafe { *(cx.cast::<usize>()) };
    let (gen, idx) = unsafe { *(cx.cast::<u8>().add(8).cast::<(u32, u32)>()) };
    if app != 0 {
        SETTINGS_APP_PTR.store(app, Ordering::Release);
    }
    SETTINGS_ENTITY_GEN.store(gen, Ordering::Release);
    SETTINGS_ENTITY_IDX.store(idx, Ordering::Release);
}

fn capture_window(window: *mut c_void) {
    if !window.is_null() {
        SETTINGS_WINDOW_PTR.store(window as usize, Ordering::Release);
        crate::native_input::ensure_ui_thread_hook();
    }
}

/// Returns `true` when Phencord Settings is currently open in Discord's User Settings view.
pub fn is_open() -> bool {
    OPEN.load(Ordering::Acquire)
}

#[cfg(test)]
pub(crate) fn set_open_for_tests(open: bool) {
    OPEN.store(open, Ordering::Release);
}

#[cfg(target_os = "macos")]
fn is_window_alive() -> bool {
    use std::ffi::c_char;

    #[link(name = "objc")]
    unsafe extern "C" {
        fn objc_getClass(name: *const c_char) -> *mut c_void;
        fn sel_registerName(name: *const c_char) -> *mut c_void;
        fn objc_msgSend();
    }

    unsafe {
        let cls = objc_getClass(c"NSApplication".as_ptr());
        if cls.is_null() {
            return false;
        }
        let msg0_ptr = std::mem::transmute::<
            *const (),
            unsafe extern "C" fn(*mut c_void, *mut c_void) -> *mut c_void,
        >(objc_msgSend as *const ());
        let msg0_usize = std::mem::transmute::<
            *const (),
            unsafe extern "C" fn(*mut c_void, *mut c_void) -> usize,
        >(objc_msgSend as *const ());
        let msg0_bool = std::mem::transmute::<
            *const (),
            unsafe extern "C" fn(*mut c_void, *mut c_void) -> u8,
        >(objc_msgSend as *const ());
        let msg1_usize_ptr = std::mem::transmute::<
            *const (),
            unsafe extern "C" fn(*mut c_void, *mut c_void, usize) -> *mut c_void,
        >(objc_msgSend as *const ());

        let app = msg0_ptr(cls, sel_registerName(c"sharedApplication".as_ptr()));
        if app.is_null() {
            return false;
        }
        let windows = msg0_ptr(app, sel_registerName(c"windows".as_ptr()));
        if windows.is_null() {
            return false;
        }
        let count = msg0_usize(windows, sel_registerName(c"count".as_ptr()));
        if count == 0 {
            return false;
        }
        let is_vis = sel_registerName(c"isVisible".as_ptr());
        let key_win = msg0_ptr(app, sel_registerName(c"keyWindow".as_ptr()));
        if !key_win.is_null() && msg0_bool(key_win, is_vis) != 0 {
            return true;
        }
        let obj_at = sel_registerName(c"objectAtIndex:".as_ptr());
        for i in 0..count {
            let win = msg1_usize_ptr(windows, obj_at, i);
            if !win.is_null() && msg0_bool(win, is_vis) != 0 {
                return true;
            }
        }
        false
    }
}

#[cfg(target_os = "windows")]
fn is_window_alive() -> bool {
    crate::native_input::is_hwnd_alive()
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
fn is_window_alive() -> bool {
    true
}

fn invalidate_cached_window() {
    SETTINGS_WINDOW_PTR.store(0, Ordering::Release);
    OPEN.store(false, Ordering::Release);
    crate::native_input::blur();
}

#[cfg_attr(not(any(target_os = "macos", target_os = "windows")), allow(dead_code))]
unsafe fn window_invalidator_unborrowed(window: *mut c_void) -> bool {
    if window.is_null() {
        return false;
    }
    let Some(wr) = WINDOW_REFRESH.get() else {
        return false;
    };
    let inv = unsafe {
        window
            .cast::<u8>()
            .add(wr.invalidator_off)
            .cast::<*mut c_void>()
            .read_unaligned()
    };
    if inv.is_null() {
        return false;
    }
    let borrow = unsafe { inv.cast::<u8>().add(0x10).cast::<usize>().read_unaligned() };
    borrow == 0
}

/// Returns `true` when the outer User Settings overlay render hook is active,
/// enabling floating modal popups layered above the full dimmed Settings window.
pub fn has_overlay_hook() -> bool {
    ORIG_OVERLAY.get().is_some()
}

/// Marks the live GPUI `Window` dirty so outer views (including `overlay_detour`) re-render immediately.
pub fn refresh_window(window: *mut c_void) {
    if window.is_null() || !is_open() {
        return;
    }
    let expected = SETTINGS_WINDOW_PTR.load(Ordering::Acquire);
    if expected == 0 || window as usize != expected {
        return;
    }
    if !is_window_alive() {
        invalidate_cached_window();
        return;
    }
    let Some(wr) = WINDOW_REFRESH.get() else {
        return;
    };
    unsafe {
        let inv = window
            .cast::<u8>()
            .add(wr.invalidator_off)
            .cast::<*mut c_void>()
            .read_unaligned();
        if inv.is_null() {
            return;
        }
        // Only touch `WindowInvalidator` when its `RefCell` borrow counter is zero (unborrowed).
        let borrow = inv.cast::<u8>().add(0x10).cast::<usize>().read_unaligned();
        if borrow != 0 {
            return;
        }
        let state = *inv.cast::<u8>().add(0x70);
        if state != 1 && state != 2 {
            *window.cast::<u8>().add(wr.refreshing_off) = 1;
            (wr.set_dirty)(inv, 1);
        }
    }
}

/// Immediately invalidates Discord's User Settings view from any GPUI click/switch callback.
pub fn notify_app(app: *mut c_void) {
    if app.is_null() {
        return;
    }
    let expected_app = SETTINGS_APP_PTR.load(Ordering::Acquire);
    if expected_app == 0 || app as usize != expected_app {
        log::warn!(
            "settings: skipped App::notify due to app ptr mismatch (got={:#x}, expected={:#x})",
            app as usize,
            expected_app
        );
        return;
    }
    if SETTINGS_WINDOW_PTR.load(Ordering::Acquire) == 0 {
        return;
    }
    if !is_window_alive() {
        invalidate_cached_window();
        return;
    }
    let idx = SETTINGS_ENTITY_IDX.load(Ordering::Acquire);
    if idx == u32::MAX {
        return;
    }
    let gen = SETTINGS_ENTITY_GEN.load(Ordering::Acquire);
    if let Some(notify) = APP_NOTIFY.get().copied() {
        unsafe { notify(app, gen, idx) };
    }
}

/// Refreshes both the User Settings entity and the outer GPUI `Window` from the main thread
/// (used by native OS keyboard input hooks where no `window`/`app` argument is passed).
#[cfg_attr(not(any(target_os = "macos", target_os = "windows")), allow(dead_code))]
pub fn refresh_cached_ui() {
    if !is_open() {
        return;
    }
    let app = SETTINGS_APP_PTR.load(Ordering::Acquire) as *mut c_void;
    let win = SETTINGS_WINDOW_PTR.load(Ordering::Acquire) as *mut c_void;
    if win.is_null() {
        return;
    }
    if !is_window_alive() {
        invalidate_cached_window();
        return;
    }
    // Never call `App::notify` from async main-queue callbacks while `WindowInvalidator` is borrowed.
    if WINDOW_REFRESH.get().is_some() && !unsafe { window_invalidator_unborrowed(win) } {
        return;
    }
    if !app.is_null() {
        notify_app(app);
    }
    refresh_window(win);
}

/// Installs all User Settings hooks synchronously at loader startup (before Discord threads run).
/// Returns a human-readable health summary.
pub unsafe fn install(base_live: usize, s: &SettingsSigs, g: Option<&GpuiSigs>) -> Result<String, String> {
    // 1. Lower `is_page_visible` range guard (`pages 9..=24` -> `9..=23`) so page 24 is always visible.
    let mut guards_patched = 0usize;
    for guard in &s.visibility_guards {
        let addr = base_live.wrapping_add(guard.cmp_rva as usize);
        #[cfg(target_arch = "aarch64")]
        {
            let word = unsafe { (addr as *const u32).read_unaligned() };
            // Verify exact `cmp wN, #0xf` encoding (`0x7100_3c1f | (rn << 5)`) before patching.
            if (word & 0xffff_fc1f) != 0x7100_3c1f {
                log::warn!(
                    "settings: skipped visibility guard @ {:#x}: unexpected arm64 word {word:#010x}",
                    guard.cmp_rva
                );
                continue;
            }
            // Replace `#0xf` (imm12=15) with `#0xe` (imm12=14).
            let lowered = (word & !(0xfff << 10)) | (0xe << 10);
            if unsafe { phencord_hook::patch_bytes(addr, &lowered.to_le_bytes()) }.is_ok() {
                guards_patched += 1;
            }
        }
        #[cfg(target_arch = "x86_64")]
        {
            if !(3..=4).contains(&guard.len) {
                log::warn!(
                    "settings: skipped visibility guard @ {:#x}: unexpected x64 len {}",
                    guard.cmp_rva,
                    guard.len
                );
                continue;
            }
            let op_addr = addr + (guard.len as usize) - 3;
            let b0 = unsafe { *(op_addr as *const u8) };
            let b1 = unsafe { *((op_addr + 1) as *const u8) };
            let imm = unsafe { *((op_addr + 2) as *const u8) };
            if b0 != 0x83 || (b1 & 0xf8) != 0xf8 || imm != 0x0f {
                log::warn!(
                    "settings: skipped visibility guard @ {:#x}: unexpected x64 bytes {b0:02x} {b1:02x} {imm:02x}",
                    guard.cmp_rva
                );
                continue;
            }
            let imm_addr = op_addr + 2;
            if unsafe { phencord_hook::patch_bytes(imm_addr, &[0x0e]) }.is_ok() {
                guards_patched += 1;
            }
        }
    }
    log::info!(
        "settings: patched {guards_patched}/{} page visibility guard(s)",
        s.visibility_guards.len()
    );

    if let Some(notify_rva) = s.app_notify_rva {
        let notify_addr = base_live.wrapping_add(notify_rva as usize);
        let _ = APP_NOTIFY.set(unsafe { std::mem::transmute::<usize, AppNotifyFn>(notify_addr) });
    }
    if let (Some(dirty_rva), Some(inv_off), Some(ref_off)) = (
        s.window_set_dirty_rva,
        s.window_invalidator_off,
        s.window_refreshing_off,
    ) {
        let dirty_addr = base_live.wrapping_add(dirty_rva as usize);
        let _ = WINDOW_REFRESH.set(WindowRefresh {
            set_dirty: unsafe { std::mem::transmute::<usize, WindowSetDirtyFn>(dirty_addr) },
            invalidator_off: inv_off,
            refreshing_off: ref_off,
        });
    }

    // 2. Initialize native GPUI builders.
    let gpui_ready = g.is_some_and(|sigs| gpui::init(base_live, sigs, s.icons.as_ref()));
    if !gpui_ready {
        return Err("GPUI widget builders not resolved".to_owned());
    }

    // 2b. Hook full-window nav-overlay layer stack so Phencord modals float dead-center above the
    // entire dimmed Discord window (wrapped in `gpui::Deferred` at priority > User Settings).
    if gpui::supports_floating_modal() {
        if let (Some(overlay_rva), Some(push_rva), Some(defer_rva)) = (
            s.overlay_render_rva,
            s.overlay_vec_push_rva,
            s.overlay_deferred_into_any_rva,
        ) {
            if let Ok(defer_callable) =
                phencord_hook::sret_caller(base_live.wrapping_add(defer_rva as usize))
            {
                let push_addr = base_live.wrapping_add(push_rva as usize);
                let _ = OVERLAY_VEC_PUSH
                    .set(unsafe { std::mem::transmute::<usize, VecPushAnyFn>(push_addr) });
                let _ = OVERLAY_DEFERRED_INTO_ANY.set(unsafe {
                    std::mem::transmute::<usize, DeferredIntoAnyFn>(defer_callable)
                });
                if let Some(prio_rva) = s.overlay_with_layer_priority_rva {
                    if let Ok(callable) =
                        phencord_hook::sret_caller(base_live.wrapping_add(prio_rva as usize))
                    {
                        let _ = OVERLAY_WITH_LAYER_PRIORITY.set(unsafe {
                            std::mem::transmute::<usize, WithLayerPriorityFn>(callable)
                        });
                    }
                }
                if let Some(mark_rva) = s.overlay_mark_modal_rva {
                    if let Ok(callable) =
                        phencord_hook::sret_caller(base_live.wrapping_add(mark_rva as usize))
                    {
                        let _ = OVERLAY_MARK_MODAL.set(unsafe {
                            std::mem::transmute::<usize, MarkModalLayerFn>(callable)
                        });
                    }
                }
                let overlay_addr = base_live.wrapping_add(overlay_rva as usize);
                match unsafe {
                    InlineHook::attach_sret(overlay_addr, overlay_detour as *const () as usize)
                } {
                    Ok(h) => {
                        let _ = ORIG_OVERLAY
                            .set(unsafe { std::mem::transmute::<usize, OverlayRenderFn>(h.leak()) });
                        log::info!(
                            "settings: hooked full-window nav-overlay @ {overlay_rva:#x} (vec_push={push_rva:#x}, defer={defer_rva:#x}, layer_prio={:?}, mark_modal={:?}, floating modals active)",
                            s.overlay_with_layer_priority_rva.map(|r| format!("{r:#x}")),
                            s.overlay_mark_modal_rva.map(|r| format!("{r:#x}")),
                        );
                    }
                    Err(e) => log::warn!("settings: overlay render hook skipped: {e}"),
                }
            }
        }
    }

    // 3. Hook `host::section` (`sret` ABI).
    let section_rva = s.section_rva.ok_or("missing host::section RVA")?;
    let page_offset = s.page_offset.ok_or("missing HostState page_offset")?;
    let section_addr = base_live.wrapping_add(section_rva as usize);
    let section_tramp = unsafe {
        InlineHook::attach_sret(section_addr, section_detour as *const () as usize)
            .map_err(|e| format!("host::section hook failed: {e}"))?
            .leak()
    };
    let _ = ORIG_SECTION.set(unsafe { std::mem::transmute::<usize, RenderFn>(section_tramp) });
    PAGE_OFFSET.store(page_offset, Ordering::Release);
    log::info!(
        "settings: hooked host::section @ {section_rva:#x} (page_offset={page_offset:#x})"
    );

    // 4. Install native sidebar category + 6 Vencord-style rows.
    if unsafe { install_sidebar_entry(base_live, s) } {
        let _ = MODE.set(Mode::Entry);
        unsafe { install_title_hooks(base_live, s) };
        let msg = "native Phencord Settings sidebar (6 tabs) + GPUI pages active".to_owned();
        log::info!("settings: {msg}");
        return Ok(msg);
    }

    // 5. Fallback: take over page 24 relabeled in place to `Phencrd` (7 bytes == "Phoenix").
    if let (Some(name_rva), Some(suf_rva)) = (s.phoenix_name_rva, s.phoenix_suffix_rva) {
        let name_addr = base_live.wrapping_add(name_rva as usize);
        let suf_addr = base_live.wrapping_add(suf_rva as usize);
        let ok = unsafe {
            phencord_hook::patch_bytes(name_addr, b"Phencrd").is_ok()
                && phencord_hook::patch_bytes(suf_addr, b"PHENCRD").is_ok()
        };
        if ok {
            let _ = MODE.set(Mode::TakeOver);
            let msg = "fallback mode: page 24 taken over for Phencord Settings".to_owned();
            log::info!("settings: {msg}");
            return Ok(msg);
        }
    }

    Err("sidebar entry hooks could not be installed".to_owned())
}

unsafe fn install_sidebar_entry(base_live: usize, s: &SettingsSigs) -> bool {
    let (
        Some(sidebar_rva),
        Some(push_rva),
        Some(entry_size),
        Some(row_rva),
        Some(click_vt_rva),
        Some(click_offset),
        Some(changed_rva),
        Some(setter_rva),
    ) = (
        s.sidebar_rva,
        s.push_rva,
        s.entry_size,
        s.row_rva,
        s.click_vtable_rva,
        s.click_offset,
        s.page_changed_rva,
        s.setter_rva,
    )
    else {
        log::warn!("settings: incomplete sidebar signatures, falling back");
        return false;
    };

    if entry_size > MAX_ENTRY {
        log::warn!("settings: sidebar entry_size {entry_size:#x} > MAX_ENTRY");
        return false;
    }

    let click_vt_addr = base_live.wrapping_add(click_vt_rva as usize);
    let closure_size = unsafe { *(click_vt_addr.wrapping_add(8) as *const usize) };
    let closure_align = unsafe { *(click_vt_addr.wrapping_add(16) as *const usize) };
    if closure_size > MAX_CLOSURE || closure_align == 0 || !closure_align.is_power_of_two() {
        log::warn!(
            "settings: unexpected Log Out click closure layout (size={closure_size:#x}, align={closure_align:#x})"
        );
        return false;
    }

    let Ok(row_callable) = phencord_hook::sret_caller(base_live.wrapping_add(row_rva as usize))
    else {
        log::warn!("settings: failed to wrap RowFn sret caller");
        return false;
    };

    let setter_addr = base_live.wrapping_add(setter_rva as usize);
    let _ = SETTER.set(unsafe { std::mem::transmute::<usize, SetterFn>(setter_addr) });

    // Optional native category group ("Phencord Settings" right after Experience).
    let group = unsafe { install_category_group(base_live, s, closure_size, closure_align) };

    let default_icon = s.icons.as_ref().map(|i| i.settings).unwrap_or(547);
    let _ = ROWS.set(Rows {
        row: unsafe { std::mem::transmute::<usize, RowFn>(row_callable) },
        click_vtable: click_vt_addr,
        click_offset,
        icon: default_icon,
        click: RcFnVtbl::sized(entry_clicked as *const c_void, closure_size, closure_align),
        group,
    });

    // Hook `page_changed`.
    let changed_addr = base_live.wrapping_add(changed_rva as usize);
    let Ok(changed_hook) =
        (unsafe { InlineHook::attach(changed_addr, page_changed_detour as *const () as usize) })
    else {
        log::warn!("settings: page_changed hook failed");
        return false;
    };
    let _ = ORIG_PAGE_CHANGED.set(unsafe {
        std::mem::transmute::<usize, PageChangedFn>(changed_hook.leak())
    });

    // Hook `select` (closes Phencord when clicking any Discord sidebar row, even the active one).
    if let Some(select_rva) = s.select_rva {
        let select_addr = base_live.wrapping_add(select_rva as usize);
        if let Ok(sel_hook) =
            unsafe { InlineHook::attach(select_addr, select_detour as *const () as usize) }
        {
            let _ = ORIG_SELECT
                .set(unsafe { std::mem::transmute::<usize, SelectFn>(sel_hook.leak()) });
        }
    }

    // Hook `selected` (`fn(page: u8) -> u8`) so Discord's own row deselects while Phencord is open.
    if let Some(selected_rva) = s.selected_rva {
        let selected_addr = base_live.wrapping_add(selected_rva as usize);
        match unsafe { InlineHook::attach(selected_addr, selected_detour as *const () as usize) } {
            Ok(h) => {
                let _ = ORIG_SELECTED
                    .set(unsafe { std::mem::transmute::<usize, SelectedFn>(h.leak()) });
                log::info!("settings: hooked selected map @ {selected_rva:#x}");
            }
            Err(e) => log::warn!("settings: selected map hook skipped: {e}"),
        }
    }

    // Hook `sidebar_render` (`sret` ABI).
    let sidebar_addr = base_live.wrapping_add(sidebar_rva as usize);
    let Ok(sidebar_hook) = (unsafe {
        InlineHook::attach_sret(sidebar_addr, sidebar_detour as *const () as usize)
    }) else {
        log::warn!("settings: sidebar_render hook failed");
        return false;
    };
    let _ = ORIG_SIDEBAR
        .set(unsafe { std::mem::transmute::<usize, SidebarFn>(sidebar_hook.leak()) });

    // Hook `Vec<Entry>::push` (inserts Phencord Settings category + 5 rows).
    let push_addr = base_live.wrapping_add(push_rva as usize);
    let Ok(push_hook) =
        (unsafe { InlineHook::attach(push_addr, push_detour as *const () as usize) })
    else {
        log::warn!("settings: sidebar push hook failed");
        return false;
    };
    let _ = ORIG_PUSH.set(unsafe { std::mem::transmute::<usize, PushFn>(push_hook.leak()) });

    true
}

unsafe fn install_category_group(
    base_live: usize,
    s: &SettingsSigs,
    closure_size: usize,
    closure_align: usize,
) -> Option<Group> {
    let (Some(heading_rva), Some(exp_rva), Some(kind), Some(sep)) = (
        s.heading_rva,
        s.experience_desc_rva,
        s.experience_kind,
        s.separator_tag,
    ) else {
        return None;
    };

    let heading_addr = base_live.wrapping_add(heading_rva as usize);
    let heading_hook =
        unsafe { InlineHook::attach_sret(heading_addr, heading_detour as *const () as usize) }
            .map_err(|e| log::warn!("settings: heading hook failed: {e}"))
            .ok()?;
    let heading: HeadingFn = unsafe { std::mem::transmute(heading_hook.leak()) };
    let _ = ORIG_HEADING.set(heading);

    let icons = match &s.icons {
        Some(ic) => [ic.settings, ic.plugins, ic.themes, ic.updater, ic.cloud, ic.backup],
        None => [547, 506, 435, 166, 141, 524],
    };

    let callbacks: [*const c_void; 6] = [
        page_clicked::<0> as *const c_void,
        page_clicked::<1> as *const c_void,
        page_clicked::<2> as *const c_void,
        page_clicked::<3> as *const c_void,
        page_clicked::<4> as *const c_void,
        page_clicked::<5> as *const c_void,
    ];

    Some(Group {
        heading,
        after: base_live.wrapping_add(exp_rva as usize),
        kind,
        separator: sep,
        icons,
        clicks: callbacks.map(|cb| RcFnVtbl::sized(cb, closure_size, closure_align)),
    })
}

unsafe fn install_title_hooks(base_live: usize, s: &SettingsSigs) {
    let (Some(pn_rva), Some(tr_rva), Some(th_rva)) =
        (s.page_name_rva, s.translate_rva, s.title_helper_rva)
    else {
        return;
    };
    let Ok(tr_callable) = phencord_hook::sret_caller(base_live.wrapping_add(tr_rva as usize))
    else {
        return;
    };
    let pn_addr = base_live.wrapping_add(pn_rva as usize);
    let Ok(pn_hook) =
        (unsafe { InlineHook::attach_sret(pn_addr, page_name_detour as *const () as usize) })
    else {
        return;
    };
    let _ = TITLE.set(TitleHooks {
        page_name: unsafe { std::mem::transmute::<usize, PageNameFn>(pn_hook.leak()) },
        translate: unsafe { std::mem::transmute::<usize, TranslateFn>(tr_callable) },
    });

    let th_addr = base_live.wrapping_add(th_rva as usize);
    if let Ok(th_hook) =
        unsafe { InlineHook::attach_sret(th_addr, title_helper_detour as *const () as usize) }
    {
        let _ = ORIG_TITLE_HELPER
            .set(unsafe { std::mem::transmute::<usize, TitleHelperFn>(th_hook.leak()) });
        log::info!("settings: hooked native pane title helper @ {th_rva:#x}");
    }
}

// ---------------------------------------------------------------------------
// Detours
// ---------------------------------------------------------------------------

unsafe extern "C" fn overlay_detour(
    sret: *mut RawVecAnyElement,
    self_ptr: *mut c_void,
    viewport: *const c_void,
    layer_mask: u32,
    window: *mut c_void,
    cx: *mut c_void,
) -> *mut RawVecAnyElement {
    let Some(orig) = ORIG_OVERLAY.get().copied() else {
        return sret;
    };
    unsafe { orig(sret, self_ptr, viewport, layer_mask, window, cx) };
    if sret.is_null() {
        return sret;
    }
    // Only overlay on the exact Discord window that hosts User Settings (never popout windows).
    let settings_win = SETTINGS_WINDOW_PTR.load(Ordering::Acquire);
    if settings_win != 0 && window as usize != settings_win {
        return sret;
    }
    // If User Settings itself closed (`len == 0`), always clear open state, invalidate
    // the cached window pointer, blur native keyboard capture, and dismiss any modal.
    let len = unsafe { (*sret).len };
    if len == 0 {
        OPEN.store(false, Ordering::Release);
        SETTINGS_WINDOW_PTR.store(0, Ordering::Release);
        crate::native_input::blur();
        if gpui::has_active_modal() {
            gpui::close_modal_immediate();
        }
        return sret;
    }
    if !OPEN.load(Ordering::Acquire) || !gpui::has_active_modal() {
        return sret;
    }
    if let (Some(push_any), Some(deferred_into_any)) = (
        OVERLAY_VEC_PUSH.get().copied(),
        OVERLAY_DEFERRED_INTO_ANY.get().copied(),
    ) {
        let built = std::panic::catch_unwind(std::panic::AssertUnwindSafe(
            gpui::build_modal_overlay_element,
        ));
        if let Ok(Some(mut elem)) = built {
            // Wrap identically to Discord's own `overlay_detour` (`MaybeMarkModalLayer(1)` +
            // `WithLayerPriority(MODAL_DEFERRED_PRIORITY + 1)`) so native `Mana::Select` popovers
            // (`PopoverAnchor::prepaint`) and tooltips compute a deferred priority strictly ABOVE
            // our modal layer instead of falling back behind it.
            if let Some(mark_modal) = OVERLAY_MARK_MODAL.get().copied() {
                let mut wrapped = std::mem::MaybeUninit::<RawAnyElement>::zeroed();
                unsafe {
                    mark_modal(wrapped.as_mut_ptr(), 1, &raw mut elem);
                    elem = wrapped.assume_init();
                }
            }
            if let Some(with_prio) = OVERLAY_WITH_LAYER_PRIORITY.get().copied() {
                let mut wrapped = std::mem::MaybeUninit::<RawAnyElement>::zeroed();
                unsafe {
                    with_prio(
                        wrapped.as_mut_ptr(),
                        MODAL_DEFERRED_PRIORITY + 1,
                        &raw mut elem,
                    );
                    elem = wrapped.assume_init();
                }
            }
            let mut def = RawDeferred {
                child: elem,
                priority: MODAL_DEFERRED_PRIORITY,
            };
            let mut deferred_any = std::mem::MaybeUninit::<RawAnyElement>::zeroed();
            unsafe {
                deferred_into_any(deferred_any.as_mut_ptr(), &raw mut def);
                let mut deferred_any = deferred_any.assume_init();
                push_any(sret, &raw mut deferred_any);
            }
        }
    }
    sret
}

unsafe extern "C" fn section_detour(
    sret: *mut RawAnyElement,
    host_state: *mut c_void,
    host_data: *mut c_void,
    host_vtable: *const c_void,
    window: *mut c_void,
    cx: *mut c_void,
) -> *mut RawAnyElement {
    capture_window(window);
    unsafe { capture_entity(cx) };
    if !host_state.is_null() && !sret.is_null() {
        let offset = PAGE_OFFSET.load(Ordering::Acquire);
        let page = unsafe { *host_state.cast::<u8>().add(offset) };
        let show = match MODE.get().copied() {
            Some(Mode::Entry) => OPEN.load(Ordering::Acquire),
            Some(Mode::TakeOver) => {
                let is_phoenix = page == PHOENIX_PAGE;
                OPEN.store(is_phoenix, Ordering::Release);
                if !is_phoenix {
                    crate::native_input::blur();
                }
                is_phoenix
            }
            None => false,
        };
        if show {
            let rendered =
                std::panic::catch_unwind(|| gpui::render_phencord_page(sret)).unwrap_or(false);
            if rendered {
                return sret;
            }
        }
    }
    let Some(orig) = ORIG_SECTION.get().copied() else {
        return sret;
    };
    unsafe { orig(sret, host_state, host_data, host_vtable, window, cx) }
}

unsafe extern "C" fn sidebar_detour(
    sret: *mut RawAnyElement,
    host_state: *mut c_void,
    host_data: *mut c_void,
    window: *mut c_void,
    cx: *mut c_void,
) -> *mut RawAnyElement {
    capture_window(window);
    unsafe { capture_entity(cx) };
    let Some(orig) = ORIG_SIDEBAR.get().copied() else {
        return sret;
    };
    AFTER_EXPERIENCE.set(false);
    NEXT_CATEGORY.set(ptr::null_mut());

    if PENDING.swap(false, Ordering::AcqRel) && !host_state.is_null() && !cx.is_null() {
        if let Some(setter) = SETTER.get().copied() {
            let offset = PAGE_OFFSET.load(Ordering::Acquire);
            let cur_page = unsafe { *host_state.cast::<u8>().add(offset) };
            if cur_page != PHOENIX_PAGE {
                SELECTING.set(true);
                unsafe { setter(host_state, PHOENIX_PAGE, cx) };
                SELECTING.set(false);
            }
        }
    }

    let open = OPEN.load(Ordering::Acquire);
    UNSELECT.store(open, Ordering::Release);
    let out = unsafe { orig(sret, host_state, host_data, window, cx) };
    UNSELECT.store(false, Ordering::Release);
    out
}

unsafe extern "C" fn selected_detour(page: u8) -> u8 {
    if UNSELECT.load(Ordering::Acquire) {
        return NO_PAGE;
    }
    let Some(orig) = ORIG_SELECTED.get().copied() else {
        return page;
    };
    unsafe { orig(page) }
}

unsafe extern "C" fn page_changed_detour(state: *mut c_void, cx: *mut c_void) -> usize {
    if !SELECTING.get() {
        OPEN.store(false, Ordering::Release);
        crate::native_input::blur();
        gpui::close_modal_immediate();
        gpui::clear_notice();
    }
    let Some(orig) = ORIG_PAGE_CHANGED.get().copied() else {
        return 0;
    };
    unsafe { orig(state, cx) }
}

unsafe extern "C" fn select_detour(
    state: *mut c_void,
    page: usize,
    cx: *mut c_void,
    spare: usize,
) -> usize {
    PENDING.store(false, Ordering::Release);
    if OPEN.swap(false, Ordering::AcqRel) {
        crate::native_input::blur();
        gpui::close_modal_immediate();
        gpui::clear_notice();
        if !cx.is_null() {
            let app = unsafe { *(cx.cast::<*mut c_void>()) };
            notify_app(app);
        }
    }
    let Some(orig) = ORIG_SELECT.get().copied() else {
        return 0;
    };
    unsafe { orig(state, page, cx, spare) }
}

unsafe extern "C" fn heading_detour(out: *mut u8, heading: *const Heading) -> *mut u8 {
    let Some(orig) = ORIG_HEADING.get().copied() else {
        return out;
    };
    let res = unsafe { orig(out, heading) };
    if let Some(group) = ROWS.get().and_then(|r| r.group.as_ref()) {
        if heading as usize == group.after {
            AFTER_EXPERIENCE.set(true);
        } else if AFTER_EXPERIENCE.replace(false) {
            NEXT_CATEGORY.set(out);
        }
    }
    res
}

unsafe extern "C" fn push_detour(list: *mut c_void, entry: *mut u8) {
    let Some(orig) = ORIG_PUSH.get().copied() else {
        return;
    };
    if let Some(rows) = ROWS.get() {
        let should_insert = if rows.group.is_some() {
            let next = NEXT_CATEGORY.get() == entry;
            if next {
                NEXT_CATEGORY.set(ptr::null_mut());
            }
            next
        } else {
            let vt = unsafe {
                entry
                    .add(rows.click_offset)
                    .cast::<usize>()
                    .read_unaligned()
            };
            vt == rows.click_vtable
        };
        if should_insert {
            let _ = std::panic::catch_unwind(|| push_phencord_entries(orig, list, rows));
        }
    }
    unsafe { orig(list, entry) };
}

fn push_phencord_entries(push: PushFn, list: *mut c_void, rows: &Rows) {
    if let Some(group) = &rows.group {
        // 1. Category heading: "Phencord Settings"
        let mut entry = Scratch::<MAX_ENTRY>::zeroed();
        let heading = Heading {
            kind: group.kind,
            key: SECTION_KEY.as_ptr().cast(),
            key_len: SECTION_KEY.count_bytes(),
            text: SECTION_TEXT.as_ptr().cast(),
            text_len: SECTION_TEXT.count_bytes(),
            hash: 0x5048_454e_434f_5244,
        };
        unsafe {
            (group.heading)(entry.as_mut_ptr(), &raw const heading);
            push(list, entry.as_mut_ptr());
        }

        // 2. Six native sidebar rows (Vencord-style).
        for ((tab, icon), click) in Tab::ALL.into_iter().zip(group.icons).zip(&group.clicks) {
            push_row(push, list, rows, tab, icon, click);
        }

        // 3. Native separator after our category.
        let mut sep = Scratch::<MAX_ENTRY>::zeroed();
        sep.put(0, group.separator);
        unsafe { push(list, sep.as_mut_ptr()) };
    } else {
        push_row(push, list, rows, Tab::General, rows.icon, &rows.click);
    }
}

fn push_row(push: PushFn, list: *mut c_void, rows: &Rows, tab: Tab, icon: u16, click: &RcFnVtbl) {
    let id = tab.id();
    let mut entry = Scratch::<MAX_ENTRY>::zeroed();
    let closure = Scratch::<MAX_CLOSURE>::zeroed();
    let label = SharedString::from_static(tab.sidebar_label());
    let selected =
        OPEN.load(Ordering::Acquire) && (rows.group.is_none() || gpui::selected_tab() == tab);
    unsafe {
        (rows.row)(
            entry.as_mut_ptr(),
            id.as_ptr(),
            id.len(),
            &raw const label,
            icon,
            selected,
            false,
            closure.as_ptr(),
        );
        entry.put(rows.click_offset, ptr::from_ref(click));
        push(list, entry.as_mut_ptr());
    }
}

/// Sidebar row click closure (`Rc<dyn Fn(&mut Window, &mut App)>` - 3 args: self, window, app).
unsafe extern "C" fn page_clicked<const PAGE: usize>(
    _self: *const u64,
    window: *mut c_void,
    app: *mut c_void,
) {
    let _ = std::panic::catch_unwind(|| {
        gpui::select_tab(Tab::ALL[PAGE]);
        PENDING.store(true, Ordering::Release);
        OPEN.store(true, Ordering::Release);
        notify_app(app);
        refresh_window(window);
    });
}

unsafe extern "C" fn entry_clicked(
    _self: *const u64,
    window: *mut c_void,
    app: *mut c_void,
) {
    let _ = std::panic::catch_unwind(|| {
        crate::native_input::blur();
        PENDING.store(true, Ordering::Release);
        OPEN.store(true, Ordering::Release);
        notify_app(app);
        refresh_window(window);
    });
}

unsafe extern "C" fn title_helper_detour(
    sret: *mut c_void,
    a0: usize,
    a1: usize,
    a2: usize,
    a3: usize,
) -> *mut c_void {
    let Some(orig) = ORIG_TITLE_HELPER.get().copied() else {
        return sret;
    };
    if OPEN.load(Ordering::Acquire) {
        let page = a0.to_le_bytes()[0];
        TITLE_PAGE.store(u16::from(page), Ordering::Release);
    }
    let out = unsafe { orig(sret, a0, a1, a2, a3) };
    TITLE_PAGE.store(UNTITLED, Ordering::Release);
    out
}

unsafe extern "C" fn page_name_detour(sret: *mut c_void, page: u8) -> *mut c_void {
    let Some(title) = TITLE.get() else {
        return sret;
    };
    if u16::from(page) == TITLE_PAGE.load(Ordering::Acquire) {
        const HASH_BASE: u64 = 0x5048_454e_434f_5200;
        let tab = gpui::selected_tab();
        let key = tab.id();
        let name = tab.header_title();
        let default = Untranslated {
            text: name.as_ptr(),
            len: name.len(),
            one: 1,
            zero: 0,
        };
        return unsafe {
            (title.translate)(
                sret,
                key.as_ptr(),
                key.len(),
                HASH_BASE + tab as u64,
                &raw const default,
            )
        };
    }
    unsafe { (title.page_name)(sret, page) }
}
