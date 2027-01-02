//! `ChannelListCollapse` ABI v2 WASM Component plugin for Phencord.
//!
//! Collapses the channel list of a server, the server list, the message input
//! and user profile popouts with buttons in the channel header or key
//! combinations, and remembers the choices in the plugin's own store. The
//! other CollapsibleUI panels are recorded as host needed in
//! `docs/COLLAPSIBLE-UI-PLAN.md`.

#![cfg_attr(not(target_arch = "wasm32"), forbid(unsafe_code))]
#![deny(unsafe_code)]

mod registry;
mod settings;
#[cfg(test)] mod tests;

use std::collections::BTreeSet;

use phencord_sdk::{
   Cx,
   CxV2,
   KeybindEvent,
   Plugin,
   PluginError,
   PluginManifest,
   PluginManifestV2,
   PluginV2,
   SettingValue,
   UiActionEvent,
   UiBoxSpec,
   UiElement,
   UiIconButtonSpec,
   UiLeafElement,
   UiNodeSnapshot,
   UiOp,
};
pub use registry::*;
pub use settings::ChannelListCollapseSettings;

fn icon_button(
   action_id: &str,
   icon: &str,
   noun: &str,
   collapsed: bool,
   shortcut: Option<&str>,
) -> UiLeafElement {
   let action = if collapsed { "Show" } else { "Hide" };
   let tooltip = match shortcut {
      Some(keys) => format!("{action} {noun} ({keys})"),
      None => format!("{action} {noun}"),
   };
   UiLeafElement::IconButton(UiIconButtonSpec {
      action_id:    action_id.to_owned(),
      icon_name:    icon.to_owned(),
      tooltip:      Some(tooltip),
      target_id:    None,
      payload_json: None,
      color:        None,
      active:       collapsed,
   })
}

/// The header button that collapses or opens the channel list.
pub fn toggle_button(collapsed: bool) -> UiElement {
   UiElement::Leaf(icon_button(
      ACTION_TOGGLE,
      if collapsed {
         "ChevronSmallRight"
      } else {
         "ChevronSmallDown"
      },
      "channel list",
      collapsed,
      None,
   ))
}

#[phencord_sdk::plugin_v2(
    id = "channelListCollapse",
    name = "ChannelListCollapse",
    description = "Collapses the channel list of a server, the server list, the message input and user profile popouts with buttons or shortcuts, and remembers the channel list choice for each server",
    authors = ["GekkeTovie"],
    tags = ["Appearance", "Servers", "Shortcuts"],
    default_enabled = false,
    requires_restart = false,
    needs = [LocalStore, UiSurface, DynamicTheme],
    needs_v2 = [UiTapLayout, Keybind],
    hooks = [UiLayout, UiAction, Keybind],
)]
#[derive(Debug, Default)]
pub struct ChannelListCollapse {
   enabled:          bool,
   hydrated:         bool,
   /// Servers whose channel list is collapsed by hand.
   collapsed:        BTreeSet<String>,
   /// Global panels that are collapsed.
   collapsed_panels: BTreeSet<&'static str>,
   /// The server whose channel list is on screen, `None` when another list is
   /// there or before any server is open.
   active_guild:     Option<String>,
   /// Last collapse state sent to the host layout library.
   host_collapsed:   bool,
   /// Last server list collapse state sent to the host layout library.
   host_server_list: bool,
   /// Header row child index the native profile button was last moved to,
   /// `None` while it stays in Discord's own toolbar.
   host_profile_row: Option<u32>,
   /// Panels whose target has been on screen in this session.
   seen:             BTreeSet<&'static str>,
   /// Only one log line when the host refuses the dynamic CSS.
   css_logged:       bool,
}

impl ChannelListCollapse {
   pub fn is_collapsed(&self, guild: &str) -> bool {
      self.collapsed.contains(guild)
   }

   pub fn active_guild(&self) -> Option<&str> {
      self.active_guild.as_deref()
   }

   pub fn is_panel_collapsed(&self, panel_id: &str) -> bool {
      self.collapsed_panels.contains(panel_id)
   }

   fn active_is_collapsed(&self) -> bool {
      self
         .active_guild
         .as_deref()
         .is_some_and(|guild| self.collapsed.contains(guild))
   }

   fn hydrate(&mut self, cx: &mut CxV2<'_, ChannelListCollapseSettings>) {
      if self.hydrated {
         return;
      }
      if let Ok(Some(raw)) = cx.store().get(STORE_KEY) {
         self.collapsed = parse_store(&raw);
      }
      self.collapsed_panels = match cx.store().get(PANEL_STORE_KEY) {
         Ok(Some(raw)) => parse_panels(&raw),
         _ => default_collapsed_panels(),
      };
      self.hydrated = true;
   }

