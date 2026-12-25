//! Unit tests for `Translate` (`@0.2.0`).

#![forbid(unsafe_code)]

use phencord_sdk::{
   Grant,
   GrantV2,
   HttpMethod,
   HttpResponseEvent,
   ImplementedHooks,
   MenuKind,
   MenuTarget,
   ParentTarget,
   PluginV2,
   RestResponse,
   RestRoute,
   SettingKind,
   SettingValue,
   UiActionEvent,
   UiAncestorInfo,
   UiElement,
   UiInsert,
   UiLeafElement,
   UiLeafTarget,
   UiNodeSnapshot,
   UiOp,
   UiTarget,
   Verdict,
   testing::TestHarnessV2,
};
use serde_json::{
   Value,
   json,
};

use crate::{
   Translate,
   TranslateSettings,
   api::{
      TranslateService,
      build_translate_request,
      parse_translate_response,
   },
   parse::{
      MAX_MSG_CACHE,
      MAX_URL_BYTES,
      parse_message_payload,
      split_text,
      url_bytes,
   },
};

const MID: &str = "140000000000000042";

/// The row of buttons in the message box, or what holds the text of `MID`.
fn node(target: u16) -> UiNodeSnapshot {
   UiNodeSnapshot {
      node_handle:        1,
      matched_target_idx: target,
      id_name:            Some("el".to_owned()),
      id_number:          None,
      automation_id:      None,
      label:              None,
      child_count:        2,
      background_rgba:    None,
      view_id:            None,
      nearest_id:         None,
      ancestors:          vec![UiAncestorInfo {
         id_name:       Some("msg".to_owned()),
         id_number:     Some(MID.parse().unwrap()),
         automation_id: None,
         label:         None,
      }],
   }
}

/// All texts among `ops`, and where they go in.
fn words(ops: &[UiOp]) -> Vec<(u32, String)> {
   let mut found = Vec::new();
   for op in ops {
      let UiOp::InsertElement(UiInsert {
         index,
         element: UiElement::Row(b) | UiElement::Column(b),
      }) = op
      else {
         panic!("expected a row or a column, got {op:?}");
      };
      found.extend(b.children.iter().filter_map(|child| {
         match child {
            UiLeafElement::Text(t) => Some((*index, t.text.clone())),
            _ => None,
         }
      }));
   }
   found
}

fn menu_of(id: &str) -> MenuTarget {
   MenuTarget {
      kind:       MenuKind::Message,
      guild_id:   None,
      channel_id: Some("130000000000000001".to_owned()),
      message_id: Some(id.to_owned()),
      user_id:    None,
      role_id:    None,
      query_text: None,
      url:        None,
   }
}

type Harness = TestHarnessV2<Translate>;

fn incoming(h: &mut Harness, id: &str, content: &str) {
   h.dispatch_incoming(&json!({"id": id, "content": content}).to_string());
}

/// Google's answer to the last request.
fn answer(h: &mut Harness, text: &str, from: &str) {
   let req_id = h.host().http_requests.last().unwrap().0;
   h.dispatch_http_response(&HttpResponseEvent {
      req_id,
      status: 200,
      headers: Vec::new(),
      body: json!([[[text, "x"]], null, from]).to_string().into_bytes(),
      error: None,
   });
}

/// Clicks the button in the message box, which says `draft`.
fn click_with(h: &mut Harness, draft: &str) {
   h.dispatch_ui_action(&UiActionEvent {
      action_id:    "translate.chatbar".to_owned(),
      target_id:    None,
      payload_json: None,
   });
   let req_id = h.host().next_req_id;
   h.dispatch_composer_text(req_id, Some(draft));
}

/// The plugin looks at the message box once more before it writes into it.
fn box_says(h: &mut Harness, draft: &str) {
   let req_id = h.host().next_req_id;
   h.dispatch_composer_text(req_id, Some(draft));
}

fn default_settings() -> TranslateSettings {
   TranslateSettings {
      received_input:              "auto".to_owned(),
      received_output:             "en".to_owned(),
      sent_input:                  "auto".to_owned(),
      sent_output:                 "es".to_owned(),
      service:                     "google".to_owned(),
      deepl_api_key:               String::new(),
      kagi_session:                String::new(),
      auto_translate:              false,
      show_auto_translate_tooltip: true,
   }
}

