//! Unit tests for `reverseImageSearch`.

#![forbid(unsafe_code)]

use phencord_sdk::{
   DispatchPhase,
   GatewayEvent,
   Grant,
   GrantV2,
   ImplementedHooks,
   MenuKind,
   MenuTarget,
   MouseButton,
   ParentTarget,
   ToastKind,
   UiAncestorInfo,
   UiLeafTarget,
   UiMouseEvent,
   UiNodeSnapshot,
   UiOp,
   UiTarget,
   Verdict,
   testing::TestHarnessV2,
};

use crate::{
   MAX_IMAGE_URL_BYTES,
   ReverseImageSearch,
   SearchEngine,
   build_search_url,
   cache::{
      MAX_CACHED_MESSAGES,
      MAX_IMAGES_PER_MESSAGE,
   },
   is_image_attachment,
   percent_encode_component,
   validate_https_url,
};

fn msg_target(message_id: &str) -> MenuTarget {
   MenuTarget {
      kind:       MenuKind::Message,
      guild_id:   Some("100000000000000001".to_owned()),
      channel_id: Some("200000000000000002".to_owned()),
      message_id: Some(message_id.to_owned()),
      user_id:    None,
      role_id:    None,
      query_text: None,
      url:        None,
   }
}

fn image_target(kind: MenuKind, url: Option<&str>) -> MenuTarget {
   MenuTarget {
      kind,
      guild_id: Some("100000000000000001".to_owned()),
      channel_id: Some("200000000000000002".to_owned()),
      message_id: None,
      user_id: None,
      role_id: None,
      query_text: None,
      url: url.map(str::to_owned),
   }
}

fn gw_event(name: &str, payload: &str) -> GatewayEvent {
   GatewayEvent {
      name:            name.to_owned(),
      payload_json:    payload.to_owned(),
      current_user_id: None,
   }
}

/// What Discord hands over for every message it reads, new, loaded or edited.
fn hear(h: &mut TestHarnessV2<ReverseImageSearch>, message: &str) {
   assert_eq!(h.dispatch_incoming(message), Verdict::Pass);
}

#[test]
fn manifest_matches_catalog() {
   let m = ReverseImageSearch::manifest_v2();
   assert_eq!(m.base.id, "reverseImageSearch");
   assert_eq!(m.base.name, "ReverseImageSearch");
   assert_eq!(
      m.base.description,
      "Adds ImageSearch to image context menus"
   );
   assert_eq!(m.base.authors, vec!["aerosstube"]);
   assert_eq!(m.base.tags, vec!["Media", "Utility"]);
   assert!(!m.base.default_enabled);
   assert!(!m.base.requires_restart);
   assert!(m.base.settings.is_empty());
   assert_eq!(m.base.needs, vec![
      Grant::Gateway,
      Grant::IncomingMessage,
      Grant::Notifications,
      Grant::Time
   ]);
   assert_eq!(m.needs_v2, vec![
      GrantV2::ContextMenus,
      GrantV2::OpenUrl,
      GrantV2::ClipboardWrite,
      GrantV2::UiTapLayout,
      GrantV2::UiTapMouse,
   ]);
   assert_eq!(m.gateway_events, vec!["MESSAGE_DELETE"]);
   assert!(m.hooks.contains(ImplementedHooks::GATEWAY_EVENT));
   assert!(m.hooks.contains(ImplementedHooks::MENU_CONTRIBUTOR));
   assert!(m.hooks.contains(ImplementedHooks::INCOMING_MESSAGE));
}

#[test]
fn url_validation_rejects_non_https_and_control_chars() {
   assert!(
      validate_https_url(
         "https://cdn.discordapp.com/a/b.png?x=1&y=2",
         MAX_IMAGE_URL_BYTES
      )
      .is_some()
   );
   for bad in [
      "",
      "https://",
      "http://cdn.discordapp.com/a.png",
      "javascript:alert(1)",
      "file:///etc/passwd",
      "https://cdn.discordapp.com/a.png\nX-Injected: 1",
      "https://cdn.discordapp.com/a.png\r\n",
      "https://cdn.discordapp.com/a.png\0",
      "https://user:pass@cdn.discordapp.com/a.png",
      "https://cdn.discordapp.com\\evil/a.png",
      "https://.invalid/a.png",
      "https://cdn..invalid/a.png",
      "https://cdn.discordapp.com/\u{202E}png",
      "https://cdn.discordapp.com/a b.png",
   ] {
      assert!(
         validate_https_url(bad, MAX_IMAGE_URL_BYTES).is_none(),
         "expected rejection for {bad:?}"
      );
   }
   let oversized = format!(
      "https://cdn.discordapp.com/{}.png",
      "a".repeat(MAX_IMAGE_URL_BYTES)
   );
   assert!(validate_https_url(&oversized, MAX_IMAGE_URL_BYTES).is_none());
}

