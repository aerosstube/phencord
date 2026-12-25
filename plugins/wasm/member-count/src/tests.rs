//! Unit tests ported from `ui_rendering_a/tests_b.rs` plus streaming/bounds
//! tests.

use phencord_sdk::{
   GatewayEvent,
   GrantV2,
   ImplementedHooks,
   PluginV2,
   SettingValue,
   TextContext,
   UiTextOp,
   UiTextSnapshot,
   testing::TestHarnessV2,
};
use serde_json::{
   Value,
   json,
};

use super::*;

fn gw(name: &str, payload: serde_json::Value) -> GatewayEvent {
   GatewayEvent {
      name:            name.to_owned(),
      payload_json:    payload.to_string(),
      current_user_id: None,
   }
}

fn start() -> TestHarnessV2<MemberCount> {
   let mut h = TestHarnessV2::<MemberCount>::new();
   h.enable().unwrap();
   h
}

fn node(id_name: &str, id_number: Option<u64>) -> UiNodeSnapshot {
   UiNodeSnapshot {
      node_handle: 0,
      matched_target_idx: 0,
      id_name: Some(id_name.to_owned()),
      id_number,
      automation_id: None,
      label: None,
      child_count: 2,
      background_rgba: None,
      view_id: None,
      nearest_id: None,
      ancestors: Vec::new(),
   }
}

/// The words above the member list.
fn above_list(h: &mut TestHarnessV2<MemberCount>) -> Vec<String> {
   let UiOp::InsertElement(UiInsert {
      index: 1,
      element: UiElement::Row(row),
   }) = (match h.dispatch_ui(&node("member-list-aside", None)).pop() {
      Some(op) => op,
      None => return Vec::new(),
   })
   else {
      panic!("not above the list");
   };
   row.children
      .into_iter()
      .filter_map(|child| {
         match child {
            UiLeafElement::Text(word) => (!word.text.is_empty()).then_some(word.text),
            other => panic!("{other:?}"),
         }
      })
      .collect()
}

/// What a tooltip that says `text` says in the end.
fn tooltip(h: &mut TestHarnessV2<MemberCount>, text: &str) -> String {
   let snap = UiTextSnapshot {
      matched_scope_idx: 0,
      text:              text.to_owned(),
      context:           TextContext::Unknown,
      has_plain_color:   true,
      id_path:           vec!["mana-tooltip-of:1798837061688761481".to_owned()],
      ancestor_divs:     5,
      runs:              Vec::new(),
   };
   match &h.dispatch_ui_text(&snap)[..] {
      [] => text.to_owned(),
      [UiTextOp::SetText(text)] => text.clone(),
      other => panic!("{other:?}"),
   }
}

#[test]
fn manifest_v2_matches_native() {
   let manifest = <MemberCount as PluginV2>::manifest_v2();
   assert_eq!(manifest.base.id, "memberCount");
   assert_eq!(manifest.base.abi_version, 2);
   assert_eq!(manifest.needs_v2, vec![
      GrantV2::SettingsPanelSnapshot,
      GrantV2::UiTapLayout,
      GrantV2::UiTapText
   ]);
   for hook in [
      ImplementedHooks::GATEWAY_EVENT,
      ImplementedHooks::UI_LAYOUT,
      ImplementedHooks::UI_TEXT,
   ] {
      assert!(manifest.hooks.contains(hook));
   }
   for event in ["READY", "GUILD_CREATE", "GUILD_MEMBER_LIST_UPDATE"] {
      assert!(manifest.gateway_events.contains(&event.to_owned()));
   }
   assert_eq!(
      format_member_count_summary(Some(1234), 56789, Some(12), true),
      "1,234 Online \u{2022} 56,789 Members \u{2022} 12 In Voice"
   );
}

#[test]
fn long_numbers_are_shortened() {
   for (n, text) in [
      (0, "0"),
      (999, "999"),
      (1_005, "1,005"),
      (99_999, "99,999"),
      (123_999, "123K"),
      (1_290_000, "1.2M"),
   ] {
      assert_eq!(short(n), text);
   }
}

