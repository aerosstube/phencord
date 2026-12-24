//! Unit tests for `BiggerStreamPreview`.

use phencord_sdk::testing::TestHarnessV2;
use serde_json::{
   Value,
   json,
};

use super::*;

const OWLS: &str = "120000000000000001";
const PINES: &str = "120000000000000002";
const LATE_SHIFT: &str = "130000000000000009";
const KAI: &str = "110000000000000005";
const LEO: &str = "110000000000000003";

fn tell(h: &mut TestHarnessV2<BiggerStreamPreview>, name: &str, payload: Value) {
   tell_as(h, None, name, payload);
}

fn tell_as(
   h: &mut TestHarnessV2<BiggerStreamPreview>,
   account: Option<&str>,
   name: &str,
   payload: Value,
) {
   h.dispatch_gateway(&GatewayEvent {
      name:            name.to_owned(),
      payload_json:    payload.to_string(),
      current_user_id: account.map(str::to_owned),
   });
}

fn menu_of(user: &str) -> MenuTarget {
   MenuTarget {
      kind:       MenuKind::User,
      guild_id:   None,
      channel_id: None,
      message_id: None,
      user_id:    Some(user.to_owned()),
      role_id:    None,
      query_text: None,
      url:        None,
   }
}

fn entries(h: &mut TestHarnessV2<BiggerStreamPreview>, user: &str) -> usize {
   h.dispatch_build_menu_items(&menu_of(user)).len()
}

fn with_kai_streaming() -> TestHarnessV2<BiggerStreamPreview> {
   let mut h = TestHarnessV2::<BiggerStreamPreview>::new();
   h.enable().unwrap();
   tell(
      &mut h,
      "READY_SUPPLEMENTAL",
      json!({ "guilds": [{ "id": OWLS, "voice_states": [
         { "user_id": KAI, "channel_id": LATE_SHIFT, "self_stream": true },
         { "user_id": LEO, "channel_id": LATE_SHIFT },
      ] }] }),
   );
   h
}

#[test]
fn only_the_menu_of_a_person_who_streams_has_the_entry() {
   let mut h = with_kai_streaming();
   assert_eq!(h.host().menu_contributors, vec![MenuKind::User]);
   assert_eq!((entries(&mut h, KAI), entries(&mut h, LEO)), (1, 0));

   // Leo starts, Kai stops but stays in the channel.
   tell(
      &mut h,
      "VOICE_STATE_UPDATE_BATCH",
      json!({ "guild_id": OWLS, "voice_states": [
         { "user_id": LEO, "channel_id": LATE_SHIFT, "self_stream": true },
         { "user_id": KAI, "channel_id": LATE_SHIFT, "self_stream": false },
      ] }),
   );
   assert_eq!((entries(&mut h, KAI), entries(&mut h, LEO)), (0, 1));

   // Leaving ends the stream too, also when the event still says "stream".
   tell(
      &mut h,
      "VOICE_STATE_UPDATE",
      json!({ "guild_id": OWLS, "user_id": LEO, "channel_id": null, "self_stream": true }),
   );
   assert_eq!(entries(&mut h, LEO), 0);
}

#[test]
fn a_click_names_the_stream_to_the_host() {
   let mut h = with_kai_streaming();
   let asked = |h: &TestHarnessV2<BiggerStreamPreview>| {
      serde_json::from_str::<Value>(&h.host().panel_snapshots[OPEN_PANEL_ID]).unwrap()
   };
   h.dispatch_menu_click(ITEM_ENLARGE, &menu_of(KAI));
   assert_eq!(
      asked(&h),
      json!({ "userId": KAI, "channelId": LATE_SHIFT, "guildId": OWLS })
   );

   // A call in a direct message has no server.
   tell(
      &mut h,
      "VOICE_STATE_UPDATE",
      json!({ "user_id": LEO, "channel_id": "170000000000000001", "self_stream": true }),
   );
   h.dispatch_menu_click(ITEM_ENLARGE, &menu_of(LEO));
   assert_eq!(asked(&h)["guildId"], Value::Null);
   assert!(h.host().typed_toasts.is_empty());

   // The stream may be over while the menu is still open.
   tell(&mut h, "READY", json!({ "guilds": [] }));
   h.dispatch_menu_click(ITEM_ENLARGE, &menu_of(KAI));
   assert_eq!(h.host().typed_toasts.len(), 1);
}

