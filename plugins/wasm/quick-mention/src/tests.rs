//! Unit tests for `QuickMention` hover-bar button, mention dispatch, and
//! bounded cache.

#![forbid(unsafe_code)]

use phencord_sdk::{
   Cx,
   CxV2,
   GetMessageRoute,
   Grant,
   GrantV2,
   HostApi,
   HostApiV2,
   HostError,
   ImplementedHooks,
   Plugin,
   PluginV2,
   RestResponse,
   RestRoute,
   SettingReader,
   UiActionEvent,
   UiAncestorInfo,
   UiElement,
   UiInsert,
   UiLeafElement,
   UiNodeSnapshot,
   UiOp,
   UiTarget,
   Verdict,
   testing::MockHost,
};
use serde_json::json;

use crate::{
   MAX_QUICK_MENTION_CACHE,
   QUICK_MENTION_ACTION_ID,
   QuickMention,
   quick_mention_button_element,
};

struct TestHostV2 {
   inner:      MockHost,
   ui_targets: Vec<UiTarget>,
   mentions:   Vec<(String, String)>,
   asked:      Vec<RestRoute>,
   cancelled:  Vec<u64>,
}

impl TestHostV2 {
   fn new() -> Self {
      Self {
         inner:      MockHost::for_plugin::<QuickMention>(),
         ui_targets: Vec::new(),
         mentions:   Vec::new(),
         asked:      Vec::new(),
         cancelled:  Vec::new(),
      }
   }
}

impl SettingReader for TestHostV2 {
   fn get_bool(&self, k: &str) -> Option<bool> {
      self.inner.get_bool(k)
   }
   fn get_string(&self, k: &str) -> Option<String> {
      self.inner.get_string(k)
   }
   fn get_number(&self, k: &str) -> Option<f64> {
      self.inner.get_number(k)
   }
}

impl HostApi for TestHostV2 {
   fn log(&mut self, l: phencord_sdk::LogLevel, m: &str) {
      self.inner.log(l, m);
   }
   fn now_ms(&mut self) -> Result<u64, HostError> {
      self.inner.now_ms()
   }
   fn unix_ms(&mut self) -> Result<u64, HostError> {
      self.inner.unix_ms()
   }
   fn store_get(&mut self, k: &str) -> Result<Option<String>, HostError> {
      self.inner.store_get(k)
   }
   fn store_set(&mut self, k: &str, v: &str) -> Result<(), HostError> {
      self.inner.store_set(k, v)
   }
   fn store_remove(&mut self, k: &str) -> Result<(), HostError> {
      self.inner.store_remove(k)
   }
   fn store_clear(&mut self) -> Result<(), HostError> {
      self.inner.store_clear()
   }
   fn current_user_id(&mut self) -> Result<Option<String>, HostError> {
      self.inner.current_user_id()
   }
   fn is_own_account(&mut self, u: &str) -> Result<bool, HostError> {
      self.inner.is_own_account(u)
   }
   fn is_foreign_user(&mut self, u: &str) -> Result<bool, HostError> {
      self.inner.is_foreign_user(u)
   }
   fn active_channel_id(&mut self) -> Result<Option<String>, HostError> {
      self.inner.active_channel_id()
   }
   fn active_guild_id(&mut self) -> Result<Option<String>, HostError> {
      self.inner.active_guild_id()
   }
   fn emit_local_notice(&mut self, c: &str, b: &str) -> Result<(), HostError> {
      self.inner.emit_local_notice(c, b)
   }
   fn set_call_idle_policy(&mut self, d: bool, a: bool) -> Result<(), HostError> {
      self.inner.set_call_idle_policy(d, a)
   }
   fn set_notification_volume_scale(&mut self, s: Option<f32>) -> Result<(), HostError> {
      self.inner.set_notification_volume_scale(s)
   }
   fn set_volume_boost(&mut self, m: Option<f64>) -> Result<(), HostError> {
      self.inner.set_volume_boost(m)
   }
   fn os_double_click_ms(&mut self) -> Result<Option<u64>, HostError> {
      self.inner.os_double_click_ms()
   }
   fn request_streamer_mode(&mut self, e: bool) -> Result<(), HostError> {
      self.inner.request_streamer_mode(e)
   }
   fn narrator_speak(&mut self, u: &phencord_sdk::NarratorUtterance) -> Result<(), HostError> {
      self.inner.narrator_speak(u)
   }
   fn narrator_stop(&mut self) -> Result<(), HostError> {
      self.inner.narrator_stop()
   }
   fn show_toast(&mut self, t: &str, b: &str) -> Result<(), HostError> {
      self.inner.show_toast(t, b)
   }
   fn upsert_badge(&mut self, b: &phencord_sdk::UiBadge) -> Result<(), HostError> {
      self.inner.upsert_badge(b)
   }
   fn remove_badge(&mut self, id: &str) -> Result<(), HostError> {
      self.inner.remove_badge(id)
   }
   fn upsert_panel_item(&mut self, i: &phencord_sdk::UiPanelItem) -> Result<(), HostError> {
      self.inner.upsert_panel_item(i)
   }
   fn remove_panel_item(&mut self, id: &str) -> Result<(), HostError> {
      self.inner.remove_panel_item(id)
   }
   fn register_menu_item(&mut self, i: &phencord_sdk::UiMenuItem) -> Result<(), HostError> {
      self.inner.register_menu_item(i)
   }
   fn unregister_menu_item(&mut self, id: &str) -> Result<(), HostError> {
      self.inner.unregister_menu_item(id)
   }
   fn set_css(&mut self, css: &str) -> Result<(), HostError> {
      self.inner.set_css(css)
   }
   fn clear_css(&mut self) -> Result<(), HostError> {
      self.inner.clear_css()
   }
   fn set_semantic_tokens(&mut self, t: &[phencord_sdk::ThemeToken]) -> Result<(), HostError> {
      self.inner.set_semantic_tokens(t)
   }
   fn clear_semantic_tokens(&mut self) -> Result<(), HostError> {
      self.inner.clear_semantic_tokens()
   }
   fn request_refresh(&mut self) -> Result<(), HostError> {
      self.inner.request_refresh()
   }
}

