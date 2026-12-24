//! WASM v0.2 port of `ShowTimeoutDuration` (`showTimeoutDuration`).

#![cfg_attr(not(target_arch = "wasm32"), forbid(unsafe_code))]
#![deny(unsafe_code)]

mod state;
mod time_parse;

use phencord_sdk::{
   BoundedCache,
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
   TextContext,
   UiBoxSpec,
   UiColor,
   UiElement,
   UiIconButtonSpec,
   UiIconSpec,
   UiLeafElement,
   UiLeafTarget,
   UiNodeSnapshot,
   UiOp,
   UiTarget,
   UiTextOp,
   UiTextSnapshot,
   UiTextSpec,
   Verdict,
};
use state::{
   GuildCreatePayload,
   MemberListUpdatePayload,
   MemberPayload,
   MessagePayload,
   TimeoutStore,
   UserRef,
   is_snowflake_u64,
};
pub use state::{
   MAX_GUILDS,
   MAX_MEMBERS,
   MAX_SCANNED_MEMBERS,
};
pub use time_parse::{
   format_remaining_duration,
   parse_rfc3339_utc_ms,
};

pub const MAX_MSG_AUTHORS: usize = 2048;
const REFRESH_TIMER_MS: u64 = 30_000;
const COLOR_TIMEOUT_AMBER: u32 = 0xF0B2_32FF;
/// The list of channels, its number is the open server.
const CHANNEL_LIST_ID: &str = "channel-list-box";
/// What stands in its place when no server is open. Groups have a member list
/// too.
const DM_LIST_ID: &str = "dm-list-box";
/// A person in the member list, its number is the person.
const MEMBER_ID: &str = "member";
/// A message, with the name of its author in it.
const MESSAGE_ID: &str = "msg";
const MESSAGE_AUTHOR_PREFIX: &str = "message-author-";

#[derive(Clone, Debug, PartialEq, Eq, Settings)]
pub struct ShowTimeoutDurationSettings {
   #[setting(
        key = "displayStyle",
        label = "Display Style",
        description = "How to display the timeout duration. In the Tooltip shows a clock in the member list, the time appears when you point at it.",
        default = "ssalggnikool",
        options = [
            ("In the Tooltip", "tooltip"),
            ("Next to the timeout icon", "ssalggnikool"),
        ],
        requires_restart = false
    )]
   pub display_style: String,
}

fn timeout_targets() -> Vec<UiTarget> {
   [CHANNEL_LIST_ID, DM_LIST_ID, MEMBER_ID]
      .map(|id| UiTarget::Leaf(UiLeafTarget::Id(id.to_owned())))
      .to_vec()
}

fn timeout_text_scopes() -> Vec<UiTarget> {
   vec![UiTarget::Leaf(UiLeafTarget::Id(MESSAGE_ID.to_owned()))]
}

fn build_timeout_element(duration: &str, display_style: &str) -> UiElement {
   let color = Some(UiColor::Rgba(COLOR_TIMEOUT_AMBER));
   let icon_name = "Clock".to_owned();
   let children = if display_style == "tooltip" {
      vec![UiLeafElement::IconButton(UiIconButtonSpec {
         action_id: "timeout".to_owned(),
         icon_name,
         tooltip: Some(format!("Timed out, {duration} left")),
         target_id: None,
         payload_json: None,
         color,
         active: false,
      })]
   } else {
      vec![
         UiLeafElement::Icon(UiIconSpec {
            icon_name,
            size_px: Some(14.0),
            color: color.clone(),
            tooltip: None,
         }),
         UiLeafElement::Text(UiTextSpec {
            text: duration.to_owned(),
            color,
            font_size_px: Some(11.0),
            bold: false,
            tooltip: None,
         }),
      ]
   };
   UiElement::Row(UiBoxSpec {
      gap_px: Some(3.0),
      padding_px: None,
      children,
   })
}

