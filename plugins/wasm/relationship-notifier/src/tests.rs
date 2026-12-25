//! Unit tests for `RelationshipNotifier` (`relationshipNotifier`).

use std::collections::HashSet;

use phencord_sdk::{
   Cx,
   GatewayEvent,
   Grant,
   testing::{
      MockHost,
      TestHarness,
      TestHarnessV2,
   },
};
use serde_json::{
   Value,
   json,
};

use super::*;
use crate::store_codec::{
   MAX_SHARD_VALUE_BYTES,
   MAX_STORE_KEYS,
   MAX_STORE_TOTAL_BUDGET,
   META_KEY,
};

fn gw_event(name: &str, payload: Value) -> GatewayEvent {
   GatewayEvent {
      name:            name.to_owned(),
      payload_json:    payload.to_string(),
      current_user_id: Some("42".to_owned()),
   }
}

#[test]
fn manifest_matches_native_spec_and_settings() {
   let manifest = RelationshipNotifier::manifest();
   assert_eq!(manifest.id, "relationshipNotifier");
   assert_eq!(manifest.name, "RelationshipNotifier");
   assert_eq!(
      manifest.description,
      "Notifies you when a friend, group chat, or server removes you."
   );
   assert_eq!(manifest.authors, vec!["aerosstube"]);
   assert_eq!(manifest.tags, vec!["Friends", "Notifications"]);
   assert!(!manifest.default_enabled);
   assert!(!manifest.requires_restart);
   assert_eq!(manifest.needs, vec![
      Grant::LocalStore,
      Grant::Notifications,
      Grant::Gateway,
      Grant::Time
   ]);
   let keys: Vec<&str> = manifest.settings.iter().map(|s| s.key.as_str()).collect();
   assert_eq!(keys, vec![
      "offlineRemovals",
      "friends",
      "friendRequestCancels",
      "servers",
      "groups",
   ]);
}

#[test]
fn relationship_notifier_diffs_snapshots_and_honors_all_settings() {
   let mut prev = RelationshipSnapshot::default();
   prev.friends.insert("u1".into(), "Alice".into());
   prev.friends.insert("u2".into(), "Bob".into());
   prev.incoming_requests.insert("u3".into(), "Charlie".into());
   prev.incoming_requests.insert("u4".into(), "Dana".into());
   prev.guilds.insert("g1".into(), "Rust Guild".into());
   prev.groups.insert("gr1".into(), "Weekend Squad".into());

   let mut current = RelationshipSnapshot::default();
   current.friends.insert("u2".into(), "Bob".into());
   current.friends.insert("u3".into(), "Charlie".into());

   let defaults = RelationshipNotifierSettings::default();
   let events = diff_relationship_snapshots(&prev, &current, &HashSet::new(), false, defaults);
   assert_eq!(events.len(), 4);
   assert!(
      events
         .iter()
         .any(|e| e.kind == RelationshipRemovalKind::FriendRemoved && e.id == "u1")
   );
   assert!(
      events
         .iter()
         .any(|e| e.kind == RelationshipRemovalKind::FriendRequestCancelled && e.id == "u4")
   );
   assert!(
      events
         .iter()
         .any(|e| e.kind == RelationshipRemovalKind::ServerRemoved && e.id == "g1")
   );
   assert!(
      events
         .iter()
         .any(|e| e.kind == RelationshipRemovalKind::GroupRemoved && e.id == "gr1")
   );

   // Manual removals are suppressed.
   let mut manual = HashSet::new();
   manual.insert("u1".to_owned());
   manual.insert("g1".to_owned());
   assert_eq!(
      diff_relationship_snapshots(&prev, &current, &manual, false, defaults).len(),
      2
   );

   // `offlineRemovals = false` suppresses offline diff completely.
   let no_offline = RelationshipNotifierSettings {
      offline_removals: false,
      ..defaults
   };
   assert!(
      diff_relationship_snapshots(&prev, &current, &HashSet::new(), true, no_offline).is_empty()
   );

   // Category toggles filter selectively.
   let filtered = RelationshipNotifierSettings {
      offline_removals: false,
      friends: false,
      servers: false,
      ..defaults
   };
   let events_filtered =
      diff_relationship_snapshots(&prev, &current, &HashSet::new(), false, filtered);
   assert_eq!(events_filtered.len(), 2);
   assert!(events_filtered.iter().all(|e| {
      matches!(
         e.kind,
         RelationshipRemovalKind::FriendRequestCancelled | RelationshipRemovalKind::GroupRemoved
      )
   }));

   // Stateful sync + manual removal + toast notifications.
   let mut plugin = RelationshipNotifier::default();
   let mut host = MockHost::for_plugin::<RelationshipNotifier>();
   host.set_bool("offlineRemovals", false);
   host.set_bool("friends", false);
   host.set_bool("servers", false);
   {
      let mut cx = Cx::new(&mut host);
      plugin.enable(&mut cx).expect("enable");
      assert!(plugin.sync_snapshot(&mut cx, "42", prev, false).is_empty());
      plugin.mark_manual_removal("42", "g1");
      let synced = plugin.sync_snapshot(&mut cx, "42", current, false);
      assert_eq!(synced.len(), 2);
      plugin.disable(&mut cx);
   }
   assert_eq!(host.toasts.len(), 1);
}