#[test]
fn counts_of_the_open_server_stand_above_the_member_list() {
   let mut h = start();
   h.dispatch_gateway(&gw(
      "READY",
      json!({ "guilds": [
         { "id": "1", "properties": { "name": "Lab" }, "member_count": 100 },
         { "id": "2", "properties": { "name": "Home" }, "member_count": 3 }
      ] }),
   ));
   assert!(above_list(&mut h).is_empty(), "nobody knows what is open");
   h.dispatch_ui(&node("channel-list-box", Some(1)));
   // Discord has not told yet how many are online.
   assert_eq!(above_list(&mut h), ["100 Members"]);

   let mut refreshes = h.host().v1.refresh_requests;
   let mut tell = |h: &mut TestHarnessV2<MemberCount>, name: &str, payload: Value, new: usize| {
      h.dispatch_gateway(&gw(name, payload));
      refreshes += new;
      assert_eq!(h.host().v1.refresh_requests, refreshes, "{name}");
   };
   let list = json!({ "guild_id": "1", "id": "everyone", "online_count": 37, "member_count": 120 });
   tell(&mut h, "GUILD_MEMBER_LIST_UPDATE", list.clone(), 1);
   tell(&mut h, "GUILD_MEMBER_LIST_UPDATE", list, 0);
   let voice = |guild: &str, channel: Value| json!({ "voice_states": [{ "guild_id": guild, "user_id": "8", "channel_id": channel }] });
   tell(
      &mut h,
      "VOICE_STATE_UPDATE_BATCH",
      voice("1", json!("9")),
      1,
   );
   tell(
      &mut h,
      "VOICE_STATE_UPDATE_BATCH",
      voice("2", json!("9")),
      0,
   );
   assert_eq!(above_list(&mut h), [
      "37 Online",
      "120 Members",
      "1 In Voice"
   ]);
   h.set_setting("voiceActivity", SettingValue::Bool(false));
   assert_eq!(above_list(&mut h), ["37 Online", "120 Members"]);

   h.dispatch_ui(&node("channel-list-box", Some(2)));
   assert_eq!(above_list(&mut h), ["3 Members"]);
   // A group has a list, too.
   h.dispatch_ui(&node("dm-list-box", None));
   assert!(above_list(&mut h).is_empty());
}

#[test]
fn the_tooltip_of_a_server_tells_its_counts() {
   let mut h = start();
   h.dispatch_gateway(&gw(
      "READY",
      json!({ "guilds": [
         { "id": "1", "name": "Lab", "member_count": 1200, "approximate_presence_count": 40 },
         { "id": "2", "name": "Home", "member_count": 3 },
         { "id": "3", "name": "Twin", "member_count": 4 },
         { "id": "4", "name": "Twin", "member_count": 5 },
         { "id": "5", "name": "A name that fills both lines of the tooltip", "member_count": 6 }
      ] }),
   ));
   assert_eq!(tooltip(&mut h, "Lab"), "Lab (40 of 1,200 online)");
   assert_eq!(tooltip(&mut h, "Home"), "Home (3 members)");
   assert_eq!(tooltip(&mut h, "Twin"), "Twin", "which one?");
   assert_eq!(tooltip(&mut h, "Add a Server"), "Add a Server");
   assert_eq!(
      tooltip(&mut h, "A name that fills both lines of the tooltip"),
      "(6 members) A name that fills both lines of the tooltip"
   );

   // A server that gets another name.
   h.dispatch_gateway(&gw("GUILD_UPDATE", json!({ "id": "1", "name": "Den" })));
   assert_eq!(tooltip(&mut h, "Den"), "Den (40 of 1,200 online)");
   assert_eq!(tooltip(&mut h, "Lab"), "Lab");
}