#[phencord_sdk::plugin_v2(
    id = "showTimeoutDuration",
    name = "ShowTimeoutDuration",
    description = "Shows how much longer a user's timeout will last, either in the timeout icon tooltip or next to it",
    authors = ["aerosstube"],
    tags = ["Servers", "Utility"],
    default_enabled = false,
    requires_restart = false,
    needs = [Gateway, IncomingMessage, Time, UiSurface],
    needs_v2 = [UiTapLayout, UiTapText, Timers],
    gateway_events = [
        "GUILD_CREATE",
        "GUILD_MEMBER_UPDATE",
        "GUILD_MEMBER_LIST_UPDATE",
        "GUILD_MEMBERS_CHUNK",
    ],
    hooks = [GatewayEvent, IncomingMessage, UiLayout, UiText, TimerCallback],
)]
#[derive(Debug)]
pub struct ShowTimeoutDuration {
   enabled:         bool,
   store:           TimeoutStore,
   /// Who wrote which message.
   msg_authors:     BoundedCache<String>,
   timer_id:        Option<u64>,
   active_guild_id: Option<String>,
}

impl Default for ShowTimeoutDuration {
   fn default() -> Self {
      Self {
         enabled:         false,
         store:           TimeoutStore::default(),
         msg_authors:     BoundedCache::new(MAX_MSG_AUTHORS),
         timer_id:        None,
         active_guild_id: None,
      }
   }
}

impl ShowTimeoutDuration {
   pub fn tracked_timeout_count(&self) -> usize {
      self.store.len()
   }

   pub fn cached_msg_author_count(&self) -> usize {
      self.msg_authors.len()
   }

   pub fn active_timer_id(&self) -> Option<u64> {
      self.timer_id
   }

   /// How long the timeout of `user_id` still lasts on the open server.
   fn time_left(
      &self,
      cx: &mut CxV2<'_, ShowTimeoutDurationSettings>,
      user_id: &str,
   ) -> Option<String> {
      let guild_id = self.active_guild_id.as_deref()?;
      let now_ms = cx.time().unix_ms().ok()?;
      let left = self.store.remaining_ms(guild_id, user_id, now_ms)?;
      Some(format_remaining_duration(left))
   }

   fn sync_timer(&mut self, cx: &mut CxV2<'_, ShowTimeoutDurationSettings>) {
      if self.enabled && !self.store.is_empty() {
         if self.timer_id.is_none() {
            if let Ok(id) = cx.system().set_timer(REFRESH_TIMER_MS, true) {
               self.timer_id = Some(id);
            }
         }
      } else if let Some(id) = self.timer_id.take() {
         let _ = cx.system().cancel_timer(id);
      }
   }
}

impl Plugin for ShowTimeoutDuration {
   type Settings = ShowTimeoutDurationSettings;

   fn manifest() -> PluginManifest {
      ShowTimeoutDuration::manifest()
   }

   fn enable(&mut self, _cx: &mut Cx<'_, Self::Settings>) -> Result<(), PluginError> {
      Ok(())
   }
}

impl PluginV2 for ShowTimeoutDuration {
   fn manifest_v2() -> PluginManifestV2 {
      ShowTimeoutDuration::manifest_v2()
   }

   fn enable_v2(&mut self, cx: &mut CxV2<'_, Self::Settings>) -> Result<(), PluginError> {
      self.enabled = true;
      cx.ui_tap().set_ui_targets(&timeout_targets())?;
      cx.ui_tap().set_ui_text_scopes(&timeout_text_scopes())?;
      self.sync_timer(cx);
      Ok(())
   }

   fn disable_v2(&mut self, cx: &mut CxV2<'_, Self::Settings>) {
      self.enabled = false;
      if let Some(id) = self.timer_id.take() {
         let _ = cx.system().cancel_timer(id);
      }
      self.store.clear();
      self.msg_authors.clear();
      self.active_guild_id = None;
      let _ = cx.ui_tap().set_ui_targets(&[]);
      let _ = cx.ui_tap().set_ui_text_scopes(&[]);
   }

   fn on_setting_changed_v2(
      &mut self,
      cx: &mut CxV2<'_, Self::Settings>,
      _key: &str,
      _value: &SettingValue,
   ) {
      if self.enabled {
         let _ = cx.ui().request_refresh();
      }
   }

