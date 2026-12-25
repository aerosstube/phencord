//! Unit tests for `showHiddenThings`.

#![forbid(unsafe_code)]

use phencord_sdk::{
   GatewayEvent,
   Grant,
   GrantV2,
   ImplementedHooks,
   SettingKind,
   SettingValue,
   TextContext,
   UiElement,
   UiLeafElement,
   UiNodeSnapshot,
   UiOp,
   UiTextOp,
   UiTextSnapshot,
   Verdict,
   testing::TestHarnessV2,
};
use serde_json::{
   Value,
   json,
};

use crate::{
   MAX_MSG_AUTHORS,
   POLICY_SHOW_HIDDEN_MOD_VIEW,
   ShowHiddenThings,
   parse::parse_iso8601_unix_ms,
   store::{
      MAX_GUILDS,
      MAX_TIMEOUTS,
   },
};

const ALICE: u64 = 100_000_000_000_000_030;
const BOB: u64 = 100_000_000_000_000_031;
const OWLS: u64 = 200_000_000_000_000_030;
const FOXES: u64 = 200_000_000_000_000_031;
const MESSAGE: u64 = 300_000_000_000_000_030;
const UNTIL: &str = "2026-12-20T00:00:00Z";

fn gateway(h: &mut TestHarnessV2<ShowHiddenThings>, name: &str, payload: Value) {
   h.dispatch_gateway(&GatewayEvent {
      name:            name.to_owned(),
      payload_json:    payload.to_string(),
      current_user_id: None,
   });
}

/// A minute before `UNTIL`, with the plugin on.
fn harness() -> TestHarnessV2<ShowHiddenThings> {
   let mut h = TestHarnessV2::<ShowHiddenThings>::new();
   h.host_mut().v1.unix_ms = parse_iso8601_unix_ms(UNTIL).unwrap() - 60_000;
   h.enable().unwrap();
   h
}

fn node(h: &mut TestHarnessV2<ShowHiddenThings>, name: &str, number: Option<u64>) -> Vec<UiOp> {
   h.dispatch_ui(&UiNodeSnapshot {
      node_handle:        1,
      matched_target_idx: 0,
      id_name:            Some(name.to_owned()),
      id_number:          number,
      automation_id:      None,
      label:              None,
      child_count:        0,
      background_rgba:    None,
      view_id:            None,
      nearest_id:         None,
      ancestors:          Vec::new(),
   })
}

fn text(
   h: &mut TestHarnessV2<ShowHiddenThings>,
   context: TextContext,
   text: &str,
   id: &str,
) -> Vec<UiTextOp> {
   h.dispatch_ui_text(&UiTextSnapshot {
      matched_scope_idx: 0,
      text: text.to_owned(),
      context,
      has_plain_color: true,
      id_path: vec![id.to_owned()],
      ancestor_divs: 2,
      runs: Vec::new(),
   })
}

fn has_clock(ops: &[UiOp]) -> bool {
   // An icon that is not in a row takes the place of the name.
   matches!(ops, [UiOp::PushElement(UiElement::Row(row))]
      if matches!(&row.children[..], [UiLeafElement::Icon(icon)] if icon.icon_name == "Clock"))
}

fn tooltip(h: &mut TestHarnessV2<ShowHiddenThings>, name: &str) -> Vec<UiTextOp> {
   text(h, TextContext::Unknown, name, "mana-tooltip-of:4294967310")
}

fn says(what: &str) -> Vec<UiTextOp> {
   vec![UiTextOp::SetText(what.to_owned())]
}

