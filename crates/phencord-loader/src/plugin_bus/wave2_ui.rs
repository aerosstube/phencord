//! Wave 2 native UI detours (`AlwaysExpandRoles`, `LoadingQuotes`, `NoMosaic`) and ABI tests.

use std::ffi::c_void;
use std::panic::{self, AssertUnwindSafe};
use std::sync::atomic::Ordering;

use super::{
    ACTIVE_EXPAND_ROLES, ACTIVE_LOADING_QUOTES, ACTIVE_NO_MOSAIC, MOSAIC_ROW_GROW_FN,
    MOSAIC_SINGLE_ROW_FN, ORIG_EXPAND_ROLES, ORIG_MOSAIC_LAYOUT, ORIG_TRANSLATE_I18N,
};

/// Detour for `compute_visible_roles(sret, roles_ptr, roles_len, limit, width_f32, expanded_bool)`.
/// When `AlwaysExpandRoles` is active, passes `limit = roles_len` and `expanded = 1` so Discord's
/// own function includes all roles and computes `hidden_count = 0` with zero struct-offset writes.
pub(super) unsafe extern "C" fn detour_expand_roles(
    sret: *mut u8,
    roles_ptr: *const u32,
    roles_len: usize,
    limit: usize,
    width: f32,
    expanded: u8,
) -> *mut u8 {
    let tramp = ORIG_EXPAND_ROLES.load(Ordering::Acquire);
    if tramp == 0 {
        return sret;
    }
    // SAFETY: `ORIG_EXPAND_ROLES` was published by `attach_sret_into` for `compute_visible_roles`.
    let orig: unsafe extern "C" fn(*mut u8, *const u32, usize, usize, f32, u8) -> *mut u8 =
        unsafe { std::mem::transmute(tramp) };
    if ACTIVE_EXPAND_ROLES.load(Ordering::Relaxed) {
        // SAFETY: Forwarding host arguments with expanded limit to the trampoline.
        unsafe { orig(sret, roles_ptr, roles_len, roles_len, width, 1) }
    } else {
        // SAFETY: Forwarding original host arguments to the trampoline.
        unsafe { orig(sret, roles_ptr, roles_len, limit, width, expanded) }
    }
}

/// GPUI `SharedString::Static(&'static str)` wire layout (24 bytes on ARM64 & Win64 PE).
#[repr(C, align(8))]
struct RawSharedString {
    tag: u64,
    ptr: *const u8,
    len: usize,
}

const SHARED_STRING_STATIC_TAG: u64 = 0x18;

/// Detour for `i18n::translate_static(sret, key_ptr, key_len, hash, fallback) -> sret`.
/// Intercepts loading quote i18n keys and writes a zero-allocation `SharedString::Static`.
pub(super) unsafe extern "C" fn detour_translate_i18n(
    sret: *mut u8,
    key_ptr: *const u8,
    key_len: usize,
    hash: u64,
    fallback: *const c_void,
) -> *mut u8 {
    let tramp = ORIG_TRANSLATE_I18N.load(Ordering::Acquire);
    if tramp == 0 {
        return sret;
    }
    if ACTIVE_LOADING_QUOTES.load(Ordering::Relaxed)
        && !sret.is_null()
        && !key_ptr.is_null()
        && (13..=64).contains(&key_len)
    {
        let replacement = panic::catch_unwind(AssertUnwindSafe(|| {
            // SAFETY: `key_ptr`/`key_len` is a valid non-null bounded i18n key slice from Discord.
            let raw = unsafe { std::slice::from_raw_parts(key_ptr, key_len) };
            let key = std::str::from_utf8(raw).ok()?;
            if crate::plugins::ui_rendering_a::is_loading_quote_i18n_key(key) {
                crate::plugins::ui_rendering_a::active_loading_quote()
            } else {
                None
            }
        }))
        .ok()
        .flatten();

        if let Some(quote) = replacement {
            let out = RawSharedString {
                tag: SHARED_STRING_STATIC_TAG,
                ptr: quote.as_ptr(),
                len: quote.len(),
            };
            // SAFETY: `sret` is a non-null caller-allocated `SharedString` out-slot; `quote` is `'static`.
            unsafe {
                sret.cast::<RawSharedString>().write_unaligned(out);
            }
            return sret;
        }
    }
    // SAFETY: `ORIG_TRANSLATE_I18N` was published by `attach_sret_into` for `translate_static`.
    let orig: unsafe extern "C" fn(*mut u8, *const u8, usize, u64, *const c_void) -> *mut u8 =
        unsafe { std::mem::transmute(tramp) };
    // SAFETY: Forwarding original host arguments to the trampoline.
    unsafe { orig(sret, key_ptr, key_len, hash, fallback) }
}