#[test]
fn percent_encoding_and_all_six_engines() {
   let img = "https://cdn.discordapp.com/attachments/1/2/cat & dog.png?ex=ab&is=cd#frag";
   assert!(validate_https_url(img, MAX_IMAGE_URL_BYTES).is_none());
   let encoded = percent_encode_component("a-b_c.d~e/f?g=1&h=2");
   assert_eq!(encoded, "a-b_c.d~e%2Ff%3Fg%3D1%26h%3D2");

   let valid_img = "https://cdn.discordapp.com/attachments/1/2/cat%20dog.png?ex=ab&is=cd";
   let expected_enc = "https%3A%2F%2Fcdn.discordapp.com%2Fattachments%2F1%2F2%2Fcat%2520dog.png%3Fex%3Dab%26is%3Dcd";
   assert_eq!(
      build_search_url(SearchEngine::GoogleLens, valid_img).as_deref(),
      Some(format!("https://lens.google.com/uploadbyurl?url={expected_enc}").as_str())
   );
   assert_eq!(
      build_search_url(SearchEngine::SauceNao, valid_img).as_deref(),
      Some(format!("https://saucenao.com/search.php?url={expected_enc}").as_str())
   );
   assert_eq!(
      build_search_url(SearchEngine::TinEye, valid_img).as_deref(),
      Some(format!("https://tineye.com/search?url={expected_enc}").as_str())
   );
   assert_eq!(
      build_search_url(SearchEngine::Yandex, valid_img).as_deref(),
      Some(format!("https://yandex.com/images/search?rpt=imageview&url={expected_enc}").as_str())
   );
   assert_eq!(
      build_search_url(SearchEngine::Iqdb, valid_img).as_deref(),
      Some(format!("https://iqdb.org/?url={expected_enc}").as_str())
   );
   assert_eq!(
      build_search_url(SearchEngine::Bing, valid_img).as_deref(),
      Some(
         format!(
            "https://www.bing.com/images/search?view=detailv2&iss=sbi&q=imgurl:{expected_enc}"
         )
         .as_str()
      )
   );
   assert!(build_search_url(SearchEngine::TinEye, "http://example.com/a.png").is_none());
}

#[test]
fn image_attachment_detection() {
   assert!(is_image_attachment(
      "https://cdn.discordapp.com/1/file.bin",
      Some("image/png")
   ));
   assert!(is_image_attachment(
      "https://cdn.discordapp.com/1/photo.JPEG?size=512",
      None
   ));
   assert!(is_image_attachment(
      "https://cdn.discordapp.com/1/anim.webp#top",
      None
   ));
   assert!(!is_image_attachment(
      "https://cdn.discordapp.com/1/doc.pdf",
      Some("application/pdf")
   ));
   assert!(!is_image_attachment(
      "http://cdn.discordapp.com/1/photo.png",
      None
   ));
   assert!(!is_image_attachment("https://cdn.discordapp.com", None));
}

