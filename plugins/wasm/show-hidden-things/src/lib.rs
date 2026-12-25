//! WASM `@0.2.0` port of `ShowHiddenThings` (`showHiddenThings`).

#![cfg_attr(not(target_arch = "wasm32"), forbid(unsafe_code))]
#![deny(unsafe_code)]

mod parse;
mod store;

use parse::{
   GuildPayload,
   MemberListPayload,
   MemberPayload,
   MessagePayload,
   ReadyPayload,
};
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
   UiIconSpec,
   UiLeafElement,
   UiLeafTarget,
   UiNodeSnapshot,
   UiOp,
   UiTarget,
   UiTextOp,
   UiTextSnapshot,
   Verdict,
   helpers::note_on_name,
};
use store::Store;

/// Matches `POLICY_SHOW_HIDDEN_MOD_VIEW` in
/// `phencord-host::plugin_bus::wave3_policy`.
const POLICY_SHOW_HIDDEN_MOD_VIEW: u32 = 1 << 12;
const MAX_MSG_AUTHORS: usize = 2048;
const REFRESH_TIMER_MS: u64 = 30_000;
const COLOR_RED: u32 = 0xF23F_43FF;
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
const TOOLTIP_PREFIX: &str = "mana-tooltip-of:";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Settings)]
pub struct ShowHiddenThingsSettings {
   #[setting(
      key = "showTimeouts",
      label = "Show Timeouts",
      description = "Mark timed-out people in the member list and in chat",
      default = true,
      requires_restart = false
   )]
   pub show_timeouts:       bool,
   #[setting(
      key = "showInvitesPaused",
      label = "Show Invites Paused",
      description = "Add a note to the tooltip of a server while its invites are paused",
      default = true,
      requires_restart = false
   )]
   pub show_invites_paused: bool,
   #[setting(
      key = "showModView",
      label = "Show Mod View",
      description = "Add Open in Mod View to the right-click menu of people on every server",
      default = true,
      requires_restart = false
   )]
   pub show_mod_view:       bool,
}

fn targets(settings: ShowHiddenThingsSettings) -> Vec<UiTarget> {
   if !settings.show_timeouts {
      return Vec::new();
   }
   [CHANNEL_LIST_ID, DM_LIST_ID, MEMBER_ID]
      .map(|id| UiTarget::Leaf(UiLeafTarget::Id(id.to_owned())))
      .to_vec()
}

fn text_scopes(settings: ShowHiddenThingsSettings) -> Vec<UiTarget> {
   let mut scopes = Vec::new();
   if settings.show_timeouts {
      scopes.push(UiTarget::Leaf(UiLeafTarget::Id(MESSAGE_ID.to_owned())));
   }
   if settings.show_invites_paused {
      scopes.push(UiTarget::Leaf(UiLeafTarget::IdPrefix(
         TOOLTIP_PREFIX.to_owned(),
      )));
   }
   scopes
}

/// The clock next to a person. On its own it would take the whole row.
fn timeout_mark() -> UiElement {
   UiElement::Row(UiBoxSpec {
      gap_px:     None,
      padding_px: None,
      children:   vec![UiLeafElement::Icon(UiIconSpec {
         icon_name: "Clock".to_owned(),
         size_px:   Some(14.0),
         color:     Some(UiColor::Rgba(COLOR_RED)),
         tooltip:   None,
      })],
   })
}

#[phencord_sdk::plugin_v2(
    id = "showHiddenThings",
    name = "ShowHiddenThings",
    description = "Marks timed-out people, says in a server's tooltip when its invites are paused, and adds Open in Mod View to every member's menu",
    authors = ["aerosstube"],
    tags = ["Servers", "Utility"],
    default_enabled = false,
    requires_restart = false,
    needs = [Gateway, IncomingMessage, Time, UiSurface],
    needs_v2 = [UiTapLayout, UiTapText, ClientPolicy, Timers],
    gateway_events = [
        "READY",
        "GUILD_CREATE",
        "GUILD_UPDATE",
        "GUILD_DELETE",
        "GUILD_MEMBER_UPDATE",
        "GUILD_MEMBER_LIST_UPDATE",
        "GUILD_MEMBERS_CHUNK",
    ],
    hooks = [GatewayEvent, IncomingMessage, UiLayout, UiText, TimerCallback],
)]
#[derive(Debug)]
pub struct ShowHiddenThings {
   enabled:     bool,
   store:       Store,
   open_guild:  Option<u64>,
   /// Who wrote which message.
   msg_authors: BoundedCache<u64>,
   timer:       Option<u64>,
}