#[test]
fn settings_choose_the_places_and_nothing_stays_when_it_is_off() {
   let mut h = start();
   assert_eq!(h.host().ui_targets.len(), 3);
   assert_eq!(h.host().ui_text_scopes.len(), 1);
   h.set_setting("toolTip", SettingValue::Bool(false));
   h.set_setting("memberList", SettingValue::Bool(false));
   assert!(h.host().ui_targets.is_empty() && h.host().ui_text_scopes.is_empty());
   h.set_setting("toolTip", SettingValue::Bool(true));
   h.set_setting("memberList", SettingValue::Bool(true));
   h.dispatch_gateway(&gw(
      "GUILD_CREATE",
      json!({ "id": "1", "name": "Lab", "member_count": 5 }),
   ));
   h.dispatch_ui(&node("channel-list-box", Some(1)));
   assert_eq!(above_list(&mut h), ["5 Members"]);

   h.disable();
   assert!(h.host().ui_targets.is_empty() && h.host().ui_text_scopes.is_empty());
   assert!(h.host().panel_snapshots.is_empty());
   assert_eq!(h.plugin().guild_count(), 0);
}

fn row(h: &TestHarnessV2<MemberCount>) -> String {
   let mut rows = h.plugin().live_member_counts_snapshot(true);
   assert_eq!(rows.len(), 1);
   rows.remove(0).1
}

#[test]
fn member_count_takes_voice_from_supplemental_and_online_from_member_list() {
   let mut h = start();
   h.dispatch_gateway(&gw(
      "READY",
      json!({ "guilds": [{ "id": "1", "properties": { "name": "Lab" }, "member_count": 100 }] }),
   ));
   h.dispatch_gateway(&gw(
      "READY_SUPPLEMENTAL",
      json!({ "guilds": [{ "id": "1", "voice_states": [
         { "user_id": "7", "channel_id": "11" },
         { "user_id": "8", "channel_id": "11" }
      ] }] }),
   ));
   assert_eq!(row(&h), "100 Members \u{2022} 2 In Voice");

   h.dispatch_gateway(&gw(
      "GUILD_MEMBER_LIST_UPDATE",
      json!({ "guild_id": "1", "id": "everyone", "online_count": 37, "member_count": 120 }),
   ));
   // A channel's own list sets online, never the guild total.
   h.dispatch_gateway(&gw(
      "GUILD_MEMBER_LIST_UPDATE",
      json!({ "guild_id": "1", "id": "2441256", "online_count": 30, "member_count": 50 }),
   ));
   h.dispatch_gateway(&gw(
      "VOICE_STATE_UPDATE_BATCH",
      json!({ "voice_states": [{ "guild_id": "1", "user_id": "8", "channel_id": null }] }),
   ));
   assert_eq!(
      row(&h),
      "30 Online \u{2022} 120 Members \u{2022} 1 In Voice"
   );
   // The server is not open any more.
   h.dispatch_gateway(&gw(
      "PASSIVE_UPDATE_V2",
      json!({ "guild_id": "1", "removed_voice_states": ["7"],
         "updated_voice_states": [{ "user_id": "5", "channel_id": "11" }, { "user_id": "6", "channel_id": "11" }] }),
   ));
   assert_eq!(h.plugin().total_voice_users(), 2);

   h.dispatch_gateway(&gw(
      "GUILD_DELETE",
      json!({ "id": "1", "unavailable": true }),
   ));
   assert_eq!(h.plugin().guild_count(), 1, "an outage");
   h.dispatch_gateway(&gw("GUILD_DELETE", json!({ "id": "1" })));
   assert_eq!(h.plugin().guild_count(), 0);
   assert_eq!(h.plugin().total_voice_users(), 0);
}

#[test]
fn a_server_that_comes_back_keeps_how_many_are_online() {
   let mut h = start();
   let mut server =
      json!({ "id": "1", "name": "Lab", "member_count": 100, "approximate_presence_count": 37 });
   h.dispatch_gateway(&gw("GUILD_CREATE", server.clone()));
   server["member_count"] = json!(101);
   server["approximate_presence_count"] = Value::Null;
   h.dispatch_gateway(&gw("GUILD_CREATE", server));
   assert_eq!(
      row(&h),
      "37 Online \u{2022} 101 Members \u{2022} 0 In Voice"
   );
}