#[test]
fn messages_menu_and_click_flow() {
   let mut h = TestHarnessV2::<ReverseImageSearch>::new();
   h.enable().unwrap();
   assert_eq!(h.host().menu_contributors, vec![
      MenuKind::Message,
      MenuKind::ChatImage,
      MenuKind::MediaViewer
   ]);
   assert!(!h.host().url_intercept);
   assert_eq!(
      h.host().ui_targets[1],
      UiTarget::ParentOf(ParentTarget {
         child: UiLeafTarget::Id("{}-img".to_owned()),
         depth: 3,
      })
   );

   let mid = "300000000000000003";
   hear(
      &mut h,
      r#"{
            "id": "300000000000000003",
            "attachments": [
                {"url": "https://cdn.discordapp.com/1/doc.txt", "content_type": "text/plain"},
                {"url": "http://insecure.example/a.png", "content_type": "image/png"},
                {"url": "https://cdn.discordapp.com/1/pic.png?ex=1", "content_type": "image/png"}
            ],
            "embeds": [
                {"type": "rich", "image": {"url": "https://media.discordapp.net/2/embed.webp"}}
            ]
        }"#,
   );

   let cached = h.plugin().cached_image_urls(mid).unwrap();
   assert_eq!(cached, &[
      "https://cdn.discordapp.com/1/pic.png?ex=1".to_owned(),
      "https://media.discordapp.net/2/embed.webp".to_owned(),
   ]);

   let items = h.dispatch_build_menu_items(&msg_target(mid));
   assert_eq!(items.len(), 6);
   assert_eq!(items[0].item_id, SearchEngine::GoogleLens.item_id());
   assert_eq!(items[0].label, "Search on Google Lens (1 of 2)");
   assert!(items[0].sublabel.is_none());

   h.dispatch_menu_click(SearchEngine::SauceNao.item_id(), &msg_target(mid));
   assert_eq!(
      h.host().open_urls.last().map(String::as_str),
      build_search_url(
         SearchEngine::SauceNao,
         "https://cdn.discordapp.com/1/pic.png?ex=1"
      )
      .as_deref()
   );
   assert!(h.host().clipboard_writes.is_empty());
   assert_eq!(
      h.host().typed_toasts.last(),
      Some(&("Opened SauceNAO search".to_owned(), ToastKind::Success))
   );

   // ChatImage uses target.url directly and rejects unsafe URLs.
   let direct_url = "https://media.discordapp.net/attachments/1/2/direct.png";
   let chat_img = image_target(MenuKind::ChatImage, Some(direct_url));
   let chat_items = h.dispatch_build_menu_items(&chat_img);
   assert_eq!(chat_items.len(), 6);
   assert_eq!(chat_items[0].label, "Search on Google Lens");
   h.dispatch_menu_click(SearchEngine::TinEye.item_id(), &chat_img);
   assert_eq!(
      h.host().open_urls.last().map(String::as_str),
      build_search_url(SearchEngine::TinEye, direct_url).as_deref()
   );
   let bad_img = image_target(MenuKind::ChatImage, Some("http://insecure.example/x.png"));
   assert!(h.dispatch_build_menu_items(&bad_img).is_empty());
   // Unsafe target.url must not fall back to cached message image.
   let mut bad_msg = msg_target(mid);
   bad_msg.url = Some("javascript:alert(1)".to_owned());
   assert!(h.dispatch_build_menu_items(&bad_msg).is_empty());

   // Non-image update clears cached entry.
   hear(
      &mut h,
      r#"{"id": "300000000000000003", "attachments": [], "embeds": []}"#,
   );
   assert!(h.plugin().cached_image_urls(mid).is_none());
   assert!(h.dispatch_build_menu_items(&msg_target(mid)).is_empty());

   let art = "400000000000000004";
   hear(
      &mut h,
      r#"{"id":"400000000000000004","embeds":[{"type":"image","url":"https://example.com/art.png"}]}"#,
   );
   assert_eq!(
      h.plugin().cached_image_urls(art),
      Some(&["https://example.com/art.png".to_owned()][..])
   );
   let single_items = h.dispatch_build_menu_items(&msg_target(art));
   assert_eq!(single_items[0].label, "Search on Google Lens");
   assert!(single_items[0].sublabel.is_none());

   h.dispatch_gateway(&gw_event(
      "MESSAGE_DELETE",
      r#"{"id":"400000000000000004"}"#,
   ));
   assert!(h.plugin().cached_image_urls(art).is_none());

   // Malformed payloads are ignored without panicking.
   hear(&mut h, "{not-json");
   hear(&mut h, "null");
   h.dispatch_gateway(&gw_event("MESSAGE_DELETE", "[]"));
   h.disable();
   assert!(h.host().menu_contributors.is_empty());
   assert_eq!(h.plugin().cache_len(), 0);
}

