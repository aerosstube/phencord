use phencord_sdk::{
   ChordKey,
   Grant,
   GrantV2,
   ImplementedHooks,
   KeyChord,
   KeyModifiers,
   KeybindEvent,
   LogLevel,
   SettingKind,
   SettingValue,
   Settings,
   UiActionEvent,
   UiElement,
   UiIconButtonSpec,
   UiLeafElement,
   UiLeafTarget,
   UiNodeSnapshot,
   UiOp,
   UiTarget,
   testing::TestHarnessV2,
};

use super::*;

const OWLS: u64 = 100_000_000_000_000_001;
const GARDEN: u64 = 100_000_000_000_000_002;
const OWLS_ID: &str = "100000000000000001";
const GARDEN_ID: &str = "100000000000000002";

fn node(name: &str, number: Option<u64>, matched: u16) -> UiNodeSnapshot {
   UiNodeSnapshot {
      node_handle:        0,
      matched_target_idx: matched,
      id_name:            Some(name.to_owned()),
      id_number:          number,
      automation_id:      None,
      label:              None,
      child_count:        0,
      background_rgba:    None,
      view_id:            None,
      nearest_id:         None,
      ancestors:          Vec::new(),
   }
}

/// Lays out the channel list of `guild` as Discord does in every frame while
/// that server is open, and returns whether the list came out hidden.
fn open_server(h: &mut TestHarnessV2<ChannelListCollapse>, guild: u64) -> bool {
   let ops = h.dispatch_ui(&node(CHANNEL_LIST_BOX_ID, Some(guild), TARGET_CHANNEL_LIST));
   assert!(ops.is_empty() || ops == [UiOp::Hide], "{ops:?}");
   !ops.is_empty()
}

/// The lists that Discord shows in place of the channel list of a server.
const OTHER_LISTS: [(&str, u16); 3] = [
   (DM_LIST_BOX_ID, TARGET_DM_LIST),
   (FAVORITES_LIST_BOX_ID, TARGET_FAVORITES_LIST),
   (DISCOVER_NAV_ID, TARGET_DISCOVER_NAV),
];

fn open_list(h: &mut TestHarnessV2<ChannelListCollapse>, (id, target): (&str, u16)) {
   assert!(h.dispatch_ui(&node(id, None, target)).is_empty());
}

fn open_dms(h: &mut TestHarnessV2<ChannelListCollapse>) {
   open_list(h, OTHER_LISTS[0]);
}

fn header_ops(h: &mut TestHarnessV2<ChannelListCollapse>) -> Vec<UiOp> {
   h.dispatch_ui(&node(CHANNEL_HEADER_ID, None, TARGET_HEADER))
}

/// Whether the channel list of the open server hides itself. There is none
/// when another list is open.
fn list_hidden(h: &mut TestHarnessV2<ChannelListCollapse>) -> bool {
   let open = h.plugin().active_guild().map(|id| id.parse().unwrap());
   open.is_some_and(|guild| open_server(h, guild))
}

fn resize_handle_hidden(h: &mut TestHarnessV2<ChannelListCollapse>) -> bool {
   h.dispatch_ui(&node(CHANNEL_SIDEBAR_ID, None, TARGET_CHANNEL_SIDEBAR)) == vec![UiOp::Hide]
}

fn user_panels_hidden(h: &mut TestHarnessV2<ChannelListCollapse>) -> bool {
   h.dispatch_ui(&node(USER_PANELS_HOST_ID, None, TARGET_USER_PANELS_HOST)) == vec![UiOp::Hide]
}

/// The whole column is hidden, the host gives it no width.
fn assert_host_collapsed(h: &mut TestHarnessV2<ChannelListCollapse>) {
   assert!(h.host().sidebar_collapsed);
   assert!(user_panels_hidden(h));
   assert!(resize_handle_hidden(h));
   assert!(!list_hidden(h));
}

/// Only the list is hidden, everything around it stays.
fn assert_only_the_list_hidden(h: &mut TestHarnessV2<ChannelListCollapse>) {
   assert!(!h.host().sidebar_collapsed);
   assert!(!user_panels_hidden(h));
   assert!(!resize_handle_hidden(h));
   assert!(list_hidden(h));
}

fn assert_fully_open(h: &mut TestHarnessV2<ChannelListCollapse>) {
   assert!(!h.host().sidebar_collapsed);
   assert!(!user_panels_hidden(h));
   assert!(!resize_handle_hidden(h));
   assert!(!list_hidden(h));
}

fn toggle_action() -> UiActionEvent {
   UiActionEvent {
      action_id:    ACTION_TOGGLE.to_owned(),
      target_id:    None,
      payload_json: None,
   }
}

fn buttons_from_ops(ops: &[UiOp]) -> Vec<UiIconButtonSpec> {
   match ops {
      [] => Vec::new(),
      [UiOp::PushElement(UiElement::Leaf(UiLeafElement::IconButton(button)))] => {
         vec![button.clone()]
      },
      [UiOp::PushElement(UiElement::Row(row))] => {
         row.children
            .iter()
            .filter_map(|leaf| {
               match leaf {
                  UiLeafElement::IconButton(button) => Some(button.clone()),
                  _ => None,
               }
            })
            .collect()
      },
      _ => Vec::new(),
   }
}

fn button_tooltip(ops: &[UiOp]) -> Option<String> {
   buttons_from_ops(ops)
      .into_iter()
      .find(|button| button.action_id == ACTION_TOGGLE)
      .and_then(|button| button.tooltip)
}

