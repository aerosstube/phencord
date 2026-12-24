#![forbid(unsafe_code)]
#![cfg_attr(
   all(target_os = "macos", target_arch = "x86_64"),
   allow(dead_code, unused_imports)
)]

//! Lets the wallpaper through Discord's main screen while it is painted.
//!
//! Discord paints the background of the main screen several times on top of
//! itself, and its settings page and menus use the same colors. One alpha per
//! color therefore ends up as an opaque window with the chat showing through
//! the settings. Here every background gets the alpha its place needs: the ids
//! of the elements around it tell the place, the mark in its color
//! ([`BACKDROP_MARKS`]) tells it from everything else. Discord often repaints
//! only a part of the window, so nothing is remembered between rectangles.

use std::sync::atomic::{
   AtomicU32,
   AtomicUsize,
   Ordering,
};

use phencord_themes::BACKDROP_MARKS;

use super::quad::{
   self,
   Fill,
   PAINT_QUAD_SIZE,
};

/// The `gpui::Window` that is see-through now, `0` for none.
static WINDOW: AtomicUsize = AtomicUsize::new(0);
/// How opaque the chat is over the wallpaper, as `f32` bits.
static OPACITY: AtomicU32 = AtomicU32::new(0x3F80_0000);

/// Backgrounds cover each other, so what they let through multiplies. Each
/// layer takes a power of what the chat as a whole lets through, and the powers
/// along the way add up: 0.75 for the server rail and the channel list, 1 for
/// the chat, 1.3 for the message box.
const WINDOW_LAYER: f32 = 0.375; // painted twice
const PANE_LAYER: f32 = 0.25;
const COMPOSER_LAYER: f32 = 0.15; // painted twice

/// Rectangles smaller than this in either direction are the rings around
/// status dots and badges, not backgrounds.
const MIN_SIDE: f32 = 24.0;

/// Makes `window` the see-through one, `0` for none.
pub(crate) fn show_in(window: usize) {
   WINDOW.store(window, Ordering::Release);
}

pub(crate) fn shown_in() -> usize {
   WINDOW.load(Ordering::Acquire)
}

pub(crate) fn set_opacity(opacity: f32) {
   OPACITY.store(opacity.to_bits(), Ordering::Release);
}

pub(super) fn opacity() -> f32 {
   f32::from_bits(OPACITY.load(Ordering::Acquire))
}

#[inline]
pub(super) fn is_shown_in(window: usize) -> bool {
   window != 0 && WINDOW.load(Ordering::Relaxed) == window
}

/// Tests that change the see-through window take turns.
#[cfg(test)]
pub(crate) static WINDOW_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Which background of the main screen a color belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mark {
   Window,
   Pane,
   Composer,
}

impl Mark {
   fn from_alpha(alpha: f32) -> Option<Self> {
      let [window, pane, composer] =
         BACKDROP_MARKS.map(|(_, mark)| (alpha * 255.0 - f32::from(mark)).abs() < 0.25);
      if window {
         Some(Self::Window)
      } else if pane {
         Some(Self::Pane)
      } else {
         composer.then_some(Self::Composer)
      }
   }
}

/// Where on the screen a rectangle is painted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Place {
   /// The window itself, around everything else.
   Window,
   /// The main screen and the body that holds its panes.
   Screen,
   Body,
   /// The frame around the open pane, a chat for example.
   Pane,
   /// Anything inside a pane, the server rail or the channel list.
   Inside,
   /// Settings, menus, cards and tooltips on top of the main screen.
   Above,
}

impl Place {
   /// Tells the place by the ids of the elements around it, from the window
   /// inwards; elements without a name are `None`.
   pub(super) fn from_ids<'a>(ids: impl Iterator<Item = Option<&'a str>>) -> Self {
      let mut place = Self::Window;
      for id in ids {
         if id.is_some_and(floats) {
            return Self::Above;
         }
         place = match (place, id) {
            (Self::Window, Some("workspace")) => Self::Screen,
            (Self::Window, _) => Self::Window,
            (Self::Screen, Some("app-body")) => Self::Body,
            (Self::Screen | Self::Above, _) => return Self::Above,
            (Self::Body, _) => Self::Pane,
            (Self::Pane | Self::Inside, _) => Self::Inside,
         };
      }
      place
   }
}

/// Whether Discord names an element like something that lies on top of others.
fn floats(id: &str) -> bool {
   [
      "layer", "Layer", "popover", "popup", "overlay", "floating", "tooltip", "dialog",
   ]
   .iter()
   .any(|part| id.contains(part))
}

fn alpha(mark: Mark, place: Place, [width, height]: [f32; 2], opacity: f32) -> f32 {
   let layer = match (place, mark) {
      (Place::Above, _) | (Place::Window, Mark::Pane | Mark::Composer) => return 1.0,
      _ if width < MIN_SIDE || height < MIN_SIDE => return 1.0,
      (Place::Window, Mark::Window) => WINDOW_LAYER,
      (Place::Pane, Mark::Pane) => PANE_LAYER,
      (_, Mark::Composer) => COMPOSER_LAYER,
      // The window and the pane behind it are painted already.
      _ => return 0.0,
   };
   1.0 - (1.0 - opacity.clamp(0.0, 1.0)).powf(layer)
}

/// The rectangle with the alpha its place needs for a chat of `opacity`, `None`
/// when it is no background of the main screen. `place` is asked for marked
/// ones only.
pub(super) fn let_through(
   quad: &[u8; PAINT_QUAD_SIZE],
   opacity: f32,
   place: impl FnOnce() -> Place,
) -> Option<[u8; PAINT_QUAD_SIZE]> {
   let mut out = *quad;
   match quad::fill(quad) {
      Fill::Solid(old) => {
         let mark = Mark::from_alpha(old)?;
         quad::set_solid_alpha(&mut out, alpha(mark, place(), quad::size(quad), opacity));
      },
      // Discord hides the edge of a list under a strip that fades into the
      // background. Over a wallpaper there is no color to fade into.
      Fill::Gradient(stops) => {
         let marked = stops.map(|stop| Mark::from_alpha(stop).is_some());
         let is_fade = marked.contains(&true) && (0..2).all(|i| marked[i] || stops[i] == 0.0);
         if !is_fade {
            return None;
         }
         let solid = place() == Place::Above;
         quad::set_gradient_alphas(&mut out, marked.map(|m| f32::from(u8::from(m && solid))));
      },
      Fill::Other => return None,
   }
   Some(out)
}
