//! WASM v0.2 port of `MemberCount` (`memberCount`).

#![cfg_attr(not(target_arch = "wasm32"), forbid(unsafe_code))]
#![deny(unsafe_code)]

mod format;
mod parse;

use std::collections::{
   BTreeMap,
   BTreeSet,
   VecDeque,
};

pub use format::format_member_count_summary;
use format::short;
use parse::{
   GuildDeletePayload,
   GuildMemberListUpdatePayload,
   GuildPayload,
   PassiveUpdatePayload,
   ReadyPayload,
   ReadySupplementalPayload,
   VoiceStateBatchPayload,
   VoiceStatePayload,
};
use phencord_sdk::{
   Cx,
   CxV2,
   GatewayEvent,
   Plugin,
   PluginError,
   PluginManifest,
   PluginManifestV2,
   PluginV2,
   SettingValue,
   Settings,
   UiBoxSpec,
   UiColor,
   UiElement,
   UiInsert,
   UiLeafElement,
   UiLeafTarget,
   UiNodeSnapshot,
   UiOp,
   UiTarget,
   UiTextOp,
   UiTextSnapshot,
   UiTextSpec,
   helpers::note_on_name,
   json_id_str,
};
use serde_json::json;

pub const PANEL_ID: &str = "memberCount";
/// The list of channels, its number is the open server.
const CHANNEL_LIST_ID: &str = "channel-list-box";
/// What stands in its place when no server is open. Groups have a member list
/// too.
const DM_LIST_ID: &str = "dm-list-box";
/// The column on the right. Its first child cannot be seen, the second one is
/// the list.
const MEMBER_LIST_ID: &str = "member-list-aside";
const TOOLTIP_PREFIX: &str = "mana-tooltip-of:";
const COLOR_ONLINE_GREEN: u32 = 0x23A5_5AFF;
const COLOR_MUTED: u32 = 0xB5BA_C1FF;
const MAX_PANEL_ROWS: usize = 8;
const MAX_GUILDS: usize = 512;
const MAX_VOICE_USERS_PER_GUILD: usize = 512;
const MAX_TOTAL_VOICE_USERS: usize = 8192;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Settings)]
pub struct MemberCountSettings {
   #[setting(
      key = "toolTip",
      label = "Tool Tip",
      description = "Show how many members a server has and how many are online when you point at its icon",
      default = true,
      requires_restart = false
   )]
   pub tool_tip:       bool,
   #[setting(
      key = "memberList",
      label = "Member List",
      description = "Show above the member list how many members the server has and how many are online",
      default = true,
      requires_restart = false
   )]
   pub member_list:    bool,
   #[setting(
      key = "voiceActivity",
      label = "Voice Activity",
      description = "Also show above the member list how many people are in voice. Needs Member List to be on.",
      default = true
   )]
   pub voice_activity: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GuildMemberCountEntry {
   pub name:     String,
   pub total:    u64,
   /// Discord tells it when the server gets opened.
   pub online:   Option<u64>,
   pub in_voice: BTreeSet<String>,
}

fn places(settings: MemberCountSettings) -> Vec<UiTarget> {
   if !settings.member_list {
      return Vec::new();
   }
   [CHANNEL_LIST_ID, DM_LIST_ID, MEMBER_LIST_ID]
      .map(|id| UiTarget::Leaf(UiLeafTarget::Id(id.to_owned())))
      .to_vec()
}

fn text_places(settings: MemberCountSettings) -> Vec<UiTarget> {
   settings
      .tool_tip
      .then(|| UiTarget::Leaf(UiLeafTarget::IdPrefix(TOOLTIP_PREFIX.to_owned())))
      .into_iter()
      .collect()
}

/// The line above the member list.
fn line(guild: &GuildMemberCountEntry, show_voice: bool) -> UiElement {
   let word = |text: String, color: u32| {
      UiLeafElement::Text(UiTextSpec {
         text,
         color: Some(UiColor::Rgba(color)),
         font_size_px: Some(12.0),
         bold: true,
         tooltip: None,
      })
   };
   // Nothing to see, but with the gap behind it the line begins where the
   // headings of the list do.
   let mut children = vec![word(String::new(), COLOR_MUTED)];
   if let Some(online) = guild.online {
      children.push(word(
         format!("{} Online", short(online)),
         COLOR_ONLINE_GREEN,
      ));
   }
   children.push(word(format!("{} Members", short(guild.total)), COLOR_MUTED));
   if show_voice && !guild.in_voice.is_empty() {
      let in_voice = short(guild.in_voice.len() as u64);
      children.push(word(format!("{in_voice} In Voice"), COLOR_MUTED));
   }
   UiElement::Row(UiBoxSpec {
      gap_px: Some(8.0),
      padding_px: Some(8.0),
      children,
   })
}

