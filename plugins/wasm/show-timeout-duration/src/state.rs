//! Streaming bounded Gateway deserializers and timeout cache for
//! `showTimeoutDuration`.

#![forbid(unsafe_code)]

use std::{
   collections::{
      BTreeMap,
      VecDeque,
   },
   fmt,
};

use phencord_sdk::deserialize_opt_id;
use serde::{
   Deserialize,
   de::{
      Deserializer,
      IgnoredAny,
      SeqAccess,
      Visitor,
   },
};

use crate::time_parse::parse_rfc3339_utc_ms;

pub const MAX_GUILDS: usize = 256;
pub const MAX_MEMBERS: usize = 2048;
pub const MAX_SCANNED_MEMBERS: usize = 16_384;

/// Checks whether a numeric `u64` falls in the Discord snowflake range (`>=
/// 10^16`, 17..=20 digits).
pub(crate) fn is_snowflake_u64(value: u64) -> bool {
   value >= 10_000_000_000_000_000
}

fn deserialize_bounded_members<'de, D>(deserializer: D) -> Result<Vec<MemberPayload>, D::Error>
where
   D: Deserializer<'de>,
{
   struct BoundedMembersVisitor;

   impl<'de> Visitor<'de> for BoundedMembersVisitor {
      type Value = Vec<MemberPayload>;

      fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
         f.write_str("a sequence of guild members or null")
      }

      fn visit_none<E>(self) -> Result<Self::Value, E> {
         Ok(Vec::new())
      }

      fn visit_unit<E>(self) -> Result<Self::Value, E> {
         Ok(Vec::new())
      }

      fn visit_some<D: Deserializer<'de>>(self, d: D) -> Result<Self::Value, D::Error> {
         d.deserialize_any(self)
      }

      fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
         let mut out = Vec::new();
         let mut seen = 0usize;
         while out.len() < MAX_MEMBERS && seen < MAX_SCANNED_MEMBERS {
            let Some(member) = seq.next_element::<MemberPayload>()? else {
               return Ok(out);
            };
            seen += 1;
            if member.disabled_until().is_some() {
               out.push(member);
            }
         }
         while seq.next_element::<IgnoredAny>()?.is_some() {}
         Ok(out)
      }
   }

   deserializer.deserialize_any(BoundedMembersVisitor)
}

#[derive(Deserialize)]
pub(crate) struct UserRef {
   #[serde(default, deserialize_with = "deserialize_opt_id")]
   pub id: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct MemberPayload {
   #[serde(default, deserialize_with = "deserialize_opt_id")]
   pub guild_id:                     Option<String>,
   #[serde(default)]
   pub user:                         Option<UserRef>,
   #[serde(default, deserialize_with = "deserialize_opt_id")]
   pub user_id:                      Option<String>,
   /// `None` when it was left out.
   #[serde(default, deserialize_with = "deserialize_present")]
   pub communication_disabled_until: Option<Option<String>>,
}

fn deserialize_present<'de, D>(deserializer: D) -> Result<Option<Option<String>>, D::Error>
where
   D: Deserializer<'de>,
{
   Option::deserialize(deserializer).map(Some)
}

impl MemberPayload {
   fn disabled_until(&self) -> Option<&str> {
      self.communication_disabled_until.as_ref()?.as_deref()
   }

   pub(crate) fn resolved_user_id(&self) -> Option<&str> {
      self
         .user
         .as_ref()
         .and_then(|u| u.id.as_deref())
         .or(self.user_id.as_deref())
   }
}

#[derive(Deserialize)]
pub(crate) struct GuildCreatePayload {
   #[serde(default, deserialize_with = "deserialize_opt_id")]
   pub id:      Option<String>,
   #[serde(default, deserialize_with = "deserialize_bounded_members")]
   pub members: Vec<MemberPayload>,
}

/// `GUILD_MEMBER_LIST_UPDATE` has `ops`, `GUILD_MEMBERS_CHUNK` has `members`.
#[derive(Deserialize)]
pub(crate) struct MemberListUpdatePayload {
   #[serde(default, deserialize_with = "deserialize_opt_id")]
   pub guild_id: Option<String>,
   #[serde(default)]
   pub ops:      Vec<MemberListOp>,
   #[serde(default, deserialize_with = "deserialize_bounded_members")]
   pub members:  Vec<MemberPayload>,
}

/// `SYNC` brings `items`, `INSERT` and `UPDATE` one `item`.
#[derive(Deserialize)]
pub(crate) struct MemberListOp {
   #[serde(default)]
   pub items: Vec<MemberListItem>,
   #[serde(default)]
   pub item:  Option<MemberListItem>,
}

/// A person, or the heading of a group.
#[derive(Deserialize)]
pub(crate) struct MemberListItem {
   #[serde(default)]
   pub member: Option<MemberPayload>,
}

#[derive(Deserialize)]
pub(crate) struct MessagePayload {
   #[serde(default, deserialize_with = "deserialize_opt_id")]
   pub id:     Option<String>,
   #[serde(default)]
   pub author: Option<UserRef>,
}

#[derive(Debug, Default)]
pub struct TimeoutStore {
   guilds:  VecDeque<String>,
   entries: BTreeMap<(String, String), u64>,
   order:   VecDeque<(String, String)>,
}

impl TimeoutStore {
   pub fn len(&self) -> usize {
      self.entries.len()
   }