impl Default for ShowHiddenThings {
   fn default() -> Self {
      Self {
         enabled:     false,
         store:       Store::default(),
         open_guild:  None,
         msg_authors: BoundedCache::new(MAX_MSG_AUTHORS),
         timer:       None,
      }
   }
}

impl ShowHiddenThings {
   fn sync(&mut self, cx: &mut CxV2<'_, ShowHiddenThingsSettings>) -> Result<(), PluginError> {
      let settings = *cx.settings();
      cx.ui_tap().set_ui_targets(&targets(settings))?;
      cx.ui_tap().set_ui_text_scopes(&text_scopes(settings))?;
      let policy = if settings.show_mod_view {
         POLICY_SHOW_HIDDEN_MOD_VIEW
      } else {
         0
      };
      let _ = cx.policy().set_client_ui_policy(policy, None, None);
      self.sync_timer(cx);
      Ok(())
   }

   /// Marks have to go when a timeout ends, Discord does not tell about it.
   fn sync_timer(&mut self, cx: &mut CxV2<'_, ShowHiddenThingsSettings>) {
      if cx.settings().show_timeouts && self.store.has_timeouts() {
         if self.timer.is_none() {
            self.timer = cx.system().set_timer(REFRESH_TIMER_MS, true).ok();
         }
      } else if let Some(id) = self.timer.take() {
         let _ = cx.system().cancel_timer(id);
      }
   }

   fn is_timed_out(&self, cx: &mut CxV2<'_, ShowHiddenThingsSettings>, user: u64) -> bool {
      let Some(guild) = self.open_guild.filter(|_| self.store.has_timeouts()) else {
         return false;
      };
      let now_ms = cx.time().unix_ms().unwrap_or(0);
      self.store.is_timed_out(guild, user, now_ms)
   }

   /// `true` if the marks have to be drawn again.
   fn apply_gateway_event(&mut self, event: &GatewayEvent, now_ms: u64) -> bool {
      let json = &event.payload_json;
      match event.name.as_str() {
         "READY" => {
            if let Ok(ready) = serde_json::from_str::<ReadyPayload>(json) {
               self.store.clear();
               for guild in &ready.guilds {
                  self.store.apply_guild(guild, false, now_ms);
               }
            }
            true
         },
         name @ ("GUILD_CREATE" | "GUILD_UPDATE" | "GUILD_DELETE") => {
            if let Ok(guild) = serde_json::from_str::<GuildPayload>(json) {
               match name {
                  "GUILD_DELETE" => self.store.remove_guild(&guild),
                  _ => {
                     self
                        .store
                        .apply_guild(&guild, name == "GUILD_UPDATE", now_ms)
                  },
               }
            }
            false
         },
         "GUILD_MEMBER_UPDATE" => {
            serde_json::from_str::<MemberPayload>(json)
               .is_ok_and(|member| self.store.apply_member(None, &member, now_ms))
         },
         "GUILD_MEMBER_LIST_UPDATE" | "GUILD_MEMBERS_CHUNK" => {
            serde_json::from_str::<MemberListPayload>(json)
               .is_ok_and(|list| self.store.apply_list(&list, now_ms))
         },
         _ => false,
      }
   }
}

impl Plugin for ShowHiddenThings {
   type Settings = ShowHiddenThingsSettings;

   fn manifest() -> PluginManifest {
      ShowHiddenThings::manifest()
   }