#[phencord_sdk::plugin_v2(
    id = "memberCount",
    name = "MemberCount",
    description = "Shows how many members a server has, are online and in voice above the member list, and counts in the tooltip of its icon",
    authors = ["aerosstube"],
    tags = ["Servers", "Utility"],
    default_enabled = false,
    requires_restart = false,
    needs = [Gateway],
    needs_v2 = [SettingsPanelSnapshot, UiTapLayout, UiTapText],
    gateway_events = [
        "READY",
        "READY_SUPPLEMENTAL",
        "GUILD_CREATE",
        "GUILD_UPDATE",
        "GUILD_DELETE",
        "VOICE_STATE_UPDATE",
        "VOICE_STATE_UPDATE_BATCH",
        "PASSIVE_UPDATE_V2",
        "GUILD_MEMBER_LIST_UPDATE",
    ],
    hooks = [GatewayEvent, UiLayout, UiText],
)]
#[derive(Debug, Default)]
pub struct MemberCount {
   guilds:            BTreeMap<String, GuildMemberCountEntry>,
   order:             VecDeque<String>,
   total_voice_users: usize,
   last_panel_json:   Option<String>,
   active_guild_id:   Option<String>,
}

impl MemberCount {
   pub fn guild_count(&self) -> usize {
      self.guilds.len()
   }

   pub fn total_voice_users(&self) -> usize {
      self.total_voice_users
   }

   /// Returns live per-guild `(guild_name, formatted_summary)` rows observed
   /// from Gateway events.
   pub fn live_member_counts_snapshot(&self, show_voice: bool) -> Vec<(String, String)> {
      self
         .guilds
         .values()
         .map(|g| {
            let summary = format_member_count_summary(
               g.online,
               g.total,
               Some(g.in_voice.len() as u64),
               show_voice,
            );
            (g.name.clone(), summary)
         })
         .collect()
   }

   /// Formats the bounded JSON snapshot pushed to
   /// `host-ui-tap::publish-panel-snapshot`.
   pub fn panel_snapshot_json(&self, show_voice: bool) -> String {
      let rows: Vec<String> = self
         .live_member_counts_snapshot(show_voice)
         .into_iter()
         .take(MAX_PANEL_ROWS)
         .map(|(gname, summary)| format!("{gname}: {summary}"))
         .collect();
      json!({
          "voiceActivity": show_voice,
          "rows": rows,
      })
      .to_string()
   }

   fn publish_panel_if_changed(&mut self, cx: &mut CxV2<'_, MemberCountSettings>) {
      let payload = self.panel_snapshot_json(cx.settings().voice_activity);
      if self.last_panel_json.as_deref() != Some(payload.as_str())
         && cx
            .ui_tap()
            .publish_panel_snapshot(PANEL_ID, &payload)
            .is_ok()
      {
         self.last_panel_json = Some(payload);
      }
   }

   /// The one server with this name.
   fn guild_named(&self, name: &str) -> Option<&GuildMemberCountEntry> {
      let mut named = self.guilds.values().filter(|guild| guild.name == name);
      named.next().filter(|_| named.next().is_none())
   }

   fn insert_guild(&mut self, guild: GuildPayload) {
      let name = guild.name();
      let Some(id) = guild.id else {
         return;
      };
      let name = name.unwrap_or_else(|| id.clone());
      let total = guild.member_count.unwrap_or(0);
      let mut online = match guild.approximate_presence_count.unwrap_or(0) {
         0 => guild.presences,
         n => Some(n),
      };

      if let Some(prev) = self.guilds.remove(&id) {
         online = online.or(prev.online);
         self.total_voice_users = self.total_voice_users.saturating_sub(prev.in_voice.len());
         if let Some(pos) = self.order.iter().position(|existing| existing == &id) {
            self.order.remove(pos);
         }
      } else {
         while self.guilds.len() >= MAX_GUILDS {
            let Some(oldest) = self.order.pop_front() else {
               break;
            };
            if let Some(evicted) = self.guilds.remove(&oldest) {
               self.total_voice_users = self
                  .total_voice_users
                  .saturating_sub(evicted.in_voice.len());
            }
         }
      }

      let mut in_voice = BTreeSet::new();
      for vs in guild.voice_states {
         if vs.channel_id.is_none() {
            continue;
         }
         if let Some(uid) = vs.user_id {
            if in_voice.len() >= MAX_VOICE_USERS_PER_GUILD
               || self.total_voice_users >= MAX_TOTAL_VOICE_USERS
            {
               break;
            }
            if in_voice.insert(uid) {
               self.total_voice_users += 1;
            }
         }
      }

      self.order.push_back(id.clone());
      self.guilds.insert(id, GuildMemberCountEntry {
         name,
         total,
         online,
         in_voice,
      });
   }