   fn sync_keybinds(&self, cx: &mut CxV2<'_, ChannelListCollapseSettings>) {
      let chords = collect_keybinds(cx.settings());
      let _ = cx.keybinds().set_keybinds(&chords);
   }

   /// Tells the host layout library whether the outer sidebar column should
   /// collapse. Only the whole-sidebar target needs it; the channel-list-only
   /// target keeps the outer sidebar and hides just the list.
   fn sync_host_collapse(&mut self, cx: &mut CxV2<'_, ChannelListCollapseSettings>) {
      let want =
         self.enabled && cx.settings().collapse_target == "sidebar" && self.active_is_collapsed();
      if self.host_collapsed == want {
         return;
      }
      let sent = cx.ui_tap().set_sidebar_collapsed(want).is_ok();
      if sent || !want {
         self.host_collapsed = want;
      }
   }

   /// Sends the registry CSS to the host, or clears it when nothing is
   /// collapsed. A refusal is logged at most once and never breaks a toggle.
   fn sync_css(&mut self, cx: &mut CxV2<'_, ChannelListCollapseSettings>) {
      let css = dynamic_css(&self.collapsed_panels, self.active_is_collapsed());
      let result = if css.is_empty() {
         cx.ui().clear_css()
      } else {
         cx.ui().set_css(&css)
      };
      if result.is_err() && !css.is_empty() && !self.css_logged {
         self.css_logged = true;
         cx.log()
            .warn("channelListCollapse: dynamic CSS was refused by the host");
      }
   }

   /// Tells the host layout library whether the server rail column should
   /// collapse to zero width.
   fn sync_host_server_list(&mut self, cx: &mut CxV2<'_, ChannelListCollapseSettings>) {
      let want = self.enabled && self.collapsed_panels.contains("server-list");
      if self.host_server_list == want {
         return;
      }
      let sent = cx.ui_tap().set_server_list_collapsed(want).is_ok();
      if sent || !want {
         self.host_server_list = want;
      }
   }

   /// Collapses or opens the active server and stores the choice for it.
   fn toggle_active(&mut self, cx: &mut CxV2<'_, ChannelListCollapseSettings>) -> bool {
      let Some(guild) = self.active_guild.clone() else {
         return false;
      };
      if !self.collapsed.remove(&guild) {
         if self.collapsed.len() >= MAX_COLLAPSED_GUILDS {
            self.collapsed.pop_first();
         }
         self.collapsed.insert(guild);
      }
      let _ = cx.store().set(STORE_KEY, &serialize_store(&self.collapsed));
      self.sync_host_collapse(cx);
      self.sync_css(cx);
      let _ = cx.ui().request_refresh();
      true
   }

   /// Collapses or opens a global panel and stores the choice.
   fn toggle_panel(
      &mut self,
      cx: &mut CxV2<'_, ChannelListCollapseSettings>,
      panel_id: &'static str,
   ) -> bool {
      if panel_id == "channel-list" || global_panel_id(panel_id).is_none() {
         return false;
      }
      if !self.collapsed_panels.remove(panel_id) {
         if self.collapsed_panels.len() >= MAX_COLLAPSED_PANELS {
            self.collapsed_panels.pop_first();
         }
         self.collapsed_panels.insert(panel_id);
      }
      let _ = cx
         .store()
         .set(PANEL_STORE_KEY, &serialize_panels(&self.collapsed_panels));
      self.sync_host_server_list(cx);
      self.sync_css(cx);
      let _ = cx.ui().request_refresh();
      true
   }

   /// Whether the channel list column node at `idx` must be hidden.
   fn channel_hides(&self, idx: u16, settings: &ChannelListCollapseSettings) -> bool {
      if !self.active_is_collapsed() {
         return false;
      }
      if settings.collapse_target == "sidebar" && self.host_collapsed {
         matches!(idx, TARGET_CHANNEL_SIDEBAR | TARGET_USER_PANELS_HOST)
      } else {
         idx == TARGET_CHANNEL_LIST
      }
   }

   fn mark_seen(&mut self, panel_id: &'static str) {
      self.seen.insert(panel_id);
   }

   /// A panel gets a header button once its target has been laid out.
   fn panel_present(&self, panel_id: &str) -> bool {
      self.seen.contains(panel_id)
   }