#[test]
fn manifest_matches_catalog() {
   let m = ChannelListCollapse::manifest_v2();
   assert_eq!(m.base.abi_version, 2);
   assert_eq!(m.base.id, "channelListCollapse");
   assert_eq!(m.base.name, "ChannelListCollapse");
   assert_eq!(m.base.authors, vec!["GekkeTovie"]);
   assert_eq!(m.base.tags, vec!["Appearance", "Servers", "Shortcuts"]);
   assert!(!m.base.default_enabled);
   assert!(!m.base.requires_restart);
   assert_eq!(m.base.needs, vec![
      Grant::LocalStore,
      Grant::UiSurface,
      Grant::DynamicTheme
   ]);
   assert_eq!(m.needs_v2, vec![GrantV2::UiTapLayout, GrantV2::Keybind]);
   assert_eq!(
      m.hooks,
      ImplementedHooks::UI_LAYOUT | ImplementedHooks::UI_ACTION | ImplementedHooks::KEYBIND
   );
   assert_eq!(collapse_targets(), vec![
      UiTarget::Leaf(UiLeafTarget::IdOrAutomation(CHANNEL_HEADER_ID.to_owned())),
      UiTarget::Leaf(UiLeafTarget::Id(CHANNEL_LIST_BOX_ID.to_owned())),
      UiTarget::Leaf(UiLeafTarget::Id(DM_LIST_BOX_ID.to_owned())),
      UiTarget::Leaf(UiLeafTarget::Id(FAVORITES_LIST_BOX_ID.to_owned())),
      UiTarget::Leaf(UiLeafTarget::Id(DISCOVER_NAV_ID.to_owned())),
      UiTarget::Leaf(UiLeafTarget::Id(CHANNEL_SIDEBAR_ID.to_owned())),
      UiTarget::Leaf(UiLeafTarget::Id(USER_PANELS_HOST_ID.to_owned())),
      UiTarget::Leaf(UiLeafTarget::Id(COMPOSER_AREA_ID.to_owned())),
      UiTarget::Leaf(UiLeafTarget::Id(PROFILE_POPOUT_ID.to_owned())),
      UiTarget::Leaf(UiLeafTarget::Id(RAIL_NAV_ID.to_owned())),
      UiTarget::Leaf(UiLeafTarget::Id(PROFILE_ASIDE_ID.to_owned())),
   ]);
   assert!(collapse_targets().len() <= 32);
   // Inside a hidden parent the channel list would not be laid out, and the
   // plugin would never hear of the server that was opened next.
   for parent in ["sidebar-nav", "channels"] {
      assert!(
         !collapse_targets()
            .iter()
            .any(|t| matches!(t, UiTarget::Leaf(UiLeafTarget::Id(id)) if id == parent)),
         "{parent}"
      );
   }
}

#[test]
fn enable_registers_targets_keybind_and_probes_host_hooks() {
   let mut h = TestHarnessV2::<ChannelListCollapse>::new();
   h.enable().unwrap();
   assert_eq!(h.host().ui_targets, collapse_targets());
   let ctrl_shift = KeyModifiers::CTRL | KeyModifiers::SHIFT;
   assert_eq!(h.host().keybinds, vec![
      KeyChord {
         key:       ChordKey::Backspace,
         modifiers: ctrl_shift,
      },
      KeyChord {
         key:       ChordKey::F8,
         modifiers: ctrl_shift,
      },
      KeyChord {
         key:       ChordKey::F10,
         modifiers: ctrl_shift,
      },
      KeyChord {
         key:       ChordKey::F9,
         modifiers: ctrl_shift,
      },
   ]);
   // `apply_enable` must probe the host with `set_sidebar_collapsed(false)` and
   // `set_server_list_collapsed(false)` so hook availability is known before
   // any click.
   assert_eq!(h.host().sidebar_collapse_calls, vec![false]);
   assert!(!h.host().sidebar_collapsed);
   assert_eq!(h.host().server_list_collapse_calls, vec![false]);
   assert!(!h.host().server_list_collapsed);

   h.disable();
   assert!(h.host().ui_targets.is_empty());
   assert!(h.host().keybinds.is_empty());
   assert!(!h.host().sidebar_collapsed);
   assert!(!h.host().server_list_collapsed);
}

#[test]
fn the_button_collapses_and_opens_the_channel_list_of_one_server() {
   let mut h = TestHarnessV2::<ChannelListCollapse>::new();
   h.enable().unwrap();
   open_server(&mut h, OWLS);

   // Open: button offers to hide, nothing is hidden yet.
   assert_eq!(
      button_tooltip(&header_ops(&mut h)),
      Some("Hide channel list (Ctrl+Shift+Backspace)".to_owned())
   );
   assert_fully_open(&mut h);

   h.dispatch_ui_action(&toggle_action());
   assert_eq!(
      button_tooltip(&header_ops(&mut h)),
      Some("Show channel list (Ctrl+Shift+Backspace)".to_owned())
   );
   assert_host_collapsed(&mut h);

   // The other server keeps its own list open.
   open_server(&mut h, GARDEN);
   assert_fully_open(&mut h);
   assert_eq!(
      button_tooltip(&header_ops(&mut h)),
      Some("Hide channel list (Ctrl+Shift+Backspace)".to_owned())
   );

   // Going back to the first server shows it collapsed again.
   open_server(&mut h, OWLS);
   assert_host_collapsed(&mut h);

   // A second click opens it again.
   h.dispatch_ui_action(&toggle_action());
   assert_fully_open(&mut h);
}

/// The button in the header may be laid out before the list that tells which
/// server is open. A server that stays open must not ask for frame after frame.
#[test]
fn only_a_switch_asks_for_another_frame() {
   let mut h = TestHarnessV2::<ChannelListCollapse>::new();
   h.enable().unwrap();
   let mut before = h.host().v1.refresh_requests;
   for (server, is_switch) in [
      (Some(OWLS), true),
      (Some(OWLS), false),
      (Some(GARDEN), true),
      (None, true),
      (None, false),
      (Some(GARDEN), true),
   ] {
      match server {
         Some(guild) => assert!(!open_server(&mut h, guild)),
         None => open_dms(&mut h),
      }
      let now = h.host().v1.refresh_requests;
      assert_eq!(now > before, is_switch, "{server:?}");
      before = now;
   }
}

