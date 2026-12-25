//! WASM `@0.2.0` port of `UnsuppressEmbeds` (`unsuppressEmbeds`).

#![cfg_attr(not(target_arch = "wasm32"), forbid(unsafe_code))]
#![deny(unsafe_code)]

mod handlers;
mod state;

use handlers::PermReqOutcome;
use phencord_sdk::{
   Cx,
   CxV2,
   GatewayEvent,
   HostError,
   NoSettings,
   ParentTarget,
   Plugin,
   PluginError,
   PluginManifest,
   PluginManifestV2,
   PluginV2,
   RestResponse,
   StoreSnapshotEntry,
   ToastKind,
   UiActionEvent,
   UiColor,
   UiElement,
   UiIconButtonSpec,
   UiInsert,
   UiLeafElement,
   UiLeafTarget,
   UiNodeSnapshot,
   UiOp,
   UiTarget,
   Verdict,
};
pub use state::{
   ChannelPerm,
   EmbedMessageMeta,
   MSG_FLAG_SUPPRESS_EMBEDS,
   ancestor_message_id,
};
use state::{
   EmbedCache,
   MAX_PENDING_REQS,
   MessagePayload,
   PendingChannelToggle,
   is_snowflake,
   node_message_id,
};

pub const ACTION_TOGGLE_EMBEDS: &str = "toggle_embeds";

/// How many elements lie between the caption of a button and the bar over a
/// message. It differs from one Discord version to the next, see
/// [`is_message_bar`].
const BAR_DEPTHS: std::ops::RangeInclusive<u8> = 1..=3;

const TARGET_EMBED_ARTICLE: u16 = 0;
const TARGET_EMBED_ROW: u16 = 1;

/// The embeds and, after them, the bar over a message.
pub fn unsuppress_targets() -> Vec<UiTarget> {
   let embeds = [
      UiTarget::Leaf(UiLeafTarget::IdOrAutomationPrefix(
         "embed-article-".to_owned(),
      )),
      UiTarget::Leaf(UiLeafTarget::IdOrAutomationPrefix("chat-row-".to_owned())),
   ];
   let bar = BAR_DEPTHS.map(|depth| {
      UiTarget::ParentOf(ParentTarget {
         child: UiLeafTarget::IdOrAutomation("bar-text-{}-{}".to_owned()),
         depth,
      })
   });
   embeds.into_iter().chain(bar).collect()
}

/// Whether `node` is the message bar itself and not the box around one of its
/// buttons. Discord names the element around the bar and puts the boxes into
/// the bar without a name.
pub fn is_message_bar(node: &UiNodeSnapshot) -> bool {
   node
      .ancestors
      .first()
      .and_then(|outer| outer.label.as_deref())
      .is_some_and(|label| !label.is_empty())
}

#[phencord_sdk::plugin_v2(
    id = "unsuppressEmbeds",
    name = "UnsuppressEmbeds",
    description = "Adds a message button that hides link previews or brings them back",
    authors = ["aerosstube"],
    tags = ["Chat", "Utility"],
    default_enabled = false,
    requires_restart = false,
    needs = [IncomingMessage, Gateway, Notifications, UiSurface],
    needs_v2 = [UiTapLayout, DiscordRestWrite, DiscordStoreRead, Navigation],
    gateway_events = [
        "MESSAGE_UPDATE",
        "GUILD_UPDATE",
        "GUILD_MEMBER_UPDATE",
        "GUILD_ROLE_UPDATE",
        "GUILD_ROLE_DELETE",
    ],
    hooks = [GatewayEvent, IncomingMessage, UiLayout, UiAction, AsyncCallbacks],
)]
#[derive(Debug, Default)]
pub struct UnsuppressEmbeds {
   enabled: bool,
   cache:   EmbedCache,
}

impl UnsuppressEmbeds {
   pub fn cached_meta(&self, msg_id: u64) -> Option<EmbedMessageMeta> {
      self.cache.get(msg_id)
   }

   pub fn apply_enable(&mut self, cx: &mut CxV2<'_, NoSettings>) -> Result<(), PluginError> {
      self.enabled = true;
      cx.ui_tap().set_ui_targets(&unsuppress_targets())?;
      Ok(())
   }

