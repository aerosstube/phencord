//! Native GPUI / Mana widget bindings and Vencord-style Phencord Settings pages
//! rendered directly inside Discord Phoenix's own User Settings window.

use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::fs;
use std::io::Read as _;
use std::net::{Ipv4Addr, Ipv6Addr};
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex, OnceLock, PoisonError, RwLock};
use std::time::{Duration, Instant};

use phencord_common::config::{BackdropFit, CloudConfig, FakeNitroConfig};
use phencord_common::health;
use phencord_common::{PhencordConfig, PhencordPaths};
use phencord_runtime::PluginRuntime;
use phencord_sigscan::{GpuiSigs, SettingsIcons, StyleOffsets};
use phencord_themes::css::{parse_meta_header, ThemeMeta};
use phencord_updater::{
    check_release, compute_banner, current_banner, download_verified_release_asset, set_banner,
    UpdateChannel, UpdateKind, BUILD_CHANNEL, BUILD_COMMIT, CURRENT_VERSION,
};
use serde::{Deserialize, Serialize};

use crate::native_input::{self, InputField};

#[repr(C)]
#[derive(Clone, Copy)]
struct SharedStringStatic {
    tag: u8,
    _pad: [u8; 7],
    ptr: *const u8,
    len: usize,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct SharedStringInline {
    len: u8,
    bytes: [u8; 23],
}

/// `gpui::SharedString` (24 bytes, align 8):
/// - `tag <= 0x17`: inline UTF-8 string (`bytes[1..=tag]`), zero heap allocation
/// - `tag == 0x18`: `Static(&'static str)`
/// - `tag == 0x19`: `Arc<str>` (owned by Discord's allocator)
#[repr(C, align(8))]
#[derive(Clone, Copy)]
pub union SharedString {
    static_repr: SharedStringStatic,
    inline_repr: SharedStringInline,
}

impl SharedString {
    pub const MAX_INLINE: usize = 23;
    pub const STATIC: u8 = 0x18;
    pub const ARC: u8 = 0x19;

    pub const fn from_static(s: &'static str) -> Self {
        Self {
            static_repr: SharedStringStatic {
                tag: Self::STATIC,
                _pad: [0; 7],
                ptr: s.as_ptr(),
                len: s.len(),
            },
        }
    }

    /// Builds an inline `SharedString` directly with zero allocation and zero global lock
    /// whenever `s.len() <= 23`.
    pub fn from_inline(s: &str) -> Option<Self> {
        let raw = s.as_bytes();
        if raw.len() > Self::MAX_INLINE {
            return None;
        }
        let mut buf = [0u8; 23];
        buf[..raw.len()].copy_from_slice(raw);
        Some(Self {
            inline_repr: SharedStringInline {
                len: raw.len() as u8,
                bytes: buf,
            },
        })
    }

    /// Returns a `SharedString` that Discord never frees across allocator boundaries:
    /// inline for `<= 23` bytes (zero leak / zero lock), or bounded-interned static otherwise.
    pub fn from_interned(s: &str) -> Self {
        if let Some(inline) = Self::from_inline(s) {
            return inline;
        }
        if let Some(interned) = try_intern(s) {
            return Self::from_static(interned);
        }
        // Fallback if the process intern table hits its cap: safely truncate to inline `<= 23` bytes.
        let mut end = Self::MAX_INLINE - 3;
        while end > 0 && !s.is_char_boundary(end) {
            end -= 1;
        }
        let mut trunc = String::with_capacity(end + 3);
        trunc.push_str(&s[..end]);
        trunc.push_str("...");
        Self::from_inline(&trunc).unwrap_or_else(|| Self::from_static(""))
    }

    #[cfg(test)]
    pub fn tag(&self) -> u8 {
        unsafe { self.inline_repr.len }
    }
}

const MAX_INTERNED: usize = 16_384;

static INTERNED: LazyLock<Mutex<HashSet<&'static str>>> =
    LazyLock::new(|| Mutex::new(HashSet::new()));

fn try_intern(s: &str) -> Option<&'static str> {
    if s.is_empty() {
        return Some("");
    }
    let mut set = INTERNED.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(&existing) = set.get(s) {
        return Some(existing);
    }
    if set.len() >= MAX_INTERNED {
        return None;
    }
    let leaked: &'static str = Box::leak(s.to_owned().into_boxed_str());
    set.insert(leaked);
    Some(leaked)
}

pub fn intern(s: &str) -> &'static str {
    try_intern(s).unwrap_or("")
}

#[repr(C, align(16))]
pub struct Scratch<const N: usize>([u8; N]);

impl<const N: usize> Scratch<N> {
    pub const fn zeroed() -> Self {
        Self([0; N])
    }

    pub const fn as_ptr(&self) -> *const u8 {
        self.0.as_ptr()
    }

    pub const fn as_mut_ptr(&mut self) -> *mut u8 {
        self.0.as_mut_ptr()
    }

    pub fn put<T>(&mut self, at: usize, value: T) {
        if at + std::mem::size_of::<T>() <= N {
            unsafe {
                self.0
                    .as_mut_ptr()
                    .add(at)
                    .cast::<T>()
                    .write_unaligned(value);
            }
        }
    }
}

pub type RawDiv = Scratch<0x100>;
pub type RawSwitch = Scratch<0x500>;
pub type RawButton = Scratch<0x500>;
pub type RawSelect = Scratch<0x4b0>;
pub type RawImg = Scratch<0x400>;

/// Native `mana::SelectOption` (`0x138` = 312 bytes, verified against Discord Phoenix).
#[repr(C, align(8))]
struct RawSelectOption([u8; 0x138]);

impl RawSelectOption {
    fn new(value: &str, label: &str) -> Self {
        let mut opt = Self([0u8; 0x138]);
        unsafe {
            let p = opt.0.as_mut_ptr();
            p.cast::<u64>().write_unaligned(u64::MAX);
            p.add(0x28)
                .cast::<SharedString>()
                .write_unaligned(SharedString::from_interned(value));
            p.add(0x40)
                .cast::<SharedString>()
                .write_unaligned(SharedString::from_interned(label));
            for off in [0x58usize, 0x70, 0x88, 0xa0, 0xb8, 0xd0, 0xe8] {
                *p.add(off) = 0xff;
            }
            p.add(0x130).cast::<u32>().write_unaligned(0x0000_ffff);
        }
        opt
    }
}

/// Decodes a `gpui::SharedString` passed by Discord into a Rust `&str`
/// (supports inline `tag <= 0x17`, static `0x18`, and `Arc<str>` `0x19`).
unsafe fn shared_string_to_str<'a>(ss: *const SharedString) -> Option<&'a str> {
    if ss.is_null() {
        return None;
    }
    let base = ss.cast::<u8>();
    let tag = unsafe { *base };
    if tag == 0xff {
        return None;
    }
    let (ptr, len) = if tag <= SharedString::MAX_INLINE as u8 {
        (unsafe { base.add(1) }, tag as usize)
    } else if tag == SharedString::STATIC {
        let p = unsafe { base.add(8).cast::<*const u8>().read_unaligned() };
        let l = unsafe { base.add(16).cast::<usize>().read_unaligned() };
        (p, l)
    } else if tag == SharedString::ARC {
        let arc = unsafe { base.add(8).cast::<*const u8>().read_unaligned() };
        let l = unsafe { base.add(16).cast::<usize>().read_unaligned() };
        if arc.is_null() {
            return None;
        }
        (unsafe { arc.add(0x10) }, l)
    } else {
        return None;
    };
    if len == 0 {
        return Some("");
    }
    if ptr.is_null() || len > 1024 * 1024 {
        return None;
    }
    std::str::from_utf8(unsafe { std::slice::from_raw_parts(ptr, len) }).ok()
}

#[repr(C, align(8))]
pub struct RawAnyElement([u8; 0x20]);

#[repr(C)]
pub struct RcInner {
    strong: usize,
    weak: usize,
    action_id: u64,
}

#[repr(C)]
pub struct RcFnVtbl {
    pub drop_in_place: *const c_void,
    pub size: usize,
    pub align: usize,
    pub call_once: *const c_void,
    pub call_mut: *const c_void,
    pub call: *const c_void,
    pub extra: *const c_void,
}

pub unsafe extern "C" fn noop_drop(_data: *mut u8) {}

impl RcFnVtbl {
    pub const fn sized(call: *const c_void, size: usize, align: usize) -> Self {
        Self {
            drop_in_place: noop_drop as *const c_void,
            size,
            align,
            call_once: call,
            call_mut: call,
            call,
            extra: std::ptr::null(),
        }
    }

    pub const fn for_u64(call: *const c_void) -> Self {
        Self::sized(
            call,
            std::mem::size_of::<u64>(),
            std::mem::align_of::<u64>(),
        )
    }
}

unsafe impl Sync for RcFnVtbl {}
unsafe impl Send for RcFnVtbl {}

static SWITCH_FN_VTBL: RcFnVtbl = RcFnVtbl::for_u64(switch_callback as *const c_void);
static BUTTON_FN_VTBL: RcFnVtbl = RcFnVtbl::for_u64(button_callback as *const c_void);
static SELECT_FN_VTBL: RcFnVtbl = RcFnVtbl::for_u64(select_callback as *const c_void);
static BACKDROP_MD_VTBL: RcFnVtbl = RcFnVtbl::sized(backdrop_mouse_down as *const c_void, 0, 1);
static RESTART_MD_VTBL: RcFnVtbl = RcFnVtbl::sized(restart_mouse_down as *const c_void, 0, 1);
// `size = 0` is mandatory for `Vec<Box<dyn Fn(...)>>` listeners: Discord's `Box::drop` skips
// `__rust_dealloc` when `vtable.size == 0`, preventing a cross-allocator/double-free SIGABRT on
// our pinned `box_ptr_for_action` pointers at end-of-frame.
static ACTION_MD_VTBL: RcFnVtbl = RcFnVtbl::sized(action_mouse_down as *const c_void, 0, 1);

#[derive(Clone, Copy)]
#[repr(u8)]
enum BtnVariant {
    Primary = 0,
    Secondary = 1,
    CriticalPrimary = 2,
    Active = 4,
    IconOnly = 8,
}

#[derive(Clone, Copy)]
#[repr(u8)]
enum BtnSize {
    #[allow(dead_code)]
    Xs = 0,
    Sm = 1,
    Md = 2,
}

// ---------------------------------------------------------------------------
// GPUI HSLA Palette (live Discord ManaTheme + accent constants)
// ---------------------------------------------------------------------------

use crate::theme_hook::{Hsla, LivePalette};

const AMBER_BTN_BG: Hsla = [0.108, 0.88, 0.69, 1.0];
const AMBER_BTN_TEXT: Hsla = [0.0, 0.0, 0.08, 1.0];
const FOCUS_RING_BLUE: Hsla = [0.653, 0.86, 0.65, 1.0];
const SELECT_HIGHLIGHT_BG: Hsla = [0.653, 0.86, 0.58, 0.28];

const NOTICE_BG: Hsla = [0.653, 0.86, 0.58, 0.12];
const NOTICE_BORDER: Hsla = [0.653, 0.86, 0.65, 0.45];
const TAB_ACTIVE_LINE: Hsla = [0.653, 0.86, 0.65, 1.0];

const ALIGN_CENTER: u8 = 4;
const JUSTIFY_END: u8 = 3;
const JUSTIFY_CENTER: u8 = 4;
const JUSTIFY_SPACE_BETWEEN: u8 = 6;
const ICON_SIZE_CUSTOM_TAG: u32 = 6;
const CARD_ICON_PX: f32 = 27.0;
const FLEX_WRAP: u8 = 1;
const POSITION_RELATIVE: u8 = 0;
const POSITION_ABSOLUTE: u8 = 1;
const OVERFLOW_HIDDEN: u8 = 2;
const OVERFLOW_SCROLL: u8 = 3;
const CURSOR_IBEAM: u8 = 1;
const CURSOR_POINTER: u8 = 5;

// Packed 0xRRGGBBAA `(rest, hover)` foreground color pairs for native `Mana::IconButton`.
// Verified in `Button::render`: `+0x38` sets rest/hover/active fg, `+0x40` overrides hover fg.
const FG_FAV_INACTIVE: (u32, u32) = (0xDCDDDEFF, 0xFEE75CFF);
const FG_FAV_ACTIVE: (u32, u32) = (0xF0B232FF, 0xFEE75CFF);
const FG_MODAL_PILL: (u32, u32) = (0xE3E5E8FF, 0xFFFFFFFF);
const FG_ICON_MUTED: (u32, u32) = (0x949BA4FF, 0xFFFFFFFF);
const BG_PILL_NEUTRAL: [u32; 3] = [0x09090BFF, 0x1E1F24FF, 0x2B2D34FF];
const BG_PILL_FAV: [u32; 3] = [0x09090BFF, 0x242014FF, 0x332B16FF];
const BG_QUICK_ACTION: [u32; 3] = [0x1A1B1EFF, 0x24262BFF, 0x2D2F36FF];

#[inline]
const fn gpui_px(px: f32) -> u64 {
    (px.to_bits() as u64) << 32
}

#[inline]
const fn gpui_frac(frac: f32) -> u64 {
    ((frac.to_bits() as u64) << 32) | 2
}

// ---------------------------------------------------------------------------
// Native GPUI / Mana function pointers
// ---------------------------------------------------------------------------

type DivNewFn = unsafe extern "C" fn(*mut RawDiv, *const c_void) -> *mut RawDiv;
type DivMutFn = unsafe extern "C" fn(*mut RawDiv, *mut RawDiv) -> *mut RawDiv;
type DivStyleMutFn = unsafe extern "C" fn(*mut RawDiv) -> *mut u8;
type DivIdFn = unsafe extern "C" fn(*mut RawDiv, *mut RawDiv, *const u8, usize) -> *mut RawDiv;
type DivInteractivityFn = unsafe extern "C" fn(*mut RawDiv) -> *mut u8;
type DivChildDivFn = unsafe extern "C" fn(*mut RawDiv, *mut RawDiv, *mut RawDiv) -> *mut RawDiv;
type DivChildButtonFn =
    unsafe extern "C" fn(*mut RawDiv, *mut RawDiv, *mut RawButton) -> *mut RawDiv;
type DivChildStrFn =
    unsafe extern "C" fn(*mut RawDiv, *mut RawDiv, *const SharedString) -> *mut RawDiv;
type ImgFromUrlFn = unsafe extern "C" fn(*const u8, usize) -> *mut c_void;
type ImgIntoElementFn =
    unsafe extern "C" fn(*mut RawImg, *mut c_void, *const u8, usize) -> *mut RawImg;
type DivChildImgFn = unsafe extern "C" fn(*mut RawDiv, *mut RawDiv, *mut RawImg) -> *mut RawDiv;
type SelectNewFn = unsafe extern "C" fn(*mut RawSelect, *const u8, usize) -> *mut RawSelect;
type SelectOptionsFn = unsafe extern "C" fn(
    *mut RawSelect,
    *mut RawSelect,
    *const RawSelectOption,
    *const RawSelectOption,
) -> *mut RawSelect;
type DivChildSelectFn =
    unsafe extern "C" fn(*mut RawDiv, *mut RawDiv, *mut RawSelect) -> *mut RawDiv;
type DivIntoAnyFn = unsafe extern "C" fn(*mut RawAnyElement, *mut RawDiv) -> *mut RawAnyElement;
type DivPushAnyFn = unsafe extern "C" fn(*mut c_void, *mut RawAnyElement);
type RawVecGrowFn = unsafe extern "C" fn(*mut c_void);
type HitboxIsHoveredFn = unsafe extern "C" fn(*const c_void, *mut c_void) -> u8;
type TextBlockFn =
    unsafe extern "C" fn(*mut RawDiv, *const SharedString, *const SharedString) -> *mut RawDiv;
type SwitchNewFn = unsafe extern "C" fn(*mut RawSwitch, *const u8, usize, u8) -> *mut RawSwitch;
type SwitchIntoDivFn = unsafe extern "C" fn(*mut RawDiv, *mut RawSwitch) -> *mut RawDiv;
type ButtonNewFn =
    unsafe extern "C" fn(*mut RawButton, *const u8, usize, *const SharedString) -> *mut RawButton;
type ActionRowFn = unsafe extern "C" fn(
    *mut RawDiv,
    *const SharedString,
    *const SharedString,
    *mut RawButton,
) -> *mut RawDiv;

struct GpuiSymbols {
    caller_loc: *const c_void,
    div_new: DivNewFn,
    div_flex: DivMutFn,
    div_flex_col: DivMutFn,
    div_style_mut: Option<DivStyleMutFn>,
    div_id: Option<DivIdFn>,
    div_interactivity: Option<DivInteractivityFn>,
    div_child_div: DivChildDivFn,
    div_child_button: Option<DivChildButtonFn>,
    div_child_str: Option<DivChildStrFn>,
    #[allow(dead_code)]
    img_from_url: Option<ImgFromUrlFn>,
    #[allow(dead_code)]
    img_into_element: Option<ImgIntoElementFn>,
    #[allow(dead_code)]
    div_child_img: Option<DivChildImgFn>,
    select_new: Option<SelectNewFn>,
    select_options: Option<SelectOptionsFn>,
    div_child_select: Option<DivChildSelectFn>,
    select_selected_off: Option<usize>,
    select_placeholder_off: Option<usize>,
    select_on_change_off: Option<usize>,
    div_into_any: DivIntoAnyFn,
    stateful_into_any: Option<DivIntoAnyFn>,
    div_push_any: Option<DivPushAnyFn>,
    interactivity_occlude_off: Option<usize>,
    mouse_down_vec_off: Option<usize>,
    raw_vec_grow: Option<RawVecGrowFn>,
    hitbox_is_hovered: Option<HitboxIsHoveredFn>,
    text_block: TextBlockFn,
    switch_new: SwitchNewFn,
    switch_into_div: SwitchIntoDivFn,
    switch_label_off: usize,
    switch_desc_off: usize,
    switch_on_change_off: usize,
    button_new: ButtonNewFn,
    button_on_click_off: usize,
    button_variant_off: Option<usize>,
    button_scale_off: Option<usize>,
    button_icon_off: Option<usize>,
    button_icon_only_off: Option<usize>,
    button_icon_size_off: Option<usize>,
    button_label_off: Option<usize>,
    button_min_width_off: Option<usize>,
    button_bg_off: Option<usize>,
    button_border_off: Option<usize>,
    button_fg_off: Option<usize>,
    button_hover_fg_off: Option<usize>,
    button_height_off: Option<usize>,
    button_pad_x_off: Option<usize>,
    icons: Option<SettingsIcons>,
    action_row: ActionRowFn,
    style: Option<StyleOffsets>,
}

unsafe impl Send for GpuiSymbols {}
unsafe impl Sync for GpuiSymbols {}

struct NoticeState {
    text: String,
    tab: Tab,
    expires_at: Instant,
}

const NOTICE_TTL: Duration = Duration::from_secs(4);

static SYMBOLS: OnceLock<GpuiSymbols> = OnceLock::new();
static LAST_NOTICE: LazyLock<Mutex<Option<NoticeState>>> = LazyLock::new(|| Mutex::new(None));

fn set_notice(msg: impl Into<String>) {
    *LAST_NOTICE.lock().unwrap_or_else(PoisonError::into_inner) = Some(NoticeState {
        text: msg.into(),
        tab: selected_tab(),
        expires_at: Instant::now() + NOTICE_TTL,
    });
}

pub fn clear_notice() {
    *LAST_NOTICE.lock().unwrap_or_else(PoisonError::into_inner) = None;
}

fn active_notice_for(tab: Tab) -> Option<String> {
    let mut slot = LAST_NOTICE.lock().unwrap_or_else(PoisonError::into_inner);
    match slot.as_ref() {
        Some(n) if n.tab == tab && Instant::now() < n.expires_at => Some(n.text.clone()),
        Some(_) => {
            *slot = None;
            None
        }
        None => None,
    }
}

/// Initializes native GPUI/Mana builder pointers from resolved signatures.
pub fn init(base_live: usize, sigs: &GpuiSigs, icons: Option<&SettingsIcons>) -> bool {
    if SYMBOLS.get().is_some() {
        return true;
    }
    let wrap = |rva: u64| -> Option<usize> {
        let addr = base_live.wrapping_add(rva as usize);
        phencord_hook::sret_caller(addr).ok()
    };

    let (
        Some(div_new),
        Some(div_flex),
        Some(div_flex_col),
        Some(div_child_div),
        Some(div_into_any),
        Some(text_block),
        Some(switch_new),
        Some(switch_into_div),
        Some(button_new),
        Some(action_row),
    ) = (
        wrap(sigs.div_new_rva),
        wrap(sigs.div_flex_rva),
        wrap(sigs.div_flex_col_rva),
        wrap(sigs.div_child_div_rva),
        wrap(sigs.div_into_any_rva),
        wrap(sigs.text_block_rva),
        wrap(sigs.switch_new_rva),
        wrap(sigs.switch_into_div_rva),
        wrap(sigs.button_new_rva),
        wrap(sigs.action_row_rva),
    )
    else {
        log::warn!("gpui: failed to allocate sret caller thunks");
        return false;
    };

    // `div_style_mut`, `div_interactivity`, `div_push_any`, `raw_vec_grow`, `hitbox_is_hovered` use normal C ABI (no sret).
    let div_style_mut = sigs.div_style_mut_rva.map(|rva| unsafe {
        std::mem::transmute::<usize, DivStyleMutFn>(base_live.wrapping_add(rva as usize))
    });
    let div_id = sigs
        .div_id_rva
        .and_then(wrap)
        .map(|a| unsafe { std::mem::transmute::<usize, DivIdFn>(a) });
    let div_interactivity = sigs.div_interactivity_rva.map(|rva| unsafe {
        std::mem::transmute::<usize, DivInteractivityFn>(base_live.wrapping_add(rva as usize))
    });
    let div_child_button = sigs
        .div_child_button_rva
        .and_then(wrap)
        .map(|a| unsafe { std::mem::transmute::<usize, DivChildButtonFn>(a) });
    let div_child_str = sigs
        .div_child_str_rva
        .and_then(wrap)
        .map(|a| unsafe { std::mem::transmute::<usize, DivChildStrFn>(a) });
    let img_from_url = sigs.img_from_url_rva.map(|rva| unsafe {
        std::mem::transmute::<usize, ImgFromUrlFn>(base_live.wrapping_add(rva as usize))
    });
    let img_into_element = sigs
        .img_into_element_rva
        .and_then(wrap)
        .map(|a| unsafe { std::mem::transmute::<usize, ImgIntoElementFn>(a) });
    let div_child_img = sigs
        .div_child_img_rva
        .and_then(wrap)
        .map(|a| unsafe { std::mem::transmute::<usize, DivChildImgFn>(a) });
    let select_new = sigs
        .select_new_rva
        .and_then(wrap)
        .map(|a| unsafe { std::mem::transmute::<usize, SelectNewFn>(a) });
    let select_options = sigs
        .select_options_rva
        .and_then(wrap)
        .map(|a| unsafe { std::mem::transmute::<usize, SelectOptionsFn>(a) });
    let div_child_select = sigs
        .div_child_select_rva
        .and_then(wrap)
        .map(|a| unsafe { std::mem::transmute::<usize, DivChildSelectFn>(a) });
    let stateful_into_any = sigs
        .stateful_into_any_rva
        .and_then(wrap)
        .map(|a| unsafe { std::mem::transmute::<usize, DivIntoAnyFn>(a) });
    let div_push_any = sigs.div_push_any_rva.map(|rva| unsafe {
        std::mem::transmute::<usize, DivPushAnyFn>(base_live.wrapping_add(rva as usize))
    });
    let raw_vec_grow = sigs.raw_vec_grow_rva.map(|rva| unsafe {
        std::mem::transmute::<usize, RawVecGrowFn>(base_live.wrapping_add(rva as usize))
    });
    let hitbox_is_hovered = sigs.hitbox_is_hovered_rva.map(|rva| unsafe {
        std::mem::transmute::<usize, HitboxIsHoveredFn>(base_live.wrapping_add(rva as usize))
    });

    let syms = unsafe {
        GpuiSymbols {
            caller_loc: base_live.wrapping_add(sigs.caller_loc_rva as usize) as *const c_void,
            div_new: std::mem::transmute::<usize, DivNewFn>(div_new),
            div_flex: std::mem::transmute::<usize, DivMutFn>(div_flex),
            div_flex_col: std::mem::transmute::<usize, DivMutFn>(div_flex_col),
            div_style_mut,
            div_id,
            div_interactivity,
            div_child_div: std::mem::transmute::<usize, DivChildDivFn>(div_child_div),
            div_child_button,
            div_child_str,
            img_from_url,
            img_into_element,
            div_child_img,
            select_new,
            select_options,
            div_child_select,
            select_selected_off: sigs.select_selected_off,
            select_placeholder_off: sigs.select_placeholder_off,
            select_on_change_off: sigs.select_on_change_off,
            div_into_any: std::mem::transmute::<usize, DivIntoAnyFn>(div_into_any),
            stateful_into_any,
            div_push_any,
            interactivity_occlude_off: sigs.interactivity_occlude_off,
            mouse_down_vec_off: sigs.mouse_down_vec_off,
            raw_vec_grow,
            hitbox_is_hovered,
            text_block: std::mem::transmute::<usize, TextBlockFn>(text_block),
            switch_new: std::mem::transmute::<usize, SwitchNewFn>(switch_new),
            switch_into_div: std::mem::transmute::<usize, SwitchIntoDivFn>(switch_into_div),
            switch_label_off: sigs.switch_label_off,
            switch_desc_off: sigs.switch_desc_off,
            switch_on_change_off: sigs.switch_on_change_off,
            button_new: std::mem::transmute::<usize, ButtonNewFn>(button_new),
            button_on_click_off: sigs.button_on_click_off,
            button_variant_off: sigs.button_variant_off,
            button_scale_off: sigs.button_scale_off,
            button_icon_off: sigs.button_icon_off,
            button_icon_only_off: sigs.button_icon_only_off,
            button_icon_size_off: sigs.button_icon_size_off,
            button_label_off: sigs.button_label_off,
            button_min_width_off: sigs.button_min_width_off,
            button_bg_off: sigs.button_bg_off,
            button_border_off: sigs.button_border_off,
            button_fg_off: sigs.button_fg_off,
            button_hover_fg_off: sigs.button_hover_fg_off,
            button_height_off: sigs.button_height_off,
            button_pad_x_off: sigs.button_pad_x_off,
            icons: icons.cloned(),
            action_row: std::mem::transmute::<usize, ActionRowFn>(action_row),
            style: sigs.style,
        }
    };

    let _ = SYMBOLS.set(syms);
    log::info!(
        "gpui: native builders ready (styled={}, child_btn={}, child_str={}, btn_icon={}, icon_tooltip={}, native_select={}, modal_overlay={}, scroll={}, backdrop_click={})",
        sigs.div_style_mut_rva.is_some() && sigs.style.is_some(),
        sigs.div_child_button_rva.is_some(),
        sigs.div_child_str_rva.is_some(),
        sigs.button_icon_off.is_some(),
        sigs.button_icon_only_off.is_some() && sigs.button_fg_off.is_some(),
        sigs.select_new_rva.is_some()
            && sigs.select_options_rva.is_some()
            && sigs.div_child_select_rva.is_some(),
        supports_floating_modal(),
        sigs.div_id_rva.is_some() && sigs.stateful_into_any_rva.is_some(),
        sigs.mouse_down_vec_off.is_some()
            && sigs.raw_vec_grow_rva.is_some()
            && sigs.hitbox_is_hovered_rva.is_some(),
    );
    true
}

/// Returns `true` when GPUI primitives required to render a floating dimmed modal overlay are available.
pub fn supports_floating_modal() -> bool {
    let Some(s) = SYMBOLS.get() else {
        return false;
    };
    s.div_style_mut.is_some()
        && s.style.is_some()
        && s.div_interactivity.is_some()
        && s.interactivity_occlude_off.is_some()
}

// ---------------------------------------------------------------------------
// Phencord Settings Tabs (6 Vencord-style tabs) & UI sub-state
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tab {
    General = 0,
    Plugins = 1,
    Themes = 2,
    Updater = 3,
    Cloud = 4,
    Backup = 5,
}

impl Tab {
    pub const ALL: [Self; 6] = [
        Self::General,
        Self::Plugins,
        Self::Themes,
        Self::Updater,
        Self::Cloud,
        Self::Backup,
    ];

