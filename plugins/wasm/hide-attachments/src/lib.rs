//! WASM `@0.2.0` port of `HideMedia` (`hideAttachments`).

#![cfg_attr(not(target_arch = "wasm32"), forbid(unsafe_code))]
#![deny(unsafe_code)]

use std::collections::{
   BTreeSet,
   HashSet,
   VecDeque,
};

use phencord_sdk::{
   Cx,
   CxV2,
   NoSettings,
   ParentTarget,
   Plugin,
   PluginError,
   PluginManifest,
   PluginManifestV2,
   PluginV2,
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
};
use serde::Deserialize;

pub const MAX_HIDDEN: usize = 2048;
pub const MAX_WITH_MEDIA: usize = 4096;
pub const STORE_KEY: &str = "hidden_ids";
pub const ACTION_TOGGLE_HIDE: &str = "toggle_hide_media";

/// How many elements lie between the caption of a button and the bar over a
/// message. It differs from one Discord version to the next, see
/// [`is_message_bar`].
const BAR_DEPTHS: std::ops::RangeInclusive<u8> = 1..=3;

const MESSAGE_PREFIXES: &[&str] = &[
   "message-row-",
   "message-header-",
   "message-author-",
   "message-content-",
   "chat-row-",
];

const NAMED_MEDIA: usize = 2;

/// Media that Discord gives a name of its own, hidden as it is.
fn named_media() -> [UiLeafTarget; NAMED_MEDIA] {
   [
      // Pictures and videos, all of one message together.
      UiLeafTarget::AutomationPrefix(
         "MessageMediaMosaic.module__visualMediaItemContainer".to_owned(),
      ),
      UiLeafTarget::IdPrefix("embed-article-".to_owned()),
   ]
}

/// What lies inside media without a name, and how deep. The part of the
/// message around it is hidden, see [`is_message_part`].
const INSIDE_MEDIA: [(&str, u8); 7] = [
   // A file with a card, and one with a preview of its text.
   ("chat-row-", 4),
   ("chat-row-", 2),
   ("voice-message-cover", 2),
   // A sound file and a sticker.
   ("{}-{}", 3),
   ("{}-{}", 1),
   // A GIF and a picture behind a link.
   ("{}-tile", 2),
   ("{}-img", 4),
];

pub fn hide_attachments_targets() -> Vec<UiTarget> {
   let inside = INSIDE_MEDIA.map(|(name, depth)| {
      UiTarget::ParentOf(ParentTarget {
         child: if name.ends_with('-') {
            UiLeafTarget::IdPrefix(name.to_owned())
         } else {
            UiLeafTarget::Id(name.to_owned())
         },
         depth,
      })
   });
   let bar = BAR_DEPTHS.map(|depth| {
      UiTarget::ParentOf(ParentTarget {
         child: UiLeafTarget::IdOrAutomation("bar-text-{}-{}".to_owned()),
         depth,
      })
   });
   named_media()
      .map(UiTarget::Leaf)
      .into_iter()
      .chain(inside)
      .chain(bar)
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

/// Whether `node` is one of the parts that Discord stacks in a message. The
/// line with the name has a label and the text has a name, the media have
/// neither.
pub fn is_message_part(node: &UiNodeSnapshot) -> bool {
   node.label.is_none()
      && node.id_name.as_deref().is_none_or(|name| name == "el")
      && node
         .ancestors
         .get(1)
         .and_then(|a| a.id_name.as_deref())
         .is_some_and(|name| name.starts_with("chat-visit-"))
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

pub fn insert_bounded(ids: &mut BTreeSet<u64>, id: u64) {
   ids.insert(id);
   while ids.len() > MAX_HIDDEN {
      ids.pop_first();
   }
}

#[derive(Deserialize)]
#[serde(untagged)]
enum StoreFormat {
   Array(Vec<serde_json::Value>),
   Object {
      #[serde(default)]
      hidden_ids: Vec<serde_json::Value>,
   },
}

/// Parses hidden message IDs from either a JSON array or `{ "hidden_ids": [...]
/// }`. Ignores non-string entries and legacy `revealed_ids`.
pub fn parse_store(raw: &str) -> BTreeSet<u64> {
   let mut ids = BTreeSet::new();
   let Ok(parsed) = serde_json::from_str::<StoreFormat>(raw) else {
      return ids;
   };
   let entries = match parsed {
      StoreFormat::Array(list) => list,
      StoreFormat::Object { hidden_ids } => hidden_ids,
   };
   for v in entries {
      if let Some(id) = v
         .as_str()
         .and_then(|s| s.parse::<u64>().ok())
         .filter(|&n| n != 0)
      {
         insert_bounded(&mut ids, id);
      }
   }
   ids
}

pub fn serialize_store(ids: &BTreeSet<u64>) -> String {
   let list: Vec<String> = ids.iter().map(u64::to_string).collect();
   serde_json::to_string(&list).unwrap_or_else(|_| "[]".to_owned())
}

/// Hover-bar button for `msg`; `None` when there is nothing to hide or show.
pub fn bar_button(msg: u64, hidden: bool, has_media: bool) -> Option<UiElement> {
   if !hidden && !has_media {
      return None;
   }
   let (icon_name, tooltip) = if hidden {
      ("Eye", "Show Media")
   } else {
      ("EyeSlash", "Hide Media")
   };
   Some(UiElement::Leaf(UiLeafElement::IconButton(
      UiIconButtonSpec {
         action_id:    ACTION_TOGGLE_HIDE.to_owned(),
         icon_name:    icon_name.to_owned(),
         tooltip:      Some(tooltip.to_owned()),
         target_id:    Some(msg.to_string()),
         payload_json: None,
         color:        Some(UiColor::SemanticToken("muted".to_owned())),
         active:       hidden,
      },
   )))
}

#[phencord_sdk::plugin_v2(
    id = "hideAttachments",
    name = "HideMedia",
    description = "Adds a button that hides the pictures, files, stickers and embeds of one message",
    authors = ["aerosstube"],
    tags = ["Chat", "Appearance"],
    default_enabled = false,
    requires_restart = false,
    needs = [LocalStore, UiSurface],
    needs_v2 = [UiTapLayout],
    hooks = [UiLayout, UiAction],
)]
#[derive(Debug, Default)]
pub struct HideAttachments {
   enabled:          bool,
   hydrated:         bool,
   hidden_ids:       BTreeSet<u64>,
   with_media:       HashSet<u64>,
   with_media_order: VecDeque<u64>,
}

