//! Who is timed out and which servers have paused their invites.

#![forbid(unsafe_code)]

use std::collections::{
   BTreeMap,
   VecDeque,
};

use crate::parse::{
   GuildPayload,
   MAX_STR_BYTES,
   MemberListPayload,
   MemberPayload,
   parse_iso8601_unix_ms,
};

pub const MAX_GUILDS: usize = 256;
pub const MAX_TIMEOUTS: usize = 2048;
const FEATURE_PAUSED: &str = "INVITES_DISABLED";

fn id(raw: Option<&str>) -> Option<u64> {
   raw?.parse().ok().filter(|&id| id != 0)
}

#[derive(Debug, Default)]
struct Guild {
   name:         String,
   /// Paused until somebody lets people in again.
   paused:       bool,
   paused_until: Option<u64>,
}

#[derive(Debug, Default)]
pub(crate) struct Store {
   guilds:   BTreeMap<u64, Guild>,
   /// When the timeout of a person on a server ends.
   timeouts: BTreeMap<(u64, u64), u64>,
   order:    VecDeque<(u64, u64)>,
}

impl Store {
   pub(crate) fn clear(&mut self) {
      *self = Self::default();
   }

   #[cfg(test)]
   pub(crate) fn sizes(&self) -> (usize, usize) {
      (self.guilds.len(), self.timeouts.len())
   }

   pub(crate) fn has_timeouts(&self) -> bool {
      !self.timeouts.is_empty()
   }

   pub(crate) fn is_timed_out(&self, guild: u64, user: u64, now_ms: u64) -> bool {
      self
         .timeouts
         .get(&(guild, user))
         .is_some_and(|&until| until > now_ms)
   }

   /// Whether the invites of the one server with this name are paused.
   pub(crate) fn is_paused(&self, name: &str, now_ms: u64) -> bool {
      if name.is_empty() {
         return false;
      }
      let mut named = self.guilds.values().filter(|guild| guild.name == name);
      match (named.next(), named.next()) {
         (Some(guild), None) => {
            guild.paused || guild.paused_until.is_some_and(|until| until > now_ms)
         },
         _ => false,
      }
   }

   /// Forgets the timeouts that are over, `true` if there were any.
   pub(crate) fn prune(&mut self, now_ms: u64) -> bool {
      let before = self.timeouts.len();
      self.timeouts.retain(|_, until| *until > now_ms);
      let pruned = self.timeouts.len() != before;
      if pruned {
         self.order.retain(|key| self.timeouts.contains_key(key));
      }
      pruned
   }

   /// `update` keeps what the event does not tell.
   pub(crate) fn apply_guild(&mut self, payload: &GuildPayload, update: bool, now_ms: u64) {
      if payload.unavailable == Some(true) {
         return;
      }
      let Some(gid) = id(payload.id.as_deref()) else {
         return;
      };
      if !update {
         self.guilds.remove(&gid);
      }
      if self.guilds.len() >= MAX_GUILDS && !self.guilds.contains_key(&gid) {
         self.guilds.pop_first();
      }
      let guild = self.guilds.entry(gid).or_default();
      let props = payload.properties.as_ref();
      let name = props
         .and_then(|p| p.name.as_ref())
         .or(payload.name.as_ref());
      if let Some(name) = name.filter(|name| name.len() <= MAX_STR_BYTES) {
         name.clone_into(&mut guild.name);
      }
      let features = props.and_then(|p| p.features.as_ref());
      if let Some(features) = features.or(payload.features.as_ref()) {
         guild.paused = features.iter().any(|feature| feature == FEATURE_PAUSED);
      }
      let incidents = props.and_then(|p| p.incidents_data.as_ref());
      if let Some(incidents) = incidents.or(payload.incidents_data.as_ref()) {
         guild.paused_until = incidents
            .as_ref()
            .and_then(|data| data.invites_disabled_until.as_deref())
            .and_then(parse_iso8601_unix_ms);
      }
      for member in payload.members.iter().flatten() {
         self.apply_member(Some(gid), member, now_ms);
      }
   }

   pub(crate) fn remove_guild(&mut self, payload: &GuildPayload) {
      if payload.unavailable == Some(true) {
         return;
      }
      if let Some(gid) = id(payload.id.as_deref()) {
         self.guilds.remove(&gid);
         self.timeouts.retain(|&(guild, _), _| guild != gid);
         self.order.retain(|&(guild, _)| guild != gid);
      }
   }

   pub(crate) fn apply_list(&mut self, list: &MemberListPayload, now_ms: u64) -> bool {
      let gid = id(list.guild_id.as_deref());
      let items = list
         .ops
         .iter()
         .flat_map(|op| op.items.iter().chain(&op.item));
      let mut changed = false;
      let listed = items.filter_map(|item| item.member.as_ref());
      for member in listed.chain(&list.members) {
         changed |= self.apply_member(gid, member, now_ms);
      }
      changed
   }

   /// `true` if somebody got a timeout or got rid of one.
   pub(crate) fn apply_member(
      &mut self,
      guild: Option<u64>,
      member: &MemberPayload,
      now_ms: u64,
   ) -> bool {
      let user = member.user.as_ref().and_then(|user| user.id.as_deref());
      let (Some(gid), Some(uid), Some(until)) = (
         guild.or_else(|| id(member.guild_id.as_deref())),
         id(user.or(member.user_id.as_deref())),
         &member.communication_disabled_until,
      ) else {
         return false;
      };
      let key = (gid, uid);
      let until = until
         .as_deref()
         .and_then(parse_iso8601_unix_ms)
         .filter(|&until| until > now_ms);
      let Some(until) = until else {
         let had_one = self.timeouts.remove(&key).is_some();
         if had_one {
            self.order.retain(|other| *other != key);
         }
         return had_one;
      };
      if self.timeouts.insert(key, until).is_some() {
         return false;
      }
      self.order.push_back(key);
      if self.order.len() > MAX_TIMEOUTS {
         if let Some(oldest) = self.order.pop_front() {
            self.timeouts.remove(&oldest);
         }
      }
      true
   }
}