#[test]
fn switching_from_a_collapsed_server_to_an_open_one_and_back_updates_active_guild() {
   let mut h = TestHarnessV2::<ChannelListCollapse>::new();
   h.enable().unwrap();

   // Collapse server A (`OWLS`).
   open_server(&mut h, OWLS);
   h.dispatch_ui_action(&toggle_action());
   assert_host_collapsed(&mut h);
   assert_eq!(h.plugin().active_guild(), Some(OWLS_ID));

   open_server(&mut h, GARDEN);
   assert_eq!(h.plugin().active_guild(), Some(GARDEN_ID));
   assert_fully_open(&mut h);
   assert_eq!(
      button_tooltip(&header_ops(&mut h)),
      Some("Hide channel list (Ctrl+Shift+Backspace)".to_owned())
   );

   // Toggling on server B must change server B's memory and leave server A
   // collapsed.
   h.dispatch_ui_action(&toggle_action());
   assert!(h.plugin().is_collapsed(GARDEN_ID));
   assert!(h.plugin().is_collapsed(OWLS_ID));
   assert_host_collapsed(&mut h);

   // Open server B again, then switch back to server A: A must still be
   // collapsed and B must stay open.
   h.dispatch_ui_action(&toggle_action());
   assert!(!h.plugin().is_collapsed(GARDEN_ID));
   assert!(h.plugin().is_collapsed(OWLS_ID));
   assert_fully_open(&mut h);

   open_server(&mut h, OWLS);
   assert_eq!(h.plugin().active_guild(), Some(OWLS_ID));
   assert_host_collapsed(&mut h);
   assert_eq!(
      button_tooltip(&header_ops(&mut h)),
      Some("Show channel list (Ctrl+Shift+Backspace)".to_owned())
   );

   // Switching from collapsed server A to DMs opens the column, and returning
   // to A collapses it again.
   open_dms(&mut h);
   assert_eq!(h.plugin().active_guild(), None);
   assert_fully_open(&mut h);

   open_server(&mut h, OWLS);
   assert_eq!(h.plugin().active_guild(), Some(OWLS_ID));
   assert_host_collapsed(&mut h);
}

#[test]
fn the_shortcut_toggles_and_other_keys_do_not() {
   let mut h = TestHarnessV2::<ChannelListCollapse>::new();
   h.enable().unwrap();
   open_server(&mut h, GARDEN);

   h.dispatch_keybind(&KeybindEvent {
      chord:         KeyChord {
         key:       ChordKey::F8,
         modifiers: KeyModifiers::EMPTY,
      },
      gesture_token: 1,
   });
   assert_fully_open(&mut h);

   let chord = chord_for("ctrl-shift-backspace").unwrap();
   h.dispatch_keybind(&KeybindEvent {
      chord,
      gesture_token: 2,
   });
   assert_host_collapsed(&mut h);
   h.dispatch_keybind(&KeybindEvent {
      chord,
      gesture_token: 3,
   });
   assert_fully_open(&mut h);
}

#[test]
fn only_the_list_of_a_server_is_collapsed() {
   for list in OTHER_LISTS {
      let mut h = TestHarnessV2::<ChannelListCollapse>::new();
      h.enable().unwrap();
      open_server(&mut h, OWLS);
      h.dispatch_ui_action(&toggle_action());
      assert_host_collapsed(&mut h);

      open_list(&mut h, list);
      assert_fully_open(&mut h);
      assert!(button_tooltip(&header_ops(&mut h)).is_none(), "{list:?}");
      // Neither the button nor the shortcut reach the server that was open
      // before.
      h.dispatch_ui_action(&toggle_action());
      h.dispatch_keybind(&KeybindEvent {
         chord:         chord_for("ctrl-shift-backspace").unwrap(),
         gesture_token: 1,
      });
      assert_fully_open(&mut h);
      assert!(h.plugin().is_collapsed(OWLS_ID), "{list:?}");
      open_server(&mut h, OWLS);
      assert_host_collapsed(&mut h);
   }
}

#[test]
fn the_button_can_be_hidden_in_the_settings() {
   let mut h = TestHarnessV2::<ChannelListCollapse>::new();
   h.enable().unwrap();
   open_server(&mut h, OWLS);
   h.set_setting("showButton", SettingValue::Bool(false));
   assert!(
      buttons_from_ops(&header_ops(&mut h))
         .iter()
         .all(|b| b.action_id != ACTION_TOGGLE)
   );
   // The shortcut still works.
   h.dispatch_ui_action(&toggle_action());
   assert_host_collapsed(&mut h);
}

/// Goes from a hidden server to an open one, to direct messages and back.
fn switch_with_only_the_list_hidden(h: &mut TestHarnessV2<ChannelListCollapse>) {
   open_server(h, OWLS);
   h.dispatch_ui_action(&toggle_action());
   assert_only_the_list_hidden(h);

   assert!(!open_server(h, GARDEN), "hidden on a server that is open");
   assert_eq!(h.plugin().active_guild(), Some(GARDEN_ID));
   assert_fully_open(h);
   assert_eq!(
      button_tooltip(&header_ops(h)),
      Some("Hide channel list (Ctrl+Shift+Backspace)".to_owned())
   );

   // Hidden from the first frame on, without the list flashing up.
   assert!(open_server(h, OWLS), "drawn on a server that is hidden");
   assert_only_the_list_hidden(h);
   open_dms(h);
   assert_fully_open(h);
   assert!(open_server(h, OWLS));
   h.dispatch_ui_action(&toggle_action());
   assert_fully_open(h);
}

#[test]
fn the_channel_list_alone_can_be_collapsed() {
   let mut h = TestHarnessV2::<ChannelListCollapse>::new();
   h.set_setting(
      "collapseTarget",
      SettingValue::String("channels".to_owned()),
   );
   h.enable().unwrap();
   switch_with_only_the_list_hidden(&mut h);
   assert!(h.host().sidebar_collapse_calls.is_empty(), "needs no hooks");
}

#[test]
fn without_host_collapse_only_the_channel_list_hides_and_servers_still_switch() {
   let mut h = TestHarnessV2::<ChannelListCollapse>::new();
   h.host_mut().sidebar_collapse_unavailable = true;
   h.enable().unwrap();
   assert_eq!(h.host().sidebar_collapse_calls, vec![false]);
   switch_with_only_the_list_hidden(&mut h);
}

#[test]
fn the_whole_column_hides_as_soon_as_the_host_can() {
   let mut h = TestHarnessV2::<ChannelListCollapse>::new();
   h.host_mut().sidebar_collapse_unavailable = true;
   h.enable().unwrap();
   open_server(&mut h, OWLS);
   h.dispatch_ui_action(&toggle_action());
   assert_only_the_list_hidden(&mut h);

   h.host_mut().sidebar_collapse_unavailable = false;
   assert!(!open_server(&mut h, OWLS));
   assert_host_collapsed(&mut h);
   // Nothing is left to ask for in the frames after that.
   let calls = h.host().sidebar_collapse_calls.len();
   open_server(&mut h, OWLS);
   assert_eq!(h.host().sidebar_collapse_calls.len(), calls);
}