#[test]
fn manifest_matches_catalog_exactly() {
   let m = ShowHiddenThings::manifest_v2();
   assert_eq!(m.base.abi_version, 2);
   assert_eq!(m.base.id, "showHiddenThings");
   assert_eq!(m.base.name, "ShowHiddenThings");
   assert_eq!(
      m.base.description,
      "Displays various hidden & moderator-only things regardless of permissions."
   );
   assert_eq!(m.base.authors, vec!["aerosstube"]);
   assert_eq!(m.base.tags, vec!["Servers", "Utility"]);
   assert!(!m.base.default_enabled);
   assert!(!m.base.requires_restart);
   let keys: Vec<&str> = m.base.settings.iter().map(|s| s.key.as_str()).collect();
   assert_eq!(keys, ["showTimeouts", "showInvitesPaused", "showModView"]);
   assert!(
      m.base
         .settings
         .iter()
         .all(|s| s.kind == SettingKind::Bool(true) && !s.requires_restart)
   );
   assert_eq!(m.base.needs, vec![
      Grant::Gateway,
      Grant::IncomingMessage,
      Grant::Time,
      Grant::UiSurface
   ]);
   assert!(m.needs_v2.contains(&GrantV2::ClientPolicy));
   // Discord has the menu item, one more of our own would stand next to it.
   assert!(!m.needs_v2.contains(&GrantV2::ContextMenus));
   assert!(!m.hooks.contains(ImplementedHooks::MENU_CONTRIBUTOR));
}

#[test]
fn reads_the_time_of_discord() {
   assert_eq!(
      parse_iso8601_unix_ms(UNTIL),
      parse_iso8601_unix_ms("2026-12-20T00:00:00.000+00:00")
   );
   for wrong in [
      "",
      "invalid",
      "2026-13-01T00:00:00Z",
      "2026-12-20T00:00:00+05:00",
   ] {
      assert_eq!(parse_iso8601_unix_ms(wrong), None, "{wrong}");
   }
}

#[test]
fn timed_out_people_are_marked_in_the_list_and_in_chat() {
   let mut h = harness();
   let author = json!({ "id": MESSAGE.to_string(), "author": { "id": ALICE.to_string() } });
   assert_eq!(h.dispatch_incoming(&author.to_string()), Verdict::Pass);
   node(&mut h, "channel-list-box", Some(OWLS));
   let name = format!("message-author-{MESSAGE}");
   let marked = |h: &mut TestHarnessV2<ShowHiddenThings>| {
      let in_list = has_clock(&node(h, "member", Some(ALICE)));
      let in_chat = text(h, TextContext::MessageAuthor, "Alice", &name);
      assert_eq!(
         in_chat,
         if in_list {
            says("Alice (timed out)")
         } else {
            Vec::new()
         }
      );
      in_list
   };
   assert!(!marked(&mut h));

   // The list of members is where Discord tells about most people.
   let member = |until: Value| json!({ "user": { "id": ALICE.to_string() }, "communication_disabled_until": until });
   gateway(
      &mut h,
      "GUILD_MEMBER_LIST_UPDATE",
      json!({
         "guild_id": OWLS.to_string(),
         "ops": [{ "op": "SYNC", "items": [{ "group": { "id": "online" } }, { "member": member(json!(UNTIL)) }] }]
      }),
   );
   assert!(marked(&mut h));
   assert!(node(&mut h, "member", Some(BOB)).is_empty());
   // Without the list Discord asks for the authors of the open channel.
   let chunk = |until: Value| json!({ "guild_id": OWLS.to_string(), "members": [member(until)] });
   gateway(&mut h, "GUILD_MEMBERS_CHUNK", chunk(Value::Null));
   assert!(!marked(&mut h));
   gateway(&mut h, "GUILD_MEMBERS_CHUNK", chunk(json!(UNTIL)));
   assert!(marked(&mut h));

   // Another server and direct messages do not know about it.
   node(&mut h, "channel-list-box", Some(FOXES));
   assert!(!marked(&mut h));
   node(&mut h, "dm-list-box", None);
   assert!(!marked(&mut h));
   node(&mut h, "channel-list-box", Some(OWLS));

   // Nothing about the timeout leaves it, `null` ends it.
   let mut update = json!({ "guild_id": OWLS.to_string(), "user": { "id": ALICE.to_string() } });
   gateway(&mut h, "GUILD_MEMBER_UPDATE", update.clone());
   assert!(marked(&mut h));
   update["communication_disabled_until"] = Value::Null;
   gateway(&mut h, "GUILD_MEMBER_UPDATE", update.clone());
   assert!(!marked(&mut h));
   assert!(h.host().active_timers.is_empty());

   // The time ends it as well, and the timer takes the mark away.
   update["communication_disabled_until"] = json!(UNTIL);
   gateway(&mut h, "GUILD_MEMBER_UPDATE", update);
   assert!(marked(&mut h));
   let timer = h.plugin().timer.unwrap();
   h.host_mut().v1.unix_ms += 61_000;
   assert!(!marked(&mut h));
   h.dispatch_timer(timer, 0);
   assert_eq!(h.plugin().timer, None);
}

