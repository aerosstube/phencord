//! The messages Discord read last.

#![forbid(unsafe_code)]

use std::{
   collections::VecDeque,
   sync::Arc,
};

/// Enough for the channels people go back and forth between. Discord loads 50
/// messages when it opens one.
const MAX_MESSAGES: usize = 400;
const MAX_BYTES: usize = 1024 * 1024;

/// JSON of messages, oldest first.
#[derive(Default)]
pub(super) struct Heard {
   messages: VecDeque<Arc<str>>,
   bytes:    usize,
}

impl Heard {
   pub(super) fn push(&mut self, message: &str) {
      self.bytes += message.len();
      self.messages.push_back(message.into());
      while self.messages.len() > MAX_MESSAGES || self.bytes > MAX_BYTES {
         let Some(oldest) = self.messages.pop_front() else {
            return;
         };
         self.bytes -= oldest.len();
      }
   }

   pub(super) fn messages(&self) -> Vec<Arc<str>> {
      self.messages.iter().cloned().collect()
   }
}

#[cfg(test)]
mod tests {
   use super::*;

   #[test]
   fn only_the_last_messages_are_kept() {
      let mut heard = Heard::default();
      for n in 0..MAX_MESSAGES + 5 {
         heard.push(&n.to_string());
      }
      let kept = heard.messages();
      assert_eq!((kept.len(), &*kept[0]), (MAX_MESSAGES, "5"));

      let long = "x".repeat(MAX_BYTES / 2);
      heard.push(&long);
      heard.push(&long);
      assert_eq!((heard.messages().len(), heard.bytes), (2, MAX_BYTES));
      heard.push("new");
      assert_eq!(heard.messages(), [long.as_str().into(), "new".into()]);
      heard.push(&"x".repeat(MAX_BYTES + 1));
      assert_eq!((heard.messages().len(), heard.bytes), (0, 0));
   }
}