#[test]
fn another_choice_of_what_to_collapse_applies_to_a_hidden_list() {
   let mut h = TestHarnessV2::<ChannelListCollapse>::new();
   h.enable().unwrap();
   open_server(&mut h, OWLS);
   h.dispatch_ui_action(&toggle_action());
   assert_host_collapsed(&mut h);
   h.set_setting(
      "collapseTarget",
      SettingValue::String("channels".to_owned()),
   );
   assert_only_the_list_hidden(&mut h);
   h.set_setting("collapseTarget", SettingValue::String("sidebar".to_owned()));
   assert_host_collapsed(&mut h);
}

#[test]
fn a_list_without_a_server_id_is_left_alone() {
   let mut h = TestHarnessV2::<ChannelListCollapse>::new();
   h.enable().unwrap();
   h.set_setting(
      "collapseTarget",
      SettingValue::String("channels".to_owned()),
   );
   open_server(&mut h, OWLS);
   h.dispatch_ui_action(&toggle_action());
   for number in [None, Some(7)] {
      let list = node(CHANNEL_LIST_BOX_ID, number, TARGET_CHANNEL_LIST);
      assert!(h.dispatch_ui(&list).is_empty(), "{number:?}");
      assert_eq!(h.plugin().active_guild(), Some(OWLS_ID));
   }
}

#[test]
fn disable_releases_active_host_collapse() {
   let mut h = TestHarnessV2::<ChannelListCollapse>::new();
   h.enable().unwrap();
   open_server(&mut h, OWLS);
   h.dispatch_ui_action(&toggle_action());
   assert_host_collapsed(&mut h);

   h.disable();
   assert!(!h.host().sidebar_collapsed);
   assert_eq!(h.host().sidebar_collapse_calls, vec![false, true, false]);
}

#[test]
fn the_shortcut_can_be_changed_or_turned_off() {
   let mut h = TestHarnessV2::<ChannelListCollapse>::new();
   h.enable().unwrap();
   open_server(&mut h, OWLS);

   h.set_setting("shortcut", SettingValue::String("f8".to_owned()));
   let ctrl_shift = KeyModifiers::CTRL | KeyModifiers::SHIFT;
   assert_eq!(h.host().keybinds[0], KeyChord {
      key:       ChordKey::F8,
      modifiers: ctrl_shift,
   });

   h.set_setting("shortcut", SettingValue::String("off".to_owned()));
   h.set_setting("shortcutServerList", SettingValue::String("off".to_owned()));
   assert!(!h.host().keybinds.contains(&KeyChord {
      key:       ChordKey::F8,
      modifiers: ctrl_shift,
   }));
   h.dispatch_keybind(&KeybindEvent {
      chord:         KeyChord {
         key:       ChordKey::F8,
         modifiers: ctrl_shift,
      },
      gesture_token: 1,
   });
   assert_fully_open(&mut h);
}

#[test]
fn the_choice_survives_a_restart_per_server() {
   let mut h = TestHarnessV2::<ChannelListCollapse>::new();
   h.enable().unwrap();
   open_server(&mut h, OWLS);
   h.dispatch_ui_action(&toggle_action());
   open_server(&mut h, GARDEN);
   h.dispatch_ui_action(&toggle_action());
   h.dispatch_ui_action(&toggle_action());
   let stored = h.host().v1.store.get(STORE_KEY).cloned().unwrap();
   assert_eq!(parse_store(&stored), BTreeSet::from([OWLS_ID.to_owned()]));
   assert_eq!(stored, OWLS_ID);
   h.disable();

   // A new session with the same store opens OWLS collapsed.
   let mut again = TestHarnessV2::<ChannelListCollapse>::new();
   again
      .host_mut()
      .v1
      .store
      .insert(STORE_KEY.to_owned(), stored);
   again.enable().unwrap();
   open_server(&mut again, OWLS);
   assert_host_collapsed(&mut again);
   open_server(&mut again, GARDEN);
   assert_fully_open(&mut again);
}

#[test]
fn the_store_keeps_only_server_ids_and_is_bounded() {
   assert_eq!(
      parse_store("100000000000000001, nope, 123, 100000000000000002,,100000000000000001"),
      BTreeSet::from([OWLS_ID.to_owned(), GARDEN_ID.to_owned()])
   );
   assert!(parse_store("").is_empty());
   let many = (0..MAX_COLLAPSED_GUILDS as u64 + 5)
      .map(|i| format!("{}", 10_000_000_000_000_000_u64 + i))
      .collect::<Vec<_>>()
      .join(",");
   assert_eq!(parse_store(&many).len(), MAX_COLLAPSED_GUILDS);
   let set = BTreeSet::from([OWLS_ID.to_owned()]);
   assert_eq!(parse_store(&serialize_store(&set)), set);
}

fn button_specs(ops: &[UiOp]) -> Vec<UiIconButtonSpec> {
   match ops {
      [UiOp::PushElement(UiElement::Leaf(UiLeafElement::IconButton(button)))] => {
         vec![button.clone()]
      },
      [UiOp::PushElement(UiElement::Row(row))] => {
         row.children
            .iter()
            .map(|leaf| {
               match leaf {
                  UiLeafElement::IconButton(button) => button.clone(),
                  other => panic!("not an icon button: {other:?}"),
               }
            })
            .collect()
      },
      other => panic!("unexpected header ops: {other:?}"),
   }
}

fn action(id: &str) -> UiActionEvent {
   UiActionEvent {
      action_id:    id.to_owned(),
      target_id:    None,
      payload_json: None,
   }
}

fn panel_node(id: &str, target: u16) -> UiNodeSnapshot {
   node(id, None, target)
}