impl HideAttachments {
   pub fn is_hidden(&self, msg: u64) -> bool {
      self.hidden_ids.contains(&msg)
   }

   pub fn has_media(&self, msg: u64) -> bool {
      self.with_media.contains(&msg)
   }

   pub fn toggle_id(&mut self, msg: u64) -> String {
      if !self.hidden_ids.remove(&msg) {
         insert_bounded(&mut self.hidden_ids, msg);
      }
      serialize_store(&self.hidden_ids)
   }

   fn hydrate_from_store(&mut self, store_get: impl FnOnce(&str) -> Option<String>) {
      if self.hydrated {
         return;
      }
      if let Some(raw) = store_get(STORE_KEY) {
         self.hidden_ids = parse_store(&raw);
      }
      self.hydrated = true;
   }

   fn note_media(&mut self, msg: u64) {
      if self.with_media.insert(msg) {
         self.with_media_order.push_back(msg);
         if self.with_media_order.len() > MAX_WITH_MEDIA {
            if let Some(old) = self.with_media_order.pop_front() {
               self.with_media.remove(&old);
            }
         }
      }
   }

   pub fn apply_enable(&mut self, cx: &mut CxV2<'_, NoSettings>) -> Result<(), PluginError> {
      self.enabled = true;
      self.hydrate_from_store(|k| cx.store().get(k).ok().flatten());
      cx.ui_tap().set_ui_targets(&hide_attachments_targets())?;
      Ok(())
   }

   pub fn apply_disable(&mut self, cx: &mut CxV2<'_, NoSettings>) {
      self.enabled = false;
      self.hidden_ids.clear();
      self.hydrated = false;
      self.with_media.clear();
      self.with_media_order.clear();
      let _ = cx.ui_tap().set_ui_targets(&[]);
   }
}

impl Plugin for HideAttachments {
   type Settings = NoSettings;

   fn manifest() -> PluginManifest {
      HideAttachments::manifest()
   }

   fn enable(&mut self, _cx: &mut Cx<'_, Self::Settings>) -> Result<(), PluginError> {
      Ok(())
   }

   fn on_ui_action(&mut self, cx: &mut Cx<'_, Self::Settings>, action: &UiActionEvent) {
      if !self.enabled || action.action_id != ACTION_TOGGLE_HIDE {
         return;
      }
      let Some(msg) = action
         .target_id
         .as_deref()
         .and_then(|s| s.parse::<u64>().ok())
         .filter(|&n| n != 0)
      else {
         return;
      };
      self.hydrate_from_store(|k| cx.store().get(k).ok().flatten());
      let serialized = self.toggle_id(msg);
      let _ = cx.store().set(STORE_KEY, &serialized);
      let _ = cx.ui().request_refresh();
   }
}

impl PluginV2 for HideAttachments {
   fn manifest_v2() -> PluginManifestV2 {
      HideAttachments::manifest_v2()
   }

   fn enable_v2(&mut self, cx: &mut CxV2<'_, Self::Settings>) -> Result<(), PluginError> {
      self.apply_enable(cx)
   }

   fn disable_v2(&mut self, cx: &mut CxV2<'_, Self::Settings>) {
      self.apply_disable(cx);
   }

   fn on_ui(&mut self, _cx: &mut CxV2<'_, Self::Settings>, node: &UiNodeSnapshot) -> Vec<UiOp> {
      if !self.enabled {
         return Vec::new();
      }
      let Some(msg) = ancestor_message_id(&node.ancestors) else {
         return Vec::new();
      };
      let target = usize::from(node.matched_target_idx);
      if target >= NAMED_MEDIA + INSIDE_MEDIA.len() {
         if !is_message_bar(node) {
            return Vec::new();
         }
         return bar_button(msg, self.is_hidden(msg), self.has_media(msg))
            .map(|element| {
               vec![UiOp::InsertElement(UiInsert {
                  index: node.child_count.saturating_sub(1),
                  element,
               })]
            })
            .unwrap_or_default();
      }
      if target >= NAMED_MEDIA && !is_message_part(node) {
         return Vec::new();
      }
      self.note_media(msg);
      if self.is_hidden(msg) {
         vec![UiOp::Hide]
      } else {
         Vec::new()
      }
   }
}

#[cfg(test)] mod tests;