#[test]
fn cache_bounds_evict_oldest_and_cap_images_per_message() {
   let mut h = TestHarnessV2::<ReverseImageSearch>::new();
   h.enable().unwrap();

   for i in 0..=(MAX_CACHED_MESSAGES + 10) {
      let id = format!("{:018}", 500_000_000_000_000_000u64 + i as u64);
      let payload = format!(
         r#"{{"id":"{id}","attachments":[{{"url":"https://cdn.discordapp.com/img/{i}.png","content_type":"image/png"}}]}}"#
      );
      hear(&mut h, &payload);
   }
   assert_eq!(h.plugin().cache_len(), MAX_CACHED_MESSAGES);
   assert!(h.plugin().cached_image_urls("050000000000000000").is_none());

   let many_id = "600000000000000006";
   let mut atts = Vec::new();
   for i in 0..24 {
      atts.push(format!(
         r#"{{"url":"https://cdn.discordapp.com/many/{i}.png","content_type":"image/png"}}"#
      ));
   }
   let payload = format!(r#"{{"id":"{many_id}","attachments":[{}]}}"#, atts.join(","));
   hear(&mut h, &payload);
   assert_eq!(
      h.plugin().cached_image_urls(many_id).unwrap().len(),
      MAX_IMAGES_PER_MESSAGE
   );
}

#[test]
fn proxy_url_https_fallback_and_edits() {
   let mut h = TestHarnessV2::<ReverseImageSearch>::new();
   h.enable().unwrap();

   // `http://` primary URL falls back to `https://` proxy_url for attachments, embeds, and thumbnails.
   let mid = "700000000000000007";
   hear(
      &mut h,
      r#"{
            "id": "700000000000000007",
            "attachments": [
                {
                    "url": "http://insecure.example/a.png",
                    "proxy_url": "https://media.discordapp.net/attachments/1/2/a.png",
                    "content_type": "image/png"
                },
                {
                    "url": "https://cdn.discordapp.com/dup.png",
                    "proxy_url": "https://media.discordapp.net/dup.png",
                    "content_type": "image/png"
                },
                {
                    "url": "https://cdn.discordapp.com/dup.png",
                    "proxy_url": "https://media.discordapp.net/dup-should-not-appear.png",
                    "content_type": "image/png"
                }
            ],
            "embeds": [
                {
                    "type": "rich",
                    "image": {
                        "url": "http://insecure.example/emb.webp",
                        "proxy_url": "https://media.discordapp.net/emb.webp"
                    },
                    "thumbnail": {
                        "url": "http://insecure.example/thumb.png",
                        "proxy_url": "https://media.discordapp.net/thumb.png"
                    }
                }
            ]
        }"#,
   );
   assert_eq!(h.plugin().cached_image_urls(mid).unwrap(), &[
      "https://media.discordapp.net/attachments/1/2/a.png".to_owned(),
      "https://cdn.discordapp.com/dup.png".to_owned(),
      "https://media.discordapp.net/emb.webp".to_owned(),
      "https://media.discordapp.net/thumb.png".to_owned(),
   ]);

   // An edit replaces everything.
   hear(
      &mut h,
      r#"{
            "id": "700000000000000007",
            "attachments": [{"url": "https://cdn.discordapp.com/dup.png", "content_type": "image/png"}],
            "embeds": [{"type": "link", "url": "https://example.com/article"}]
        }"#,
   );
   assert_eq!(h.plugin().cached_image_urls(mid).unwrap(), &[
      "https://cdn.discordapp.com/dup.png".to_owned(),
   ]);
   hear(&mut h, r#"{"id": "700000000000000007", "attachments": []}"#);
   assert!(h.plugin().cached_image_urls(mid).is_none());
}

#[test]
fn open_url_error_falls_back_to_clipboard_and_toast() {
   let mut h = TestHarnessV2::<ReverseImageSearch>::new();
   h.enable().unwrap();
   h.host_mut().grants_v2.remove(&GrantV2::OpenUrl);

   let url = "https://cdn.discordapp.com/1/fallback.png";
   let target = image_target(MenuKind::ChatImage, Some(url));
   h.dispatch_menu_click(SearchEngine::GoogleLens.item_id(), &target);
   assert!(h.host().open_urls.is_empty());
   assert_eq!(
      h.host().clipboard_writes.last().map(String::as_str),
      build_search_url(SearchEngine::GoogleLens, url).as_deref()
   );
   assert_eq!(
      h.host().typed_toasts.last(),
      Some(&(
         "Copied Google Lens search URL to clipboard".to_owned(),
         ToastKind::Success
      ))
   );
}

type Harness = TestHarnessV2<ReverseImageSearch>;

