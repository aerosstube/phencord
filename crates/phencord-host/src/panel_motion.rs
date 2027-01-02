//! Slide animation for the four panels of the channel-list-collapse plugin.
//!
//! Discord's own member list (native GPUI, no CSS) opens and closes with a
//! horizontal width slide anchored at the right edge of the window. Measured
//! frame by frame on Phoenix 0.3.16 (`2.0.101686`): about 200 ms (190-230 ms)
//! in both directions with a cubic ease-out curve, `1 - (1 - t)^3`.
//!
//! The panels copy that timing and curve:
//! - the channel list and the server list animate the width hooks in
//!   `sidebar_collapse` toward the left edge where their columns sit,
//! - the message input slides down with a negative bottom margin so the chat
//!   takes over the freed height,
//! - the profile popout slides right with a relative left inset.
//!
//! A toggle during an animation starts from the current position and takes
//! 200 ms times the remaining distance, so repeated clicks never jump, stall
//! or leave a half-closed panel. When the host says less motion is wanted
//! (`phencord_backdrop::prefers_less_motion`), every change snaps at once.

use std::{
   sync::{
      LazyLock,
      Mutex,
      PoisonError,
      atomic::{
         AtomicBool,
         Ordering,
      },
   },
   time::{
      Duration,
      Instant,
   },
};

use phencord_themes::PathNode;

/// Member list slide duration measured on Phoenix 0.3.16.
pub(crate) const DURATION_MS: f32 = 200.0;
/// One animation frame; the same 12 ms step the host's own modal animation
/// uses.
#[cfg(not(test))]
const TICK_MS: u64 = 12;
const EPS: f32 = 0.0005;
const COUNT: usize = 4;
/// Quads further apart than this are treated as separate paint frames.
const PAINT_FRAME_GAP: Duration = Duration::from_millis(8);
/// Used until the real element size has been painted once.
const FALLBACK_COMPOSER_HEIGHT: f32 = 72.0;
const FALLBACK_PROFILE_WIDTH: f32 = 300.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Panel {
   ChannelList,
   ServerList,
   MessageInput,
   Profile,
}

impl Panel {
   /// The panels that are `Div`s in `ui_tap` instead of column widths.
   pub(crate) const ELEMENTS: [Panel; 2] = [Panel::MessageInput, Panel::Profile];

   fn index(self) -> usize {
      match self {
         Panel::ChannelList => 0,
         Panel::ServerList => 1,
         Panel::MessageInput => 2,
         Panel::Profile => 3,
      }
   }

   /// Maps a Discord element id to its animated panel.
   pub(crate) fn from_element_id(id: &str) -> Option<Panel> {
      match id {
         "composer-area" => Some(Panel::MessageInput),
         "profile-popout" => Some(Panel::Profile),
         _ => None,
      }
   }

   fn element_index(self) -> Option<usize> {
      match self {
         Panel::MessageInput => Some(0),
         Panel::Profile => Some(1),
         _ => None,
      }
   }
}

/// Maps a Discord element id to its animated panel.
pub(crate) fn from_element_id(id: &str) -> Option<Panel> {
   Panel::from_element_id(id)
}

/// Cubic ease-out, the curve measured on the member list.
pub(crate) fn ease_out_cubic(t: f32) -> f32 {
   let t = t.clamp(0.0, 1.0);
   1.0 - (1.0 - t).powi(3)
}

/// Hidden fraction (`0` = fully open, `1` = fully collapsed) of one panel.
#[derive(Clone, Copy, Debug)]
struct Motion {
   hidden:      f32,
   target:      f32,
   from:        f32,
   started:     Instant,
   duration_ms: f32,
}

impl Motion {
   fn open() -> Self {
      Self {
         hidden:      0.0,
         target:      0.0,
         from:        0.0,
         started:     Instant::now(),
         duration_ms: 0.0,
      }
   }

   fn moving(&self) -> bool {
      self.duration_ms > 0.0
   }

