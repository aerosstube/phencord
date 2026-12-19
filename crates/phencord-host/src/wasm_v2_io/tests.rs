//! Unit tests for `wasm_v2_io`: atomic fast-path flags, REST subscription
//! union & revocation, cross-OS `rest_drainer`, SSRF-safe `attachment_fetch`,
//! `ui_tap` op translation/bounds, menus, composer/picker/upload, `rest_send`,
//! `store_read`, and `ScanAvailability::rest_intercept`.

#![forbid(unsafe_code)]

use std::{
   io::{
      Read,
      Write,
   },
   net::{
      IpAddr,
      Ipv4Addr,
      Ipv6Addr,
      SocketAddr,
      TcpListener,
   },
   sync::{
      Arc,
      Mutex,
      atomic::{
         AtomicBool,
         Ordering,
      },
   },
   time::{
      Duration,
      Instant,
   },
};

use phencord_sdk::{
   types::HostError,
   types_v2::UiColor as WitUiColor,
   types_v2_rest::{
      AttachmentPayload,
      FilenameAnonymiseMode,
      GetMessageRoute,
      GetReactionsRoute,
      GuildNotificationPatch,
      PatchGuildSettingsRoute,
      PatchMessageEmbedsRoute,
      PickerSendEvent,
      PickerVerdict,
      ReactionKind,
      RestInterceptClass,
      RestInterceptEvent,
      RestResponse,
      RestRoute,
      StoreQuery,
      StoreSnapshotEntry,
      UploadFilenamePolicy,
   },
   types_v2_ui::{
      DispatchPhase,
      DynamicMenuItem,
      MenuKind,
      MouseButton,
      ParentTarget,
      TextContext,
      UiButtonSpec,
      UiElement,
      UiIconSpec,
      UiLeafElement,
      UiLeafTarget,
      UiMouseBinding,
      UiMouseEvent,
      UiMouseVerdict,
      UiNodeSnapshot,
      UiOp,
      UiTarget,
      UiTextOp,
      UiTextSnapshot,
   },
};
use phencord_wasm_host::security_v2::MAX_ATTACHMENT_BYTES;

use super::{
   IoCallbacks,
   attachment_fetch,
   backend,
   rest_drainer,
   rest_store_bridge,
   state,
   ui_bridge,
};
use crate::{
   actions::tests_store::{
      MockStore,
      StoreActionsTestGuard,
   },
   plugins::api::{
      MOD_SHIFT,
      Ui,
      actions::{
         RestResponse as HostRestResponse,
         StoreChannel,
         StoreGuild,
         StoreMember,
         StoreReadState,
         StoreRelationship,
         StoreRole,
         StoreUser,
         StoreVoiceState,
      },
      menus::{
         MenuKind as HostMenuKind,
         MenuTarget as HostMenuTarget,
      },
   },
   rest_intercept::{
      ObservedRestEvent,
      RestInterceptClass as HostInterceptClass,
      push_observed_for_tests,
   },
};

static TEST_LOCK: Mutex<()> = Mutex::new(());

struct ResetGuard {
   _lock: std::sync::MutexGuard<'static, ()>,
}

impl ResetGuard {
   fn new() -> Self {
      let lock = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
      state::reset_for_tests();
      Self { _lock: lock }
   }
}

impl Drop for ResetGuard {
   fn drop(&mut self) {
      state::reset_for_tests();
   }
}

fn wait_until(timeout: Duration, pred: impl Fn() -> bool) -> bool {
   let deadline = Instant::now() + timeout;
   while Instant::now() < deadline {
      if pred() {
         return true;
      }
      std::thread::sleep(Duration::from_millis(10));
   }
   pred()
}

fn spawn_http_once(
   status: &str,
   headers: &[(&str, &str)],
   body: Vec<u8>,
) -> String {
   let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
   let addr = listener.local_addr().expect("local addr");
   let status = status.to_owned();
   let headers: Vec<(String, String)> = headers
      .iter()
      .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
      .collect();
   std::thread::spawn(move || {
      if let Ok((mut stream, _)) = listener.accept() {
         let mut req_buf = [0u8; 1024];
         let _ = stream.read(&mut req_buf);
         let mut head = format!("HTTP/1.1 {status}\r\nConnection: close\r\n");
         for (k, v) in headers {
            head.push_str(&format!("{k}: {v}\r\n"));
         }
         head.push_str(&format!("Content-Length: {}\r\n\r\n", body.len()));
         let _ = stream.write_all(head.as_bytes());
         let _ = stream.write_all(&body);
         let _ = stream.flush();
      }
   });
   format!("http://{addr}/test.bin")
}

