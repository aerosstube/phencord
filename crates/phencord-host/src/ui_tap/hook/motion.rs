//! Applies the panel slide animation to the base style of `composer-area` and
//! `profile-popout` before Discord lays them out.

use super::{
   STACK,
   TapSyms,
   names_of,
};
use crate::panel_motion::{
   Panel,
   composer_slide_height,
   profile_slide_width,
   state_for,
};

/// Whether a `Div` with the same id is already being laid out around this one.
pub(super) fn has_ancestor_id(syms: &TapSyms, name: &str) -> bool {
   STACK.with_borrow(|s| {
      s.iter().rev().any(|f| {
         // SAFETY: `f.inter` is live while its frame is on `STACK`.
         unsafe { names_of(f.inter, syms).0.is_some_and(|e| e.name == name) }
      })
   })
}

/// Applies the slide animation of a `Div` panel (`composer-area` or
/// `profile-popout`) to its base style before Discord lays it out.
///
/// # Safety
/// `inter` must be the live `Interactivity` of the `Div` about to be laid out
/// and `syms` must match the running Discord binary.
pub(super) unsafe fn apply_panel_motion(panel: Panel, inter: *mut u8, syms: &'static TapSyms) {
   // A present element that the plugin no longer asks to hide slides open
   // again. Doing this during layout, not on the next frame, matters when
   // the toggle only requested one refresh.
   if !crate::panel_motion::hide_requested(panel) {
      crate::panel_motion::set_target(panel, false);
   }
   let (fraction, hide_target) = state_for(panel);
   if fraction <= 0.0001 && !hide_target {
      return;
   }
   let Some(offs) = syms.style_offsets else {
      return;
   };
   // SAFETY: `inter + style_off` holds `Box<StyleRefinement>` while `div` is
   // alive.
   let base = unsafe { inter.add(syms.style_off).cast::<*mut u8>().read_unaligned() };
   if base.is_null() {
      return;
   }
   let Some(alloc) = syms.style_alloc_size else {
      return;
   };
   let limit = alloc.min(offs.bytes);
   if !super::theme_rules::style_spans_fit(&offs, limit) {
      if hide_target && fraction >= 0.999 {
         // SAFETY: as for `hide` below; the style box is too small for
         // `StyleMut`, so hide directly.
         if let Some(display_off) = syms.display_off {
            let _ = unsafe { super::super::raw::hide(inter, syms.style_off, display_off) };
         }
      }
      return;
   }
   // SAFETY: `base` is the live `StyleRefinement` box of `inter` and fits
   // within `limit` bytes.
   let mut sm = unsafe { crate::gpui::StyleMut::new(base, offs) };
   sm.set_style_limit(limit);
   if hide_target && fraction >= 0.999 && panel != Panel::MessageInput {
      sm.display(3);
      return;
   }
   match panel {
      Panel::MessageInput => {
         // SAFETY: `base` is the live style box and `offs` describes it.
         let pad = unsafe { vertical_padding(base, &offs) };
         // The composer stays laid out with a full negative bottom margin
         // when hidden: Discord then keeps visiting its element id every
         // frame, so the host can slide it back up when the panel is shown
         // again. `display: none` would prune the subtree and the show
         // request would never be seen.
         sm.set_margin_bottom_px(-fraction * composer_slide_height(pad));
      },
      Panel::Profile => {
         sm.set_inset_left_px(fraction * profile_slide_width());
      },
      _ => {},
   }
}

/// Top and bottom padding of a style box in points; non-points edges count as
/// zero.
///
/// # Safety
/// `base` must point at a live `StyleRefinement` whose padding sits at
/// `offs.padding`.
unsafe fn vertical_padding(base: *const u8, offs: &phencord_sigscan::StyleOffsets) -> f32 {
   let edge = |off: usize| -> f32 {
      // SAFETY: `base` is the live style box and both edges fit in it.
      let tag = unsafe { base.add(off).cast::<u32>().read_unaligned() };
      if tag != 0 {
         return 0.0;
      }
      // SAFETY: as above; the value follows the tag.
      let value = unsafe { base.add(off + 4).cast::<f32>().read_unaligned() };
      if value.is_finite() && value > 0.0 {
         value
      } else {
         0.0
      }
   };
   edge(offs.padding) + edge(offs.padding + 16)
}