   fn remove_guild(&mut self, id: &str) {
      if let Some(removed) = self.guilds.remove(id) {
         self.total_voice_users = self
            .total_voice_users
            .saturating_sub(removed.in_voice.len());
         if let Some(pos) = self.order.iter().position(|existing| existing == id) {
            self.order.remove(pos);
         }
      }
   }

   fn apply_voice_state(&mut self, guild_id: Option<&str>, vs: VoiceStatePayload) {
      let gid = vs.guild_id.as_deref().or(guild_id);
      let (Some(gid), Some(uid)) = (gid, vs.user_id) else {
         return;
      };
      let Some(entry) = self.guilds.get_mut(gid) else {
         return;
      };
      if vs.channel_id.is_some() {
         if entry.in_voice.contains(&uid) {
            return;
         }
         if entry.in_voice.len() >= MAX_VOICE_USERS_PER_GUILD
            || self.total_voice_users >= MAX_TOTAL_VOICE_USERS
         {
            return;
         }
         if entry.in_voice.insert(uid) {
            self.total_voice_users += 1;
         }
      } else if entry.in_voice.remove(&uid) {
         self.total_voice_users = self.total_voice_users.saturating_sub(1);
      }
   }
   fn apply_gateway_event(&mut self, event: &GatewayEvent) -> bool {
      // Filter event.name strictly BEFORE any JSON deserialization.
      match event.name.as_str() {
         "READY" => {
            let Ok(data) = serde_json::from_str::<ReadyPayload>(&event.payload_json) else {
               return false;
            };
            self.guilds.clear();
            self.order.clear();
            self.total_voice_users = 0;
            for g in data.guilds {
               self.insert_guild(g);
            }
            true
         },
         "GUILD_CREATE" => {
            let Ok(data) = serde_json::from_str::<GuildPayload>(&event.payload_json) else {
               return false;
            };
            self.insert_guild(data);
            true
         },
         "GUILD_UPDATE" => {
            let Ok(data) = serde_json::from_str::<GuildPayload>(&event.payload_json) else {
               return false;
            };
            let known = data.id.as_deref().and_then(|id| self.guilds.get_mut(id));
            let (Some(known), Some(name)) = (known, data.name()) else {
               return false;
            };
            known.name = name;
            true
         },
         "GUILD_DELETE" => {
            let Ok(data) = serde_json::from_str::<GuildDeletePayload>(&event.payload_json) else {
               return false;
            };
            match data.id.as_deref() {
               Some(id) if data.unavailable != Some(true) => {
                  self.remove_guild(id);
                  true
               },
               _ => false,
            }
         },
         "READY_SUPPLEMENTAL" => {
            let Ok(data) = serde_json::from_str::<ReadySupplementalPayload>(&event.payload_json)
            else {
               return false;
            };
            for g in data.guilds {
               let gid = g.id.as_deref();
               for vs in g.voice_states {
                  self.apply_voice_state(gid, vs);
               }
            }
            true
         },
         "VOICE_STATE_UPDATE" => {
            let Ok(vs) = serde_json::from_str::<VoiceStatePayload>(&event.payload_json) else {
               return false;
            };
            self.apply_voice_state(None, vs);
            true
         },
         "VOICE_STATE_UPDATE_BATCH" => {
            let Ok(batch) = serde_json::from_str::<VoiceStateBatchPayload>(&event.payload_json)
            else {
               return false;
            };
            for vs in batch.voice_states {
               self.apply_voice_state(None, vs);
            }
            true
         },
         // Servers that are not open.
         "PASSIVE_UPDATE_V2" => {
            let Ok(update) = serde_json::from_str::<PassiveUpdatePayload>(&event.payload_json)
            else {
               return false;
            };
            let gid = update.guild_id.as_deref();
            for user in update.removed_voice_states.iter().flatten() {
               self.apply_voice_state(gid, VoiceStatePayload {
                  guild_id:   None,
                  user_id:    json_id_str(Some(user)),
                  channel_id: None,
               });
            }
            for vs in update.updated_voice_states {
               self.apply_voice_state(gid, vs);
            }
            true
         },
         "GUILD_MEMBER_LIST_UPDATE" => {
            let Ok(update) =
               serde_json::from_str::<GuildMemberListUpdatePayload>(&event.payload_json)
            else {
               return false;
            };
            if let Some(entry) = update
               .guild_id
               .as_deref()
               .and_then(|id| self.guilds.get_mut(id))
            {
               if let Some(online) = update.online_count {
                  entry.online = Some(online);
               }
               if update.id.as_deref() == Some("everyone") {
                  if let Some(total) = update.member_count {
                     entry.total = total;
                  }
               }
               return true;
            }
            false
         },
         _ => false,
      }
   }
}