   pub fn apply_disable(&mut self, cx: &mut CxV2<'_, NoSettings>) {
      self.enabled = false;
      self.cache.clear();
      let _ = cx.ui_tap().set_ui_targets(&[]);
   }

   pub fn hover_button_for(
      &mut self,
      cx: &mut CxV2<'_, NoSettings>,
      msg_id: u64,
   ) -> Option<UiElement> {
      let meta = self.cache.get(msg_id)?;
      if !meta.should_show_button() {
         return None;
      }
      if let Some(author) = meta.author_id {
         let author_str = author.to_string();
         let is_own = cx.gateway().is_own_account(&author_str).unwrap_or(false);
         if !is_own {
            if let Ok(ch_id) = meta.channel_id.parse::<u64>() {
               if ch_id != 0 {
                  match self.cache.channel_perms.get(&ch_id).copied() {
                     Some(ChannelPerm::Allowed | ChannelPerm::Unavailable) => {},
                     Some(ChannelPerm::Denied | ChannelPerm::Pending) => return None,
                     None => {
                        if !self.cache.perm_cooldown_ready(ch_id) {
                           return None;
                        }
                        match self.request_channel_perm(cx, ch_id) {
                           PermReqOutcome::PermanentlyUnavailable => {
                              self.cache.set_channel_perm(ch_id, ChannelPerm::Unavailable);
                           },
                           PermReqOutcome::RetryLater => {
                              self.cache.defer_perm_retry(ch_id);
                              return None;
                           },
                           PermReqOutcome::Started => return None,
                        }
                     },
                  }
               }
            }
         }
      }
      let is_suppressed = meta.is_suppressed();
      let (icon_name, tooltip) = if is_suppressed {
         ("Eye", "Unsuppress Embeds")
      } else {
         ("EyeSlash", "Suppress Embeds")
      };
      Some(UiElement::Leaf(UiLeafElement::IconButton(
         UiIconButtonSpec {
            action_id:    ACTION_TOGGLE_EMBEDS.to_owned(),
            icon_name:    icon_name.to_owned(),
            tooltip:      Some(tooltip.to_owned()),
            target_id:    Some(msg_id.to_string()),
            payload_json: None,
            color:        Some(UiColor::SemanticToken("muted".to_owned())),
            active:       is_suppressed,
         },
      )))
   }

   pub fn handle_ui_action(&mut self, cx: &mut CxV2<'_, NoSettings>, action: &UiActionEvent) {
      if !self.enabled || action.action_id != ACTION_TOGGLE_EMBEDS {
         return;
      }
      let Some(msg_id_str) = action.target_id.as_deref().filter(|s| is_snowflake(s)) else {
         return;
      };
      let Some(msg_id) = msg_id_str.parse::<u64>().ok().filter(|&id| id != 0) else {
         return;
      };
      if self.cache.has_pending_for_msg(msg_id) {
         return;
      }
      let Some(meta) = self.cache.get(msg_id) else {
         return;
      };
      let was_suppressed = meta.is_suppressed();
      let new_flags = meta.flags ^ MSG_FLAG_SUPPRESS_EMBEDS;
      if is_snowflake(&meta.channel_id) {
         self.dispatch_toggle_patch(cx, &meta.channel_id, msg_id, new_flags, was_suppressed);
      } else if self.cache.pending_channel.len() < MAX_PENDING_REQS {
         match cx.system().request_visible_channel() {
            Ok(req_id) => {
               self
                  .cache
                  .pending_channel
                  .insert(req_id, PendingChannelToggle {
                     msg_id,
                     new_flags,
                     was_suppressed,
                  });
            },
            Err(_) => {
               let _ = cx
                  .system()
                  .show_typed_toast("Could not toggle embeds right now", ToastKind::Failure);
            },
         }
      }
   }
}

impl Plugin for UnsuppressEmbeds {
   type Settings = NoSettings;

   fn manifest() -> PluginManifest {
      UnsuppressEmbeds::manifest()
   }

   fn enable(&mut self, _cx: &mut Cx<'_, Self::Settings>) -> Result<(), PluginError> {
      Ok(())
   }

   fn on_incoming_message(
      &mut self,
      _cx: &mut Cx<'_, Self::Settings>,
      payload_json: &str,
   ) -> Verdict {
      if self.enabled {
         if let Ok(parsed) = serde_json::from_str::<MessagePayload>(payload_json) {
            if let Some((msg_id, meta)) = parsed.into_meta() {
               if meta.should_show_button() {
                  self.cache.record(msg_id, meta);
               }
            }
         }
      }
      Verdict::Pass
   }

