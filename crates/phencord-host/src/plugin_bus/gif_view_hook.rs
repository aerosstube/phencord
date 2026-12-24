//! `sret` detour on the constructor of the GIF picker that the message box
//! opens since Discord `2.0.102043` (`betterGifPicker`). The page is changed
//! right after Discord built the picker and before it is on screen, nothing
//! more is asked from the server. The picker of older builds stays with
//! `gif_picker_hook`.

use std::{
   ffi::c_void,
   sync::atomic::{
      AtomicUsize,
      Ordering,
   },
};

use phencord_sigscan::Wave3HookSigs;

use super::{
   retry::SyncOutcome,
   wave3_hooks::{
      Wave3InstallSummary,
      attach_if_needed,
   },
   wave3_policy::{
      POLICY_BETTER_GIF_PICKER,
      is_policy_enabled,
   },
};

const PAGE_HOME: u8 = 0xFF;
const PAGE_FAVORITES: u8 = 1;

static ORIG_GIF_VIEW_NEW: AtomicUsize = AtomicUsize::new(0);
static GIF_VIEW_PAGE_OFF: AtomicUsize = AtomicUsize::new(0);

type GifViewNewFn =
   unsafe extern "C" fn(*mut u8, *const c_void, *const c_void, *mut c_void) -> *mut u8;

/// Attaches the detour while `betterGifPicker` is on.
///
/// # Safety
/// `sigs.gif_view_new_rva`, when present, must be the validated constructor in
/// the image loaded at `base_live`.
pub(super) unsafe fn install_gif_view_hook(
   summary: &mut Wave3InstallSummary,
   base_live: usize,
   sigs: &Wave3HookSigs,
   outcome: &mut SyncOutcome,
   only_active: bool,
) {
   let page = sigs
      .gif_view_page_off
      .filter(|&page| sigs.gif_view_struct_len.is_some_and(|len| page < len));
   if let Some(page) = page {
      GIF_VIEW_PAGE_OFF.store(page, Ordering::Release);
      // SAFETY: `gif_view_new_rva` is the verified constructor, its page byte
      // lies inside the picker.
      unsafe {
         attach_if_needed(
            summary,
            !only_active || is_policy_enabled(POLICY_BETTER_GIF_PICKER),
            base_live,
            sigs.gif_view_new_rva,
            detour_gif_view_new as *const () as usize,
            &ORIG_GIF_VIEW_NEW,
            true,
            outcome,
         );
      }
   }
}

unsafe extern "C" fn detour_gif_view_new(
   out: *mut u8,
   config: *const c_void,
   init: *const c_void,
   cx: *mut c_void,
) -> *mut u8 {
   let tramp = ORIG_GIF_VIEW_NEW.load(Ordering::Acquire);
   if tramp == 0 {
      return out;
   }
   // SAFETY: Published by `attach_sret_into` for the GIF picker constructor.
   let orig: GifViewNewFn = unsafe { std::mem::transmute(tramp) };
   // SAFETY: Forwarding Discord's original arguments unchanged.
   let ret = unsafe { orig(out, config, init, cx) };
   let page_off = GIF_VIEW_PAGE_OFF.load(Ordering::Acquire);
   if !out.is_null() && page_off != 0 && is_policy_enabled(POLICY_BETTER_GIF_PICKER) {
      // SAFETY: `orig` just built the picker at `out`, the page is one of its
      // bytes. A picker opened with a search starts on another page and stays.
      unsafe {
         let page = out.add(page_off);
         if page.read() == PAGE_HOME {
            page.write(PAGE_FAVORITES);
         }
      }
   }
   ret
}

#[cfg(test)]
#[path = "gif_view_hook_tests.rs"]
mod tests;
