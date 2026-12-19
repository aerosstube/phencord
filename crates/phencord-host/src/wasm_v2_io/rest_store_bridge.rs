//! Pure-safe REST route builder and declarative `StoreQuery` JSON serializer
//! for `wasm_v2_io`.

#![forbid(unsafe_code)]
// Glue entrypoints consumed by `wasm_bridge` after Stage 0C-1 merges.
#![cfg_attr(not(test), allow(dead_code))]

use phencord_sdk::{
   types::HostError,
   types_v2_rest::{
      GetReactionsRoute,
      GuildNotificationPatch,
      ReactionKind,
      RestInterceptClass,
      RestRoute,
      StoreQuery,
      StoreSnapshotEntry,
   },
};
use phencord_wasm_host::security_v2::MAX_STORE_READ_BATCH;
use serde_json::{
   Map,
   Value,
   json,
};

use crate::{
   plugins::api::actions::{
      Method,
      StoreView,
   },
   rest_intercept::RestInterceptClass as HostInterceptClass,
};

const MSG_FLAG_SUPPRESS_EMBEDS: u64 = 1 << 2;
const HEX_UPPER: &[u8; 16] = b"0123456789ABCDEF";

pub(crate) fn encode_reaction_emoji_segment(emoji: &str) -> String {
   let mut out = String::with_capacity(emoji.len());
   for &b in emoji.as_bytes() {
      if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~' | b':') {
         out.push(b as char);
      } else {
         out.push('%');
         out.push(HEX_UPPER[(b >> 4) as usize] as char);
         out.push(HEX_UPPER[(b & 0x0F) as usize] as char);
      }
   }
   out
}

pub(crate) fn rest_intercept_class_bit(class: RestInterceptClass) -> u32 {
   match class {
      RestInterceptClass::ChannelMessages => HostInterceptClass::ChannelMessages.bit(),
      RestInterceptClass::MessageReactions => HostInterceptClass::MessageReactions.bit(),
      RestInterceptClass::GuildProfile => HostInterceptClass::GuildProfile.bit(),
      RestInterceptClass::UserProfile => HostInterceptClass::UserProfile.bit(),
   }
}

fn guild_patch_to_json(patch: &GuildNotificationPatch) -> Value {
   let mut obj = Map::new();
   if let Some(v) = patch.suppress_everyone {
      obj.insert("suppress_everyone".to_owned(), Value::Bool(v));
   }
   if let Some(v) = patch.suppress_roles {
      obj.insert("suppress_roles".to_owned(), Value::Bool(v));
   }
   if let Some(v) = patch.muted {
      obj.insert("muted".to_owned(), Value::Bool(v));
   }
   if let Some(v) = patch.message_notifications {
      obj.insert("message_notifications".to_owned(), Value::from(v));
   }
   if let Some(v) = patch.mobile_push {
      obj.insert("mobile_push".to_owned(), Value::Bool(v));
   }
   if let Some(v) = patch.mute_scheduled_events {
      obj.insert("mute_scheduled_events".to_owned(), Value::Bool(v));
   }
   if let Some(v) = patch.notify_highlights {
      obj.insert("notify_highlights".to_owned(), Value::from(v));
   }
   if let Some(v) = patch.flags {
      obj.insert("flags".to_owned(), Value::from(v));
   }
   Value::Object(obj)
}

/// Converts a validated `RestRoute` into `(Method, path, optional_json_body)`
/// and enforces `rest_intercept::is_blacklisted_path` on non-`@me`/non-auth
/// typed routes.
pub(crate) fn build_rest_request(
   route: &RestRoute,
) -> Result<(Method, String, Option<Value>), HostError> {
   match route {
      RestRoute::GetReactions(GetReactionsRoute {
         channel_id,
         message_id,
         emoji,
         limit,
         kind,
      }) => {
         let encoded = encode_reaction_emoji_segment(emoji);
         if encoded.is_empty() {
            return Err(HostError::InvalidArgument);
         }
         let query_kind = match kind {
            ReactionKind::Normal => "",
            ReactionKind::Burst => "&type=1",
         };
         let path = format!(
            "/channels/{channel_id}/messages/{message_id}/reactions/{encoded}?limit={limit}{query_kind}"
         );
         if crate::rest_intercept::is_blacklisted_path(&path) {
            return Err(HostError::PermissionDenied);
         }
         Ok((Method::Get, path, None))
      },
      RestRoute::GetAuthSessions => Ok((Method::Get, "/auth/sessions".to_owned(), None)),
      RestRoute::GetMessage(m) => {
         let path = format!("/channels/{}/messages/{}", m.channel_id, m.message_id);
         if crate::rest_intercept::is_blacklisted_path(&path) {
            return Err(HostError::PermissionDenied);
         }
         Ok((Method::Get, path, None))
      },
      RestRoute::PatchMessageEmbeds(p) => {
         let path = format!("/channels/{}/messages/{}", p.channel_id, p.message_id);
         if crate::rest_intercept::is_blacklisted_path(&path) {
            return Err(HostError::PermissionDenied);
         }
         let flags = if p.suppress_embeds {
            MSG_FLAG_SUPPRESS_EMBEDS
         } else {
            0
         };
         Ok((Method::Patch, path, Some(json!({ "flags": flags }))))
      },
      RestRoute::PatchGuildSettings(g) => {
         let path = format!("/users/@me/guilds/{}/settings", g.guild_id);
         Ok((Method::Patch, path, Some(guild_patch_to_json(&g.patch))))
      },
   }
}