   /// Leaf buttons for every panel whose button is on. A global panel gets
   /// its button once its target has been laid out. The profile panel has no
   /// plugin button: its native Discord button is moved into this row instead
   /// (see [`Self::profile_row_index`]).
   fn header_buttons(&self, settings: &ChannelListCollapseSettings) -> Vec<UiLeafElement> {
      let mut buttons = Vec::new();
      if settings.show_button && self.active_guild.is_some() {
         let collapsed = self.active_is_collapsed();
         buttons.push(icon_button(
            ACTION_TOGGLE,
            if collapsed {
               "ChevronSmallRight"
            } else {
               "ChevronSmallDown"
            },
            "channel list",
            collapsed,
            shortcut_label(&settings.shortcut),
         ));
      }
      for panel in PANELS {
         if !panel.supported || panel.scope != PanelScope::Global || panel.id == "profile" {
            continue;
         }
         if !settings.show_button_for(panel.id) || !self.panel_present(panel.id) {
            continue;
         }
         let collapsed = self.collapsed_panels.contains(panel.id);
         buttons.push(icon_button(
            panel.action_id,
            panel.icon,
            &panel.name.to_ascii_lowercase(),
            collapsed,
            settings.panel_shortcut(panel.id).and_then(shortcut_label),
         ));
      }
      buttons
   }

   /// Where the native Discord profile button belongs in the header row: the
   /// number of plugin buttons before the profile panel in registry order. The
   /// native button is the only profile button; the plugin adds none.
   fn profile_row_index(&self, settings: &ChannelListCollapseSettings) -> Option<u32> {
      if !settings.show_button_for("profile") {
         return None;
      }
      let mut before = 0u32;
      if settings.show_button && self.active_guild.is_some() {
         before += 1;
      }
      if settings.show_button_for("server-list") && self.panel_present("server-list") {
         before += 1;
      }
      Some(before)
   }

   /// Tells the host where to move the native profile button, when that
   /// changed. A host that refuses the move leaves the button in its toolbar.
   fn sync_header_row_native(&mut self, cx: &mut CxV2<'_, ChannelListCollapseSettings>) {
      let want = self.profile_row_index(cx.settings());
      if self.host_profile_row == want {
         return;
      }
      let sent = match want {
         Some(index) => {
            cx.ui_tap()
               .set_header_row_native(Some(PROFILE_NATIVE_AUTOMATION), index)
               .is_ok()
         },
         None => cx.ui_tap().set_header_row_native(None, 0).is_ok(),
      };
      if sent {
         self.host_profile_row = want;
      }
   }

   pub fn apply_enable(
      &mut self,
      cx: &mut CxV2<'_, ChannelListCollapseSettings>,
   ) -> Result<(), PluginError> {
      self.enabled = true;
      self.hydrate(cx);
      cx.ui_tap().set_ui_targets(&collapse_targets())?;
      self.sync_keybinds(cx);
      self.host_collapsed = false;
      self.host_server_list = false;
      if cx.settings().collapse_target == "sidebar" {
         // Ask the host to attach its sidebar collapse hooks now so they are
         // there before anyone clicks.
         let _ = cx.ui_tap().set_sidebar_collapsed(false);
      }
      let _ = cx.ui_tap().set_server_list_collapsed(false);
      self.sync_host_server_list(cx);
      self.host_profile_row = None;
      self.sync_header_row_native(cx);
      self.sync_css(cx);
      Ok(())
   }

   pub fn apply_disable(&mut self, cx: &mut CxV2<'_, ChannelListCollapseSettings>) {
      self.enabled = false;
      self.hydrated = false;
      self.collapsed.clear();
      self.collapsed_panels.clear();
      self.active_guild = None;
      self.seen.clear();
      self.css_logged = false;
      let _ = cx.ui_tap().set_header_row_native(None, 0);
      self.host_profile_row = None;
      if self.host_collapsed {
         let _ = cx.ui_tap().set_sidebar_collapsed(false);
         self.host_collapsed = false;
      }
      if self.host_server_list {
         let _ = cx.ui_tap().set_server_list_collapsed(false);
         self.host_server_list = false;
      }
      let _ = cx.ui().clear_css();
      let _ = cx.ui_tap().set_ui_targets(&[]);
      let _ = cx.keybinds().set_keybinds(&[]);
   }

   pub fn apply_setting_change(
      &mut self,
      cx: &mut CxV2<'_, ChannelListCollapseSettings>,
      key: &str,
   ) {
      cx.reload_settings();
      if !self.enabled {
         return;
      }
      if key.starts_with("shortcut") {
         self.sync_keybinds(cx);
      }
      self.sync_host_collapse(cx);
      self.sync_host_server_list(cx);
      self.sync_header_row_native(cx);
      self.sync_css(cx);
      let _ = cx.ui().request_refresh();
   }

