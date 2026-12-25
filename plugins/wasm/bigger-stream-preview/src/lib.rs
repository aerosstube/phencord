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
   json_id_str,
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
   #[serde(skip)]
   account:    Option<String>,
   #[serde(skip)]
   since:      u64,
}

#[phencord_sdk::plugin_v2(
    id = "biggerStreamPreview",
    name = "BiggerStreamPreview",
    description = "Adds an option to the menu of a person who streams that opens the preview picture in full size",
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
        "GUILD_DELETE",
        "VOICE_STATE_UPDATE",
        "VOICE_STATE_UPDATE_BATCH",
        "PASSIVE_UPDATE_V2",
    ],
    hooks = [GatewayEvent, MenuContributor],
)]
#[derive(Debug, Default)]
pub struct BiggerStreamPreview {
   enabled: bool,
   /// Everybody who streams right now, by user.
   streams: BTreeMap<String, Stream>,
   /// The same people by [`Stream::since`].
   order:   BTreeMap<u64, String>,
}

impl BiggerStreamPreview {
   fn make_room_for(&mut self, user_id: &str) -> u64 {
      while self.streams.len() >= MAX_STREAMS {
         let Some((_, oldest)) = self.order.pop_first() else {
            break;
         };
         self.streams.remove(&oldest);
      }
      let since = self.order.last_key_value().map_or(0, |(last, _)| last + 1);
      self.order.insert(since, user_id.to_owned());
      since
   }

   /// Whoever left this server may already be streaming elsewhere.
   fn leave(&mut self, user_id: &str, guild_id: Option<&str>) {
      let Some(known) = self
         .streams
         .get(user_id)
         .filter(|known| known.guild_id.as_deref() == guild_id)
      else {
         return;
      };
      self.order.remove(&known.since);
      self.streams.remove(user_id);
   }

   fn forget(&mut self, gone: impl Fn(&Stream) -> bool) {
      let order = &mut self.order;
      self.streams.retain(|_, stream| {
         let gone = gone(stream);
         if gone {
            order.remove(&stream.since);
         }
         !gone
      });
   }

   fn see(&mut self, state: VoiceStatePayload, guild_id: Option<&str>, account: Option<&str>) {
      let Some(user_id) = state.user_id else {
         return;
      };
      let guild_id = state.guild_id.or_else(|| guild_id.map(str::to_owned));
      match state.channel_id {
         Some(channel_id) if state.self_stream => {
            let since = match self.streams.get(&user_id) {
               Some(known) => known.since,
               None => self.make_room_for(&user_id),
            };
            self.streams.insert(user_id.clone(), Stream {
               user_id,
               channel_id,
               guild_id,
               account: account.map(str::to_owned),
               since,
            });
         },
         _ => self.leave(&user_id, guild_id.as_deref()),
      }
   }

   fn see_guild(&mut self, guild: GuildPayload, account: Option<&str>) {
      let Some(states) = guild.voice_states else {
         return;
      };
      if let Some(id) = guild.id.as_deref() {
         self.forget(|s| s.guild_id.as_deref() == Some(id) && s.account.as_deref() == account);
      }
      for state in states {
         self.see(state, guild.id.as_deref(), account);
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
      self.order.clear();
      let _ = cx.ui_tap().unregister_menu_contributors();
   }

   fn on_gateway_event_v2(&mut self, _cx: &mut CxV2<'_, Self::Settings>, event: &GatewayEvent) {
      if !self.enabled {
         return;
      }
      let account = event.current_user_id.as_deref();
      let json = &event.payload_json;
      match event.name.as_str() {
         // The second one tells who was in a voice channel when Discord
         // connected.
         "READY" | "READY_SUPPLEMENTAL" => {
            if let Ok(ready) = serde_json::from_str::<ReadyPayload>(json) {
               if event.name == "READY" {
                  self.forget(|s| s.account.as_deref() == account);
               }
               for guild in ready.guilds.into_iter().flatten() {
                  self.see_guild(guild, account);
               }
            }
         },
         "GUILD_CREATE" => {
            if let Ok(guild) = serde_json::from_str(json) {
               self.see_guild(guild, account);
            }
         },
         "GUILD_DELETE" => {
            if let Ok(GuildPayload { id: Some(id), .. }) = serde_json::from_str(json) {
               self.forget(|s| {
                  s.guild_id.as_deref() == Some(&id) && s.account.as_deref() == account
               });
            }
         },
         "VOICE_STATE_UPDATE" => {
            if let Ok(state) = serde_json::from_str(json) {
               self.see(state, None, account);
            }
         },
         "VOICE_STATE_UPDATE_BATCH" | "PASSIVE_UPDATE_V2" => {
            if let Ok(batch) = serde_json::from_str::<VoiceStatesPayload>(json) {
               for user in batch.removed_voice_states.iter().flatten() {
                  if let Some(user) = json_id_str(Some(user)) {
                     self.leave(&user, batch.guild_id.as_deref());
                  }
               }
               for state in batch.voice_states.into_iter().flatten() {
                  self.see(state, batch.guild_id.as_deref(), account);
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