   fn value(&mut self, now: Instant) -> f32 {
      if self.duration_ms <= 0.0 {
         return self.hidden;
      }
      let elapsed = now.saturating_duration_since(self.started).as_secs_f32() * 1000.0;
      if elapsed >= self.duration_ms {
         self.hidden = self.target;
         self.duration_ms = 0.0;
         return self.hidden;
      }
      let t = (elapsed / self.duration_ms).clamp(0.0, 1.0);
      self.hidden = self.from + (self.target - self.from) * ease_out_cubic(t);
      self.hidden
   }

   fn snap(&mut self, hidden: bool) {
      let to = if hidden { 1.0 } else { 0.0 };
      self.hidden = to;
      self.target = to;
      self.from = to;
      self.duration_ms = 0.0;
   }

   fn set_target(&mut self, hidden: bool, now: Instant, less_motion: bool) {
      let to = if hidden { 1.0 } else { 0.0 };
      // The plugin asks for the same state every frame; never restart a
      // running animation for it.
      if self.moving() && (self.target - to).abs() <= EPS {
         return;
      }
      if !self.moving() && (self.hidden - to).abs() <= EPS {
         self.hidden = to;
         self.target = to;
         return;
      }
      if less_motion {
         self.snap(hidden);
         return;
      }
      let current = self.value(now);
      if (current - to).abs() <= EPS {
         self.snap(hidden);
         return;
      }
      self.from = current;
      self.target = to;
      self.started = now;
      self.duration_ms = DURATION_MS * (to - current).abs();
   }
}

/// The motion state of all panels, without threads or Discord, so tests can
/// drive it with explicit times.
#[derive(Debug)]
struct Engine {
   motions: [Motion; COUNT],
}

impl Engine {
   fn new() -> Self {
      Self {
         motions: std::array::from_fn(|_| Motion::open()),
      }
   }

   fn value(&mut self, panel: Panel, now: Instant) -> f32 {
      self.motions[panel.index()].value(now)
   }

   #[cfg(test)]
   fn set(&mut self, panel: Panel, hidden: bool, now: Instant, less_motion: bool) {
      self.motions[panel.index()].set_target(hidden, now, less_motion);
   }

   #[cfg(not(test))]
   fn any_moving(&mut self, now: Instant) -> bool {
      let mut moving = false;
      for motion in &mut self.motions {
         if motion.moving() {
            motion.value(now);
            moving |= motion.moving();
         }
      }
      moving
   }
}

static ENGINE: LazyLock<Mutex<Engine>> = LazyLock::new(|| Mutex::new(Engine::new()));
#[cfg(not(test))]
static TICKER_RUNNING: AtomicBool = AtomicBool::new(false);

fn engine() -> std::sync::MutexGuard<'static, Engine> {
   ENGINE.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(not(test))]
fn any_moving_now() -> bool {
   engine().any_moving(Instant::now())
}

/// Starts the 12 ms refresh ticker when it is not running yet.
#[cfg(not(test))]
fn ensure_ticker() {
   if TICKER_RUNNING.swap(true, Ordering::AcqRel) {
      return;
   }
   std::thread::spawn(|| {
      loop {
         std::thread::sleep(Duration::from_millis(TICK_MS));
         crate::ui_tap::request_refresh();
         if !any_moving_now() {
            TICKER_RUNNING.store(false, Ordering::Release);
            if !any_moving_now() || TICKER_RUNNING.swap(true, Ordering::AcqRel) {
               break;
            }
         }
      }
   });
}

/// Sets the open/collapsed state that a panel slides to. Safe to call on every
/// layout with the same value.
pub(crate) fn set_target(panel: Panel, hidden: bool) {
   #[cfg(test)]
   {
      let _ = hidden;
      snap(panel, hidden);
   }
   #[cfg(not(test))]
   {
      let now = Instant::now();
      let mut guard = engine();
      let motion = &mut guard.motions[panel.index()];
      let to = if hidden { 1.0 } else { 0.0 };
      if !motion.moving() && (motion.hidden - to).abs() <= EPS && (motion.target - to).abs() <= EPS
      {
         return;
      }
      let less_motion = phencord_backdrop::prefers_less_motion();
      motion.set_target(hidden, now, less_motion);
      let moving = guard.any_moving(now);
      drop(guard);
      if moving {
         ensure_ticker();
         crate::ui_tap::request_refresh();
      }
   }
}

/// Jumps to a state without an animation.
#[cfg(test)]
pub(crate) fn snap(panel: Panel, hidden: bool) {
   engine().motions[panel.index()].snap(hidden);
}

