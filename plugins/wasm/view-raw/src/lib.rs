//! WASM v0.2 port of `ViewRaw` (`viewRaw`).

#![cfg_attr(not(target_arch = "wasm32"), forbid(unsafe_code))]
#![deny(unsafe_code)]

mod cache;
mod format;

use std::{
   borrow::Cow,
   collections::{
      HashMap,
      VecDeque,
   },
};

#[cfg(test)]
pub(crate) use cache::MAX_RAW_MESSAGE_CACHE_TOTAL_BYTES;
use cache::{
   MAX_RAW_MESSAGE_COMPACT_BYTES,
   RawMessageCache,
   ancestor_channel_id,
   ancestor_message_id,
   hover_bar_targets,
   is_message_bar,
   validate_snowflake,
};
use format::format_raw_json_owned;
pub use format::{
   RawInspectKind,
   ViewRawSettings,
   build_css,
   format_raw_json,
   inspect_raw_object,
   sort_json_keys,
   strip_sensitive_json,
};
use phencord_sdk::{
   Cx,
   CxV2,
   DynamicMenuItem,
   GetMessageRoute,
   HostError,
   MenuKind,
   MenuTarget,
   Plugin,
   PluginError,
   PluginManifest,
   PluginManifestV2,
   PluginV2,
   RestResponse,
   RestRoute,
   SettingValue,
   StoreQuery,
   StoreSnapshotEntry,
   ToastKind,
   UiActionEvent,
   UiColor,
   UiElement,
   UiIconButtonSpec,
   UiInsert,
   UiLeafElement,
   UiNodeSnapshot,
   UiOp,
   Verdict,
   deserialize_opt_id,
   helpers::READ_BEFORE,
};
use serde::Deserialize;
use serde_json::Value;

const ITEM_MSG: &str = "phencord-view-raw-message";
const ITEM_GUILD: &str = "phencord-view-raw-guild";
const ITEM_CHANNEL: &str = "phencord-view-raw-channel";
const ITEM_USER: &str = "phencord-view-raw-user";
const ACTION_COPY_RAW: &str = "view-raw-copy";
const MAX_PENDING_REQUESTS: usize = 8;
const COPIED_MESSAGE: &str = "Copied to clipboard!";
const MESSAGE_NOT_FOUND: &str = "Discord did not give this message";
const MAX_CLIPBOARD_BYTES: usize = 256 * 1024;

#[derive(Debug, Default, Deserialize)]
struct MsgIdOnly {
   #[serde(default, deserialize_with = "deserialize_opt_id")]
   id: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PendingRawKind {
   Guild,
   Channel,
   User,
   Message,
}

#[phencord_sdk::plugin_v2(
    id = "viewRaw",
    name = "ViewRaw",
    description = "Copies the data behind a message, server, channel or person as JSON text",
    authors = ["aerosstube"],
    tags = ["Chat", "Developers"],
    default_enabled = false,
    requires_restart = false,
    needs = [IncomingMessage, DynamicTheme, Notifications, UiSurface],
    needs_v2 = [UiTapLayout, ContextMenus, ClipboardWrite, DiscordStoreRead, DiscordRestRead],
    hooks = [IncomingMessage, UiLayout, MenuContributor, AsyncCallbacks, UiAction],
)]
#[derive(Debug, Default)]
pub struct ViewRaw {
   cache:         RawMessageCache,
   pending:       HashMap<u64, PendingRawKind>,
   pending_order: VecDeque<u64>,
}

impl ViewRaw {
   pub fn has_cached_raw_message(&self, message_id: u64) -> bool {
      self.cache.has_id(message_id)
   }

   pub fn cached_raw_message(
      &self,
      message_id: &str,
      settings: &ViewRawSettings,
   ) -> Option<String> {
      self.cache.format_for(message_id, settings)
   }

   pub fn cache_len(&self) -> usize {
      self.cache.len()
   }

   pub fn cache_bytes(&self) -> usize {
      self.cache.bytes()
   }

   fn sync_menus(&self, cx: &mut CxV2<'_, ViewRawSettings>) {
      let s = cx.settings();
      let show_msg_menu = s.show_raw_message && s.message_context_menu;
      let show_channel = s.show_raw_message || s.show_raw_guild;
      let mut kinds = Vec::with_capacity(4);
      if show_msg_menu {
         kinds.push(MenuKind::Message);
      }
      if s.show_raw_guild {
         kinds.push(MenuKind::Guild);
      }
      if show_channel {
         kinds.push(MenuKind::Channel);
      }
      if s.show_raw_user {
         kinds.push(MenuKind::User);
      }
      if kinds.is_empty() {
         let _ = cx.ui_tap().unregister_menu_contributors();
      } else {
         let _ = cx.ui_tap().register_menu_contributor(&kinds);
      }
   }