impl Plugin for MemberCount {
   type Settings = MemberCountSettings;

   fn manifest() -> PluginManifest {
      MemberCount::manifest()
   }

   fn enable(&mut self, _cx: &mut Cx<'_, Self::Settings>) -> Result<(), PluginError> {
      Ok(())
   }
}

impl PluginV2 for MemberCount {
   fn manifest_v2() -> PluginManifestV2 {
      MemberCount::manifest_v2()
   }

   fn enable_v2(&mut self, cx: &mut CxV2<'_, Self::Settings>) -> Result<(), PluginError> {
      let settings = *cx.settings();
      cx.ui_tap().set_ui_targets(&places(settings))?;
      cx.ui_tap().set_ui_text_scopes(&text_places(settings))?;
      self.last_panel_json = None;
      self.publish_panel_if_changed(cx);
      Ok(())
   }

   fn disable_v2(&mut self, cx: &mut CxV2<'_, Self::Settings>) {
      self.guilds.clear();
      self.order.clear();
      self.total_voice_users = 0;
      self.last_panel_json = None;
      self.active_guild_id = None;
      let _ = cx.ui_tap().set_ui_targets(&[]);
      let _ = cx.ui_tap().set_ui_text_scopes(&[]);
      let _ = cx.ui_tap().clear_panel_snapshot(PANEL_ID);
   }

   fn on_setting_changed_v2(
      &mut self,
      cx: &mut CxV2<'_, Self::Settings>,
      _key: &str,
      _value: &SettingValue,
   ) {
      let settings = *cx.settings();
      let _ = cx.ui_tap().set_ui_targets(&places(settings));
      let _ = cx.ui_tap().set_ui_text_scopes(&text_places(settings));
      self.publish_panel_if_changed(cx);
      let _ = cx.ui().request_refresh();
   }

   fn on_gateway_event_v2(&mut self, cx: &mut CxV2<'_, Self::Settings>, event: &GatewayEvent) {
      let shown = |plugin: &Self| {
         let guild = plugin.guilds.get(plugin.active_guild_id.as_deref()?)?;
         Some((guild.online, guild.total, guild.in_voice.len()))
      };
      let before = shown(self);
      if self.apply_gateway_event(event) {
         self.publish_panel_if_changed(cx);
         if shown(self) != before {
            let _ = cx.ui().request_refresh();
         }
      }
   }

   fn on_ui(&mut self, cx: &mut CxV2<'_, Self::Settings>, node: &UiNodeSnapshot) -> Vec<UiOp> {
      match (node.id_name.as_deref(), node.id_number) {
         (Some(CHANNEL_LIST_ID), Some(guild)) => self.active_guild_id = Some(guild.to_string()),
         (Some(DM_LIST_ID), _) => self.active_guild_id = None,
         (Some(MEMBER_LIST_ID), _) => {
            let guild = self
               .active_guild_id
               .as_deref()
               .and_then(|id| self.guilds.get(id));
            if let Some(guild) = guild.filter(|guild| guild.total > 0) {
               return vec![UiOp::InsertElement(UiInsert {
                  index:   1,
                  element: line(guild, cx.settings().voice_activity),
               })];
            }
         },
         _ => {},
      }
      Vec::new()
   }

   fn on_ui_text(
      &mut self,
      _cx: &mut CxV2<'_, Self::Settings>,
      snap: &UiTextSnapshot,
   ) -> Vec<UiTextOp> {
      let Some(guild) = self.guild_named(&snap.text).filter(|guild| guild.total > 0) else {
         return Vec::new();
      };
      let total = short(guild.total);
      let counts = match guild.online {
         Some(online) => format!("{} of {total} online", short(online)),
         None => format!("{total} members"),
      };
      vec![UiTextOp::SetText(note_on_name(&snap.text, &counts))]
   }
}

#[cfg(test)] mod tests;