#[test]
fn manifest_matches_catalog_and_has_no_local_store() {
   let m = <Translate as PluginV2>::manifest_v2();
   assert_eq!(m.base.abi_version, 2);
   assert_eq!(m.base.id, "translate");
   assert_eq!(m.base.name, "Translate");
   assert_eq!(
      m.base.description,
      "Translate messages with Google Translate, DeepL or Kagi."
   );
   assert_eq!(m.base.tags, vec!["Chat", "Utility"]);
   assert!(m.base.dependencies.is_empty());
   assert!(!m.base.needs.contains(&Grant::LocalStore));
   assert!(m.base.needs.contains(&Grant::UiSurface));
   assert!(m.needs_v2.contains(&GrantV2::HttpFetch));
   assert!(m.needs_v2.contains(&GrantV2::ContextMenus));
   assert!(m.needs_v2.contains(&GrantV2::ComposerWrite));
   assert!(!m.needs_v2.contains(&GrantV2::UiTapMouse));
   assert!(m.hooks.contains(ImplementedHooks::UI_ACTION));
   assert!(!m.hooks.contains(ImplementedHooks::UI_MOUSE));
   assert!(m.hooks.contains(ImplementedHooks::HTTP_RESPONSE));
   assert!(m.hooks.contains(ImplementedHooks::TIMER_CALLBACK));

   let keys: Vec<&str> = m.base.settings.iter().map(|s| s.key.as_str()).collect();
   assert_eq!(keys, vec![
      "receivedInput",
      "receivedOutput",
      "sentInput",
      "sentOutput",
      "service",
      "deeplApiKey",
      "kagiSession",
      "autoTranslate",
      "showAutoTranslateTooltip",
   ]);
   match &m.base.settings[4].kind {
      SettingKind::Select(spec) => {
         assert_eq!(spec.default_val, "google");
         let vals: Vec<&str> = spec.options.iter().map(|o| o.value.as_str()).collect();
         assert_eq!(vals, vec!["google", "deepl", "deepl-pro", "kagi"]);
      },
      other => panic!("expected select for service, got {other:?}"),
   }
}

#[test]
fn request_builders_redact_secrets_and_parse_all_providers() {
   let mut s = default_settings();
   s.service = "deepl".to_owned();
   s.deepl_api_key = "super-secret-deepl:fx".to_owned();
   s.kagi_session = "super-secret-kagi".to_owned();
   let dbg = format!("{s:?}");
   assert!(!dbg.contains("super-secret-deepl"));
   assert!(!dbg.contains("super-secret-kagi"));
   assert!(dbg.contains("<redacted>"));

   let req = build_translate_request(
      &s,
      TranslateService::from_setting(&s.service),
      "Hello",
      "en",
      "de",
   )
   .unwrap();
   assert_eq!(req.method, HttpMethod::Post);
   assert_eq!(req.url, "https://api-free.deepl.com/v2/translate");
   assert!(
      req.headers
         .iter()
         .any(|h| h.name == "authorization" && h.value == "DeepL-Auth-Key super-secret-deepl:fx")
   );

   s.service = "deepl-pro".to_owned();
   let pro = build_translate_request(
      &s,
      TranslateService::from_setting(&s.service),
      "Hello",
      "auto",
      "fr",
   )
   .unwrap();
   assert_eq!(pro.url, "https://api.deepl.com/v2/translate");

   s.service = "kagi".to_owned();
   let kagi = build_translate_request(
      &s,
      TranslateService::from_setting(&s.service),
      "Hello",
      "auto",
      "ja",
   )
   .unwrap();
   assert_eq!(kagi.url, "https://translate.kagi.com/api/translate");
   assert!(
      kagi
         .headers
         .iter()
         .any(|h| h.name == "authorization" && h.value == "super-secret-kagi")
   );

   // Empty, whitespace-only, and control-character API keys rejected for DeepL.
   s.service = "deepl".to_owned();
   for bad_key in ["", "   \t  ", "bad\r\nInject: 1"] {
      s.deepl_api_key = bad_key.to_owned();
      assert!(
         build_translate_request(
            &s,
            TranslateService::from_setting(&s.service),
            "hi",
            "auto",
            "en"
         )
         .is_err(),
         "DeepL request must reject key {bad_key:?}"
      );
   }

   // Google Translate URL & streaming parser.
   s.service = "google".to_owned();
   let g_req = build_translate_request(
      &s,
      TranslateService::from_setting(&s.service),
      "hello world",
      "auto",
      "ru",
   )
   .unwrap();
   assert_eq!(g_req.method, HttpMethod::Get);
   assert!(
      g_req
         .url
         .starts_with("https://translate.googleapis.com/translate_a/single?")
   );
   assert!(g_req.url.contains("q=hello%20world"));
   assert!(g_req.headers.iter().all(|h| h.name != "authorization"));

   let g_body = json!([
      [["Привет ", "hello ", null, null, 1], ["мир", "world"]],
      null,
      "en"
   ]);
   let g_res =
      parse_translate_response(TranslateService::Google, g_body.to_string().as_bytes()).unwrap();
   assert_eq!(g_res.text, "Привет мир");
   assert_eq!(g_res.detected_source.as_deref(), Some("en"));

   let d_body = json!({
       "translations": [{"detected_source_language": "EN", "text": "Hallo\u{202E}"}]
   });
   let d_res =
      parse_translate_response(TranslateService::DeepLFree, d_body.to_string().as_bytes()).unwrap();
   assert_eq!(d_res.text, "Hallo");
   assert_eq!(d_res.detected_source.as_deref(), Some("EN"));

   let k_body = json!({"output": "こんにちは", "detected_language": "en", "extra": [1, 2, 3]});
   let k_res =
      parse_translate_response(TranslateService::Kagi, k_body.to_string().as_bytes()).unwrap();
   assert_eq!(k_res.text, "こんにちは");
}

