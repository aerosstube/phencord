//! WASM `@0.2.0` port of `Translate` (`translate`).

#![cfg_attr(not(target_arch = "wasm32"), forbid(unsafe_code))]
#![deny(unsafe_code)]

pub mod api;
pub mod jobs;
pub mod parse;
pub mod settings;
pub mod view;

use std::collections::BTreeMap;

use api::{
   TranslateService,
   parse_translate_response,
};
use jobs::{
   JobKind,
   Jobs,
};
use parse::{
   MAX_MSG_CACHE,
   MAX_TRANSLATION_CACHE,
   ancestor_message_id,
   is_snowflake,
   parse_message_payload,
};
use phencord_sdk::{
   BoundedCache,
   Cx,
   CxV2,
   DynamicMenuItem,
   GetMessageRoute,
   HostError,
   HttpResponseEvent,
   MenuKind,
   MenuTarget,
   Plugin,
   PluginError,
   PluginManifest,
   PluginManifestV2,
   PluginV2,
   RestResponse,
   RestRoute,
   ToastKind,
   UiActionEvent,
   UiNodeSnapshot,
   UiOp,
   Verdict,
};
pub use settings::TranslateSettings;
use view::{
   CHAT_BAR_ACTION,
   CachedTranslation,
   DISMISS_ACTION,
   TARGET_MESSAGE_BOX,
   TARGET_MESSAGE_TEXT,
   chat_bar_button,
   translate_ui_targets,
   translation,
   waiting,
};

const MAX_PENDING_COMPOSER: usize = 8;
const MAX_PENDING_REST: usize = 8;
const MAX_DRAFT_CACHE_KEY_BYTES: usize = 256;
const MENU_TRANSLATE_ID: &str = "translate.msg";
const MENU_DISMISS_ID: &str = "translate.dismiss";
/// Phencord lets a plugin ask the internet once in six seconds after a few
/// quick requests.
const RETRY_MS: u64 = 6_000;

/// Why the text in the message box was asked for.
#[derive(Clone, Debug)]
enum ComposerRead {
   Translate,
   /// Puts `translated` in if the box still says `draft`.
   Replace {
      draft:      String,
      translated: String,
   },
}

#[phencord_sdk::plugin_v2(
    id = "translate",
    name = "Translate",
    description = "Shows a translation below a message when you right-click it and choose Translate, and turns your draft into another language with a button in the message box",
    authors = ["aerosstube"],
    tags = ["Chat", "Utility"],
    default_enabled = false,
    requires_restart = false,
    needs = [OutgoingMessage, IncomingMessage, Notifications, UiSurface],
    needs_v2 = [HttpFetch, ContextMenus, UiTapLayout, ComposerRead, ComposerWrite, DiscordRestRead, Timers],
    hooks = [OutgoingMessage, IncomingMessage, UiLayout, UiAction, MenuContributor, AsyncCallbacks, HttpResponse, TimerCallback],
)]
#[derive(Debug)]
pub struct Translate {
   enabled:          bool,
   msg_texts:        BoundedCache<String>,
   translations:     BoundedCache<CachedTranslation>,
   draft_cache:      BoundedCache<String>,
   jobs:             Jobs,
   pending_composer: BTreeMap<u64, ComposerRead>,
   /// Messages from before the plugin was turned on, asked for by their IDs.
   pending_rest:     BTreeMap<u64, String>,
}

impl Default for Translate {
   fn default() -> Self {
      Self {
         enabled:          false,
         msg_texts:        BoundedCache::new(MAX_MSG_CACHE),
         translations:     BoundedCache::new(MAX_TRANSLATION_CACHE),
         draft_cache:      BoundedCache::new(MAX_TRANSLATION_CACHE),
         jobs:             Jobs::default(),
         pending_composer: BTreeMap::new(),
         pending_rest:     BTreeMap::new(),
      }
   }
}

impl Translate {
   pub fn cached_translation(&self, msg_id: &str) -> Option<&str> {
      self.translations.get(msg_id).map(|c| c.text.as_str())
   }

   fn warn(cx: &mut CxV2<'_, TranslateSettings>, words: &str) {
      let _ = cx.system().show_typed_toast(words, ToastKind::Warning);
   }

   fn translate(&mut self, cx: &mut CxV2<'_, TranslateSettings>, kind: JobKind, text: &str) {
      let settings = cx.settings().clone();
      let (src, dst) = match kind {
         JobKind::Message(_) => (&settings.received_input, &settings.received_output),
         JobKind::Draft(_) => (&settings.sent_input, &settings.sent_output),
      };
      match self.jobs.add(&settings, kind, text, src, dst) {
         Ok(()) => self.ask(cx),
         Err(why) => Self::warn(cx, why),
      }
      let _ = cx.ui().request_refresh();
   }