   fn action(&mut self, cx: &mut CxV2<'_, ChannelListCollapseSettings>, action_id: &str) {
      if action_id == ACTION_TOGGLE {
         let _ = self.toggle_active(cx);
         return;
      }
      if let Some(panel) = panel_by_action(action_id) {
         let _ = self.toggle_panel(cx, panel.id);
      }
   }
}

impl Plugin for ChannelListCollapse {
   type Settings = ChannelListCollapseSettings;

   fn manifest() -> PluginManifest {
      ChannelListCollapse::manifest()
   }

   fn enable(&mut self, _cx: &mut Cx<'_, Self::Settings>) -> Result<(), PluginError> {
      Ok(())
   }
}

impl PluginV2 for ChannelListCollapse {
   fn manifest_v2() -> PluginManifestV2 {
      ChannelListCollapse::manifest_v2()
   }

   fn enable_v2(&mut self, cx: &mut CxV2<'_, Self::Settings>) -> Result<(), PluginError> {
      self.apply_enable(cx)
   }

   fn disable_v2(&mut self, cx: &mut CxV2<'_, Self::Settings>) {
      self.apply_disable(cx);
   }

   fn on_setting_changed_v2(
      &mut self,
      cx: &mut CxV2<'_, Self::Settings>,
      key: &str,
      _value: &SettingValue,
   ) {
      self.apply_setting_change(cx, key);
   }

   fn on_ui_action_v2(&mut self, cx: &mut CxV2<'_, Self::Settings>, action: &UiActionEvent) {
      if self.enabled {
         self.action(cx, &action.action_id);
      }
   }

   fn on_keybind(&mut self, cx: &mut CxV2<'_, Self::Settings>, ev: &KeybindEvent) {
      if !self.enabled {
         return;
      }
      if let Some(action_id) = action_for_chord(cx.settings(), ev.chord) {
         self.action(cx, action_id);
      }
   }

   fn on_ui(&mut self, cx: &mut CxV2<'_, Self::Settings>, node: &UiNodeSnapshot) -> Vec<UiOp> {
      if !self.enabled {
         return Vec::new();
      }
      let idx = node.matched_target_idx;
      match idx {
         TARGET_HEADER => {
            self.sync_header_row_native(cx);
            let mut buttons = self.header_buttons(cx.settings());
            match buttons.len() {
               0 => Vec::new(),
               1 => vec![UiOp::PushElement(UiElement::Leaf(buttons.remove(0)))],
               _ => {
                  vec![UiOp::PushElement(UiElement::Row(UiBoxSpec {
                     gap_px:     Some(2.0),
                     padding_px: None,
                     children:   buttons,
                  }))]
               },
            }
         },
         TARGET_CHANNEL_LIST => {
            let Some(guild) = node.id_number.filter(|&id| is_snowflake_u64(id)) else {
               return Vec::new();
            };
            let guild = guild.to_string();
            if self.active_guild.as_deref() != Some(guild.as_str()) {
               self.active_guild = Some(guild);
               self.sync_header_row_native(cx);
               let _ = cx.ui().request_refresh();
            }
            self.sync_host_collapse(cx);
            if self.channel_hides(idx, cx.settings()) {
               vec![UiOp::Hide]
            } else {
               Vec::new()
            }
         },
         TARGET_DM_LIST | TARGET_FAVORITES_LIST | TARGET_DISCOVER_NAV => {
            if self.active_guild.is_some() {
               self.active_guild = None;
               self.sync_host_collapse(cx);
               self.sync_header_row_native(cx);
               self.sync_css(cx);
               let _ = cx.ui().request_refresh();
            }
            Vec::new()
         },
         TARGET_SERVER_LIST => {
            self.mark_seen("server-list");
            self.sync_host_server_list(cx);
            self.sync_header_row_native(cx);
            if self.collapsed_panels.contains("server-list") && !self.host_server_list {
               vec![UiOp::Hide]
            } else {
               Vec::new()
            }
         },
         TARGET_CHANNEL_SIDEBAR | TARGET_USER_PANELS_HOST => {
            if self.channel_hides(idx, cx.settings()) {
               vec![UiOp::Hide]
            } else {
               Vec::new()
            }
         },
         _ => {
            let Some(panel_id) = panel_for_target_idx(idx) else {
               return Vec::new();
            };
            self.mark_seen(panel_id);
            if self.collapsed_panels.contains(panel_id) {
               vec![UiOp::Hide]
            } else {
               Vec::new()
            }
         },
      }
   }
}
