//! Ends Discord's lists above the panel with the user's name.
//!
//! The server rail and the channel list run on for a few points under that
//! panel, and it hides them. Over a wallpaper the panel is see-through, so
//! they have to end at its edge instead.

use super::{
   TapSyms,
   raw,
};
use crate::theme_paint::backdrop;

/// How far client 2.0.102043 lets its lists run on under the panel.
const LIST_RUNS_ON: f32 = 12.0;
const RAIL_RUNS_ON: f32 = 16.0;

/// Cuts the part under the panel off the list `name` and tells [`backdrop`]
/// where it ends now. Until both lists are cut, the panel stays solid.
///
/// # Safety
/// `inter` must be the live `Interactivity` of a `Div` that is about to be laid
/// out, `syms` must belong to the running Discord.
pub(super) unsafe fn cut_list(name: &str, inter: *mut u8, syms: &TapSyms) {
   let Some(style) = &syms.style_offsets else {
      return;
   };
   // SAFETY: forwarded contract; the offsets come from the same sigscan.
   let cut = |by| unsafe { raw::add_bottom_padding(inter, syms.style_off, style.padding, by) };
   match name {
      "channels" => {
         // Discord itself pads the list by the height of the panel.
         if let Some(before) = cut(LIST_RUNS_ON).filter(|before| *before > 0.0) {
            backdrop::list_ends_above_panel(before + LIST_RUNS_ON);
         }
      },
      "rail-nav" => {
         // SAFETY: as above.
         let width = unsafe { raw::width(inter, syms.style_off, style.size) };
         if let Some((_, width)) = cut(RAIL_RUNS_ON).zip(width) {
            backdrop::rail_ends_above_panel(width);
         }
      },
      _ => {},
   }
}