impl HostApiV2 for TestHostV2 {
   fn set_ui_targets(&mut self, targets: &[UiTarget]) -> Result<(), HostError> {
      self.ui_targets = targets.to_vec();
      Ok(())
   }
   fn rest_send(&mut self, route: &RestRoute) -> Result<u64, HostError> {
      self.asked.push(route.clone());
      Ok(self.asked.len() as u64)
   }
   fn cancel_request(&mut self, req_id: u64) -> Result<(), HostError> {
      self.cancelled.push(req_id);
      Ok(())
   }
   fn composer_mention(&mut self, channel_id: &str, user_id: &str) -> Result<(), HostError> {
      self
         .mentions
         .push((channel_id.to_owned(), user_id.to_owned()));
      Ok(())
   }
}

/// What Discord 2.0.102043 draws over a message, seen in a live window. `at`
/// is `0` for the box around a button and `1` for the bar.
fn bar_node(message: u64, at: usize) -> UiNodeSnapshot {
   let el = |label: Option<&str>| {
      UiAncestorInfo {
         id_name:       Some("el".to_owned()),
         id_number:     Some(7),
         automation_id: None,
         label:         label.map(str::to_owned),
      }
   };
   let around = [
      el(None),
      el(Some("Message Actions")),
      el(None),
      UiAncestorInfo {
         id_name:       Some("msg".to_owned()),
         id_number:     Some(message),
         automation_id: Some(format!("chat-messages-130000000000000002-{message}")),
         label:         Some("Mia , hi , 7:06 PM".to_owned()),
      },
   ];
   UiNodeSnapshot {
      node_handle:        1,
      matched_target_idx: u16::try_from(at).unwrap(),
      id_name:            Some("el".to_owned()),
      id_number:          Some(8),
      automation_id:      None,
      label:              None,
      child_count:        [2, 8][at],
      background_rgba:    None,
      view_id:            None,
      nearest_id:         None,
      ancestors:          around[at..].to_vec(),
   }
}