#[test]
fn registry_covers_all_eleven_panels_with_unique_actions_and_keys() {
   assert_eq!(PANELS.len(), 11);
   let action_ids: BTreeSet<&str> = PANELS.iter().map(|p| p.action_id).collect();
   assert_eq!(action_ids.len(), PANELS.len());
   let supported: Vec<&str> = PANELS
      .iter()
      .filter(|p| p.supported)
      .map(|p| p.id)
      .collect();
   assert_eq!(supported, vec![
      "channel-list",
      "server-list",
      "profile",
      "message-input"
   ]);
   for id in [
      "members-list",
      "window-bar",
      "user-area",
      "search-panel",
      "call-window",
      "forum-popout",
      "activity-panel",
   ] {
      let panel = panel_by_id(id).unwrap();
      assert!(!panel.supported, "{id}");
      assert!(
         panel.hide_id.is_some()
            == !matches!(id, "call-window" | "forum-popout" | "activity-panel"),
         "{id}"
      );
   }
   let h = TestHarnessV2::<ChannelListCollapse>::new();
   let defaults = ChannelListCollapseSettings::load(&h.host().v1);
   for panel in PANELS.iter().filter(|p| p.supported) {
      assert!(panel.hide_id.is_some(), "{}", panel.id);
      if panel.id == "channel-list" {
         continue;
      }
      assert_eq!(panel.scope, PanelScope::Global);
      assert!(defaults.show_button_for(panel.id), "{}", panel.id);
   }
   for panel in PANELS {
      assert!(panel.icon_name_is_safe(), "{}", panel.id);
      assert!(!panel.default_collapsed, "{}", panel.id);
   }
   assert!(PANELS.iter().all(|p| !p.default_collapsed));
   assert_eq!(default_collapsed_panels(), BTreeSet::new());
}

trait PanelIconCheck {
   fn icon_name_is_safe(&self) -> bool;
}

impl PanelIconCheck for Panel {
   fn icon_name_is_safe(&self) -> bool {
      matches!(
         self.icon,
         "ChevronSmallDown"
            | "GlobeEarth"
            | "UserCircle"
            | "User"
            | "PencilSparkle"
            | "Screen"
            | "Settings"
            | "Browser"
            | "VoiceNormal"
            | "Book"
            | "GameController"
      )
   }
}

#[test]
fn settings_defaults_keep_the_legacy_keys_and_use_the_ctrl_shift_family() {
   let h = TestHarnessV2::<ChannelListCollapse>::new();
   let settings = ChannelListCollapseSettings::load(&h.host().v1);
   assert!(settings.show_button);
   assert_eq!(settings.collapse_target, "sidebar");
   assert_eq!(settings.shortcut, "ctrl-shift-backspace");
   assert_eq!(settings.panel_shortcut("message-input"), Some("f9"));
   assert!(settings.show_button_for("message-input"));
   assert_eq!(settings.panel_shortcut("profile"), Some("f10"));
   assert!(settings.show_button_for("profile"));
   assert_eq!(settings.panel_shortcut("server-list"), Some("f8"));
   assert!(settings.show_button_for("server-list"));
   for id in ["members-list", "window-bar", "user-area", "search-panel"] {
      assert_eq!(settings.panel_shortcut(id), None, "{id}");
      assert!(!settings.show_button_for(id), "{id}");
   }
   let chords = collect_keybinds(&settings);
   let ctrl_shift = KeyModifiers::CTRL | KeyModifiers::SHIFT;
   assert_eq!(chords, vec![
      KeyChord {
         key:       ChordKey::Backspace,
         modifiers: ctrl_shift,
      },
      KeyChord {
         key:       ChordKey::F8,
         modifiers: ctrl_shift,
      },
      KeyChord {
         key:       ChordKey::F10,
         modifiers: ctrl_shift,
      },
      KeyChord {
         key:       ChordKey::F9,
         modifiers: ctrl_shift,
      },
   ]);
   // Shortcut-capable panels plus the channel list fit in eight chords.
   assert!(chord_actions(&settings).len() <= MAX_KEYBINDS);
}

#[test]
fn shortcut_options_are_readable_and_share_the_ctrl_shift_family() {
   let schema = ChannelListCollapseSettings::schema();
   for key in [
      "shortcut",
      "shortcutServerList",
      "shortcutMessageInput",
      "shortcutProfile",
   ] {
      let def = schema.iter().find(|d| d.key == key).unwrap();
      let SettingKind::Select(spec) = &def.kind else {
         panic!("{key} is not a select");
      };
      assert!(spec.options.iter().any(|o| o.label == "Off"));
      for option in &spec.options {
         assert!(
            option.label == "Off" || option.label.starts_with("Ctrl+Shift+"),
            "{key}: {}",
            option.label
         );
      }
      assert!(spec.options.len() <= 10);
   }
   let ctrl_shift = KeyModifiers::CTRL | KeyModifiers::SHIFT;
   for (legacy, key) in [
      ("f8", ChordKey::F8),
      ("f9", ChordKey::F9),
      ("f10", ChordKey::F10),
      ("f11", ChordKey::F11),
      ("f12", ChordKey::F12),
   ] {
      assert_eq!(
         chord_for(legacy),
         Some(KeyChord {
            key,
            modifiers: ctrl_shift,
         })
      );
   }
   assert_eq!(
      chord_for("ctrl-alt-backspace"),
      Some(KeyChord {
         key:       ChordKey::Backspace,
         modifiers: ctrl_shift,
      })
   );
   assert!(chord_for("off").is_none());
   assert_eq!(shortcut_label("f9"), Some("Ctrl+Shift+F9"));
   assert_eq!(
      shortcut_label("ctrl-shift-delete"),
      Some("Ctrl+Shift+Delete")
   );
}

#[test]
fn panel_store_whitelist_and_bound() {
   assert_eq!(
      parse_panels(
         "message-input, profile, server-list, nope, channel-list, members-list, window-bar, message-input"
      ),
      BTreeSet::from(["message-input", "profile", "server-list"])
   );
   assert!(parse_panels("").is_empty());
   let stored = BTreeSet::from(["message-input", "profile", "server-list"]);
   assert_eq!(
      serialize_panels(&stored),
      "message-input,profile,server-list"
   );
   assert_eq!(parse_panels(&serialize_panels(&stored)), stored);
   assert!(
      MAX_COLLAPSED_PANELS
         >= PANELS
            .iter()
            .filter(|p| p.supported && p.scope == PanelScope::Global)
            .count()
   );
}