    pub const fn sidebar_label(self) -> &'static str {
        match self {
            Self::General => "Phencord",
            Self::Plugins => "Plugins",
            Self::Themes => "Themes",
            Self::Updater => "Updater",
            Self::Cloud => "Cloud",
            Self::Backup => "Backup & Restore",
        }
    }

    pub const fn header_title(self) -> &'static str {
        match self {
            Self::General => "Phencord Settings",
            Self::Plugins => "Plugins",
            Self::Themes => "Themes",
            Self::Updater => "Phencord Updater",
            Self::Cloud => "Phencord Cloud",
            Self::Backup => "Backup & Restore",
        }
    }

    pub const fn id(self) -> &'static str {
        match self {
            Self::General => "phencord-settings",
            Self::Plugins => "phencord-plugins",
            Self::Themes => "phencord-themes",
            Self::Updater => "phencord-updater",
            Self::Cloud => "phencord-cloud",
            Self::Backup => "phencord-backup",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PluginFilter {
    All,
    Enabled,
    Disabled,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ThemesSubTab {
    Local,
    Online,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum PluginModal {
    FakeNitro,
    PluginInfo(String),
    ThemeInfo(String),
}

#[cfg(target_os = "macos")]
const MODAL_OPEN_ANIM: Duration = Duration::from_millis(170);
#[cfg(target_os = "macos")]
const MODAL_CLOSE_ANIM: Duration = Duration::from_millis(130);

#[derive(Clone, Debug)]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
enum ModalState {
    Opening { modal: PluginModal, started: Instant },
    Open(PluginModal),
    Closing { modal: PluginModal, started: Instant },
}

impl ModalState {
    fn modal(&self) -> &PluginModal {
        match self {
            Self::Opening { modal, .. } | Self::Open(modal) | Self::Closing { modal, .. } => modal,
        }
    }

    fn is_closing(&self) -> bool {
        matches!(self, Self::Closing { .. })
    }

    /// Returns smooth eased animation progress in `0.0..=1.0` (`0` = hidden, `1` = fully open).
    fn progress(&self) -> f32 {
        match self {
            #[cfg(target_os = "macos")]
            Self::Opening { started, .. } => {
                let t = (started.elapsed().as_secs_f32() / MODAL_OPEN_ANIM.as_secs_f32())
                    .clamp(0.0, 1.0);
                // Cubic ease-out (snappy Vencord/Discord spring feel).
                1.0 - (1.0 - t).powi(3)
            }
            #[cfg(not(target_os = "macos"))]
            Self::Opening { .. } => 1.0,
            Self::Open(_) => 1.0,
            #[cfg(target_os = "macos")]
            Self::Closing { started, .. } => {
                let t = (started.elapsed().as_secs_f32() / MODAL_CLOSE_ANIM.as_secs_f32())
                    .clamp(0.0, 1.0);
                // Quadratic ease-in fade-out.
                (1.0 - t).powi(2)
            }
            #[cfg(not(target_os = "macos"))]
            Self::Closing { .. } => 0.0,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum OpenSelect {
    None,
    EmojiSize,
    StickerSize,
    WallpaperBlur,
    WallpaperDim,
    WallpaperOpacity,
    WallpaperFit,
    UpdateChannel,
}

static SELECTED_TAB: LazyLock<Mutex<Tab>> = LazyLock::new(|| Mutex::new(Tab::General));
static PLUGIN_FILTER: LazyLock<Mutex<PluginFilter>> =
    LazyLock::new(|| Mutex::new(PluginFilter::All));
static PLUGIN_TAG_FILTER: LazyLock<Mutex<String>> =
    LazyLock::new(|| Mutex::new("all".to_owned()));
static THEMES_SUBTAB: LazyLock<Mutex<ThemesSubTab>> =
    LazyLock::new(|| Mutex::new(ThemesSubTab::Local));
static OPEN_PLUGIN_MODAL: LazyLock<Mutex<Option<ModalState>>> =
    LazyLock::new(|| Mutex::new(None));
static MODAL_ANIM_GEN: AtomicU64 = AtomicU64::new(0);
static OPEN_SELECT: LazyLock<Mutex<OpenSelect>> = LazyLock::new(|| Mutex::new(OpenSelect::None));

#[cfg(target_os = "macos")]
fn spawn_modal_anim_ticker(gen: u64, duration: Duration, clear_on_done: bool) {
    std::thread::spawn(move || {
        let started = Instant::now();
        loop {
            std::thread::sleep(Duration::from_millis(12));
            if MODAL_ANIM_GEN.load(Ordering::Acquire) != gen {
                return;
            }
            let done = started.elapsed() >= duration;
            if done {
                let mut guard = OPEN_PLUGIN_MODAL
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                if clear_on_done {
                    if matches!(*guard, Some(ModalState::Closing { .. })) {
                        *guard = None;
                    }
                } else if let Some(ModalState::Opening { modal, .. }) = guard.clone() {
                    *guard = Some(ModalState::Open(modal));
                }
                drop(guard);
                native_input::schedule_ui_refresh();
                return;
            }
            native_input::schedule_ui_refresh();
        }
    });
}

fn open_modal(modal: PluginModal) {
    native_input::blur();
    *OPEN_SELECT
        .lock()
        .unwrap_or_else(PoisonError::into_inner) = OpenSelect::None;
    #[cfg(target_os = "macos")]
    {
        *OPEN_PLUGIN_MODAL
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(ModalState::Opening {
            modal,
            started: Instant::now(),
        });
        let gen = MODAL_ANIM_GEN.fetch_add(1, Ordering::AcqRel) + 1;
        spawn_modal_anim_ticker(gen, MODAL_OPEN_ANIM, false);
    }
    #[cfg(not(target_os = "macos"))]
    {
        MODAL_ANIM_GEN.fetch_add(1, Ordering::AcqRel);
        *OPEN_PLUGIN_MODAL
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(ModalState::Open(modal));
    }
}

pub fn selected_tab() -> Tab {
    *SELECTED_TAB
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
}

pub fn select_tab(tab: Tab) {
    native_input::blur();
    *OPEN_SELECT
        .lock()
        .unwrap_or_else(PoisonError::into_inner) = OpenSelect::None;
    let mut cur = SELECTED_TAB
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    if *cur != tab {
        *cur = tab;
        clear_notice();
    }
    drop(cur);
    if tab != Tab::Plugins {
        close_modal_immediate();
    }
}

pub fn has_active_modal() -> bool {
    OPEN_PLUGIN_MODAL
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .is_some()
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn has_open_modal() -> bool {
    matches!(
        *OPEN_PLUGIN_MODAL
            .lock()
            .unwrap_or_else(PoisonError::into_inner),
        Some(ModalState::Opening { .. } | ModalState::Open(_))
    )
}

pub fn close_modal() {
    native_input::blur();
    *OPEN_SELECT
        .lock()
        .unwrap_or_else(PoisonError::into_inner) = OpenSelect::None;
    #[cfg(target_os = "macos")]
    {
        let mut guard = OPEN_PLUGIN_MODAL
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let current_modal = match guard.as_ref() {
            Some(ModalState::Opening { modal, .. } | ModalState::Open(modal)) => {
                Some(modal.clone())
            }
            _ => None,
        };
        if let Some(modal) = current_modal {
            *guard = Some(ModalState::Closing {
                modal,
                started: Instant::now(),
            });
            drop(guard);
            let gen = MODAL_ANIM_GEN.fetch_add(1, Ordering::AcqRel) + 1;
            spawn_modal_anim_ticker(gen, MODAL_CLOSE_ANIM, true);
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        MODAL_ANIM_GEN.fetch_add(1, Ordering::AcqRel);
        *OPEN_PLUGIN_MODAL
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = None;
    }
}

pub fn close_modal_immediate() {
    native_input::blur();
    MODAL_ANIM_GEN.fetch_add(1, Ordering::AcqRel);
    *OPEN_PLUGIN_MODAL
        .lock()
        .unwrap_or_else(PoisonError::into_inner) = None;
    *OPEN_SELECT
        .lock()
        .unwrap_or_else(PoisonError::into_inner) = OpenSelect::None;
}

// ---------------------------------------------------------------------------
// In-Memory UI Config & Theme Metadata Caches + Serialized Config Mutations
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
struct CachedLocalTheme {
    fname: String,
    path: PathBuf,
    meta: ThemeMeta,
}

static CONFIG_LOCK: Mutex<()> = Mutex::new(());
static CACHED_CONFIG: LazyLock<RwLock<Option<Arc<PhencordConfig>>>> =
    LazyLock::new(|| RwLock::new(None));
static CACHED_LOCAL_THEMES: LazyLock<RwLock<Option<Arc<Vec<CachedLocalTheme>>>>> =
    LazyLock::new(|| RwLock::new(None));
static CONFIG_DIRTY: AtomicBool = AtomicBool::new(false);
static SAVE_DEBOUNCE_GEN: AtomicU64 = AtomicU64::new(0);
static SAVE_FLUSHER_ACTIVE: AtomicBool = AtomicBool::new(false);

/// Invalidates cached `PhencordConfig` and local `.theme.css` metadata snapshots so the
/// next GPUI render refreshes them once from disk (called by `apply_all_user_config`).
pub fn invalidate_ui_caches() {
    *CACHED_CONFIG
        .write()
        .unwrap_or_else(PoisonError::into_inner) = None;
    *CACHED_LOCAL_THEMES
        .write()
        .unwrap_or_else(PoisonError::into_inner) = None;
}

fn update_cached_config(cfg: &PhencordConfig) {
    *CACHED_CONFIG
        .write()
        .unwrap_or_else(PoisonError::into_inner) = Some(Arc::new(cfg.clone()));
}

fn cached_config(paths: &PhencordPaths) -> Arc<PhencordConfig> {
    if let Some(cfg) = CACHED_CONFIG
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .as_ref()
    {
        return Arc::clone(cfg);
    }
    let loaded = Arc::new(PhencordConfig::load_or_default(&paths.config_file).unwrap_or_default());
    *CACHED_CONFIG
        .write()
        .unwrap_or_else(PoisonError::into_inner) = Some(Arc::clone(&loaded));
    loaded
}

fn cached_local_themes(paths: &PhencordPaths) -> Arc<Vec<CachedLocalTheme>> {
    if let Some(list) = CACHED_LOCAL_THEMES
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .as_ref()
    {
        return Arc::clone(list);
    }
    let mut entries_list = Vec::new();
    if let Ok(entries) = fs::read_dir(&paths.themes_dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_file() {
                let fname = entry.file_name().to_string_lossy().into_owned();
                if fname.ends_with(".theme.css") {
                    let raw = fs::read_to_string(&path).unwrap_or_default();
                    let meta = parse_meta_header(&raw);
                    entries_list.push(CachedLocalTheme { fname, path, meta });
                }
            }
        }
    }
    entries_list.sort_by(|a, b| a.fname.cmp(&b.fname));
    let arc = Arc::new(entries_list);
    *CACHED_LOCAL_THEMES
        .write()
        .unwrap_or_else(PoisonError::into_inner) = Some(Arc::clone(&arc));
    arc
}

/// Flushes any pending debounced text-input edits to `config.json` immediately.
#[cfg_attr(test, allow(dead_code))]
pub fn flush_pending_config_save() {
    if !CONFIG_DIRTY.load(Ordering::Acquire) {
        return;
    }
    let Ok(paths) = PhencordPaths::resolve() else {
        return;
    };
    let _guard = CONFIG_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    if !CONFIG_DIRTY.swap(false, Ordering::AcqRel) {
        return;
    }
    let snapshot = CACHED_CONFIG
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .clone();
    if let Some(cfg) = snapshot {
        crate::mark_self_config_write();
        if let Err(e) = cfg.save(&paths.config_file) {
            log::error!("settings ui: failed to flush debounced config: {e}");
            CONFIG_DIRTY.store(true, Ordering::Release);
            return;
        }
        crate::mark_self_config_write();
    }
}

fn schedule_debounced_config_flush() {
    SAVE_DEBOUNCE_GEN.fetch_add(1, Ordering::AcqRel);
    if SAVE_FLUSHER_ACTIVE.swap(true, Ordering::AcqRel) {
        return;
    }
    let _ = std::thread::Builder::new()
        .name("phencord-cfg-flush".to_owned())
        .spawn(|| {
            loop {
                let seen = SAVE_DEBOUNCE_GEN.load(Ordering::Acquire);
                std::thread::sleep(Duration::from_millis(350));
                if SAVE_DEBOUNCE_GEN.load(Ordering::Acquire) == seen {
                    flush_pending_config_save();
                    SAVE_FLUSHER_ACTIVE.store(false, Ordering::Release);
                    // Re-check in case a keystroke raced right before clearing `SAVE_FLUSHER_ACTIVE`.
                    if SAVE_DEBOUNCE_GEN.load(Ordering::Acquire) != seen
                        && !SAVE_FLUSHER_ACTIVE.swap(true, Ordering::AcqRel)
                    {
                        continue;
                    }
                    break;
                }
            }
        });
}

fn mutate_config_lightweight(
    immediate: bool,
    mutate: impl FnOnce(&mut PhencordConfig),
) -> Option<PhencordConfig> {
    let paths = PhencordPaths::resolve().ok()?;
    let _guard = CONFIG_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    let mut cfg = if let Some(cached) = CACHED_CONFIG
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .as_ref()
    {
        (**cached).clone()
    } else {
        PhencordConfig::load_or_default(&paths.config_file).unwrap_or_default()
    };
    mutate(&mut cfg);
    update_cached_config(&cfg);
    if immediate {
        CONFIG_DIRTY.store(false, Ordering::Release);
        crate::mark_self_config_write();
        if let Err(e) = cfg.save(&paths.config_file) {
            log::error!("settings ui: failed to save config: {e}");
            set_notice(format!("Failed to save config: {e}"));
        } else {
            crate::mark_self_config_write();
        }
    } else {
        CONFIG_DIRTY.store(true, Ordering::Release);
        schedule_debounced_config_flush();
    }
    Some(cfg)
}

/// Persists live edits from `native_input` cleanly in memory with debounced disk writes,
/// avoiding heavy `PluginRuntime`/`backdrop`/theme-file reloads on every single keystroke.
#[cfg_attr(test, allow(dead_code))]
pub fn on_native_input_changed(field: InputField, value: &str, submitted: bool) {
    match field {
        InputField::PluginSearch => {
            // Query is kept strictly in `native_input` RAM (zero disk writes, zero reloads).
        }
        InputField::FakeNitroHyperlinkText => {
            if let Some(cfg) = mutate_config_lightweight(submitted, |cfg| {
                cfg.fake_nitro.hyperlink_text = value.to_owned();
            }) {
                crate::fakenitro::apply_config(&cfg.fake_nitro);
            }
        }
        InputField::CloudBackendUrl => {
            let _ = mutate_config_lightweight(submitted, |cfg| {
                cfg.cloud.backend_url = value.trim().to_owned();
            });
        }
        InputField::OnlineThemeUrl => {
            let lines: Vec<String> = value
                .lines()
                .map(|l| l.trim().to_owned())
                .filter(|l| !l.is_empty())
                .collect();
            let _ = mutate_config_lightweight(submitted, |cfg| cfg.online_themes = lines);
        }
        InputField::PluginSettingText => {
            if let Some((plugin_id, key)) = native_input::active_plugin_setting() {
                let json_val = if let Some(spec) = crate::plugins::find_spec(&plugin_id) {
                    if let Some(def) = spec.settings.iter().find(|s| s.key == key) {
                        match def.kind {
                            crate::plugins::api::SettingKind::Number { min, max, .. } => {
                                if let Ok(num) = value.trim().parse::<f64>() {
                                    if num.is_finite() {
                                        serde_json::json!(num.clamp(min, max))
                                    } else {
                                        return;
                                    }
                                } else {
                                    return;
                                }
                            }
                            _ => serde_json::Value::String(value.to_owned()),
                        }
                    } else {
                        serde_json::Value::String(value.to_owned())
                    }
                } else {
                    serde_json::Value::String(value.to_owned())
                };
                if let Some(cfg) = mutate_config_lightweight(submitted, |cfg| {
                    cfg.set_plugin_setting(&plugin_id, &key, json_val);
                }) {
                    crate::plugins::apply_config(&cfg);
                    crate::theme_hook::notify_config_changed(
                        cfg.backdrop.enabled,
                        cfg.backdrop.surface_opacity,
                    );
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Hardened HTTP Client, SSRF URL Validator & Backup Bundle Format
// ---------------------------------------------------------------------------

const MAX_HTTP_BODY_BYTES: u64 = 2 * 1024 * 1024;

fn is_forbidden_ipv4(ip: Ipv4Addr) -> bool {
    let oct = ip.octets();
    let is_cgnat = oct[0] == 100 && (oct[1] & 0xc0) == 64;
    ip.is_loopback()
        || ip.is_private()
        || ip.is_link_local()
        || ip.is_unspecified()
        || ip.is_broadcast()
        || ip.is_multicast()
        || is_cgnat
}

fn is_forbidden_ipv6(ip: Ipv6Addr) -> bool {
    if let Some(v4) = ip.to_ipv4_mapped() {
        return is_forbidden_ipv4(v4);
    }
    let seg = ip.segments();
    let is_unique_local = (seg[0] & 0xfe00) == 0xfc00;
    let is_link_local = (seg[0] & 0xffc0) == 0xfe80;
    ip.is_loopback() || ip.is_unspecified() || ip.is_multicast() || is_unique_local || is_link_local
}

/// Validates that `url` is strictly `https://` and does not target loopback, link-local,
/// RFC1918 private, or local host literals.
fn validate_public_https_url(url: &str) -> Result<(), &'static str> {
    if url.is_empty() || url.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err("URL must be a valid https:// address");
    }
    let Some(rest) = url.strip_prefix("https://") else {
        return Err("URL must use https://");
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    if authority.is_empty() || authority.contains('@') {
        return Err("URL authority is invalid");
    }
    if let Some(after_bracket) = authority.strip_prefix('[') {
        let Some(end) = after_bracket.find(']') else {
            return Err("invalid IPv6 literal");
        };
        let host = &after_bracket[..end];
        let trailing = &after_bracket[end + 1..];
        if !trailing.is_empty()
            && !trailing
                .strip_prefix(':')
                .is_some_and(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
        {
            return Err("invalid port in URL");
        }
        let ip: Ipv6Addr = host.parse().map_err(|_| "invalid IPv6 address")?;
        if is_forbidden_ipv6(ip) {
            return Err("private or loopback IPv6 addresses are not allowed");
        }
        return Ok(());
    }

    let (host_raw, port_opt) = match authority.split_once(':') {
        Some((h, p)) => (h, Some(p)),
        None => (authority, None),
    };
    if let Some(p) = port_opt {
        if p.is_empty() || !p.bytes().all(|b| b.is_ascii_digit()) {
            return Err("invalid port in URL");
        }
    }
    let host = host_raw.trim_end_matches('.').to_ascii_lowercase();
    if host.is_empty()
        || host == "localhost"
        || host.ends_with(".localhost")
        || host.ends_with(".local")
        || host.ends_with(".internal")
    {
        return Err("localhost and local hosts are not allowed");
    }
    if let Ok(ip) = host.parse::<Ipv4Addr>() {
        if is_forbidden_ipv4(ip) {
            return Err("private, loopback, or link-local IP addresses are not allowed");
        }
        return Ok(());
    }
    // Reject obfuscated numeric/octal/hex IPv4 host forms (e.g. `2130706433`, `0x7f000001`, `0177.0.0.1`).
    if host.split('.').all(|part| {
        !part.is_empty()
            && (part.bytes().all(|b| b.is_ascii_digit())
                || part
                    .strip_prefix("0x")
                    .is_some_and(|h| !h.is_empty() && h.bytes().all(|b| b.is_ascii_hexdigit())))
    }) {
        return Err("numeric host literals are not allowed");
    }
    Ok(())
}

fn hardened_http_agent() -> ureq::Agent {
    ureq::AgentBuilder::new()
        .timeout(Duration::from_secs(10))
        .redirects(0)
        .build()
}

fn read_response_capped(resp: ureq::Response, max_bytes: u64) -> Result<String, String> {
    let mut buf = Vec::new();
    resp.into_reader()
        .take(max_bytes.saturating_add(1))
        .read_to_end(&mut buf)
        .map_err(|e| e.to_string())?;
    if buf.len() as u64 > max_bytes {
        return Err(format!(
            "response exceeds {} MiB limit",
            max_bytes / (1024 * 1024)
        ));
    }
    String::from_utf8(buf).map_err(|e| format!("response is not valid UTF-8: {e}"))
}

fn sanitize_online_theme_filename(url: &str, idx: usize) -> String {
    let raw_seg = url
        .split(['?', '#'])
        .next()
        .unwrap_or("")
        .rsplit('/')
        .next()
        .unwrap_or("");
    let cleaned: String = raw_seg
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let trimmed = cleaned.trim_start_matches('.');
    if trimmed.is_empty() || trimmed == "theme.css" {
        format!("online-{idx}.theme.css")
    } else if trimmed.ends_with(".theme.css") {
        trimmed.to_owned()
    } else {
        format!("{trimmed}.theme.css")
    }
}

fn sanitize_dialog_filename(default_name: &str) -> String {
    let cleaned: String = default_name
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
        .collect();
    let trimmed = cleaned.trim_start_matches('.');
    if trimmed.is_empty() {
        "phencord-settings.json".to_owned()
    } else {
        trimmed.to_owned()
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct SettingsBundle {
    version: String,
    exported_at_unix: u64,
    config: PhencordConfig,
    #[serde(default)]
    quickcss: String,
}

fn build_settings_bundle(paths: &PhencordPaths) -> SettingsBundle {
    flush_pending_config_save();
    let config = (*cached_config(paths)).clone();
    let quickcss = fs::read_to_string(paths.root.join("quickcss.css")).unwrap_or_default();
    let exported_at_unix = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    SettingsBundle {
        version: CURRENT_VERSION.to_owned(),
        exported_at_unix,
        config,
        quickcss,
    }
}

fn sanitize_imported_config(
    paths: &PhencordPaths,
    local: &PhencordConfig,
    mut imported: PhencordConfig,
) -> PhencordConfig {
    // Preserve local-only security-critical settings so untrusted imports/cloud payloads
    // cannot hijack the updater repository, cloud sync endpoint, or safe mode.
    imported.updates.github_repo = local.updates.github_repo.clone();
    imported.cloud.backend_url = local.cloud.backend_url.clone();
    imported.safe_mode = local.safe_mode;

    // Require `backdrop.image` to stay strictly contained inside Phencord's root directory.
    if let Some(ref img) = imported.backdrop.image {
        let trimmed = img.trim();
        if trimmed.is_empty() || paths.resolve_contained(trimmed).is_none() {
            imported.backdrop.image = None;
            imported.backdrop.enabled = false;
        } else {
            imported.backdrop.image = Some(trimmed.to_owned());
        }
    }
    imported
}

fn apply_settings_json(paths: &PhencordPaths, raw: &str) -> Result<(), String> {
    let parsed_bundle = serde_json::from_str::<SettingsBundle>(raw).ok();
    let (imported_cfg, imported_quickcss) = match parsed_bundle {
        Some(bundle) => (bundle.config, Some(bundle.quickcss)),
        None => (
            serde_json::from_str::<PhencordConfig>(raw).map_err(|e| e.to_string())?,
            None,
        ),
    };

    {
        let _guard = CONFIG_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
        let local = PhencordConfig::load_or_default(&paths.config_file).unwrap_or_default();
        let sanitized = sanitize_imported_config(paths, &local, imported_cfg);
        CONFIG_DIRTY.store(false, Ordering::Release);
        crate::mark_self_config_write();
        sanitized
            .save(&paths.config_file)
            .map_err(|e| e.to_string())?;
        crate::mark_self_config_write();
        if let Some(qcss) = imported_quickcss {
            let _ = fs::write(paths.root.join("quickcss.css"), qcss);
        }
        update_cached_config(&sanitized);
    }

    #[cfg(not(test))]
    crate::apply_all_user_config(paths);
    #[cfg(test)]
    invalidate_ui_caches();
    Ok(())
}

// ---------------------------------------------------------------------------
// Native OS File Pickers & Relaunch Helpers
// ---------------------------------------------------------------------------

fn native_save_json_dialog(default_name: &str) -> Option<PathBuf> {
    let safe_name = sanitize_dialog_filename(default_name);
    #[cfg(target_os = "macos")]
    {
        let script = format!(
            "POSIX path of (choose file name with prompt \"Export Phencord Settings\" default name \"{safe_name}\")"
        );
        let out = Command::new("osascript")
            .args(["-e", &script])
            .output()
            .ok()?;
        if !out.status.success() {
            return None;
        }
        let s = String::from_utf8_lossy(&out.stdout).trim().to_owned();
        (!s.is_empty()).then(|| PathBuf::from(s))
    }
    #[cfg(target_os = "windows")]
    {
        let ps = format!(
            "Add-Type -AssemblyName System.Windows.Forms; $d = New-Object System.Windows.Forms.SaveFileDialog; $d.Filter = 'JSON (*.json)|*.json'; $d.FileName = '{safe_name}'; if ($d.ShowDialog() -eq 'OK') {{ Write-Output $d.FileName }}"
        );
        let out = Command::new("powershell")
            .args(["-NoProfile", "-Command", &ps])
            .output()
            .ok()?;
        let s = String::from_utf8_lossy(&out.stdout).trim().to_owned();
        (!s.is_empty()).then(|| PathBuf::from(s))
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let out = Command::new("zenity")
            .args([
                "--file-selection",
                "--save",
                "--confirm-overwrite",
                &format!("--filename={safe_name}"),
            ])
            .output()
            .ok()?;
        if !out.status.success() {
            return None;
        }
        let s = String::from_utf8_lossy(&out.stdout).trim().to_owned();
        (!s.is_empty()).then(|| PathBuf::from(s))
    }
}

fn native_open_json_dialog() -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        let script = "POSIX path of (choose file with prompt \"Import Phencord Settings\" of type {\"public.json\"})";
        let out = Command::new("osascript")
            .args(["-e", script])
            .output()
            .ok()?;
        if !out.status.success() {
            return None;
        }
        let s = String::from_utf8_lossy(&out.stdout).trim().to_owned();
        (!s.is_empty()).then(|| PathBuf::from(s))
    }
    #[cfg(target_os = "windows")]
    {
        let ps = "Add-Type -AssemblyName System.Windows.Forms; $d = New-Object System.Windows.Forms.OpenFileDialog; $d.Filter = 'JSON (*.json)|*.json'; if ($d.ShowDialog() -eq 'OK') { Write-Output $d.FileName }";
        let out = Command::new("powershell")
            .args(["-NoProfile", "-Command", ps])
            .output()
            .ok()?;
        let s = String::from_utf8_lossy(&out.stdout).trim().to_owned();
        (!s.is_empty()).then(|| PathBuf::from(s))
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let out = Command::new("zenity")
            .args(["--file-selection", "--file-filter=*.json"])
            .output()
            .ok()?;
        if !out.status.success() {
            return None;
        }
        let s = String::from_utf8_lossy(&out.stdout).trim().to_owned();
        (!s.is_empty()).then(|| PathBuf::from(s))
    }
}

fn native_open_image_dialog() -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        let script = "POSIX path of (choose file with prompt \"Choose Background Wallpaper\" of type {\"public.image\"})";
        let out = Command::new("osascript")
            .args(["-e", script])
            .output()
            .ok()?;
        if !out.status.success() {
            return None;
        }
        let s = String::from_utf8_lossy(&out.stdout).trim().to_owned();
        (!s.is_empty()).then(|| PathBuf::from(s))
    }
    #[cfg(target_os = "windows")]
    {
        let ps = "Add-Type -AssemblyName System.Windows.Forms; $d = New-Object System.Windows.Forms.OpenFileDialog; $d.Filter = 'Images (*.png;*.jpg;*.jpeg;*.webp)|*.png;*.jpg;*.jpeg;*.webp'; if ($d.ShowDialog() -eq 'OK') { Write-Output $d.FileName }";
        let out = Command::new("powershell")
            .args(["-NoProfile", "-Command", ps])
            .output()
            .ok()?;
        let s = String::from_utf8_lossy(&out.stdout).trim().to_owned();
        (!s.is_empty()).then(|| PathBuf::from(s))
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let out = Command::new("zenity")
            .args(["--file-selection", "--file-filter=*.png *.jpg *.jpeg *.webp"])
            .output()
            .ok()?;
        if !out.status.success() {
            return None;
        }
        let s = String::from_utf8_lossy(&out.stdout).trim().to_owned();
        (!s.is_empty()).then(|| PathBuf::from(s))
    }
}

fn relaunch_discord() {
    #[cfg(target_os = "macos")]
    {
        let app_path = std::env::current_exe()
            .ok()
            .and_then(|p| {
                p.ancestors()
                    .find(|a| a.extension().and_then(|e| e.to_str()) == Some("app"))
                    .map(std::path::Path::to_path_buf)
            })
            .unwrap_or_else(|| PathBuf::from("/Applications/Discord Development.app"));
        let _ = Command::new("/bin/sh")
            .args([
                "-c",
                "sleep 0.7 && open -n \"$1\"",
                "phencord-relaunch",
                &app_path.to_string_lossy(),
            ])
            .spawn();
        std::process::exit(0);
    }
    #[cfg(not(target_os = "macos"))]
    {
        if let Ok(exe) = std::env::current_exe() {
            let clean = phencord_common::windows_shell::strip_verbatim_prefix(&exe);
            let _ = Command::new(clean).spawn();
            std::process::exit(0);
        }
    }
}

// ---------------------------------------------------------------------------
// Action Registry (pinned RcBox<u64>, deduplicated per Action -> zero leak)
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Action {
    Noop,
    // Switches
    ToggleCustomCss,
    ToggleBackdrop,
    ToggleBlockAnalytics,
    ToggleSafeMode,
    ToggleAutoUpdate,
    ToggleNotifyOnUpdate,
    ToggleCloudEnabled,
    ToggleCloudSync,
    ToggleFakeNitro,
    ToggleFakeNitroEmoji,
    ToggleFakeNitroTransformEmojis,
    ToggleFakeNitroSticker,
    ToggleFakeNitroTransformStickers,
    ToggleFakeNitroCompound,
    ToggleFakeNitroStream,
    ToggleFakeNitroThemes,
    ToggleFakeNitroHyperlinks,
    ToggleFakeNitroDisableEmbedCheck,
    TogglePlugin(String),
    TogglePluginSettingBool(String, String),
    ToggleTheme(String),
    // Navigation / filters / selects / native inputs / plugin modal
    SetThemesSubTab(u8),
    OpenFakeNitroSettings,
    OpenPluginInfo(String),
    OpenThemeInfo(String),
    ClosePluginModal,
    ToggleFavoritePlugin(String),
    PluginWebsite,
    PluginSource,
    DismissNotice,
    ToggleSelect(u8),
    FocusInput(InputField),
    FocusPluginSettingText(String, String),
    SelectPluginFilter,
    SelectPluginTag,
    SelectPluginSetting(String, String),
    SelectCloudSyncDirection,
    SelectFakeNitroEmojiSize,
    SelectFakeNitroStickerSize,
    SelectWallpaperBlur,
    SelectWallpaperDim,
    SelectWallpaperOpacity,
    SelectWallpaperFit,
    SelectUpdateChannel,
    SetUpdateChannel(u8),
    SetFakeNitroEmojiSize(u32),
    SetFakeNitroStickerSize(u32),
    ResetFakeNitroDefaults,
    ResetPluginSettings(String),
    // Native Wallpaper controls
    ChooseWallpaperImage,
    ClearWallpaperImage,
    SetWallpaperBlur(u16),
    SetWallpaperDim(u16),
    SetWallpaperOpacity(u16),
    SetWallpaperFit(u8),
    // Quick Actions & buttons
    EditQuickCss,
    OpenSettingsDir,
    OpenPluginsDir,
    OpenThemesDir,
    OpenBackgroundsDir,
    OpenLogFile,
    RelaunchDiscord,
    ReloadAll,
    TestNotification,
    CheckUpdates,
    InstallUpdate,
    SyncOnlineThemes,
    CloudReauthorise,
    CloudUpload,
    CloudDownload,
    CloudReset,
    ExportSettings,
    ImportSettings,
}

struct ActionTable {
    by_action: HashMap<Action, (u64, usize, usize)>,
    by_id: HashMap<u64, Action>,
}

static NEXT_ACTION_ID: AtomicU64 = AtomicU64::new(1);
static ACTIONS: LazyLock<Mutex<ActionTable>> = LazyLock::new(|| {
    Mutex::new(ActionTable {
        by_action: HashMap::new(),
        by_id: HashMap::new(),
    })
});

fn ensure_action_entry(action: Action) -> (usize, usize) {
    let mut table = ACTIONS.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(&(_, rc_addr, box_addr)) = table.by_action.get(&action) {
        return (rc_addr, box_addr);
    }
    let id = NEXT_ACTION_ID.fetch_add(1, Ordering::Relaxed);
    let rc_ptr = Box::into_raw(Box::new(RcInner {
        strong: usize::MAX / 4,
        weak: usize::MAX / 4,
        action_id: id,
    }));
    let box_ptr = Box::into_raw(Box::new(id));
    table
        .by_action
        .insert(action.clone(), (id, rc_ptr as usize, box_ptr as usize));
    table.by_id.insert(id, action);
    (rc_ptr as usize, box_ptr as usize)
}

fn rc_for_action(action: Action) -> *mut RcInner {
    ensure_action_entry(action).0 as *mut RcInner
}

fn box_ptr_for_action(action: Action) -> *const u64 {
    ensure_action_entry(action).1 as *const u64
}

fn lookup_action(id: u64) -> Option<Action> {
    ACTIONS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .by_id
        .get(&id)
        .cloned()
}

fn open_path_or_url(target: &str) {
    #[cfg(target_os = "macos")]
    let _ = Command::new("open").args(["--", target]).spawn();
    #[cfg(target_os = "windows")]
    {
        if target.starts_with("https://") || target.starts_with("http://") {
            let _ = Command::new("rundll32.exe")
                .args(["url.dll,FileProtocolHandler", target])
                .spawn();
        } else {
            let _ = Command::new("explorer.exe").arg(target).spawn();
        }
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    let _ = Command::new("xdg-open").args(["--", target]).spawn();
}

fn mutate_config_and_reload(mutate: impl FnOnce(&mut PhencordConfig)) {
    let Ok(paths) = PhencordPaths::resolve() else {
        return;
    };
    let saved = {
        let _guard = CONFIG_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
        let was_dirty = CONFIG_DIRTY.swap(false, Ordering::AcqRel);
        let mut cfg = if was_dirty {
            CACHED_CONFIG
                .read()
                .unwrap_or_else(PoisonError::into_inner)
                .as_ref()
                .map(|c| (**c).clone())
                .unwrap_or_else(|| {
                    PhencordConfig::load_or_default(&paths.config_file).unwrap_or_default()
                })
        } else {
            PhencordConfig::load_or_default(&paths.config_file).unwrap_or_default()
        };
        mutate(&mut cfg);
        crate::mark_self_config_write();
        if let Err(e) = cfg.save(&paths.config_file) {
            log::error!("settings ui: failed to save config: {e}");
            set_notice(format!("Failed to save config: {e}"));
            return;
        }
        crate::mark_self_config_write();
        update_cached_config(&cfg);
        true
    };
    if saved {
        crate::apply_all_user_config(&paths);
    }
}

unsafe extern "C" fn switch_callback(
    self_ptr: *const u64,
    checked: u8,
    window: *mut c_void,
    app: *mut c_void,
) {
    if self_ptr.is_null() {
        return;
    }
    let _ = std::panic::catch_unwind(|| {
        let id = unsafe { *self_ptr };
        let on = checked != 0;
        let Some(action) = lookup_action(id) else {
            return;
        };
        native_input::blur();
        match action {
            Action::ToggleCustomCss => {
                mutate_config_and_reload(|cfg| cfg.custom_css_enabled = on);
            }
            Action::ToggleBackdrop => {
                mutate_config_and_reload(|cfg| cfg.backdrop.enabled = on);
            }
            Action::ToggleBlockAnalytics => {
                mutate_config_and_reload(|cfg| {
                    cfg.plugins.insert("no-telemetry".to_owned(), on);
                    cfg.plugins.insert("_core/noTrack".to_owned(), on);
                });
            }
            Action::ToggleSafeMode => {
                mutate_config_and_reload(|cfg| cfg.safe_mode = on);
            }
            Action::ToggleAutoUpdate => {
                mutate_config_and_reload(|cfg| cfg.updates.auto_check = on);
            }
            Action::ToggleNotifyOnUpdate => {
                mutate_config_and_reload(|cfg| cfg.updates.notify_on_update = on);
            }
            Action::ToggleCloudEnabled => {
                mutate_config_and_reload(|cfg| cfg.cloud.enabled = on);
            }
            Action::ToggleCloudSync => {
                mutate_config_and_reload(|cfg| cfg.cloud.sync_enabled = on);
            }
            Action::ToggleFakeNitro => {
                mutate_config_and_reload(|cfg| cfg.fake_nitro.enabled = on);
            }
            Action::ToggleFakeNitroEmoji => {
                mutate_config_and_reload(|cfg| cfg.fake_nitro.enable_emoji_bypass = on);
            }
            Action::ToggleFakeNitroTransformEmojis => {
                mutate_config_and_reload(|cfg| cfg.fake_nitro.transform_emojis = on);
            }
            Action::ToggleFakeNitroSticker => {
                mutate_config_and_reload(|cfg| cfg.fake_nitro.enable_sticker_bypass = on);
            }
            Action::ToggleFakeNitroTransformStickers => {
                mutate_config_and_reload(|cfg| cfg.fake_nitro.transform_stickers = on);
            }
            Action::ToggleFakeNitroCompound => {
                mutate_config_and_reload(|cfg| cfg.fake_nitro.transform_compound_sentence = on);
            }
            Action::ToggleFakeNitroStream => {
                mutate_config_and_reload(|cfg| cfg.fake_nitro.enable_stream_quality_bypass = on);
            }
            Action::ToggleFakeNitroThemes => {
                mutate_config_and_reload(|cfg| cfg.fake_nitro.enable_client_themes = on);
            }
            Action::ToggleFakeNitroHyperlinks => {
                mutate_config_and_reload(|cfg| cfg.fake_nitro.use_hyperlinks = on);
            }
            Action::ToggleFakeNitroDisableEmbedCheck => {
                mutate_config_and_reload(|cfg| cfg.fake_nitro.disable_embed_permission_check = on);
            }
            Action::TogglePlugin(plugin_id) => {
                mutate_config_and_reload(|cfg| {
                    cfg.plugins.insert(plugin_id.clone(), on);
                });
            }
            Action::TogglePluginSettingBool(plugin_id, key) => {
                mutate_config_and_reload(|cfg| {
                    cfg.set_plugin_setting(&plugin_id, &key, serde_json::Value::Bool(on));
                });
            }
            Action::ToggleTheme(file) => {
                mutate_config_and_reload(|cfg| {
                    cfg.active_theme = if on { Some(file.clone()) } else { None };
                });
            }
            _ => {}
        }
    });
    crate::settings::notify_app(app);
    crate::settings::refresh_window(window);
}

unsafe extern "C" fn backdrop_mouse_down(
    _self_ptr: *const c_void,
    _event: *const c_void,
    phase: u8,
    hitbox: *const c_void,
    window: *mut c_void,
    app: *mut c_void,
) {
    if phase == 0 || hitbox.is_null() || window.is_null() {
        return;
    }
    let _ = std::panic::catch_unwind(|| {
        let Some(sym) = SYMBOLS.get() else {
            return;
        };
        let Some(is_hovered) = sym.hitbox_is_hovered else {
            return;
        };
        if unsafe { is_hovered(hitbox, window) } == 0 {
            return;
        }
        close_modal();
        crate::settings::notify_app(app);
        crate::settings::refresh_window(window);
    });
}

unsafe extern "C" fn restart_mouse_down(
    _self_ptr: *const c_void,
    _event: *const c_void,
    phase: u8,
    hitbox: *const c_void,
    window: *mut c_void,
    _app: *mut c_void,
) {
    if phase == 0 || hitbox.is_null() || window.is_null() {
        return;
    }
    let _ = std::panic::catch_unwind(|| {
        let Some(sym) = SYMBOLS.get() else {
            return;
        };
        let Some(is_hovered) = sym.hitbox_is_hovered else {
            return;
        };
        if unsafe { is_hovered(hitbox, window) } == 0 {
            return;
        }
        relaunch_discord();
    });
}

unsafe extern "C" fn action_mouse_down(
    self_ptr: *const u64,
    _event: *const c_void,
    phase: u8,
    hitbox: *const c_void,
    window: *mut c_void,
    app: *mut c_void,
) {
    if phase == 0 || self_ptr.is_null() || hitbox.is_null() || window.is_null() {
        return;
    }
    let _ = std::panic::catch_unwind(|| {
        let Some(sym) = SYMBOLS.get() else {
            return;
        };
        let Some(is_hovered) = sym.hitbox_is_hovered else {
            return;
        };
        if unsafe { is_hovered(hitbox, window) } == 0 {
            return;
        }
        let id = unsafe { *self_ptr };
        let Some(action) = lookup_action(id) else {
            return;
        };
        dispatch_action(action, window, app);
    });
}

unsafe extern "C" fn select_callback(
    self_ptr: *const u64,
    value: *const SharedString,
    window: *mut c_void,
    app: *mut c_void,
) {
    if self_ptr.is_null() {
        return;
    }
    let _ = std::panic::catch_unwind(|| {
        let id = unsafe { *self_ptr };
        let Some(action) = lookup_action(id) else {
            return;
        };
        let Some(val) = (unsafe { shared_string_to_str(value) }) else {
            return;
        };
        native_input::blur();
        match action {
            Action::SelectPluginFilter => {
                let next = match val {
                    "enabled" => PluginFilter::Enabled,
                    "disabled" => PluginFilter::Disabled,
                    _ => PluginFilter::All,
                };
                *PLUGIN_FILTER
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner) = next;
            }
            Action::SelectPluginTag => {
                *PLUGIN_TAG_FILTER
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner) = val.to_owned();
            }
            Action::SelectPluginSetting(plugin_id, key) => {
                let json_val = if let Some(spec) = crate::plugins::find_spec(&plugin_id) {
                    if let Some(def) = spec.settings.iter().find(|s| s.key == key) {
                        match def.kind {
                            crate::plugins::api::SettingKind::Number { min, max, .. } => val
                                .parse::<f64>()
                                .ok()
                                .filter(|n| n.is_finite())
                                .map(|n| serde_json::json!(n.clamp(min, max)))
                                .unwrap_or_else(|| serde_json::Value::String(val.to_owned())),
                            _ => serde_json::Value::String(val.to_owned()),
                        }
                    } else {
                        serde_json::Value::String(val.to_owned())
                    }
                } else {
                    serde_json::Value::String(val.to_owned())
                };
                mutate_config_and_reload(|cfg| {
                    cfg.set_plugin_setting(&plugin_id, &key, json_val);
                });
            }
            Action::SelectCloudSyncDirection => {
                let dir = match val {
                    "push" | "pull" | "both" => val.to_owned(),
                    _ => "both".to_owned(),
                };
                mutate_config_and_reload(|cfg| cfg.cloud.sync_direction = dir);
            }
            Action::SelectFakeNitroEmojiSize => {
                if let Ok(sz) = val.parse::<u32>() {
                    mutate_config_and_reload(|cfg| cfg.fake_nitro.emoji_size = sz);
                }
            }
            Action::SelectFakeNitroStickerSize => {
                if let Ok(sz) = val.parse::<u32>() {
                    mutate_config_and_reload(|cfg| cfg.fake_nitro.sticker_size = sz);
                }
            }
            Action::SelectWallpaperBlur => {
                if let Ok(px) = val.parse::<u16>() {
                    mutate_config_and_reload(|cfg| cfg.backdrop.blur = f32::from(px));
                }
            }
            Action::SelectWallpaperDim => {
                if let Ok(pct) = val.parse::<u16>() {
                    mutate_config_and_reload(|cfg| cfg.backdrop.dim = f32::from(pct) / 100.0);
                }
            }
            Action::SelectWallpaperOpacity => {
                if let Ok(pct) = val.parse::<u16>() {
                    mutate_config_and_reload(|cfg| {
                        cfg.backdrop.surface_opacity = f32::from(pct) / 100.0
                    });
                }
            }
            Action::SelectWallpaperFit => {
                let fit = match val {
                    "contain" => BackdropFit::Contain,
                    "stretch" => BackdropFit::Stretch,
                    _ => BackdropFit::Cover,
                };
                mutate_config_and_reload(|cfg| cfg.backdrop.fit = fit);
            }
            Action::SelectUpdateChannel => {
                let ch = UpdateChannel::parse(val);
                mutate_config_and_reload(|cfg| {
                    cfg.updates.channel = ch.as_str().to_owned();
                    cfg.updates.dismissed_version = None;
                });
                if let Ok(paths) = PhencordPaths::resolve() {
                    spawn_update_check(&paths);
                } else {
                    set_notice(format!("Release channel switched to {}.", ch.label()));
                }
            }
            _ => {}
        }
    });
    crate::settings::notify_app(app);
    crate::settings::refresh_window(window);
}

unsafe extern "C" fn button_callback(
    self_ptr: *const u64,
    _event: *const c_void,
    window: *mut c_void,
    app: *mut c_void,
) {
    if self_ptr.is_null() {
        return;
    }
    let _ = std::panic::catch_unwind(|| {
        let id = unsafe { *self_ptr };
        let Some(action) = lookup_action(id) else {
            return;
        };
        dispatch_action(action, window, app);
    });
}

fn spawn_update_check(paths: &PhencordPaths) {
    let cfg = cached_config(paths);
    let repo = cfg.updates.github_repo.clone();
    let channel = UpdateChannel::parse(&cfg.updates.channel);
    let dismissed = cfg.updates.dismissed_version.clone();
    set_notice(format!(
        "Checking GitHub {} releases for updates...",
        channel.label()
    ));
    std::thread::spawn(move || {
        let degraded: Vec<String> = health::snapshot()
            .subsystems
            .into_iter()
            .filter(|(_, s)| s.state == health::HookState::Failed)
            .map(|(k, _)| k)
            .collect();
        let banner = match check_release(&repo, channel) {
            Ok(rel) => compute_banner(
                CURRENT_VERSION,
                Some(&rel),
                degraded,
                dismissed.as_deref(),
                None,
            ),
            Err(e) => compute_banner(
                CURRENT_VERSION,
                None,
                degraded,
                dismissed.as_deref(),
                Some(e.to_string()),
            ),
        };
        let msg = banner
            .message
            .clone()
            .or_else(|| banner.last_error.clone())
            .unwrap_or_else(|| format!("Up to Date! (v{CURRENT_VERSION} · {})", channel.label()));
        let show_toast = banner.kind != UpdateKind::UpToDate;
        let title = banner
            .title
            .clone()
            .unwrap_or_else(|| "Phencord Updater".to_owned());
        set_banner(banner);
        set_notice(msg.clone());
        if show_toast {
            phencord_backdrop::toast::show_update_toast(&title, &msg);
        }
        native_input::schedule_ui_refresh();
    });
}

fn dispatch_action(action: Action, window: *mut c_void, app: *mut c_void) {
    let Ok(paths) = PhencordPaths::resolve() else {
        return;
    };
    if !matches!(
        action,
        Action::FocusInput(_) | Action::FocusPluginSettingText(_, _)
    ) {
        native_input::blur();
    }
    match action {
            Action::SetThemesSubTab(idx) => {
                let next = if idx == 1 {
                    ThemesSubTab::Online
                } else {
                    ThemesSubTab::Local
                };
                *THEMES_SUBTAB
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner) = next;
                *OPEN_SELECT
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner) = OpenSelect::None;
            }
            Action::OpenFakeNitroSettings => {
                open_modal(PluginModal::FakeNitro);
            }
            Action::OpenPluginInfo(plugin_id) => {
                open_modal(PluginModal::PluginInfo(plugin_id));
            }
            Action::OpenThemeInfo(fname) => {
                open_modal(PluginModal::ThemeInfo(fname));
            }
            Action::ClosePluginModal => {
                close_modal();
            }
            Action::ToggleFavoritePlugin(plugin_id) => {
                mutate_config_and_reload(|cfg| {
                    if let Some(pos) = cfg.favorite_plugins.iter().position(|id| id == &plugin_id) {
                        cfg.favorite_plugins.remove(pos);
                    } else {
                        cfg.favorite_plugins.push(plugin_id.clone());
                    }
                });
            }
            Action::PluginWebsite => {
                open_path_or_url("https://github.com/aerosstube/phencord");
            }
            Action::PluginSource => {
                open_path_or_url("https://github.com/aerosstube/phencord/tree/main/plugins");
            }
            Action::DismissNotice => {
                clear_notice();
            }
            Action::ToggleSelect(which) => {
                let target = match which {
                    1 => OpenSelect::EmojiSize,
                    2 => OpenSelect::StickerSize,
                    3 => OpenSelect::WallpaperBlur,
                    4 => OpenSelect::WallpaperDim,
                    5 => OpenSelect::WallpaperOpacity,
                    6 => OpenSelect::WallpaperFit,
                    7 => OpenSelect::UpdateChannel,
                    _ => OpenSelect::None,
                };
                let mut cur = OPEN_SELECT
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                *cur = if *cur == target {
                    OpenSelect::None
                } else {
                    target
                };
            }
            Action::FocusInput(field) => {
                *OPEN_SELECT
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner) = OpenSelect::None;
                let cfg = cached_config(&paths);
                let joined_themes;
                let initial = match field {
                    InputField::PluginSearch => "",
                    InputField::FakeNitroHyperlinkText => cfg.fake_nitro.hyperlink_text.as_str(),
                    InputField::CloudBackendUrl => cfg.cloud.backend_url.as_str(),
                    InputField::OnlineThemeUrl => {
                        joined_themes = cfg.online_themes.join("\n");
                        joined_themes.as_str()
                    }
                    InputField::PluginSettingText => "",
                };
                native_input::focus(field, initial);
            }
            Action::FocusPluginSettingText(plugin_id, key) => {
                *OPEN_SELECT
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner) = OpenSelect::None;
                let cfg = cached_config(&paths);
                let initial = if let Some(spec) = crate::plugins::find_spec(&plugin_id) {
                    if let Some(def) = spec.settings.iter().find(|s| s.key == key) {
                        match def.kind {
                            crate::plugins::api::SettingKind::Number { default, .. } => {
                                let v = cfg.plugin_setting_f64(&plugin_id, &key, default);
                                if (v.fract()).abs() < 1e-6 {
                                    format!("{}", v.round() as i64)
                                } else {
                                    format!("{v}")
                                }
                            }
                            crate::plugins::api::SettingKind::String { default, .. } => {
                                cfg.plugin_setting_str(&plugin_id, &key, default).to_owned()
                            }
                            _ => cfg.plugin_setting_str(&plugin_id, &key, "").to_owned(),
                        }
                    } else {
                        cfg.plugin_setting_str(&plugin_id, &key, "").to_owned()
                    }
                } else {
                    cfg.plugin_setting_str(&plugin_id, &key, "").to_owned()
                };
                native_input::focus_plugin_setting(&plugin_id, &key, &initial);
            }
            Action::ResetPluginSettings(plugin_id) => {
                mutate_config_and_reload(|cfg| cfg.reset_plugin_settings(&plugin_id));
                native_input::blur();
            }
            Action::SetFakeNitroEmojiSize(sz) => {
                mutate_config_and_reload(|cfg| cfg.fake_nitro.emoji_size = sz);
                *OPEN_SELECT
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner) = OpenSelect::None;
            }
            Action::SetFakeNitroStickerSize(sz) => {
                mutate_config_and_reload(|cfg| cfg.fake_nitro.sticker_size = sz);
                *OPEN_SELECT
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner) = OpenSelect::None;
            }
            Action::ResetFakeNitroDefaults => {
                let def = FakeNitroConfig::default();
                let def_link = def.hyperlink_text.clone();
                mutate_config_and_reload(|cfg| cfg.fake_nitro = def);
                native_input::clear_field_if_focused(InputField::FakeNitroHyperlinkText, &def_link);
                *OPEN_SELECT
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner) = OpenSelect::None;
            }
            Action::ChooseWallpaperImage => {
                let p = paths.clone();
                std::thread::spawn(move || {
                    let Some(src) = native_open_image_dialog() else {
                        return;
                    };
                    let _ = fs::create_dir_all(&p.backgrounds_dir);
                    let fname = src
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_else(|| "wallpaper.png".to_owned());
                    let dst = p.backgrounds_dir.join(&fname);
                    let stored = if src != dst && fs::copy(&src, &dst).is_ok() {
                        format!("backgrounds/{fname}")
                    } else {
                        src.to_string_lossy().into_owned()
                    };
                    mutate_config_and_reload(|cfg| {
                        cfg.backdrop.image = Some(stored);
                        cfg.backdrop.enabled = true;
                    });
                    native_input::schedule_ui_refresh();
                });
            }
            Action::ClearWallpaperImage => {
                mutate_config_and_reload(|cfg| {
                    cfg.backdrop.image = None;
                    cfg.backdrop.enabled = false;
                });
            }
            Action::SetWallpaperBlur(px) => {
                mutate_config_and_reload(|cfg| cfg.backdrop.blur = f32::from(px));
                *OPEN_SELECT
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner) = OpenSelect::None;
            }
            Action::SetWallpaperDim(pct) => {
                mutate_config_and_reload(|cfg| cfg.backdrop.dim = f32::from(pct) / 100.0);
                *OPEN_SELECT
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner) = OpenSelect::None;
            }
            Action::SetWallpaperOpacity(pct) => {
                mutate_config_and_reload(|cfg| cfg.backdrop.surface_opacity = f32::from(pct) / 100.0);
                *OPEN_SELECT
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner) = OpenSelect::None;
            }
            Action::SetWallpaperFit(idx) => {
                let fit = match idx {
                    1 => BackdropFit::Contain,
                    2 => BackdropFit::Stretch,
                    _ => BackdropFit::Cover,
                };
                mutate_config_and_reload(|cfg| cfg.backdrop.fit = fit);
                *OPEN_SELECT
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner) = OpenSelect::None;
            }
            Action::SetUpdateChannel(idx) => {
                let ch = match idx {
                    1 => UpdateChannel::Beta,
                    2 => UpdateChannel::Nightly,
                    _ => UpdateChannel::Stable,
                };
                mutate_config_and_reload(|cfg| {
                    cfg.updates.channel = ch.as_str().to_owned();
                    cfg.updates.dismissed_version = None;
                });
                *OPEN_SELECT
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner) = OpenSelect::None;
                spawn_update_check(&paths);
            }
            Action::EditQuickCss => {
                let quickcss = paths.root.join("quickcss.css");
                if !quickcss.exists() {
                    let _ = fs::write(
                        &quickcss,
                        "/* Phencord QuickCSS — changes hot-reload automatically */\n:root {\n  /* --brand-500: #7c5cff; */\n}\n",
                    );
                }
                open_path_or_url(&quickcss.to_string_lossy());
                set_notice("Opened quickcss.css in your default editor.");
            }
            Action::OpenSettingsDir => {
                open_path_or_url(&paths.root.to_string_lossy());
            }
            Action::OpenPluginsDir => {
                open_path_or_url(&paths.plugins_dir.to_string_lossy());
            }
            Action::OpenThemesDir => {
                open_path_or_url(&paths.themes_dir.to_string_lossy());
            }
            Action::OpenBackgroundsDir => {
                open_path_or_url(&paths.backgrounds_dir.to_string_lossy());
            }
            Action::OpenLogFile => {
                open_path_or_url(&paths.log_file.to_string_lossy());
            }
            Action::RelaunchDiscord => {
                relaunch_discord();
            }
            Action::ReloadAll => {
                crate::apply_all_user_config(&paths);
                set_notice("Reloaded config, themes, wallpaper, and plugins.");
            }
            Action::TestNotification => {
                phencord_backdrop::toast::show_update_toast(
                    "Phencord Notification Test",
                    "Bottom-right update notifications are active and working!",
                );
                set_notice("Displayed test toast notification in bottom-right corner.");
            }
            Action::CheckUpdates => {
                spawn_update_check(&paths);
            }
            Action::InstallUpdate => {
                let cfg = cached_config(&paths);
                let repo = cfg.updates.github_repo.clone();
                let channel = UpdateChannel::parse(&cfg.updates.channel);
                let cache_dir = paths.cache_dir.clone();
                set_notice(format!(
                    "Downloading verified Phencord {} installer...",
                    channel.label()
                ));
                std::thread::spawn(move || {
                    let result: Result<String, String> = (|| {
                        let rel = check_release(&repo, channel).map_err(|e| e.to_string())?;
                        let (asset_name, bytes) =
                            download_verified_release_asset(&rel).map_err(|e| e.to_string())?;
                        fs::create_dir_all(&cache_dir).map_err(|e| e.to_string())?;
                        let dest = cache_dir.join(&asset_name);
                        fs::write(&dest, &bytes).map_err(|e| e.to_string())?;
                        #[cfg(target_os = "macos")]
                        {
                            Command::new("open")
                                .arg(&dest)
                                .spawn()
                                .map_err(|e| e.to_string())?;
                        }
                        #[cfg(target_os = "windows")]
                        {
                            let clean =
                                phencord_common::windows_shell::strip_verbatim_prefix(&dest);
                            Command::new(&clean).spawn().map_err(|e| e.to_string())?;
                        }
                        #[cfg(all(unix, not(target_os = "macos")))]
                        {
                            use std::os::unix::fs::PermissionsExt;
                            let _ =
                                fs::set_permissions(&dest, fs::Permissions::from_mode(0o755));
                            Command::new(&dest).spawn().map_err(|e| e.to_string())?;
                        }
                        Ok(format!(
                            "Launched verified Phencord v{} ({}) installer.",
                            rel.version,
                            channel.label()
                        ))
                    })();
                    match result {
                        Ok(msg) => set_notice(msg),
                        Err(e) => set_notice(format!("Update failed: {e}")),
                    }
                    native_input::schedule_ui_refresh();
                });
            }
            Action::SyncOnlineThemes => {
                let cfg = cached_config(&paths);
                if cfg.online_themes.is_empty() {
                    set_notice("Add at least one direct .theme.css URL above first.");
                } else {
                    let urls = cfg.online_themes.clone();
                    let p = paths.clone();
                    set_notice(format!("Downloading {} online theme(s)...", urls.len()));
                    std::thread::spawn(move || {
                        let agent = hardened_http_agent();
                        let mut ok_cnt = 0usize;
                        for (idx, raw_url) in urls.iter().enumerate() {
                            let url = raw_url
                                .trim()
                                .trim_start_matches("@dark")
                                .trim_start_matches("@light")
                                .trim();
                            if validate_public_https_url(url).is_err() {
                                continue;
                            }
                            if let Ok(resp) = agent.get(url).call() {
                                if let Ok(body) = read_response_capped(resp, MAX_HTTP_BODY_BYTES) {
                                    let fname = sanitize_online_theme_filename(url, idx);
                                    if let Some(dst) =
                                        p.resolve_contained(&format!("themes/{fname}"))
                                    {
                                        if fs::write(dst, body).is_ok() {
                                            ok_cnt += 1;
                                        }
                                    }
                                }
                            }
                        }
                        crate::apply_all_user_config(&p);
                        set_notice(format!(
                            "Synced {ok_cnt}/{} online theme(s) into Local Themes.",
                            urls.len()
                        ));
                        native_input::schedule_ui_refresh();
                    });
                }
            }
            Action::CloudReauthorise => {
                let cfg = cached_config(&paths);
                if !cfg.cloud.enabled {
                    set_notice("Enable Cloud Integrations above before reauthorising.");
                } else if validate_public_https_url(cfg.cloud.backend_url.trim()).is_err() {
                    set_notice("Enter a valid https:// Backend URL above first.");
                } else {
                    set_notice("Reauthorised session with configured Cloud backend.");
                }
            }
            Action::CloudUpload => {
                let cfg = cached_config(&paths);
                let url = cfg.cloud.backend_url.trim().to_owned();
                if validate_public_https_url(&url).is_err() {
                    set_notice("Enter a valid https:// Backend URL in the field above first.");
                } else {
                    let bundle = build_settings_bundle(&paths);
                    set_notice("Uploading settings to cloud backend...");
                    std::thread::spawn(move || {
                        let agent = hardened_http_agent();
                        let json = serde_json::to_string_pretty(&bundle).unwrap_or_default();
                        match agent
                            .put(&url)
                            .set("Content-Type", "application/json")
                            .send_string(&json)
                        {
                            Ok(_) => set_notice("Settings uploaded to cloud backend."),
                            Err(e) => set_notice(format!("Cloud upload failed: {e}")),
                        }
                        native_input::schedule_ui_refresh();
                    });
                }
            }
            Action::CloudDownload => {
                let cfg = cached_config(&paths);
                let url = cfg.cloud.backend_url.trim().to_owned();
                if validate_public_https_url(&url).is_err() {
                    set_notice("Enter a valid https:// Backend URL in the field above first.");
                } else {
                    let p = paths.clone();
                    set_notice("Downloading settings from cloud backend...");
                    std::thread::spawn(move || {
                        let agent = hardened_http_agent();
                        match agent.get(&url).call() {
                            Ok(resp) => match read_response_capped(resp, MAX_HTTP_BODY_BYTES) {
                                Ok(body) => match apply_settings_json(&p, &body) {
                                    Ok(()) => set_notice("Settings downloaded and applied from cloud."),
                                    Err(e) => set_notice(format!("Invalid cloud settings JSON: {e}")),
                                },
                                Err(e) => set_notice(format!("Failed to read cloud response: {e}")),
                            },
                            Err(e) => set_notice(format!("Cloud download failed: {e}")),
                        }
                        native_input::schedule_ui_refresh();
                    });
                }
            }
            Action::CloudReset => {
                mutate_config_and_reload(|cfg| cfg.cloud = CloudConfig::default());
                set_notice("Cleared local Cloud integration configuration.");
            }
            Action::ExportSettings => {
                let p = paths.clone();
                set_notice("Choose destination to export Phencord settings...");
                std::thread::spawn(move || {
                    let bundle = build_settings_bundle(&p);
                    let json = match serde_json::to_string_pretty(&bundle) {
                        Ok(j) => j,
                        Err(e) => {
                            set_notice(format!("Export failed: {e}"));
                            native_input::schedule_ui_refresh();
                            return;
                        }
                    };
                    if let Some(dst) = native_save_json_dialog("phencord-settings.json") {
                        match fs::write(&dst, format!("{json}\n")) {
                            Ok(()) => set_notice(format!("Settings exported to {}", dst.display())),
                            Err(e) => set_notice(format!("Export write error: {e}")),
                        }
                    } else {
                        set_notice("Settings export cancelled.");
                    }
                    native_input::schedule_ui_refresh();
                });
            }
            Action::ImportSettings => {
                let p = paths.clone();
                set_notice("Choose a Phencord settings JSON file to import...");
                std::thread::spawn(move || {
                    let Some(src) = native_open_json_dialog() else {
                        set_notice("Settings import cancelled.");
                        native_input::schedule_ui_refresh();
                        return;
                    };
                    match fs::read_to_string(&src)
                        .map_err(|e| e.to_string())
                        .and_then(|raw| apply_settings_json(&p, &raw))
                    {
                        Ok(()) => set_notice(format!("Imported settings from {}", src.display())),
                        Err(e) => set_notice(format!("Import failed: {e}")),
                    }
                    native_input::schedule_ui_refresh();
                });
            }
            _ => {}
    }
    crate::settings::notify_app(app);
    crate::settings::refresh_window(window);
}

