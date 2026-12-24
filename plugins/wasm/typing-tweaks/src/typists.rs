//! Who is typing where, for the line above the message box.

#![forbid(unsafe_code)]

use std::collections::{
   HashMap,
   HashSet,
};

/// Discord takes a person out of the line after this time.
const TYPING_MS: u64 = 10_000;
const MAX_CHANNELS: usize = 64;
const MAX_PER_CHANNEL: usize = 32;
const MAX_BLOCKED: usize = 4_096;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Typist {
   pub(crate) user:   u64,
   pub(crate) name:   String,
   pub(crate) avatar: Option<String>,
   since_ms:          u64,
}

#[derive(Debug, Default)]
pub(crate) struct Typists {
   channels:      HashMap<u64, Vec<Typist>>,
   blocked:       HashSet<u64>,
   /// The person at this computer, who is never in the line.
   pub(crate) me: u64,
}

impl Typists {
   pub(crate) fn set_blocked(&mut self, user: u64, blocked: bool) {
      if !blocked {
         self.blocked.remove(&user);
      } else if self.blocked.len() < MAX_BLOCKED {
         self.blocked.insert(user);
      }
   }

   pub(crate) fn start(
      &mut self,
      channel: u64,
      user: u64,
      name: &str,
      avatar: Option<&str>,
      now_ms: u64,
   ) {
      self.channels.retain(|_, people| {
         people.retain(|p| now_ms.saturating_sub(p.since_ms) < TYPING_MS);
         !people.is_empty()
      });
      if user == self.me
         || (self.channels.len() >= MAX_CHANNELS && !self.channels.contains_key(&channel))
      {
         return;
      }
      let people = self.channels.entry(channel).or_default();
      let typist = Typist {
         user,
         name: name.to_owned(),
         avatar: avatar.map(str::to_owned),
         since_ms: now_ms,
      };
      if let Some(known) = people.iter_mut().find(|p| p.user == user) {
         *known = typist;
      } else if people.len() < MAX_PER_CHANNEL {
         people.push(typist);
      }
   }

   pub(crate) fn stop(&mut self, channel: u64, user: u64) {
      if let Some(people) = self.channels.get_mut(&channel) {
         people.retain(|p| p.user != user);
      }
   }

   /// Everybody who types in `channel`, in the order they began.
   pub(crate) fn in_channel(&self, channel: u64, now_ms: u64) -> Vec<&Typist> {
      self
         .channels
         .get(&channel)
         .into_iter()
         .flatten()
         .filter(|p| now_ms.saturating_sub(p.since_ms) < TYPING_MS)
         .filter(|p| !self.blocked.contains(&p.user))
         .collect()
   }

   /// The people `line` names, in its order.
   pub(crate) fn named_in(&self, line: &str, channel: u64, now_ms: u64) -> Vec<&Typist> {
      let mut found: Vec<(usize, &Typist)> = self
         .in_channel(channel, now_ms)
         .into_iter()
         .filter_map(|p| Some((line.find(&p.name)?, p)))
         .collect();
      found.sort_by_key(|&(at, _)| at);
      found.into_iter().map(|(_, p)| p).collect()
   }
}

/// What the line says instead of "Several people are typing...".
pub(crate) fn several(people: &[&Typist]) -> Option<String> {
   let [first, second, rest @ ..] = people else {
      return None;
   };
   (rest.len() > 1).then(|| {
      format!(
         "{}, {}, and {} others are typing...",
         first.name,
         second.name,
         rest.len()
      )
   })
}