#[test]
fn a_stream_on_a_server_one_has_just_joined_is_known() {
   let mut h = TestHarnessV2::<BiggerStreamPreview>::new();
   h.enable().unwrap();
   tell(
      &mut h,
      "GUILD_CREATE",
      json!({ "id": OWLS, "voice_states": [
         { "user_id": KAI, "channel_id": LATE_SHIFT, "self_stream": true },
      ] }),
   );
   assert_eq!(entries(&mut h, KAI), 1);
}

#[test]
fn nothing_stays_after_it_is_switched_off() {
   let mut h = with_kai_streaming();
   h.disable();
   assert!(h.host().menu_contributors.is_empty());
   assert_eq!(entries(&mut h, KAI), 0);
}

#[test]
fn streams_in_unopened_servers_follow_passive_updates_and_guild_changes() {
   let manifest = BiggerStreamPreview::manifest_v2();
   assert!(
      manifest
         .gateway_events
         .iter()
         .any(|e| e == "PASSIVE_UPDATE_V2")
   );
   assert!(manifest.gateway_events.iter().any(|e| e == "GUILD_DELETE"));

   let mut h = with_kai_streaming();
   // Leo starts streaming in a server that is not open; Kai leaves OWLS.
   tell(
      &mut h,
      "PASSIVE_UPDATE_V2",
      json!({
         "guild_id": PINES,
         "updated_voice_states": [
            { "user_id": LEO, "channel_id": LATE_SHIFT, "self_stream": true },
         ],
      }),
   );
   tell(
      &mut h,
      "PASSIVE_UPDATE_V2",
      json!({ "guild_id": OWLS, "removed_voice_states": [KAI] }),
   );
   assert_eq!((entries(&mut h, KAI), entries(&mut h, LEO)), (0, 1));

   // A late leave from another server does not drop Leo's active stream.
   tell(
      &mut h,
      "VOICE_STATE_UPDATE",
      json!({ "guild_id": OWLS, "user_id": LEO, "channel_id": null }),
   );
   assert_eq!(entries(&mut h, LEO), 1);

   // Reloading the server without Leo clears his stale stream.
   tell(
      &mut h,
      "GUILD_CREATE",
      json!({ "id": PINES, "voice_states": [] }),
   );
   assert_eq!(entries(&mut h, LEO), 0);

   // Leaving a server drops its streams.
   tell(
      &mut h,
      "VOICE_STATE_UPDATE",
      json!({ "guild_id": PINES, "user_id": LEO, "channel_id": LATE_SHIFT, "self_stream": true }),
   );
   assert_eq!(entries(&mut h, LEO), 1);
   tell(&mut h, "GUILD_DELETE", json!({ "id": PINES }));
   assert_eq!(entries(&mut h, LEO), 0);
}

#[test]
fn new_streams_evict_the_oldest_and_accounts_stay_apart() {
   let mut h = TestHarnessV2::<BiggerStreamPreview>::new();
   h.enable().unwrap();
   for i in 0..(MAX_STREAMS + 2) {
      let user = format!("{}", 200_000_000_000_000_000u64 + i as u64);
      tell(
         &mut h,
         "VOICE_STATE_UPDATE",
         json!({ "guild_id": OWLS, "user_id": user, "channel_id": LATE_SHIFT, "self_stream": true }),
      );
   }
   let oldest = "200000000000000000";
   let newest = format!("{}", 200_000_000_000_000_000u64 + MAX_STREAMS as u64 + 1);
   assert_eq!((entries(&mut h, oldest), entries(&mut h, &newest)), (0, 1));

   // A second signed-in account's READY does not wipe the first account's
   // stream.
   let mut h = TestHarnessV2::<BiggerStreamPreview>::new();
   h.enable().unwrap();
   tell_as(
      &mut h,
      Some("100000000000000001"),
      "VOICE_STATE_UPDATE",
      json!({ "guild_id": OWLS, "user_id": KAI, "channel_id": LATE_SHIFT, "self_stream": true }),
   );
   tell_as(
      &mut h,
      Some("100000000000000002"),
      "READY",
      json!({ "guilds": [] }),
   );
   assert_eq!(entries(&mut h, KAI), 1);
   tell_as(
      &mut h,
      Some("100000000000000001"),
      "READY",
      json!({ "guilds": [] }),
   );
   assert_eq!(entries(&mut h, KAI), 0);
}