#[test]
fn a_panel_toggles_hides_persists_and_shows_its_state_on_the_button() {
   let mut h = TestHarnessV2::<ChannelListCollapse>::new();
   h.enable().unwrap();
   assert!(
      h.dispatch_ui(&panel_node(COMPOSER_AREA_ID, TARGET_MESSAGE_INPUT))
         .is_empty()
   );
   let buttons = button_specs(&header_ops(&mut h));
   let message = buttons
      .iter()
      .find(|b| b.action_id == "toggle_message_input")
      .unwrap();
   assert_eq!(
      message.tooltip.as_deref(),
      Some("Hide message input (Ctrl+Shift+F9)")
   );
   assert!(!message.active);

   h.dispatch_ui_action(&action("toggle_message_input"));
   assert_eq!(
      h.dispatch_ui(&panel_node(COMPOSER_AREA_ID, TARGET_MESSAGE_INPUT)),
      vec![UiOp::Hide]
   );
   let buttons = button_specs(&header_ops(&mut h));
   let message = buttons
      .iter()
      .find(|b| b.action_id == "toggle_message_input")
      .unwrap();
   assert_eq!(
      message.tooltip.as_deref(),
      Some("Show message input (Ctrl+Shift+F9)")
   );
   assert!(message.active);
   assert!(h.plugin().is_panel_collapsed("message-input"));
   assert_eq!(
      h.host().v1.store.get(PANEL_STORE_KEY).map(String::as_str),
      Some("message-input")
   );

   // A new session with the same store still hides the panel.
   let stored = h.host().v1.store.get(PANEL_STORE_KEY).cloned().unwrap();
   h.disable();
   let mut again = TestHarnessV2::<ChannelListCollapse>::new();
   again
      .host_mut()
      .v1
      .store
      .insert(PANEL_STORE_KEY.to_owned(), stored);
   again.enable().unwrap();
   assert_eq!(
      again.dispatch_ui(&panel_node(COMPOSER_AREA_ID, TARGET_MESSAGE_INPUT)),
      vec![UiOp::Hide]
   );
   again.dispatch_ui_action(&action("toggle_message_input"));
   assert!(
      again
         .dispatch_ui(&panel_node(COMPOSER_AREA_ID, TARGET_MESSAGE_INPUT))
         .is_empty()
   );
   assert!(!again.plugin().is_panel_collapsed("message-input"));
}

#[test]
fn profile_popout_hides_as_an_overlay_and_the_hotkey_still_works() {
   let mut h = TestHarnessV2::<ChannelListCollapse>::new();
   h.enable().unwrap();
   // The native profile button is moved into the row; the plugin has no
   // profile button of its own.
   assert!(buttons_from_ops(&header_ops(&mut h)).is_empty());
   assert_eq!(
      h.host().header_row_native,
      Some((PROFILE_NATIVE_AUTOMATION.to_owned(), 0))
   );
   assert!(
      h.dispatch_ui(&panel_node(PROFILE_POPOUT_ID, TARGET_PROFILE))
         .is_empty()
   );

   let f10 = chord_for("f10").unwrap();
   h.dispatch_keybind(&KeybindEvent {
      chord:         f10,
      gesture_token: 1,
   });
   assert_eq!(
      h.dispatch_ui(&panel_node(PROFILE_POPOUT_ID, TARGET_PROFILE)),
      vec![UiOp::Hide]
   );
   assert!(h.plugin().is_panel_collapsed("profile"));
   assert_eq!(
      h.host().v1.store.get(PANEL_STORE_KEY).map(String::as_str),
      Some("profile")
   );
   assert_eq!(
      h.host().v1.css.as_deref(),
      Some("#profile-popout { display: none; }\n#dm-profile-aside { display: none; }\n")
   );
   // Never a plugin profile button, neither User nor EyeSlash.
   let buttons = buttons_from_ops(&header_ops(&mut h));
   assert!(buttons.iter().all(|b| {
      b.action_id != "toggle_profile" && b.icon_name != "User" && b.icon_name != "EyeSlash"
   }));

   h.set_setting("showProfileButton", SettingValue::Bool(false));
   let _ = header_ops(&mut h);
   assert_eq!(h.host().header_row_native, None);
   // The shortcut and stored state still work.
   h.set_setting("shortcutProfile", SettingValue::String("f11".to_owned()));
   let f11 = chord_for("f11").unwrap();
   assert!(h.host().keybinds.contains(&f11));
   assert_eq!(h.host().keybinds.len(), 4);
   h.dispatch_keybind(&KeybindEvent {
      chord:         f11,
      gesture_token: 2,
   });
   assert!(!h.plugin().is_panel_collapsed("profile"));
   assert!(
      h.dispatch_ui(&panel_node(PROFILE_POPOUT_ID, TARGET_PROFILE))
         .is_empty()
   );
}

#[test]
fn header_groups_buttons_and_honours_each_show_setting() {
   let mut h = TestHarnessV2::<ChannelListCollapse>::new();
   h.enable().unwrap();
   let panels = [(COMPOSER_AREA_ID, TARGET_MESSAGE_INPUT)];
   let frame = |h: &mut TestHarnessV2<ChannelListCollapse>| {
      for (id, target) in panels {
         assert!(h.dispatch_ui(&panel_node(id, target)).is_empty());
      }
      header_ops(h)
   };
   open_server(&mut h, OWLS);
   let buttons = button_specs(&frame(&mut h));
   assert_eq!(
      buttons
         .iter()
         .map(|b| b.action_id.as_str())
         .collect::<Vec<_>>(),
      vec![ACTION_TOGGLE, "toggle_message_input"]
   );
   // The native profile button goes after the chevron and before the message
   // input button.
   assert_eq!(
      h.host().header_row_native,
      Some((PROFILE_NATIVE_AUTOMATION.to_owned(), 1))
   );
   h.set_setting("showMessageInputButton", SettingValue::Bool(false));
   let buttons = button_specs(&frame(&mut h));
   assert_eq!(
      buttons
         .iter()
         .map(|b| b.action_id.as_str())
         .collect::<Vec<_>>(),
      vec![ACTION_TOGGLE]
   );
   assert_eq!(
      h.host().header_row_native,
      Some((PROFILE_NATIVE_AUTOMATION.to_owned(), 1))
   );
   h.set_setting("showButton", SettingValue::Bool(false));
   assert!(buttons_from_ops(&frame(&mut h)).is_empty());
   assert_eq!(
      h.host().header_row_native,
      Some((PROFILE_NATIVE_AUTOMATION.to_owned(), 0))
   );
   h.set_setting("showProfileButton", SettingValue::Bool(false));
   let _ = frame(&mut h);
   assert_eq!(h.host().header_row_native, None);
}

fn row_ids(ops: &[UiOp]) -> Vec<&str> {
   let [UiOp::PushElement(UiElement::Row(row))] = ops else {
      panic!("the header buttons must share one row: {ops:?}");
   };
   row.children
      .iter()
      .map(|leaf| {
         match leaf {
            UiLeafElement::IconButton(button) => button.action_id.as_str(),
            other => panic!("not an icon button: {other:?}"),
         }
      })
      .collect()
}

