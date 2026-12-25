use phencord_sdk::{
   GatewayEvent,
   Grant,
   GrantV2,
   ImplementedHooks,
   SelectChoice,
   SettingKind,
   SettingValue,
   UiElement,
   UiLeafElement,
   UiNodeSnapshot,
   UiOp,
   testing::TestHarnessV2,
};

use super::*;

fn gw(name: &str, payload_json: &str) -> GatewayEvent {
   GatewayEvent {
      name:            name.to_owned(),
      payload_json:    payload_json.to_owned(),
      current_user_id: None,
   }
}

const GUILD: u64 = 100_000_000_000_000_001;
const THEO: u64 = 200_000_000_000_000_001;
const MIA: u64 = 200_000_000_000_000_002;
/// The one Theo wrote.
const MESSAGE: &str = "300000000000000001";

fn node(id_name: &str, id_number: u64) -> UiNodeSnapshot {
   UiNodeSnapshot {
      node_handle:        0,
      matched_target_idx: 0,
      id_name:            Some(id_name.to_owned()),
      id_number:          Some(id_number),
      automation_id:      None,
      label:              None,
      child_count:        4,
      background_rgba:    None,
      view_id:            None,
      nearest_id:         None,
      ancestors:          Vec::new(),
   }
}

/// What is added to the row of `user` in the member list.
fn in_member_list(h: &mut TestHarnessV2<ShowTimeoutDuration>, user: u64) -> Vec<UiLeafElement> {
   match h.dispatch_ui(&node("member", user)).pop() {
      None => Vec::new(),
      Some(UiOp::PushElement(UiElement::Row(row))) => row.children,
      other => panic!("{other:?}"),
   }
}

/// What a text near the message `id` says in the end.
fn in_chat(
   h: &mut TestHarnessV2<ShowTimeoutDuration>,
   id: &str,
   text: &str,
   context: TextContext,
) -> String {
   let snap = UiTextSnapshot {
      matched_scope_idx: 0,
      text: text.to_owned(),
      context,
      has_plain_color: false,
      id_path: vec!["msg".to_owned(), format!("message-author-{id}")],
      ancestor_divs: 14,
      runs: Vec::new(),
   };
   match &h.dispatch_ui_text(&snap)[..] {
      [] => text.to_owned(),
      [UiTextOp::SetText(text)] => text.clone(),
      other => panic!("{other:?}"),
   }
}

