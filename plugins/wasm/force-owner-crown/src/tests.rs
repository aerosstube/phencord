use phencord_sdk::{
   GatewayEvent,
   Grant,
   GrantV2,
   ImplementedHooks,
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

#[test]
fn manifest_matches_catalog_exactly() {
   let m = ForceOwnerCrown::manifest_v2();
   assert_eq!(m.base.id, "forceOwnerCrown");
   assert_eq!(m.base.name, "ForceOwnerCrown");
   assert_eq!(
      m.base.description,
      "Force the owner crown next to usernames even if the server is large."
   );
   assert_eq!(m.base.authors, vec!["aerosstube"]);
   assert_eq!(m.base.tags, vec!["Roles", "Appearance", "Servers"]);
   assert!(!m.base.default_enabled);
   assert!(!m.base.requires_restart);
   assert!(m.base.settings.is_empty());
   assert_eq!(m.base.needs, vec![Grant::Gateway]);
   assert_eq!(m.needs_v2, vec![GrantV2::UiTapLayout]);
   assert_eq!(m.gateway_events, vec![
      "READY",
      "GUILD_CREATE",
      "GUILD_UPDATE",
      "GUILD_DELETE",
      "GUILD_ROLE_CREATE",
      "GUILD_ROLE_UPDATE",
      "GUILD_ROLE_DELETE",
   ]);
   assert!(m.hooks.contains(ImplementedHooks::GATEWAY_EVENT));
   assert!(m.hooks.contains(ImplementedHooks::UI_LAYOUT));
}

const OWLS: u64 = 100_000_000_000_000_001;
const GARDEN: u64 = 100_000_000_000_000_002;
const KAI: u64 = 200_000_000_000_000_001;
const IVY: u64 = 200_000_000_000_000_002;

/// Two servers as Discord sends them. Only the first one has administrators
/// with a group of their own.
const READY: &str = r#"{"guilds":[
   {"id":"100000000000000001","properties":{"owner_id":"200000000000000001"},"roles":[
      {"id":"100000000000000001","hoist":false,"permissions":"8"},
      {"id":"300000000000000001","hoist":true,"permissions":"0"},
      {"id":"300000000000000002","hoist":true,"permissions":"8"}]},
   {"id":"100000000000000002","owner_id":"200000000000000002","roles":[
      {"id":"300000000000000003","hoist":false,"permissions":"8"},
      {"id":"300000000000000004","hoist":true,"permissions":"1024"}]}
]}"#;

fn node(id_name: &str, id_number: u64, label: &str) -> UiNodeSnapshot {
   UiNodeSnapshot {
      node_handle:        0,
      matched_target_idx: 0,
      id_name:            Some(id_name.to_owned()),
      id_number:          Some(id_number),
      automation_id:      None,
      label:              Some(label.to_owned()),
      child_count:        4,
      background_rgba:    None,
      view_id:            None,
      nearest_id:         None,
      ancestors:          Vec::new(),
   }
}

fn open_guild(h: &mut TestHarnessV2<ForceOwnerCrown>, guild: u64) {
   assert!(
      h.dispatch_ui(&node("channel-list-box", guild, "Channels"))
         .is_empty()
   );
}

/// Whether the row of `user` in the member list gets a crown.
fn has_crown(h: &mut TestHarnessV2<ForceOwnerCrown>, user: u64, label: &str) -> bool {
   match &h.dispatch_ui(&node("member", user, label))[..] {
      [] => false,
      [UiOp::PushElement(UiElement::Row(row))] => {
         let [UiLeafElement::Icon(icon)] = &row.children[..] else {
            panic!("{row:?}");
         };
         assert_eq!(icon.icon_name, "Crown");
         assert_eq!(icon.color, Some(UiColor::Rgba(0xF0B2_32FF)));
         true
      },
      other => panic!("{other:?}"),
   }
}