#[test]
fn a_message_gets_its_translation_below_and_loses_it_again() {
   let mut h = Harness::new();
   h.enable().unwrap();
   assert_eq!(h.host().menu_contributors, vec![MenuKind::Message]);
   let parent = |child| UiTarget::ParentOf(ParentTarget { child, depth: 1 });
   assert_eq!(h.host().ui_targets, vec![
      parent(UiLeafTarget::Id("emoji-tooltip".to_owned())),
      parent(UiLeafTarget::IdPrefix("message-content-".to_owned())),
   ]);
   incoming(&mut h, MID, "bonjour");
   assert!(h.dispatch_ui(&node(1)).is_empty());

   let menu = menu_of(MID);
   assert_eq!(h.dispatch_build_menu_items(&menu)[0].label, "Translate");
   h.dispatch_menu_click("translate.msg", &menu);
   assert_eq!(words(&h.dispatch_ui(&node(1))), vec![(
      2,
      "Translating...".to_owned()
   )]);
   assert!(h.dispatch_build_menu_items(&menu).is_empty());
   answer(&mut h, "hello\nthere", "fr");
   assert_eq!(words(&h.dispatch_ui(&node(1))), vec![
      (2, "hello\nthere".to_owned()),
      (3, "Translated from fr with Google Translate".to_owned()),
   ]);
   assert_eq!(
      h.dispatch_build_menu_items(&menu)[0].label,
      "Dismiss Translation"
   );

   h.dispatch_ui_action(&UiActionEvent {
      action_id:    "translate.dismiss".to_owned(),
      target_id:    Some(MID.to_owned()),
      payload_json: None,
   });
   assert!(h.dispatch_ui(&node(1)).is_empty());

   // An edited message has other words than the translation.
   h.dispatch_menu_click("translate.msg", &menu);
   answer(&mut h, "hello", "fr");
   incoming(&mut h, MID, "bonjour");
   assert_eq!(h.plugin().cached_translation(MID), Some("hello"));
   incoming(&mut h, MID, "bonsoir");
   assert!(h.plugin().cached_translation(MID).is_none());
}

#[test]
fn a_message_from_before_the_plugin_is_asked_for() {
   let mut h = Harness::new();
   h.enable().unwrap();
   let menu = menu_of(MID);
   assert_eq!(h.dispatch_build_menu_items(&menu).len(), 1);
   h.dispatch_menu_click("translate.msg", &menu);
   assert!(h.host().http_requests.is_empty());
   let (req_id, route) = h.host().rest_requests[0].clone();
   assert!(matches!(route, RestRoute::GetMessage(m) if m.message_id == MID));
   assert_eq!(words(&h.dispatch_ui(&node(1))).len(), 1);
   // Phencord takes the message out of the list Discord answers with.
   let message = json!({"id": MID, "content": "bonjour"});
   h.dispatch_rest_response(
      req_id,
      Ok(&RestResponse {
         status_code: 200,
         body_json:   message.to_string(),
      }),
   );
   assert!(h.host().http_requests[0].1.url.ends_with("q=bonjour"));
}