#[test]
fn a_card_names_everybody_who_is_gone() {
   use RelationshipRemovalKind::{
      FriendRemoved,
      FriendRequestCancelled,
      GroupRemoved,
      ServerRemoved,
   };
   let card = |gone: &[(RelationshipRemovalKind, &str)]| {
      let event = |&(kind, name): &(RelationshipRemovalKind, &str)| {
         RelationshipRemovalEvent {
            kind,
            id: name.to_owned(),
            name: name.to_owned(),
            offline: false,
            title: format!("{kind:?}"),
            body: format!("{name} is gone."),
         }
      };
      let events: Vec<_> = gone.iter().map(event).collect();
      removal_card(&events.iter().collect::<Vec<_>>())
   };
   let says = |title: &str, body: &str| (title.to_owned(), body.to_owned());

   let one = card(&[(ServerRemoved, "Rust")]);
   assert_eq!(one, says("ServerRemoved", "Rust is gone."));
   let friends = card(&[(FriendRemoved, "Kai"), (FriendRemoved, "Leo")]);
   let words = "Kai and Leo removed you as a friend.";
   assert_eq!(friends, says("2 Friends Removed", words));
   let requests = card(&[
      (FriendRequestCancelled, "Kai"),
      (FriendRequestCancelled, "Leo"),
   ]);
   let words = "Friend requests with Kai and Leo were cancelled.";
   assert_eq!(requests, says("2 Friend Requests Cancelled", words));
   let servers = card(&["A", "B", "C"].map(|name| (ServerRemoved, name)));
   let words = "You were removed from the servers A, B and C.";
   assert_eq!(servers, says("Removed From 3 Servers", words));
   let groups = card(&[(GroupRemoved, "A"), (GroupRemoved, "B")]);
   let words = "You were removed from the groups A and B.";
   assert_eq!(groups, says("Removed From 2 Groups", words));
   let mixed = card(&[
      (GroupRemoved, "Trip"),
      (FriendRemoved, "Nora"),
      (ServerRemoved, "Night Ferry"),
      (FriendRemoved, "Kai"),
   ]);
   let words = "Friends: Nora and Kai. Servers: Night Ferry. Groups: Trip.";
   assert_eq!(mixed, says("4 Removals", words));

   let many: Vec<String> = (1..=400).map(|i| format!("friend{i}")).collect();
   let many: Vec<_> = many
      .iter()
      .map(|name| (FriendRemoved, name.as_str()))
      .collect();
   let (title, body) = card(&many);
   assert_eq!(title, "400 Friends Removed");
   let words =
      "friend1, friend2, friend3, friend4, friend5, friend6 and 394 more removed you as a friend.";
   assert_eq!(body, words);
   let long = "ю".repeat(120);
   for kinds in [[FriendRemoved, FriendRemoved], [
      ServerRemoved,
      GroupRemoved,
   ]] {
      let (_, body) = card(&kinds.map(|kind| (kind, long.as_str())));
      assert!(body.contains("ююю…"), "{body}");
      assert!(body.chars().count() <= 90, "{body}");
   }
}

#[test]
fn a_card_says_again_what_the_one_it_replaces_said() {
   let mut harness = TestHarness::<RelationshipNotifier>::new();
   harness.enable().expect("enable");
   let friends = ["Kai", "Leo", "Nora"]
      .map(|name| json!({ "id": name, "type": 1, "user": { "username": name } }));
   harness.dispatch_gateway(&gw_event("READY", json!({ "relationships": friends })));
   let mut loses = |name: &str, later: u64| {
      harness.host_mut().advance_ms(later);
      harness.dispatch_gateway(&gw_event("RELATIONSHIP_REMOVE", json!({ "id": name })));
      harness.host().toasts.last().map(|(_, body)| body.clone())
   };
   let alone = loses("Kai", 60_000).unwrap();
   assert_eq!(alone, "Kai removed you as a friend.");
   let both = loses("Leo", 6_999).unwrap();
   assert_eq!(both, "Kai and Leo removed you as a friend.");
   let next = loses("Nora", 7_000).unwrap();
   assert_eq!(next, "Nora removed you as a friend.");
}