   /// Sends the next request.
   fn ask(&mut self, cx: &mut CxV2<'_, TranslateSettings>) {
      let settings = cx.settings().clone();
      while let Some(request) = self.jobs.next_request(&settings) {
         let why = match request.map(|request| cx.http().http_fetch(&request)) {
            Ok(Ok(id)) => {
               self.jobs.request = Some(id);
               return;
            },
            Ok(Err(HostError::LimitExceeded)) => {
               self.jobs.timer = cx.system().set_timer(RETRY_MS, false).ok();
               if self.jobs.timer.is_some() {
                  return;
               }
               "Too many translations at once. Try again in a moment."
            },
            Ok(Err(_)) => "The text could not be translated",
            Err(why) => why,
         };
         self.jobs.drop_first();
         Self::warn(cx, why);
      }
   }

   fn translate_message(
      &mut self,
      cx: &mut CxV2<'_, TranslateSettings>,
      msg_id: &str,
      channel: Option<&str>,
   ) {
      if let Some(text) = self.msg_texts.get(msg_id).cloned() {
         self.translate(cx, JobKind::Message(msg_id.to_owned()), &text);
         return;
      }
      let Some(channel) = channel.filter(|_| self.pending_rest.len() < MAX_PENDING_REST) else {
         return;
      };
      let route = RestRoute::GetMessage(GetMessageRoute {
         channel_id: channel.to_owned(),
         message_id: msg_id.to_owned(),
      });
      match cx.rest().rest_send(&route) {
         Ok(req_id) => {
            self.pending_rest.insert(req_id, msg_id.to_owned());
            let _ = cx.ui().request_refresh();
         },
         Err(_) => Self::warn(cx, "The message could not be read. Try again in a moment."),
      }
   }

   fn is_waiting(&self, msg_id: &str) -> bool {
      self.jobs.has_message(msg_id) || self.pending_rest.values().any(|id| id == msg_id)
   }

   fn draft_cache_key_for(
      service: TranslateService,
      src: &str,
      dst: &str,
      text: &str,
   ) -> Option<String> {
      let trimmed = text.trim();
      if trimmed.is_empty() || trimmed.len() > MAX_DRAFT_CACHE_KEY_BYTES {
         return None;
      }
      Some(format!(
         "{}:{}:{}:{}",
         service.as_str(),
         src.trim(),
         dst.trim(),
         trimmed
      ))
   }

   fn draft_cache_key(settings: &TranslateSettings, text: &str) -> Option<String> {
      Self::draft_cache_key_for(
         TranslateService::from_setting(&settings.service),
         &settings.sent_input,
         &settings.sent_output,
         text,
      )
   }
}

impl Plugin for Translate {
   type Settings = TranslateSettings;

   fn manifest() -> PluginManifest {
      Translate::manifest()
   }

   fn enable(&mut self, _cx: &mut Cx<'_, Self::Settings>) -> Result<(), PluginError> {
      Ok(())
   }

   fn disable(&mut self, _cx: &mut Cx<'_, Self::Settings>) {
      self.enabled = false;
   }
}

impl PluginV2 for Translate {
   fn manifest_v2() -> PluginManifestV2 {
      Translate::manifest_v2()
   }

   fn enable_v2(&mut self, cx: &mut CxV2<'_, Self::Settings>) -> Result<(), PluginError> {
      self.enabled = true;
      cx.ui_tap()
         .register_menu_contributor(&[MenuKind::Message])?;
      cx.ui_tap().set_ui_targets(&translate_ui_targets())?;
      Ok(())
   }

   fn disable_v2(&mut self, cx: &mut CxV2<'_, Self::Settings>) {
      self.enabled = false;
      let jobs = std::mem::take(&mut self.jobs);
      if let Some(id) = jobs.request {
         let _ = cx.http().cancel_http(id);
      }
      if let Some(id) = jobs.timer {
         let _ = cx.system().cancel_timer(id);
      }
      for id in std::mem::take(&mut self.pending_rest).into_keys() {
         let _ = cx.rest().cancel_request(id);
      }
      self.pending_composer.clear();
      self.msg_texts.clear();
      self.translations.clear();
      self.draft_cache.clear();
      let _ = cx.ui_tap().unregister_menu_contributors();
      let _ = cx.ui_tap().set_ui_targets(&[]);
   }