#[test]
fn long_texts_go_in_parts_that_fit_into_the_address() {
   let mut h = Harness::new();
   h.enable().unwrap();
   let long = "Встретимся в субботу на вокзале. ".repeat(40);
   incoming(&mut h, MID, &long);
   h.dispatch_menu_click("translate.msg", &menu_of(MID));
   let mut asked = 0;
   while h.host().http_requests.len() > asked {
      asked += 1;
      answer(&mut h, &format!("Part {asked}."), "ru");
      assert!(asked < 20);
   }
   let requests = &h.host().http_requests;
   assert!(requests.len() > 1);
   assert!(requests.iter().all(|(_, r)| r.url.len() <= MAX_URL_BYTES));
   // A part ends with a sentence.
   assert!(
      requests
         .iter()
         .all(|(_, r)| r.url.ends_with("0.") || r.url.ends_with("B5."))
   );
   let all: Vec<_> = (1..=asked).map(|n| format!("Part {n}.")).collect();
   assert_eq!(
      h.plugin().cached_translation(MID),
      Some(all.join(" ").as_str())
   );
}

#[test]
fn texts_are_cut_at_lines_sentences_and_words() {
   let cut = |text, max| split_text(text, max, char::len_utf8);
   assert_eq!(cut("one\ntwo. three", 9), vec!["one\n", "two. ", "three"]);
   assert_eq!(cut("aaa bbb", 5), vec!["aaa ", "bbb"]);
   assert_eq!(cut("éééé", 5), vec!["éé", "éé"]);
   assert_eq!(cut("é", 1), vec!["é"]);
   assert!(cut("", 5).is_empty());
   assert_eq!(url_bytes('a'), 1);
   assert_eq!(url_bytes(' '), 3);
   assert_eq!(url_bytes('ж'), 6);
}

#[test]
fn a_long_translation_is_shown_in_full() {
   let mut h = Harness::new();
   h.enable().unwrap();
   incoming(&mut h, MID, "short");
   h.dispatch_menu_click("translate.msg", &menu_of(MID));
   let long = "Ещё одно предложение о палатке. ".repeat(60);
   answer(&mut h, &long, "en");
   let ops = h.dispatch_ui(&node(1));
   let shown = words(&ops);
   assert!(shown.iter().all(|(_, t)| t.len() <= 512));
   let joined: Vec<_> = shown
      .iter()
      .filter(|(at, _)| *at == 2)
      .map(|(_, t)| t.as_str())
      .collect();
   assert_eq!(joined.join(" "), long.trim());
}

#[test]
fn a_full_queue_waits_and_a_failure_says_so() {
   let mut h = Harness::new();
   h.enable().unwrap();
   for i in 0..3 {
      let id = format!("{}", 140_000_000_000_000_000u64 + i);
      incoming(&mut h, &id, "salut");
      h.dispatch_menu_click("translate.msg", &menu_of(&id));
   }
   assert_eq!(h.host().http_requests.len(), 1, "one at a time");
   let req_id = h.host().http_requests[0].0;
   h.dispatch_http_response(&HttpResponseEvent {
      req_id,
      status: 429,
      headers: Vec::new(),
      body: Vec::new(),
      error: None,
   });
   assert_eq!(h.host().typed_toasts.len(), 1);
   assert_eq!(h.host().http_requests.len(), 2, "the next one goes on");
   answer(&mut h, "hi", "fr");
   assert_eq!(h.host().http_requests.len(), 3);

   let req_id = h.host().http_requests[2].0;
   h.disable();
   assert!(h.host().cancelled_http.contains(&req_id));
   assert!(h.host().ui_targets.is_empty());
   assert!(h.host().menu_contributors.is_empty());
}

#[test]
fn only_the_newest_messages_are_remembered() {
   let mut h = Harness::new();
   h.enable().unwrap();
   for i in 0..=MAX_MSG_CACHE as u64 {
      incoming(&mut h, &(140_000_000_000_000_000 + i).to_string(), "hi");
   }
   h.dispatch_menu_click("translate.msg", &menu_of("140000000000000000"));
   assert_eq!(h.host().rest_requests.len(), 1);
}