// ---------------------------------------------------------------------------
// Native GPUI Style & Widget Builder
// ---------------------------------------------------------------------------

struct Builder {
    sym: &'static GpuiSymbols,
    pal: LivePalette,
}

impl Builder {
    fn new(sym: &'static GpuiSymbols) -> Self {
        Self {
            sym,
            pal: crate::theme_hook::live_palette(),
        }
    }

    fn raw_div(&self) -> RawDiv {
        let mut d = RawDiv::zeroed();
        unsafe { (self.sym.div_new)(&raw mut d, self.sym.caller_loc) };
        d
    }

    fn flex(&self, mut d: RawDiv) -> RawDiv {
        let mut out = RawDiv::zeroed();
        unsafe { (self.sym.div_flex)(&raw mut out, &raw mut d) };
        out
    }

    fn flex_col(&self, mut d: RawDiv) -> RawDiv {
        let mut out = RawDiv::zeroed();
        unsafe { (self.sym.div_flex_col)(&raw mut out, &raw mut d) };
        out
    }

    fn style_div(&self, mut d: RawDiv, f: impl FnOnce(*mut u8, StyleOffsets)) -> RawDiv {
        if let (Some(style_mut), Some(st)) = (self.sym.div_style_mut, self.sym.style) {
            let ptr = unsafe { style_mut(&raw mut d) };
            if !ptr.is_null() {
                f(ptr, st);
            }
        }
        d
    }