#[test]
fn fast_path_flags_start_clear_and_revoke_cleanly() {
   let _g = ResetGuard::new();
   assert!(!state::has_ui_targets());
   assert!(!state::has_ui_text_scopes());
   assert!(!state::has_any_ui_hook());
   assert!(!state::has_menu_contributors());
   assert!(!state::has_menu_p1_contributors());
   assert!(!state::has_menu_p2_contributors());
   assert!(!state::has_picker_intercept());
   assert!(!state::has_upload_filename_hook());
   assert_eq!(state::subscribed_rest_classes(), 0);

   backend::set_ui_targets("p1", &[UiTarget::Leaf(UiLeafTarget::Id("account-row".into()))])
      .unwrap();
   backend::set_ui_text_scopes("p1", &[UiTarget::Leaf(UiLeafTarget::IdPrefix(
      "message-row-".into(),
   ))])
   .unwrap();
   backend::register_menu_contributor("p1", &[MenuKind::Message, MenuKind::User]).unwrap();
   backend::set_picker_send_policy("p1", true, false).unwrap();
   backend::set_upload_filename_callback("p1", true).unwrap();
   backend::subscribe_rest_responses("p1", &[RestInterceptClass::ChannelMessages]).unwrap();

   assert!(state::has_ui_targets());
   assert!(state::has_ui_text_scopes());
   assert!(state::has_any_ui_hook());
   assert!(state::has_menu_contributors());
   assert!(state::has_menu_p1_contributors());
   assert!(state::has_menu_p2_contributors());
   assert!(state::wants_gif_picker());
   assert!(!state::wants_sticker_picker());
   assert!(state::has_upload_filename_callback());
   assert_eq!(
      state::subscribed_rest_classes(),
      HostInterceptClass::ChannelMessages.bit()
   );

   state::revoke_plugin("p1");

   assert!(!state::has_ui_targets());
   assert!(!state::has_ui_text_scopes());
   assert!(!state::has_any_ui_hook());
   assert!(!state::has_menu_contributors());
   assert!(!state::has_menu_p1_contributors());
   assert!(!state::has_menu_p2_contributors());
   assert!(!state::has_picker_intercept());
   assert!(!state::has_upload_filename_hook());
   assert_eq!(state::subscribed_rest_classes(), 0);
}

