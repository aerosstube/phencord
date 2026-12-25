//! WASM `@0.2.0` port of `QuickMention` (`quickMention`).

#![cfg_attr(not(target_arch = "wasm32"), forbid(unsafe_code))]
#![deny(unsafe_code)]

use std::collections::VecDeque;

use phencord_sdk::{
   Cx,
   CxV2,
   GetMessageRoute,
   HostError,
   NoSettings,
   ParentTarget,
   Plugin,
   PluginError,
   PluginManifest,
   PluginManifestV2,
   PluginV2,
   RestResponse,
   RestRoute,
   UiActionEvent,
   UiAncestorInfo,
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
use serde::Deserialize;

pub const MAX_QUICK_MENTION_CACHE: usize = 256;
pub const QUICK_MENTION_ACTION_ID: &str = "quick_mention";
const MAX_PENDING_AUTHORS: usize = 8;

const MESSAGE_PREFIXES: &[&str] = &[
   "message-row-",
   "message-header-",
   "message-author-",
   "message-content-",
   "chat-row-",
];

/// How many elements lie between the caption of a button and the bar over a
/// message. It differs from one Discord version to the next, see
/// [`is_message_bar`].
const BAR_DEPTHS: std::ops::RangeInclusive<u8> = 1..=3;

/// The bar over a message.
pub fn quick_mention_targets() -> Vec<UiTarget> {
   BAR_DEPTHS
      .map(|depth| {
         UiTarget::ParentOf(ParentTarget {
            child: UiLeafTarget::IdOrAutomation("bar-text-{}-{}".to_owned()),
            depth,
         })
      })
      .collect()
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

fn parse_prefixed_u64(s: &str, prefix: &str) -> Option<u64> {
   let head = s.strip_prefix(prefix)?.split(['-', '.']).next()?;
   if head.is_empty() || !head.bytes().all(|b| b.is_ascii_digit()) {
      return None;
   }
   head.parse::<u64>().ok().filter(|&n| n != 0)
}

pub fn ancestor_message_id(ancestors: &[UiAncestorInfo]) -> Option<u64> {
   for anc in ancestors {
      for field in [anc.id_name.as_deref(), anc.automation_id.as_deref()]
         .into_iter()
         .flatten()
      {
         for prefix in MESSAGE_PREFIXES {
            if let Some(id) = parse_prefixed_u64(field, prefix) {
               return Some(id);
            }
         }
      }
      if anc.id_name.as_deref() == Some("msg") {
         if let Some(id) = anc.id_number.filter(|&n| n != 0) {
            return Some(id);
         }
      }
   }
   None
}

/// The channel of `message_id`, Discord writes it into the name of the row,
/// `chat-messages-<channel>-<message>`.
pub fn ancestor_channel_id(ancestors: &[UiAncestorInfo], message_id: u64) -> Option<u64> {
   let message = message_id.to_string();
   ancestors.iter().find_map(|anc| {
      let (channel, row) = anc
         .automation_id
         .as_deref()?
         .strip_prefix("chat-messages-")?
         .split_once('-')?;
      parse_snowflake(Some(channel)).filter(|_| row == message)
   })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct CachedMessageAuthor {
   message_id: u64,
   channel_id: u64,
   author_id:  u64,
}

#[derive(Default, Deserialize)]
struct AuthorField {
   #[serde(default, deserialize_with = "phencord_sdk::deserialize_opt_id")]
   id: Option<String>,
}

#[derive(Default, Deserialize)]
struct IncomingMessagePayload {
   #[serde(default, deserialize_with = "phencord_sdk::deserialize_opt_id")]
   id:         Option<String>,
   #[serde(default, deserialize_with = "phencord_sdk::deserialize_opt_id")]
   channel_id: Option<String>,
   #[serde(default)]
   author:     Option<AuthorField>,
}

fn is_valid_snowflake(id: &str) -> bool {
   (17..=22).contains(&id.len())
      && id.bytes().all(|b| b.is_ascii_digit())
      && id.parse::<u64>().is_ok_and(|n| n > 0)
}

fn parse_snowflake(opt: Option<&str>) -> Option<u64> {
   let s = opt?;
   if !is_valid_snowflake(s) {
      return None;
   }
   s.parse::<u64>().ok().filter(|&n| n > 0)
}

pub fn quick_mention_button_element(msg_id: u64, channel_id: u64) -> UiElement {
   UiElement::Leaf(UiLeafElement::IconButton(UiIconButtonSpec {
      action_id:    QUICK_MENTION_ACTION_ID.to_owned(),
      icon_name:    "At".to_owned(),
      tooltip:      Some("Mention".to_owned()),
      target_id:    Some(msg_id.to_string()),
      payload_json: Some(channel_id.to_string()),
      color:        Some(UiColor::SemanticToken("muted".to_owned())),
      active:       false,
   }))
}

#[phencord_sdk::plugin_v2(
    id = "quickMention",
    name = "QuickMention",
    description = "Adds a button to messages that inserts a mention of the author into your text",
    authors = ["aerosstube"],
    tags = ["Chat", "Shortcuts"],
    default_enabled = false,
    requires_restart = false,
    needs = [IncomingMessage, UiSurface],
    needs_v2 = [UiTapLayout, ComposerWrite, DiscordRestRead],
    hooks = [IncomingMessage, UiLayout, UiAction, AsyncCallbacks],
)]
#[derive(Debug, Default)]
pub struct QuickMention {
   enabled: bool,
   cache:   VecDeque<CachedMessageAuthor>,
   /// Requests for messages that came before the plugin was on.
   pending: VecDeque<u64>,
}

impl QuickMention {
   pub fn lookup_message_author(&self, message_id: u64) -> Option<(u64, u64)> {
      if message_id == 0 {
         return None;
      }
      self
         .cache
         .iter()
         .rev()
         .find(|e| e.message_id == message_id)
         .map(|e| (e.channel_id, e.author_id))
   }

   pub fn apply_enable(&mut self, cx: &mut CxV2<'_, NoSettings>) -> Result<(), PluginError> {
      self.enabled = true;
      cx.ui_tap().set_ui_targets(&quick_mention_targets())?;
      Ok(())
   }

   pub fn apply_disable(&mut self, cx: &mut CxV2<'_, NoSettings>) {
      self.enabled = false;
      self.cache.clear();
      for req_id in self.pending.drain(..) {
         let _ = cx.rest().cancel_request(req_id);
      }
      let _ = cx.ui_tap().set_ui_targets(&[]);
   }

   fn cache_author(&mut self, message_id: u64, channel_id: u64, author_id: u64) {
      if let Some(pos) = self.cache.iter().position(|e| e.message_id == message_id) {
         self.cache.remove(pos);
      }
      while self.cache.len() >= MAX_QUICK_MENTION_CACHE {
         self.cache.pop_front();
      }
      self.cache.push_back(CachedMessageAuthor {
         message_id,
         channel_id,
         author_id,
      });
   }

   pub fn handle_ui_action(&mut self, cx: &mut CxV2<'_, NoSettings>, action: &UiActionEvent) {
      if !self.enabled || action.action_id != QUICK_MENTION_ACTION_ID {
         return;
      }
      let Some(msg_id) = parse_snowflake(action.target_id.as_deref()) else {
         return;
      };
      if let Some((channel_id, author_id)) = self.lookup_message_author(msg_id) {
         mention(cx, channel_id, author_id);
         return;
      }
      let Some(channel_id) = parse_snowflake(action.payload_json.as_deref()) else {
         return;
      };
      if self.pending.len() >= MAX_PENDING_AUTHORS {
         return;
      }
      let route = RestRoute::GetMessage(GetMessageRoute {
         channel_id: channel_id.to_string(),
         message_id: msg_id.to_string(),
      });
      if let Ok(req_id) = cx.rest().rest_send(&route) {
         self.pending.push_back(req_id);
      }
   }

   /// Keeps the author of a message, gives its channel and author.
   fn note_message(&mut self, payload_json: &str) -> Option<(u64, u64)> {
      let msg = serde_json::from_str::<IncomingMessagePayload>(payload_json).ok()?;
      let message_id = parse_snowflake(msg.id.as_deref())?;
      let channel_id = parse_snowflake(msg.channel_id.as_deref())?;
      let author_id = parse_snowflake(msg.author.as_ref().and_then(|a| a.id.as_deref()))?;
      self.cache_author(message_id, channel_id, author_id);
      Some((channel_id, author_id))
   }
}

fn mention(cx: &mut CxV2<'_, NoSettings>, channel_id: u64, author_id: u64) {
   let channel = channel_id.to_string();
   let author = author_id.to_string();
   if is_valid_snowflake(&channel) && is_valid_snowflake(&author) {
      let _ = cx.composer().composer_mention(&channel, &author);
   }
}

impl Plugin for QuickMention {
   type Settings = NoSettings;

   fn manifest() -> PluginManifest {
      QuickMention::manifest()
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
         self.note_message(payload_json);
      }
      Verdict::Pass
   }
}