#[test]
fn relationship_notifier_gateway_incremental_requires_baseline_and_filters_before_parse() {
   let mut harness = TestHarness::<RelationshipNotifier>::new();
   harness.enable().expect("enable");

   // Unrelated malformed event is ignored before JSON deserialization.
   harness.dispatch_gateway(&GatewayEvent {
      name:            "TYPING_START".to_owned(),
      payload_json:    "{not-json".to_owned(),
      current_user_id: Some("42".to_owned()),
   });

   // Incremental event before READY (no baseline) is ignored cleanly.
   harness.dispatch_gateway(&gw_event("RELATIONSHIP_REMOVE", json!({ "id": "u1" })));
   assert!(harness.host().toasts.is_empty());

   // READY establishes baseline using `users` lookup for user_id-only
   // relationships and groups.
   harness.dispatch_gateway(&gw_event(
      "READY",
      json!({
          "users": [
              { "id": "u1", "username": "alice_u", "global_name": "Alice" },
              { "id": "u2", "username": "bob" }
          ],
          "relationships": [
              { "id": "u1", "user_id": "u1", "type": 1 },
              { "id": "u2", "type": 1, "user": { "username": "Bob" } }
          ],
          "guilds": [{ "id": "g1", "properties": { "name": "Rust" } }],
          "private_channels": [{ "id": "gr1", "type": 3, "recipient_ids": ["u1", "u2"] }]
      }),
   ));
   assert!(harness.host().toasts.is_empty());

   // Blocking (type 2) is silent; removal notifies.
   harness.dispatch_gateway(&gw_event(
      "RELATIONSHIP_ADD",
      json!({ "id": "u2", "type": 2 }),
   ));
   assert!(harness.host().toasts.is_empty());

   harness.dispatch_gateway(&gw_event("RELATIONSHIP_REMOVE", json!({ "id": "u1" })));
   assert_eq!(harness.host().toasts.len(), 1);
   assert_eq!(harness.host().toasts[0].0, "Friend Removed");
   assert_eq!(harness.host().toasts[0].1, "Alice removed you as a friend.");

   // Unavailable guild delete is ignored; real delete notifies.
   harness.dispatch_gateway(&gw_event(
      "GUILD_DELETE",
      json!({ "id": "g1", "unavailable": true }),
   ));
   assert_eq!(harness.host().toasts.len(), 1);
   harness.host_mut().advance_ms(CARD_MS);
   harness.dispatch_gateway(&gw_event("GUILD_DELETE", json!({ "id": "g1" })));
   assert_eq!(harness.host().toasts.len(), 2);
   assert_eq!(harness.host().toasts[1].0, "Removed From Server");

   harness.disable();
}

#[test]
fn sharded_store_persists_large_snapshots_and_detects_offline_removals_after_restart() {
   let mut large = RelationshipSnapshot::default();
   let long_name = "🦀".repeat(25); // 100 UTF-8 bytes per name
   for i in 0..1000 {
      large
         .friends
         .insert(format!("user_{i:04}"), format!("{long_name}_{i:04}"));
   }
   let raw_size = serde_json::to_string(&large).unwrap().len();
   assert!(
      raw_size > MAX_SHARD_VALUE_BYTES,
      "fixture must span multiple shards (size={raw_size})"
   );

   let mut host = MockHost::for_plugin::<RelationshipNotifier>();
   {
      let mut plugin = RelationshipNotifier::default();
      let mut cx = Cx::new(&mut host);
      plugin.enable(&mut cx).expect("enable");
      assert!(
         plugin
            .sync_snapshot(&mut cx, "42", large.clone(), true)
            .is_empty()
      );
      plugin.disable(&mut cx);
   }

   // Verify all host-store invariants strictly hold.
   assert!(host.store.contains_key(META_KEY));
   assert!(host.store.len() <= MAX_STORE_KEYS);
   let total_bytes: usize = host.store.iter().map(|(k, v)| k.len() + v.len()).sum();
   assert!(total_bytes <= MAX_STORE_TOTAL_BUDGET);
   assert!(host.store.len() >= 3, "expected meta + at least 2 shards");
   for (k, v) in &host.store {
      assert!(k.len() <= 128);
      assert!(v.len() <= 64 * 1024);
   }

   // Restart with a fresh plugin instance; removing one friend offline emits 1
   // toast.
   let mut after_restart = large;
   after_restart.friends.remove("user_0500");
   {
      let mut plugin = RelationshipNotifier::default();
      let mut cx = Cx::new(&mut host);
      plugin.enable(&mut cx).expect("enable");
      let events = plugin.sync_snapshot(&mut cx, "42", after_restart, true);
      assert_eq!(events.len(), 1);
      assert_eq!(events[0].id, "user_0500");
      assert!(events[0].offline);
      plugin.disable(&mut cx);
   }
   assert_eq!(host.toasts.len(), 1);

   // Corrupt shard is dropped and cleaned up without leaving zombie keys on
   // reload.
   let gen2_key = crate::store_codec::shard_key("42", 2, 0);
   assert!(
      host.store.contains_key(&gen2_key),
      "expected v2 generation key {gen2_key}"
   );
   host.store.insert(gen2_key, "{corrupt".to_owned());
   let mut plugin = RelationshipNotifier::default();
   let mut cx = Cx::new(&mut host);
   plugin.enable(&mut cx).expect("enable after corruption");
   assert!(plugin.snapshots.is_empty());
   assert!(
      host.store.is_empty(),
      "expected zero zombie keys after corrupt reload"
   );
}