   fn enable(&mut self, _cx: &mut Cx<'_, Self::Settings>) -> Result<(), PluginError> {
      Ok(())
   }
}

impl PluginV2 for ShowHiddenThings {
   fn manifest_v2() -> PluginManifestV2 {
      ShowHiddenThings::manifest_v2()
   }

   fn enable_v2(&mut self, cx: &mut CxV2<'_, Self::Settings>) -> Result<(), PluginError> {
      self.enabled = true;
      self.sync(cx)
   }

   fn disable_v2(&mut self, cx: &mut CxV2<'_, Self::Settings>) {
      if let Some(id) = self.timer.take() {
         let _ = cx.system().cancel_timer(id);
      }
      *self = Self::default();
      let _ = cx.policy().set_client_ui_policy(0, None, None);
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
         let _ = self.sync(cx);
         let _ = cx.ui().request_refresh();
      }
   }

   fn on_gateway_event_v2(&mut self, cx: &mut CxV2<'_, Self::Settings>, event: &GatewayEvent) {
      if !self.enabled {
         return;
      }
      let now_ms = cx.time().unix_ms().unwrap_or(0);
      let changed = self.apply_gateway_event(event, now_ms);
      self.sync_timer(cx);
      if changed && cx.settings().show_timeouts {
         let _ = cx.ui().request_refresh();
      }
   }

   fn on_incoming_message_v2(
      &mut self,
      _cx: &mut CxV2<'_, Self::Settings>,
      payload_json: &str,
   ) -> Verdict {
      if self.enabled {
         if let Ok(message) = serde_json::from_str::<MessagePayload>(payload_json) {
            let author = message.author.and_then(|author| author.id?.parse().ok());
            if let Some((id, author)) = message.id.zip(author) {
               self.msg_authors.insert(id, author);
            }
         }
      }
      Verdict::Pass
   }

   fn on_timer(&mut self, cx: &mut CxV2<'_, Self::Settings>, timer_id: u64, _monotonic_ms: u64) {
      if self.timer != Some(timer_id) {
         return;
      }
      let now_ms = cx.time().unix_ms().unwrap_or(0);
      if self.store.prune(now_ms) {
         self.sync_timer(cx);
         let _ = cx.ui().request_refresh();
      }
   }

   fn on_ui(&mut self, cx: &mut CxV2<'_, Self::Settings>, node: &UiNodeSnapshot) -> Vec<UiOp> {
      match (node.id_name.as_deref(), node.id_number) {
         (Some(CHANNEL_LIST_ID), guild) => self.open_guild = guild,
         (Some(DM_LIST_ID), _) => self.open_guild = None,
         (Some(MEMBER_ID), Some(user)) if self.is_timed_out(cx, user) => {
            return vec![UiOp::PushElement(timeout_mark())];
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
      if snap.context == TextContext::MessageAuthor {
         let author = snap
            .id_path
            .last()
            .and_then(|name| name.strip_prefix(MESSAGE_AUTHOR_PREFIX))
            .and_then(|message| self.msg_authors.get(message))
            .copied();
         if author.is_some_and(|author| self.is_timed_out(cx, author)) {
            return vec![UiTextOp::SetText(format!("{} (timed out)", snap.text))];
         }
         return Vec::new();
      }
      if !snap.id_path.iter().any(|id| id.starts_with(TOOLTIP_PREFIX)) {
         return Vec::new();
      }
      // MemberCount puts its numbers behind the name or in front of it.
      let before = snap.text.rsplit_once(" (").map(|(name, _)| name);
      let after = snap
         .text
         .strip_prefix('(')
         .and_then(|text| text.split_once(") "))
         .map(|(_, name)| name);
      let now_ms = cx.time().unix_ms().unwrap_or(0);
      if [Some(&*snap.text), before, after]
         .into_iter()
         .flatten()
         .any(|name| self.store.is_paused(name, now_ms))
      {
         return vec![UiTextOp::SetText(note_on_name(
            &snap.text,
            "invites paused",
         ))];
      }
      Vec::new()
   }
}

#[cfg(test)] mod tests;