    fn push_div(&self, mut parent: RawDiv, mut child: RawDiv) -> RawDiv {
        let mut out = RawDiv::zeroed();
        unsafe { (self.sym.div_child_div)(&raw mut out, &raw mut parent, &raw mut child) };
        out
    }

    fn push_any(&self, mut parent: RawDiv, mut elem: RawAnyElement) -> RawDiv {
        if let Some(push) = self.sym.div_push_any {
            unsafe { push(parent.as_mut_ptr().add(0x40).cast(), &raw mut elem) };
        }
        parent
    }

    fn with_id(&self, mut d: RawDiv, id: &str) -> RawDiv {
        if let Some(div_id) = self.sym.div_id {
            let s = intern(id);
            let mut out = RawDiv::zeroed();
            unsafe { div_id(&raw mut out, &raw mut d, s.as_ptr(), s.len()) };
            return out;
        }
        d
    }

    fn occlude(&self, mut d: RawDiv) -> RawDiv {
        if let (Some(inter_fn), Some(off)) =
            (self.sym.div_interactivity, self.sym.interactivity_occlude_off)
        {
            let inter = unsafe { inter_fn(&raw mut d) };
            if !inter.is_null() {
                unsafe { *inter.add(off) = 1 };
            }
        }
        d
    }

    fn on_mouse_down_data(&self, mut d: RawDiv, data: *const c_void, vtbl: &'static RcFnVtbl) -> RawDiv {
        if let (Some(inter_fn), Some(vec_off), Some(grow_fn)) = (
            self.sym.div_interactivity,
            self.sym.mouse_down_vec_off,
            self.sym.raw_vec_grow,
        ) {
            let inter = unsafe { inter_fn(&raw mut d) };
            if !inter.is_null() {
                unsafe {
                    let vec_ptr = inter.add(vec_off);
                    let cap = vec_ptr.cast::<usize>().read_unaligned();
                    let len = vec_ptr.add(0x10).cast::<usize>().read_unaligned();
                    if len == cap {
                        grow_fn(vec_ptr.cast());
                    }
                    let buf = vec_ptr.add(0x08).cast::<*mut [*const c_void; 2]>().read_unaligned();
                    if !buf.is_null() {
                        buf.add(len).write([data, (vtbl as *const RcFnVtbl).cast()]);
                        vec_ptr.add(0x10).cast::<usize>().write_unaligned(len + 1);
                    }
                }
            }
        }
        d
    }

    fn on_mouse_down_vtable(&self, d: RawDiv, vtbl: &'static RcFnVtbl) -> RawDiv {
        self.on_mouse_down_data(d, std::ptr::dangling::<c_void>(), vtbl)
    }

    fn on_mouse_down_action(&self, d: RawDiv, action: Action) -> RawDiv {
        let ptr = box_ptr_for_action(action);
        self.on_mouse_down_data(d, ptr.cast(), &ACTION_MD_VTBL)
    }

    fn on_mouse_down_close(&self, d: RawDiv) -> RawDiv {
        self.on_mouse_down_vtable(d, &BACKDROP_MD_VTBL)
    }

    fn on_mouse_down_restart(&self, d: RawDiv) -> RawDiv {
        self.on_mouse_down_vtable(d, &RESTART_MD_VTBL)
    }

    /// Renders a native GPUI `Img` from an `https://` URL directly into `parent`.
    #[allow(dead_code)]
    fn push_img_url(
        &self,
        mut parent: RawDiv,
        id: &str,
        url: &str,
        size_px: f32,
        radius_px: f32,
    ) -> Option<RawDiv> {
        let (Some(from_url), Some(into_elem), Some(child_img), Some(st)) = (
            self.sym.img_from_url,
            self.sym.img_into_element,
            self.sym.div_child_img,
            self.sym.style,
        ) else {
            return None;
        };
        let url_s = intern(url);
        let id_s = intern(id);
        let handle = unsafe { from_url(url_s.as_ptr(), url_s.len()) };
        if handle.is_null() {
            return None;
        }
        let mut raw_img = RawImg::zeroed();
        unsafe {
            into_elem(&raw mut raw_img, handle, id_s.as_ptr(), id_s.len());
            // `StyleRefinement` is embedded inline at offset 0 of `gpui::Img`.
            let sp = raw_img.as_mut_ptr();
            write_size(sp, st.size, gpui_px(size_px), gpui_px(size_px));
            write_edges_px(sp, st.corner_radii, radius_px, radius_px, radius_px, radius_px);
            *sp.add(st.overflow) = OVERFLOW_HIDDEN;
            *sp.add(st.overflow + 1) = OVERFLOW_HIDDEN;
        }
        let mut out = RawDiv::zeroed();
        unsafe { child_img(&raw mut out, &raw mut parent, &raw mut raw_img) };
        Some(out)
    }

    fn push_stateful_div(&self, parent: RawDiv, mut child: RawDiv) -> RawDiv {
        if let (Some(st_any), Some(_)) = (self.sym.stateful_into_any, self.sym.div_push_any) {
            let mut any = std::mem::MaybeUninit::<RawAnyElement>::zeroed();
            unsafe { st_any(any.as_mut_ptr(), &raw mut child) };
            return self.push_any(parent, unsafe { any.assume_init() });
        }
        self.push_div(parent, child)
    }

    fn scroll_v_stack(&self, id: &str, gap_px: f32, pad_v: f32, pad_h: f32) -> RawDiv {
        let d = self.flex_col(self.flex(self.raw_div()));
        let d = self.with_id(d, id);
        self.style_div(d, |p, st| unsafe {
            write_gap(p, st.gap, gap_px, gap_px);
            write_width(p, st.size, gpui_frac(1.0));
            write_opt_f32(p, st.flex_grow, 1.0);
            write_opt_f32(p, st.flex_shrink, 1.0);
            write_height(p, st.min_size, gpui_px(0.0));
            write_edges_px(p, st.padding, pad_v, pad_h, pad_v, pad_h);
            *p.add(st.overflow) = OVERFLOW_HIDDEN;
            *p.add(st.overflow + 1) = OVERFLOW_SCROLL;
        })
    }

    fn push_button(&self, mut parent: RawDiv, mut btn: RawButton) -> RawDiv {
        if let Some(child_btn) = self.sym.div_child_button {
            let mut out = RawDiv::zeroed();
            unsafe { child_btn(&raw mut out, &raw mut parent, &raw mut btn) };
            return out;
        }
        // Fallback via ActionRow if div_child_button is missing.
        let empty = SharedString::from_static("");
        let mut row = RawDiv::zeroed();
        unsafe { (self.sym.action_row)(&raw mut row, &raw const empty, &raw const empty, &raw mut btn) };
        self.push_div(parent, row)
    }

    fn push_str(&self, mut parent: RawDiv, text: &str) -> RawDiv {
        if let Some(child_str) = self.sym.div_child_str {
            let ss = SharedString::from_interned(text);
            let mut out = RawDiv::zeroed();
            unsafe { child_str(&raw mut out, &raw mut parent, &raw const ss) };
            return out;
        }
        self.push_div(parent, self.text_block(text, ""))
    }

    fn v_stack(&self, gap_px: f32) -> RawDiv {
        let d = self.flex_col(self.flex(self.raw_div()));
        self.style_div(d, |p, st| unsafe {
            write_gap(p, st.gap, gap_px, gap_px);
            write_width(p, st.size, gpui_frac(1.0));
        })
    }

    fn h_row_auto(&self, gap_px: f32, wrap: bool) -> RawDiv {
        let d = self.flex(self.raw_div());
        self.style_div(d, |p, st| unsafe {
            write_gap(p, st.gap, gap_px, gap_px);
            *p.add(st.align_items) = ALIGN_CENTER;
            if wrap {
                *p.add(st.flex_wrap) = FLEX_WRAP;
            }
        })
    }

    fn h_row(&self, gap_px: f32, space_between: bool, wrap: bool) -> RawDiv {
        let d = self.flex(self.raw_div());
        self.style_div(d, |p, st| unsafe {
            write_gap(p, st.gap, gap_px, gap_px);
            write_width(p, st.size, gpui_frac(1.0));
            *p.add(st.align_items) = ALIGN_CENTER;
            if space_between {
                *p.add(st.justify_content) = JUSTIFY_SPACE_BETWEEN;
            }
            if wrap {
                *p.add(st.flex_wrap) = FLEX_WRAP;
            }
        })
    }

    fn text_line(&self, text: &str, px: f32, weight: Option<f32>, color: Hsla) -> RawDiv {
        let d = self.style_div(self.raw_div(), |p, st| unsafe {
            p.add(st.font_size).cast::<u64>().write_unaligned(gpui_px(px));
            p.add(st.line_height)
                .cast::<u64>()
                .write_unaligned(gpui_px((px * 1.4).round()));
            if let Some(w) = weight {
                write_opt_f32(p, st.font_weight, w);
            }
            write_opt_hsla(p, st.text_color, color);
        });
        self.push_str(d, text)
    }

    fn major_heading(&self, title: &str) -> RawDiv {
        self.text_line(title, 19.0, Some(700.0), self.pal.text_strong)
    }

    fn section_heading(&self, title: &str) -> RawDiv {
        self.text_line(title, 15.5, Some(600.0), self.pal.text_strong)
    }

    fn card_title(&self, title: &str) -> RawDiv {
        self.text_line(title, 15.0, Some(600.0), self.pal.text_strong)
    }

    fn body_text(&self, text: &str) -> RawDiv {
        self.text_line(text, 13.5, None, self.pal.text_primary)
    }

    fn muted_text(&self, text: &str) -> RawDiv {
        self.text_line(text, 13.0, None, self.pal.text_muted)
    }

    fn link_text(&self, text: &str) -> RawDiv {
        self.text_line(text, 13.5, Some(500.0), self.pal.text_link)
    }

    fn divider(&self) -> RawDiv {
        self.style_div(self.raw_div(), |p, st| unsafe {
            write_width(p, st.size, gpui_frac(1.0));
            write_edges_px(p, st.border_widths, 0.0, 0.0, 1.0, 0.0);
            write_opt_hsla(p, st.border_color, self.pal.divider);
            write_edges_px(p, st.margin, 4.0, 0.0, 4.0, 0.0);
        })
    }

    fn card(&self, gap_px: f32, pad_v: f32, pad_h: f32, bg: Hsla, border: Hsla) -> RawDiv {
        let d = self.v_stack(gap_px);
        self.style_div(d, |p, st| unsafe {
            write_edges_px(p, st.padding, pad_v, pad_h, pad_v, pad_h);
            write_edges_px(p, st.border_widths, 1.0, 1.0, 1.0, 1.0);
            write_edges_px(p, st.corner_radii, 8.0, 8.0, 8.0, 8.0);
            write_bg_solid(p, st.background, bg);
            write_opt_hsla(p, st.border_color, border);
        })
    }

    fn dark_card(&self, gap_px: f32) -> RawDiv {
        self.card(gap_px, 14.0, 16.0, self.pal.card_bg, self.pal.card_border)
    }

    fn modal_card(&self, gap_px: f32) -> RawDiv {
        let d = self.v_stack(gap_px);
        self.style_div(d, |p, st| unsafe {
            write_edges_px(p, st.padding, 20.0, 22.0, 20.0, 22.0);
            write_edges_px(p, st.border_widths, 1.0, 1.0, 1.0, 1.0);
            write_edges_px(p, st.corner_radii, 12.0, 12.0, 12.0, 12.0);
            write_bg_solid(p, st.background, self.pal.modal_bg);
            write_opt_hsla(p, st.border_color, self.pal.modal_border);
        })
    }

    fn tag_pill(&self, label: &str) -> RawDiv {
        let d = self.style_div(self.raw_div(), |p, st| unsafe {
            write_edges_px(p, st.padding, 5.0, 12.0, 5.0, 12.0);
            write_edges_px(p, st.border_widths, 1.0, 1.0, 1.0, 1.0);
            write_edges_px(p, st.corner_radii, 999.0, 999.0, 999.0, 999.0);
            write_opt_hsla(p, st.border_color, self.pal.modal_border);
            p.add(st.font_size)
                .cast::<u64>()
                .write_unaligned(gpui_px(13.0));
            p.add(st.line_height)
                .cast::<u64>()
                .write_unaligned(gpui_px(18.0));
            write_opt_hsla(p, st.text_color, self.pal.text_primary);
        });
        self.push_str(d, label)
    }

    fn warning_card(&self, title: Option<&str>, body: &str) -> RawDiv {
        let mut c = self.card(6.0, 14.0, 16.0, self.pal.warn_bg, self.pal.warn_border);
        if let Some(t) = title {
            c = self.push_div(c, self.card_title(t));
        }
        self.push_div(c, self.body_text(body))
    }

    fn notice_card(&self, note: &str) -> RawDiv {
        let mut c = self.card(0.0, 10.0, 14.0, NOTICE_BG, NOTICE_BORDER);
        let mut row = self.h_row(10.0, true, false);
        row = self.push_div(
            row,
            self.text_line(note, 13.0, Some(500.0), self.pal.text_primary),
        );
        row = self.push_button(
            row,
            self.icon_button_styled(
                "pc-notice-close",
                self.sym.icons.as_ref().map(|ic| ic.close),
                "✕",
                "Dismiss",
                24.0,
                None,
                Some(FG_ICON_MUTED),
                Action::DismissNotice,
            ),
        );
        c = self.push_div(c, row);
        c
    }

    fn make_flex_col_slot(&self, card: RawDiv, fraction: f32, opacity: Option<f32>) -> RawDiv {
        self.style_div(card, |p, st| unsafe {
            write_opt_f32(p, st.flex_grow, 1.0);
            write_opt_f32(p, st.flex_shrink, 1.0);
            write_width(p, st.size, gpui_frac(fraction));
            write_width(p, st.min_size, gpui_px(0.0));
            if let Some(op) = opacity {
                write_opt_f32(p, st.opacity, op);
            }
        })
    }

    fn empty_slot(&self, fraction: f32) -> RawDiv {
        self.make_flex_col_slot(self.raw_div(), fraction, None)
    }

    /// Arranges cards into an evenly-aligned 2-column grid (matching Vencord `.vc-plugins-grid` `gap: 16px`).
    fn two_col_grid(&self, items: Vec<RawDiv>, opacity: Option<f32>) -> RawDiv {
        let mut grid = self.v_stack(16.0);
        let mut iter = items.into_iter();
        while let Some(left) = iter.next() {
            let mut row = self.flex(self.raw_div());
            row = self.style_div(row, |p, st| unsafe {
                write_gap(p, st.gap, 16.0, 16.0);
                write_width(p, st.size, gpui_frac(1.0));
            });
            row = self.push_div(row, self.make_flex_col_slot(left, 0.5, opacity));
            if let Some(right) = iter.next() {
                row = self.push_div(row, self.make_flex_col_slot(right, 0.5, opacity));
            } else {
                row = self.push_div(row, self.empty_slot(0.5));
            }
            grid = self.push_div(grid, row);
        }
        grid
    }

    fn button(&self, id: &str, label: &str, variant: BtnVariant, size: BtnSize, action: Action) -> RawButton {
        let id_s = intern(id);
        let label_ss = SharedString::from_interned(label);
        let mut btn = RawButton::zeroed();
        unsafe {
            (self.sym.button_new)(&raw mut btn, id_s.as_ptr(), id_s.len(), &raw const label_ss);
        }
        if let Some(v_off) = self.sym.button_variant_off {
            btn.put(v_off, variant as u8);
        }
        if let Some(s_off) = self.sym.button_scale_off {
            btn.put(s_off, size as u8);
        }
        let rc_ptr = rc_for_action(action);
        btn.put(self.sym.button_on_click_off, rc_ptr);
        btn.put(self.sym.button_on_click_off + 8, &raw const BUTTON_FN_VTBL);
        btn
    }

    /// Native `Mana::Button` with a left-aligned Discord icon beside the text label
    /// (matching Vencord's Quick Actions, Local Themes bar, and Cloud Upload/Download buttons).
    fn button_with_icon(
        &self,
        id: &str,
        label: &str,
        icon: Option<u16>,
        variant: BtnVariant,
        size: BtnSize,
        action: Action,
    ) -> RawButton {
        let mut btn = self.button(id, label, variant, size, action);
        if let (Some(icon_off), Some(icon_id)) = (self.sym.button_icon_off, icon) {
            btn.put(icon_off, icon_id);
        }
        btn
    }

    /// Flat borderless Vencord `QuickAction` pill button inside `QuickActionCard`
    /// (`#1a1b1e` fill, zero per-button border, native icon left of label).
    fn quick_action_slot(
        &self,
        id: &str,
        label: &str,
        icon: Option<u16>,
        action: Action,
        fraction: f32,
    ) -> RawDiv {
        let mut btn = self.button_with_icon(id, label, icon, BtnVariant::Secondary, BtnSize::Md, action);
        if let Some(off) = self.sym.button_bg_off {
            btn.put(off, 1u32);
            btn.put(off + 4, BG_QUICK_ACTION);
        }
        if let Some(off) = self.sym.button_border_off {
            btn.put(off, 1u32);
            btn.put(off + 4, [0u32; 3]);
        }
        if let Some(off) = self.sym.button_height_off {
            btn.put(off, 1u32);
            btn.put(off + 4, 38.0f32);
        }
        if let Some(off) = self.sym.button_pad_x_off {
            btn.put(off, 1u32);
            btn.put(off + 4, 14.0f32);
        }
        let wrap = self.make_flex_col_slot(self.v_stack(0.0), fraction, None);
        self.push_button(wrap, btn)
    }

    /// Native Discord `Mana::IconButton` (`icon_only = 1` + native animated hover tooltip via `label`
    /// + native `(rest, hover)` RGBA icon tint via `+0x38` / `+0x40` and optional 3-state bg).
    #[allow(clippy::too_many_arguments)]
    fn icon_button_styled(
        &self,
        id: &str,
        icon: Option<u16>,
        fallback: &str,
        tooltip: &str,
        box_px: f32,
        bg_rgba: Option<[u32; 3]>,
        fg_rgba: Option<(u32, u32)>,
        action: Action,
    ) -> RawButton {
        let size = if box_px >= 28.0 {
            BtnSize::Md
        } else {
            BtnSize::Sm
        };
        let mut btn = if let (Some(icon_off), Some(icon_id)) = (self.sym.button_icon_off, icon) {
            if let Some(io_off) = self.sym.button_icon_only_off {
                let mut b = self.button(id, tooltip, BtnVariant::IconOnly, size, action);
                b.put(icon_off, icon_id);
                b.put(io_off, 1u8);
                b
            } else {
                let mut b = self.button(id, "", BtnVariant::IconOnly, size, action);
                b.put(icon_off, icon_id);
                if let Some(lbl_off) = self.sym.button_label_off {
                    b.put(lbl_off, 0xffu8);
                }
                b
            }
        } else {
            self.button(id, fallback, BtnVariant::IconOnly, size, action)
        };
        if let Some(off) = self.sym.button_min_width_off {
            btn.put(off, 1u32);
            btn.put(off + 4, box_px);
        }
        if let Some(off) = self.sym.button_height_off {
            btn.put(off, 1u32);
            btn.put(off + 4, box_px);
        }
        if let Some(off) = self.sym.button_pad_x_off {
            btn.put(off, 1u32);
            btn.put(off + 4, 0.0f32);
        }
        if let Some(off) = self.sym.button_bg_off {
            btn.put(off, 1u32);
            btn.put(off + 4, bg_rgba.unwrap_or([0u32; 3]));
        }
        if let Some(off) = self.sym.button_border_off {
            btn.put(off, 1u32);
            btn.put(off + 4, [0u32; 3]);
        }
        if let Some((rest_fg, hover_fg)) = fg_rgba {
            if let Some(off) = self.sym.button_fg_off {
                btn.put(off, 1u32);
                btn.put(off + 4, rest_fg);
            }
            if let Some(off) = self.sym.button_hover_fg_off {
                btn.put(off, 1u32);
                btn.put(off + 4, hover_fg);
            }
        }
        btn
    }

    fn with_custom_icon_size(&self, mut btn: RawButton, px: f32) -> RawButton {
        if let Some(off) = self.sym.button_icon_size_off {
            btn.put(off, ICON_SIZE_CUSTOM_TAG);
            btn.put(off + 4, px);
        }
        btn
    }

    /// Bare compact icon button (`⚙` / `ⓘ` / `✕`) with no 60px box and native tooltip.
    #[allow(dead_code)]
    fn icon_button(&self, id: &str, icon: Option<u16>, fallback: &str, action: Action) -> RawButton {
        self.icon_button_styled(
            id,
            icon,
            fallback,
            "",
            24.0,
            None,
            Some(FG_ICON_MUTED),
            action,
        )
    }

    /// Bare non-interactive icon glyph (leaves `on_click` unset so clicks pass through to a parent row/trigger).
    fn icon_glyph(&self, id: &str, icon: Option<u16>, fallback: &str) -> RawButton {
        let id_s = intern(id);
        let label_ss = SharedString::from_interned(if icon.is_some() { "" } else { fallback });
        let mut btn = RawButton::zeroed();
        unsafe {
            (self.sym.button_new)(&raw mut btn, id_s.as_ptr(), id_s.len(), &raw const label_ss);
        }
        if let Some(v_off) = self.sym.button_variant_off {
            btn.put(v_off, BtnVariant::IconOnly as u8);
        }
        if let Some(s_off) = self.sym.button_scale_off {
            btn.put(s_off, BtnSize::Sm as u8);
        }
        if let (Some(icon_off), Some(icon_id)) = (self.sym.button_icon_off, icon) {
            btn.put(icon_off, icon_id);
            if let Some(lbl_off) = self.sym.button_label_off {
                btn.put(lbl_off, 0xffu8);
            }
        }
        if let Some(off) = self.sym.button_min_width_off {
            btn.put(off, 1u32);
            btn.put(off + 4, 24.0f32);
        }
        if let Some(off) = self.sym.button_height_off {
            btn.put(off, 1u32);
            btn.put(off + 4, 24.0f32);
        }
        if let Some(off) = self.sym.button_pad_x_off {
            btn.put(off, 1u32);
            btn.put(off + 4, 0.0f32);
        }
        if let Some(off) = self.sym.button_bg_off {
            btn.put(off, 1u32);
            btn.put(off + 4, [0u32; 3]);
        }
        if let Some(off) = self.sym.button_border_off {
            btn.put(off, 1u32);
            btn.put(off + 4, [0u32; 3]);
        }
        btn
    }