   pub fn apply_enable(&mut self, cx: &mut CxV2<'_, ViewRawSettings>) -> Result<(), PluginError> {
      let css = build_css(cx.settings());
      let _ = cx.ui().set_css(&css);
      cx.ui_tap().set_ui_targets(&hover_bar_targets())?;
      self.sync_menus(cx);
      Ok(())
   }

   pub fn apply_setting_change(&mut self, cx: &mut CxV2<'_, ViewRawSettings>) {
      let css = build_css(cx.settings());
      let _ = cx.ui().set_css(&css);
      self.sync_menus(cx);
   }

   pub fn apply_disable(&mut self, cx: &mut CxV2<'_, ViewRawSettings>) {
      self.cache.clear();
      for req_id in self.pending_order.drain(..) {
         let _ = cx.rest().cancel_request(req_id);
      }
      self.pending.clear();
      let _ = cx.ui_tap().set_ui_targets(&[]);
      let _ = cx.ui_tap().unregister_menu_contributors();
      let _ = cx.ui().clear_css();
   }

   fn copy_and_toast(cx: &mut CxV2<'_, ViewRawSettings>, text: &str, success_msg: &str) {
      if text.len() > MAX_CLIPBOARD_BYTES {
         let _ = cx.system().show_typed_toast(
            "Raw JSON exceeds clipboard size limit (256 KiB)",
            ToastKind::Failure,
         );
         return;
      }
      match cx.system().copy_text(text) {
         Ok(true) => {
            let _ = cx
               .system()
               .show_typed_toast(success_msg, ToastKind::Success);
         },
         Ok(false) | Err(_) => {
            let _ = cx
               .system()
               .show_typed_toast("Failed to copy raw JSON to clipboard", ToastKind::Failure);
         },
      }
   }

   /// Copies a message the plugin knows. Others were there before it was on,
   /// Discord is asked for them once.
   fn copy_message(
      &mut self,
      cx: &mut CxV2<'_, ViewRawSettings>,
      channel_id: Option<&str>,
      message_id: &str,
   ) {
      let settings = cx.settings().clone();
      if !settings.show_raw_message {
         return;
      }
      if let Some(json) = self.cached_raw_message(message_id, &settings) {
         Self::copy_and_toast(cx, &json, COPIED_MESSAGE);
         return;
      }
      let sent = match (
         channel_id.and_then(validate_snowflake),
         validate_snowflake(message_id),
      ) {
         (Some(channel_id), Some(message_id)) => {
            cx.rest()
               .rest_send(&RestRoute::GetMessage(GetMessageRoute {
                  channel_id: channel_id.to_owned(),
                  message_id: message_id.to_owned(),
               }))
               .ok()
         },
         _ => None,
      };
      match sent {
         Some(req_id) => self.remember_request(cx, req_id, PendingRawKind::Message),
         None => {
            let _ = cx
               .system()
               .show_typed_toast(MESSAGE_NOT_FOUND, ToastKind::Failure);
         },
      }
   }

   fn remember_request(
      &mut self,
      cx: &mut CxV2<'_, ViewRawSettings>,
      req_id: u64,
      kind: PendingRawKind,
   ) {
      while self.pending.len() >= MAX_PENDING_REQUESTS {
         let Some(old) = self.pending_order.pop_front() else {
            break;
         };
         if self.pending.remove(&old).is_some() {
            let _ = cx.rest().cancel_request(old);
         }
      }
      self.pending_order.push_back(req_id);
      self.pending.insert(req_id, kind);
   }

   fn enqueue_store_read(
      &mut self,
      cx: &mut CxV2<'_, ViewRawSettings>,
      kind: PendingRawKind,
      query: StoreQuery,
   ) {
      match cx.rest().store_read(&[query]) {
         Ok(req_id) => self.remember_request(cx, req_id, kind),
         Err(_) => {
            let _ = cx
               .system()
               .show_typed_toast("Discord store is unavailable", ToastKind::Failure);
         },
      }
   }
}

impl Plugin for ViewRaw {
   type Settings = ViewRawSettings;