/// Executes declarative `StoreQuery` items under Discord's read guard and
/// serializes bounded JSON snapshots.
pub(crate) fn execute_store_queries(
   view: &StoreView<'_>,
   queries: &[StoreQuery],
) -> Vec<StoreSnapshotEntry> {
   let mut out = Vec::with_capacity(queries.len().min(MAX_STORE_READ_BATCH));
   for (idx, query) in queries.iter().take(MAX_STORE_READ_BATCH).enumerate() {
      let val = match query {
         StoreQuery::User(id) => {
            let uid = id.parse::<u64>().ok().unwrap_or(0);
            view.user(uid).map(|u| {
               json!({
                  "id": u.id.to_string(),
                  "username": u.username,
                  "global_name": u.global_name,
                  "avatar": u.avatar,
                  "bot": u.bot,
                  "discriminator": u.discriminator,
                  "public_flags": u.public_flags,
               })
            })
         },
         StoreQuery::Member(gid, uid) => {
            let (g, u) = (gid.parse().unwrap_or(0), uid.parse().unwrap_or(0));
            view.member(g, u).map(|m| {
               json!({
                  "user_id": m.user_id.to_string(),
                  "nick": m.nick,
                  "roles": m.roles.iter().map(u64::to_string).collect::<Vec<_>>(),
                  "joined_at_us": m.joined_at_us,
                  "communication_disabled_until_us": m.communication_disabled_until_us,
               })
            })
         },
         StoreQuery::Role(gid, rid) => {
            let (g, r) = (gid.parse().unwrap_or(0), rid.parse().unwrap_or(0));
            view
               .roles(g)
               .into_iter()
               .find(|role| role.id == r)
               .map(|role| {
                  json!({
                     "id": role.id.to_string(),
                     "name": role.name,
                     "permissions": role.permissions.to_string(),
                     "color": role.color,
                     "primary_color": role.primary_color,
                     "position": role.position,
                     "hoist": role.hoist,
                  })
               })
         },
         StoreQuery::Guild(gid) => {
            let g = gid.parse().unwrap_or(0);
            view.guild(g).map(|guild| {
               json!({
                  "id": guild.id.to_string(),
                  "name": guild.name,
                  "owner_id": guild.owner_id.to_string(),
                  "icon": guild.icon,
                  "banner": guild.banner,
                  "preferred_locale": guild.preferred_locale,
                  "premium_tier": guild.premium_tier,
                  "member_count": guild.member_count,
                  "joined_at_ms": guild.joined_at_ms,
                  "channel_ids": guild.channel_ids.iter().map(u64::to_string).collect::<Vec<_>>(),
               })
            })
         },
         StoreQuery::GuildRoles(gid) => {
            let g = gid.parse().unwrap_or(0);
            let roles: Vec<Value> = view
               .roles(g)
               .into_iter()
               .map(|role| {
                  json!({
                     "id": role.id.to_string(),
                     "name": role.name,
                     "permissions": role.permissions.to_string(),
                     "color": role.color,
                     "primary_color": role.primary_color,
                     "position": role.position,
                     "hoist": role.hoist,
                  })
               })
               .collect();
            Some(Value::Array(roles))
         },
         StoreQuery::Channel(cid) => {
            let c = cid.parse().unwrap_or(0);
            view.channel(c).map(|ch| {
               json!({
                  "id": ch.id.to_string(),
                  "guild_id": ch.guild_id.map(|id| id.to_string()),
                  "parent_id": ch.parent_id.map(|id| id.to_string()),
                  "last_message_id": ch.last_message_id.map(|id| id.to_string()),
                  "owner_id": ch.owner_id.map(|id| id.to_string()),
                  "name": ch.name,
                  "recipients": ch.recipients.iter().map(u64::to_string).collect::<Vec<_>>(),
                  "position": ch.position,
                  "kind": ch.kind,
                  "nsfw": ch.nsfw,
               })
            })
         },
         StoreQuery::Relationship(uid) => {
            let u = uid.parse().unwrap_or(0);
            view
               .relationships()
               .into_iter()
               .find(|r| r.user_id == u)
               .map(|r| {
                  json!({
                     "user_id": r.user_id.to_string(),
                     "kind": r.kind,
                     "nickname": r.nickname,
                     "since": r.since,
                  })
               })
         },
         StoreQuery::ReadState(cid) => {
            let c = cid.parse().unwrap_or(0);
            view.read_state(c).map(|rs| {
               json!({
                  "channel_id": rs.channel_id.to_string(),
                  "last_message_id": rs.last_message_id.map(|id| id.to_string()),
                  "last_pin_us": rs.last_pin_us,
                  "mention_count": rs.mention_count,
               })
            })
         },
         StoreQuery::VoiceState(gid, uid) => {
            let (g, u) = (gid.parse().unwrap_or(0), uid.parse().unwrap_or(0));
            view
               .voice_states(g)
               .into_iter()
               .find(|vs| vs.user_id == u)
               .map(|vs| {
                  json!({
                     "user_id": vs.user_id.to_string(),
                     "channel_id": vs.channel_id.to_string(),
                     "self_mute": vs.self_mute,
                     "self_stream": vs.self_stream,
                  })
               })
         },
         StoreQuery::GuildList => {
            let ids: Vec<String> = view
               .guild_ids()
               .into_iter()
               .map(|id| id.to_string())
               .collect();
            Some(json!(ids))
         },
      };
      let (found, snapshot_json) = match val {
         Some(v) => (true, serde_json::to_string(&v).ok()),
         None => (false, None),
      };
      out.push(StoreSnapshotEntry {
         query_index: u16::try_from(idx).unwrap_or(u16::MAX),
         found,
         snapshot_json,
      });
   }
   out
}