#[test]
fn the_button_translates_what_the_box_says() {
   let mut h = Harness::new();
   h.enable().unwrap();
   h.set_setting("sentOutput", SettingValue::String("es".to_owned()));
   let nobody_may_write = UiNodeSnapshot {
      child_count: 0,
      ..node(0)
   };
   assert!(h.dispatch_ui(&nobody_may_write).is_empty());
   let ops = h.dispatch_ui(&node(0));
   let [
      UiOp::InsertElement(UiInsert {
         index: 0,
         element: UiElement::Leaf(UiLeafElement::IconButton(button)),
      }),
   ] = ops.as_slice()
   else {
      panic!("expected one button, got {ops:?}");
   };
   assert_eq!(button.icon_name, "Language");
   assert_eq!(
      button.tooltip.as_deref(),
      Some("Translate to es with Google Translate")
   );

   click_with(&mut h, " ");
   assert!(h.host().http_requests.is_empty());
   click_with(&mut h, "hello");
   answer(&mut h, "hola", "en");
   assert!(h.host().composer_replaces.is_empty());
   box_says(&mut h, "hello");
   assert_eq!(h.host().composer_replaces, vec!["hola"]);

   // Words typed meanwhile stay.
   click_with(&mut h, "good");
   answer(&mut h, "bueno", "en");
   box_says(&mut h, "good morning");
   assert_eq!(h.host().composer_replaces, vec!["hola"]);
}

#[test]
fn auto_translate_outgoing_substitutes_cache_and_never_uploads_on_miss() {
   let mut h = TestHarnessV2::<Translate>::new();
   h.enable().unwrap();
   h.set_setting("autoTranslate", SettingValue::Bool(true));
   h.set_setting("sentOutput", SettingValue::String("es".to_owned()));

   // Cache miss: passes untranslated and emits zero external HTTP requests.
   let outgoing = json!({
      "id": "140000000000000100",
      "content": "good morning",
      "attachments": [{ "id": "0", "filename": "wave.png" }],
      "flags": 4,
      "nonce": "55555"
   });
   assert_eq!(h.dispatch_outgoing(&outgoing.to_string()), Verdict::Pass);
   assert!(h.host().http_requests.is_empty());

   // Populate draft cache via the explicit composer Translate button.
   click_with(&mut h, "good morning");
   assert_eq!(h.host().http_requests.len(), 1);
   answer(&mut h, "buenos dias", "en");

   // Cache hit: rewrites content in-place and preserves all other fields.
   let verdict = h.dispatch_outgoing(&outgoing.to_string());
   let Verdict::Modified(rewritten) = verdict else {
      panic!("expected Verdict::Modified on cache hit, got {verdict:?}");
   };
   let parsed: Value = serde_json::from_str(&rewritten).unwrap();
   assert_eq!(parsed["content"], "buenos dias");
   assert_eq!(parsed["id"], "140000000000000100");
   assert_eq!(parsed["attachments"], outgoing["attachments"]);
   assert_eq!(parsed["flags"], 4);
   assert_eq!(parsed["nonce"], "55555");
   assert_eq!(h.host().http_requests.len(), 1);

   // Different target language is a cache miss: passes with zero new HTTP
   // calls.
   h.set_setting("sentOutput", SettingValue::String("fr".to_owned()));
   assert_eq!(h.dispatch_outgoing(&outgoing.to_string()), Verdict::Pass);
   assert_eq!(h.host().http_requests.len(), 1);
   h.set_setting("sentOutput", SettingValue::String("es".to_owned()));

   // Over-256-byte message sharing a cached prefix must not be substituted.
   let long_prefix = "a".repeat(256);
   click_with(&mut h, &long_prefix);
   assert_eq!(h.host().http_requests.len(), 2);
   answer(&mut h, "short", "en");
   let long_msg = json!({ "content": format!("{long_prefix}-extra") }).to_string();
   assert_eq!(h.dispatch_outgoing(&long_msg), Verdict::Pass);
   assert_eq!(h.host().http_requests.len(), 2);

   // Disabling autoTranslate in settings passes even cached drafts.
   h.set_setting("autoTranslate", SettingValue::Bool(false));
   assert_eq!(h.dispatch_outgoing(&outgoing.to_string()), Verdict::Pass);
}

