//! Snow that lies on the panels of Discord while a theme lets it snow.
#![forbid(unsafe_code)]

mod geom;
mod pile;
mod state;
#[cfg(test)] mod state_tests;

use std::{
   cell::{
      Cell,
      RefCell,
   },
   sync::atomic::{
      AtomicBool,
      AtomicU64,
      Ordering,
   },
   time::Instant,
};

use phencord_themes::{
   ElementStyle,
   LengthVal,
};
pub(crate) use state::{
   MouseMoveInput,
   SnowRenderPlan,
   SnowSettings,
   SnowStore,
   SnowStretches,
   TimerAction,
};

/// Whether lying snow is enabled for the active theme / config (default true).
static LYING_ENABLED: AtomicBool = AtomicBool::new(true);
/// Whether falling snow is currently enabled (determines whether brand-new
/// piles start at 25% height or full height).
static FALLING_ENABLED: AtomicBool = AtomicBool::new(false);
/// Whether the active theme's element rules currently contain any
/// `-phencord-effect: snow` rule.
static THEME_HAS_SNOW: AtomicBool = AtomicBool::new(false);
/// Incremented whenever lying snow or snow rules are turned off from any
/// thread so the UI thread clears `STORE` and cancels its timer even across a
/// fast off-and-back-on switch.
static CLEAR_GEN: AtomicU64 = AtomicU64::new(0);

thread_local! {
   static STORE: RefCell<SnowStore> = RefCell::new(SnowStore::new());
   static SEEN_CLEAR_GEN: Cell<u64> = const { Cell::new(0) };
}

/// Geometry extracted from a `-phencord-effect: snow` CSS rule.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct SnowStyleGeometry {
   pub(crate) css_width_hint: Option<f32>,
   pub(crate) edge_pts:       f32,
   pub(crate) height_pts:     f32,
   pub(crate) edge_ratio:     f32,
}

/// Converts a CSS length to logical points at the standard 16 pt/rem scale.
fn length_to_pts(len: LengthVal) -> Option<f32> {
   let v = match len {
      LengthVal::DevicePx(p) => p,
      LengthVal::Rem(r) => r * 16.0,
      LengthVal::Fraction(_) => return None,
   };
   v.is_finite().then_some(v)
}

/// Extracts edge height (`-top`), box height, ratio (`edge / height`), and
/// optional fixed width hint from `style`.
pub(crate) fn style_geometry(style: &ElementStyle) -> SnowStyleGeometry {
   let edge_pts = style
      .inset
      .top
      .and_then(length_to_pts)
      .map_or(0.0, |v| (-v).max(0.0));
   let height_pts = style
      .height
      .and_then(length_to_pts)
      .map_or(0.0, |v| v.max(0.0));
   let edge_ratio = if height_pts > 0.0 && edge_pts > 0.0 {
      (edge_pts / height_pts).clamp(0.0, 1.0)
   } else {
      0.0
   };
   let css_width_hint = style.width.and_then(length_to_pts).filter(|&w| w > 0.0);
   SnowStyleGeometry {
      css_width_hint,
      edge_pts,
      height_pts,
      edge_ratio,
   }
}

/// Computes the vertical `top` offset and `height` of the snow image inside
/// its outer pseudo-element box for `depth` (`0.0..=1.0`), preserving the CSS
/// length unit (`Rem` or `DevicePx`) so Discord zoom scales edge and height
/// identically: `height = h * depth`, `top = edge * (1 - depth)`.
pub(crate) fn scale_vertical(style: &ElementStyle, depth: f32) -> (LengthVal, LengthVal) {
   let d = if depth.is_finite() {
      depth.clamp(0.0, 1.0)
   } else {
      0.0
   };
   let top = match style.inset.top {
      Some(LengthVal::Rem(r)) => LengthVal::Rem((-r).max(0.0) * (1.0 - d)),
      Some(LengthVal::DevicePx(p)) => LengthVal::DevicePx((-p).max(0.0) * (1.0 - d)),
      _ => LengthVal::DevicePx(0.0),
   };
   let height = match style.height {
      Some(LengthVal::Rem(r)) => LengthVal::Rem(r.max(0.0) * d),
      Some(LengthVal::DevicePx(p)) => LengthVal::DevicePx(p.max(0.0) * d),
      Some(LengthVal::Fraction(f)) => LengthVal::Fraction(f.max(0.0) * d),
      None => LengthVal::Fraction(d),
   };
   (top, height)
}

/// Syncs independent `lying` and `falling` snow toggles (called from
/// `wallpaper.rs` on any thread).
pub(crate) fn sync_settings(lying: bool, falling: bool) {
   let prev_lying = LYING_ENABLED.swap(lying, Ordering::AcqRel);
   FALLING_ENABLED.store(falling, Ordering::Release);
   if !lying {
      CLEAR_GEN.fetch_add(1, Ordering::AcqRel);
   }
   if prev_lying != lying {
      crate::ui_tap::request_theme_repaint();
   }
}