#[test]
fn the_owner_gets_a_crown_where_discord_draws_none() {
   let mut h = TestHarnessV2::<ForceOwnerCrown>::new();
   h.enable().unwrap();
   assert_eq!(h.host().ui_targets, member_list_targets());
   h.dispatch_gateway(&gw("READY", READY));
   // No server is known to be open yet.
   assert!(!has_crown(&mut h, KAI, "kai.w, Online Kai"));

   open_guild(&mut h, OWLS);
   assert!(has_crown(&mut h, KAI, "kai.w, Online Kai"));
   assert!(!has_crown(&mut h, IVY, "ivy.p, Online Ivy"));

   // Discord draws one itself here.
   open_guild(&mut h, GARDEN);
   assert!(!has_crown(&mut h, IVY, "ivy.p, Online Ivy Server Owner"));
   assert!(!has_crown(&mut h, KAI, "kai.w, Online Kai"));

   // Groups have a member list too, but no server.
   open_guild(&mut h, OWLS);
   assert!(h.dispatch_ui(&node("dm-list-box", 0, "")).is_empty());
   assert!(!has_crown(&mut h, KAI, "kai.w, Online Kai"));

   h.disable();
   assert_eq!(h.plugin().guild_count(), 0);
   assert!(h.host().ui_targets.is_empty());
}

#[test]
fn the_crown_follows_the_roles_and_the_owner() {
   let mut h = TestHarnessV2::<ForceOwnerCrown>::new();
   h.enable().unwrap();
   h.dispatch_gateway(&gw("READY", READY));
   open_guild(&mut h, OWLS);
   let mut crown_after = |event: &str, payload: &str, user: u64| {
      let refreshes = h.host().v1.refresh_requests;
      h.dispatch_gateway(&gw(event, payload));
      assert_eq!(h.host().v1.refresh_requests, refreshes + 1, "{payload}");
      has_crown(&mut h, user, "")
   };
   let role = |hoist: bool, permissions: &str| {
      format!(
         r#"{{"guild_id":"{OWLS}","role":{{"id":"300000000000000002","hoist":{hoist},"permissions":"{permissions}"}}}}"#
      )
   };
   assert!(!crown_after("GUILD_ROLE_UPDATE", &role(false, "8"), KAI));
   assert!(crown_after("GUILD_ROLE_UPDATE", &role(true, "8"), KAI));
   assert!(!crown_after("GUILD_ROLE_UPDATE", &role(true, "0"), KAI));
   assert!(crown_after("GUILD_ROLE_CREATE", &role(true, "8"), KAI));

   // A new owner. This one does not tell the roles.
   let given = format!(r#"{{"id":"{OWLS}","owner_id":"{IVY}"}}"#);
   assert!(!crown_after("GUILD_UPDATE", &given, KAI));
   assert!(has_crown(&mut h, IVY, ""));

   let gone = format!(r#"{{"guild_id":"{OWLS}","role_id":"300000000000000002"}}"#);
   h.dispatch_gateway(&gw("GUILD_ROLE_DELETE", &gone));
   assert!(!has_crown(&mut h, IVY, ""));
}

#[test]
fn without_the_roles_the_label_tells_whether_discord_draws_a_crown() {
   let mut h = TestHarnessV2::<ForceOwnerCrown>::new();
   h.enable().unwrap();
   let guild = format!(r#"{{"id":"{OWLS}","properties":{{"owner_id":"{KAI}"}}}}"#);
   h.dispatch_gateway(&gw("GUILD_CREATE", &guild));
   open_guild(&mut h, OWLS);
   assert!(has_crown(&mut h, KAI, "kai.w, Online Kai"));
   assert!(!has_crown(&mut h, KAI, "kai.w, Online Kai Server Owner"));
}

#[test]
fn keeps_no_more_guilds_than_the_cap() {
   let mut h = TestHarnessV2::<ForceOwnerCrown>::new();
   h.enable().unwrap();
   for i in 0..(MAX_GUILDS as u64 + 10) {
      let guild = format!(r#"{{"id":"{}","owner_id":"{KAI}"}}"#, OWLS + i);
      h.dispatch_gateway(&gw("GUILD_CREATE", &guild));
   }
   assert_eq!(h.plugin().guild_count(), MAX_GUILDS);
   assert!(
      !h.plugin()
         .is_owner_in_guild(&OWLS.to_string(), &KAI.to_string())
   );

   // An outage is no goodbye.
   let last = OWLS + MAX_GUILDS as u64 + 9;
   h.dispatch_gateway(&gw(
      "GUILD_DELETE",
      &format!(r#"{{"id":"{last}","unavailable":true}}"#),
   ));
   assert_eq!(h.plugin().guild_count(), MAX_GUILDS);
   h.dispatch_gateway(&gw("GUILD_DELETE", &format!(r#"{{"id":"{last}"}}"#)));
   assert_eq!(h.plugin().guild_count(), MAX_GUILDS - 1);
}