   fn on_incoming_message_v2(
      &mut self,
      _cx: &mut CxV2<'_, Self::Settings>,
      payload_json: &str,
   ) -> Verdict {
      if !self.enabled {
         return Verdict::Pass;
      }
      if let Some(msg) = parse_message_payload(payload_json) {
         if let Some(id) = msg.id.filter(|s| is_snowflake(s)) {
            if !msg.content.trim().is_empty() {
               // An edited message needs a new translation.
               if self
                  .msg_texts
                  .get(&id)
                  .is_some_and(|old| *old != msg.content)
               {
                  self.translations.remove(&id);
               }
               self.msg_texts.insert(id, msg.content);
            }
         }
      }
      Verdict::Pass
   }

   fn on_outgoing_message_v2(
      &mut self,
      cx: &mut CxV2<'_, Self::Settings>,
      payload_json: &str,
   ) -> Verdict {
      if !self.enabled {
         return Verdict::Pass;
      }
      let settings = cx.settings().clone();
      if !settings.auto_translate {
         return Verdict::Pass;
      }
      let Some(msg) = parse_message_payload(payload_json) else {
         return Verdict::Pass;
      };
      let Some(cache_key) = Self::draft_cache_key(&settings, &msg.content) else {
         return Verdict::Pass;
      };
      let Some(translated) = self.draft_cache.get(&cache_key).cloned() else {
         return Verdict::Pass;
      };
      if translated == msg.content {
         return Verdict::Pass;
      }
      let Ok(mut val) = serde_json::from_str::<serde_json::Value>(payload_json) else {
         return Verdict::Pass;
      };
      let Some(obj) = val.as_object_mut() else {
         return Verdict::Pass;
      };
      obj.insert("content".to_owned(), serde_json::Value::String(translated));
      serde_json::to_string(&val).map_or(Verdict::Pass, Verdict::Modified)
   }

   fn build_menu_items(
      &mut self,
      _cx: &mut CxV2<'_, Self::Settings>,
      target: &MenuTarget,
   ) -> Vec<DynamicMenuItem> {
      if !self.enabled || target.kind != MenuKind::Message {
         return Vec::new();
      }
      let Some(msg_id) = target.message_id.as_deref().filter(|id| is_snowflake(id)) else {
         return Vec::new();
      };
      if self.translations.contains_key(msg_id) {
         return vec![DynamicMenuItem {
            item_id:  MENU_DISMISS_ID.to_owned(),
            label:    "Dismiss Translation".to_owned(),
            sublabel: None,
            danger:   false,
            disabled: false,
         }];
      }
      if self.is_waiting(msg_id) {
         return Vec::new();
      }
      vec![DynamicMenuItem {
         item_id:  MENU_TRANSLATE_ID.to_owned(),
         label:    "Translate".to_owned(),
         sublabel: None,
         danger:   false,
         disabled: false,
      }]
   }

   fn on_menu_click(
      &mut self,
      cx: &mut CxV2<'_, Self::Settings>,
      item_id: &str,
      target: &MenuTarget,
   ) {
      if !self.enabled || target.kind != MenuKind::Message {
         return;
      }
      let Some(msg_id) = target.message_id.as_deref().filter(|id| is_snowflake(id)) else {
         return;
      };
      match item_id {
         MENU_DISMISS_ID => {
            self.translations.remove(msg_id);
            let _ = cx.ui().request_refresh();
         },
         MENU_TRANSLATE_ID => {
            self.translate_message(cx, msg_id, target.channel_id.as_deref());
         },
         _ => {},
      }
   }

   fn on_ui(&mut self, cx: &mut CxV2<'_, Self::Settings>, node: &UiNodeSnapshot) -> Vec<UiOp> {
      if !self.enabled {
         return Vec::new();
      }
      match node.matched_target_idx {
         // Where one may not write, Discord leaves the row empty.
         TARGET_MESSAGE_BOX if node.child_count > 0 => vec![chat_bar_button(cx.settings())],
         TARGET_MESSAGE_TEXT => {
            let Some(id) = ancestor_message_id(&node.ancestors) else {
               return Vec::new();
            };
            match self.translations.get(&id) {
               Some(cached) => translation(cached, id, node.child_count),
               None if self.is_waiting(&id) => vec![waiting(node.child_count)],
               None => Vec::new(),
            }
         },
         _ => Vec::new(),
      }
   }

   fn on_ui_action_v2(&mut self, cx: &mut CxV2<'_, Self::Settings>, action: &UiActionEvent) {
      if !self.enabled {
         return;
      }
      match action.action_id.as_str() {
         CHAT_BAR_ACTION => {
            if self.pending_composer.len() < MAX_PENDING_COMPOSER {
               if let Ok(req_id) = cx.composer().request_composer_text() {
                  self
                     .pending_composer
                     .insert(req_id, ComposerRead::Translate);
               }
            }
         },
         DISMISS_ACTION => {
            if let Some(msg_id) = action.target_id.as_deref() {
               self.translations.remove(msg_id);
               let _ = cx.ui().request_refresh();
            }
         },
         _ => {},
      }
   }