#[test]
fn streaming_presences_ignores_unrelated_events_and_bounds_caches() {
   let mut h = start();
   // Unrelated event with invalid JSON is filtered before Deserialize.
   h.dispatch_gateway(&GatewayEvent {
      name:            "MESSAGE_CREATE".to_owned(),
      payload_json:    "{not json".to_owned(),
      current_user_id: None,
   });
   assert_eq!(h.plugin().guild_count(), 0);

   // Streaming presence counter counts online/idle/dnd and skips offline.
   h.dispatch_gateway(&gw(
      "GUILD_CREATE",
      json!({
          "id": "55",
          "name": "Stream",
          "member_count": 10,
          "presences": [
              { "status": "online", "extra": { "huge": [1, 2, 3] } },
              { "status": "idle" },
              { "status": "offline" },
              { "status": "dnd" }
          ]
      }),
   ));
   assert_eq!(h.plugin().live_member_counts_snapshot(false), vec![(
      "Stream".to_owned(),
      "3 Online \u{2022} 10 Members".to_owned()
   )]);

   // Guild cache is FIFO-bounded at MAX_GUILDS.
   for i in 0..(MAX_GUILDS + 25) {
      h.dispatch_gateway(&gw(
         "GUILD_CREATE",
         json!({ "id": i.to_string(), "member_count": 1 }),
      ));
   }
   assert_eq!(h.plugin().guild_count(), MAX_GUILDS);

   // Voice users per guild are bounded at MAX_VOICE_USERS_PER_GUILD.
   let target = (MAX_GUILDS + 24).to_string();
   for u in 0..(MAX_VOICE_USERS_PER_GUILD + 10) {
      h.dispatch_gateway(&gw(
         "VOICE_STATE_UPDATE",
         json!({ "guild_id": target, "user_id": u.to_string(), "channel_id": "999" }),
      ));
   }
   assert_eq!(h.plugin().total_voice_users(), MAX_VOICE_USERS_PER_GUILD);
}

#[test]
fn publishes_panel_snapshots_clears_on_reconnect_ready_and_handles_null_arrays() {
   let mut h = start();
   let panel = |h: &TestHarnessV2<MemberCount>| -> Value {
      serde_json::from_str(&h.host().panel_snapshots[PANEL_ID]).unwrap()
   };
   // Explicit null arrays deserialize cleanly instead of failing.
   h.dispatch_gateway(&gw("READY", json!({ "guilds": null })));
   h.dispatch_gateway(&gw("READY_SUPPLEMENTAL", json!({ "guilds": null })));
   h.dispatch_gateway(&gw(
      "VOICE_STATE_UPDATE_BATCH",
      json!({ "voice_states": null }),
   ));
   assert_eq!(panel(&h)["rows"], json!([]));

   h.dispatch_gateway(&gw(
      "READY",
      json!({ "guilds": [{ "id": "1", "name": "Old", "member_count": 5, "voice_states": null }] }),
   ));
   // Reconnect READY replaces stale guilds and publishes fresh snapshot rows.
   h.dispatch_gateway(&gw(
      "READY",
      json!({ "guilds": [{ "id": "2", "name": "New", "member_count": 42, "approximate_presence_count": 7 }] }),
   ));
   assert_eq!(panel(&h)["voiceActivity"], true);
   assert_eq!(
      panel(&h)["rows"],
      json!(["New: 7 Online \u{2022} 42 Members \u{2022} 0 In Voice"])
   );
   // Toggling voiceActivity updates the published panel snapshot.
   h.set_setting("voiceActivity", SettingValue::Bool(false));
   assert_eq!(panel(&h)["voiceActivity"], false);
   assert_eq!(
      panel(&h)["rows"],
      json!(["New: 7 Online \u{2022} 42 Members"])
   );
}
