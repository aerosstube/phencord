//! State machine, clocks, mouse-sweep dispatch, and frame pacing for lying snow
//! (`Pile` physics stays untouched in `pile.rs`, `memory.rs` decides which
//! snow is kept, `men.rs` has the snowmen).
#![forbid(unsafe_code)]

mod memory;
mod men;

use std::{
   collections::HashMap,
   time::{
      Duration,
      Instant,
   },
};

#[cfg(test)] pub(crate) use memory::MAX_PILES;
use memory::PileEntry;
use men::ManEntry;
pub(crate) use men::{
   FOOT,
   ManInput,
   ManPlan,
   PAINTED,
};

pub(crate) use super::geom::SnowStretches;
use super::{
   geom::{
      MouseTracker,
      classify_stretches,
      clip_segment_to_rect,
      in_host_square,
      point_in_rect,
      segment_enters_host_square,
      segment_overlaps_rect,
   },
   pile::Grain,
};

/// Growing snow is drawn again after its fastest place won or lost this much
/// depth, that is about a fifth of a pixel.
pub(crate) const GROWN_UNSEEN: f32 = 1.0 / 160.0;
/// It waits no shorter and no longer than this for it, in seconds.
pub(crate) const GROW_PAUSE: [f32; 2] = [1.0 / 30.0, 4.0];
/// A snowman who only turns his head is drawn so often.
pub(crate) const LOOK_PAUSE: Duration = Duration::from_millis(33);
/// Minimum interval between grain-animation frames (60 Hz cap).
pub(crate) const GRAIN_FRAME_INTERVAL: Duration = Duration::from_nanos(16_666_667);
/// Edges narrower than this (server/folder/DM icons) drop all snow at once when
/// the cursor enters the host square below the edge.
pub(crate) const SMALL_ICON_MAX_WIDTH: f32 = 64.0;
/// Same horizontal push scaling as `pile.rs` (`PUSH = 0.16`).
const MOUSE_PUSH_SCALE: f32 = 0.16;
/// Margin matching `pile.rs` `BRUSH` + `REACH` for fast mouse-move precheck.
const SWEEP_X_PAD: f32 = 16.0;
const SWEEP_Y_PAD: f32 = 4.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct SnowSettings {
   pub(crate) lying:       bool,
   pub(crate) falling:     bool,
   pub(crate) less_motion: bool,
}

impl SnowSettings {
   pub(crate) const OFF: Self = Self {
      lying:       false,
      falling:     false,
      less_motion: false,
   };

