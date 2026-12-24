//! WASM v0.2 port of `TypingIndicator` (`typingIndicator`).

#![cfg_attr(not(target_arch = "wasm32"), forbid(unsafe_code))]
#![deny(unsafe_code)]

mod gateway;
mod state;
mod types;

use gateway::{
   ChannelPayload,
   GuildPayload,
   MessageCreatePayload,
   ReadyPayload,
   RelationshipPayload,
   TypingStartPayload,
   parse_u64_id,
};
use phencord_sdk::{
   Cx,
   CxV2,
   GatewayEvent,
   ParentTarget,
   Plugin,
   PluginError,
   PluginManifest,
   PluginManifestV2,
   PluginV2,
   UiInsert,
   UiLeafTarget,
   UiNodeSnapshot,
   UiOp,
   UiTarget,
   UiTextOp,
   UiTextSnapshot,
};
use state::{
   IndicatorCache,
   TYPING_WINDOW_MS,
};
pub use state::{
   Typer,
   TypingIndicatorMode,
   TypingIndicatorSettings,
   rail_element,
   row_element,
};

/// The name in the row of a text channel. Its id ends with that of the channel,
/// as in `mh.kchannel-list.k123.0.kch-456.2`.
const CHANNEL_NAME: &str = "mh.kchannel-list.";

fn indicator_targets() -> Vec<UiTarget> {
   vec![
      UiTarget::Leaf(UiLeafTarget::IdPrefix(CHANNEL_NAME.to_owned())),
      UiTarget::ParentOf(ParentTarget {
         child: UiLeafTarget::IdPrefix(CHANNEL_NAME.to_owned()),
         depth: 1,
      }),
      // Voice channels. In the list of direct messages Discord shows it itself.
      UiTarget::Leaf(UiLeafTarget::Id("ch".to_owned())),
      UiTarget::Leaf(UiLeafTarget::Automation("rail-guild".to_owned())),
      UiTarget::Leaf(UiLeafTarget::Automation("rail-dm".to_owned())),
   ]
}

fn indicator_text_scopes() -> Vec<UiTarget> {
   vec![UiTarget::Leaf(UiLeafTarget::IdOrAutomation(
      "typing-row".to_owned(),
   ))]
}

/// Behind the name of a voice channel, where the button for its chat comes.
const BEHIND_VOICE_NAME: u32 = 3;

/// The channel in the id of [`CHANNEL_NAME`]. Categories have `kcat-` there.
fn channel_of_name(id_name: &str) -> Option<u64> {
   let rest = id_name.strip_prefix(CHANNEL_NAME)?;
   let (_, id) = rest.split_once(".kch-")?;
   id.split('.').next()?.parse().ok().filter(|&id| id != 0)
}

fn find_path_number(path: &[String], name: &str) -> Option<u64> {
   for (idx, seg) in path.iter().enumerate().rev() {
      for sep in [':', '#', '-'] {
         if let Some(rest) = seg.strip_prefix(name).and_then(|s| s.strip_prefix(sep)) {
            let digits = rest.split('-').next().unwrap_or(rest);
            if let Ok(n) = digits.parse::<u64>() {
               if n != 0 {
                  return Some(n);
               }
            }
         }
      }
      if seg == name {
         if let Some(next) = path.get(idx + 1) {
            if let Ok(n) = next.parse::<u64>() {
               if n != 0 {
                  return Some(n);
               }
            }
         }
      }
   }
   None
}

#[phencord_sdk::plugin_v2(
    id = "typingIndicator",
    name = "TypingIndicator",
    description = "Adds an indicator if someone is typing on a channel.",
    authors = ["aerosstube"],
    tags = ["Notifications", "Appearance", "Servers"],
    default_enabled = false,
    requires_restart = false,
    needs = [Gateway, Time, UiSurface],
    needs_v2 = [UiTapLayout, UiTapText, Timers],
    gateway_events = [
        "READY",
        "GUILD_CREATE",
        "CHANNEL_CREATE",
        "CHANNEL_UPDATE",
        "CHANNEL_DELETE",
        "RELATIONSHIP_ADD",
        "RELATIONSHIP_UPDATE",
        "RELATIONSHIP_REMOVE",
        "TYPING_START",
        "MESSAGE_CREATE",
    ],
    hooks = [GatewayEvent, UiLayout, UiText, AsyncCallbacks, TimerCallback],
)]
#[derive(Debug, Default)]
pub struct TypingIndicator {
   enabled: bool,
   cache:   IndicatorCache,
   /// Runs while somebody types, to take the dots away again.
   timer:   Option<u64>,
}