#[test]
fn live_setting_changes_toggle_notifications_immediately() {
   let mut harness = TestHarness::<RelationshipNotifier>::new();
   harness.enable().expect("enable");

   harness.dispatch_gateway(&gw_event(
      "READY",
      json!({
          "users": [{ "id": "u1", "username": "alice", "global_name": "Alice" }],
          "relationships": [{ "id": "u1", "user_id": "u1", "type": 1 }]
      }),
   ));
   assert!(harness.host().toasts.is_empty());

   // Disabling `friends` live suppresses the removal toast.
   harness.set_setting("friends", phencord_sdk::SettingValue::Bool(false));
   harness.dispatch_gateway(&gw_event("RELATIONSHIP_REMOVE", json!({ "id": "u1" })));
   assert!(harness.host().toasts.is_empty());

   // Re-adding friend and re-enabling `friends` live restores notifications.
   harness.dispatch_gateway(&gw_event(
      "RELATIONSHIP_ADD",
      json!({ "id": "u1", "type": 1, "user": { "username": "Alice" } }),
   ));
   harness.set_setting("friends", phencord_sdk::SettingValue::Bool(true));
   harness.dispatch_gateway(&gw_event("RELATIONSHIP_REMOVE", json!({ "id": "u1" })));
   assert_eq!(harness.host().toasts.len(), 1);

   // Disabling `offlineRemovals` live suppresses offline READY removals.
   harness.dispatch_gateway(&gw_event(
      "RELATIONSHIP_ADD",
      json!({ "id": "u2", "type": 1, "user": { "username": "Bob" } }),
   ));
   harness.set_setting("offlineRemovals", phencord_sdk::SettingValue::Bool(false));
   harness.dispatch_gateway(&gw_event("READY", json!({ "relationships": [] })));
   assert_eq!(harness.host().toasts.len(), 1);
   harness.disable();
}

#[test]
fn a_card_says_nothing_from_before_the_plugin_was_switched_off() {
   let mut harness = TestHarness::<RelationshipNotifier>::new();
   for name in ["Kai", "Leo"] {
      harness.enable().expect("enable");
      let friend = json!({ "id": name, "type": 1, "user": { "username": name } });
      harness.dispatch_gateway(&gw_event("READY", json!({ "relationships": [friend] })));
      harness.dispatch_gateway(&gw_event("RELATIONSHIP_REMOVE", json!({ "id": name })));
      let (_, body) = harness.host().toasts.last().expect("a card");
      assert_eq!(body, &format!("{name} removed you as a friend."));
      harness.disable();
      assert!(harness.plugin().told.is_empty());
   }
}

