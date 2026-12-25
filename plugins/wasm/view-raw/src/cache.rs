//! Bounded O(1)-indexed message ring cache and `2.0.101686` + legacy `msg`
//! ancestor parsers.

#![forbid(unsafe_code)]

use std::collections::{
   HashSet,
   VecDeque,
};

use phencord_sdk::{
   ParentTarget,
   UiAncestorInfo,
   UiLeafTarget,
   UiNodeSnapshot,
   UiTarget,
};
use serde_json::Value;

use crate::format::{
   ViewRawSettings,
   format_raw_json_owned,
};

pub(crate) const BAR_TEXT_ID: &str = "bar-text-{}-{}";
pub(crate) const MAX_RAW_MESSAGE_CACHE_ENTRIES: usize = 256;
pub(crate) const MAX_RAW_MESSAGE_COMPACT_BYTES: usize = 16 * 1024;
pub(crate) const MAX_RAW_MESSAGE_CACHE_TOTAL_BYTES: usize = 2 * 1024 * 1024;

const MESSAGE_PREFIXES: &[&str] = &[
   "message-row-",
   "message-header-",
   "message-author-",
   "message-content-",
   "chat-row-",
];

pub(crate) fn validate_snowflake(raw: &str) -> Option<&str> {
   let trimmed = raw.trim();
   if !(17..=22).contains(&trimmed.len()) || !trimmed.bytes().all(|b| b.is_ascii_digit()) {
      return None;
   }
   trimmed
      .parse::<u64>()
      .ok()
      .filter(|&n| n != 0)
      .map(|_| trimmed)
}

/// How many elements lie between the caption of a button and the bar over a
/// message. It differs from one Discord version to the next, see
/// [`is_message_bar`].
const BAR_DEPTHS: std::ops::RangeInclusive<u8> = 1..=3;

pub(crate) fn hover_bar_targets() -> Vec<UiTarget> {
   BAR_DEPTHS
      .map(|depth| {
         UiTarget::ParentOf(ParentTarget {
            child: UiLeafTarget::IdOrAutomation(BAR_TEXT_ID.to_owned()),
            depth,
         })
      })
      .collect()
}

/// Whether `node` is the message bar itself and not the box around one of its
/// buttons. Discord names the element around the bar and puts the boxes into
/// the bar without a name.
pub(crate) fn is_message_bar(node: &UiNodeSnapshot) -> bool {
   node
      .ancestors
      .first()
      .and_then(|outer| outer.label.as_deref())
      .is_some_and(|label| !label.is_empty())
}

/// The channel of `message_id`, Discord writes it into the name of the row,
/// `chat-messages-<channel>-<message>`.
pub(crate) fn ancestor_channel_id(ancestors: &[UiAncestorInfo], message_id: u64) -> Option<&str> {
   let message = message_id.to_string();
   ancestors.iter().find_map(|a| {
      let (channel, row) = a
         .automation_id
         .as_deref()?
         .strip_prefix("chat-messages-")?
         .split_once('-')?;
      validate_snowflake(channel).filter(|_| row == message)
   })
}

pub(crate) fn parse_prefixed_snowflake(s: &str, prefix: &str) -> Option<u64> {
   s.strip_prefix(prefix)?
      .split(['-', '.'])
      .next()?
      .parse::<u64>()
      .ok()
      .filter(|&n| n != 0)
}

pub(crate) fn ancestor_message_id(ancestors: &[UiAncestorInfo]) -> Option<u64> {
   for a in ancestors {
      for candidate in [a.id_name.as_deref(), a.automation_id.as_deref()]
         .into_iter()
         .flatten()
      {
         for prefix in MESSAGE_PREFIXES {
            if let Some(id) = parse_prefixed_snowflake(candidate, prefix) {
               return Some(id);
            }
         }
      }
      if a.id_name.as_deref() == Some("msg") {
         if let Some(n) = a.id_number.filter(|&v| v != 0) {
            return Some(n);
         }
      }
   }
   None
}

#[derive(Clone, Debug)]
struct CachedRawMessage {
   id:           String,
   id_num:       Option<u64>,
   compact_json: String,
}

#[derive(Debug, Default)]
pub(crate) struct RawMessageCache {
   entries:     VecDeque<CachedRawMessage>,
   ids:         HashSet<u64>,
   total_bytes: usize,
}

fn merge_message_json(previous: String, incoming: String) -> String {
   let (Ok(Value::Object(mut base)), Ok(Value::Object(patch))) = (
      serde_json::from_str::<Value>(&previous),
      serde_json::from_str::<Value>(&incoming),
   ) else {
      return incoming;
   };
   let incoming_replaces_body = patch.contains_key("content") || patch.contains_key("author");
   for (key, value) in patch {
      base.insert(key, value);
   }
   match serde_json::to_string(&Value::Object(base)) {
      Ok(merged) if merged.len() <= MAX_RAW_MESSAGE_COMPACT_BYTES => merged,
      _ if incoming_replaces_body => incoming,
      _ => previous,
   }
}

impl RawMessageCache {
   pub(crate) fn has_id(&self, message_id: u64) -> bool {
      message_id != 0 && self.ids.contains(&message_id)
   }

   pub(crate) fn format_for(&self, message_id: &str, settings: &ViewRawSettings) -> Option<String> {
      let compact = self
         .entries
         .iter()
         .rev()
         .find(|e| e.id == message_id)
         .map(|e| e.compact_json.as_str())?;
      let parsed: Value = serde_json::from_str(compact).ok()?;
      Some(format_raw_json_owned(
         parsed,
         settings.sort_keys,
         settings.strip_sensitive_data,
      ))
   }

   pub(crate) fn len(&self) -> usize {
      self.entries.len()
   }

   pub(crate) fn bytes(&self) -> usize {
      self.total_bytes
   }

   pub(crate) fn insert(&mut self, id: &str, compact_json: String) {
      let compact_json = if let Some(pos) = self.entries.iter().position(|e| e.id == id) {
         if let Some(removed) = self.entries.remove(pos) {
            self.total_bytes = self
               .total_bytes
               .saturating_sub(removed.id.len() + removed.compact_json.len());
            if let Some(n) = removed.id_num {
               self.ids.remove(&n);
            }
            merge_message_json(removed.compact_json, compact_json)
         } else {
            compact_json
         }
      } else {
         compact_json
      };
      let added = id.len().saturating_add(compact_json.len());
      while self.entries.len() >= MAX_RAW_MESSAGE_CACHE_ENTRIES
         || self.total_bytes.saturating_add(added) > MAX_RAW_MESSAGE_CACHE_TOTAL_BYTES
      {
         let Some(oldest) = self.entries.pop_front() else {
            break;
         };
         self.total_bytes = self
            .total_bytes
            .saturating_sub(oldest.id.len() + oldest.compact_json.len());
         if let Some(n) = oldest.id_num {
            self.ids.remove(&n);
         }
      }
      let id_num = id.parse::<u64>().ok().filter(|&n| n != 0);
      if let Some(n) = id_num {
         self.ids.insert(n);
      }
      self.total_bytes = self.total_bytes.saturating_add(added);
      self.entries.push_back(CachedRawMessage {
         id: id.to_owned(),
         id_num,
         compact_json,
      });
   }

   pub(crate) fn clear(&mut self) {
      self.entries.clear();
      self.ids.clear();
      self.total_bytes = 0;
   }
}