#[test]
fn overlong_drafts_sharing_prefix_never_collide_or_corrupt_256b_outgoing() {
   let mut h = TestHarnessV2::<Translate>::new();
   h.enable().unwrap();
   h.set_setting("autoTranslate", SettingValue::Bool(true));
   h.set_setting("sentOutput", SettingValue::String("es".to_owned()));

   let prefix = "p".repeat(256);
   let draft_a = format!("{prefix} part A");
   let draft_b = format!("{prefix} part B");

   // Translate first >256-byte draft.
   click_with(&mut h, &draft_a);
   assert_eq!(h.host().http_requests.len(), 1);
   answer(&mut h, "translated A", "en");
   box_says(&mut h, &draft_a);
   assert_eq!(h.host().composer_replaces, vec!["translated A"]);

   // Second >256-byte draft sharing the same 256-byte prefix must not collide.
   click_with(&mut h, &draft_b);
   assert_eq!(h.host().http_requests.len(), 2);
   answer(&mut h, "translated B", "en");
   box_says(&mut h, &draft_b);
   assert_eq!(h.host().composer_replaces, vec![
      "translated A",
      "translated B"
   ]);

   // Distinct 256-byte outgoing message equal to the prefix stays untouched.
   let prefix_msg = json!({ "content": prefix }).to_string();
   assert_eq!(h.dispatch_outgoing(&prefix_msg), Verdict::Pass);

   // Exact 256-byte draft IS cached and does not poison >256-byte drafts.
   click_with(&mut h, &prefix);
   assert_eq!(h.host().http_requests.len(), 3);
   answer(&mut h, "translated prefix", "en");
   box_says(&mut h, &prefix);
   match h.dispatch_outgoing(&prefix_msg) {
      Verdict::Modified(out) => {
         let parsed: Value = serde_json::from_str(&out).unwrap();
         assert_eq!(parsed["content"], "translated prefix");
      },
      other => panic!("expected Verdict::Modified for exact 256B hit, got {other:?}"),
   }

   click_with(&mut h, &draft_a);
   assert_eq!(h.host().http_requests.len(), 4);
   assert_eq!(h.host().composer_replaces.len(), 3);
}

#[test]
fn streaming_parsers_skip_null_elements_and_drain_after_limits() {
   let g_nulls = br#"[[null,["Hola ","Hello "],null,["mundo","world"]],null,"es"]"#;
   let g_res = parse_translate_response(TranslateService::Google, g_nulls).unwrap();
   assert_eq!(g_res.text, "Hola mundo");
   assert_eq!(g_res.detected_source.as_deref(), Some("es"));

   let mut segs = Vec::new();
   for _ in 0..150 {
      segs.push(json!(["abcd", "x"]));
   }
   let g_over = json!([segs, null, "fr"]).to_string();
   let g_over_res = parse_translate_response(TranslateService::Google, g_over.as_bytes()).unwrap();
   assert_eq!(g_over_res.text.len(), 128 * 4);
   assert_eq!(g_over_res.detected_source.as_deref(), Some("fr"));

   let g_long_segs: Vec<_> = (0..30).map(|_| json!(["a".repeat(300), "x"])).collect();
   let g_long = json!([g_long_segs, null, "de"]).to_string();
   let g_long_res = parse_translate_response(TranslateService::Google, g_long.as_bytes()).unwrap();
   assert_eq!(g_long_res.text.len(), 6_000);
   assert_eq!(g_long_res.detected_source.as_deref(), Some("de"));

   let d_nulls = json!({
       "translations": [null, {"text": "Hallo", "detected_source_language": "EN"}, {"text": "Extra"}]
   });
   let d_res =
      parse_translate_response(TranslateService::DeepLFree, d_nulls.to_string().as_bytes())
         .unwrap();
   assert_eq!(d_res.text, "Hallo");
   assert_eq!(d_res.detected_source.as_deref(), Some("EN"));
}