const CH: &str = "200000000000000002";
const MSG: &str = "300000000000000003";
const FRAMES: [u64; 3] = [71, 72, 73];

fn trip() -> String {
   let file = |name: &str, kind: &str| {
      format!(
         r#"{{"url":"https://cdn.discordapp.com/attachments/1/2/{name}","content_type":"{kind}"}}"#
      )
   };
   format!(
      r#"{{"id":"{MSG}","attachments":[{},{},{}]}}"#,
      file("a.png", "image/png"),
      file("b.png", "image/png"),
      file("c.png", "image/png"),
   )
}

fn ancestor(name: &str, number: u64, automation: Option<&str>) -> UiAncestorInfo {
   UiAncestorInfo {
      id_name:       Some(name.to_owned()),
      id_number:     Some(number),
      automation_id: automation.map(str::to_owned),
      label:         None,
   }
}

fn node(target: u16, number: u64, label: &str, around: UiAncestorInfo) -> UiNodeSnapshot {
   UiNodeSnapshot {
      node_handle:        1,
      matched_target_idx: target,
      id_name:            None,
      id_number:          Some(number),
      automation_id:      None,
      label:              Some(label.to_owned()),
      child_count:        3,
      background_rgba:    None,
      view_id:            None,
      nearest_id:         None,
      ancestors:          vec![around],
   }
}

/// Draws a picture of the message and returns what it listens to.
fn draw(h: &mut Harness, frame: u64) -> Vec<UiOp> {
   let row = ancestor("msg", 0, Some(&format!("chat-messages-{CH}-{MSG}")));
   h.dispatch_ui(&node(1, frame, "Image", row))
}

fn message_node(msg_id: &str) -> UiNodeSnapshot {
   UiNodeSnapshot {
      node_handle:        1,
      matched_target_idx: 0,
      id_name:            Some("msg".to_owned()),
      id_number:          msg_id.parse().ok(),
      automation_id:      Some(format!("chat-messages-{CH}-{msg_id}")),
      label:              None,
      child_count:        3,
      background_rgba:    None,
      view_id:            None,
      nearest_id:         None,
      ancestors:          vec![ancestor("chat", 0, None)],
   }
}

/// The button goes down, first the message hears it and then the picture.
fn press(h: &mut Harness, button: MouseButton, frame: Option<u64>) {
   let row = h.dispatch_ui(&message_node(MSG));
   let picture = frame.map(|frame| draw(h, frame)).unwrap_or_default();
   for op in row.into_iter().chain(picture) {
      let UiOp::AttachMouseDown(b) = op else {
         panic!("expected AttachMouseDown, got {op:?}");
      };
      assert_eq!(b.phase, DispatchPhase::Capture);
      if b.button == button {
         h.dispatch_ui_mouse_action(&UiMouseEvent {
            action_id:    b.action_id,
            target_id:    b.target_id,
            button:       b.button,
            phase:        b.phase,
            shift:        false,
            ctrl:         false,
            alt:          false,
            meta:         false,
            payload_json: b.payload_json,
            clicks:       1,
         });
      }
   }
}

/// Draws an opened viewer with the small pictures at its bottom.
fn draw_viewer(h: &mut Harness, window: u64, thumbs: &[&str]) {
   h.dispatch_ui(&node(2, 0, "", ancestor("modal-host", window, None)));
   for (i, label) in thumbs.iter().enumerate() {
      let around = ancestor("modal-host", window, None);
      h.dispatch_ui(&node(3, i as u64, label, around));
   }
}

/// The name of the picture that the entries of the menu look for.
fn searched(h: &mut Harness, target: &MenuTarget) -> Option<String> {
   let items = h.dispatch_build_menu_items(target);
   let first = items.first()?;
   assert_eq!(items.len(), 6);
   assert_eq!(first.label, "Search on Google Lens");
   h.host_mut().open_urls.clear();
   h.dispatch_menu_click(SearchEngine::TinEye.item_id(), target);
   let url = h.host().open_urls.last()?.clone();
   let name = url.rsplit("%2F").next()?;
   Some(name.to_owned())
}