#[test]
fn the_native_profile_button_joins_the_header_row_between_globe_and_wand() {
   let mut h = TestHarnessV2::<ChannelListCollapse>::new();
   h.enable().unwrap();
   open_server(&mut h, OWLS);
   assert!(
      h.dispatch_ui(&panel_node(RAIL_NAV_ID, TARGET_SERVER_LIST))
         .is_empty()
   );
   assert!(
      h.dispatch_ui(&panel_node(COMPOSER_AREA_ID, TARGET_MESSAGE_INPUT))
         .is_empty()
   );
   let ops = header_ops(&mut h);
   let [UiOp::PushElement(UiElement::Row(row))] = ops.as_slice() else {
      panic!("the header buttons must share one row: {ops:?}");
   };
   assert_eq!(row.gap_px, Some(2.0));
   assert_eq!(row_ids(&ops), vec![
      ACTION_TOGGLE,
      "toggle_server_list",
      "toggle_message_input"
   ]);
   // The plugin adds no profile button, no User and no EyeSlash.
   for button in buttons_from_ops(&ops) {
      assert_ne!(button.action_id, "toggle_profile");
      assert_ne!(button.icon_name, "User");
      assert_ne!(button.icon_name, "EyeSlash");
   }
   // The host puts Discord's own two-people button into the row between the
   // globe and the wand: one native profile button, nothing else.
   assert_eq!(
      h.host().header_row_native,
      Some((PROFILE_NATIVE_AUTOMATION.to_owned(), 2))
   );
   assert_eq!(
      h.host()
         .header_row_native_calls
         .iter()
         .filter(|(automation, index)| {
            automation.as_deref() == Some(PROFILE_NATIVE_AUTOMATION) && *index == 2
         })
         .count(),
      1
   );

   // In a DM there is no chevron: [globe] [native profile] [wand].
   open_dms(&mut h);
   let ops = header_ops(&mut h);
   assert_eq!(row_ids(&ops), vec![
      "toggle_server_list",
      "toggle_message_input"
   ]);
   assert_eq!(
      h.host().header_row_native,
      Some((PROFILE_NATIVE_AUTOMATION.to_owned(), 1))
   );

   // Ctrl+Shift+F10 still hides and shows the profile popout.
   let f10 = chord_for("f10").unwrap();
   h.dispatch_keybind(&KeybindEvent {
      chord:         f10,
      gesture_token: 1,
   });
   assert_eq!(
      h.dispatch_ui(&panel_node(PROFILE_POPOUT_ID, TARGET_PROFILE)),
      vec![UiOp::Hide]
   );
   assert!(h.plugin().is_panel_collapsed("profile"));
   assert_eq!(
      h.host().v1.css.as_deref(),
      Some("#profile-popout { display: none; }\n#dm-profile-aside { display: none; }\n")
   );
   h.dispatch_keybind(&KeybindEvent {
      chord:         f10,
      gesture_token: 2,
   });
   assert!(!h.plugin().is_panel_collapsed("profile"));
   assert!(
      h.dispatch_ui(&panel_node(PROFILE_POPOUT_ID, TARGET_PROFILE))
         .is_empty()
   );
}

#[test]
fn unsupported_panels_have_no_button_and_ignore_their_action() {
   let mut h = TestHarnessV2::<ChannelListCollapse>::new();
   h.enable().unwrap();
   open_server(&mut h, OWLS);
   for (id, target) in [
      (MEMBER_LIST_ASIDE_ID, 10),
      (TITLE_BAR_ID, 11),
      (USER_PANELS_HOST_ID, TARGET_USER_PANELS_HOST),
   ] {
      assert!(h.dispatch_ui(&panel_node(id, target)).is_empty());
   }
   let buttons = button_specs(&header_ops(&mut h));
   assert_eq!(
      buttons
         .iter()
         .map(|b| b.action_id.as_str())
         .collect::<Vec<_>>(),
      vec![ACTION_TOGGLE]
   );
   for id in [
      "toggle_members_list",
      "toggle_window_bar",
      "toggle_user_area",
      "toggle_search_panel",
   ] {
      h.dispatch_ui_action(&action(id));
   }
   assert!(!h.host().v1.store.contains_key(PANEL_STORE_KEY));
   assert_eq!(
      h.dispatch_ui(&panel_node(USER_PANELS_HOST_ID, TARGET_USER_PANELS_HOST)),
      Vec::new()
   );
   // The channel list still hides the user panel as part of its column.
   h.dispatch_ui_action(&toggle_action());
   assert_host_collapsed(&mut h);
}

#[test]
fn panel_shortcuts_toggle_their_panel_and_duplicates_are_never_sent() {
   let mut h = TestHarnessV2::<ChannelListCollapse>::new();
   h.enable().unwrap();
   open_server(&mut h, OWLS);
   h.set_setting("shortcut", SettingValue::String("f8".to_owned()));
   h.set_setting(
      "shortcutMessageInput",
      SettingValue::String("f9".to_owned()),
   );
   h.set_setting("shortcutProfile", SettingValue::String("off".to_owned()));
   let f9 = chord_for("f9").unwrap();
   let f8 = chord_for("f8").unwrap();
   assert_eq!(h.host().keybinds, vec![f8, f9]);

   h.dispatch_ui(&panel_node(COMPOSER_AREA_ID, TARGET_MESSAGE_INPUT));
   h.dispatch_keybind(&KeybindEvent {
      chord:         f9,
      gesture_token: 1,
   });
   assert!(h.plugin().is_panel_collapsed("message-input"));

   // The channel list and a panel may not share a chord; the channel list wins.
   h.set_setting(
      "shortcutMessageInput",
      SettingValue::String("f8".to_owned()),
   );
   assert_eq!(h.host().keybinds, vec![f8]);
   h.dispatch_keybind(&KeybindEvent {
      chord:         f8,
      gesture_token: 2,
   });
   assert!(h.plugin().is_collapsed(OWLS_ID));
   // Message input kept its earlier collapsed state; a second F8 opens the
   // channel list again and still leaves the panel alone.
   let was_panel_collapsed = h.plugin().is_panel_collapsed("message-input");
   h.dispatch_keybind(&KeybindEvent {
      chord:         f8,
      gesture_token: 3,
   });
   assert_eq!(
      h.plugin().is_panel_collapsed("message-input"),
      was_panel_collapsed
   );
}