   fn manifest() -> PluginManifest {
      ViewRaw::manifest()
   }

   fn enable(&mut self, _cx: &mut Cx<'_, Self::Settings>) -> Result<(), PluginError> {
      Ok(())
   }

   fn on_incoming_message(
      &mut self,
      cx: &mut Cx<'_, Self::Settings>,
      payload_json: &str,
   ) -> Verdict {
      if !cx.settings().show_raw_message {
         return Verdict::Pass;
      }
      let compact = match payload_json.strip_prefix(READ_BEFORE) {
         Some(rest) => Cow::Owned(format!("{{{rest}")),
         None => Cow::Borrowed(payload_json),
      };
      if compact.len() > MAX_RAW_MESSAGE_COMPACT_BYTES {
         return Verdict::Pass;
      }
      let Ok(msg) = serde_json::from_str::<MsgIdOnly>(&compact) else {
         return Verdict::Pass;
      };
      let Some(id) = msg.id.as_deref().and_then(validate_snowflake) else {
         return Verdict::Pass;
      };
      self.cache.insert(id, compact.into_owned());
      Verdict::Pass
   }
}

impl PluginV2 for ViewRaw {
   fn manifest_v2() -> PluginManifestV2 {
      ViewRaw::manifest_v2()
   }

   fn enable_v2(&mut self, cx: &mut CxV2<'_, Self::Settings>) -> Result<(), PluginError> {
      self.apply_enable(cx)
   }

   fn disable_v2(&mut self, cx: &mut CxV2<'_, Self::Settings>) {
      self.apply_disable(cx);
   }

   fn on_setting_changed_v2(
      &mut self,
      cx: &mut CxV2<'_, Self::Settings>,
      _key: &str,
      _value: &SettingValue,
   ) {
      self.apply_setting_change(cx);
   }

   fn on_ui_action_v2(&mut self, cx: &mut CxV2<'_, Self::Settings>, action: &UiActionEvent) {
      if action.action_id == ACTION_COPY_RAW {
         if let Some(id) = action.target_id.as_deref() {
            self.copy_message(cx, action.payload_json.as_deref(), id);
         }
      }
   }

   fn on_ui(&mut self, cx: &mut CxV2<'_, Self::Settings>, node: &UiNodeSnapshot) -> Vec<UiOp> {
      if !cx.settings().show_raw_message || !is_message_bar(node) {
         return Vec::new();
      }
      let Some(msg_id) = ancestor_message_id(&node.ancestors) else {
         return Vec::new();
      };
      let channel_id = ancestor_channel_id(&node.ancestors, msg_id);
      if channel_id.is_none() && !self.has_cached_raw_message(msg_id) {
         return Vec::new();
      }
      vec![UiOp::InsertElement(UiInsert {
         index:   node.child_count.saturating_sub(1),
         element: UiElement::Leaf(UiLeafElement::IconButton(UiIconButtonSpec {
            action_id:    ACTION_COPY_RAW.to_owned(),
            icon_name:    "AngleBrackets".to_owned(),
            tooltip:      Some("Copy Raw JSON".to_owned()),
            target_id:    Some(msg_id.to_string()),
            payload_json: channel_id.map(str::to_owned),
            color:        Some(UiColor::SemanticToken("muted".to_owned())),
            active:       false,
         })),
      })]
   }

   fn build_menu_items(
      &mut self,
      cx: &mut CxV2<'_, Self::Settings>,
      target: &MenuTarget,
   ) -> Vec<DynamicMenuItem> {
      let s = cx.settings();
      let entry = |id: &str| {
         vec![DynamicMenuItem {
            item_id:  id.to_owned(),
            label:    "View Raw".to_owned(),
            sublabel: None,
            danger:   false,
            disabled: false,
         }]
      };
      match target.kind {
         MenuKind::Message
            if s.show_raw_message
               && s.message_context_menu
               && target
                  .message_id
                  .as_deref()
                  .and_then(validate_snowflake)
                  .is_some() =>
         {
            entry(ITEM_MSG)
         },
         MenuKind::Guild
            if s.show_raw_guild
               && target
                  .guild_id
                  .as_deref()
                  .and_then(validate_snowflake)
                  .is_some() =>
         {
            entry(ITEM_GUILD)
         },
         MenuKind::Channel
            if (s.show_raw_message || s.show_raw_guild)
               && target
                  .channel_id
                  .as_deref()
                  .and_then(validate_snowflake)
                  .is_some() =>
         {
            entry(ITEM_CHANNEL)
         },
         MenuKind::User
            if s.show_raw_user
               && target
                  .user_id
                  .as_deref()
                  .and_then(validate_snowflake)
                  .is_some() =>
         {
            entry(ITEM_USER)
         },
         _ => Vec::new(),
      }
   }