   pub(super) fn is_live(self) -> bool {
      self.lying && !self.less_motion
   }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct SnowRenderPlan {
   pub(crate) stretches: SnowStretches,
   pub(crate) grains:    Vec<Grain>,
   pub(crate) edge_px:   f32,
}

/// Timer instruction returned by [`SnowStore`] to its caller.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TimerAction {
   Keep,
   Cancel,
   Schedule(Duration),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct TickOutcome {
   pub(crate) repaint: bool,
   pub(crate) timer:   TimerAction,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct MouseMoveInput {
   pub(crate) key:           u64,
   pub(crate) window:        usize,
   pub(crate) phase:         u8,
   pub(crate) pos:           [f32; 2],
   pub(crate) bounds:        [f32; 4],
   pub(crate) content_mask:  [f32; 4],
   pub(crate) edge_pts:      f32,
   pub(crate) edge_ratio:    f32,
   pub(crate) is_hovered:    bool,
   pub(crate) settings_open: bool,
}

pub(crate) struct SnowStore {
   piles:          HashMap<u64, PileEntry>,
   men:            HashMap<u64, ManEntry>,
   mouse:          MouseTracker,
   settings:       SnowSettings,
   access_seq:     u64,
   /// Since when there is snow.
   began:          Option<Instant>,
   last_grow:      Option<Instant>,
   last_fall:      Option<Instant>,
   last_repaint:   Option<Instant>,
   scheduled_wake: Option<Instant>,
}

impl Default for SnowStore {
   fn default() -> Self {
      Self::new()
   }
}

impl SnowStore {
   pub(crate) fn new() -> Self {
      Self {
         piles:          HashMap::new(),
         men:            HashMap::new(),
         mouse:          MouseTracker::default(),
         settings:       SnowSettings::OFF,
         access_seq:     0,
         began:          None,
         last_grow:      None,
         last_fall:      None,
         last_repaint:   None,
         scheduled_wake: None,
      }
   }

   #[cfg(test)]
   pub(crate) fn pile_count(&self) -> usize {
      self.piles.len()
   }

   #[cfg(test)]
   pub(crate) fn contains_pile(&self, key: u64) -> bool {
      self.piles.contains_key(&key)
   }

   /// Updates active snow settings. Switching `falling` on/off while lying snow
   /// stays live keeps existing piles in place so grown or swept drifts never
   /// jump; only newly created piles use the new `falling` initial depth.
   fn sync_settings(&mut self, settings: SnowSettings) -> TimerAction {
      let same_regime =
         self.settings.lying == settings.lying && self.settings.less_motion == settings.less_motion;
      self.settings = settings;
      if same_regime {
         return TimerAction::Keep;
      }
      self.piles.clear();
      self.men.clear();
      self.began = None;
      self.last_grow = None;
      self.last_fall = None;
      self.last_repaint = None;
      self.scheduled_wake = None;
      if !settings.is_live() {
         self.mouse.clear();
      }
      TimerAction::Cancel
   }

   pub(crate) fn clear(&mut self) -> TimerAction {
      self.sync_settings(SnowSettings::OFF)
   }

   pub(crate) fn on_foreground_changed(
      &mut self,
      now: Instant,
      settings: SnowSettings,
      in_front: bool,
   ) -> TimerAction {
      let mode_timer = self.sync_settings(settings);
      if !settings.is_live() {
         return mode_timer;
      }
      if !in_front {
         self.advance_growth(now, true);
         self.last_grow = None;
         self.mouse.clear();
         self.men_lose_the_mouse();
         if !self.is_lively() {
            self.scheduled_wake = None;
            return TimerAction::Cancel;
         }
         return TimerAction::Keep;
      }
      self.last_grow = None;
      self.advance_growth(now, true);
      self.plan_timer(now, true)
   }

   pub(crate) fn prepare_frame(
      &mut self,
      key: u64,
      css_width_hint: Option<f32>,
      css_edge_px: f32,
      now: Instant,
      settings: SnowSettings,
      in_front: bool,
   ) -> (Option<SnowRenderPlan>, TimerAction) {
      let mode_timer = self.sync_settings(settings);
      if !settings.lying {
         return (None, mode_timer);
      }

      let edge_default = css_edge_px.max(0.0);
      if settings.less_motion {
         let entry = self.get_or_insert(key, css_width_hint, edge_default, now, None);
         let w = entry.width.max(1.0);
         let raw = entry.pile.stretches(w);
         let depth = raw.first().map_or(1.0, |s| s.depth);
         return (
            Some(SnowRenderPlan {
               stretches: SnowStretches::FullWidth { depth },
               grains:    Vec::new(),
               edge_px:   entry.edge,
            }),
            mode_timer,
         );
      }

      self.advance_growth(now, in_front);
      self.advance_fall(now);

      // A new pile has all the snow that fell since there is any. When none
      // falls it is full. Existing piles keep their depth and their holes.
      let snowed_for = self.snowed_for(now);
      let entry = self.get_or_insert(key, css_width_hint, edge_default, now, snowed_for);
      let query_w = if entry.width > 0.0 { entry.width } else { 1.0 };
      let raw = entry.pile.stretches(query_w);
      let stretches = classify_stretches(raw, entry.width, query_w);
      let grains = entry.pile.grains().to_vec();
      let edge_px = entry.edge;

      let timer = self.plan_timer(now, in_front);
      (
         Some(SnowRenderPlan {
            stretches,
            grains,
            edge_px,
         }),
         timer,
      )
   }

   /// For how long it has been snowing, `None` when it does not.
   fn snowed_for(&mut self, now: Instant) -> Option<Duration> {
      let began = *self.began.get_or_insert(now);
      self
         .settings
         .falling
         .then(|| now.saturating_duration_since(began))
   }

   pub(crate) fn on_mouse_move(
      &mut self,
      input: MouseMoveInput,
      now: Instant,
      settings: SnowSettings,
      in_front: bool,
   ) -> TickOutcome {
      let mode_timer = self.sync_settings(settings);
      if !settings.is_live() {
         return TickOutcome {
            repaint: false,
            timer:   mode_timer,
         };
      }
      if !input.pos.iter().all(|v| v.is_finite())
         || !input.bounds.iter().all(|v| v.is_finite())
         || !input.content_mask.iter().all(|v| v.is_finite())
      {
         return TickOutcome {
            repaint: false,
            timer:   TimerAction::Keep,
         };
      }

      if input.phase == 0 {
         self.mouse.record_capture(input.window, input.pos, now);
         return TickOutcome {
            repaint: false,
            timer:   TimerAction::Keep,
         };
      }
      if input.phase != 1 {
         return TickOutcome {
            repaint: false,
            timer:   TimerAction::Keep,
         };
      }

      let (prev_pos, dt) = self.mouse.read_bubble(input.window, input.pos, now);
      let [bx, by, bw, bh] = input.bounds;
      if bw < 1.0 || bh < 1.0 {
         return TickOutcome {
            repaint: false,
            timer:   TimerAction::Keep,
         };
      }
      let live_edge =
         if input.edge_ratio.is_finite() && input.edge_ratio > 0.0 && input.edge_ratio <= 1.0 {
            bh * input.edge_ratio
         } else {
            input.edge_pts.max(0.0)
         };

      self.catch_up(now, in_front);
      let Some(entry) = self.piles.get_mut(&input.key) else {
         return TickOutcome {
            repaint: false,
            timer:   TimerAction::Keep,
         };
      };
      // Only what is on the screen hears the mouse, however long ago it was
      // drawn.
      entry.last_seen = now;
      entry.left = bx;
      entry.width = bw;
      entry.edge = live_edge;

      let Some(from) = prev_pos else {
         return TickOutcome {
            repaint: false,
            timer:   TimerAction::Keep,
         };
      };
      if input.settings_open {
         return TickOutcome {
            repaint: false,
            timer:   TimerAction::Keep,
         };
      }
      let [mx, my, mw, mh] = input.content_mask;
      if mw <= 0.0 || mh <= 0.0 {
         return TickOutcome {
            repaint: false,
            timer:   TimerAction::Keep,
         };
      }
      if point_in_rect(input.pos, input.bounds) && !input.is_hovered {
         return TickOutcome {
            repaint: false,
            timer:   TimerAction::Keep,
         };
      }

      let edge_origin = [bx, by + live_edge];
      let local_from = [from[0] - edge_origin[0], from[1] - edge_origin[1]];
      let local_to = [input.pos[0] - edge_origin[0], input.pos[1] - edge_origin[1]];
      let local_mask = [mx - edge_origin[0], my - edge_origin[1], mw, mh];

      let mut changed = false;
      if bw < SMALL_ICON_MAX_WIDTH && !in_host_square(local_from, bw) {
         if let Some(hit) = segment_enters_host_square(local_from, local_to, bw) {
            if point_in_rect(hit, local_mask) {
               let push = (local_to[0] - local_from[0]) / dt.max(1.0 / 240.0) * MOUSE_PUSH_SCALE;
               changed |= entry.pile.drop_all(push, [bw, live_edge]);
            }
         }
      }

      let sweep_rect = [
         -SWEEP_X_PAD,
         -live_edge - SWEEP_Y_PAD,
         bw + 2.0 * SWEEP_X_PAD,
         live_edge + 2.0 * SWEEP_Y_PAD,
      ];
      if segment_overlaps_rect(local_from, local_to, sweep_rect) {
         if let Some((c_from, c_to)) = clip_segment_to_rect(local_from, local_to, local_mask) {
            let size = [bw, live_edge];
            changed |= entry.pile.sweep([c_from, c_to], dt, size, entry.man);
         }
      }

      if !changed {
         return TickOutcome {
            repaint: false,
            timer:   TimerAction::Keep,
         };
      }

      self.last_fall.get_or_insert(now);
      self.on_visual_change(now, in_front)
   }

   pub(crate) fn on_mouse_exit(&mut self, window: usize, now: Instant) -> TickOutcome {
      self.mouse.on_exit(window);
      if self.men_lose_the_mouse() {
         return self.on_visual_change(now, true);
      }
      TickOutcome {
         repaint: false,
         timer:   TimerAction::Keep,
      }
   }

   pub(crate) fn on_timer(
      &mut self,
      now: Instant,
      settings: SnowSettings,
      in_front: bool,
   ) -> TickOutcome {
      let mode_timer = self.sync_settings(settings);
      if !settings.is_live() {
         return TickOutcome {
            repaint: false,
            timer:   mode_timer,
         };
      }
      if self.scheduled_wake.is_some_and(|w| now >= w) {
         self.scheduled_wake = None;
      }
      let was_lively = self.is_lively() || self.any_man_looks_around();
      self.advance_fall(now);
      let is_lively = self.is_lively();

      let has_grown = in_front && self.any_can_grow();
      self.advance_growth(now, in_front);

      let repaint = was_lively || is_lively || has_grown;
      if repaint {
         self.last_repaint = Some(now);
      }
      let timer = self.plan_timer(now, in_front);
      TickOutcome { repaint, timer }
   }

   fn on_visual_change(&mut self, now: Instant, in_front: bool) -> TickOutcome {
      let can_repaint_now = self
         .last_repaint
         .is_none_or(|last| now.saturating_duration_since(last) >= GRAIN_FRAME_INTERVAL);
      if can_repaint_now {
         self.last_repaint = Some(now);
         let timer = self.plan_timer(now, in_front);
         TickOutcome {
            repaint: true,
            timer,
         }
      } else {
         let last = self.last_repaint.unwrap_or(now);
         let timer = self.schedule_by(now, last + GRAIN_FRAME_INTERVAL);
         TickOutcome {
            repaint: false,
            timer,
         }
      }
   }

   fn plan_timer(&mut self, now: Instant, in_front: bool) -> TimerAction {
      if self.is_lively() {
         let base = self.last_repaint.unwrap_or(now).max(now);
         return self.schedule_by(now, base + GRAIN_FRAME_INTERVAL);
      }
      let growth = self.any_can_grow().then(|| self.grow_pause());
      let looks = self.any_man_looks_around().then_some(LOOK_PAUSE);
      let pauses = [growth, looks, self.next_man_wakes_in(now)];
      let next = pauses.into_iter().flatten().min();
      if let Some(pause) = next.filter(|_| in_front) {
         return self.schedule_by(now, now + pause);
      }
      if self.scheduled_wake.take().is_some() {
         TimerAction::Cancel
      } else {
         TimerAction::Keep
      }
   }

   /// Keeps a wake that is planned already and comes early enough, or frames
   /// for other reasons would put it off again and again.
   fn schedule_by(&mut self, now: Instant, target: Instant) -> TimerAction {
      let is_planned = self
         .scheduled_wake
         .is_some_and(|wake| wake > now && wake <= target);
      if is_planned {
         return TimerAction::Keep;
      }
      self.scheduled_wake = Some(target);
      TimerAction::Schedule(target.saturating_duration_since(now))
   }

   /// A window where nothing changes is not drawn for minutes. That time is
   /// over before the mouse takes some snow away, or the hole would be full
   /// again.
   fn catch_up(&mut self, now: Instant, in_front: bool) {
      self.advance_growth(now, in_front);
      if !self.is_lively() {
         self.advance_fall(now);
      }
   }

   fn advance_growth(&mut self, now: Instant, in_front: bool) {
      if !in_front {
         self.last_grow = None;
         return;
      }
      if let Some(prev) = self.last_grow {
         let dt = now.saturating_duration_since(prev).as_secs_f32();
         if dt > 0.0 {
            for entry in self.piles.values_mut() {
               entry.pile.grow(dt);
            }
         }
      }
      self.last_grow = Some(now);
   }

   fn advance_fall(&mut self, now: Instant) {
      let time = self.last_fall.map_or(0.0, |prev| {
         now.saturating_duration_since(prev).as_secs_f32()
      });
      if time > 0.0 {
         for entry in self.piles.values_mut() {
            entry.pile.fall(time);
         }
         self.men_pass(time);
      }
      let is_needed = self.is_lively() || self.any_man_is_busy();
      self.last_fall = is_needed.then_some(now);
   }

   /// Whether every frame is another picture.
   fn is_lively(&self) -> bool {
      self.piles.values().any(|e| !e.pile.grains().is_empty()) || self.any_man_moves()
   }

   fn any_can_grow(&self) -> bool {
      self.piles.values().any(|e| !e.pile.is_full())
   }

   /// Until the growing snow looks different.
   fn grow_pause(&self) -> Duration {
      let paces = self.piles.values().map(|e| e.pile.pace());
      let pause = GROWN_UNSEEN / paces.fold(0.0, f32::max);
      Duration::from_secs_f32(pause.clamp(GROW_PAUSE[0], GROW_PAUSE[1]))
   }
}