   fn on_gateway_event(&mut self, cx: &mut Cx<'_, Self::Settings>, event: &GatewayEvent) {
      if !self.enabled {
         return;
      }
      match event.name.as_str() {
         "GUILD_UPDATE" | "GUILD_MEMBER_UPDATE" | "GUILD_ROLE_UPDATE" | "GUILD_ROLE_DELETE" => {
            self.cache.clear_perms();
            let _ = cx.ui().request_refresh();
         },
         "MESSAGE_UPDATE" => {
            let Ok(payload) = serde_json::from_str::<MessagePayload>(&event.payload_json) else {
               return;
            };
            let Some(new_flags) = payload.flags else {
               return;
            };
            let has_embeds = payload.has_embeds_opt();
            let Some(msg_id) = payload
               .id
               .as_deref()
               .filter(|s| is_snowflake(s))
               .and_then(|s| s.parse::<u64>().ok())
               .filter(|&id| id != 0)
            else {
               return;
            };
            let updated = if self.cache.update_flags(msg_id, new_flags, has_embeds) {
               true
            } else if let Some((_, meta)) = payload.into_meta() {
               if meta.should_show_button() {
                  self.cache.record(msg_id, meta);
                  true
               } else {
                  false
               }
            } else {
               false
            };
            if updated {
               let _ = cx.ui().request_refresh();
            }
         },
         _ => {},
      }
   }
}

impl PluginV2 for UnsuppressEmbeds {
   fn manifest_v2() -> PluginManifestV2 {
      UnsuppressEmbeds::manifest_v2()
   }

   fn enable_v2(&mut self, cx: &mut CxV2<'_, Self::Settings>) -> Result<(), PluginError> {
      self.apply_enable(cx)
   }

   fn disable_v2(&mut self, cx: &mut CxV2<'_, Self::Settings>) {
      self.apply_disable(cx);
   }

   fn on_ui_action_v2(&mut self, cx: &mut CxV2<'_, Self::Settings>, action: &UiActionEvent) {
      self.handle_ui_action(cx, action);
   }

   fn on_ui(&mut self, cx: &mut CxV2<'_, Self::Settings>, node: &UiNodeSnapshot) -> Vec<UiOp> {
      if !self.enabled {
         return Vec::new();
      }
      let Some(msg_id) = node_message_id(node) else {
         return Vec::new();
      };
      match node.matched_target_idx {
         TARGET_EMBED_ARTICLE => {
            self.cache.record_visible_embed(msg_id);
            Vec::new()
         },
         TARGET_EMBED_ROW => {
            let has_embed = node
               .id_name
               .as_deref()
               .is_some_and(|s| s.contains(".kembed-"))
               || node
                  .automation_id
                  .as_deref()
                  .is_some_and(|s| s.contains(".kembed-"));
            if has_embed {
               self.cache.record_visible_embed(msg_id);
            }
            Vec::new()
         },
         _ if is_message_bar(node) => {
            self
               .hover_button_for(cx, msg_id)
               .map(|element| {
                  vec![UiOp::InsertElement(UiInsert {
                     index: node.child_count.saturating_sub(1),
                     element,
                  })]
               })
               .unwrap_or_default()
         },
         _ => Vec::new(),
      }
   }

   fn on_rest_response(
      &mut self,
      cx: &mut CxV2<'_, Self::Settings>,
      req_id: u64,
      res: Result<&RestResponse, HostError>,
   ) {
      self.handle_rest_response(cx, req_id, res);
   }

   fn on_store_response(
      &mut self,
      cx: &mut CxV2<'_, Self::Settings>,
      req_id: u64,
      res: Result<&[StoreSnapshotEntry], HostError>,
   ) {
      self.handle_store_response(cx, req_id, res);
   }

   fn on_visible_channel(
      &mut self,
      cx: &mut CxV2<'_, Self::Settings>,
      req_id: u64,
      channel_id: Option<&str>,
   ) {
      self.handle_visible_channel(cx, req_id, channel_id);
   }
}

#[cfg(test)] mod test_host;
#[cfg(test)] mod tests;