#[test]
fn rest_subscriptions_union_and_drainer_delivers_then_stops() {
   let _g = ResetGuard::new();
   assert!(!rest_drainer::is_drainer_running());

   let received: Arc<Mutex<Vec<(String, RestInterceptEvent)>>> = Arc::default();
   let rec_cb = Arc::clone(&received);
   state::set_callbacks(IoCallbacks {
      on_rest_intercept: Some(Arc::new(move |pid, ev| {
         rec_cb.lock().unwrap().push((pid.to_owned(), ev.clone()));
      })),
      ..IoCallbacks::default()
   });

   backend::subscribe_rest_responses("alpha", &[
      RestInterceptClass::ChannelMessages,
      RestInterceptClass::GuildProfile,
   ])
   .unwrap();
   backend::subscribe_rest_responses("beta", &[RestInterceptClass::GuildProfile]).unwrap();

   let expected_union =
      HostInterceptClass::ChannelMessages.bit() | HostInterceptClass::GuildProfile.bit();
   assert_eq!(state::subscribed_rest_classes(), expected_union);
   assert!(wait_until(Duration::from_secs(2), rest_drainer::is_drainer_running));

   push_observed_for_tests(ObservedRestEvent {
      class:          HostInterceptClass::GuildProfile,
      status_code:    200,
      channel_id:     None,
      guild_id:       Some(123_456_789_012_345_678),
      sanitized_path: "/guilds/123456789012345678".into(),
      body_json:      r#"{"name":"Phencord"}"#.into(),
   });
   rest_drainer::notify_rest_observed();

   assert!(wait_until(Duration::from_secs(2), || {
      received.lock().unwrap().len() == 2
   }));
   {
      let got = received.lock().unwrap();
      let ids: Vec<&str> = got.iter().map(|(id, _)| id.as_str()).collect();
      assert_eq!(ids, vec!["alpha", "beta"]);
      assert_eq!(got[0].1.class, RestInterceptClass::GuildProfile);
      assert_eq!(got[0].1.guild_id.as_deref(), Some("123456789012345678"));
      assert_eq!(got[0].1.body_json, r#"{"name":"Phencord"}"#);
   }

   // Revoking alpha leaves beta subscribed, so drainer stays active.
   state::revoke_plugin("alpha");
   assert_eq!(
      state::subscribed_rest_classes(),
      HostInterceptClass::GuildProfile.bit()
   );
   assert!(rest_drainer::is_drainer_running());

   // Revoking beta drops union to 0 and stops drainer cleanly.
   state::revoke_plugin("beta");
   assert_eq!(state::subscribed_rest_classes(), 0);
   assert!(wait_until(Duration::from_secs(2), || {
      !rest_drainer::is_drainer_running()
   }));
}

#[test]
fn attachment_fetch_validates_ssrf_and_bounds_loopback_stream() {
   let _g = ResetGuard::new();

   for ok in [
      "https://cdn.discordapp.com/attachments/1/2/a.png",
      "https://media.discordapp.net/attachments/1/2/b.png",
      "https://cdn.discord.com/icons/1/hash.png",
      "https://cdn.discordapp.com:443/a.png",
   ] {
      assert!(backend::is_valid_attachment_url(ok), "expected valid: {ok}");
   }
   for bad in [
      "http://cdn.discordapp.com/a.png",
      "https://cdn.discordapp.com:8443/a.png",
      "https://user@cdn.discordapp.com/a.png",
      "https://cdn.discordapp.com.evil.com/a.png",
      "https://evil.example/a.png",
      "https://127.0.0.1/a.png",
      "https://[::1]/a.png",
      "https://localhost/a.png",
      "file:///etc/passwd",
   ] {
      assert!(!backend::is_valid_attachment_url(bad), "expected reject: {bad}");
   }

   assert_eq!(
      backend::fetch_attachment("p1", "https://evil.example/a.png"),
      Err(HostError::InvalidArgument)
   );

   let blocked_ips = [
      IpAddr::V4(Ipv4Addr::new(127, 0, 0, 1)),
      IpAddr::V4(Ipv4Addr::new(10, 0, 0, 5)),
      IpAddr::V4(Ipv4Addr::new(169, 254, 169, 254)),
      IpAddr::V4(Ipv4Addr::new(192, 168, 1, 1)),
      IpAddr::V4(Ipv4Addr::new(100, 64, 0, 1)),
      IpAddr::V6(Ipv6Addr::LOCALHOST),
      IpAddr::V6("::ffff:127.0.0.1".parse().unwrap()),
      IpAddr::V6("fe80::1".parse().unwrap()),
      IpAddr::V6("fc00::1".parse().unwrap()),
   ];
   for ip in blocked_ips {
      let sa = SocketAddr::new(ip, 443);
      assert!(
         attachment_fetch::filter_public_socket_addrs([sa]).is_err(),
         "must block {ip}"
      );
   }
   let pub_sa = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(162, 159, 128, 232)), 443);
   assert_eq!(
      attachment_fetch::filter_public_socket_addrs([pub_sa]).unwrap(),
      vec![pub_sa]
   );

   // Real loopback server tests: ok, >512 KiB reject, 302 reject, cancel.
   let ok_url = spawn_http_once("200 OK", &[("Content-Type", "image/png")], b"PNGDATA".to_vec());
   let ok = attachment_fetch::fetch_loopback_for_tests(
      &ok_url,
      MAX_ATTACHMENT_BYTES,
      &AtomicBool::new(false),
   )
   .unwrap();
   assert_eq!(ok.content_type.as_deref(), Some("image/png"));
   assert_eq!(ok.bytes, b"PNGDATA");

   let big_url = spawn_http_once(
      "200 OK",
      &[("Content-Type", "application/octet-stream")],
      vec![b'x'; MAX_ATTACHMENT_BYTES + 1],
   );
   assert_eq!(
      attachment_fetch::fetch_loopback_for_tests(
         &big_url,
         MAX_ATTACHMENT_BYTES,
         &AtomicBool::new(false),
      ),
      Err(HostError::LimitExceeded)
   );

   let redir_url = spawn_http_once(
      "302 Found",
      &[("Location", "http://127.0.0.1:9/secret")],
      Vec::new(),
   );
   assert_eq!(
      attachment_fetch::fetch_loopback_for_tests(
         &redir_url,
         MAX_ATTACHMENT_BYTES,
         &AtomicBool::new(false),
      ),
      Err(HostError::Unavailable)
   );

   let pre_cancelled = AtomicBool::new(true);
   let cursor = std::io::Cursor::new(vec![0u8; 64]);
   assert_eq!(
      attachment_fetch::read_bounded_cancelable(cursor, MAX_ATTACHMENT_BYTES, &pre_cancelled),
      Err(HostError::Unavailable)
   );

   // Cancel handle ownership & late-completion suppression.
   type AttachmentOut = Vec<(String, u64, Result<AttachmentPayload, HostError>)>;
   let delivered: Arc<Mutex<AttachmentOut>> = Arc::default();
   let del_cb = Arc::clone(&delivered);
   state::set_callbacks(IoCallbacks {
      on_attachment_response: Some(Arc::new(move |pid, req_id, res| {
         del_cb.lock().unwrap().push((pid.to_owned(), req_id, res));
      })),
      ..IoCallbacks::default()
   });
   let (req_id, flag) = state::alloc_request("owner", state::RequestKind::Attachment).unwrap();
   assert_eq!(
      backend::cancel_request("other", req_id),
      Err(HostError::PermissionDenied)
   );
   backend::cancel_request("owner", req_id).unwrap();
   assert!(flag.load(Ordering::Acquire));
   let late_url = spawn_http_once("200 OK", &[], b"late".to_vec());
   attachment_fetch::fetch_attachment_with_custom_agent_for_tests(
      "owner",
      &late_url,
      flag,
      req_id,
      MAX_ATTACHMENT_BYTES,
   )
   .unwrap();
   assert!(delivered.lock().unwrap().is_empty());
   assert_eq!(attachment_fetch::active_worker_count(), 0);
}