impl TypingIndicator {
   pub fn apply_enable(
      &mut self,
      cx: &mut CxV2<'_, TypingIndicatorSettings>,
   ) -> Result<(), PluginError> {
      self.enabled = true;
      cx.ui_tap().set_ui_targets(&indicator_targets())?;
      cx.ui_tap().set_ui_text_scopes(&indicator_text_scopes())?;
      Ok(())
   }

   pub fn apply_disable(&mut self, cx: &mut CxV2<'_, TypingIndicatorSettings>) {
      self.enabled = false;
      self.cache.clear_all();
      if let Some(timer) = self.timer.take() {
         let _ = cx.system().cancel_timer(timer);
      }
      let _ = cx.ui_tap().set_ui_targets(&[]);
      let _ = cx.ui_tap().set_ui_text_scopes(&[]);
   }

   pub fn handle_gateway_event(
      &mut self,
      cx: &mut CxV2<'_, TypingIndicatorSettings>,
      event: &GatewayEvent,
   ) {
      if !self.enabled {
         return;
      }
      let changed_cid = match event.name.as_str() {
         "READY" => {
            if let Ok(ready) = serde_json::from_str::<ReadyPayload>(&event.payload_json) {
               self.cache.ingest_ready(&ready);
            }
            None
         },
         "GUILD_CREATE" => {
            if let Ok(guild) = serde_json::from_str::<GuildPayload>(&event.payload_json) {
               self.cache.ingest_guild(&guild);
            }
            None
         },
         "CHANNEL_CREATE" | "CHANNEL_UPDATE" => {
            if let Ok(ch) = serde_json::from_str::<ChannelPayload>(&event.payload_json) {
               self.cache.record_channel(&ch, None);
            }
            None
         },
         "CHANNEL_DELETE" => {
            if let Ok(ch) = serde_json::from_str::<ChannelPayload>(&event.payload_json) {
               if let Some(cid) = parse_u64_id(ch.id.as_deref()) {
                  self.cache.remove_channel(cid);
               }
            }
            None
         },
         "RELATIONSHIP_ADD" | "RELATIONSHIP_UPDATE" => {
            if let Ok(rel) = serde_json::from_str::<RelationshipPayload>(&event.payload_json) {
               self.cache.ingest_relationship(&rel);
            }
            None
         },
         "RELATIONSHIP_REMOVE" => {
            if let Ok(rel) = serde_json::from_str::<RelationshipPayload>(&event.payload_json) {
               self.cache.remove_relationship(&rel);
            }
            None
         },
         "TYPING_START" => {
            let Ok(payload) = serde_json::from_str::<TypingStartPayload>(&event.payload_json)
            else {
               return;
            };
            let now_ms = cx.time().unix_ms().unwrap_or(0);
            if self.timer.is_none() {
               self.timer = cx.system().set_timer(TYPING_WINDOW_MS, false).ok();
            }
            self.cache.record_typing_start(&payload, now_ms)
         },
         "MESSAGE_CREATE" => {
            let Ok(msg) = serde_json::from_str::<MessageCreatePayload>(&event.payload_json) else {
               return;
            };
            self.cache.clear_typer_on_message(&msg)
         },
         _ => None,
      };
      if let Some(channel_id) = changed_cid {
         let mut notified = false;
         if let Some(view_id) = self.cache.tracked_channel_view(channel_id) {
            notified |= cx.ui_tap().notify_view(view_id).is_ok();
         }
         if let Some(guild_view_id) = self.cache.tracked_guild_view_for_channel(channel_id) {
            if self.cache.tracked_channel_view(channel_id) != Some(guild_view_id) {
               notified |= cx.ui_tap().notify_view(guild_view_id).is_ok();
            }
         }
         if !notified {
            let _ = cx.ui().request_refresh();
         }
      }
   }
}

