//! WASM `@0.3.0` port of `BiggerStreamPreview` (`biggerStreamPreview`).
//!
//! Adds an entry to the menu of a person who shares the screen. The host asks
//! Discord for the preview picture and opens it (`v2_stream_preview.rs`).

#![cfg_attr(not(target_arch = "wasm32"), forbid(unsafe_code))]
#![deny(unsafe_code)]

mod gateway;

use std::collections::BTreeMap;

use gateway::{
   GuildPayload,
   ReadyPayload,
   VoiceStatePayload,
   VoiceStatesPayload,
};
use phencord_sdk::{
   Cx,
   CxV2,
   DynamicMenuItem,
   GatewayEvent,
   MenuKind,
   MenuTarget,
   NoSettings,
   Plugin,
   PluginError,
   PluginManifest,
   PluginManifestV2,
   PluginV2,
   ToastKind,
};
use serde::Serialize;

pub const ITEM_ENLARGE: &str = "phencord-enlarge-stream-preview";
/// A panel the host does not show: it opens the stream named in it.
pub const OPEN_PANEL_ID: &str = "biggerStreamPreview:open";
const MAX_STREAMS: usize = 512;

/// Where a person streams. No server means a call in a direct message.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
struct Stream {
   user_id:    String,
   channel_id: String,
   guild_id:   Option<String>,
}

#[phencord_sdk::plugin_v2(
    id = "biggerStreamPreview",
    name = "BiggerStreamPreview",
    description = "Opens the preview picture of a stream in full size from the menu of the person who streams",
    authors = ["aerosstube"],
    tags = ["Media", "Appearance"],
    default_enabled = false,
    requires_restart = false,
    needs = [Gateway, Notifications],
    needs_v2 = [ContextMenus, SettingsPanelSnapshot, DiscordRestRead],
    gateway_events = [
        "READY",
        "READY_SUPPLEMENTAL",
        "GUILD_CREATE",
        "VOICE_STATE_UPDATE",
        "VOICE_STATE_UPDATE_BATCH",
    ],
    hooks = [GatewayEvent, MenuContributor],
)]
#[derive(Debug, Default)]
pub struct BiggerStreamPreview {
   enabled: bool,
   /// Everybody who streams right now, by user.
   streams: BTreeMap<String, Stream>,
}

impl BiggerStreamPreview {
   fn see(&mut self, state: VoiceStatePayload, guild_id: Option<&str>) {
      let Some(user_id) = state.user_id else {
         return;
      };
      match state.channel_id {
         Some(channel_id) if state.self_stream => {
            if self.streams.len() < MAX_STREAMS || self.streams.contains_key(&user_id) {
               let guild_id = state.guild_id.or_else(|| guild_id.map(str::to_owned));
               self.streams.insert(user_id.clone(), Stream {
                  user_id,
                  channel_id,
                  guild_id,
               });
            }
         },
         _ => {
            self.streams.remove(&user_id);
         },
      }
   }

   fn see_guild(&mut self, guild: GuildPayload) {
      for state in guild.voice_states.into_iter().flatten() {
         self.see(state, guild.id.as_deref());
      }
   }

   fn stream_of(&self, target: &MenuTarget) -> Option<&Stream> {
      if !self.enabled || target.kind != MenuKind::User {
         return None;
      }
      self.streams.get(target.user_id.as_deref()?)
   }
}

impl Plugin for BiggerStreamPreview {
   type Settings = NoSettings;

   fn manifest() -> PluginManifest {
      BiggerStreamPreview::manifest()
   }

   fn enable(&mut self, _cx: &mut Cx<'_, Self::Settings>) -> Result<(), PluginError> {
      Ok(())
   }
}

impl PluginV2 for BiggerStreamPreview {
   fn manifest_v2() -> PluginManifestV2 {
      BiggerStreamPreview::manifest_v2()
   }

   fn enable_v2(&mut self, cx: &mut CxV2<'_, Self::Settings>) -> Result<(), PluginError> {
      cx.ui_tap().register_menu_contributor(&[MenuKind::User])?;
      self.enabled = true;
      Ok(())
   }

   fn disable_v2(&mut self, cx: &mut CxV2<'_, Self::Settings>) {
      self.enabled = false;
      self.streams.clear();
      let _ = cx.ui_tap().unregister_menu_contributors();
   }

   fn on_gateway_event_v2(&mut self, _cx: &mut CxV2<'_, Self::Settings>, event: &GatewayEvent) {
      if !self.enabled {
         return;
      }
      let json = &event.payload_json;
      match event.name.as_str() {
         // The second one tells who was in a voice channel when Discord
         // connected.
         "READY" | "READY_SUPPLEMENTAL" => {
            if let Ok(ready) = serde_json::from_str::<ReadyPayload>(json) {
               if event.name == "READY" {
                  self.streams.clear();
               }
               for guild in ready.guilds.into_iter().flatten() {
                  self.see_guild(guild);
               }
            }
         },
         "GUILD_CREATE" => {
            if let Ok(guild) = serde_json::from_str(json) {
               self.see_guild(guild);
            }
         },
         "VOICE_STATE_UPDATE" => {
            if let Ok(state) = serde_json::from_str(json) {
               self.see(state, None);
            }
         },
         "VOICE_STATE_UPDATE_BATCH" => {
            if let Ok(batch) = serde_json::from_str::<VoiceStatesPayload>(json) {
               for state in batch.voice_states.into_iter().flatten() {
                  self.see(state, batch.guild_id.as_deref());
               }
            }
         },
         _ => {},
      }
   }

   fn build_menu_items(
      &mut self,
      _cx: &mut CxV2<'_, Self::Settings>,
      target: &MenuTarget,
   ) -> Vec<DynamicMenuItem> {
      self
         .stream_of(target)
         .map(|_| {
            DynamicMenuItem {
               item_id:  ITEM_ENLARGE.to_owned(),
               label:    "Enlarge Stream Preview".to_owned(),
               sublabel: None,
               danger:   false,
               disabled: false,
            }
         })
         .into_iter()
         .collect()
   }

   fn on_menu_click(
      &mut self,
      cx: &mut CxV2<'_, Self::Settings>,
      item_id: &str,
      target: &MenuTarget,
   ) {
      if item_id != ITEM_ENLARGE {
         return;
      }
      let asked = self
         .stream_of(target)
         .and_then(|stream| serde_json::to_string(stream).ok())
         .is_some_and(|json| {
            cx.ui_tap()
               .publish_panel_snapshot(OPEN_PANEL_ID, &json)
               .is_ok()
         });
      if !asked {
         let _ = cx
            .system()
            .show_typed_toast("Could not open the stream preview", ToastKind::Failure);
      }
   }
}

#[cfg(test)] mod tests;