#[test]
fn ui_tap_matching_op_bounds_and_action_slot_roundtrip() {
   let _g = ResetGuard::new();

   backend::set_ui_targets("p1", &[
      UiTarget::Leaf(UiLeafTarget::IdOrAutomationPrefix("message-row-".into())),
      UiTarget::ParentOf(ParentTarget {
         child: UiLeafTarget::Label("Reply".into()),
         depth: 99,
      }),
      UiTarget::Within(UiLeafTarget::Id("account-row".into())),
   ])
   .unwrap();
   assert_eq!(
      backend::set_ui_targets("p1", &vec![UiTarget::Leaf(UiLeafTarget::Id("x".into())); 33]),
      Err(HostError::LimitExceeded)
   );

   let hits = backend::match_ui_targets(
      None,
      Some("message-row-12345"),
      None,
      &[(Some("account-row"), None, None)],
   );
   assert_eq!(hits, vec![("p1".to_owned(), 0), ("p1".to_owned(), 2)]);

   // Check icon allowlist and conversion.
   assert!(ui_bridge::allowlisted_icon_name("Copy").is_some());
   assert!(ui_bridge::allowlisted_icon_name("NotARealIcon").is_none());
   assert!(
      ui_bridge::convert_ui_element(
         "p1",
         &UiElement::Leaf(UiLeafElement::Icon(UiIconSpec {
            icon_name: "EvilUnknown".into(),
            size_px:   Some(16.0),
            color:     None,
            tooltip:   None,
         }))
      )
      .is_none()
   );
   let btn = ui_bridge::convert_ui_element(
      "p1",
      &UiElement::Leaf(UiLeafElement::Button(UiButtonSpec {
         action_id:    "click-me".into(),
         label:        "Click".into(),
         tooltip:      None,
         target_id:    Some("msg-1".into()),
         payload_json: Some("{}".into()),
      })),
   )
   .unwrap();
   assert!(matches!(btn, Ui::Button { .. }));

   // Action slot roundtrip + op bounds.
   let mouse_seen: Arc<Mutex<Vec<(String, UiMouseEvent)>>> = Arc::default();
   let mouse_cb = Arc::clone(&mouse_seen);
   state::set_callbacks(IoCallbacks {
      on_ui: Some(Arc::new(|_, _| vec![UiOp::Hide; 17])), // exceeds 16/node
      on_ui_text: Some(Arc::new(|_, _| {
         vec![UiTextOp::SetColor(WitUiColor::Rgba(0xFF00_00FF)); 65] // exceeds 64
      })),
      on_ui_mouse_action: Some(Arc::new(move |pid, ev| {
         mouse_cb.lock().unwrap().push((pid.to_owned(), ev.clone()));
         UiMouseVerdict {
            stop_propagation: true,
         }
      })),
      ..IoCallbacks::default()
   });

   let dummy_node = UiNodeSnapshot {
      node_handle:        0,
      matched_target_idx: 0,
      id_name:            Some("account-row".into()),
      id_number:          None,
      automation_id:      None,
      label:              None,
      child_count:        1,
      background_rgba:    None,
      view_id:            None,
      nearest_id:         Some("account-row".into()),
      ancestors:          Vec::new(),
   };
   let mut used = 0usize;
   assert!(backend::dispatch_on_ui("p1", &dummy_node, &mut used).is_empty());

   let dummy_text = UiTextSnapshot {
      matched_scope_idx: 0,
      text:              "hello".into(),
      context:           TextContext::MessageAuthor,
      has_plain_color:   true,
      id_path:           Vec::new(),
      ancestor_divs:     1,
      runs:              Vec::new(),
   };
   assert!(backend::dispatch_on_ui_text("p1", &dummy_text).is_empty());

   let binding = UiMouseBinding {
      action_id:    "open-raw".into(),
      button:       MouseButton::Right,
      phase:        DispatchPhase::Capture,
      target_id:    Some("m42".into()),
      payload_json: Some(r#"{"x":1}"#.into()),
   };
   let mut host_mouse = ui_bridge::convert_mouse_binding("p1", &binding);
   host_mouse.action.modifiers = MOD_SHIFT;
   backend::dispatch_ui_action(host_mouse.action);
   let got = mouse_seen.lock().unwrap();
   assert_eq!(got.len(), 1);
   assert_eq!(got[0].0, "p1");
   assert_eq!(got[0].1.action_id, "open-raw");
   assert_eq!(got[0].1.button, MouseButton::Right);
   assert_eq!(got[0].1.phase, DispatchPhase::Capture);
   assert!(got[0].1.shift);
   assert!(!got[0].1.ctrl);
}

#[test]
fn menus_composer_picker_and_upload_filename_adapters() {
   let _g = ResetGuard::new();

   let clicks: Arc<Mutex<Vec<(String, String)>>> = Arc::default();
   let clicks_cb = Arc::clone(&clicks);
   state::set_callbacks(IoCallbacks {
      build_menu_items: Some(Arc::new(|_, _| {
         vec![
            DynamicMenuItem {
               item_id:  "copy-id".into(),
               label:    "Copy ID".into(),
               sublabel: None,
               danger:   true,
               disabled: false,
            },
            DynamicMenuItem {
               item_id:  "disabled-item".into(),
               label:    "Hidden".into(),
               sublabel: None,
               danger:   false,
               disabled: true,
            },
         ]
      })),
      on_menu_click: Some(Arc::new(move |pid, item_id, _| {
         clicks_cb
            .lock()
            .unwrap()
            .push((pid.to_owned(), item_id.to_owned()));
      })),
      on_picker_send: Some(Arc::new(|_, ev| {
         match ev {
            PickerSendEvent::GifUrl(u) => PickerVerdict::InsertIntoComposer(u.clone()),
            PickerSendEvent::StickerId(_) => PickerVerdict::Block,
         }
      })),
      rewrite_upload_name: Some(Arc::new(|_, _| Some("../../CON.txt\u{202E}".into()))),
      ..IoCallbacks::default()
   });

   assert_eq!(
      backend::register_menu_contributor("m1", &[
         MenuKind::Role,
         MenuKind::Guild,
         MenuKind::Message,
         MenuKind::User,
         MenuKind::Channel,
      ]),
      Err(HostError::LimitExceeded)
   );
   backend::register_menu_contributor("m1", &[MenuKind::Message]).unwrap();
   let target = HostMenuTarget::new(HostMenuKind::Message);
   let items = backend::collect_menu_items(&target);
   assert_eq!(items.len(), 1);
   assert!(items[0].danger);
   (items[0].on_click)(target.clone());
   assert_eq!(*clicks.lock().unwrap(), vec![("m1".into(), "copy-id".into())]);

   // Explicit unregister clears menu contributor without revoking other slots.
   backend::unregister_menu_contributors("m1").unwrap();
   assert!(!state::has_menu_contributors());
   (items[0].on_click)(target.clone());
   assert_eq!(clicks.lock().unwrap().len(), 1);

   // Re-register then full revoke also clears click handlers.
   backend::register_menu_contributor("m1", &[MenuKind::Message]).unwrap();
   state::revoke_plugin("m1");
   (items[0].on_click)(target);
   assert_eq!(clicks.lock().unwrap().len(), 1);

   // Composer bounds & snowflake checks.
   assert_eq!(
      backend::composer_insert("c1", &"a".repeat(4097), true),
      Err(HostError::LimitExceeded)
   );
   assert_eq!(
      backend::composer_mention("c1", "not-a-snowflake", "123456789012345678"),
      Err(HostError::InvalidArgument)
   );

   // Picker send verdicts.
   backend::set_picker_send_policy("c1", true, true).unwrap();
   assert_eq!(
      backend::eval_picker_send(&PickerSendEvent::GifUrl("https://tenor.com/x.gif".into())),
      PickerVerdict::InsertIntoComposer("https://tenor.com/x.gif".into())
   );
   assert_eq!(
      backend::eval_picker_send(&PickerSendEvent::StickerId("99".into())),
      PickerVerdict::Block
   );

   // Upload filename callback sanitization (rejects DOS device "CON.txt") falls
   // back to push policy.
   backend::set_upload_filename_callback("c1", true).unwrap();
   backend::set_upload_filename_policy(
      "c1",
      Some(&UploadFilenamePolicy {
         mode:                 FilenameAnonymiseMode::Consistent,
         name_length:          8,
         consistent_name:      "redacted".into(),
         anonymise_by_default: true,
      }),
   )
   .unwrap();
   assert_eq!(
      backend::rewrite_upload_filename("secret.png").as_deref(),
      Some("redacted.png")
   );
}

#[test]
fn rest_send_store_read_and_scan_availability_rest_intercept() {
   let _g = ResetGuard::new();
   let actions_guard = StoreActionsTestGuard::new();
   actions_guard.set_full_addrs();
   actions_guard.enable_rest_intercept();

   let (m, p, b) = rest_store_bridge::build_rest_request(&RestRoute::GetReactions(GetReactionsRoute {
      channel_id: "123456789012345678".into(),
      message_id: "234567890123456789".into(),
      emoji:      "🔥".into(),
      limit:      50,
      kind:       ReactionKind::Burst,
   }))
   .unwrap();
   assert_eq!(m, crate::plugins::api::actions::Method::Get);
   assert_eq!(
      p,
      "/channels/123456789012345678/messages/234567890123456789/reactions/%F0%9F%94%A5?limit=50&type=1"
   );
   assert!(b.is_none());

   let (m2, p2, b2) =
      rest_store_bridge::build_rest_request(&RestRoute::PatchMessageEmbeds(PatchMessageEmbedsRoute {
         channel_id:      "123456789012345678".into(),
         message_id:      "234567890123456789".into(),
         suppress_embeds: true,
      }))
      .unwrap();
   assert_eq!(m2, crate::plugins::api::actions::Method::Patch);
   assert_eq!(p2, "/channels/123456789012345678/messages/234567890123456789");
   assert_eq!(b2, Some(serde_json::json!({ "flags": 4 })));

   let (_, gp, gb) =
      rest_store_bridge::build_rest_request(&RestRoute::PatchGuildSettings(PatchGuildSettingsRoute {
         guild_id: "345678901234567890".into(),
         patch:    GuildNotificationPatch {
            muted: Some(true),
            ..GuildNotificationPatch::default()
         },
      }))
      .unwrap();
   assert_eq!(gp, "/users/@me/guilds/345678901234567890/settings");
   assert_eq!(gb, Some(serde_json::json!({ "muted": true })));

   type RestOut = Vec<(u64, Result<RestResponse, HostError>)>;
   type StoreOut = Vec<Result<Vec<StoreSnapshotEntry>, HostError>>;
   let rest_out: Arc<Mutex<RestOut>> = Arc::default();
   let rest_cb = Arc::clone(&rest_out);
   let store_out: Arc<Mutex<StoreOut>> = Arc::default();
   let store_cb = Arc::clone(&store_out);
   state::set_callbacks(IoCallbacks {
      on_rest_response: Some(Arc::new(move |_, id, res| {
         rest_cb.lock().unwrap().push((id, res));
      })),
      on_store_response: Some(Arc::new(move |_, _, res| {
         store_cb.lock().unwrap().push(res);
      })),
      ..IoCallbacks::default()
   });

   let req1 = backend::rest_send(
      "r1",
      &RestRoute::GetMessage(GetMessageRoute {
         channel_id: "123456789012345678".into(),
         message_id: "234567890123456789".into(),
      }),
   )
   .unwrap();
   actions_guard.drain();
   let calls = actions_guard.take_rest_calls();
   assert_eq!(calls.len(), 1);
   actions_guard.deliver_rest(
      calls[0].slot_id,
      Ok(HostRestResponse {
         status: 200,
         body:   br#"{"id":"234567890123456789"}"#.to_vec(),
      }),
   );
   actions_guard.drain();
   {
      let got = rest_out.lock().unwrap();
      assert_eq!(got.len(), 1);
      assert_eq!(got[0].0, req1);
      assert_eq!(
         got[0].1.as_ref().unwrap().body_json,
         r#"{"id":"234567890123456789"}"#
      );
   }

   // Cancelled REST request discards late response.
   let req2 = backend::rest_send("r1", &RestRoute::GetAuthSessions).unwrap();
   actions_guard.drain();
   let calls2 = actions_guard.take_rest_calls();
   backend::cancel_request("r1", req2).unwrap();
   actions_guard.deliver_rest(
      calls2[0].slot_id,
      Ok(HostRestResponse {
         status: 200,
         body:   b"{}".to_vec(),
      }),
   );
   actions_guard.drain();
   assert_eq!(rest_out.lock().unwrap().len(), 1);

   // Store read serialization across all 10 StoreQuery variants.
   let mut mock = MockStore::default();
   let gid = 111_111_111_111_111_111u64;
   let cid = 222_222_222_222_222_222u64;
   let uid = 333_333_333_333_333_333u64;
   let rid = 444_444_444_444_444_444u64;
   mock.users.insert(uid, StoreUser {
      id:            uid,
      username:      "alice".into(),
      global_name:   Some("Alice".into()),
      avatar:        None,
      bot:           false,
      discriminator: "0".into(),
      public_flags:  0,
   });
   mock.guilds.insert(gid, StoreGuild {
      id: gid,
      name: "TestGuild".into(),
      owner_id: uid,
      ..StoreGuild::default()
   });
   mock.channels.insert(cid, StoreChannel {
      id: cid,
      guild_id: Some(gid),
      name: Some("general".into()),
      ..StoreChannel::default()
   });
   mock.members.insert((gid, uid), StoreMember {
      user_id: uid,
      nick: Some("Ali".into()),
      roles: vec![rid],
      ..StoreMember::default()
   });
   mock.roles.insert(gid, vec![StoreRole {
      id: rid,
      name: "Mod".into(),
      ..StoreRole::default()
   }]);
   mock.relationships.push(StoreRelationship {
      user_id: uid,
      kind: 1,
      ..StoreRelationship::default()
   });
   mock.read_states.insert(cid, StoreReadState {
      channel_id: cid,
      mention_count: 3,
      ..StoreReadState::default()
   });
   mock.voice_states.insert(gid, vec![StoreVoiceState {
      user_id:     uid,
      channel_id:  cid,
      self_mute:   true,
      self_stream: false,
   }]);
   actions_guard.set_mock_store(mock);

   assert_eq!(backend::store_read("s1", &[]), Err(HostError::InvalidArgument));
   let queries = vec![
      StoreQuery::User(uid.to_string()),
      StoreQuery::Member(gid.to_string(), uid.to_string()),
      StoreQuery::Role(gid.to_string(), rid.to_string()),
      StoreQuery::Guild(gid.to_string()),
      StoreQuery::GuildRoles(gid.to_string()),
      StoreQuery::Channel(cid.to_string()),
      StoreQuery::Relationship(uid.to_string()),
      StoreQuery::ReadState(cid.to_string()),
      StoreQuery::VoiceState(gid.to_string(), uid.to_string()),
      StoreQuery::GuildList,
      StoreQuery::User("999999999999999999".into()),
   ];
   let _sreq = backend::store_read("s1", &queries).unwrap();
   actions_guard.drain();
   let entries = store_out.lock().unwrap().pop().unwrap().unwrap();
   assert_eq!(entries.len(), 11);
   assert!(entries[..10].iter().all(|e| e.found && e.snapshot_json.is_some()));
   assert!(!entries[10].found && entries[10].snapshot_json.is_none());
   assert!(entries[0].snapshot_json.as_deref().unwrap().contains("\"alice\""));
}