impl Plugin for TypingIndicator {
   type Settings = TypingIndicatorSettings;

   fn manifest() -> PluginManifest {
      TypingIndicator::manifest()
   }

   fn enable(&mut self, _cx: &mut Cx<'_, Self::Settings>) -> Result<(), PluginError> {
      Ok(())
   }
}

impl PluginV2 for TypingIndicator {
   fn manifest_v2() -> PluginManifestV2 {
      TypingIndicator::manifest_v2()
   }

   fn enable_v2(&mut self, cx: &mut CxV2<'_, Self::Settings>) -> Result<(), PluginError> {
      self.apply_enable(cx)
   }

   fn disable_v2(&mut self, cx: &mut CxV2<'_, Self::Settings>) {
      self.apply_disable(cx);
   }

   fn on_gateway_event_v2(&mut self, cx: &mut CxV2<'_, Self::Settings>, event: &GatewayEvent) {
      self.handle_gateway_event(cx, event);
   }

   fn on_timer(&mut self, cx: &mut CxV2<'_, Self::Settings>, timer_id: u64, _now_ms: u64) {
      if !self.enabled || self.timer != Some(timer_id) {
         return;
      }
      let now_ms = cx.time().unix_ms().unwrap_or(0);
      self.timer = self
         .cache
         .expire(now_ms)
         .and_then(|left| cx.system().set_timer(left.max(1_000), false).ok());
      let _ = cx.ui().request_refresh();
   }

   fn on_ui(&mut self, cx: &mut CxV2<'_, Self::Settings>, node: &UiNodeSnapshot) -> Vec<UiOp> {
      if !self.enabled {
         return Vec::new();
      }
      let now_ms = cx.time().unix_ms().unwrap_or(0);
      let id_name = node.id_name.as_deref();
      if let Some(channel) = id_name.and_then(channel_of_name) {
         let row = node.ancestors.first().and_then(|row| row.id_number);
         // The row itself says only its number and was laid out before.
         if row.is_some_and(|row| self.cache.learn_row(row, channel))
            && !self
               .cache
               .visible_typers(channel, now_ms, cx.settings())
               .is_empty()
         {
            let _ = cx.ui().request_refresh();
         }
         return Vec::new();
      }
      let automation = node.automation_id.as_deref();
      if automation == Some("rail-guild") {
         let Some(guild) = node.id_number else {
            return Vec::new();
         };
         if let Some(view) = node.view_id {
            self.cache.record_guild_view(guild, view);
         }
         return if self.cache.is_typing_in_guild(guild, now_ms, cx.settings()) {
            vec![UiOp::PushElement(rail_element())]
         } else {
            Vec::new()
         };
      }
      let rail = automation == Some("rail-dm");
      let voice = id_name == Some("ch");
      let channel = match node.id_number {
         Some(number) if rail || voice => Some(number),
         Some(row) => self.cache.channel_of_row(row),
         None => None,
      };
      let Some(channel) = channel else {
         return Vec::new();
      };
      if let Some(view) = node.view_id {
         self.cache.record_channel_view(channel, view);
      }
      let typers = self.cache.visible_typers(channel, now_ms, cx.settings());
      if typers.is_empty() {
         return Vec::new();
      }
      if rail {
         return vec![UiOp::PushElement(rail_element())];
      }
      let mode = TypingIndicatorMode::from_setting(&cx.settings().indicator_mode);
      let element = row_element(mode, &typers);
      vec![if voice {
         UiOp::InsertElement(UiInsert {
            index: BEHIND_VOICE_NAME,
            element,
         })
      } else {
         UiOp::PushElement(element)
      }]
   }

   fn on_ui_text(
      &mut self,
      _cx: &mut CxV2<'_, Self::Settings>,
      snap: &UiTextSnapshot,
   ) -> Vec<UiTextOp> {
      if let Some(cid) = find_path_number(&snap.id_path, "chat-typing-channel") {
         self.cache.record_current_channel(cid);
      }
      Vec::new()
   }
}

#[cfg(test)] mod tests;
