//! Unit tests for `VencordToolbox`.

#![forbid(unsafe_code)]

use phencord_sdk::{
   Grant,
   GrantV2,
   ImplementedHooks,
   SettingKind,
   SettingValue,
   UiActionEvent,
   UiElement,
   UiLeafElement,
   UiNodeSnapshot,
   UiOp,
   testing::TestHarnessV2,
};

use crate::{
   ACTION_COPY_DIAGNOSTICS,
   ACTION_OPEN_PLUGINS,
   ACTION_OPEN_SETTINGS,
   ACTION_RELOAD_ASSETS,
   ACTION_TOGGLE_TOOLBOX,
   VencordToolbox,
   toolbox_targets,
};

/// The row of buttons above the chat of Discord 2.0.102043.
fn header(target_idx: u16) -> UiNodeSnapshot {
   UiNodeSnapshot {
      node_handle:        7,
      matched_target_idx: target_idx,
      id_name:            None,
      id_number:          None,
      automation_id:      None,
      label:              None,
      child_count:        5,
      background_rgba:    None,
      view_id:            Some(1),
      nearest_id:         None,
      ancestors:          Vec::new(),
   }
}

/// Place, action and whether it is lit of every button in the header.
fn buttons(h: &mut TestHarnessV2<VencordToolbox>) -> Vec<(u32, String, bool)> {
   h.dispatch_ui(&header(0))
      .into_iter()
      .map(|op| {
         let UiOp::InsertElement(insert) = op else {
            panic!("only new elements, got {op:?}");
         };
         let UiElement::Leaf(UiLeafElement::IconButton(button)) = insert.element else {
            panic!("only icon buttons, got {:?}", insert.element);
         };
         assert!(button.tooltip.is_some_and(|t| !t.is_empty()));
         (insert.index, button.action_id, button.active)
      })
      .collect()
}

fn click_wrench(h: &mut TestHarnessV2<VencordToolbox>) {
   h.dispatch_ui_action(&UiActionEvent {
      action_id:    ACTION_TOGGLE_TOOLBOX.to_owned(),
      target_id:    None,
      payload_json: None,
   });
}

#[test]
fn manifest_asks_only_for_buttons() {
   let m = VencordToolbox::manifest_v2();
   assert_eq!(m.base.id, "vencordToolbox");
   assert_eq!(m.base.name, "VencordToolbox");
   assert!(!m.base.default_enabled);
   assert_eq!(m.base.needs, vec![Grant::UiSurface]);
   assert_eq!(m.needs_v2, vec![GrantV2::UiTapLayout]);
   assert_eq!(
      m.hooks,
      ImplementedHooks::UI_LAYOUT.union(ImplementedHooks::UI_ACTION)
   );
   assert_eq!(m.base.settings.len(), 1);
   assert_eq!(m.base.settings[0].key, "showPluginMenu");
   assert_eq!(m.base.settings[0].kind, SettingKind::Bool(true));
}

#[test]
fn wrench_stands_before_the_search_box_and_shows_the_shortcuts() {
   let mut h = TestHarnessV2::<VencordToolbox>::new();
   h.enable().expect("enable should succeed");
   assert_eq!(h.host().ui_targets, toolbox_targets());

   let wrench = |at, lit| (at, ACTION_TOGGLE_TOOLBOX.to_owned(), lit);
   assert_eq!(buttons(&mut h), vec![wrench(4, false)]);
   // The settings button is only for the host.
   assert!(h.dispatch_ui(&header(1)).is_empty());

   click_wrench(&mut h);
   assert_eq!(h.host().v1.refresh_requests, 1);
   assert_eq!(buttons(&mut h), vec![
      (4, ACTION_OPEN_PLUGINS.to_owned(), false),
      (5, ACTION_OPEN_SETTINGS.to_owned(), false),
      (6, ACTION_RELOAD_ASSETS.to_owned(), false),
      (7, ACTION_COPY_DIAGNOSTICS.to_owned(), false),
      wrench(8, true),
   ]);

   h.set_setting("showPluginMenu", SettingValue::Bool(false));
   assert_eq!(h.host().v1.refresh_requests, 2);
   assert_eq!(buttons(&mut h)[0].1, ACTION_OPEN_SETTINGS);

   click_wrench(&mut h);
   assert_eq!(buttons(&mut h), vec![wrench(4, false)]);
}

#[test]
fn nothing_stays_after_it_is_switched_off() {
   let mut h = TestHarnessV2::<VencordToolbox>::new();
   h.enable().expect("enable should succeed");
   click_wrench(&mut h);
   h.disable();
   assert!(h.host().ui_targets.is_empty());
   assert!(h.dispatch_ui(&header(0)).is_empty());

   h.enable().expect("enable should succeed");
   assert_eq!(buttons(&mut h).len(), 1, "it starts closed");
}