/// Current hidden fraction (`0` open, `1` collapsed) of a panel.
pub(crate) fn fraction(panel: Panel) -> f32 {
   engine().value(panel, Instant::now())
}

/// Hidden fraction and the state the panel is sliding toward.
pub(crate) fn state_for(panel: Panel) -> (f32, bool) {
   let mut guard = engine();
   let motion = &mut guard.motions[panel.index()];
   let value = motion.value(Instant::now());
   (value, motion.target > 0.5)
}

// ---------------------------------------------------------------------------
// Frame state for the `Div` panels
// ---------------------------------------------------------------------------

/// What the layout of the current frame has shown for the element panels.
struct FrameState {
   present: [bool; COUNT],
   hide:    [bool; COUNT],
}

impl FrameState {
   const fn new() -> Self {
      Self {
         present: [false; COUNT],
         hide:    [false; COUNT],
      }
   }
}

static FRAME: Mutex<FrameState> = Mutex::new(FrameState::new());

/// Called at the start of every layout frame. An element panel that was in the
/// previous frame without a hide request slides open again.
pub(crate) fn begin_frame() {
   let previous = {
      let mut frame = FRAME.lock().unwrap_or_else(PoisonError::into_inner);
      std::mem::replace(&mut *frame, FrameState::new())
   };
   for panel in Panel::ELEMENTS {
      let idx = panel.index();
      if previous.present[idx] && !previous.hide[idx] {
         set_target(panel, false);
      }
   }
}

/// Marks an element panel as laid out in this frame and makes sure the paint
/// bounds probe is attached.
pub(crate) fn note_present(panel: Panel) {
   let mut frame = FRAME.lock().unwrap_or_else(PoisonError::into_inner);
   frame.present[panel.index()] = true;
   drop(frame);
   WANT_BOUNDS.store(true, Ordering::Release);
   if !PROBE_DONE.load(Ordering::Acquire) && !PROBE_POSTED.swap(true, Ordering::AcqRel) {
      crate::ui_tap::post_ui_thread();
   }
}

/// Whether the plugin asked to hide an element panel in this frame.
pub(crate) fn hide_requested(panel: Panel) -> bool {
   let frame = FRAME.lock().unwrap_or_else(PoisonError::into_inner);
   frame.hide[panel.index()]
}

/// Records that the plugin asked to hide an element panel in this frame.
pub(crate) fn request_hide(panel: Panel) {
   {
      let mut frame = FRAME.lock().unwrap_or_else(PoisonError::into_inner);
      frame.hide[panel.index()] = true;
   }
   set_target(panel, true);
}

// ---------------------------------------------------------------------------
// Painted bounds of the element panels
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Default)]
struct Painted {
   at:     Option<Instant>,
   bounds: Option<[f32; 4]>,
}

impl Painted {
   const fn empty() -> Self {
      Self {
         at:     None,
         bounds: None,
      }
   }

   fn add(&mut self, now: Instant, quad: [f32; 4]) {
      if !quad.iter().all(|v| v.is_finite()) || quad[2] <= 0.0 || quad[3] <= 0.0 {
         return;
      }
      let same_frame = self
         .at
         .is_some_and(|at| now.saturating_duration_since(at) <= PAINT_FRAME_GAP);
      self.bounds = match self.bounds {
         Some(prev) if same_frame => {
            Some([
               prev[0].min(quad[0]),
               prev[1].min(quad[1]),
               prev[2].max(quad[2]),
               prev[3].max(quad[3]),
            ])
         },
         _ => Some([quad[0], quad[1], quad[2], quad[3]]),
      };
      self.at = Some(now);
   }
}

static PAINTED: Mutex<[Painted; 2]> = Mutex::new([Painted::empty(), Painted::empty()]);
static WANT_BOUNDS: AtomicBool = AtomicBool::new(false);
static PROBE_DONE: AtomicBool = AtomicBool::new(false);
static PROBE_POSTED: AtomicBool = AtomicBool::new(false);

/// Whether the paint detour should observe quad bounds.
pub(crate) fn wants_bounds() -> bool {
   WANT_BOUNDS.load(Ordering::Relaxed)
}