/// Midnight on New Year's Day, with the server open.
fn start() -> TestHarnessV2<ShowTimeoutDuration> {
   let mut h = TestHarnessV2::<ShowTimeoutDuration>::new();
   h.host_mut().v1.unix_ms = parse_rfc3339_utc_ms("2026-01-01T00:00:00Z").unwrap();
   h.enable().unwrap();
   assert!(h.dispatch_ui(&node("channel-list-box", GUILD)).is_empty());
   for (id, author) in [(MESSAGE, THEO), ("300000000000000002", MIA)] {
      let message = format!(r#"{{"id":"{id}","author":{{"id":"{author}"}},"content":"hi"}}"#);
      assert_eq!(h.dispatch_incoming(&message), Verdict::Pass);
   }
   h
}

/// Theo has a timeout until this time.
fn silence_theo(h: &mut TestHarnessV2<ShowTimeoutDuration>, until: &str) {
   h.dispatch_gateway(&gw(
      "GUILD_MEMBER_UPDATE",
      &format!(
         r#"{{"guild_id":"{GUILD}","user":{{"id":"{THEO}"}},"communication_disabled_until":{until}}}"#
      ),
   ));
}

#[test]
fn manifest_matches_catalog_exactly() {
   let m = ShowTimeoutDuration::manifest_v2();
   assert_eq!(m.base.id, "showTimeoutDuration");
   assert_eq!(m.base.name, "ShowTimeoutDuration");
   assert_eq!(
      m.base.description,
      "Shows how much longer a user's timeout will last, either in the timeout icon tooltip or next to it"
   );
   assert_eq!(m.base.authors, vec!["aerosstube"]);
   assert_eq!(m.base.tags, vec!["Servers", "Utility"]);
   assert!(!m.base.default_enabled);
   assert!(!m.base.requires_restart);
   assert!(m.base.dependencies.is_empty());
   assert_eq!(m.base.needs, vec![
      Grant::Gateway,
      Grant::IncomingMessage,
      Grant::Time,
      Grant::UiSurface
   ]);
   assert_eq!(m.needs_v2, vec![
      GrantV2::UiTapLayout,
      GrantV2::UiTapText,
      GrantV2::Timers
   ]);
   assert_eq!(m.gateway_events, vec![
      "GUILD_CREATE",
      "GUILD_MEMBER_UPDATE",
      "GUILD_MEMBER_LIST_UPDATE",
      "GUILD_MEMBERS_CHUNK",
   ]);
   assert!(m.hooks.contains(ImplementedHooks::GATEWAY_EVENT));
   assert!(m.hooks.contains(ImplementedHooks::UI_LAYOUT));
   assert!(m.hooks.contains(ImplementedHooks::TIMER_CALLBACK));
   assert_eq!(m.base.settings.len(), 1);
   let s = &m.base.settings[0];
   assert_eq!(s.key, "displayStyle");
   assert_eq!(s.label, "Display Style");
   assert!(!s.requires_restart);
   match &s.kind {
      SettingKind::Select(spec) => {
         assert_eq!(spec.default_val, "ssalggnikool");
         assert_eq!(spec.options, vec![
            SelectChoice {
               label: "In the Tooltip".to_owned(),
               value: "tooltip".to_owned(),
            },
            SelectChoice {
               label: "Next to the timeout icon".to_owned(),
               value: "ssalggnikool".to_owned(),
            },
         ]);
      },
      other => panic!("unexpected setting kind: {other:?}"),
   }
}

#[test]
fn parses_rfc3339_utc_offsets_fractions_and_leap_years() {
   assert_eq!(parse_rfc3339_utc_ms("1970-01-01T00:00:00Z"), Some(0));
   assert_eq!(parse_rfc3339_utc_ms("1970-01-01T00:00:01.25Z"), Some(1_250));
   assert_eq!(
      parse_rfc3339_utc_ms("1970-01-01T00:00:01.123456789Z"),
      Some(1_123)
   );
   assert_eq!(parse_rfc3339_utc_ms("1970-01-01T02:00:00+02:00"), Some(0));
   assert_eq!(parse_rfc3339_utc_ms("1969-12-31T18:30:00-05:30"), Some(0));
   assert_eq!(
      parse_rfc3339_utc_ms("1970-01-01T00:00:05+0000"),
      Some(5_000)
   );
   assert!(parse_rfc3339_utc_ms("2024-02-29T12:00:00Z").is_some());
   assert!(parse_rfc3339_utc_ms("2000-02-29T12:00:00Z").is_some());
   assert_eq!(parse_rfc3339_utc_ms("2023-02-29T12:00:00Z"), None);
   assert_eq!(parse_rfc3339_utc_ms("1900-02-29T12:00:00Z"), None);
   assert_eq!(parse_rfc3339_utc_ms("2024-13-01T00:00:00Z"), None);
   assert_eq!(parse_rfc3339_utc_ms("2024-01-32T00:00:00Z"), None);
   assert_eq!(parse_rfc3339_utc_ms("2024-01-01T24:00:00Z"), None);
   assert_eq!(parse_rfc3339_utc_ms("2024-01-01T00:60:00Z"), None);
   assert_eq!(parse_rfc3339_utc_ms("2024-01-01T00:00:60Z"), None);
   assert_eq!(parse_rfc3339_utc_ms("1969-12-31T23:59:59Z"), None);
   assert_eq!(parse_rfc3339_utc_ms("not-a-timestamp"), None);
   assert_eq!(parse_rfc3339_utc_ms("2024-01-01T00:00:00+24:00"), None);
}

#[test]
fn formats_remaining_durations_cleanly() {
   let min = 60_000u64;
   let hour = 60 * min;
   let day = 24 * hour;
   for (left, text) in [
      (2 * day + 4 * hour + 12 * min, "2d 4h"),
      (day + 30 * min, "1d"),
      (3 * hour + 5 * min, "3h 5m"),
      (2 * hour, "2h"),
      // Rounded up, so that a fresh timeout says its whole time.
      (45 * min - 1, "45m"),
      (hour - 1, "1h"),
      (1, "1m"),
   ] {
      assert_eq!(format_remaining_duration(left), text);
   }
}

#[test]
fn the_time_left_stands_in_the_member_list_and_by_the_name_in_chat() {
   let mut h = start();
   assert!(in_member_list(&mut h, THEO).is_empty());
   silence_theo(&mut h, r#""2026-01-01T00:45:00Z""#);

   let [UiLeafElement::Icon(clock), UiLeafElement::Text(time)] = &in_member_list(&mut h, THEO)[..]
   else {
      panic!("no clock and time");
   };
   assert_eq!(
      (clock.icon_name.as_str(), time.text.as_str()),
      ("Clock", "45m")
   );
   assert!(in_member_list(&mut h, MIA).is_empty());

   let author = TextContext::MessageAuthor;
   assert_eq!(
      in_chat(&mut h, MESSAGE, "Theo", author),
      "Theo (timeout 45m)"
   );
   assert_eq!(in_chat(&mut h, "300000000000000002", "Mia", author), "Mia");
   // Nobody told who wrote this one.
   assert_eq!(
      in_chat(&mut h, "300000000000000003", "Theo", author),
      "Theo"
   );
   assert_eq!(
      in_chat(&mut h, MESSAGE, "7:06 PM", TextContext::Unknown),
      "7:06 PM"
   );

   // The time goes on.
   h.host_mut().v1.unix_ms += 5 * 60_000;
   assert_eq!(
      in_chat(&mut h, MESSAGE, "Theo", author),
      "Theo (timeout 40m)"
   );

   // On another server and in groups people may talk.
   h.dispatch_ui(&node("channel-list-box", GUILD + 1));
   assert!(in_member_list(&mut h, THEO).is_empty());
   assert_eq!(in_chat(&mut h, MESSAGE, "Theo", author), "Theo");
   h.dispatch_ui(&node("channel-list-box", GUILD));
   assert!(!in_member_list(&mut h, THEO).is_empty());
   h.dispatch_ui(&node("dm-list-box", 0));
   assert!(in_member_list(&mut h, THEO).is_empty());
}

#[test]
fn in_the_tooltip_the_time_appears_on_hover() {
   let mut h = start();
   silence_theo(&mut h, r#""2026-01-01T00:45:00Z""#);
   h.set_setting("displayStyle", SettingValue::String("tooltip".to_owned()));
   let [UiLeafElement::IconButton(clock)] = &in_member_list(&mut h, THEO)[..] else {
      panic!("no clock");
   };
   assert_eq!(clock.tooltip.as_deref(), Some("Timed out, 45m left"));
   assert_eq!(
      in_chat(&mut h, MESSAGE, "Theo", TextContext::MessageAuthor),
      "Theo"
   );
}

#[test]
fn timeouts_from_before_the_start_come_with_the_member_list() {
   let mut h = start();
   let list = |items: &str| {
      gw(
         "GUILD_MEMBER_LIST_UPDATE",
         &format!(r#"{{"guild_id":"{GUILD}","ops":[{items}]}}"#),
      )
   };
   h.dispatch_gateway(&list(&format!(
      r#"{{"op":"SYNC","items":[{{"group":{{"id":"online"}}}},
         {{"member":{{"user":{{"id":"{THEO}"}},"communication_disabled_until":"2026-01-01T03:05:00Z"}}}},
         {{"member":{{"user":{{"id":"{MIA}"}},"communication_disabled_until":null}}}}]}}"#
   )));
   assert_eq!(in_member_list(&mut h, THEO).len(), 2);
   assert_eq!(h.plugin().tracked_timeout_count(), 1);

   // Says nothing about timeouts.
   h.dispatch_gateway(&list(&format!(
      r#"{{"op":"UPDATE","item":{{"member":{{"user":{{"id":"{THEO}"}}}}}}}}"#
   )));
   assert_eq!(h.plugin().tracked_timeout_count(), 1);
   h.dispatch_gateway(&list(&format!(
      r#"{{"op":"UPDATE","item":{{"member":{{"user":{{"id":"{THEO}"}},"communication_disabled_until":null}}}}}}"#
   )));
   assert_eq!(h.plugin().tracked_timeout_count(), 0);

   // Without the list Discord asks for the authors of the open channel.
   let member = format!(
      r#"{{"user":{{"id":"{MIA}"}},"communication_disabled_until":"2026-01-01T03:05:00Z"}}"#
   );
   let chunk = format!(r#"{{"guild_id":"{GUILD}","members":[{member}]}}"#);
   h.dispatch_gateway(&gw("GUILD_MEMBERS_CHUNK", &chunk));
   assert_eq!(in_member_list(&mut h, MIA).len(), 2);
}

#[test]
fn the_timer_runs_only_while_somebody_has_a_timeout() {
   let mut h = start();
   assert!(h.host().active_timers.is_empty());
   silence_theo(&mut h, r#""2025-12-31T23:59:59Z""#);
   assert_eq!(h.plugin().active_timer_id(), None);

   silence_theo(&mut h, r#""2026-01-01T00:45:00Z""#);
   let first = h.plugin().active_timer_id().unwrap();
   assert_eq!(h.host().active_timers.get(&first), Some(&(30_000, true)));
   silence_theo(&mut h, "null");
   assert_eq!(h.plugin().active_timer_id(), None);
   assert!(h.host().cancelled_timers.contains(&first));

   silence_theo(&mut h, r#""2026-01-01T00:45:00Z""#);
   let second = h.plugin().active_timer_id().unwrap();
   let refreshes = h.host().v1.refresh_requests;
   // The clock on the wall counts, not the one of the timer.
   h.dispatch_timer(second, 42_000);
   assert_eq!(h.host().v1.refresh_requests, refreshes + 1);
   assert_eq!(h.plugin().active_timer_id(), Some(second));
   h.host_mut().v1.unix_ms = parse_rfc3339_utc_ms("2026-01-01T00:45:00Z").unwrap();
   assert!(in_member_list(&mut h, THEO).is_empty());
   h.dispatch_timer(second, 42_000);
   assert!(h.host().active_timers.is_empty());

   silence_theo(&mut h, r#""2026-01-01T02:00:00Z""#);
   h.disable();
   assert!(h.host().active_timers.is_empty());
   assert_eq!(h.plugin().tracked_timeout_count(), 0);
   assert_eq!(h.plugin().cached_msg_author_count(), 0);
   assert!(h.host().ui_targets.is_empty());
   assert!(h.host().ui_text_scopes.is_empty());
}

#[test]
fn enforces_bounded_member_and_guild_caps() {
   let mut store = state::TimeoutStore::default();
   let now = 1_000_000u64;
   let expiry = "2030-01-01T00:00:00Z".to_owned();
   for i in 0..(MAX_MEMBERS + 50) {
      let member = state::MemberPayload {
         guild_id:                     None,
         user:                         None,
         user_id:                      Some(format!("{}", 200_000_000_000_000_000u64 + i as u64)),
         communication_disabled_until: Some(Some(expiry.clone())),
      };
      store.apply_member("100000000000000001", &member, now);
   }
   assert_eq!(store.len(), MAX_MEMBERS);

   for g in 0..(MAX_GUILDS + 20) {
      let guild = state::GuildCreatePayload {
         id:      Some(format!("{}", 300_000_000_000_000_000u64 + g as u64)),
         members: vec![state::MemberPayload {
            guild_id:                     None,
            user:                         None,
            user_id:                      Some("200000000000000001".to_owned()),
            communication_disabled_until: Some(Some(expiry.clone())),
         }],
      };
      store.apply_guild_create(&guild, now);
   }
   assert_eq!(store.guild_count(), MAX_GUILDS);
}

#[test]
fn ignores_unknown_gateway_events_without_parsing() {
   let mut h = TestHarnessV2::<ShowTimeoutDuration>::new();
   h.enable().expect("enable ok");
   h.dispatch_gateway(&gw("PRESENCE_UPDATE", "{not-json"));
   assert_eq!(h.plugin().tracked_timeout_count(), 0);
}

#[test]
fn guild_create_captures_timed_out_members_past_index_2048() {
   let mut members = Vec::with_capacity(MAX_MEMBERS + 51);
   for i in 0..(MAX_MEMBERS + 50) {
      let uid = 200_000_000_000_000_000u64 + i as u64;
      members.push(format!(
         r#"{{"user":{{"id":"{uid}"}},"communication_disabled_until":null}}"#
      ));
   }
   let late_uid = 200_000_000_000_999_999u64;
   members.push(format!(
      r#"{{"user":{{"id":"{late_uid}"}},"communication_disabled_until":"2030-01-01T00:00:00Z"}}"#
   ));
   let payload = format!(
      r#"{{"id":"100000000000000001","members":[{}]}}"#,
      members.join(",")
   );
   let parsed: state::GuildCreatePayload = serde_json::from_str(&payload).expect("valid json");
   assert_eq!(parsed.members.len(), 1);
   assert_eq!(
      parsed.members[0].resolved_user_id(),
      Some("200000000000999999")
   );
}

#[test]
fn an_event_about_something_else_leaves_the_timeout() {
   let mut h = start();
   silence_theo(&mut h, r#""2026-01-01T00:45:00Z""#);
   h.dispatch_gateway(&gw(
      "GUILD_MEMBER_UPDATE",
      &format!(r#"{{"guild_id":"{GUILD}","user":{{"id":"{THEO}"}},"nick":"Teddy"}}"#),
   ));
   assert_eq!(in_member_list(&mut h, THEO).len(), 2);
   assert!(h.plugin().active_timer_id().is_some());
   silence_theo(&mut h, "null");
   assert!(in_member_list(&mut h, THEO).is_empty());
}

#[test]
fn a_longer_timeout_shows_its_new_time() {
   let mut h = start();
   for (until, left) in [("00:45", "45m"), ("02:00", "2h"), ("00:10", "10m")] {
      silence_theo(&mut h, &format!(r#""2026-01-01T{until}:00Z""#));
      let name = in_chat(&mut h, MESSAGE, "Theo", TextContext::MessageAuthor);
      assert_eq!(name, format!("Theo (timeout {left})"));
   }
}