#[test]
fn renders_hover_button_invokes_action_and_clears_cache_on_disable() {
   let m = <QuickMention as PluginV2>::manifest_v2();
   assert_eq!(m.base.abi_version, 2);
   assert_eq!(m.base.id, "quickMention");
   assert_eq!(m.base.needs, vec![Grant::IncomingMessage, Grant::UiSurface]);
   assert_eq!(m.needs_v2, vec![
      GrantV2::UiTapLayout,
      GrantV2::ComposerWrite,
      GrantV2::DiscordRestRead
   ]);
   assert_eq!(
      m.hooks,
      ImplementedHooks::INCOMING_MESSAGE
         | ImplementedHooks::UI_LAYOUT
         | ImplementedHooks::UI_ACTION
         | ImplementedHooks::ASYNC_CALLBACKS
   );

   let mut host = TestHostV2::new();
   let mut plugin = QuickMention::default();
   plugin.apply_enable(&mut CxV2::new(&mut host)).unwrap();
   assert_eq!(host.ui_targets.len(), 3);

   let incoming = json!({
       "id": "1582313115750498358",
       "channel_id": "130000000000000002",
       "author": { "id": "110000000000000002", "username": "alice" }
   })
   .to_string();
   assert_eq!(
      plugin.on_incoming_message(&mut Cx::new(&mut host), &incoming),
      Verdict::Pass
   );
   assert_eq!(
      plugin.lookup_message_author(1582313115750498358),
      Some((130000000000000002, 110000000000000002))
   );

   // The button comes before More, and only once.
   let node = bar_node(1582313115750498358, 1);
   let ops = plugin.on_ui(&mut CxV2::new(&mut host), &node);
   assert_eq!(ops, vec![UiOp::InsertElement(UiInsert {
      index:   7,
      element: quick_mention_button_element(1582313115750498358, 130000000000000002),
   })]);
   let button_box = bar_node(1582313115750498358, 0);
   assert!(
      plugin
         .on_ui(&mut CxV2::new(&mut host), &button_box)
         .is_empty()
   );

   // Clicking invokes composer_mention(channel_id, author_id).
   plugin.handle_ui_action(&mut CxV2::new(&mut host), &UiActionEvent {
      action_id:    QUICK_MENTION_ACTION_ID.to_owned(),
      target_id:    Some("1582313115750498358".to_owned()),
      payload_json: None,
   });
   assert_eq!(host.mentions, vec![(
      "130000000000000002".to_owned(),
      "110000000000000002".to_owned()
   )]);

   // Outgoing `/mention` stays untouched.
   let outgoing = json!({ "content": "/mention 110000000000000002 hi" }).to_string();
   assert_eq!(
      plugin.on_outgoing_message(&mut Cx::new(&mut host), &outgoing),
      Verdict::Pass
   );

   // Cache bounds enforced with valid 17..=22-digit snowflakes.
   for i in 1..=(MAX_QUICK_MENTION_CACHE as u64 + 5) {
      let msg = json!({
          "id": (140_000_000_000_000_000u64 + i).to_string(),
          "channel_id": "130000000000000002",
          "author": { "id": "110000000000000002" }
      })
      .to_string();
      plugin.on_incoming_message(&mut Cx::new(&mut host), &msg);
   }
   assert_eq!(plugin.lookup_message_author(140_000_000_000_000_001), None);
   assert_eq!(
      plugin.lookup_message_author(140_000_000_000_000_000 + MAX_QUICK_MENTION_CACHE as u64 + 5),
      Some((130_000_000_000_000_002, 110_000_000_000_000_002))
   );

   plugin.apply_disable(&mut CxV2::new(&mut host));
   assert_eq!(plugin.lookup_message_author(1582313115750498358), None);
   assert!(host.ui_targets.is_empty());
}