#[test]
fn large_removal_burst_and_tight_last_name_build_a_card_promptly() {
   let mk = |name: &str| {
      RelationshipRemovalEvent {
         kind:    RelationshipRemovalKind::FriendRemoved,
         id:      name.to_owned(),
         name:    name.to_owned(),
         offline: true,
         title:   "Friend Removed".to_owned(),
         body:    format!("{name} removed you as a friend."),
      }
   };

   // Showing all four names (61 chars) fits in the 64-char room even though
   // showing three plus " and 1 more" (66 chars) does not.
   let tight = [
      mk("AAAAAAAAAAAAAAAAA"),
      mk("BBBBBBBBBBBBBBBBB"),
      mk("CCCCCCCCCCCCCCCCC"),
      mk("D"),
   ];
   let tight_refs: Vec<_> = tight.iter().collect();
   assert_eq!(
      removal_card(&tight_refs),
      (
         "4 Friends Removed".to_owned(),
         "AAAAAAAAAAAAAAAAA, BBBBBBBBBBBBBBBBB, CCCCCCCCCCCCCCCCC and D removed you as a friend."
            .to_owned(),
      )
   );

   // A large removal burst (3,000 events) builds in O(room), not O(N^2).
   let burst: Vec<_> = (1..=3_000).map(|i| mk(&format!("friend{i}"))).collect();
   let refs: Vec<_> = burst.iter().collect();
   let start = std::time::Instant::now();
   let (title, body) = removal_card(&refs);
   let elapsed = start.elapsed();
   assert_eq!(title, "3000 Friends Removed");
   assert_eq!(
      body,
      "friend1, friend2, friend3, friend4, friend5 and 2995 more removed you as a friend."
   );
   assert!(
      elapsed < std::time::Duration::from_millis(100),
      "removal_card took {elapsed:?} for 3000 removals"
   );
}

#[test]
fn many_removals_at_once_end_in_one_card_and_in_the_store() {
   let mut h = TestHarnessV2::<RelationshipNotifier>::new();
   h.enable().unwrap();
   let people = 1..=30;
   let friends: Vec<Value> = people
      .clone()
      .map(
         |id| json!({"id": id.to_string(), "type": 1, "user": {"username": format!("Friend{id}")}}),
      )
      .collect();
   h.dispatch_gateway(&gw_event("READY", json!({"relationships": friends})));
   assert!(h.host().active_timers.is_empty());

   // As in Discord, five cards and some changes in the store pass at once.
   h.host_mut().v1.toasts_left = Some(5);
   h.host_mut().v1.store_changes_left = Some(20);
   for id in people {
      h.host_mut().v1.now_ms += 1;
      h.dispatch_gateway(&gw_event(
         "RELATIONSHIP_REMOVE",
         json!({"id": id.to_string()}),
      ));
   }
   let title = |h: &TestHarnessV2<RelationshipNotifier>| {
      let (title, _) = h.host().v1.toasts.last().unwrap();
      title.clone()
   };
   assert_eq!(title(&h), "5 Friends Removed");
   let timer = |h: &TestHarnessV2<RelationshipNotifier>| {
      let timers: Vec<_> = h.host().active_timers.clone().into_iter().collect();
      let [(id, (2_500, false))] = timers[..] else {
         panic!("one timer, not {timers:?}");
      };
      id
   };
   let ring = |h: &mut TestHarnessV2<RelationshipNotifier>| {
      let id = timer(h);
      h.host_mut().active_timers.remove(&id);
      h.host_mut().v1.now_ms += 10_000;
      h.dispatch_timer(id, 0);
   };

   // Nothing passes yet, the next try comes. What no card has said stays.
   ring(&mut h);
   assert_eq!(h.host().v1.toasts.len(), 5);
   h.host_mut().v1.toasts_left = Some(1);
   h.host_mut().v1.store_changes_left = None;
   ring(&mut h);
   assert_eq!(title(&h), "25 Friends Removed");
   assert!(h.host().active_timers.is_empty());

   // Nobody is reported again after a restart.
   let host = h.host().clone();
   let mut h = TestHarnessV2::<RelationshipNotifier>::with_host(host);
   h.enable().unwrap();
   h.dispatch_gateway(&gw_event("READY", json!({"relationships": []})));
   assert_eq!(title(&h), "25 Friends Removed");
}

#[test]
fn what_is_refused_for_ever_is_not_tried_for_ever() {
   let mut h = TestHarnessV2::<RelationshipNotifier>::new();
   h.enable().unwrap();
   h.host_mut().v1.store_changes_left = Some(0);
   let friends = json!({"relationships": [{"id": "7", "type": 1, "user": {"username": "Mia"}}]});
   h.dispatch_gateway(&gw_event("READY", friends));
   let mut tries = 0;
   while let Some((&id, _)) = h.host().active_timers.iter().next() {
      h.host_mut().active_timers.remove(&id);
      h.dispatch_timer(id, 0);
      tries += 1;
      assert!(tries < 100);
   }
   assert_eq!(tries, 8);
   // Something new is a reason to try again, and nothing goes on after it is
   // off.
   h.dispatch_gateway(&gw_event("RELATIONSHIP_REMOVE", json!({"id": "7"})));
   assert_eq!(h.host().active_timers.len(), 1);
   h.disable();
   assert_eq!(h.host().cancelled_timers.len(), 1);
}