#[test]
fn servers_with_paused_invites_say_so_in_their_tooltip() {
   let mut h = harness();
   let owls = |more: Value| {
      let mut guild = json!({ "id": OWLS.to_string() });
      guild
         .as_object_mut()
         .unwrap()
         .extend(more.as_object().unwrap().clone());
      guild
   };
   gateway(
      &mut h,
      "READY",
      json!({ "guilds": [
         { "id": OWLS.to_string(), "properties": { "name": "Night Owls", "features": ["INVITES_DISABLED"] } },
         { "id": FOXES.to_string(), "properties": { "name": "Foxes", "features": [] } }
      ] }),
   );
   assert_eq!(
      tooltip(&mut h, "Night Owls"),
      says("Night Owls (invites paused)")
   );
   assert_eq!(
      tooltip(&mut h, "Night Owls (3 members)"),
      says("(invites paused) Night Owls (3 members)")
   );
   assert!(tooltip(&mut h, "Foxes").is_empty());
   assert!(text(&mut h, TextContext::Unknown, "Night Owls", "guild-header").is_empty());

   gateway(&mut h, "GUILD_UPDATE", owls(json!({ "features": [] })));
   assert!(tooltip(&mut h, "Night Owls").is_empty());
   // A pause that ends by itself.
   let pause = json!({ "incidents_data": { "invites_disabled_until": UNTIL } });
   gateway(&mut h, "GUILD_UPDATE", owls(pause.clone()));
   assert_eq!(
      tooltip(&mut h, "Night Owls"),
      says("Night Owls (invites paused)")
   );
   gateway(
      &mut h,
      "GUILD_UPDATE",
      owls(json!({ "incidents_data": null })),
   );
   assert!(tooltip(&mut h, "Night Owls").is_empty());
   gateway(&mut h, "GUILD_UPDATE", owls(pause));
   h.host_mut().v1.unix_ms += 61_000;
   assert!(tooltip(&mut h, "Night Owls").is_empty());

   // Nobody can tell two servers with one name apart.
   gateway(
      &mut h,
      "GUILD_UPDATE",
      owls(json!({ "features": ["INVITES_DISABLED"] })),
   );
   assert!(!tooltip(&mut h, "Night Owls").is_empty());
   gateway(
      &mut h,
      "GUILD_CREATE",
      json!({ "id": FOXES.to_string(), "name": "Night Owls" }),
   );
   assert!(tooltip(&mut h, "Night Owls").is_empty());
   gateway(&mut h, "GUILD_DELETE", json!({ "id": FOXES.to_string() }));
   assert!(!tooltip(&mut h, "Night Owls").is_empty());
}

#[test]
fn settings_choose_the_marks_and_nothing_stays_when_it_is_off() {
   let mut h = harness();
   assert_eq!(h.host().ui_targets.len(), 3);
   assert_eq!(h.host().ui_text_scopes.len(), 2);
   let policy = |h: &TestHarnessV2<ShowHiddenThings>| h.host().wave3_client_policy.unwrap().0;
   assert_eq!(policy(&h), POLICY_SHOW_HIDDEN_MOD_VIEW);
   h.set_setting("showModView", SettingValue::Bool(false));
   assert_eq!(policy(&h), 0);
   h.set_setting("showTimeouts", SettingValue::Bool(false));
   assert!(h.host().ui_targets.is_empty());
   assert_eq!(h.host().ui_text_scopes.len(), 1);
   h.set_setting("showInvitesPaused", SettingValue::Bool(false));
   assert!(h.host().ui_text_scopes.is_empty());

   for key in ["showModView", "showTimeouts", "showInvitesPaused"] {
      h.set_setting(key, SettingValue::Bool(true));
   }
   gateway(
      &mut h,
      "GUILD_CREATE",
      json!({ "id": OWLS.to_string(), "members": [
         { "user": { "id": ALICE.to_string() }, "communication_disabled_until": UNTIL }
      ] }),
   );
   assert_eq!(h.host().active_timers.len(), 1);
   h.disable();
   assert_eq!(policy(&h), 0);
   assert!(h.host().ui_targets.is_empty());
   assert!(h.host().ui_text_scopes.is_empty());
   assert!(h.host().active_timers.is_empty());
   assert_eq!(h.plugin().store.sizes(), (0, 0));
}