#[test]
fn the_viewer_menu_looks_for_the_picture_it_shows() {
   let viewer = image_target(MenuKind::MediaViewer, None);
   let mut h = Harness::new();
   h.enable().unwrap();
   hear(&mut h, &trip());
   for frame in FRAMES {
      draw(&mut h, frame);
   }
   assert_eq!(searched(&mut h, &viewer), None);

   // The clicked picture, until the small ones at the bottom are drawn.
   press(&mut h, MouseButton::Left, Some(72));
   draw_viewer(&mut h, 5, &[]);
   assert_eq!(searched(&mut h, &viewer).as_deref(), Some("b.png"));
   draw_viewer(&mut h, 5, &[
      "Item 1 of 3",
      "Item 2 of 3 (current)",
      "Item 3 of 3",
   ]);
   assert_eq!(searched(&mut h, &viewer).as_deref(), Some("b.png"));
   // Another picture in another language.
   draw_viewer(&mut h, 5, &[
      "Bild 1 von 3",
      "Bild 2 von 3",
      "Bild 3 von 3 (aktuell)",
   ]);
   assert_eq!(searched(&mut h, &viewer).as_deref(), Some("c.png"));

   // The next viewer has one picture and knows nothing of the one before.
   press(&mut h, MouseButton::Left, Some(71));
   draw_viewer(&mut h, 4, &[]);
   assert_eq!(searched(&mut h, &viewer).as_deref(), Some("a.png"));

   // A viewer that nobody opened from a message, and a click long ago.
   draw_viewer(&mut h, 6, &[]);
   assert_eq!(searched(&mut h, &viewer), None);
   press(&mut h, MouseButton::Left, Some(71));
   h.host_mut().v1.now_ms += 60_000;
   draw_viewer(&mut h, 7, &[]);
   assert_eq!(searched(&mut h, &viewer), None);
   press(&mut h, MouseButton::Left, Some(71));
   press(&mut h, MouseButton::Left, None);
   draw_viewer(&mut h, 8, &[]);
   assert_eq!(searched(&mut h, &viewer), None);

   h.disable();
   assert!(h.host().ui_targets.is_empty());
}

#[test]
fn a_video_among_the_pictures_keeps_its_place_in_the_viewer() {
   let viewer = image_target(MenuKind::MediaViewer, None);
   let mut h = Harness::new();
   h.enable().unwrap();
   let mixed = trip().replacen(
      "a.png\",\"content_type\":\"image/png",
      "a.mp4\",\"content_type\":\"video/mp4",
      1,
   );
   assert!(mixed.contains("video/mp4"));
   hear(&mut h, &mixed);
   press(&mut h, MouseButton::Left, Some(72));
   draw_viewer(&mut h, 5, &[
      "Item 1 of 3 (current)",
      "Item 2 of 3",
      "Item 3 of 3",
   ]);
   assert_eq!(searched(&mut h, &viewer), None);
   draw_viewer(&mut h, 5, &[
      "Item 1 of 3",
      "Item 2 of 3",
      "Item 3 of 3 (current)",
   ]);
   assert_eq!(searched(&mut h, &viewer).as_deref(), Some("c.png"));
   // Something is shown that the message does not have.
   draw_viewer(&mut h, 5, &[
      "Item 1 of 4",
      "Item 2 of 4",
      "Item 3 of 4 (current)",
      "Item 4 of 4",
   ]);
   assert_eq!(searched(&mut h, &viewer), None);
}

#[test]
fn the_menu_in_chat_looks_for_the_clicked_picture() {
   let mut h = Harness::new();
   h.enable().unwrap();
   hear(&mut h, &trip());
   for frame in FRAMES {
      draw(&mut h, frame);
   }
   press(&mut h, MouseButton::Right, Some(73));
   assert_eq!(searched(&mut h, &msg_target(MSG)).as_deref(), Some("c.png"));
   // On the text the first picture stays what is offered.
   press(&mut h, MouseButton::Right, None);
   let items = h.dispatch_build_menu_items(&msg_target(MSG));
   assert_eq!(items[0].label, "Search on Google Lens (1 of 3)");
}

#[test]
fn a_message_that_is_read_again_keeps_its_pictures_apart() {
   let mut h = Harness::new();
   h.enable().unwrap();
   hear(&mut h, &trip());
   for frame in FRAMES {
      draw(&mut h, frame);
   }
   hear(&mut h, &trip());
   press(&mut h, MouseButton::Right, Some(73));
   assert_eq!(searched(&mut h, &msg_target(MSG)).as_deref(), Some("c.png"));
}