#[test]
fn streaming_parsers_stay_aligned_on_wrong_types() {
   let g_weird =
      json!([[42, {"bad": 1}, [{"nested": 1}, "orig"], ["Bonjour", "Hello"]], null, {"bad": [1]}]);
   let g_res =
      parse_translate_response(TranslateService::Google, g_weird.to_string().as_bytes()).unwrap();
   assert_eq!(g_res.text, "Bonjour");
   assert_eq!(g_res.detected_source, None);

   let d_weird = json!({
       "translations": [
           "bad",
           {"detected_source_language": [1, 2], "text": {"bad": true}},
           {"detected_source_language": "DE", "text": "Hallo"}
       ]
   });
   assert!(
      parse_translate_response(TranslateService::DeepLFree, d_weird.to_string().as_bytes())
         .is_none()
   );

   let d_aligned = json!({
       "translations": [
           {"detected_source_language": [1, 2], "text": "Hallo"}
       ]
   });
   let d_res = parse_translate_response(
      TranslateService::DeepLFree,
      d_aligned.to_string().as_bytes(),
   )
   .unwrap();
   assert_eq!(d_res.text, "Hallo");
   assert_eq!(d_res.detected_source, None);

   let k_weird = json!({"detected_language": {"x": [1]}, "output": "Ciao"});
   let k_res =
      parse_translate_response(TranslateService::Kagi, k_weird.to_string().as_bytes()).unwrap();
   assert_eq!(k_res.text, "Ciao");
   assert_eq!(k_res.detected_source, None);

   let msg_weird = parse_message_payload(r#"{"id":[1,2],"content":"hi"}"#).unwrap();
   assert_eq!(msg_weird.id, None);
   assert_eq!(msg_weird.content, "hi");
   let msg_weird2 =
      parse_message_payload(r#"{"content":{"a":1},"id":"140000000000000042"}"#).unwrap();
   assert_eq!(msg_weird2.id.as_deref(), Some("140000000000000042"));
   assert_eq!(msg_weird2.content, "");
}

#[test]
fn a_translation_goes_on_after_the_pause() {
   let mut h = Harness::new();
   h.enable().unwrap();
   incoming(&mut h, MID, "bonjour");
   // Phencord has just said that it is too early.
   h.plugin_mut().jobs.timer = Some(7);
   h.dispatch_menu_click("translate.msg", &menu_of(MID));
   assert!(h.host().http_requests.is_empty());
   h.dispatch_timer(7, 0);
   assert_eq!(h.host().http_requests.len(), 1);
}

#[test]
fn a_long_translation_keeps_its_lines() {
   let mut h = Harness::new();
   h.enable().unwrap();
   let long = ["a", "b"].map(|letter| letter.repeat(1_000)).join("\n");
   incoming(&mut h, MID, &long);
   h.dispatch_menu_click("translate.msg", &menu_of(MID));
   for part in ["one", "two"] {
      answer(&mut h, part, "fr");
   }
   assert_eq!(h.plugin().cached_translation(MID), Some("one\ntwo"));
}

#[test]
fn in_flight_draft_caches_under_its_original_language_and_service() {
   let mut h = TestHarnessV2::<Translate>::new();
   h.enable().unwrap();
   h.set_setting("autoTranslate", SettingValue::Bool(true));
   h.set_setting("service", SettingValue::String("google".to_owned()));
   h.set_setting("sentInput", SettingValue::String("auto".to_owned()));
   h.set_setting("sentOutput", SettingValue::String("es".to_owned()));

   click_with(&mut h, "good morning");
   assert_eq!(h.host().http_requests.len(), 1);

   // User switches language and service before the response returns.
   h.set_setting("sentOutput", SettingValue::String("fr".to_owned()));
   h.set_setting("sentInput", SettingValue::String("en".to_owned()));
   h.set_setting("service", SettingValue::String("deepl".to_owned()));
   answer(&mut h, "buenos dias", "en");

   let outgoing = json!({ "content": "good morning" }).to_string();
   // Must not poison the new language/service cache entry.
   assert_eq!(h.dispatch_outgoing(&outgoing), Verdict::Pass);

   // Changing only service back still misses until src and dst match too.
   h.set_setting("service", SettingValue::String("google".to_owned()));
   assert_eq!(h.dispatch_outgoing(&outgoing), Verdict::Pass);
   h.set_setting("sentInput", SettingValue::String("auto".to_owned()));
   assert_eq!(h.dispatch_outgoing(&outgoing), Verdict::Pass);

   // Original (google, auto -> es) hits the cached Spanish translation.
   h.set_setting("sentOutput", SettingValue::String("es".to_owned()));
   let Verdict::Modified(rewritten) = h.dispatch_outgoing(&outgoing) else {
      panic!("expected cached Spanish translation for original settings");
   };
   let parsed: Value = serde_json::from_str(&rewritten).unwrap();
   assert_eq!(parsed["content"], "buenos dias");
}