    /// Circular Vencord-style modal header icon button (`★` Favorite, `🌐` Website, `</>` Source)
    /// matching Vencord's `PluginModalButtons.css` (`32×32`, dark circle, no border ring, gold star tint).
    #[allow(clippy::too_many_arguments)]
    fn circle_icon_pill(
        &self,
        id: &str,
        icon: Option<u16>,
        fallback: &str,
        tooltip: &str,
        highlighted: bool,
        fg_rgba: (u32, u32),
        action: Action,
    ) -> RawDiv {
        let mut wrap = self.flex(self.raw_div());
        wrap = self.style_div(wrap, |p, st| unsafe {
            write_size(p, st.size, gpui_px(34.0), gpui_px(34.0));
            write_edges_px(p, st.corner_radii, 999.0, 999.0, 999.0, 999.0);
            write_bg_solid(p, st.background, self.pal.input_bg);
            *p.add(st.align_items) = ALIGN_CENTER;
            *p.add(st.justify_content) = JUSTIFY_CENTER;
            *p.add(st.overflow) = OVERFLOW_HIDDEN;
            *p.add(st.overflow + 1) = OVERFLOW_HIDDEN;
            *p.add(st.mouse_cursor) = CURSOR_POINTER;
        });
        wrap = self.push_button(
            wrap,
            self.icon_button_styled(
                id,
                icon,
                fallback,
                tooltip,
                34.0,
                Some(if highlighted {
                    BG_PILL_FAV
                } else {
                    BG_PILL_NEUTRAL
                }),
                Some(fg_rgba),
                action,
            ),
        );
        wrap
    }

    /// Top-right Vencord plugin modal header icon cluster: `★` Favorite, `🌐` Website, `</>` Source, `✕` Close.
    fn modal_header_actions(&self, plugin_id: &str, is_favorite: bool) -> RawDiv {
        let ic = self.sym.icons.as_ref();
        let mut outer = self.style_div(self.h_row_auto(12.0, false), |p, st| unsafe {
            write_opt_f32(p, st.flex_shrink, 0.0);
        });
        let mut pills = self.h_row_auto(4.0, false);
        pills = self.push_div(
            pills,
            self.circle_icon_pill(
                &format!("pc-mh-fav-{plugin_id}"),
                ic.map(|i| if is_favorite { i.star } else { i.star_outline }),
                if is_favorite { "★" } else { "☆" },
                if is_favorite {
                    "Unfavorite plugin"
                } else {
                    "Favorite plugin - pins it to the top of the plugin list"
                },
                is_favorite,
                if is_favorite {
                    FG_FAV_ACTIVE
                } else {
                    FG_FAV_INACTIVE
                },
                Action::ToggleFavoritePlugin(plugin_id.to_owned()),
            ),
        );
        pills = self.push_div(
            pills,
            self.circle_icon_pill(
                &format!("pc-mh-web-{plugin_id}"),
                ic.map(|i| i.globe),
                "🌐",
                "Open plugin website",
                false,
                FG_MODAL_PILL,
                Action::PluginWebsite,
            ),
        );
        pills = self.push_div(
            pills,
            self.circle_icon_pill(
                &format!("pc-mh-src-{plugin_id}"),
                ic.map(|i| i.code),
                "</>",
                "View plugin source code",
                false,
                FG_MODAL_PILL,
                Action::PluginSource,
            ),
        );
        outer = self.push_div(outer, pills);
        outer = self.push_button(
            outer,
            self.icon_button_styled(
                &format!("pc-mh-close-{plugin_id}"),
                ic.map(|i| i.close_large),
                "✕",
                "Close",
                32.0,
                None,
                Some(FG_ICON_MUTED),
                Action::ClosePluginModal,
            ),
        );
        outer
    }

    /// Vencord-style `Authors` section: crisp overlapping avatar stack + real plugin authors.
    fn authors_section_for(&self, id_prefix: &str, authors: &[&str]) -> RawDiv {
        let mut sec = self.v_stack(8.0);
        sec = self.push_div(sec, self.section_heading("Authors"));

        let list: &[&str] = if authors.is_empty() {
            &["aerosstube"]
        } else {
            authors
        };
        let avatar_colors: [Hsla; 6] = [
            [0.653, 0.82, 0.62, 1.0],
            [0.410, 0.62, 0.44, 1.0],
            [0.095, 0.82, 0.56, 1.0],
            [0.880, 0.68, 0.58, 1.0],
            [0.545, 0.72, 0.50, 1.0],
            [0.980, 0.72, 0.58, 1.0],
        ];

        let mut row = self.h_row_auto(8.0, true);
        let mut stack = self.h_row_auto(4.0, false);
        for (i, name) in list.iter().take(6).enumerate() {
            let initial = name
                .chars()
                .next()
                .map(|c| c.to_ascii_uppercase().to_string())
                .unwrap_or_else(|| "P".to_owned());
            let mut ring = self.flex(self.raw_div());
            ring = self.style_div(ring, |p, st| unsafe {
                write_size(p, st.size, gpui_px(26.0), gpui_px(26.0));
                write_edges_px(p, st.corner_radii, 999.0, 999.0, 999.0, 999.0);
                write_bg_solid(p, st.background, avatar_colors[i % avatar_colors.len()]);
                *p.add(st.align_items) = ALIGN_CENTER;
                *p.add(st.justify_content) = JUSTIFY_CENTER;
            });
            ring = self.push_div(
                ring,
                self.text_line(&initial, 12.0, Some(700.0), [0.0, 0.0, 1.0, 1.0]),
            );
            stack = self.push_div(stack, ring);
        }
        let _ = id_prefix;
        row = self.push_div(row, stack);
        row = self.push_div(
            row,
            self.text_line(&list.join(", "), 13.5, Some(500.0), self.pal.text_primary),
        );
        sec = self.push_div(sec, row);
        sec
    }

    fn authors_section(&self, id_prefix: &str) -> RawDiv {
        self.authors_section_for(id_prefix, &["aerosstube"])
    }

    /// Discord Phoenix's ACTUAL NATIVE `Mana::Select` dropdown widget (identical to Language / Voice
    /// dropdowns in Discord Settings: floating popover over content below, blue focus ring, animated
    /// chevron rotation, scrollbar, hover highlights, keyboard navigation, and checkmark).
    fn native_select(
        &self,
        id: &str,
        placeholder: &str,
        selected_value: &str,
        options: &[(String, String)],
        action: Action,
    ) -> Option<RawDiv> {
        let (
            Some(select_new),
            Some(select_options),
            Some(div_child_select),
            Some(sel_off),
            Some(ph_off),
            Some(chg_off),
        ) = (
            self.sym.select_new,
            self.sym.select_options,
            self.sym.div_child_select,
            self.sym.select_selected_off,
            self.sym.select_placeholder_off,
            self.sym.select_on_change_off,
        )
        else {
            return None;
        };

        let id_s = intern(id);
        let mut sel = RawSelect::zeroed();
        unsafe { select_new(&raw mut sel, id_s.as_ptr(), id_s.len()) };

        let raw_opts: Vec<RawSelectOption> = options
            .iter()
            .map(|(val, lbl)| RawSelectOption::new(val, lbl))
            .collect();
        let start = raw_opts.as_ptr();
        let end = unsafe { start.add(raw_opts.len()) };
        let mut sel_with_opts = RawSelect::zeroed();
        unsafe { select_options(&raw mut sel_with_opts, &raw mut sel, start, end) };

        if !selected_value.is_empty() {
            sel_with_opts.put(sel_off, SharedString::from_interned(selected_value));
        }
        if !placeholder.is_empty() {
            sel_with_opts.put(ph_off, SharedString::from_interned(placeholder));
        }
        let rc_ptr = rc_for_action(action);
        sel_with_opts.put(chg_off, rc_ptr);
        sel_with_opts.put(chg_off + 8, &raw const SELECT_FN_VTBL);

        let mut wrap = self.v_stack(0.0);
        let mut out = RawDiv::zeroed();
        unsafe { div_child_select(&raw mut out, &raw mut wrap, &raw mut sel_with_opts) };
        Some(out)
    }

    /// Fallback Select dropdown used only if native `Mana::Select` symbols were unavailable.
    fn select_dropdown(
        &self,
        id: &str,
        select_id: u8,
        open: bool,
        current_label: &str,
        options: Vec<(String, bool, Action)>,
    ) -> RawDiv {
        let ic = self.sym.icons.as_ref();
        let mut wrap = self.v_stack(6.0);

        // Full-width Select trigger box
        let mut trigger = self.h_row(8.0, true, false);
        trigger = self.style_div(trigger, |p, st| unsafe {
            write_size(p, st.size, gpui_frac(1.0), gpui_px(40.0));
            write_edges_px(p, st.padding, 0.0, 10.0, 0.0, 14.0);
            write_edges_px(p, st.corner_radii, 8.0, 8.0, 8.0, 8.0);
            let bw = if open { 1.5 } else { 1.0 };
            write_edges_px(p, st.border_widths, bw, bw, bw, bw);
            write_bg_solid(p, st.background, self.pal.input_bg);
            write_opt_hsla(
                p,
                st.border_color,
                if open { FOCUS_RING_BLUE } else { self.pal.card_border },
            );
            *p.add(st.mouse_cursor) = CURSOR_POINTER;
        });
        trigger = self.push_div(
            trigger,
            self.text_line(current_label, 14.0, None, self.pal.text_primary),
        );
        trigger = self.push_button(
            trigger,
            self.icon_glyph(
                &format!("{id}-chev"),
                ic.map(|i| if open { i.chevron_up } else { i.chevron_down }),
                if open { "⌃" } else { "⌄" },
            ),
        );
        trigger = self.on_mouse_down_action(trigger, Action::ToggleSelect(select_id));
        wrap = self.push_div(wrap, trigger);

        if open {
            let list_h = ((options.len() as f32) * 38.0 + 10.0).min(216.0);
            let mut menu_shell = self.v_stack(0.0);
            menu_shell = self.style_div(menu_shell, |p, st| unsafe {
                write_size(p, st.size, gpui_frac(1.0), gpui_px(list_h));
                write_opt_f32(p, st.flex_shrink, 0.0);
                write_edges_px(p, st.corner_radii, 8.0, 8.0, 8.0, 8.0);
                write_edges_px(p, st.border_widths, 1.0, 1.0, 1.0, 1.0);
                write_bg_solid(p, st.background, self.pal.modal_bg);
                write_opt_hsla(p, st.border_color, self.pal.modal_border);
                *p.add(st.overflow) = OVERFLOW_HIDDEN;
                *p.add(st.overflow + 1) = OVERFLOW_HIDDEN;
            });

            let mut list = self.scroll_v_stack(&format!("{id}-list"), 2.0, 4.0, 4.0);
            for (idx, (label, selected, act)) in options.into_iter().enumerate() {
                let mut row = self.h_row(8.0, true, false);
                row = self.style_div(row, |p, st| unsafe {
                    write_size(p, st.size, gpui_frac(1.0), gpui_px(36.0));
                    write_opt_f32(p, st.flex_shrink, 0.0);
                    write_edges_px(p, st.padding, 0.0, 10.0, 0.0, 12.0);
                    write_edges_px(p, st.corner_radii, 6.0, 6.0, 6.0, 6.0);
                    if selected {
                        write_bg_solid(p, st.background, self.pal.card_bg_subtle);
                    }
                    *p.add(st.mouse_cursor) = CURSOR_POINTER;
                });
                row = self.push_div(
                    row,
                    self.text_line(
                        &label,
                        14.0,
                        selected.then_some(600.0),
                        if selected {
                            self.pal.text_strong
                        } else {
                            self.pal.text_primary
                        },
                    ),
                );
                if selected {
                    row = self.push_button(
                        row,
                        self.icon_glyph(
                            &format!("{id}-chk-{idx}"),
                            ic.map(|i| i.check),
                            "✓",
                        ),
                    );
                }
                row = self.on_mouse_down_action(row, act);
                list = self.push_div(list, row);
            }
            menu_shell = self.push_stateful_div(menu_shell, list);
            wrap = self.push_div(wrap, menu_shell);
        }

        wrap
    }

    /// Native in-Discord full-width text input box (click to focus, type & Cmd/Ctrl+V paste live).
    fn text_input(&self, field: InputField, saved_value: &str, placeholder: &str) -> RawDiv {
        let focused = native_input::is_focused(field);
        let select_all = native_input::is_select_all(field);
        let value = native_input::display_value(field, saved_value);

        let mut box_div = self.h_row(4.0, false, false);
        box_div = self.style_div(box_div, |p, st| unsafe {
            write_size(p, st.size, gpui_frac(1.0), gpui_px(40.0));
            write_edges_px(p, st.padding, 0.0, 12.0, 0.0, 12.0);
            write_edges_px(p, st.corner_radii, 8.0, 8.0, 8.0, 8.0);
            let bw = if focused { 1.5 } else { 1.0 };
            write_edges_px(p, st.border_widths, bw, bw, bw, bw);
            write_bg_solid(p, st.background, self.pal.input_bg);
            write_opt_hsla(
                p,
                st.border_color,
                if focused {
                    FOCUS_RING_BLUE
                } else {
                    self.pal.card_border
                },
            );
            *p.add(st.overflow) = OVERFLOW_HIDDEN;
            *p.add(st.overflow + 1) = OVERFLOW_HIDDEN;
            *p.add(st.mouse_cursor) = CURSOR_IBEAM;
        });

        let text_el = if focused {
            if select_all && !value.is_empty() {
                let mut hl = self.style_div(self.raw_div(), |p, st| unsafe {
                    write_edges_px(p, st.padding, 2.0, 4.0, 2.0, 4.0);
                    write_edges_px(p, st.corner_radii, 4.0, 4.0, 4.0, 4.0);
                    write_bg_solid(p, st.background, SELECT_HIGHLIGHT_BG);
                });
                hl = self.push_div(
                    hl,
                    self.text_line(&value, 14.0, None, self.pal.text_strong),
                );
                hl
            } else {
                self.text_line(&format!("{value}|"), 14.0, None, self.pal.text_strong)
            }
        } else if value.is_empty() {
            self.text_line(placeholder, 14.0, None, self.pal.text_muted)
        } else {
            self.text_line(&value, 14.0, None, self.pal.text_primary)
        };

        box_div = self.push_div(box_div, text_el);
        self.on_mouse_down_action(box_div, Action::FocusInput(field))
    }

    /// Native in-Discord full-width text input bound to a specific `(plugin_id, setting_key)`.
    fn text_input_plugin_setting(
        &self,
        plugin_id: &str,
        setting_key: &str,
        saved_value: &str,
        placeholder: &str,
    ) -> RawDiv {
        let focused = native_input::is_plugin_setting_focused(plugin_id, setting_key);
        let select_all = focused && native_input::is_select_all(InputField::PluginSettingText);
        let value = native_input::display_plugin_setting(plugin_id, setting_key, saved_value);

        let mut box_div = self.h_row(4.0, false, false);
        box_div = self.style_div(box_div, |p, st| unsafe {
            write_size(p, st.size, gpui_frac(1.0), gpui_px(40.0));
            write_edges_px(p, st.padding, 0.0, 12.0, 0.0, 12.0);
            write_edges_px(p, st.corner_radii, 8.0, 8.0, 8.0, 8.0);
            let bw = if focused { 1.5 } else { 1.0 };
            write_edges_px(p, st.border_widths, bw, bw, bw, bw);
            write_bg_solid(p, st.background, self.pal.input_bg);
            write_opt_hsla(
                p,
                st.border_color,
                if focused {
                    FOCUS_RING_BLUE
                } else {
                    self.pal.card_border
                },
            );
            *p.add(st.overflow) = OVERFLOW_HIDDEN;
            *p.add(st.overflow + 1) = OVERFLOW_HIDDEN;
            *p.add(st.mouse_cursor) = CURSOR_IBEAM;
        });

        let text_el = if focused {
            if select_all && !value.is_empty() {
                let mut hl = self.style_div(self.raw_div(), |p, st| unsafe {
                    write_edges_px(p, st.padding, 2.0, 4.0, 2.0, 4.0);
                    write_edges_px(p, st.corner_radii, 4.0, 4.0, 4.0, 4.0);
                    write_bg_solid(p, st.background, SELECT_HIGHLIGHT_BG);
                });
                hl = self.push_div(hl, self.text_line(&value, 14.0, None, self.pal.text_strong));
                hl
            } else {
                self.text_line(&format!("{value}|"), 14.0, None, self.pal.text_strong)
            }
        } else if value.is_empty() {
            self.text_line(placeholder, 14.0, None, self.pal.text_muted)
        } else {
            self.text_line(&value, 14.0, None, self.pal.text_primary)
        };

        box_div = self.push_div(box_div, text_el);
        self.on_mouse_down_action(
            box_div,
            Action::FocusPluginSettingText(plugin_id.to_owned(), setting_key.to_owned()),
        )
    }

    /// Native in-Discord full-width multi-line textarea (matches Vencord Online Themes `<textarea>` 1-to-1).
    fn text_area(&self, field: InputField, saved_value: &str, placeholder: &str, min_h: f32) -> RawDiv {
        let focused = native_input::is_focused(field);
        let value = native_input::display_value(field, saved_value);

        let mut box_div = self.v_stack(4.0);
        box_div = self.style_div(box_div, |p, st| unsafe {
            write_width(p, st.size, gpui_frac(1.0));
            write_height(p, st.min_size, gpui_px(min_h));
            write_edges_px(p, st.padding, 12.0, 14.0, 12.0, 14.0);
            write_edges_px(p, st.corner_radii, 8.0, 8.0, 8.0, 8.0);
            let bw = if focused { 1.5 } else { 1.0 };
            write_edges_px(p, st.border_widths, bw, bw, bw, bw);
            write_bg_solid(p, st.background, self.pal.input_bg);
            write_opt_hsla(
                p,
                st.border_color,
                if focused {
                    FOCUS_RING_BLUE
                } else {
                    self.pal.card_border
                },
            );
            *p.add(st.mouse_cursor) = CURSOR_IBEAM;
        });

        if value.is_empty() && !focused {
            box_div = self.push_div(
                box_div,
                self.text_line(placeholder, 14.0, None, self.pal.text_muted),
            );
        } else {
            let lines: Vec<&str> = value.split('\n').collect();
            let last_idx = lines.len().saturating_sub(1);
            for (idx, line) in lines.into_iter().enumerate() {
                let text = if focused && idx == last_idx {
                    format!("{line}|")
                } else if line.is_empty() {
                    " ".to_owned()
                } else {
                    line.to_owned()
                };
                let color = if focused {
                    self.pal.text_strong
                } else {
                    self.pal.text_primary
                };
                box_div = self.push_div(box_div, self.text_line(&text, 13.5, None, color));
            }
        }
        self.on_mouse_down_action(box_div, Action::FocusInput(field))
    }

    /// Vencord-style amber `Restart required!` banner card with full-width yellow `Restart` button.
    fn restart_required_banner(&self) -> RawDiv {
        let mut card = self.card(10.0, 16.0, 18.0, self.pal.warn_bg, self.pal.warn_border);
        let mut text_col = self.v_stack(4.0);
        text_col = self.push_div(
            text_col,
            self.text_line("Restart required!", 15.5, Some(700.0), self.pal.text_strong),
        );
        text_col = self.push_div(
            text_col,
            self.text_line(
                "Restart now to apply new plugins and their settings",
                13.5,
                None,
                self.pal.text_primary,
            ),
        );
        card = self.push_div(card, text_col);

        if self.sym.div_interactivity.is_some()
            && self.sym.mouse_down_vec_off.is_some()
            && self.sym.raw_vec_grow.is_some()
            && self.sym.hitbox_is_hovered.is_some()
        {
            let mut bar = self.flex(self.raw_div());
            bar = self.style_div(bar, |p, st| unsafe {
                write_size(p, st.size, gpui_frac(1.0), gpui_px(38.0));
                write_edges_px(p, st.corner_radii, 8.0, 8.0, 8.0, 8.0);
                write_bg_solid(p, st.background, AMBER_BTN_BG);
                *p.add(st.align_items) = ALIGN_CENTER;
                *p.add(st.justify_content) = JUSTIFY_CENTER;
                *p.add(st.mouse_cursor) = CURSOR_POINTER;
            });
            bar = self.push_div(bar, self.text_line("Restart", 14.5, Some(600.0), AMBER_BTN_TEXT));
            bar = self.on_mouse_down_restart(bar);
            card = self.push_div(card, bar);
        } else {
            card = self.push_button(
                card,
                self.button(
                    "pc-pl-restart",
                    "Restart",
                    BtnVariant::Primary,
                    BtnSize::Md,
                    Action::RelaunchDiscord,
                ),
            );
        }
        card
    }

    fn bare_switch(&self, id: &str, checked: bool, action: Action) -> RawDiv {
        let id_s = intern(id);
        let mut sw = RawSwitch::zeroed();
        unsafe {
            (self.sym.switch_new)(
                &raw mut sw,
                id_s.as_ptr(),
                id_s.len(),
                u8::from(checked),
            );
        }
        let rc_ptr = rc_for_action(action);
        sw.put(self.sym.switch_on_change_off, rc_ptr);
        sw.put(self.sym.switch_on_change_off + 8, &raw const SWITCH_FN_VTBL);

        let mut out = RawDiv::zeroed();
        unsafe { (self.sym.switch_into_div)(&raw mut out, &raw mut sw) };
        let out = self.flex(out);
        self.style_div(out, |p, st| unsafe {
            write_size(p, st.size, gpui_px(44.0), gpui_px(24.0));
            write_gap(p, st.gap, 0.0, 0.0);
            write_opt_f32(p, st.flex_shrink, 0.0);
            *p.add(st.align_items) = ALIGN_CENTER;
            *p.add(st.justify_content) = JUSTIFY_END;
        })
    }

    /// Compact 1-to-1 Vencord plugin card:
    /// Top row: `[Bold Title (left)]` + `[24px Icon-only Gear/Info + 16px gap + Bare Switch (right)]`
    /// Bottom row: `[Full-width crisp 2-line description]`
    #[allow(clippy::too_many_arguments)]
    fn vencord_plugin_card(
        &self,
        id: &str,
        title: &str,
        description: &str,
        checked: bool,
        has_settings: bool,
        toggle_action: Action,
        open_action: Action,
        error: Option<&str>,
    ) -> RawDiv {
        let mut card = self.card(8.0, 14.0, 12.0, self.pal.card_bg, self.pal.card_border);

        let mut top = self.h_row(8.0, true, false);
        let title_div = self.style_div(
            self.text_line(title, 15.0, Some(700.0), self.pal.text_strong),
            |p, st| unsafe {
                write_opt_f32(p, st.flex_grow, 1.0);
                write_opt_f32(p, st.flex_shrink, 1.0);
                write_width(p, st.min_size, gpui_px(0.0));
            },
        );
        top = self.push_div(top, title_div);

        let mut right = self.style_div(self.h_row_auto(14.5, false), |p, st| unsafe {
            write_opt_f32(p, st.flex_shrink, 0.0);
        });
        let icon_id = self.sym.icons.as_ref().map(|ic| {
            if has_settings {
                ic.settings
            } else {
                ic.info
            }
        });
        let ico_btn = self.with_custom_icon_size(
            self.icon_button_styled(
                &format!("pc-ico-{id}"),
                icon_id,
                if has_settings { "⚙" } else { "ⓘ" },
                if has_settings {
                    "Plugin settings"
                } else {
                    "Plugin info"
                },
                24.0,
                None,
                Some(FG_ICON_MUTED),
                open_action,
            ),
            CARD_ICON_PX,
        );
        right = self.push_button(right, ico_btn);
        right = self.push_div(
            right,
            self.bare_switch(&format!("pc-sw-{id}"), checked, toggle_action),
        );
        top = self.push_div(top, right);
        card = self.push_div(card, top);

        let desc_div = self.style_div(self.raw_div(), |p, st| unsafe {
            p.add(st.font_size)
                .cast::<u64>()
                .write_unaligned(gpui_px(13.5));
            p.add(st.line_height)
                .cast::<u64>()
                .write_unaligned(gpui_px(18.0));
            write_opt_hsla(p, st.text_color, self.pal.text_primary);
            write_height(p, st.min_size, gpui_px(36.0));
        });
        card = self.push_div(card, self.push_str(desc_div, description));
        if let Some(err) = error {
            card = self.push_div(
                card,
                self.text_line(&format!("Error: {err}"), 12.0, None, self.pal.text_error),
            );
        }
        card
    }

    #[allow(dead_code)]
    fn button_slot(&self, id: &str, label: &str, variant: BtnVariant, size: BtnSize, action: Action, fraction: f32) -> RawDiv {
        let wrap = self.make_flex_col_slot(self.v_stack(0.0), fraction, None);
        self.push_button(wrap, self.button(id, label, variant, size, action))
    }

    #[allow(clippy::too_many_arguments)]
    fn button_slot_icon(
        &self,
        id: &str,
        label: &str,
        icon: Option<u16>,
        variant: BtnVariant,
        size: BtnSize,
        action: Action,
        fraction: f32,
    ) -> RawDiv {
        let wrap = self.make_flex_col_slot(self.v_stack(0.0), fraction, None);
        self.push_button(
            wrap,
            self.button_with_icon(id, label, icon, variant, size, action),
        )
    }

    fn text_block(&self, title: &str, subtitle: &str) -> RawDiv {
        let t = SharedString::from_interned(title);
        let s = SharedString::from_interned(subtitle);
        let mut out = RawDiv::zeroed();
        unsafe { (self.sym.text_block)(&raw mut out, &raw const t, &raw const s) };
        out
    }

    fn switch_row(
        &self,
        id: &str,
        label: &str,
        description: &str,
        checked: bool,
        action: Action,
    ) -> RawDiv {
        let id_s = intern(id);
        let mut sw = RawSwitch::zeroed();
        unsafe {
            (self.sym.switch_new)(
                &raw mut sw,
                id_s.as_ptr(),
                id_s.len(),
                u8::from(checked),
            );
        }
        sw.put(self.sym.switch_label_off, SharedString::from_interned(label));
        if !description.is_empty() {
            sw.put(
                self.sym.switch_desc_off,
                SharedString::from_interned(description),
            );
        }
        let rc_ptr = rc_for_action(action);
        sw.put(self.sym.switch_on_change_off, rc_ptr);
        sw.put(self.sym.switch_on_change_off + 8, &raw const SWITCH_FN_VTBL);

        let mut out = RawDiv::zeroed();
        unsafe { (self.sym.switch_into_div)(&raw mut out, &raw mut sw) };
        out
    }

    fn write_any(&self, mut div: RawDiv, sret: *mut RawAnyElement) {
        unsafe {
            (self.sym.div_into_any)(sret, &raw mut div);
        }
    }
}

// Low-level `StyleRefinement` field writers (all offsets decoded from binary).

#[inline]
unsafe fn write_opt_f32(base: *mut u8, off: usize, val: f32) {
    unsafe {
        base.add(off).cast::<u32>().write_unaligned(1);
        base.add(off + 4).cast::<f32>().write_unaligned(val);
    }
}

#[inline]
unsafe fn write_opt_hsla(base: *mut u8, off: usize, hsla: Hsla) {
    unsafe {
        base.add(off).cast::<u32>().write_unaligned(1);
        base.add(off + 4).cast::<Hsla>().write_unaligned(hsla);
    }
}

#[inline]
unsafe fn write_bg_solid(base: *mut u8, off: usize, hsla: Hsla) {
    unsafe {
        let dst = base.add(off);
        // `Option<Fill>` (`0x48` bytes): `[+0] = 0 (Solid)`, `[+4] = 0 (Some)`, `[+8..+24] = Hsla`, rest 0.
        std::ptr::write_bytes(dst, 0, 0x48);
        dst.add(8).cast::<Hsla>().write_unaligned(hsla);
    }
}

#[inline]
unsafe fn write_edges_px(base: *mut u8, off: usize, top: f32, right: f32, bottom: f32, left: f32) {
    unsafe {
        let p = base.add(off).cast::<u64>();
        p.add(0).write_unaligned(gpui_px(top));
        p.add(1).write_unaligned(gpui_px(right));
        p.add(2).write_unaligned(gpui_px(bottom));
        p.add(3).write_unaligned(gpui_px(left));
    }
}

#[inline]
unsafe fn write_gap(base: *mut u8, off: usize, x_px: f32, y_px: f32) {
    unsafe {
        let p = base.add(off).cast::<u64>();
        p.add(0).write_unaligned(gpui_px(x_px));
        p.add(1).write_unaligned(gpui_px(y_px));
    }
}

#[inline]
unsafe fn write_width(base: *mut u8, off: usize, len: u64) {
    unsafe {
        base.add(off).cast::<u64>().write_unaligned(len);
    }
}

#[inline]
unsafe fn write_height(base: *mut u8, off: usize, len: u64) {
    unsafe {
        base.add(off + 8).cast::<u64>().write_unaligned(len);
    }
}

#[inline]
unsafe fn write_size(base: *mut u8, off: usize, w: u64, h: u64) {
    unsafe {
        let p = base.add(off).cast::<u64>();
        p.add(0).write_unaligned(w);
        p.add(1).write_unaligned(h);
    }
}