#[test]
fn keybind_helper_dedupes_and_caps_at_eight() {
   let keys = [
      ChordKey::F1,
      ChordKey::F2,
      ChordKey::F3,
      ChordKey::F4,
      ChordKey::F5,
      ChordKey::F6,
      ChordKey::F7,
      ChordKey::F8,
      ChordKey::F9,
      ChordKey::F10,
   ];
   let chords: Vec<KeyChord> = keys
      .iter()
      .map(|&key| {
         KeyChord {
            key,
            modifiers: KeyModifiers::EMPTY,
         }
      })
      .collect();
   let mut with_dupes = chords.clone();
   with_dupes.insert(0, chords[0]);
   let kept = dedupe_keybinds(with_dupes);
   assert_eq!(kept.len(), MAX_KEYBINDS);
   assert_eq!(kept, chords[..MAX_KEYBINDS].to_vec());
}

#[test]
fn css_generation_fallback_and_disable_clear() {
   let mut h = TestHarnessV2::<ChannelListCollapse>::new();
   h.enable().unwrap();
   assert!(h.host().v1.css.is_none());

   h.dispatch_ui(&panel_node(COMPOSER_AREA_ID, TARGET_MESSAGE_INPUT));
   h.dispatch_ui_action(&action("toggle_message_input"));
   assert_eq!(
      h.host().v1.css.as_deref(),
      Some("#composer-area { display: none; }\n")
   );

   h.disable();
   assert!(h.host().v1.css.is_none());
   assert!(h.host().ui_targets.is_empty());
   assert!(h.host().keybinds.is_empty());
   assert!(!h.plugin().is_panel_collapsed("message-input"));

   // Re-enabling restores the stored panel and its CSS.
   h.enable().unwrap();
   assert_eq!(
      h.host().v1.css.as_deref(),
      Some("#composer-area { display: none; }\n")
   );

   // A host that refuses the CSS still hides the panels, with one log line.
   h.host_mut().v1.grants.remove(&Grant::DynamicTheme);
   open_server(&mut h, OWLS);
   h.dispatch_ui_action(&toggle_action());
   assert!(h.host().sidebar_collapsed);
   let warnings = h
      .host()
      .v1
      .logs
      .iter()
      .filter(|(level, message)| {
         *level == LogLevel::Warn && message.contains("dynamic CSS was refused")
      })
      .count();
   assert_eq!(warnings, 1);
   assert_eq!(
      h.dispatch_ui(&panel_node(COMPOSER_AREA_ID, TARGET_MESSAGE_INPUT)),
      vec![UiOp::Hide]
   );
   h.dispatch_ui_action(&action("toggle_message_input"));
   assert!(
      h.dispatch_ui(&panel_node(COMPOSER_AREA_ID, TARGET_MESSAGE_INPUT))
         .is_empty()
   );
   let warnings_after = h
      .host()
      .v1
      .logs
      .iter()
      .filter(|(level, message)| {
         *level == LogLevel::Warn && message.contains("dynamic CSS was refused")
      })
      .count();
   assert_eq!(warnings_after, 1);
}

#[test]
fn dynamic_css_uses_registry_ids_and_channel_state() {
   let mut collapsed = BTreeSet::new();
   assert_eq!(dynamic_css(&collapsed, false), "");
   collapsed.insert("message-input");
   assert_eq!(
      dynamic_css(&collapsed, true),
      "#channel-list-box { display: none; }\n#composer-area { display: none; }\n"
   );
   collapsed.insert("server-list");
   assert_eq!(
      dynamic_css(&collapsed, false),
      "#rail-nav { display: none; }\n#composer-area { display: none; }\n"
   );
}

#[test]
fn server_list_panel_uses_the_host_and_falls_back_to_hiding_the_rail() {
   let mut h = TestHarnessV2::<ChannelListCollapse>::new();
   h.enable().unwrap();
   assert!(
      h.dispatch_ui(&panel_node(RAIL_NAV_ID, TARGET_SERVER_LIST))
         .is_empty()
   );
   let buttons = button_specs(&header_ops(&mut h));
   assert_eq!(
      buttons
         .iter()
         .map(|b| b.action_id.as_str())
         .collect::<Vec<_>>(),
      vec!["toggle_server_list"]
   );
   assert_eq!(
      h.host().header_row_native,
      Some((PROFILE_NATIVE_AUTOMATION.to_owned(), 1))
   );
   assert_eq!(buttons[0].action_id, "toggle_server_list");
   assert_eq!(
      buttons[0].tooltip.as_deref(),
      Some("Hide server list (Ctrl+Shift+F8)")
   );
   assert_eq!(buttons[0].icon_name, "GlobeEarth");
   assert!(!buttons[0].active);

   h.dispatch_ui_action(&action("toggle_server_list"));
   assert!(h.plugin().is_panel_collapsed("server-list"));
   assert!(h.host().server_list_collapsed);
   assert_eq!(h.host().server_list_collapse_calls, vec![false, true]);
   assert_eq!(
      h.host().v1.store.get(PANEL_STORE_KEY).map(String::as_str),
      Some("server-list")
   );
   assert!(
      h.dispatch_ui(&panel_node(RAIL_NAV_ID, TARGET_SERVER_LIST))
         .is_empty()
   );
   let buttons = button_specs(&header_ops(&mut h));
   assert!(
      buttons
         .iter()
         .any(|b| b.action_id == "toggle_server_list" && b.active)
   );

   h.dispatch_keybind(&KeybindEvent {
      chord:         chord_for("f8").unwrap(),
      gesture_token: 1,
   });
   assert!(!h.plugin().is_panel_collapsed("server-list"));
   assert!(!h.host().server_list_collapsed);

   // A host without the rail hook still hides the rail node.
   h.host_mut().server_list_collapse_unavailable = true;
   h.dispatch_ui_action(&action("toggle_server_list"));
   assert!(!h.host().server_list_collapsed);
   assert_eq!(
      h.dispatch_ui(&panel_node(RAIL_NAV_ID, TARGET_SERVER_LIST)),
      vec![UiOp::Hide]
   );
   h.disable();
   assert!(!h.host().server_list_collapsed);
}