/// Runs on Discord's UI thread: attaches the paint hook once so the element
/// panels' painted bounds can be measured. Falls back to fixed sizes when the
/// hook is unavailable.
pub(crate) fn on_ui_thread() {
   if !WANT_BOUNDS.load(Ordering::Acquire)
      || PROBE_DONE.load(Ordering::Acquire)
      || !PROBE_POSTED.load(Ordering::Acquire)
   {
      return;
   }
   match crate::theme_paint::attach_for_backdrop() {
      crate::theme_paint::QuadHook::Attached => {
         PROBE_DONE.store(true, Ordering::Release);
         PROBE_POSTED.store(false, Ordering::Release);
      },
      crate::theme_paint::QuadHook::Busy => {
         PROBE_POSTED.store(false, Ordering::Release);
      },
      crate::theme_paint::QuadHook::Missing => {
         PROBE_DONE.store(true, Ordering::Release);
         PROBE_POSTED.store(false, Ordering::Release);
      },
   }
}

/// Called by the paint hook for every painted quad with its element-id path and
/// its `[x, y, x2, y2]` bounds in points.
pub(crate) fn observe_path(path: &[PathNode<'_>], quad: [f32; 4]) {
   let mut panel = None;
   for node in path {
      if let Some(found) = node.id.and_then(Panel::from_element_id) {
         panel = Some(found);
      }
   }
   let Some(panel) = panel else {
      return;
   };
   let Some(idx) = panel.element_index() else {
      return;
   };
   let now = Instant::now();
   let mut painted = PAINTED.lock().unwrap_or_else(PoisonError::into_inner);
   painted[idx].add(now, quad);
}

/// Width and height of an element panel in points, measured from its painted
/// quads. `None` until it was painted once.
pub(crate) fn measured_size(panel: Panel) -> Option<(f32, f32)> {
   let idx = panel.element_index()?;
   let painted = PAINTED.lock().unwrap_or_else(PoisonError::into_inner);
   let b = painted[idx].bounds?;
   let width = b[2] - b[0];
   let height = b[3] - b[1];
   (width.is_finite() && height.is_finite() && width > 0.0 && height > 0.0)
      .then_some((width, height))
}

/// Height the composer needs to slide out of view, including vertical padding
/// that its painted children do not cover.
pub(crate) fn composer_slide_height(vertical_padding: f32) -> f32 {
   measured_size(Panel::MessageInput).map_or(FALLBACK_COMPOSER_HEIGHT, |(_, height)| {
      height + vertical_padding.max(0.0)
   })
}

/// Width the profile popout needs to slide out of view.
pub(crate) fn profile_slide_width() -> f32 {
   measured_size(Panel::Profile).map_or(FALLBACK_PROFILE_WIDTH, |(width, _)| width)
}

#[cfg(test)]
mod tests {
   use super::*;

   fn at(base: Instant, ms: f32) -> Instant {
      base + Duration::from_secs_f32(ms / 1000.0)
   }

   #[test]
   fn open_and_close_follow_the_member_list_curve() {
      let t0 = Instant::now();
      let mut engine = Engine::new();
      assert_eq!(engine.value(Panel::ChannelList, t0), 0.0, "open by default");

      engine.set(Panel::ChannelList, true, t0, false);
      assert_eq!(
         engine.value(Panel::ChannelList, t0),
         0.0,
         "starts at the open width"
      );
      let half = engine.value(Panel::ChannelList, at(t0, 100.0));
      assert!(
         (half - 0.875).abs() < 0.001,
         "cubic ease-out at half time: {half}"
      );
      assert_eq!(engine.value(Panel::ChannelList, at(t0, 201.0)), 1.0);
      assert!(!engine.motions[0].moving(), "settled at 200 ms");

      // The same curve opens again at the same 200 ms.
      engine.set(Panel::ChannelList, false, at(t0, 300.0), false);
      assert_eq!(engine.value(Panel::ChannelList, at(t0, 300.0)), 1.0);
      assert!((engine.value(Panel::ChannelList, at(t0, 400.0)) - 0.125).abs() < 0.001);
      assert_eq!(engine.value(Panel::ChannelList, at(t0, 501.0)), 0.0);
      assert!(!engine.motions[0].moving());
   }

   #[test]
   fn a_repeated_hide_request_does_not_restart_or_stall() {
      let t0 = Instant::now();
      let mut engine = Engine::new();
      engine.set(Panel::MessageInput, true, t0, false);
      let at50 = at(t0, 50.0);
      let first = engine.value(Panel::MessageInput, at50);
      // The plugin asks to hide on every layout frame.
      engine.set(Panel::MessageInput, true, at50, false);
      engine.set(Panel::MessageInput, true, at(t0, 80.0), false);
      let after = engine.value(Panel::MessageInput, at(t0, 100.0));
      assert!(after > first, "still moving after repeated requests");
      assert_eq!(engine.value(Panel::MessageInput, at(t0, 200.0)), 1.0);
   }

   #[test]
   fn rapid_toggle_retargets_from_the_current_position() {
      let t0 = Instant::now();
      let mut engine = Engine::new();
      engine.set(Panel::ServerList, true, t0, false);
      let mid_time = at(t0, 100.0);
      let mid = engine.value(Panel::ServerList, mid_time);
      assert!((mid - 0.875).abs() < 0.001);

      // Toggle back at 100 ms: no jump, duration is 200 ms times the rest.
      engine.set(Panel::ServerList, false, mid_time, false);
      assert_eq!(engine.value(Panel::ServerList, mid_time), mid);
      let rest_ms = 200.0 * mid;
      assert!((engine.motions[1].duration_ms - rest_ms).abs() < 0.01);
      assert!(engine.value(Panel::ServerList, at(mid_time, rest_ms * 0.5)) < mid);
      assert!(engine.value(Panel::ServerList, at(mid_time, rest_ms * 0.5)) > 0.0);
      assert_eq!(
         engine.value(Panel::ServerList, at(mid_time, rest_ms + 1.0)),
         0.0
      );

      // A burst of clicks ends on the last target and stays within 0..1.
      let mut now = t0;
      let mut last = 0.0;
      for (i, hidden) in [true, false, true, true, false, true, false]
         .into_iter()
         .enumerate()
      {
         now = at(t0, 20.0 * (i as f32 + 1.0));
         let before = engine.value(Panel::Profile, now);
         engine.set(Panel::Profile, hidden, now, false);
         let after = engine.value(Panel::Profile, now);
         assert!((before - after).abs() < 0.001, "no jump at toggle {i}");
         last = if hidden { 1.0 } else { 0.0 };
      }
      let end = engine.value(Panel::Profile, at(now, 1000.0));
      assert_eq!(end, last, "lands on the last requested state");
      assert!(!engine.motions[3].moving(), "never stuck half way");
   }

   #[test]
   fn less_motion_snaps_without_tweening() {
      let t0 = Instant::now();
      let mut engine = Engine::new();
      engine.set(Panel::Profile, true, t0, true);
      assert_eq!(engine.value(Panel::Profile, t0), 1.0);
      assert!(!engine.motions[3].moving());
      engine.set(Panel::Profile, false, at(t0, 10.0), true);
      assert_eq!(engine.value(Panel::Profile, at(t0, 10.0)), 0.0);
      assert!(!engine.motions[3].moving());
   }

   #[test]
   fn painted_quads_union_within_a_frame_and_reset_on_the_next() {
      let t0 = Instant::now();
      let mut painted = Painted::empty();
      painted.add(t0, [100.0, 400.0, 405.0, 440.0]);
      painted.add(at(t0, 1.0), [100.0, 400.0, 200.0, 445.0]);
      assert_eq!(painted.bounds, Some([100.0, 400.0, 405.0, 445.0]));
      // Next frame, panel slid right by 10 points: width stays the same.
      painted.add(at(t0, 20.0), [110.0, 400.0, 415.0, 445.0]);
      assert_eq!(painted.bounds, Some([110.0, 400.0, 415.0, 445.0]));
      // Bad rectangles are ignored.
      painted.add(at(t0, 21.0), [f32::NAN, 0.0, 1.0, 1.0]);
      painted.add(at(t0, 21.0), [0.0, 0.0, 0.0, 10.0]);
      assert_eq!(painted.bounds, Some([110.0, 400.0, 415.0, 445.0]));
   }
}