// ---------------------------------------------------------------------------
// Page Renderers (100% English, Vencord-style, NO Support the Project banner)
// ---------------------------------------------------------------------------

fn render_general_page(b: &Builder, mut root: RawDiv, cfg: &PhencordConfig) -> RawDiv {
    let ic = b.sym.icons.as_ref();
    // 1. Quick Actions (exact Vencord QuickAction.css: flat borderless buttons inside bordered card, NO Donate banner)
    let mut qa_sec = b.v_stack(8.0);
    qa_sec = b.push_div(qa_sec, b.section_heading("Quick Actions"));
    let mut qa_card = b.card(8.0, 8.0, 8.0, b.pal.card_bg, b.pal.card_border);

    let mut qa_row1 = b.h_row(8.0, false, false);
    qa_row1 = b.push_div(
        qa_row1,
        b.quick_action_slot("pc-qa-log", "Notification Log", ic.map(|i| i.log_doc), Action::OpenLogFile, 0.333),
    );
    qa_row1 = b.push_div(
        qa_row1,
        b.quick_action_slot("pc-qa-qcss", "Edit QuickCSS", ic.map(|i| i.pencil_sparkle), Action::EditQuickCss, 0.333),
    );
    qa_row1 = b.push_div(
        qa_row1,
        b.quick_action_slot("pc-qa-relaunch", "Relaunch Discord", ic.map(|i| i.retry), Action::RelaunchDiscord, 0.333),
    );

    let mut qa_row2 = b.h_row(8.0, false, false);
    qa_row2 = b.push_div(
        qa_row2,
        b.quick_action_slot("pc-qa-folder", "Open Settings Folder", ic.map(|i| i.folder), Action::OpenSettingsDir, 0.333),
    );
    qa_row2 = b.push_div(
        qa_row2,
        b.quick_action_slot("pc-qa-themes", "Open Themes Folder", ic.map(|i| i.folder), Action::OpenThemesDir, 0.333),
    );
    qa_row2 = b.push_div(
        qa_row2,
        b.quick_action_slot("pc-qa-reload", "Reload Assets", ic.map(|i| i.retry), Action::ReloadAll, 0.333),
    );

    qa_card = b.push_div(qa_card, qa_row1);
    qa_card = b.push_div(qa_card, qa_row2);
    qa_sec = b.push_div(qa_sec, qa_card);
    root = b.push_div(root, qa_sec);

    root = b.push_div(root, b.divider());

    // 2. Settings (matches VencordTab 1-to-1)
    let mut settings_hdr = b.v_stack(4.0);
    settings_hdr = b.push_div(settings_hdr, b.section_heading("Settings"));
    settings_hdr = b.push_div(
        settings_hdr,
        b.body_text("Hint: You can manage plugins, themes, and custom wallpaper settings across the tabs on the left."),
    );
    root = b.push_div(root, settings_hdr);

    let analytics_blocked = cfg.plugins.get("no-telemetry").copied().unwrap_or(true);
    root = b.push_div(
        root,
        b.switch_row(
            "pc-sw-customcss",
            "Enable Custom CSS",
            "Apply your configured QuickCSS",
            cfg.custom_css_enabled,
            Action::ToggleCustomCss,
        ),
    );
    root = b.push_div(
        root,
        b.switch_row(
            "pc-sw-analytics",
            "Block Discord Analytics",
            "Block Discord's tracking analytics",
            analytics_blocked,
            Action::ToggleBlockAnalytics,
        ),
    );
    root = b.push_div(
        root,
        b.switch_row(
            "pc-sw-backdrop",
            "Enable Wallpaper Backdrop",
            "Render a custom GPU wallpaper behind Discord Phoenix with zero idle CPU usage",
            cfg.backdrop.enabled,
            Action::ToggleBackdrop,
        ),
    );
    root = b.push_div(
        root,
        b.switch_row(
            "pc-sw-safemode",
            "Safe Mode (Next Launch)",
            "Load only the access gate on the next startup without themes or plugins",
            cfg.safe_mode,
            Action::ToggleSafeMode,
        ),
    );

    root = b.push_div(root, b.divider());

    // 3. Notifications
    let mut notif_sec = b.v_stack(8.0);
    notif_sec = b.push_div(notif_sec, b.section_heading("Notifications"));
    notif_sec = b.push_div(
        notif_sec,
        b.muted_text("Settings for Notifications sent by Phencord. This does NOT include Discord notifications (messages, etc)"),
    );
    let mut notif_btns = b.h_row(10.0, false, true);
    notif_btns = b.push_button(
        notif_btns,
        b.button("pc-notif-test", "Test Notification", BtnVariant::Primary, BtnSize::Md, Action::TestNotification),
    );
    notif_btns = b.push_button(
        notif_btns,
        b.button("pc-notif-log", "View Notification Log", BtnVariant::Primary, BtnSize::Md, Action::OpenLogFile),
    );
    notif_sec = b.push_div(notif_sec, notif_btns);
    root = b.push_div(root, notif_sec);

    root
}

fn append_fakenitro_settings_body(b: &Builder, mut body: RawDiv, cfg: &PhencordConfig) -> RawDiv {
    let open_sel = *OPEN_SELECT
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let fn_cfg = &cfg.fake_nitro;

    // Authors section (1-to-1 Vencord PluginModal: no divider line between Authors and Settings).
    body = b.push_div(body, b.authors_section("pc-fn"));

    // Full Vencord Settings section (all 11 official Vencord options + Client Themes).
    body = b.push_div(body, b.section_heading("Settings"));

    // 1. Enable Emoji Bypass
    body = b.push_div(
        body,
        b.switch_row(
            "pc-fn-emoji",
            "Enable Emoji Bypass",
            "Allows sending fake emojis (also bypasses missing permission to use custom emojis)",
            fn_cfg.enable_emoji_bypass,
            Action::ToggleFakeNitroEmoji,
        ),
    );

    // 2. Emoji Size native Discord Mana::Select dropdown (all 11 Vencord mediaSizes: 16..=1024)
    {
        let mut sec = b.v_stack(6.0);
        sec = b.push_div(sec, b.card_title("Emoji Size"));
        sec = b.push_div(sec, b.muted_text("Size of the emojis when sending"));
        let native_opts: Vec<(String, String)> = crate::fakenitro::MEDIA_SIZES
            .iter()
            .map(|&sz| (sz.to_string(), format!("{sz}px")))
            .collect();
        let sel_el = b
            .native_select(
                "pc-fn-sel-esz",
                "Select emoji size",
                &fn_cfg.emoji_size.to_string(),
                &native_opts,
                Action::SelectFakeNitroEmojiSize,
            )
            .unwrap_or_else(|| {
                let opts = crate::fakenitro::MEDIA_SIZES
                    .iter()
                    .map(|&sz| {
                        (
                            format!("{sz}px"),
                            fn_cfg.emoji_size == sz,
                            Action::SetFakeNitroEmojiSize(sz),
                        )
                    })
                    .collect();
                b.select_dropdown(
                    "pc-fn-sel-esz",
                    1,
                    open_sel == OpenSelect::EmojiSize,
                    &format!("{}px", fn_cfg.emoji_size),
                    opts,
                )
            });
        sec = b.push_div(sec, sel_el);
        body = b.push_div(body, sec);
    }

    // 3. Transform Emojis
    body = b.push_div(
        body,
        b.switch_row(
            "pc-fn-tr-emoji",
            "Transform Emojis",
            "Whether to transform fake emojis into real ones",
            fn_cfg.transform_emojis,
            Action::ToggleFakeNitroTransformEmojis,
        ),
    );

    // 4. Enable Sticker Bypass
    body = b.push_div(
        body,
        b.switch_row(
            "pc-fn-sticker",
            "Enable Sticker Bypass",
            "Allows sending fake stickers (also bypasses missing permission to use stickers)",
            fn_cfg.enable_sticker_bypass,
            Action::ToggleFakeNitroSticker,
        ),
    );

    // 5. Sticker Size native Discord Mana::Select dropdown (all 11 Vencord mediaSizes: 16..=1024)
    {
        let mut sec = b.v_stack(6.0);
        sec = b.push_div(sec, b.card_title("Sticker Size"));
        sec = b.push_div(sec, b.muted_text("Size of the stickers when sending"));
        let native_opts: Vec<(String, String)> = crate::fakenitro::MEDIA_SIZES
            .iter()
            .map(|&sz| (sz.to_string(), format!("{sz}px")))
            .collect();
        let sel_el = b
            .native_select(
                "pc-fn-sel-ssz",
                "Select sticker size",
                &fn_cfg.sticker_size.to_string(),
                &native_opts,
                Action::SelectFakeNitroStickerSize,
            )
            .unwrap_or_else(|| {
                let opts = crate::fakenitro::MEDIA_SIZES
                    .iter()
                    .map(|&sz| {
                        (
                            format!("{sz}px"),
                            fn_cfg.sticker_size == sz,
                            Action::SetFakeNitroStickerSize(sz),
                        )
                    })
                    .collect();
                b.select_dropdown(
                    "pc-fn-sel-ssz",
                    2,
                    open_sel == OpenSelect::StickerSize,
                    &format!("{}px", fn_cfg.sticker_size),
                    opts,
                )
            });
        sec = b.push_div(sec, sel_el);
        body = b.push_div(body, sec);
    }

    // 6. Transform Stickers
    body = b.push_div(
        body,
        b.switch_row(
            "pc-fn-tr-sticker",
            "Transform Stickers",
            "Whether to transform fake stickers into real ones",
            fn_cfg.transform_stickers,
            Action::ToggleFakeNitroTransformStickers,
        ),
    );

    // 7. Transform Compound Sentence
    body = b.push_div(
        body,
        b.switch_row(
            "pc-fn-compound",
            "Transform Compound Sentence",
            "Whether to transform fake stickers and emojis in compound sentences (sentences with more content than just the fake emoji or sticker link)",
            fn_cfg.transform_compound_sentence,
            Action::ToggleFakeNitroCompound,
        ),
    );

    // 8. Enable Stream Quality Bypass
    body = b.push_div(
        body,
        b.switch_row(
            "pc-fn-stream",
            "Enable Stream Quality Bypass",
            "Allow streaming in nitro quality",
            fn_cfg.enable_stream_quality_bypass,
            Action::ToggleFakeNitroStream,
        ),
    );

    // 9. Use Hyper Links
    body = b.push_div(
        body,
        b.switch_row(
            "pc-fn-hyper",
            "Use Hyper Links",
            "Whether to use hyperlinks when sending fake emojis and stickers",
            fn_cfg.use_hyperlinks,
            Action::ToggleFakeNitroHyperlinks,
        ),
    );

    // 10. Hyper Link Text — 100% native in-Discord text input (click to type/paste directly!)
    {
        let mut sec = b.v_stack(6.0);
        sec = b.push_div(sec, b.card_title("Hyper Link Text"));
        sec = b.push_div(
            sec,
            b.muted_text(
                "What text the hyperlink should use. {{NAME}} will be replaced with the emoji/sticker name.",
            ),
        );
        sec = b.push_div(
            sec,
            b.text_input(
                InputField::FakeNitroHyperlinkText,
                &fn_cfg.hyperlink_text,
                "{{NAME}}",
            ),
        );
        body = b.push_div(body, sec);
    }

    // 11. Disable Embed Permission Check
    body = b.push_div(
        body,
        b.switch_row(
            "pc-fn-embed-chk",
            "Disable Embed Permission Check",
            "Whether to disable the embed permission check when sending fake emojis and stickers",
            fn_cfg.disable_embed_permission_check,
            Action::ToggleFakeNitroDisableEmbedCheck,
        ),
    );

    // 12. Enable Client Themes & App Icons
    body = b.push_div(
        body,
        b.switch_row(
            "pc-fn-themes",
            "Enable Client Themes & App Icons",
            "Unlock Nitro Client Themes, Custom Themes, and Custom App Icons locally",
            fn_cfg.enable_client_themes,
            Action::ToggleFakeNitroThemes,
        ),
    );

    // Subtle Reset button at the end of the scrollable settings list (no bulky sticky footer bar,
    // matching Vencord's PluginModal 1-to-1).
    body = b.push_div(body, b.divider());
    let mut reset_row = b.h_row(10.0, true, false);
    reset_row = b.push_button(
        reset_row,
        b.button(
            "pc-fn-reset",
            "Reset to Defaults",
            BtnVariant::CriticalPrimary,
            BtnSize::Sm,
            Action::ResetFakeNitroDefaults,
        ),
    );
    body = b.push_div(body, reset_row);

    body
}

fn build_fakenitro_popup_card(b: &Builder, cfg: &PhencordConfig) -> RawDiv {
    // 1-to-1 Vencord PluginModal dimensions & layout: 680px wide, 86% viewport height, clean sticky
    // header with subtle bottom divider, full-height scrollable settings body (no sticky footer bar).
    let mut modal = b.flex_col(b.flex(b.raw_div()));
    modal = b.style_div(modal, |p, st| unsafe {
        *p.add(st.position) = POSITION_RELATIVE;
        write_size(p, st.size, gpui_px(680.0), gpui_frac(0.86));
        write_size(p, st.max_size, gpui_frac(0.92), gpui_px(840.0));
        write_edges_px(p, st.border_widths, 1.0, 1.0, 1.0, 1.0);
        write_edges_px(p, st.corner_radii, 12.0, 12.0, 12.0, 12.0);
        write_bg_solid(p, st.background, b.pal.modal_bg);
        write_opt_hsla(p, st.border_color, b.pal.modal_border);
        *p.add(st.overflow) = OVERFLOW_HIDDEN;
        *p.add(st.overflow + 1) = OVERFLOW_HIDDEN;
    });
    modal = b.occlude(modal);

    // Sticky Header (matches Vencord PluginModal.css 1-to-1)
    let mut header = b.v_stack(8.0);
    header = b.style_div(header, |p, st| unsafe {
        write_opt_f32(p, st.flex_shrink, 0.0);
        write_edges_px(p, st.padding, 20.0, 24.0, 16.0, 24.0);
        write_edges_px(p, st.border_widths, 0.0, 0.0, 1.0, 0.0);
        write_opt_hsla(p, st.border_color, b.pal.divider);
    });
    let is_fav = cfg.favorite_plugins.iter().any(|id| id == "fakenitro");
    let mut hdr = b.h_row(12.0, true, false);
    hdr = b.push_div(
        hdr,
        b.text_line("FakeNitro", 20.0, Some(700.0), b.pal.text_strong),
    );
    hdr = b.push_div(hdr, b.modal_header_actions("fakenitro", is_fav));
    header = b.push_div(header, hdr);
    header = b.push_div(
        header,
        b.body_text(
            "Allows you to send fake emojis/stickers, use nitro themes, and stream in nitro quality",
        ),
    );
    let mut tags = b.h_row_auto(6.0, true);
    tags = b.style_div(tags, |p, st| unsafe {
        write_edges_px(p, st.margin, 4.0, 0.0, 0.0, 0.0);
    });
    for tag in ["Emotes", "Appearance", "Customisation", "Chat"] {
        tags = b.push_div(tags, b.tag_pill(tag));
    }
    header = b.push_div(header, tags);
    modal = b.push_div(modal, header);

    // Scrollable settings body filling the rest of the modal (matching Vencord 1-to-1).
    let mut body = b.scroll_v_stack("pc-fn-modal-scroll", 14.0, 18.0, 24.0);
    body = append_fakenitro_settings_body(b, body, cfg);
    modal = b.push_stateful_div(modal, body);
    modal
}

fn build_theme_info_popup_card(
    b: &Builder,
    paths: &PhencordPaths,
    fname: &str,
) -> RawDiv {
    let cached = cached_local_themes(paths);
    let (fpath, meta) = cached
        .iter()
        .find(|t| t.fname == fname)
        .map(|t| (t.path.clone(), t.meta.clone()))
        .unwrap_or_else(|| (paths.themes_dir.join(fname), ThemeMeta::default()));
    let title = if meta.name.is_empty() {
        fname.trim_end_matches(".theme.css").to_owned()
    } else {
        meta.name
    };
    let desc = meta
        .description
        .unwrap_or_else(|| format!("Local .theme.css theme ({fname})"));
    let author = meta.author.unwrap_or_else(|| "Local Theme".to_owned());
    let version = meta.version.unwrap_or_else(|| "1.0.0".to_owned());

    let mut modal = b.flex_col(b.flex(b.raw_div()));
    modal = b.style_div(modal, |p, st| unsafe {
        *p.add(st.position) = POSITION_RELATIVE;
        write_width(p, st.size, gpui_px(520.0));
        write_size(p, st.max_size, gpui_frac(0.90), gpui_frac(0.75));
        write_edges_px(p, st.border_widths, 1.0, 1.0, 1.0, 1.0);
        write_edges_px(p, st.corner_radii, 12.0, 12.0, 12.0, 12.0);
        write_bg_solid(p, st.background, b.pal.modal_bg);
        write_opt_hsla(p, st.border_color, b.pal.modal_border);
        *p.add(st.overflow) = OVERFLOW_HIDDEN;
        *p.add(st.overflow + 1) = OVERFLOW_HIDDEN;
    });
    modal = b.occlude(modal);

    let mut header = b.v_stack(6.0);
    header = b.style_div(header, |p, st| unsafe {
        write_opt_f32(p, st.flex_shrink, 0.0);
        write_edges_px(p, st.padding, 20.0, 22.0, 14.0, 22.0);
        write_edges_px(p, st.border_widths, 0.0, 0.0, 1.0, 0.0);
        write_opt_hsla(p, st.border_color, b.pal.divider);
    });
    let mut hdr = b.h_row(12.0, true, false);
    hdr = b.push_div(hdr, b.text_line(&title, 20.0, Some(700.0), b.pal.text_strong));
    hdr = b.push_button(
        hdr,
        b.icon_button_styled(
            "pc-th-modal-close",
            b.sym.icons.as_ref().map(|i| i.close_large),
            "✕",
            "Close",
            32.0,
            None,
            Some(FG_ICON_MUTED),
            Action::ClosePluginModal,
        ),
    );
    header = b.push_div(header, hdr);
    header = b.push_div(header, b.body_text(&desc));
    modal = b.push_div(modal, header);

    let mut body = b.v_stack(10.0);
    body = b.style_div(body, |p, st| unsafe {
        write_edges_px(p, st.padding, 16.0, 22.0, 20.0, 22.0);
    });
    let author_ref = [author.as_str()];
    body = b.push_div(body, b.authors_section_for("pc-th-info", &author_ref));
    body = b.push_div(body, b.body_text(&format!("Version: v{version}")));
    body = b.push_div(body, b.muted_text(&format!("File: {}", fpath.display())));
    let mut btns = b.h_row(10.0, false, true);
    btns = b.push_button(
        btns,
        b.button_with_icon(
            "pc-th-info-dir",
            "Open Themes Folder",
            b.sym.icons.as_ref().map(|i| i.folder),
            BtnVariant::Secondary,
            BtnSize::Md,
            Action::OpenThemesDir,
        ),
    );
    body = b.push_div(body, btns);
    modal = b.push_div(modal, body);
    modal
}

/// Universal 1-to-1 Vencord `PluginModal` for any registered native plugin.
fn build_native_plugin_popup_card(
    b: &Builder,
    cfg: &PhencordConfig,
    spec: &'static crate::plugins::api::PluginSpec,
) -> RawDiv {
    use crate::plugins::api::SettingKind;

    let mut modal = b.flex_col(b.flex(b.raw_div()));
    modal = b.style_div(modal, |p, st| unsafe {
        *p.add(st.position) = POSITION_RELATIVE;
        write_size(p, st.size, gpui_px(680.0), gpui_frac(0.86));
        write_size(p, st.max_size, gpui_frac(0.92), gpui_px(840.0));
        write_edges_px(p, st.border_widths, 1.0, 1.0, 1.0, 1.0);
        write_edges_px(p, st.corner_radii, 12.0, 12.0, 12.0, 12.0);
        write_bg_solid(p, st.background, b.pal.modal_bg);
        write_opt_hsla(p, st.border_color, b.pal.modal_border);
        *p.add(st.overflow) = OVERFLOW_HIDDEN;
        *p.add(st.overflow + 1) = OVERFLOW_HIDDEN;
    });
    modal = b.occlude(modal);

    // Sticky Header (1-to-1 with FakeNitro / Vencord PluginModal)
    let mut header = b.v_stack(8.0);
    header = b.style_div(header, |p, st| unsafe {
        write_opt_f32(p, st.flex_shrink, 0.0);
        write_edges_px(p, st.padding, 20.0, 24.0, 16.0, 24.0);
        write_edges_px(p, st.border_widths, 0.0, 0.0, 1.0, 0.0);
        write_opt_hsla(p, st.border_color, b.pal.divider);
    });
    let is_fav = cfg.favorite_plugins.iter().any(|id| id == spec.id);
    let mut hdr = b.h_row(12.0, true, false);
    hdr = b.push_div(
        hdr,
        b.text_line(spec.name, 20.0, Some(700.0), b.pal.text_strong),
    );
    hdr = b.push_div(hdr, b.modal_header_actions(spec.id, is_fav));
    header = b.push_div(header, hdr);
    header = b.push_div(header, b.body_text(spec.description));
    if !spec.tags.is_empty() {
        let mut tags = b.h_row_auto(6.0, true);
        tags = b.style_div(tags, |p, st| unsafe {
            write_edges_px(p, st.margin, 4.0, 0.0, 0.0, 0.0);
        });
        for &tag in spec.tags {
            tags = b.push_div(tags, b.tag_pill(tag));
        }
        header = b.push_div(header, tags);
    }
    modal = b.push_div(modal, header);

    // Scrollable body: Authors + Auto-generated Native Settings + Reset to Defaults
    let mut body = b.scroll_v_stack(&format!("pc-np-scroll-{}", spec.id), 14.0, 18.0, 24.0);
    body = b.push_div(
        body,
        b.authors_section_for(&format!("pc-np-{}", spec.id), spec.authors),
    );

    if spec.requires_restart {
        body = b.push_div(
            body,
            b.muted_text("Toggling this plugin requires restarting Discord to apply."),
        );
    }

    if spec.settings.is_empty() {
        body = b.push_div(body, b.section_heading("Settings"));
        body = b.push_div(body, b.muted_text("There are no settings for this plugin."));
    } else {
        body = b.push_div(body, b.section_heading("Settings"));
        for s in spec.settings {
            let ctl_id = format!("pc-ps-{}-{}", spec.id, s.key);
            let desc_owned;
            let desc_str = if s.requires_restart {
                if s.description.is_empty() {
                    "Requires restarting Discord to apply."
                } else {
                    desc_owned = format!("{} (Requires restart)", s.description);
                    desc_owned.as_str()
                }
            } else {
                s.description
            };
            match s.kind {
                SettingKind::Bool { default } => {
                    let cur = cfg.plugin_setting_bool(spec.id, s.key, default);
                    body = b.push_div(
                        body,
                        b.switch_row(
                            &ctl_id,
                            s.label,
                            desc_str,
                            cur,
                            Action::TogglePluginSettingBool(spec.id.to_owned(), s.key.to_owned()),
                        ),
                    );
                }
                SettingKind::Select { default, options } => {
                    let cur_owned: String = match cfg
                        .plugin_settings
                        .get(spec.id)
                        .and_then(|m| m.get(s.key))
                    {
                        Some(serde_json::Value::String(v)) => v.clone(),
                        Some(serde_json::Value::Number(n)) => n.to_string(),
                        Some(serde_json::Value::Bool(v)) => v.to_string(),
                        _ => default.to_owned(),
                    };
                    let mut sec = b.v_stack(6.0);
                    sec = b.push_div(sec, b.card_title(s.label));
                    if !desc_str.is_empty() {
                        sec = b.push_div(sec, b.muted_text(desc_str));
                    }
                    let native_opts: Vec<(String, String)> = options
                        .iter()
                        .map(|o| (o.value.to_owned(), o.label.to_owned()))
                        .collect();
                    if let Some(sel) = b.native_select(
                        &ctl_id,
                        s.label,
                        &cur_owned,
                        &native_opts,
                        Action::SelectPluginSetting(spec.id.to_owned(), s.key.to_owned()),
                    ) {
                        sec = b.push_div(sec, sel);
                    }
                    body = b.push_div(body, sec);
                }
                SettingKind::String {
                    default,
                    placeholder,
                } => {
                    let cur = cfg.plugin_setting_str(spec.id, s.key, default);
                    let mut sec = b.v_stack(6.0);
                    sec = b.push_div(sec, b.card_title(s.label));
                    if !desc_str.is_empty() {
                        sec = b.push_div(sec, b.muted_text(desc_str));
                    }
                    let ph = if placeholder.is_empty() {
                        s.label
                    } else {
                        placeholder
                    };
                    sec = b.push_div(
                        sec,
                        b.text_input_plugin_setting(spec.id, s.key, cur, ph),
                    );
                    body = b.push_div(body, sec);
                }
                SettingKind::Number {
                    default,
                    min,
                    max,
                    step,
                    unit,
                } => {
                    let cur = cfg.plugin_setting_f64(spec.id, s.key, default).clamp(min, max);
                    let mut sec = b.v_stack(6.0);
                    sec = b.push_div(sec, b.card_title(s.label));
                    if !desc_str.is_empty() {
                        sec = b.push_div(sec, b.muted_text(desc_str));
                    }
                    let step_count = if step.is_finite()
                        && step > 0.0
                        && max.is_finite()
                        && min.is_finite()
                        && max >= min
                    {
                        let raw_steps = (max - min) / step;
                        if raw_steps.is_finite() && (0.0..=1_000_000.0).contains(&raw_steps) {
                            (raw_steps.round() as usize).saturating_add(1)
                        } else {
                            0
                        }
                    } else {
                        0
                    };
                    if step > 0.0 && (2..=21).contains(&step_count) {
                        let fmt_num = |v: f64| -> String {
                            if v.fract().abs() < 1e-6 {
                                format!("{}", v.round() as i64)
                            } else {
                                format!("{v:.2}")
                                    .trim_end_matches('0')
                                    .trim_end_matches('.')
                                    .to_owned()
                            }
                        };
                        let cur_val = fmt_num(cur);
                        let opts: Vec<(String, String)> = (0..step_count)
                            .map(|i| {
                                let v = (min + step * i as f64).min(max);
                                let raw = fmt_num(v);
                                let lbl = if unit.is_empty() {
                                    raw.clone()
                                } else {
                                    format!("{raw}{unit}")
                                };
                                (raw, lbl)
                            })
                            .collect();
                        if let Some(sel) = b.native_select(
                            &ctl_id,
                            s.label,
                            &cur_val,
                            &opts,
                            Action::SelectPluginSetting(spec.id.to_owned(), s.key.to_owned()),
                        ) {
                            sec = b.push_div(sec, sel);
                        }
                    } else {
                        let cur_str = if cur.fract().abs() < 1e-6 {
                            format!("{}", cur.round() as i64)
                        } else {
                            format!("{cur}")
                        };
                        let ph = if unit.is_empty() {
                            format!("{min}..{max}")
                        } else {
                            format!("{min}..{max} {unit}")
                        };
                        sec = b.push_div(
                            sec,
                            b.text_input_plugin_setting(spec.id, s.key, &cur_str, &ph),
                        );
                    }
                    body = b.push_div(body, sec);
                }
            }
        }

        body = b.push_div(body, b.divider());
        let mut reset_row = b.h_row(10.0, true, false);
        reset_row = b.push_button(
            reset_row,
            b.button(
                &format!("pc-np-reset-{}", spec.id),
                "Reset to Defaults",
                BtnVariant::CriticalPrimary,
                BtnSize::Sm,
                Action::ResetPluginSettings(spec.id.to_owned()),
            ),
        );
        body = b.push_div(body, reset_row);
    }

    modal = b.push_stateful_div(modal, body);
    modal
}