#[test]
fn plain_text_messages_receive_no_mouse_bindings_while_image_messages_do() {
   let mut h = Harness::new();
   h.enable().unwrap();
   let plain = "300000000000000099";
   hear(
      &mut h,
      &format!(r#"{{"id":"{plain}","content":"just text"}}"#),
   );
   assert!(h.dispatch_ui(&message_node(plain)).is_empty());

   hear(&mut h, &trip());
   assert_eq!(h.dispatch_ui(&message_node(MSG)).len(), 2);

   // A msg row identified only by id_number still binds when it has images.
   let mut by_number = message_node(MSG);
   by_number.automation_id = None;
   assert_eq!(h.dispatch_ui(&by_number).len(), 2);

   // After deletion, the row no longer spends per-frame UI ops.
   h.dispatch_gateway(&gw_event("MESSAGE_DELETE", &format!(r#"{{"id":"{MSG}"}}"#)));
   assert!(h.dispatch_ui(&message_node(MSG)).is_empty());
}

#[test]
fn partial_message_update_keeps_cached_attachments_and_embeds() {
   let mut h = Harness::new();
   h.enable().unwrap();
   let mid = "700000000000000088";
   hear(
      &mut h,
      &format!(
         r#"{{
            "id": "{mid}",
            "attachments": [
               {{"url": "https://cdn.discordapp.com/1/photo.png", "content_type": "image/png"}},
               {{"url": "https://cdn.discordapp.com/1/clip.mp4", "content_type": "video/mp4"}}
            ]
         }}"#
      ),
   );

   // Link preview unfurl omits "attachments": cached photo and viewer entries
   // survive.
   hear(
      &mut h,
      &format!(
         r#"{{"id": "{mid}", "embeds": [{{"type": "link", "url": "https://example.com"}}]}}"#
      ),
   );
   assert_eq!(
      h.plugin().cached_image_urls(mid),
      Some(&["https://cdn.discordapp.com/1/photo.png".to_owned()][..])
   );
   let row = ancestor("msg", 0, Some(&format!("chat-messages-{CH}-{mid}")));
   let pic_ops = h.dispatch_ui(&node(1, 91, "Image", row));
   for op in pic_ops {
      if let UiOp::AttachMouseDown(b) = op {
         if b.button == MouseButton::Left {
            h.dispatch_ui_mouse_action(&UiMouseEvent {
               action_id:    b.action_id,
               target_id:    b.target_id,
               button:       b.button,
               phase:        b.phase,
               shift:        false,
               ctrl:         false,
               alt:          false,
               meta:         false,
               payload_json: b.payload_json,
               clicks:       1,
            });
         }
      }
   }
   draw_viewer(&mut h, 9, &["Item 1 of 2 (current)", "Item 2 of 2"]);
   assert_eq!(
      searched(&mut h, &image_target(MenuKind::MediaViewer, None)).as_deref(),
      Some("photo.png")
   );

   // Text-only edit omits both "attachments" and "embeds".
   hear(
      &mut h,
      &format!(r#"{{"id": "{mid}", "content": "edited"}}"#),
   );
   assert_eq!(
      h.plugin().cached_image_urls(mid),
      Some(&["https://cdn.discordapp.com/1/photo.png".to_owned()][..])
   );

   // Embed image unfurl adds the embed image without dropping the cached
   // attachment.
   hear(
      &mut h,
      &format!(
         r#"{{"id": "{mid}", "embeds": [{{"type": "rich", "image": {{"url": "https://media.discordapp.net/2/embed.webp"}}}}]}}"#
      ),
   );
   assert_eq!(
      h.plugin().cached_image_urls(mid),
      Some(
         &[
            "https://cdn.discordapp.com/1/photo.png".to_owned(),
            "https://media.discordapp.net/2/embed.webp".to_owned(),
         ][..]
      )
   );

   // Removing attachments keeps the cached embed image until embeds are cleared
   // too.
   hear(&mut h, &format!(r#"{{"id": "{mid}", "attachments": []}}"#));
   assert_eq!(
      h.plugin().cached_image_urls(mid),
      Some(&["https://media.discordapp.net/2/embed.webp".to_owned()][..])
   );
   hear(&mut h, &format!(r#"{{"id": "{mid}", "embeds": []}}"#));
   assert!(h.plugin().cached_image_urls(mid).is_none());
}