   pub fn is_empty(&self) -> bool {
      self.entries.is_empty()
   }

   #[cfg(test)]
   pub fn guild_count(&self) -> usize {
      self.guilds.len()
   }

   pub fn clear(&mut self) {
      self.guilds.clear();
      self.entries.clear();
      self.order.clear();
   }

   fn track_guild(&mut self, guild_id: &str) -> bool {
      if let Some(pos) = self.guilds.iter().position(|g| g == guild_id) {
         if pos + 1 != self.guilds.len() {
            if let Some(id) = self.guilds.remove(pos) {
               self.guilds.push_back(id);
            }
         }
         return false;
      }
      let mut evicted = false;
      while self.guilds.len() >= MAX_GUILDS {
         let Some(oldest) = self.guilds.pop_front() else {
            break;
         };
         self.entries.retain(|(g, _), _| g != &oldest);
         self.order.retain(|(g, _)| g != &oldest);
         evicted = true;
      }
      self.guilds.push_back(guild_id.to_owned());
      evicted
   }

   fn set_entry(&mut self, guild_id: &str, user_id: &str, expires_at_ms: u64) -> bool {
      self.track_guild(guild_id);
      let key = (guild_id.to_owned(), user_id.to_owned());
      if let Some(prev) = self.entries.get_mut(&key) {
         if *prev == expires_at_ms {
            return false;
         }
         *prev = expires_at_ms;
         return true;
      }
      while self.entries.len() >= MAX_MEMBERS {
         let Some(oldest) = self.order.pop_front() else {
            break;
         };
         self.entries.remove(&oldest);
      }
      self.order.push_back(key.clone());
      self.entries.insert(key, expires_at_ms);
      true
   }

   fn remove_entry(&mut self, guild_id: &str, user_id: &str) -> bool {
      let key = (guild_id.to_owned(), user_id.to_owned());
      if self.entries.remove(&key).is_none() {
         return false;
      }
      self.order.retain(|k| k != &key);
      true
   }

   /// Applies one member's `communication_disabled_until` update, returning
   /// `true` if state changed. What was left out has not changed, `null` ends
   /// the timeout.
   pub fn apply_member(&mut self, guild_id: &str, member: &MemberPayload, now_ms: u64) -> bool {
      let Some(user_id) = member
         .resolved_user_id()
         .filter(|_| member.communication_disabled_until.is_some())
      else {
         return false;
      };
      if guild_id.is_empty() || user_id.is_empty() {
         return false;
      }
      match member.disabled_until().and_then(parse_rfc3339_utc_ms) {
         Some(expires_at_ms) if expires_at_ms > now_ms => {
            self.set_entry(guild_id, user_id, expires_at_ms)
         },
         _ => self.remove_entry(guild_id, user_id),
      }
   }

   /// Ingests a `GUILD_CREATE` payload's timed-out members (replaces prior
   /// members for that guild).
   pub fn apply_guild_create(&mut self, guild: &GuildCreatePayload, now_ms: u64) -> bool {
      let Some(gid) = guild.id.as_deref().filter(|s| !s.is_empty()) else {
         return false;
      };
      let mut changed = self.track_guild(gid);
      let prev_count = self.entries.len();
      self.entries.retain(|(g, _), _| g != gid);
      self.order.retain(|(g, _)| g != gid);
      if self.entries.len() != prev_count {
         changed = true;
      }
      for member in &guild.members {
         changed |= self.apply_member(gid, member, now_ms);
      }
      changed
   }

   /// Reads the timeouts of the people Discord lists.
   pub fn apply_member_list(&mut self, list: &MemberListUpdatePayload, now_ms: u64) -> bool {
      let Some(gid) = list.guild_id.as_deref() else {
         return false;
      };
      let mut changed = false;
      let items = list
         .ops
         .iter()
         .flat_map(|op| op.items.iter().chain(&op.item));
      let listed = items.filter_map(|item| item.member.as_ref());
      for member in listed.chain(&list.members) {
         changed |= self.apply_member(gid, member, now_ms);
      }
      changed
   }

   /// Removes all expired timeouts at `now_ms` and returns the removed
   /// `(guild_id, user_id)` keys.
   pub fn prune_expired(&mut self, now_ms: u64) -> Vec<(String, String)> {
      let mut removed = Vec::new();
      self.entries.retain(|k, &mut exp| {
         if exp <= now_ms {
            removed.push(k.clone());
            false
         } else {
            true
         }
      });
      if !removed.is_empty() {
         self.order.retain(|k| self.entries.contains_key(k));
      }
      removed
   }

   /// Looks up remaining milliseconds for `(guild_id, user_id)` if known and
   /// active.
   pub fn remaining_ms(&self, guild_id: &str, user_id: &str, now_ms: u64) -> Option<u64> {
      let key = (guild_id.to_owned(), user_id.to_owned());
      let exp = self.entries.get(&key)?;
      exp.checked_sub(now_ms).filter(|&rem| rem > 0)
   }
}