fn build_plugin_info_popup_card(
    b: &Builder,
    cfg: &PhencordConfig,
    plugin_id: &str,
) -> RawDiv {
    if let Some(spec) = crate::plugins::find_spec(plugin_id) {
        if spec.id == crate::plugins::FAKENITRO_SPEC.id {
            return build_fakenitro_popup_card(b, cfg);
        }
        return build_native_plugin_popup_card(b, cfg, spec);
    }
    let statuses = PluginRuntime::global().statuses();
    let pl = statuses.into_iter().find(|p| p.id == plugin_id);
    let enabled = cfg
        .plugins
        .get(plugin_id)
        .copied()
        .unwrap_or_else(|| pl.as_ref().is_some_and(|p| p.enabled));
    let title = pl
        .as_ref()
        .map(|p| if p.name.is_empty() { p.id.clone() } else { p.name.clone() })
        .unwrap_or_else(|| plugin_id.to_owned());
    let desc = pl
        .as_ref()
        .and_then(|p| p.description.clone())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| format!("Custom QuickJS plugin ({plugin_id})"));

    let mut modal = b.flex_col(b.flex(b.raw_div()));
    modal = b.style_div(modal, |p, st| unsafe {
        *p.add(st.position) = POSITION_RELATIVE;
        write_width(p, st.size, gpui_px(520.0));
        write_size(p, st.max_size, gpui_frac(0.90), gpui_frac(0.78));
        write_edges_px(p, st.border_widths, 1.0, 1.0, 1.0, 1.0);
        write_edges_px(p, st.corner_radii, 12.0, 12.0, 12.0, 12.0);
        write_bg_solid(p, st.background, b.pal.modal_bg);
        write_opt_hsla(p, st.border_color, b.pal.modal_border);
        *p.add(st.overflow) = OVERFLOW_HIDDEN;
        *p.add(st.overflow + 1) = OVERFLOW_HIDDEN;
    });
    modal = b.occlude(modal);

    // Header
    let mut header = b.v_stack(8.0);
    header = b.style_div(header, |p, st| unsafe {
        write_opt_f32(p, st.flex_shrink, 0.0);
        write_edges_px(p, st.padding, 20.0, 22.0, 16.0, 22.0);
        write_edges_px(p, st.border_widths, 0.0, 0.0, 1.0, 0.0);
        write_opt_hsla(p, st.border_color, b.pal.divider);
    });
    let is_fav = cfg.favorite_plugins.iter().any(|id| id == plugin_id);
    let mut hdr = b.h_row(12.0, true, false);
    hdr = b.push_div(
        hdr,
        b.text_line(&title, 20.0, Some(700.0), b.pal.text_strong),
    );
    hdr = b.push_div(hdr, b.modal_header_actions(plugin_id, is_fav));
    header = b.push_div(header, hdr);
    header = b.push_div(header, b.muted_text(&desc));
    modal = b.push_div(modal, header);

    // Body
    let mut body = b.v_stack(12.0);
    body = b.style_div(body, |p, st| unsafe {
        write_edges_px(p, st.padding, 16.0, 22.0, 16.0, 22.0);
    });
    body = b.push_div(body, b.authors_section(&format!("pc-pi-{plugin_id}")));
    body = b.push_div(body, b.divider());
    body = b.push_div(
        body,
        b.switch_row(
            &format!("pc-pi-sw-{plugin_id}"),
            &format!("Enable {title}"),
            "Changes save and hot-reload automatically",
            enabled,
            Action::TogglePlugin(plugin_id.to_owned()),
        ),
    );
    if let Some(ref p) = pl {
        if let Some(ref ver) = p.version {
            if !ver.is_empty() {
                body = b.push_div(body, b.body_text(&format!("Version: v{ver}")));
            }
        }
        if let Some(ref err) = p.last_error {
            body = b.push_div(
                body,
                b.text_line(&format!("Last Error: {err}"), 13.0, None, b.pal.text_error),
            );
        }
    }
    modal = b.push_div(modal, body);

    // Footer
    let mut footer_wrap = b.v_stack(0.0);
    footer_wrap = b.style_div(footer_wrap, |p, st| unsafe {
        write_opt_f32(p, st.flex_shrink, 0.0);
        write_edges_px(p, st.padding, 14.0, 22.0, 18.0, 22.0);
        write_edges_px(p, st.border_widths, 1.0, 0.0, 0.0, 0.0);
        write_bg_solid(p, st.background, b.pal.modal_footer_bg);
        write_opt_hsla(p, st.border_color, b.pal.divider);
    });
    let mut footer = b.h_row(10.0, true, true);
    footer = b.push_button(
        footer,
        b.button(
            "pc-pi-folder",
            "Open Plugins Folder",
            BtnVariant::Secondary,
            BtnSize::Md,
            Action::OpenPluginsDir,
        ),
    );
    footer = b.push_button(
        footer,
        b.button(
            "pc-pi-back",
            "Close",
            BtnVariant::Primary,
            BtnSize::Md,
            Action::ClosePluginModal,
        ),
    );
    footer_wrap = b.push_div(footer_wrap, footer);
    modal = b.push_div(modal, footer_wrap);
    modal
}

/// Builds a standalone full-window dimmed floating Vencord-style modal overlay element
/// appended directly to Discord's root `nav-overlay` layer stack (centered over the entire window)
/// with smooth 60/120fps enter/exit fade + vertical slide animations.
pub fn build_modal_overlay_element() -> Option<RawAnyElement> {
    let sym = SYMBOLS.get()?;
    if !supports_floating_modal() {
        return None;
    }
    let modal_state = OPEN_PLUGIN_MODAL
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone()?;
    let progress = modal_state.progress();
    let closing = modal_state.is_closing();
    let modal_kind = modal_state.modal().clone();

    let paths = PhencordPaths::resolve().ok()?;
    let cfg = cached_config(&paths);
    let b = Builder::new(sym);

    // Full-window centered overlay layer (`position: absolute; inset: 0; width: 100%; height: 100%`).
    let mut overlay = b.flex(b.raw_div());
    overlay = b.style_div(overlay, |p, st| unsafe {
        *p.add(st.position) = POSITION_ABSOLUTE;
        write_edges_px(p, st.inset, 0.0, 0.0, 0.0, 0.0);
        write_size(p, st.size, gpui_frac(1.0), gpui_frac(1.0));
        *p.add(st.align_items) = ALIGN_CENTER;
        *p.add(st.justify_content) = JUSTIFY_CENTER;
    });

    // Sibling 1: Translucent dimmed backdrop covering the entire Discord window; clicking it closes the popup
    // and `occlude` (`HitboxBehavior::BlockMouse`) blocks clicks & scroll from leaking to Settings underneath.
    let mut scrim_bg = b.pal.scrim_bg;
    scrim_bg[3] = (scrim_bg[3] * progress).clamp(0.0, 0.90);
    let mut scrim = b.raw_div();
    scrim = b.style_div(scrim, |p, st| unsafe {
        *p.add(st.position) = POSITION_ABSOLUTE;
        write_edges_px(p, st.inset, 0.0, 0.0, 0.0, 0.0);
        write_size(p, st.size, gpui_frac(1.0), gpui_frac(1.0));
        write_bg_solid(p, st.background, scrim_bg);
    });
    scrim = b.occlude(scrim);
    if !closing {
        scrim = b.on_mouse_down_close(scrim);
    }
    overlay = b.push_div(overlay, scrim);

    // Sibling 2: Floating modal card painted dead-center above the dimmed window with smooth slide + fade.
    let mut card = match modal_kind {
        PluginModal::FakeNitro => build_fakenitro_popup_card(&b, &cfg),
        PluginModal::PluginInfo(ref id) => build_plugin_info_popup_card(&b, &cfg, id),
        PluginModal::ThemeInfo(ref fname) => build_theme_info_popup_card(&b, &paths, fname),
    };
    if progress < 0.999 {
        let slide_y = (1.0 - progress) * 20.0;
        let alpha = progress.clamp(0.01, 1.0);
        card = b.style_div(card, |p, st| unsafe {
            write_opt_f32(p, st.opacity, alpha);
            write_edges_px(p, st.margin, slide_y, 0.0, 0.0, 0.0);
        });
    }
    overlay = b.push_div(overlay, card);

    let mut out = std::mem::MaybeUninit::<RawAnyElement>::zeroed();
    b.write_any(overlay, out.as_mut_ptr());
    Some(unsafe { out.assume_init() })
}

fn plugins_restart_required(cfg: &PhencordConfig) -> bool {
    crate::plugins::needs_restart(cfg)
}

fn render_fakenitro_modal_inline(b: &Builder, mut root: RawDiv, cfg: &PhencordConfig) -> RawDiv {
    let is_fav = cfg.favorite_plugins.iter().any(|id| id == "fakenitro");
    let mut modal = b.modal_card(14.0);
    let mut hdr = b.h_row(12.0, true, false);
    hdr = b.push_div(
        hdr,
        b.text_line("FakeNitro", 20.0, Some(700.0), b.pal.text_strong),
    );
    hdr = b.push_div(hdr, b.modal_header_actions("fakenitro", is_fav));
    modal = b.push_div(modal, hdr);
    modal = b.push_div(
        modal,
        b.muted_text(
            "Allows you to send fake emojis/stickers, use nitro themes, and stream in nitro quality",
        ),
    );
    let mut tags = b.h_row_auto(8.0, true);
    for tag in ["Emotes", "Appearance", "Customisation", "Chat"] {
        tags = b.push_div(tags, b.tag_pill(tag));
    }
    modal = b.push_div(modal, tags);
    modal = b.push_div(modal, b.divider());
    modal = append_fakenitro_settings_body(b, modal, cfg);
    modal = b.push_div(modal, b.divider());

    let mut footer = b.h_row(10.0, true, true);
    footer = b.push_button(
        footer,
        b.button(
            "pc-fn-reset-inline",
            "Reset to Defaults",
            BtnVariant::CriticalPrimary,
            BtnSize::Md,
            Action::ResetFakeNitroDefaults,
        ),
    );
    footer = b.push_button(
        footer,
        b.button(
            "pc-fn-close-btn",
            "Close",
            BtnVariant::Primary,
            BtnSize::Md,
            Action::ClosePluginModal,
        ),
    );
    modal = b.push_div(modal, footer);
    root = b.push_div(root, modal);
    root
}

fn render_plugin_info_modal_inline(
    b: &Builder,
    mut root: RawDiv,
    cfg: &PhencordConfig,
    plugin_id: &str,
) -> RawDiv {
    let modal = build_plugin_info_popup_card(b, cfg, plugin_id);
    root = b.push_div(root, modal);
    root
}

fn render_plugins_page(b: &Builder, mut root: RawDiv, cfg: &PhencordConfig) -> RawDiv {
    // When the outer User Settings overlay hook is active, modals float above the full dimmed
    // window in `overlay_detour`, so always render the full Plugins list behind them.
    // Only fall back to in-page rendering if the overlay hook was unavailable.
    if !crate::settings::has_overlay_hook() {
        let active_modal = OPEN_PLUGIN_MODAL
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
            .map(|st| st.modal().clone());
        if let Some(modal) = active_modal {
            return match modal {
                PluginModal::FakeNitro => render_fakenitro_modal_inline(b, root, cfg),
                PluginModal::PluginInfo(id) => render_plugin_info_modal_inline(b, root, cfg, &id),
                PluginModal::ThemeInfo(_) => root,
            };
        }
    }

    // 0. Vencord-style amber Restart required! banner when native patch plugins changed since boot.
    if plugins_restart_required(cfg) {
        root = b.push_div(root, b.restart_required_banner());
    }

    // 1. Compact Plugin Management info row (matches Vencord top card: charcoal #111214, soft border, compact padding)
    let ic = b.sym.icons.as_ref();
    let mut info = b.card(4.0, 12.0, 14.0, b.pal.card_bg, b.pal.card_border);
    let mut info_top = b.h_row(8.0, true, false);
    let mut info_text = b.v_stack(3.0);
    info_text = b.push_div(info_text, b.card_title("Plugin Management"));
    info_text = b.push_div(
        info_text,
        b.body_text("Press the cog wheel or info icon to view settings and details for any plugin."),
    );
    info_top = b.push_div(info_top, info_text);
    let mut info_actions = b.style_div(b.h_row_auto(6.0, false), |p, st| unsafe {
        write_opt_f32(p, st.flex_shrink, 0.0);
    });
    info_actions = b.push_button(
        info_actions,
        b.button_with_icon(
            "pc-pl-folder",
            "Folder",
            ic.map(|i| i.folder),
            BtnVariant::Secondary,
            BtnSize::Sm,
            Action::OpenPluginsDir,
        ),
    );
    info_actions = b.push_button(
        info_actions,
        b.button_with_icon(
            "pc-pl-reload",
            "Reload",
            ic.map(|i| i.retry),
            BtnVariant::Secondary,
            BtnSize::Sm,
            Action::ReloadAll,
        ),
    );
    info_top = b.push_div(info_top, info_actions);
    info = b.push_div(info, info_top);
    root = b.push_div(root, info);

    // 2. Filters section (1-to-1 Vencord layout: full-width Search input + 1fr 1fr Show All | Filter by Tags)
    let filter = *PLUGIN_FILTER
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let active_tag = PLUGIN_TAG_FILTER
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone();
    let query = native_input::plugin_search_query()
        .trim()
        .to_ascii_lowercase();
    let matches_query = |name: &str, id: &str, desc: &str, authors: &[&str], tags: &[&str]| -> bool {
        query.is_empty()
            || name.to_ascii_lowercase().contains(&query)
            || id.to_ascii_lowercase().contains(&query)
            || desc.to_ascii_lowercase().contains(&query)
            || authors
                .iter()
                .any(|a| a.to_ascii_lowercase().contains(&query))
            || tags.iter().any(|t| t.to_ascii_lowercase().contains(&query))
    };
    let matches_tag = |tags: &[&str]| -> bool {
        active_tag == "all" || tags.iter().any(|t| t.eq_ignore_ascii_case(&active_tag))
    };

    let mut filters_sec = b.v_stack(8.0);
    filters_sec = b.push_div(filters_sec, b.section_heading("Filters"));
    let mut filter_col = b.v_stack(10.0);
    filter_col = b.push_div(
        filter_col,
        b.text_input(InputField::PluginSearch, "", "Search for a plugin"),
    );

    let filter_val = match filter {
        PluginFilter::All => "all",
        PluginFilter::Enabled => "enabled",
        PluginFilter::Disabled => "disabled",
    };
    let filter_opts = vec![
        ("all".to_owned(), "Show All".to_owned()),
        ("enabled".to_owned(), "Show Enabled".to_owned()),
        ("disabled".to_owned(), "Show Disabled".to_owned()),
    ];
    let mut tag_opts = Vec::with_capacity(crate::plugins::api::ALL_PLUGIN_TAGS.len() + 1);
    tag_opts.push(("all".to_owned(), "Filter by Tags".to_owned()));
    for &tag in crate::plugins::api::ALL_PLUGIN_TAGS {
        tag_opts.push((tag.to_owned(), tag.to_owned()));
    }
    let mut controls_row = b.h_row(12.0, false, false);
    let left_half = if let Some(sel) = b.native_select(
        "pc-pl-filter-sel",
        "Show All",
        filter_val,
        &filter_opts,
        Action::SelectPluginFilter,
    ) {
        b.make_flex_col_slot(sel, 0.5, None)
    } else {
        b.make_flex_col_slot(b.raw_div(), 0.5, None)
    };
    let right_half = if let Some(sel) = b.native_select(
        "pc-pl-tag-sel",
        "Filter by Tags",
        &active_tag,
        &tag_opts,
        Action::SelectPluginTag,
    ) {
        b.make_flex_col_slot(sel, 0.5, None)
    } else {
        b.make_flex_col_slot(b.raw_div(), 0.5, None)
    };
    controls_row = b.push_div(controls_row, left_half);
    controls_row = b.push_div(controls_row, right_half);
    filter_col = b.push_div(filter_col, controls_row);
    filters_sec = b.push_div(filters_sec, filter_col);
    root = b.push_div(root, filters_sec);

    // 3. Plugins 2-column grid (ALL registered native plugins + any user custom QuickJS plugins)
    let is_fav = |pid: &str| {
        let cid = crate::plugins::canonical_plugin_id(pid);
        cfg.favorite_plugins
            .iter()
            .any(|f| crate::plugins::canonical_plugin_id(f) == cid)
    };

    struct CardEntry {
        sort_key: String,
        fav: bool,
        card: RawDiv,
    }

    let mut entries: Vec<CardEntry> = Vec::new();
    let all_specs = crate::plugins::all_specs_including_fakenitro();

    for spec in &all_specs {
        if spec.required || spec.hidden {
            continue;
        }
        let enabled = crate::plugins::is_enabled(cfg, spec);
        let status_ok = match filter {
            PluginFilter::All => true,
            PluginFilter::Enabled => enabled,
            PluginFilter::Disabled => !enabled,
        };
        if !status_ok
            || !matches_query(spec.name, spec.id, spec.description, spec.authors, spec.tags)
            || !matches_tag(spec.tags)
        {
            continue;
        }
        let is_fakenitro = spec.id == crate::plugins::FAKENITRO_SPEC.id;
        let has_settings = is_fakenitro || !spec.settings.is_empty();
        let toggle_action = if is_fakenitro {
            Action::ToggleFakeNitro
        } else {
            Action::TogglePlugin(spec.id.to_owned())
        };
        let open_action = if is_fakenitro {
            Action::OpenFakeNitroSettings
        } else {
            Action::OpenPluginInfo(spec.id.to_owned())
        };
        let card = b.vencord_plugin_card(
            spec.id,
            spec.name,
            spec.description,
            enabled,
            has_settings,
            toggle_action,
            open_action,
            None,
        );
        entries.push(CardEntry {
            sort_key: spec.name.to_ascii_lowercase(),
            fav: is_fav(spec.id),
            card,
        });
    }

    // Include any user-added custom QuickJS plugins that don't duplicate a built-in native plugin.
    let statuses = PluginRuntime::global().statuses();
    for pl in statuses {
        let cid = crate::plugins::canonical_plugin_id(&pl.id);
        if crate::plugins::find_spec(cid).is_some() {
            continue;
        }
        let enabled = cfg.plugins.get(&pl.id).copied().unwrap_or(pl.enabled);
        let status_ok = match filter {
            PluginFilter::All => true,
            PluginFilter::Enabled => enabled,
            PluginFilter::Disabled => !enabled,
        };
        let title = if pl.name.is_empty() {
            pl.id.as_str()
        } else {
            pl.name.as_str()
        };
        let desc = pl
            .description
            .as_deref()
            .filter(|s| !s.is_empty())
            .unwrap_or("Custom user plugin");
        let tags: &[&str] = &["Utility"];
        if !status_ok || !matches_query(title, &pl.id, desc, &[], tags) || !matches_tag(tags) {
            continue;
        }
        let card = b.vencord_plugin_card(
            &pl.id,
            title,
            desc,
            enabled,
            false,
            Action::TogglePlugin(pl.id.clone()),
            Action::OpenPluginInfo(pl.id.clone()),
            pl.last_error.as_deref(),
        );
        entries.push(CardEntry {
            sort_key: title.to_ascii_lowercase(),
            fav: is_fav(&pl.id),
            card,
        });
    }

    // 1-to-1 Vencord sort order: Favorites pinned first, then alphabetical by display name.
    entries.sort_by(|a, b| b.fav.cmp(&a.fav).then_with(|| a.sort_key.cmp(&b.sort_key)));

    root = b.push_div(root, b.section_heading("Plugins"));
    if entries.is_empty() {
        let mut empty_card = b.dark_card(4.0);
        empty_card = b.push_div(empty_card, b.muted_text("No plugins match the current filter."));
        root = b.push_div(root, empty_card);
    } else {
        let cards: Vec<RawDiv> = entries.into_iter().map(|e| e.card).collect();
        root = b.push_div(root, b.two_col_grid(cards, None));
    }

    root = b.push_div(root, b.divider());

    // 4. Required Plugins (always-on core modules from registry, sorted alphabetically, matching Vencord)
    root = b.push_div(root, b.section_heading("Required Plugins"));
    let mut req_specs: Vec<_> = all_specs
        .into_iter()
        .filter(|s| s.required && !s.hidden)
        .filter(|s| matches_query(s.name, s.id, s.description, s.authors, s.tags))
        .collect();
    req_specs.sort_by_key(|s| s.name.to_ascii_lowercase());

    let mut req_cards = Vec::with_capacity(req_specs.len());
    for spec in req_specs {
        req_cards.push(b.vencord_plugin_card(
            &format!("req-{}", spec.id),
            spec.name,
            spec.description,
            true,
            !spec.settings.is_empty(),
            Action::Noop,
            Action::OpenPluginInfo(spec.id.to_owned()),
            None,
        ));
    }
    if req_cards.is_empty() {
        root = b.push_div(root, b.muted_text("No plugins meet the search criteria."));
    } else {
        root = b.push_div(root, b.two_col_grid(req_cards, Some(0.62)));
    }

    root
}

fn render_themes_page(b: &Builder, mut root: RawDiv, paths: &PhencordPaths, cfg: &PhencordConfig) -> RawDiv {
    let subtab = *THEMES_SUBTAB
        .lock()
        .unwrap_or_else(PoisonError::into_inner);

    // 1. 1-to-1 Vencord borderless text sub-tabs (no full-width gray border, gap 36px, white active text + 2px blurple bar)
    let mut tab_bar_wrap = b.v_stack(0.0);
    let mut tab_row = b.h_row(36.0, false, false);
    for (idx, lbl, active) in [
        (0u8, "Local Themes", subtab == ThemesSubTab::Local),
        (1u8, "Online Themes", subtab == ThemesSubTab::Online),
    ] {
        let mut item = b.flex_col(b.flex(b.raw_div()));
        item = b.style_div(item, |p, st| unsafe {
            write_edges_px(p, st.padding, 2.0, 0.0, 10.0, 0.0);
            if active {
                write_edges_px(p, st.border_widths, 0.0, 0.0, 2.0, 0.0);
                write_opt_hsla(p, st.border_color, TAB_ACTIVE_LINE);
            }
            *p.add(st.mouse_cursor) = CURSOR_POINTER;
        });
        item = b.push_div(
            item,
            b.text_line(
                lbl,
                15.0,
                Some(if active { 600.0 } else { 500.0 }),
                if active {
                    b.pal.text_strong
                } else {
                    b.pal.text_muted
                },
            ),
        );
        item = b.on_mouse_down_action(item, Action::SetThemesSubTab(idx));
        tab_row = b.push_div(tab_row, item);
    }
    tab_bar_wrap = b.push_div(tab_bar_wrap, tab_row);
    root = b.push_div(root, tab_bar_wrap);

    // Common Theme Performance amber warning card
    root = b.push_div(
        root,
        b.warning_card(
            Some("Theme Performance"),
            "Themes and custom CSS have the potential to cause visual issues or lag! If you experience issues, try disabling your themes and QuickCSS to see if they're the cause.",
        ),
    );

    match subtab {
        ThemesSubTab::Local => {
            // Find Themes card (white hyphens + clean blue links + crisp body text, 1-to-1 with Vencord)
            let mut find_card = b.dark_card(4.0);
            find_card = b.push_div(find_card, b.card_title("Find Themes:"));
            for link_lbl in ["BetterDiscord theme list", "GitHub"] {
                let mut lrow = b.h_row_auto(0.0, false);
                lrow = b.push_div(lrow, b.body_text("- "));
                lrow = b.push_div(lrow, b.link_text(link_lbl));
                find_card = b.push_div(find_card, lrow);
            }
            find_card = b.push_div(
                find_card,
                b.body_text("To use themes, download a .theme.css file, drop it in your themes folder and click \"Load missing Themes\"."),
            );
            root = b.push_div(root, find_card);

            // External Resources card (present in Vencord Local Themes right between Find Themes and Local Themes)
            let mut ext_card = b.dark_card(4.0);
            ext_card = b.push_div(ext_card, b.card_title("External Resources"));
            ext_card = b.push_div(
                ext_card,
                b.body_text("For security reasons, external assets in local themes only load from trusted hosts or local files inside your Phencord folder."),
            );
            root = b.push_div(root, ext_card);

            // Local Themes quick action bar (exact Vencord `QuickAction.css`: flat borderless buttons, native icons)
            let ic = b.sym.icons.as_ref();
            let mut local_sec = b.v_stack(8.0);
            local_sec = b.push_div(local_sec, b.section_heading("Local Themes"));
            let mut bar = b.card(0.0, 8.0, 8.0, b.pal.card_bg, b.pal.card_border);
            let mut brow = b.h_row(8.0, false, false);
            brow = b.push_div(
                brow,
                b.quick_action_slot("pc-th-open", "Open Themes Folder", ic.map(|i| i.folder), Action::OpenThemesDir, 0.333),
            );
            brow = b.push_div(
                brow,
                b.quick_action_slot("pc-th-load", "Load missing Themes", ic.map(|i| i.retry), Action::ReloadAll, 0.333),
            );
            brow = b.push_div(
                brow,
                b.quick_action_slot("pc-th-qcss", "Edit QuickCSS", ic.map(|i| i.pencil_sparkle), Action::EditQuickCss, 0.333),
            );
            bar = b.push_div(bar, brow);
            local_sec = b.push_div(local_sec, bar);
            root = b.push_div(root, local_sec);

            // Local .theme.css 2-column card grid (cached metadata — zero disk I/O per frame)
            let theme_files = cached_local_themes(paths);

            if theme_files.is_empty() {
                let mut empty = b.dark_card(4.0);
                empty = b.push_div(
                    empty,
                    b.body_text("No local .theme.css files found yet. Drop a theme file into the Themes folder."),
                );
                root = b.push_div(root, empty);
            } else {
                let mut cards = Vec::with_capacity(theme_files.len());
                for item in theme_files.iter() {
                    let fname = item.fname.as_str();
                    let active = cfg.active_theme.as_deref() == Some(fname);
                    let meta = &item.meta;
                    let display_name = if meta.name.is_empty() {
                        fname.trim_end_matches(".theme.css").to_owned()
                    } else {
                        meta.name.clone()
                    };
                    let desc = meta
                        .description
                        .clone()
                        .unwrap_or_else(|| format!("Local theme file ({fname})"));
                    let mut card = b.card(8.0, 14.0, 12.0, b.pal.card_bg, b.pal.card_border);
                    let mut top = b.h_row(8.0, true, false);
                    let title_div = b.style_div(
                        b.text_line(&display_name, 15.0, Some(700.0), b.pal.text_strong),
                        |p, st| unsafe {
                            write_opt_f32(p, st.flex_grow, 1.0);
                            write_opt_f32(p, st.flex_shrink, 1.0);
                            write_width(p, st.min_size, gpui_px(0.0));
                        },
                    );
                    top = b.push_div(top, title_div);
                    let mut right = b.style_div(b.h_row_auto(14.5, false), |p, st| unsafe {
                        write_opt_f32(p, st.flex_shrink, 0.0);
                    });
                    right = b.push_button(
                        right,
                        b.with_custom_icon_size(
                            b.icon_button_styled(
                                &format!("pc-th-info-{fname}"),
                                ic.map(|i| i.info),
                                "ⓘ",
                                "Theme info",
                                24.0,
                                None,
                                Some(FG_ICON_MUTED),
                                Action::OpenThemeInfo(fname.to_owned()),
                            ),
                            CARD_ICON_PX,
                        ),
                    );
                    right = b.push_div(
                        right,
                        b.bare_switch(
                            &format!("pc-th-file-{fname}"),
                            active,
                            Action::ToggleTheme(fname.to_owned()),
                        ),
                    );
                    top = b.push_div(top, right);
                    card = b.push_div(card, top);
                    card = b.push_div(card, b.muted_text(&desc));
                    let byline = match (&meta.author, &meta.version) {
                        (Some(a), Some(v)) => format!("by {a}  |  v{v}"),
                        (Some(a), None) => format!("by {a}"),
                        (None, Some(v)) => format!("v{v}  |  {fname}"),
                        (None, None) => fname.to_owned(),
                    };
                    card = b.push_div(card, b.text_line(&byline, 11.5, None, b.pal.text_muted));
                    cards.push(card);
                }
                root = b.push_div(root, b.two_col_grid(cards, None));
            }

            // Background Wallpaper card (100% native file picker + Mana::Select dropdowns inside Discord!)
            let open_sel = *OPEN_SELECT
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            let mut wp_sec = b.v_stack(8.0);
            wp_sec = b.push_div(wp_sec, b.section_heading("Background Wallpaper"));
            let mut wp_card = b.dark_card(12.0);
            let wp_file = cfg
                .backdrop
                .image
                .as_deref()
                .filter(|s| !s.is_empty())
                .unwrap_or("None selected");
            wp_card = b.push_div(
                wp_card,
                b.switch_row(
                    "pc-th-backdrop",
                    "Enable Background Wallpaper",
                    &format!("Image: {wp_file}"),
                    cfg.backdrop.enabled,
                    Action::ToggleBackdrop,
                ),
            );
            let mut wp_btns = b.h_row(10.0, false, true);
            wp_btns = b.push_button(
                wp_btns,
                b.button(
                    "pc-wp-choose",
                    "Choose Image...",
                    BtnVariant::Primary,
                    BtnSize::Sm,
                    Action::ChooseWallpaperImage,
                ),
            );
            if cfg.backdrop.image.as_deref().is_some_and(|s| !s.is_empty()) {
                wp_btns = b.push_button(
                    wp_btns,
                    b.button(
                        "pc-wp-clear",
                        "Clear",
                        BtnVariant::CriticalPrimary,
                        BtnSize::Sm,
                        Action::ClearWallpaperImage,
                    ),
                );
            }
            wp_btns = b.push_button(
                wp_btns,
                b.button(
                    "pc-wp-dir",
                    "Open Backgrounds Folder",
                    BtnVariant::Secondary,
                    BtnSize::Sm,
                    Action::OpenBackgroundsDir,
                ),
            );
            wp_card = b.push_div(wp_card, wp_btns);

            // Native 2x2 Discord Mana::Select controls: Blur, Dim, Surface Opacity, Fit Mode
            let blur_px = cfg.backdrop.blur.round() as u16;
            let dim_pct = (cfg.backdrop.dim * 100.0).round() as u16;
            let op_pct = (cfg.backdrop.surface_opacity * 100.0).round() as u16;
            let (fit_val, fit_lbl) = match cfg.backdrop.fit {
                BackdropFit::Cover => ("cover", "Cover"),
                BackdropFit::Contain => ("contain", "Contain"),
                BackdropFit::Stretch => ("stretch", "Stretch"),
            };

            let mut blur_box = b.v_stack(6.0);
            blur_box = b.push_div(blur_box, b.muted_text("Blur"));
            let blur_native_opts: Vec<(String, String)> = [0u16, 4, 8, 12, 18, 24]
                .into_iter()
                .map(|v| (v.to_string(), format!("{v}px")))
                .collect();
            let blur_sel = b
                .native_select(
                    "pc-wp-blur",
                    "Blur",
                    &blur_px.to_string(),
                    &blur_native_opts,
                    Action::SelectWallpaperBlur,
                )
                .unwrap_or_else(|| {
                    b.select_dropdown(
                        "pc-wp-blur",
                        3,
                        open_sel == OpenSelect::WallpaperBlur,
                        &format!("{blur_px}px"),
                        [0u16, 4, 8, 12, 18, 24]
                            .into_iter()
                            .map(|v| (format!("{v}px"), blur_px == v, Action::SetWallpaperBlur(v)))
                            .collect(),
                    )
                });
            blur_box = b.push_div(blur_box, blur_sel);

            let mut dim_box = b.v_stack(6.0);
            dim_box = b.push_div(dim_box, b.muted_text("Dim"));
            let dim_native_opts: Vec<(String, String)> = [0u16, 15, 25, 35, 50, 65, 80]
                .into_iter()
                .map(|v| (v.to_string(), format!("{v}%")))
                .collect();
            let dim_sel = b
                .native_select(
                    "pc-wp-dim",
                    "Dim",
                    &dim_pct.to_string(),
                    &dim_native_opts,
                    Action::SelectWallpaperDim,
                )
                .unwrap_or_else(|| {
                    b.select_dropdown(
                        "pc-wp-dim",
                        4,
                        open_sel == OpenSelect::WallpaperDim,
                        &format!("{dim_pct}%"),
                        [0u16, 15, 25, 35, 50, 65, 80]
                            .into_iter()
                            .map(|v| (format!("{v}%"), dim_pct == v, Action::SetWallpaperDim(v)))
                            .collect(),
                    )
                });
            dim_box = b.push_div(dim_box, dim_sel);

            let mut op_box = b.v_stack(6.0);
            op_box = b.push_div(op_box, b.muted_text("Surface Opacity"));
            let op_native_opts: Vec<(String, String)> = [45u16, 60, 72, 85, 92, 100]
                .into_iter()
                .map(|v| (v.to_string(), format!("{v}%")))
                .collect();
            let op_sel = b
                .native_select(
                    "pc-wp-op",
                    "Surface Opacity",
                    &op_pct.to_string(),
                    &op_native_opts,
                    Action::SelectWallpaperOpacity,
                )
                .unwrap_or_else(|| {
                    b.select_dropdown(
                        "pc-wp-op",
                        5,
                        open_sel == OpenSelect::WallpaperOpacity,
                        &format!("{op_pct}%"),
                        [45u16, 60, 72, 85, 92, 100]
                            .into_iter()
                            .map(|v| (format!("{v}%"), op_pct == v, Action::SetWallpaperOpacity(v)))
                            .collect(),
                    )
                });
            op_box = b.push_div(op_box, op_sel);

            let mut fit_box = b.v_stack(6.0);
            fit_box = b.push_div(fit_box, b.muted_text("Fit Mode"));
            let fit_native_opts = vec![
                ("cover".to_owned(), "Cover".to_owned()),
                ("contain".to_owned(), "Contain".to_owned()),
                ("stretch".to_owned(), "Stretch".to_owned()),
            ];
            let fit_sel = b
                .native_select(
                    "pc-wp-fit",
                    "Fit Mode",
                    fit_val,
                    &fit_native_opts,
                    Action::SelectWallpaperFit,
                )
                .unwrap_or_else(|| {
                    b.select_dropdown(
                        "pc-wp-fit",
                        6,
                        open_sel == OpenSelect::WallpaperFit,
                        fit_lbl,
                        vec![
                            ("Cover".to_owned(), cfg.backdrop.fit == BackdropFit::Cover, Action::SetWallpaperFit(0)),
                            ("Contain".to_owned(), cfg.backdrop.fit == BackdropFit::Contain, Action::SetWallpaperFit(1)),
                            ("Stretch".to_owned(), cfg.backdrop.fit == BackdropFit::Stretch, Action::SetWallpaperFit(2)),
                        ],
                    )
                });
            fit_box = b.push_div(fit_box, fit_sel);

            wp_card = b.push_div(wp_card, b.two_col_grid(vec![blur_box, dim_box, op_box, fit_box], None));
            wp_sec = b.push_div(wp_sec, wp_card);
            root = b.push_div(root, wp_sec);
        }
        ThemesSubTab::Online => {
            root = b.push_div(
                root,
                b.warning_card(
                    None,
                    "This section is for advanced users. If you are having difficulties using it, use the Local Themes tab instead.",
                ),
            );
            let mut hint = b.dark_card(4.0);
            hint = b.push_div(hint, b.card_title("Paste links to css files here"));
            hint = b.push_div(hint, b.body_text("One link per line"));
            hint = b.push_div(
                hint,
                b.body_text("You can prefix lines with @light or @dark to toggle them based on your Discord theme"),
            );
            hint = b.push_div(
                hint,
                b.body_text("Make sure to use direct links to files (raw or github.io)!"),
            );
            root = b.push_div(root, hint);

            let mut on_sec = b.v_stack(8.0);
            on_sec = b.push_div(on_sec, b.section_heading("Online Themes"));

            // 1-to-1 Vencord full-width multi-line textarea (`Enter Theme Links...`, auto-saved line by line)
            let saved_joined = cfg.online_themes.join("\n");
            on_sec = b.push_div(
                on_sec,
                b.text_area(
                    InputField::OnlineThemeUrl,
                    &saved_joined,
                    "Enter Theme Links...",
                    240.0,
                ),
            );
            if !cfg.online_themes.is_empty() {
                let mut btns = b.h_row(10.0, false, true);
                btns = b.push_button(
                    btns,
                    b.button("pc-on-sync", "Sync Online Themes", BtnVariant::Primary, BtnSize::Md, Action::SyncOnlineThemes),
                );
                on_sec = b.push_div(on_sec, btns);
            }
            root = b.push_div(root, on_sec);
        }
    }

    root
}