impl PluginV2 for QuickMention {
   fn manifest_v2() -> PluginManifestV2 {
      QuickMention::manifest_v2()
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

   fn on_rest_response(
      &mut self,
      cx: &mut CxV2<'_, Self::Settings>,
      req_id: u64,
      res: Result<&RestResponse, HostError>,
   ) {
      let Some(at) = self.pending.iter().position(|&id| id == req_id) else {
         return;
      };
      self.pending.remove(at);
      let found = res
         .ok()
         .filter(|resp| (200..300).contains(&resp.status_code))
         .and_then(|resp| self.note_message(&resp.body_json));
      if let Some((channel_id, author_id)) = found {
         mention(cx, channel_id, author_id);
      }
   }

   fn on_ui(&mut self, _cx: &mut CxV2<'_, Self::Settings>, node: &UiNodeSnapshot) -> Vec<UiOp> {
      if !self.enabled || !is_message_bar(node) {
         return Vec::new();
      }
      let Some(msg_id) = ancestor_message_id(&node.ancestors) else {
         return Vec::new();
      };
      let known = self
         .lookup_message_author(msg_id)
         .map(|(channel, _)| channel);
      let Some(channel_id) = known.or_else(|| ancestor_channel_id(&node.ancestors, msg_id)) else {
         return Vec::new();
      };
      vec![UiOp::InsertElement(UiInsert {
         index:   node.child_count.saturating_sub(1),
         element: quick_mention_button_element(msg_id, channel_id),
      })]
   }
}

#[cfg(test)] mod tests;