#[repr(C, align(8))]
struct RawMosaicCol {
    indices_cap: usize,
    indices_ptr: *mut usize,
    indices_len: usize,
    width: f32,
    _pad: u32,
}

#[repr(C, align(8))]
struct RawMosaicRow {
    cols_cap: usize,
    cols_ptr: *mut RawMosaicCol,
    cols_len: usize,
    height: f32,
    kind: u8,
    _pad: [u8; 3],
}

#[repr(C, align(8))]
pub(super) struct RawVecMosaicRow {
    cap: usize,
    ptr: *mut RawMosaicRow,
    len: usize,
}

#[repr(C, align(8))]
struct RawRatioSlice {
    ptr: *const f32,
    len: usize,
}

#[repr(C, align(8))]
struct RawSingleRowCtx {
    max_width: *const f32,
    slice: *const RawRatioSlice,
}

/// Detour for `compute_mosaic_layout(sret, ratios_ptr, ratios_len, max_width_f32) -> sret`.
/// When `NoMosaic` is active with >1 media items, builds one uncropped full-width row per item
/// using Discord's own `build_single_item_row` and `RawVec::<MosaicRow>::grow_one` (zero leaks,
/// 100% host allocator).
pub(super) unsafe extern "C" fn detour_compute_mosaic_layout(
    sret: *mut RawVecMosaicRow,
    ratios_ptr: *const f32,
    ratios_len: usize,
    max_width: f32,
) -> *mut RawVecMosaicRow {
    let tramp = ORIG_MOSAIC_LAYOUT.load(Ordering::Acquire);
    if tramp == 0 {
        return sret;
    }
    // SAFETY: `ORIG_MOSAIC_LAYOUT` was published by `attach_sret_into` for `compute_mosaic_layout`.
    let orig: unsafe extern "C" fn(
        *mut RawVecMosaicRow,
        *const f32,
        usize,
        f32,
    ) -> *mut RawVecMosaicRow = unsafe { std::mem::transmute(tramp) };

    if !ACTIVE_NO_MOSAIC.load(Ordering::Relaxed)
        || sret.is_null()
        || ratios_ptr.is_null()
        || !(2..=64).contains(&ratios_len)
        || !max_width.is_finite()
        || max_width <= 0.0
    {
        // SAFETY: Forwarding original host arguments to the trampoline.
        return unsafe { orig(sret, ratios_ptr, ratios_len, max_width) };
    }

    let single_row_addr = MOSAIC_SINGLE_ROW_FN.load(Ordering::Acquire);
    let row_grow_addr = MOSAIC_ROW_GROW_FN.load(Ordering::Acquire);
    if single_row_addr == 0 || row_grow_addr == 0 {
        // SAFETY: Forwarding original host arguments to the trampoline.
        return unsafe { orig(sret, ratios_ptr, ratios_len, max_width) };
    }

    type SingleRowFn =
        unsafe extern "C" fn(*mut RawMosaicRow, *const RawSingleRowCtx) -> *mut RawMosaicRow;
    type RowGrowFn = unsafe extern "C" fn(*mut RawVecMosaicRow);
    // SAFETY: Both helper addresses were validated by `locate_mosaic_hooks` and wrapped for sret/C ABI.
    let (build_single_row, row_vec_grow) = unsafe {
        (
            std::mem::transmute::<usize, SingleRowFn>(single_row_addr),
            std::mem::transmute::<usize, RowGrowFn>(row_grow_addr),
        )
    };

    let mut out = RawVecMosaicRow {
        cap: 0,
        ptr: std::ptr::NonNull::<RawMosaicRow>::dangling().as_ptr(),
        len: 0,
    };

    for i in 0..ratios_len {
        let slice = RawRatioSlice {
            // SAFETY: `i < ratios_len` within the caller-owned `ratios` slice.
            ptr: unsafe { ratios_ptr.add(i) },
            len: 1,
        };
        let ctx = RawSingleRowCtx {
            max_width: &raw const max_width,
            slice: &raw const slice,
        };
        let mut row = std::mem::MaybeUninit::<RawMosaicRow>::zeroed();
        // SAFETY: Calling Discord's own `build_single_item_row` and `RawVec::<MosaicRow>::grow_one`
        // so all heap allocations belong to Discord's allocator; `out.len < out.cap` after grow.
        unsafe {
            build_single_row(row.as_mut_ptr(), &raw const ctx);
            let row_val = row.assume_init();
            // Fix single-item column index `0 -> i` so Discord renders each attachment in order.
            if !row_val.cols_ptr.is_null() && row_val.cols_len == 1 {
                let col = &*row_val.cols_ptr;
                if !col.indices_ptr.is_null() && col.indices_len == 1 {
                    *col.indices_ptr = i;
                }
            }
            if out.len == out.cap {
                row_vec_grow(&raw mut out);
            }
            out.ptr.add(out.len).write(row_val);
            out.len += 1;
        }
    }

    // SAFETY: `sret` is a non-null caller-allocated `Vec<MosaicRow>` out-slot.
    unsafe {
        sret.write_unaligned(out);
    }
    sret
}

