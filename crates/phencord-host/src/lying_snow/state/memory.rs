//! Which snow is remembered: one entry for every element with snow on it, and
//! the oldest one goes when there are too many.
#![forbid(unsafe_code)]

use std::time::{
   Duration,
   Instant,
};

use super::{
   super::{
      geom::seed_from_key,
      pile::Pile,
   },
   SnowStore,
};

/// Maximum number of active `Pile` instances tracked at once.
pub(crate) const MAX_PILES: usize = 128;

pub(super) struct PileEntry {
   pub(super) pile:       Pile,
   pub(super) last_seen:  Instant,
   pub(super) access_seq: u64,
   /// Where the edge begins in the window, once the mouse has moved.
   pub(super) left:       Option<f32>,
   pub(super) width:      f32,
   pub(super) edge:       f32,
}

impl PileEntry {
   /// The pile and where it begins in the window, when both is known.
   pub(super) fn placed(&mut self) -> Option<(&mut Self, f32)> {
      let left = self.left.filter(|_| self.width > 0.0)?;
      Some((self, left))
   }
}

impl SnowStore {
   pub(super) fn get_or_insert(
      &mut self,
      key: u64,
      css_width_hint: Option<f32>,
      edge_default: f32,
      now: Instant,
      snowed_for: Option<Duration>,
   ) -> &mut PileEntry {
      self.access_seq = self.access_seq.wrapping_add(1);
      let seq = self.access_seq;
      if !self.piles.contains_key(&key) {
         while self.piles.len() >= MAX_PILES {
            let Some((&oldest_key, _)) = self
               .piles
               .iter()
               .min_by_key(|(_, e)| (e.last_seen, e.access_seq))
            else {
               break;
            };
            self.piles.remove(&oldest_key);
         }
         let seed = seed_from_key(key);
         let pile = match snowed_for {
            Some(time) => {
               let mut pile = Pile::new(seed);
               pile.grow(time.as_secs_f32());
               pile
            },
            None => Pile::full(seed),
         };
         let width = css_width_hint
            .filter(|w| w.is_finite() && *w > 0.0)
            .unwrap_or(0.0);
         self.piles.insert(key, PileEntry {
            pile,
            last_seen: now,
            access_seq: seq,
            left: None,
            width,
            edge: edge_default,
         });
      }
      let entry = self.piles.get_mut(&key).expect("just inserted");
      entry.last_seen = now;
      entry.access_seq = seq;
      if entry.width <= 0.0 {
         if let Some(w) = css_width_hint.filter(|w| w.is_finite() && *w > 0.0) {
            entry.width = w;
         }
      }
      if entry.edge <= 0.0 && edge_default > 0.0 {
         entry.edge = edge_default;
      }
      entry
   }
}