/// Syncs whether active theme element rules have any `-phencord-effect: snow`
/// rule (called from `ui_tap::sync_theme`).
pub(crate) fn on_theme_rules_changed(has_snow_rules: bool) {
   let prev = THEME_HAS_SNOW.swap(has_snow_rules, Ordering::AcqRel);
   if !has_snow_rules && prev {
      CLEAR_GEN.fetch_add(1, Ordering::AcqRel);
   }
}

fn current_settings() -> SnowSettings {
   SnowSettings {
      lying:       LYING_ENABLED.load(Ordering::Acquire),
      falling:     FALLING_ENABLED.load(Ordering::Acquire),
      less_motion: phencord_backdrop::prefers_less_motion(),
   }
}

fn apply_timer(action: TimerAction) {
   match action {
      TimerAction::Keep => {},
      TimerAction::Cancel => crate::ui_tap::cancel_snow_timer(),
      TimerAction::Schedule(delay) => crate::ui_tap::schedule_snow_after(delay),
   }
}

fn flush_pending_clear(store: &mut SnowStore) {
   let gen = CLEAR_GEN.load(Ordering::Acquire);
   if SEEN_CLEAR_GEN.replace(gen) != gen {
      apply_timer(store.clear());
   }
}

/// Called on Discord's UI thread when building a `-phencord-effect: snow`
/// pseudo-element. Returns `None` when lying snow is disabled.
pub(crate) fn prepare_frame(
   key: u64,
   css_width_hint: Option<f32>,
   css_edge_px: f32,
) -> Option<SnowRenderPlan> {
   let settings = current_settings();
   let in_front =
      settings.lying && !settings.less_motion && phencord_backdrop::is_discord_in_front();
   let (plan, timer) = STORE.with_borrow_mut(|store| {
      flush_pending_clear(store);
      store.prepare_frame(
         key,
         css_width_hint,
         css_edge_px,
         Instant::now(),
         settings,
         in_front,
      )
   });
   apply_timer(timer);
   plan
}

/// Called on Discord's UI thread from the `mouse_move_listeners` trampoline.
pub(crate) fn on_mouse_move(input: MouseMoveInput) {
   let settings = current_settings();
   let in_front =
      settings.lying && !settings.less_motion && phencord_backdrop::is_discord_in_front();
   let outcome = STORE.with_borrow_mut(|store| {
      flush_pending_clear(store);
      store.on_mouse_move(input, Instant::now(), settings, in_front)
   });
   apply_timer(outcome.timer);
   if outcome.repaint {
      crate::ui_tap::request_refresh();
   }
}

/// Called on Discord's UI thread from the `mouse_exit_listeners` trampoline.
pub(crate) fn on_mouse_exit(window: usize) {
   STORE.with_borrow_mut(|store| store.on_mouse_exit(window));
}

/// Called on Discord's UI thread when the unified `ui_tap::refresh` snow timer
/// fires.
pub(crate) fn on_timer(now: Instant) {
   let settings = if THEME_HAS_SNOW.load(Ordering::Acquire) {
      current_settings()
   } else {
      SnowSettings::OFF
   };
   let in_front =
      settings.lying && !settings.less_motion && phencord_backdrop::is_discord_in_front();
   let outcome = STORE.with_borrow_mut(|store| {
      flush_pending_clear(store);
      store.on_timer(now, settings, in_front)
   });
   apply_timer(outcome.timer);
   if outcome.repaint {
      crate::ui_tap::request_refresh();
   }
}

/// Called on Discord's UI thread when macOS reports app activation changes so
/// background time never accrues and background timers stop immediately.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) fn on_foreground_changed(in_front: bool) {
   let settings = if THEME_HAS_SNOW.load(Ordering::Acquire) {
      current_settings()
   } else {
      SnowSettings::OFF
   };
   let timer = STORE.with_borrow_mut(|store| {
      flush_pending_clear(store);
      store.on_foreground_changed(Instant::now(), settings, in_front)
   });
   apply_timer(timer);
}

#[cfg(test)]
pub(crate) mod test_helpers {
   use super::pile::{
      Grain,
      Pile,
      Stretch,
   };

   pub(crate) fn make_stretch(from: f32, to: f32, depth: f32) -> Stretch {
      Stretch { from, to, depth }
   }

   pub(crate) fn sample_grains() -> Vec<Grain> {
      let mut p = Pile::full(7);
      let _ = p.drop_all(12.0, [46.0, 10.0]);
      p.grains().to_vec()
   }
}