#[cfg(test)]
mod wave2_tests {
    use super::*;

    #[test]
    fn wave2_ffi_struct_layouts_match_discord_abi() {
        assert_eq!(std::mem::size_of::<RawSharedString>(), 24);
        assert_eq!(std::mem::offset_of!(RawSharedString, tag), 0x00);
        assert_eq!(std::mem::offset_of!(RawSharedString, ptr), 0x08);
        assert_eq!(std::mem::offset_of!(RawSharedString, len), 0x10);

        assert_eq!(std::mem::size_of::<RawMosaicCol>(), 0x20);
        assert_eq!(std::mem::offset_of!(RawMosaicCol, indices_ptr), 0x08);
        assert_eq!(std::mem::offset_of!(RawMosaicCol, indices_len), 0x10);
        assert_eq!(std::mem::offset_of!(RawMosaicCol, width), 0x18);

        assert_eq!(std::mem::size_of::<RawMosaicRow>(), 0x20);
        assert_eq!(std::mem::offset_of!(RawMosaicRow, cols_ptr), 0x08);
        assert_eq!(std::mem::offset_of!(RawMosaicRow, cols_len), 0x10);
        assert_eq!(std::mem::offset_of!(RawMosaicRow, height), 0x18);
        assert_eq!(std::mem::offset_of!(RawMosaicRow, kind), 0x1c);

        assert_eq!(std::mem::size_of::<RawVecMosaicRow>(), 24);
        assert_eq!(std::mem::size_of::<RawSingleRowCtx>(), 16);
    }

    #[test]
    fn loading_quote_key_matcher_accepts_tips_and_skips_heading() {
        use crate::plugins::ui_rendering_a::is_loading_quote_i18n_key;

        let _theme_guard = crate::plugins::api::THEME_TEST_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);

        assert!(is_loading_quote_i18n_key(
            "POLLS_MARKETING_EASTER_EGG_LOADING_LINE"
        ));
        assert!(is_loading_quote_i18n_key("LOADING_TIP_12"));
        assert!(is_loading_quote_i18n_key("LOADING_LINE_6"));
        assert!(is_loading_quote_i18n_key("ACCESSIBILITY_LOADING_TIP_1"));
        assert!(is_loading_quote_i18n_key("LOADING_KEYBIND_TIP_3"));

        assert!(!is_loading_quote_i18n_key("LOADING_DID_YOU_KNOW"));
        assert!(!is_loading_quote_i18n_key("LANGUAGE_AND_TIME"));
        assert!(!is_loading_quote_i18n_key("MESSAGE_REQUESTS"));
    }
}