   fn on_menu_click(
      &mut self,
      cx: &mut CxV2<'_, Self::Settings>,
      item_id: &str,
      target: &MenuTarget,
   ) {
      let s = cx.settings().clone();
      match item_id {
         ITEM_MSG if s.show_raw_message && s.message_context_menu => {
            if let Some(mid) = target.message_id.as_deref().and_then(validate_snowflake) {
               self.copy_message(cx, target.channel_id.as_deref(), mid);
            }
         },
         ITEM_GUILD if s.show_raw_guild => {
            if let Some(gid) = target.guild_id.as_deref().and_then(validate_snowflake) {
               self.enqueue_store_read(
                  cx,
                  PendingRawKind::Guild,
                  StoreQuery::Guild(gid.to_owned()),
               );
            }
         },
         ITEM_CHANNEL if s.show_raw_message || s.show_raw_guild => {
            if let Some(cid) = target.channel_id.as_deref().and_then(validate_snowflake) {
               self.enqueue_store_read(
                  cx,
                  PendingRawKind::Channel,
                  StoreQuery::Channel(cid.to_owned()),
               );
            }
         },
         ITEM_USER if s.show_raw_user => {
            if let Some(uid) = target.user_id.as_deref().and_then(validate_snowflake) {
               self.enqueue_store_read(cx, PendingRawKind::User, StoreQuery::User(uid.to_owned()));
            }
         },
         _ => {},
      }
   }

   fn on_rest_response(
      &mut self,
      cx: &mut CxV2<'_, Self::Settings>,
      req_id: u64,
      res: Result<&RestResponse, HostError>,
   ) {
      if self.pending.remove(&req_id).is_none() {
         return;
      }
      self.pending_order.retain(|&id| id != req_id);
      let found = res
         .ok()
         .filter(|resp| (200..300).contains(&resp.status_code))
         .and_then(|resp| serde_json::from_str::<Value>(&resp.body_json).ok());
      let Some(message) = found else {
         let _ = cx
            .system()
            .show_typed_toast(MESSAGE_NOT_FOUND, ToastKind::Failure);
         return;
      };
      let sort_keys = cx.settings().sort_keys;
      let strip_sensitive = cx.settings().strip_sensitive_data;
      let formatted = format_raw_json_owned(message, sort_keys, strip_sensitive);
      Self::copy_and_toast(cx, &formatted, COPIED_MESSAGE);
   }

   fn on_store_response(
      &mut self,
      cx: &mut CxV2<'_, Self::Settings>,
      req_id: u64,
      res: Result<&[StoreSnapshotEntry], HostError>,
   ) {
      let Some(kind) = self.pending.remove(&req_id) else {
         return;
      };
      self.pending_order.retain(|&id| id != req_id);
      let (not_found, copied_toast) = match kind {
         PendingRawKind::Guild => ("Guild not found in store", "Copied raw guild JSON!"),
         PendingRawKind::Channel => ("Channel not found in store", "Copied raw channel JSON!"),
         PendingRawKind::Message => (MESSAGE_NOT_FOUND, COPIED_MESSAGE),
         PendingRawKind::User => ("User not found in store", "Copied raw user JSON!"),
      };
      let Ok(entries) = res else {
         let _ = cx
            .system()
            .show_typed_toast("Discord store is unavailable", ToastKind::Failure);
         return;
      };
      let Some(raw) = entries
         .first()
         .filter(|e| e.found)
         .and_then(|e| e.snapshot_json.as_deref())
      else {
         let _ = cx.system().show_typed_toast(not_found, ToastKind::Failure);
         return;
      };
      let Ok(parsed) = serde_json::from_str::<Value>(raw) else {
         let _ = cx.system().show_typed_toast(not_found, ToastKind::Failure);
         return;
      };
      let sort_keys = cx.settings().sort_keys;
      let strip_sensitive = cx.settings().strip_sensitive_data;
      let formatted = format_raw_json_owned(parsed, sort_keys, strip_sensitive);
      Self::copy_and_toast(cx, &formatted, copied_toast);
   }
}

#[cfg(test)] mod tests;