   fn on_gateway_event_v2(&mut self, cx: &mut CxV2<'_, Self::Settings>, event: &GatewayEvent) {
      if !self.enabled {
         return;
      }
      let now_ms = cx.time().unix_ms().unwrap_or(0);
      // Filter event.name strictly BEFORE deserializing any JSON payload.
      let changed = match event.name.as_str() {
         "GUILD_CREATE" => {
            let Ok(guild) = serde_json::from_str::<GuildCreatePayload>(&event.payload_json) else {
               return;
            };
            self.store.apply_guild_create(&guild, now_ms)
         },
         "GUILD_MEMBER_UPDATE" => {
            let Ok(member) = serde_json::from_str::<MemberPayload>(&event.payload_json) else {
               return;
            };
            let Some(gid) = member.guild_id.as_deref() else {
               return;
            };
            self.store.apply_member(gid, &member, now_ms)
         },
         "GUILD_MEMBER_LIST_UPDATE" | "GUILD_MEMBERS_CHUNK" => {
            let Ok(list) = serde_json::from_str::<MemberListUpdatePayload>(&event.payload_json)
            else {
               return;
            };
            self.store.apply_member_list(&list, now_ms)
         },
         _ => return,
      };
      let pruned = !self.store.prune_expired(now_ms).is_empty();
      if changed || pruned {
         self.sync_timer(cx);
         let _ = cx.ui().request_refresh();
      }
   }

   fn on_incoming_message_v2(
      &mut self,
      _cx: &mut CxV2<'_, Self::Settings>,
      payload_json: &str,
   ) -> Verdict {
      if self.enabled {
         if let Ok(MessagePayload {
            id: Some(id),
            author: Some(UserRef { id: Some(author) }),
         }) = serde_json::from_str(payload_json)
         {
            self.msg_authors.insert(id, author);
         }
      }
      Verdict::Pass
   }

   fn on_timer(&mut self, cx: &mut CxV2<'_, Self::Settings>, timer_id: u64, _monotonic_ms: u64) {
      if !self.enabled || self.timer_id != Some(timer_id) {
         return;
      }
      // Host timers pass monotonic ms; read wall-clock UTC ms to compare
      // against RFC3339 expiries.
      let now_ms = cx.time().unix_ms().unwrap_or(0);
      let _ = self.store.prune_expired(now_ms);
      self.sync_timer(cx);
      let _ = cx.ui().request_refresh();
   }

   fn on_ui(&mut self, cx: &mut CxV2<'_, Self::Settings>, node: &UiNodeSnapshot) -> Vec<UiOp> {
      if !self.enabled {
         return Vec::new();
      }
      let number = node.id_number.filter(|&id| is_snowflake_u64(id));
      match (node.id_name.as_deref(), number) {
         (Some(CHANNEL_LIST_ID), Some(guild)) => self.active_guild_id = Some(guild.to_string()),
         (Some(DM_LIST_ID), _) => self.active_guild_id = None,
         (Some(MEMBER_ID), Some(user)) if !self.store.is_empty() => {
            if let Some(left) = self.time_left(cx, &user.to_string()) {
               let element = build_timeout_element(&left, &cx.settings().display_style);
               return vec![UiOp::PushElement(element)];
            }
         },
         _ => {},
      }
      Vec::new()
   }

   fn on_ui_text(
      &mut self,
      cx: &mut CxV2<'_, Self::Settings>,
      snap: &UiTextSnapshot,
   ) -> Vec<UiTextOp> {
      if !self.enabled
         || self.store.is_empty()
         || snap.context != TextContext::MessageAuthor
         || cx.settings().display_style == "tooltip"
      {
         return Vec::new();
      }
      let author = snap
         .id_path
         .last()
         .and_then(|name| name.strip_prefix(MESSAGE_AUTHOR_PREFIX))
         .and_then(|message| self.msg_authors.get(message));
      match author.and_then(|author| self.time_left(cx, author)) {
         Some(left) => {
            vec![UiTextOp::SetText(format!("{} (timeout {left})", snap.text))]
         },
         None => Vec::new(),
      }
   }
}

#[cfg(test)] mod tests;