#[test]
fn remembers_a_limited_number_of_things() {
   let mut h = harness();
   for i in 0..(MAX_GUILDS + 5) as u64 {
      gateway(
         &mut h,
         "GUILD_CREATE",
         json!({ "id": (OWLS + i).to_string() }),
      );
   }
   for i in 0..(MAX_TIMEOUTS + 5) as u64 {
      gateway(
         &mut h,
         "GUILD_MEMBER_UPDATE",
         json!({ "guild_id": OWLS.to_string(), "user": { "id": (ALICE + i).to_string() }, "communication_disabled_until": UNTIL }),
      );
   }
   for i in 0..(MAX_MSG_AUTHORS + 5) as u64 {
      let message =
         json!({ "id": (MESSAGE + i).to_string(), "author": { "id": ALICE.to_string() } });
      h.dispatch_incoming(&message.to_string());
   }
   assert_eq!(h.plugin().store.sizes(), (MAX_GUILDS, MAX_TIMEOUTS));
   assert_eq!(h.plugin().msg_authors.len(), MAX_MSG_AUTHORS);
}

#[test]
fn a_mark_comes_at_once_and_lasts_as_long_as_the_newest_timeout() {
   let mut h = harness();
   node(&mut h, "channel-list-box", Some(OWLS));
   let until = |until: &str| json!({ "guild_id": OWLS.to_string(), "user": { "id": ALICE.to_string() }, "communication_disabled_until": until });
   let refreshed = h.host().v1.refresh_requests;
   gateway(&mut h, "GUILD_MEMBER_UPDATE", until(UNTIL));
   assert_eq!(h.host().v1.refresh_requests, refreshed + 1);
   gateway(&mut h, "GUILD_MEMBER_UPDATE", until("2026-12-20T01:00:00Z"));
   h.host_mut().v1.unix_ms += 61_000;
   assert!(has_clock(&node(&mut h, "member", Some(ALICE))));

   // Discord tells everything anew when it signs in.
   gateway(
      &mut h,
      "READY",
      json!({ "guilds": [{ "id": OWLS.to_string() }] }),
   );
   assert!(node(&mut h, "member", Some(ALICE)).is_empty());
}

#[test]
fn long_or_unnamed_paused_servers_do_not_mark_unrelated_tooltips() {
   let mut h = harness();
   // 70 Cyrillic letters and 100 emoji both fit Discord's 100-char guild name
   // cap.
   let cyrillic = "Я".repeat(70);
   let emoji = "🔥".repeat(100);
   assert!(cyrillic.len() > 128 && emoji.len() == 400);

   gateway(
      &mut h,
      "READY",
      json!({ "guilds": [
         { "id": OWLS.to_string(), "properties": { "name": cyrillic, "features": ["INVITES_DISABLED"] } },
         { "id": FOXES.to_string(), "properties": { "name": emoji, "features": ["INVITES_DISABLED"] } }
      ] }),
   );
   assert_eq!(
      tooltip(&mut h, &cyrillic),
      says(&format!("(invites paused) {cyrillic}"))
   );
   assert_eq!(
      tooltip(&mut h, &format!("(3 members) {cyrillic}")),
      says(&format!("(invites paused) (3 members) {cyrillic}"))
   );
   assert_eq!(
      tooltip(&mut h, &emoji),
      says(&format!("(invites paused) {emoji}"))
   );
   assert!(tooltip(&mut h, "Mute").is_empty());

   // A paused guild whose name never arrived must never match unrelated
   // tooltips.
   gateway(
      &mut h,
      "GUILD_UPDATE",
      json!({ "id": (FOXES + 1).to_string(), "features": ["INVITES_DISABLED"] }),
   );
   assert!(tooltip(&mut h, "Mute").is_empty());
   assert!(tooltip(&mut h, "").is_empty());
   assert!(tooltip(&mut h, " (3 members)").is_empty());
}