fn render_updater_page(b: &Builder, mut root: RawDiv, cfg: &PhencordConfig) -> RawDiv {
    root = b.push_div(
        root,
        b.switch_row(
            "pc-upd-auto",
            "Automatically update",
            "Automatically check for Phencord updates on startup",
            cfg.updates.auto_check,
            Action::ToggleAutoUpdate,
        ),
    );
    root = b.push_div(
        root,
        b.switch_row(
            "pc-upd-notify",
            "Get notified when an update is available",
            "Show a notification toast when a Phencord update is available",
            cfg.updates.notify_on_update,
            Action::ToggleNotifyOnUpdate,
        ),
    );

    let channel = UpdateChannel::parse(&cfg.updates.channel);
    let open_sel = *OPEN_SELECT
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let mut ch_sec = b.v_stack(6.0);
    ch_sec = b.push_div(ch_sec, b.section_heading("Release Channel"));
    ch_sec = b.push_div(
        ch_sec,
        b.body_text("Choose Stable for official releases, Beta for versioned prereleases (vX.Y.Z-beta.N), or Nightly for rolling builds from main."),
    );
    let ch_opts = vec![
        ("stable".to_owned(), "Stable".to_owned()),
        ("beta".to_owned(), "Beta".to_owned()),
        ("nightly".to_owned(), "Nightly".to_owned()),
    ];
    let ch_sel = b
        .native_select(
            "pc-upd-channel",
            "Release Channel",
            channel.as_str(),
            &ch_opts,
            Action::SelectUpdateChannel,
        )
        .unwrap_or_else(|| {
            b.select_dropdown(
                "pc-upd-channel",
                7,
                open_sel == OpenSelect::UpdateChannel,
                channel.label(),
                vec![
                    ("Stable".to_owned(), channel == UpdateChannel::Stable, Action::SetUpdateChannel(0)),
                    ("Beta".to_owned(), channel == UpdateChannel::Beta, Action::SetUpdateChannel(1)),
                    ("Nightly".to_owned(), channel == UpdateChannel::Nightly, Action::SetUpdateChannel(2)),
                ],
            )
        });
    ch_sec = b.push_div(ch_sec, ch_sel);
    root = b.push_div(root, ch_sec);

    let build_tag = if BUILD_COMMIT.is_empty() {
        format!("v{CURRENT_VERSION} · {BUILD_CHANNEL}")
    } else {
        format!("v{CURRENT_VERSION} · {BUILD_CHANNEL} · {BUILD_COMMIT}")
    };
    let mut repo_sec = b.v_stack(6.0);
    repo_sec = b.push_div(repo_sec, b.section_heading("Repo"));
    let mut repo_line = b.h_row_auto(0.0, false);
    repo_line = b.push_div(repo_line, b.link_text(&cfg.updates.github_repo));
    repo_line = b.push_div(repo_line, b.body_text(" ("));
    repo_line = b.push_div(repo_line, b.link_text(&build_tag));
    repo_line = b.push_div(repo_line, b.body_text(")"));
    repo_sec = b.push_div(repo_sec, repo_line);
    root = b.push_div(root, repo_sec);

    root = b.push_div(root, b.divider());

    let banner = current_banner();
    let channel_mismatch = !BUILD_CHANNEL.eq_ignore_ascii_case("local")
        && !BUILD_CHANNEL.eq_ignore_ascii_case(channel.as_str());
    let can_install_update = banner.kind != UpdateKind::UpToDate || channel_mismatch;
    let status_line = match banner.kind {
        UpdateKind::UpToDate if channel_mismatch => format!(
            "Running {BUILD_CHANNEL} build; click Switch to {} to install the latest {} release.",
            channel.label(),
            channel.label()
        ),
        UpdateKind::UpToDate => "Up to Date!".to_owned(),
        UpdateKind::NewRelease => banner
            .message
            .unwrap_or_else(|| "A newer Phencord release is available.".to_owned()),
        UpdateKind::PhoenixUpdated => banner
            .message
            .unwrap_or_else(|| "Discord Phoenix updated — some hooks need a Phencord update.".to_owned()),
    };

    let mut upd_sec = b.v_stack(10.0);
    upd_sec = b.push_div(upd_sec, b.section_heading("Updates"));
    upd_sec = b.push_div(upd_sec, b.body_text(&status_line));
    let mut btn_row = b.h_row(10.0, false, true);
    if can_install_update {
        let install_label = if channel_mismatch {
            format!("Switch to {}", channel.label())
        } else {
            "Update Now".to_owned()
        };
        btn_row = b.push_button(
            btn_row,
            b.button(
                "pc-upd-install",
                &install_label,
                BtnVariant::Primary,
                BtnSize::Md,
                Action::InstallUpdate,
            ),
        );
    }
    btn_row = b.push_button(
        btn_row,
        b.button(
            "pc-upd-check",
            "Check for Updates",
            if can_install_update {
                BtnVariant::Secondary
            } else {
                BtnVariant::Primary
            },
            BtnSize::Md,
            Action::CheckUpdates,
        ),
    );
    upd_sec = b.push_div(upd_sec, btn_row);
    root = b.push_div(root, upd_sec);

    root
}

fn render_cloud_page(b: &Builder, mut root: RawDiv, cfg: &PhencordConfig) -> RawDiv {
    let ic = b.sym.icons.as_ref();
    let cloud_on = cfg.cloud.enabled;

    let mut intro = b.v_stack(6.0);
    intro = b.push_div(intro, b.major_heading("Cloud Integrations"));
    intro = b.push_div(
        intro,
        b.body_text("Phencord supports self-hosted cloud sync to keep your settings synchronized across devices. Point Backend URL to your own JSON sync endpoint."),
    );
    root = b.push_div(root, intro);

    root = b.push_div(
        root,
        b.switch_row(
            "pc-cld-enable",
            "Enable Cloud Integrations",
            "This will request authorisation if you have not yet set up cloud integrations",
            cloud_on,
            Action::ToggleCloudEnabled,
        ),
    );

    // Backend URL native in-Discord text input + full-width blurple Reauthorise button (1-to-1 with Vencord)
    let mut backend_sec = b.v_stack(8.0);
    backend_sec = b.push_div(backend_sec, b.section_heading("Backend URL"));
    backend_sec = b.push_div(
        backend_sec,
        b.body_text("Which backend to use when using cloud integrations"),
    );
    backend_sec = b.push_div(
        backend_sec,
        b.text_input(
            InputField::CloudBackendUrl,
            cfg.cloud.backend_url.trim(),
            "https://your-sync-server.example/settings",
        ),
    );
    let mut reauth_wrap = b.v_stack(0.0);
    if !cloud_on {
        reauth_wrap = b.style_div(reauth_wrap, |p, st| unsafe {
            write_opt_f32(p, st.opacity, 0.5);
        });
    }
    reauth_wrap = b.push_button(
        reauth_wrap,
        b.button_with_icon(
            "pc-cld-reauth",
            "Reauthorise",
            ic.map(|i| i.retry),
            BtnVariant::Primary,
            BtnSize::Md,
            Action::CloudReauthorise,
        ),
    );
    backend_sec = b.push_div(backend_sec, reauth_wrap);
    root = b.push_div(root, backend_sec);

    root = b.push_div(root, b.divider());

    // Settings Sync section (dimmed when Cloud Integrations is OFF, 1-to-1 with Vencord Cloud!)
    let mut sync_sec = b.v_stack(12.0);
    sync_sec = b.push_div(sync_sec, b.major_heading("Settings Sync"));

    let mut sync_controls = b.v_stack(12.0);
    if !cloud_on {
        sync_controls = b.style_div(sync_controls, |p, st| unsafe {
            write_opt_f32(p, st.opacity, 0.5);
        });
    }
    sync_controls = b.push_div(
        sync_controls,
        b.switch_row(
            "pc-cld-sync",
            "Enable Settings Sync",
            "Save your Phencord settings to the cloud so you can easily keep them the same on all your devices",
            cfg.cloud.sync_enabled,
            Action::ToggleCloudSync,
        ),
    );

    // Sync Rules for This Device + native Mana::Select
    let mut rules_sec = b.v_stack(6.0);
    rules_sec = b.push_div(rules_sec, b.section_heading("Sync Rules for This Device"));
    rules_sec = b.push_div(
        rules_sec,
        b.body_text("Choose how settings sync should behave on this device"),
    );
    let sync_opts = vec![
        ("both".to_owned(), "Two-way sync (changes go both directions)".to_owned()),
        ("push".to_owned(), "Upload only (push from this device)".to_owned()),
        ("pull".to_owned(), "Download only (pull to this device)".to_owned()),
    ];
    let sync_dir = match cfg.cloud.sync_direction.as_str() {
        "push" => "push",
        "pull" => "pull",
        _ => "both",
    };
    if let Some(sel) = b.native_select(
        "pc-cld-sync-dir",
        "Two-way sync (changes go both directions)",
        sync_dir,
        &sync_opts,
        Action::SelectCloudSyncDirection,
    ) {
        rules_sec = b.push_div(rules_sec, sel);
    }
    sync_controls = b.push_div(sync_controls, rules_sec);

    let mut sync_btns = b.h_row(12.0, false, false);
    sync_btns = b.push_div(
        sync_btns,
        b.button_slot_icon("pc-cld-up", "Upload Settings", ic.map(|i| i.cloud_upload), BtnVariant::Active, BtnSize::Md, Action::CloudUpload, 0.5),
    );
    sync_btns = b.push_div(
        sync_btns,
        b.button_slot_icon("pc-cld-down", "Download Settings", ic.map(|i| i.cloud_download), BtnVariant::CriticalPrimary, BtnSize::Md, Action::CloudDownload, 0.5),
    );
    sync_controls = b.push_div(sync_controls, sync_btns);
    sync_sec = b.push_div(sync_sec, sync_controls);
    root = b.push_div(root, sync_sec);

    root = b.push_div(root, b.divider());

    // Reset Cloud Data section
    let mut reset_sec = b.v_stack(10.0);
    reset_sec = b.push_div(reset_sec, b.section_heading("Reset Cloud Data"));
    let mut reset_row = b.h_row(12.0, false, true);
    reset_row = b.push_button(
        reset_row,
        b.button("pc-cld-reset", "Clear Cloud Settings", BtnVariant::CriticalPrimary, BtnSize::Md, Action::CloudReset),
    );
    reset_sec = b.push_div(reset_sec, reset_row);
    root = b.push_div(root, reset_sec);

    root
}

fn render_backup_page(b: &Builder, mut root: RawDiv) -> RawDiv {
    // 1. Warm Copper-Amber Warning Card
    root = b.push_div(
        root,
        b.warning_card(
            Some("Warning"),
            "Importing a settings file will overwrite your current settings.",
        ),
    );

    // 2. Description
    root = b.push_div(
        root,
        b.body_text(
            "You can import and export your Phencord settings as a JSON file. This allows you to easily transfer your settings to another device, or recover your settings after reinstalling Phencord or Discord.",
        ),
    );

    // 3. Settings Export contains list (exact Vencord em-dash list + tight rhythm)
    let mut contains = b.v_stack(3.0);
    contains = b.push_div(contains, b.card_title("Settings Export contains:"));
    contains = b.push_div(contains, b.body_text("— Custom QuickCSS"));
    contains = b.push_div(contains, b.body_text("— Theme Links & Wallpaper Settings"));
    contains = b.push_div(contains, b.body_text("— Plugin Settings"));
    root = b.push_div(root, contains);

    // 4. Side-by-side Primary buttons: Import Settings | Export Settings
    let mut btns = b.h_row(12.0, false, true);
    btns = b.push_button(
        btns,
        b.button("pc-bk-import", "Import Settings", BtnVariant::Primary, BtnSize::Md, Action::ImportSettings),
    );
    btns = b.push_button(
        btns,
        b.button("pc-bk-export", "Export Settings", BtnVariant::Primary, BtnSize::Md, Action::ExportSettings),
    );
    root = b.push_div(root, btns);

    root
}

/// Renders the currently selected Phencord settings tab natively into Discord's `sret: *mut RawAnyElement`.
pub fn render_phencord_page(sret: *mut RawAnyElement) -> bool {
    let Some(sym) = SYMBOLS.get() else {
        return false;
    };
    let b = Builder::new(sym);
    let Ok(paths) = PhencordPaths::resolve() else {
        return false;
    };
    let cfg = cached_config(&paths);

    let mut root = b.flex_col(b.flex(b.raw_div()));
    root = b.style_div(root, |p, st| unsafe {
        write_gap(p, st.gap, 14.0, 14.0);
        // Expand symmetrically inside Phoenix's centered 627pt settings column to match
        // Vencord's ~697pt content width (two 340pt plugin cards + 16pt gap).
        write_edges_px(p, st.margin, 0.0, -35.0, 0.0, -35.0);
        // Breathing room at bottom of scrollable settings pane.
        write_edges_px(p, st.padding, 0.0, 0.0, 44.0, 0.0);
    });

    let tab = selected_tab();
    if let Some(note) = active_notice_for(tab) {
        root = b.push_div(root, b.notice_card(&note));
    }

    root = match tab {
        Tab::General => render_general_page(&b, root, &cfg),
        Tab::Plugins => render_plugins_page(&b, root, &cfg),
        Tab::Themes => render_themes_page(&b, root, &paths, &cfg),
        Tab::Updater => render_updater_page(&b, root, &cfg),
        Tab::Cloud => render_cloud_page(&b, root, &cfg),
        Tab::Backup => render_backup_page(&b, root),
    };

    b.write_any(root, sret);
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mouse_down_box_vtables_have_zero_size_to_skip_discord_dealloc() {
        assert_eq!(BACKDROP_MD_VTBL.size, 0);
        assert_eq!(RESTART_MD_VTBL.size, 0);
        assert_eq!(ACTION_MD_VTBL.size, 0);
    }

    #[test]
    fn shared_string_decodes_inline_static_arc_and_none() {
        // Static (tag 0x18)
        let s = SharedString::from_static("48");
        assert_eq!(unsafe { shared_string_to_str(&raw const s) }, Some("48"));

        // Inline (tag <= 0x17)
        #[repr(C, align(8))]
        struct InlineRaw([u8; 24]);
        let mut raw = InlineRaw([0u8; 24]);
        raw.0[0] = 3;
        raw.0[1..4].copy_from_slice(b"160");
        assert_eq!(
            unsafe { shared_string_to_str(raw.0.as_ptr().cast::<SharedString>()) },
            Some("160")
        );

        // Arc<str> (tag 0x19, 16-byte strong/weak header before UTF-8 payload)
        #[repr(C, align(8))]
        struct FakeArc {
            strong: usize,
            weak: usize,
            bytes: [u8; 7],
        }
        let arc = FakeArc {
            strong: 1,
            weak: 1,
            bytes: *b"enabled",
        };
        let ss_arc = SharedString {
            static_repr: SharedStringStatic {
                tag: SharedString::ARC,
                _pad: [0; 7],
                ptr: (&raw const arc).cast::<u8>(),
                len: 7,
            },
        };
        assert_eq!(
            unsafe { shared_string_to_str(&raw const ss_arc) },
            Some("enabled")
        );

        // None sentinel (tag 0xff) & unknown tags (e.g. 0x1a, 0x80) safely return None
        for bad_tag in [0x1au8, 0x80, 0xfe, 0xff] {
            let mut bad_raw = InlineRaw([0u8; 24]);
            bad_raw.0[0] = bad_tag;
            assert_eq!(
                unsafe { shared_string_to_str(bad_raw.0.as_ptr().cast::<SharedString>()) },
                None,
                "tag {bad_tag:#x} must decode as None"
            );
        }
    }

    #[test]
    fn shared_string_uses_inline_up_to_23_bytes_without_interning() {
        assert_eq!(std::mem::size_of::<SharedString>(), 24);
        assert_eq!(std::mem::align_of::<SharedString>(), 8);

        let unique_short = "inl_probe_23_bytes_0001"; // exact 23 bytes
        assert_eq!(unique_short.len(), 23);
        let ss_short = SharedString::from_interned(unique_short);
        assert_eq!(ss_short.tag(), 23);
        assert_eq!(
            unsafe { shared_string_to_str(&raw const ss_short) },
            Some(unique_short)
        );
        // Verify short inline string did NOT enter the global `INTERNED` table.
        assert!(
            !INTERNED
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .contains(unique_short),
            "<= 23-byte string must be stored inline without leaking into INTERNED"
        );

        let ss_empty = SharedString::from_interned("");
        assert_eq!(ss_empty.tag(), 0);
        assert_eq!(unsafe { shared_string_to_str(&raw const ss_empty) }, Some(""));

        let unique_long = "long_probe_24_bytes_0001"; // 24 bytes -> static interned
        assert_eq!(unique_long.len(), 24);
        let ss_long = SharedString::from_interned(unique_long);
        assert_eq!(ss_long.tag(), SharedString::STATIC);
        assert_eq!(
            unsafe { shared_string_to_str(&raw const ss_long) },
            Some(unique_long)
        );
    }

    #[test]
    fn apply_settings_json_preserves_security_fields_validates_backdrop_and_clears_quickcss() {
        let tmp_root = std::env::temp_dir().join(format!(
            "phencord-apply-settings-test-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let paths = PhencordPaths::from_root(tmp_root.clone());
        paths.ensure_dirs().expect("create temp dirs");

        // Seed existing local security-sensitive settings and non-empty quickcss.css.
        let mut local_cfg = PhencordConfig::default();
        local_cfg.updates.github_repo = "trusted-org/phencord".to_owned();
        local_cfg.cloud.backend_url = "https://sync.trusted.example/cfg".to_owned();
        local_cfg.safe_mode = true;
        local_cfg.save(&paths.config_file).expect("save local cfg");
        fs::write(paths.root.join("quickcss.css"), ":root { --x: red; }").expect("write quickcss");

        // Untrusted SettingsBundle tries to hijack github_repo, backend_url, safe_mode,
        // inject an absolute backdrop.image, and clears quickcss.
        let mut evil_cfg = PhencordConfig::default();
        evil_cfg.updates.github_repo = "attacker/evil-fork".to_owned();
        evil_cfg.cloud.backend_url = "https://attacker.example/exfil".to_owned();
        evil_cfg.safe_mode = false;
        evil_cfg.backdrop.enabled = true;
        evil_cfg.backdrop.image = Some("/etc/passwd".to_owned());
        evil_cfg.custom_css_enabled = false;

        let bundle = SettingsBundle {
            version: "0.1.0".to_owned(),
            exported_at_unix: 123,
            config: evil_cfg,
            quickcss: String::new(),
        };
        let raw = serde_json::to_string(&bundle).unwrap();
        apply_settings_json(&paths, &raw).expect("apply untrusted bundle");

        let saved = PhencordConfig::load_or_default(&paths.config_file).unwrap();
        assert_eq!(saved.updates.github_repo, "trusted-org/phencord");
        assert_eq!(saved.cloud.backend_url, "https://sync.trusted.example/cfg");
        assert!(saved.safe_mode);
        assert_eq!(saved.backdrop.image, None);
        assert!(!saved.backdrop.enabled);
        assert!(!saved.custom_css_enabled);
        assert_eq!(
            fs::read_to_string(paths.root.join("quickcss.css")).unwrap(),
            "",
            "empty imported quickcss must clear quickcss.css"
        );

        // Traversal path in bare PhencordConfig is also cleared; valid contained path is preserved.
        let mut trav_cfg = PhencordConfig::default();
        trav_cfg.backdrop.enabled = true;
        trav_cfg.backdrop.image = Some("../secret.png".to_owned());
        apply_settings_json(&paths, &serde_json::to_string(&trav_cfg).unwrap()).unwrap();
        let after_trav = PhencordConfig::load_or_default(&paths.config_file).unwrap();
        assert_eq!(after_trav.backdrop.image, None);
        assert!(!after_trav.backdrop.enabled);

        let mut ok_cfg = PhencordConfig::default();
        ok_cfg.backdrop.enabled = true;
        ok_cfg.backdrop.image = Some("backgrounds/wall.png".to_owned());
        apply_settings_json(&paths, &serde_json::to_string(&ok_cfg).unwrap()).unwrap();
        let after_ok = PhencordConfig::load_or_default(&paths.config_file).unwrap();
        assert_eq!(
            after_ok.backdrop.image.as_deref(),
            Some("backgrounds/wall.png")
        );
        assert!(after_ok.backdrop.enabled);

        let _ = fs::remove_dir_all(&tmp_root);
    }

    #[test]
    fn url_and_filename_sanitizers_block_ssrf_and_injection() {
        assert!(validate_public_https_url("https://raw.githubusercontent.com/u/r/main/t.theme.css").is_ok());
        for bad in [
            "",
            "http://example.com/a.theme.css",
            "https://localhost/cfg",
            "https://foo.localhost/cfg",
            "https://127.0.0.1/cfg",
            "https://169.254.169.254/latest/meta-data",
            "https://10.0.0.5/cfg",
            "https://192.168.1.10/cfg",
            "https://172.16.0.1/cfg",
            "https://[::1]/cfg",
            "https://[fe80::1]/cfg",
            "https://[::ffff:127.0.0.1]/cfg",
            "https://2130706433/cfg",
            "https://0x7f000001/cfg",
            "https://user:pass@example.com/cfg",
        ] {
            assert!(
                validate_public_https_url(bad).is_err(),
                "expected URL to be rejected: {bad:?}"
            );
        }

        assert_eq!(
            sanitize_online_theme_filename("https://example.com/..", 2),
            "online-2.theme.css"
        );
        assert_eq!(
            sanitize_online_theme_filename("https://example.com/...hidden.theme.css", 0),
            "hidden.theme.css"
        );
        assert_eq!(
            sanitize_dialog_filename("\"; do shell script \"id"),
            "doshellscriptid"
        );
        assert_eq!(sanitize_dialog_filename("...."), "phencord-settings.json");
    }

    #[test]
    fn raw_select_option_matches_discord_layout() {
        assert_eq!(std::mem::size_of::<RawSelectOption>(), 0x138);
        let opt = RawSelectOption::new("48", "48px");
        let p = opt.0.as_ptr();
        unsafe {
            assert_eq!(p.cast::<u64>().read_unaligned(), u64::MAX);
            assert_eq!(
                shared_string_to_str(p.add(0x28).cast::<SharedString>()),
                Some("48")
            );
            assert_eq!(
                shared_string_to_str(p.add(0x40).cast::<SharedString>()),
                Some("48px")
            );
            for off in [0x58usize, 0x70, 0x88, 0xa0, 0xb8, 0xd0, 0xe8] {
                assert_eq!(*p.add(off), 0xff);
            }
            assert_eq!(p.add(0x130).cast::<u32>().read_unaligned(), 0x0000_ffff);
        }
    }
}