#[test]
fn rejects_non_snowflake_ids_before_caching_and_mentioning() {
   let mut host = TestHostV2::new();
   let mut plugin = QuickMention::default();
   plugin.apply_enable(&mut CxV2::new(&mut host)).unwrap();

   for (mid, cid, aid) in [
      ("10", "130000000000000002", "110000000000000002"),
      (
         "1234567890123456",
         "130000000000000002",
         "110000000000000002",
      ),
      (
         "00000000000000000",
         "130000000000000002",
         "110000000000000002",
      ),
      ("1582313115750498358", "10", "110000000000000002"),
      ("1582313115750498358", "130000000000000002", "20"),
      (
         "15823131157504983581234",
         "130000000000000002",
         "110000000000000002",
      ),
   ] {
      let msg = json!({
          "id": mid,
          "channel_id": cid,
          "author": { "id": aid }
      })
      .to_string();
      plugin.on_incoming_message(&mut Cx::new(&mut host), &msg);
   }
   assert_eq!(plugin.lookup_message_author(10), None);
   assert_eq!(plugin.lookup_message_author(1_234_567_890_123_456), None);
   assert_eq!(plugin.lookup_message_author(1582313115750498358), None);

   plugin.handle_ui_action(&mut CxV2::new(&mut host), &UiActionEvent {
      action_id:    QUICK_MENTION_ACTION_ID.to_owned(),
      target_id:    Some("10".to_owned()),
      payload_json: None,
   });
   assert!(host.mentions.is_empty());
}

#[test]
fn mentions_the_author_of_a_message_from_before_it_was_on() {
   let message = 1_582_313_115_750_498_358;
   let mut host = TestHostV2::new();
   let mut plugin = QuickMention::default();
   plugin.apply_enable(&mut CxV2::new(&mut host)).unwrap();
   let ops = plugin.on_ui(&mut CxV2::new(&mut host), &bar_node(message, 1));
   let [
      UiOp::InsertElement(UiInsert {
         element: UiElement::Leaf(UiLeafElement::IconButton(button)),
         ..
      }),
   ] = ops.as_slice()
   else {
      panic!("no button, {ops:?}");
   };
   let click = UiActionEvent {
      action_id:    button.action_id.clone(),
      target_id:    button.target_id.clone(),
      payload_json: button.payload_json.clone(),
   };
   plugin.on_ui_action_v2(&mut CxV2::new(&mut host), &click);
   assert_eq!(host.asked, vec![RestRoute::GetMessage(GetMessageRoute {
      channel_id: "130000000000000002".to_owned(),
      message_id: message.to_string(),
   })]);
   let answer = |status_code: u16| {
      RestResponse {
         status_code,
         body_json: json!({
             "id": message.to_string(),
             "channel_id": "130000000000000002",
             "author": { "id": "110000000000000002" }
         })
         .to_string(),
      }
   };
   plugin.on_rest_response(&mut CxV2::new(&mut host), 99, Ok(&answer(200)));
   assert!(host.mentions.is_empty(), "somebody else's answer");
   plugin.on_rest_response(&mut CxV2::new(&mut host), 1, Ok(&answer(200)));
   let mention = (
      "130000000000000002".to_owned(),
      "110000000000000002".to_owned(),
   );
   assert_eq!(host.mentions, vec![mention.clone()]);

   // The author is known from now on.
   plugin.on_ui_action_v2(&mut CxV2::new(&mut host), &click);
   assert_eq!(host.asked.len(), 1);
   assert_eq!(host.mentions, vec![mention.clone(), mention]);

   // A request that is still open ends with the plugin.
   let other = UiActionEvent {
      target_id: Some((message + 1).to_string()),
      ..click
   };
   plugin.on_ui_action_v2(&mut CxV2::new(&mut host), &other);
   plugin.apply_disable(&mut CxV2::new(&mut host));
   assert_eq!(host.cancelled, vec![2]);
   plugin.on_rest_response(&mut CxV2::new(&mut host), 2, Ok(&answer(200)));
   assert_eq!(host.mentions.len(), 2);
}

#[test]
fn failed_answers_do_not_wear_the_button_out() {
   let mut host = TestHostV2::new();
   let mut plugin = QuickMention::default();
   plugin.apply_enable(&mut CxV2::new(&mut host)).unwrap();
   for n in 1..=9 {
      plugin.on_ui_action_v2(&mut CxV2::new(&mut host), &UiActionEvent {
         action_id:    QUICK_MENTION_ACTION_ID.to_owned(),
         target_id:    Some((1_582_313_115_750_498_358 + n).to_string()),
         payload_json: Some("130000000000000002".to_owned()),
      });
      plugin.on_rest_response(&mut CxV2::new(&mut host), n, Err(HostError::Unavailable));
   }
   assert_eq!(host.asked.len(), 9);
}
