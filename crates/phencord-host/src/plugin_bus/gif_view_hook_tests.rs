//! Tests of the GIF picker detour.

use std::sync::PoisonError;

use super::{
   super::wave3_policy::{
      reset_policy_state,
      set_policy_state,
   },
   *,
};

const LEN: usize = 0x40;
const PAGE: usize = 0x38;

/// Builds what its second argument shows, as Discord does with its config.
unsafe extern "C" fn build(
   out: *mut u8,
   config: *const c_void,
   _init: *const c_void,
   _cx: *mut c_void,
) -> *mut u8 {
   // SAFETY: The tests give `LEN` bytes on both sides.
   unsafe { out.copy_from_nonoverlapping(config.cast(), LEN) };
   out
}

struct Reset;

impl Drop for Reset {
   fn drop(&mut self) {
      ORIG_GIF_VIEW_NEW.store(0, Ordering::Release);
      GIF_VIEW_PAGE_OFF.store(0, Ordering::Release);
      reset_policy_state();
   }
}

fn page_of(start: u8) -> u8 {
   let mut fresh = [0x55u8; LEN];
   fresh[PAGE] = start;
   let mut out = [0u8; LEN];
   let null = std::ptr::null();
   // SAFETY: Both buffers hold `LEN` bytes.
   let ret = unsafe {
      detour_gif_view_new(
         out.as_mut_ptr(),
         fresh.as_ptr().cast(),
         null,
         null.cast_mut(),
      )
   };
   assert_eq!(ret, out.as_mut_ptr());
   let page = out[PAGE];
   out[PAGE] = start;
   assert_eq!(out, fresh, "nothing but the page changes");
   page
}

#[test]
fn gif_picker_opens_on_favorites_only_while_the_plugin_is_on() {
   let _lock = crate::plugins::api::THEME_TEST_LOCK
      .lock()
      .unwrap_or_else(PoisonError::into_inner);
   let _reset = Reset;
   reset_policy_state();
   ORIG_GIF_VIEW_NEW.store(build as *const () as usize, Ordering::Release);
   GIF_VIEW_PAGE_OFF.store(PAGE, Ordering::Release);

   assert_eq!(page_of(PAGE_HOME), PAGE_HOME);
   set_policy_state(POLICY_BETTER_GIF_PICKER, 200, 0);
   assert_eq!(page_of(PAGE_HOME), PAGE_FAVORITES);
   // Opened with a search already typed.
   assert_eq!(page_of(4), 4);
   reset_policy_state();
   assert_eq!(page_of(PAGE_HOME), PAGE_HOME);
}