   fn on_composer_text(
      &mut self,
      cx: &mut CxV2<'_, Self::Settings>,
      req_id: u64,
      text: Option<&str>,
   ) {
      let Some(why) = self.pending_composer.remove(&req_id) else {
         return;
      };
      if !self.enabled {
         return;
      }
      let now = text.unwrap_or_default().trim();
      match why {
         ComposerRead::Translate if now.is_empty() => {
            Self::warn(cx, "Type a message first, then translate it");
         },
         ComposerRead::Translate => {
            let cached = Self::draft_cache_key(cx.settings(), now)
               .and_then(|key| self.draft_cache.get(&key).cloned());
            match cached {
               Some(translated) => {
                  let _ = cx.composer().composer_replace(&translated);
               },
               None => self.translate(cx, JobKind::Draft(now.to_owned()), now),
            }
         },
         ComposerRead::Replace { draft, translated } if draft == now => {
            let replaced = cx.composer().composer_replace(&translated).is_ok();
            if replaced && cx.settings().show_auto_translate_tooltip {
               let _ = cx
                  .system()
                  .show_typed_toast("Your message has been translated", ToastKind::Success);
            }
         },
         ComposerRead::Replace { .. } => {
            Self::warn(cx, "Your message has changed, so it stays as it is");
         },
      }
   }

   fn on_rest_response(
      &mut self,
      cx: &mut CxV2<'_, Self::Settings>,
      req_id: u64,
      res: Result<&RestResponse, HostError>,
   ) {
      let Some(msg_id) = self.pending_rest.remove(&req_id) else {
         return;
      };
      let found = res
         .ok()
         .filter(|r| (200..300).contains(&r.status_code))
         .and_then(|r| parse_message_payload(&r.body_json));
      match found {
         Some(message) if message.content.trim().is_empty() => {
            Self::warn(cx, "This message has no text")
         },
         Some(message) => {
            self.translate(cx, JobKind::Message(msg_id.clone()), &message.content);
            self.msg_texts.insert(msg_id, message.content);
         },
         None => Self::warn(cx, "The message could not be read. Try again in a moment."),
      }
      let _ = cx.ui().request_refresh();
   }

   fn on_timer(&mut self, cx: &mut CxV2<'_, Self::Settings>, timer_id: u64, _now_ms: u64) {
      if self.jobs.timer == Some(timer_id) {
         self.jobs.timer = None;
         self.ask(cx);
      }
   }

   fn on_http_response(&mut self, cx: &mut CxV2<'_, Self::Settings>, ev: &HttpResponseEvent) {
      if self.jobs.request != Some(ev.req_id) {
         return;
      }
      self.jobs.request = None;
      let Some(service) = self.jobs.service() else {
         return;
      };
      let parsed = (ev.error.is_none() && (200..300).contains(&ev.status))
         .then(|| parse_translate_response(service, &ev.body))
         .flatten();
      let Some(parsed) = parsed else {
         self.jobs.drop_first();
         let name = service.display_name();
         let words = match ev.status {
            429 => format!("{name} gets too many requests. Try again in a minute."),
            401 | 403 => format!("{name} does not accept your key"),
            _ => format!("{name} did not answer. Try again in a moment."),
         };
         let _ = cx.system().show_typed_toast(&words, ToastKind::Failure);
         self.ask(cx);
         let _ = cx.ui().request_refresh();
         return;
      };
      if let Some(job) = self.jobs.answer(parsed) {
         let kind = job.kind.clone();
         let src = job.src.clone();
         let dst = job.dst.clone();
         let result = job.result();
         match kind {
            JobKind::Message(msg_id) => {
               self.translations.insert(msg_id, CachedTranslation {
                  text: result.text,
                  detected_source: result.detected_source,
                  service,
               });
            },
            JobKind::Draft(draft) => {
               if let Some(key) = Self::draft_cache_key_for(service, &src, &dst, &draft) {
                  self.draft_cache.insert(key, result.text.clone());
               }
               // It may be another message by now.
               if let Ok(req_id) = cx.composer().request_composer_text() {
                  self.pending_composer.insert(req_id, ComposerRead::Replace {
                     draft,
                     translated: result.text,
                  });
               }
            },
         }
      }
      self.ask(cx);
      let _ = cx.ui().request_refresh();
   }
}

#[cfg(test)] mod tests;
