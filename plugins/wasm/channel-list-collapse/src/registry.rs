//! Panel registry, UI targets, store helpers and keybind chords.
//!
//! The panel table describes all eleven BetterDiscord CollapsibleUI panels.
//! Only the panels that the live tests proved work with Phencord 0.3.16 are
//! supported: the channel list (host column collapse), the server list (host
//! rail collapse), the message input and the user profile popout. The others
//! are kept in
//! the table with `supported = false` so the host-needed list and the store
//! whitelist stay in one place. See `docs/COLLAPSIBLE-UI-PLAN.md`.

use std::collections::BTreeSet;

use phencord_sdk::{
   ChordKey,
   KeyChord,
   KeyModifiers,
   UiLeafTarget,
   UiTarget,
};

use crate::settings::ChannelListCollapseSettings;

pub const ACTION_TOGGLE: &str = "toggle_channel_list";
pub const STORE_KEY: &str = "collapsed_guilds";
pub const PANEL_STORE_KEY: &str = "collapsed_panels";
pub const MAX_COLLAPSED_GUILDS: usize = 512;
pub const MAX_COLLAPSED_PANELS: usize = 16;
pub const MAX_KEYBINDS: usize = 8;

/// Element ids of the original channel list collapse and the new panels.
pub const CHANNEL_HEADER_ID: &str = "channel-header";
pub const CHANNEL_LIST_BOX_ID: &str = "channel-list-box";
pub const DM_LIST_BOX_ID: &str = "dm-list-box";
pub const FAVORITES_LIST_BOX_ID: &str = "favorites-list-box";
pub const DISCOVER_NAV_ID: &str = "discover-nav";
pub const CHANNEL_SIDEBAR_ID: &str = "channel-sidebar-resize";
pub const USER_PANELS_HOST_ID: &str = "user-panels-host";
pub const RAIL_NAV_ID: &str = "rail-nav";
pub const MEMBER_LIST_ASIDE_ID: &str = "member-list-aside";
pub const PROFILE_POPOUT_ID: &str = "profile-popout";
/// Element id of Discord's docked DM profile panel.
pub const PROFILE_ASIDE_ID: &str = "dm-profile-aside";
/// Automation id of Discord's own two-people profile button in a DM header.
pub const PROFILE_NATIVE_AUTOMATION: &str = "tb-members";
pub const SEARCH_RESULTS_PANEL_ID: &str = "search-results-panel";
pub const COMPOSER_AREA_ID: &str = "composer-area";
pub const TITLE_BAR_ID: &str = "title-bar";

/// Index in [`collapse_targets`] of every kind of node the plugin watches.
pub const TARGET_HEADER: u16 = 0;
pub const TARGET_CHANNEL_LIST: u16 = 1;
pub const TARGET_DM_LIST: u16 = 2;
pub const TARGET_FAVORITES_LIST: u16 = 3;
pub const TARGET_DISCOVER_NAV: u16 = 4;
pub const TARGET_CHANNEL_SIDEBAR: u16 = 5;
pub const TARGET_USER_PANELS_HOST: u16 = 6;
pub const TARGET_MESSAGE_INPUT: u16 = 7;
pub const TARGET_PROFILE: u16 = 8;
pub const TARGET_SERVER_LIST: u16 = 9;
pub const TARGET_PROFILE_ASIDE: u16 = 10;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PanelScope {
   PerServer,
   Global,
}

/// One collapsible panel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Panel {
   /// Stable id used in the store.
   pub id:                &'static str,
   /// Name shown in settings and tooltips.
   pub name:              &'static str,
   /// Action id of its header button.
   pub action_id:         &'static str,
   /// Allowed icon name for its header button.
   pub icon:              &'static str,
   /// Element id tried with `UiOp::Hide` in the live spike.
   pub hide_id:           Option<&'static str>,
   /// Whether this round implements the panel.
   pub supported:         bool,
   /// Per server (channel list) or one global state.
   pub scope:             PanelScope,
   /// Default collapsed state when nothing is stored.
   pub default_collapsed: bool,
}

const fn global_panel(
   id: &'static str,
   name: &'static str,
   action_id: &'static str,
   icon: &'static str,
   hide_id: Option<&'static str>,
   supported: bool,
) -> Panel {
   Panel {
      id,
      name,
      action_id,
      icon,
      hide_id,
      supported,
      scope: PanelScope::Global,
      default_collapsed: false,
   }
}

/// The BetterDiscord CollapsibleUI panel list, with the status proved by the
/// live spike in `docs/COLLAPSIBLE-UI-PLAN.md`.
pub const PANELS: &[Panel] = &[
   Panel {
      id:                "channel-list",
      name:              "Channel List",
      action_id:         ACTION_TOGGLE,
      icon:              "ChevronSmallDown",
      hide_id:           Some(CHANNEL_LIST_BOX_ID),
      supported:         true,
      scope:             PanelScope::PerServer,
      default_collapsed: false,
   },
   global_panel(
      "server-list",
      "Server List",
      "toggle_server_list",
      "GlobeEarth",
      Some(RAIL_NAV_ID),
      true,
   ),
   global_panel(
      "members-list",
      "Members List",
      "toggle_members_list",
      "UserCircle",
      Some(MEMBER_LIST_ASIDE_ID),
      false,
   ),
   global_panel(
      "profile",
      "User Profile",
      "toggle_profile",
      "User",
      Some(PROFILE_POPOUT_ID),
      true,
   ),
   global_panel(
      "message-input",
      "Message Input",
      "toggle_message_input",
      "PencilSparkle",
      Some(COMPOSER_AREA_ID),
      true,
   ),
   global_panel(
      "window-bar",
      "Window Bar",
      "toggle_window_bar",
      "Screen",
      Some(TITLE_BAR_ID),
      false,
   ),
   global_panel(
      "user-area",
      "User Area",
      "toggle_user_area",
      "Settings",
      Some(USER_PANELS_HOST_ID),
      false,
   ),
   global_panel(
      "search-panel",
      "Search Panel",
      "toggle_search_panel",
      "Browser",
      Some(SEARCH_RESULTS_PANEL_ID),
      false,
   ),
   global_panel(
      "call-window",
      "Call Window",
      "toggle_call_window",
      "VoiceNormal",
      None,
      false,
   ),
   global_panel(
      "forum-popout",
      "Forum Popout",
      "toggle_forum_popout",
      "Book",
      None,
      false,
   ),
   global_panel(
      "activity-panel",
      "Activity Panel",
      "toggle_activity_panel",
      "GameController",
      None,
      false,
   ),
];

pub fn panel_by_id(id: &str) -> Option<&'static Panel> {
   PANELS.iter().find(|p| p.id == id)
}

pub fn panel_by_action(action: &str) -> Option<&'static Panel> {
   PANELS.iter().find(|p| p.action_id == action)
}

/// A supported global panel id as a static string, else `None`.
pub fn global_panel_id(id: &str) -> Option<&'static str> {
   PANELS
      .iter()
      .find(|p| p.id == id && p.supported && p.scope == PanelScope::Global)
      .map(|p| p.id)
}

pub fn default_collapsed_panels() -> BTreeSet<&'static str> {
   PANELS
      .iter()
      .filter(|p| p.supported && p.scope == PanelScope::Global && p.default_collapsed)
      .map(|p| p.id)
      .collect()
}

/// Every node the plugin taps, in the order of the `TARGET_*` indices.
///
/// `sidebar-nav` and `channels`, the parents of the channel list, are left
/// out on purpose. Discord does not lay out what is inside a hidden element,
/// so with a hidden parent the list could not tell which server was opened
/// next. Unsupported panels are not tapped, so an old stored id can never
/// hide something.
pub fn collapse_targets() -> Vec<UiTarget> {
   let id = |name: &str| UiTarget::Leaf(UiLeafTarget::Id(name.to_owned()));
   vec![
      UiTarget::Leaf(UiLeafTarget::IdOrAutomation(CHANNEL_HEADER_ID.to_owned())),
      id(CHANNEL_LIST_BOX_ID),
      id(DM_LIST_BOX_ID),
      id(FAVORITES_LIST_BOX_ID),
      id(DISCOVER_NAV_ID),
      id(CHANNEL_SIDEBAR_ID),
      id(USER_PANELS_HOST_ID),
      id(COMPOSER_AREA_ID),
      id(PROFILE_POPOUT_ID),
      id(RAIL_NAV_ID),
      id(PROFILE_ASIDE_ID),
   ]
}

/// The supported global panel that owns a simple hide target.
pub fn panel_for_target_idx(idx: u16) -> Option<&'static str> {
   match idx {
      TARGET_MESSAGE_INPUT => Some("message-input"),
      TARGET_PROFILE | TARGET_PROFILE_ASIDE => Some("profile"),
      _ => None,
   }
}

/// A server id as Discord sends it in a named id.
pub fn is_snowflake_u64(value: u64) -> bool {
   value >= 10_000_000_000_000_000
}

/// Every shortcut in the one Ctrl+Shift family. Old values keep working:
/// `ctrl-alt-backspace` and `f8` to `f12` are mapped into the family.
pub fn chord_for(shortcut: &str) -> Option<KeyChord> {
   let (key, modifiers) = match shortcut {
      "ctrl-shift-backspace" | "ctrl-alt-backspace" => {
         (
            ChordKey::Backspace,
            KeyModifiers::CTRL | KeyModifiers::SHIFT,
         )
      },
      "ctrl-shift-delete" => (ChordKey::Delete, KeyModifiers::CTRL | KeyModifiers::SHIFT),
      "ctrl-shift-enter" => (ChordKey::Enter, KeyModifiers::CTRL | KeyModifiers::SHIFT),
      "ctrl-shift-tab" => (ChordKey::Tab, KeyModifiers::CTRL | KeyModifiers::SHIFT),
      "f8" | "ctrl-shift-f8" => (ChordKey::F8, KeyModifiers::CTRL | KeyModifiers::SHIFT),
      "f9" | "ctrl-shift-f9" => (ChordKey::F9, KeyModifiers::CTRL | KeyModifiers::SHIFT),
      "f10" | "ctrl-shift-f10" => (ChordKey::F10, KeyModifiers::CTRL | KeyModifiers::SHIFT),
      "f11" | "ctrl-shift-f11" => (ChordKey::F11, KeyModifiers::CTRL | KeyModifiers::SHIFT),
      "f12" | "ctrl-shift-f12" => (ChordKey::F12, KeyModifiers::CTRL | KeyModifiers::SHIFT),
      _ => return None,
   };
   Some(KeyChord { key, modifiers })
}

/// The readable label for a shortcut setting value, `None` when off.
pub fn shortcut_label(shortcut: &str) -> Option<&'static str> {
   match shortcut {
      "ctrl-shift-backspace" | "ctrl-alt-backspace" => Some("Ctrl+Shift+Backspace"),
      "ctrl-shift-delete" => Some("Ctrl+Shift+Delete"),
      "ctrl-shift-enter" => Some("Ctrl+Shift+Enter"),
      "ctrl-shift-tab" => Some("Ctrl+Shift+Tab"),
      "f8" | "ctrl-shift-f8" => Some("Ctrl+Shift+F8"),
      "f9" | "ctrl-shift-f9" => Some("Ctrl+Shift+F9"),
      "f10" | "ctrl-shift-f10" => Some("Ctrl+Shift+F10"),
      "f11" | "ctrl-shift-f11" => Some("Ctrl+Shift+F11"),
      "f12" | "ctrl-shift-f12" => Some("Ctrl+Shift+F12"),
      _ => None,
   }
}

/// Drops duplicate chords and keeps at most [`MAX_KEYBINDS`] entries.
pub fn dedupe_keybinds(chords: impl IntoIterator<Item = KeyChord>) -> Vec<KeyChord> {
   let mut out: Vec<KeyChord> = Vec::new();
   for chord in chords {
      if out.contains(&chord) {
         continue;
      }
      out.push(chord);
      if out.len() >= MAX_KEYBINDS {
         break;
      }
   }
   out
}

/// Every shortcut chord with its action id, channel list first, duplicates
/// skipped, at most [`MAX_KEYBINDS`].
pub fn chord_actions(settings: &ChannelListCollapseSettings) -> Vec<(KeyChord, &'static str)> {
   let mut candidates: Vec<(KeyChord, &'static str)> = Vec::new();
   if let Some(chord) = chord_for(&settings.shortcut) {
      candidates.push((chord, ACTION_TOGGLE));
   }
   for panel in PANELS {
      if panel.scope != PanelScope::Global || !panel.supported {
         continue;
      }
      let Some(value) = settings.panel_shortcut(panel.id) else {
         continue;
      };
      if let Some(chord) = chord_for(value) {
         candidates.push((chord, panel.action_id));
      }
   }
   let mut out: Vec<(KeyChord, &'static str)> = Vec::new();
   for (chord, action) in candidates {
      if out.iter().any(|(existing, _)| *existing == chord) {
         continue;
      }
      out.push((chord, action));
      if out.len() >= MAX_KEYBINDS {
         break;
      }
   }
   out
}

/// All shortcut chords, channel list first, duplicates skipped, at most
/// [`MAX_KEYBINDS`].
pub fn collect_keybinds(settings: &ChannelListCollapseSettings) -> Vec<KeyChord> {
   chord_actions(settings)
      .into_iter()
      .map(|(chord, _)| chord)
      .collect()
}

/// The action id a chord belongs to, matching [`collect_keybinds`] priority.
pub fn action_for_chord(
   settings: &ChannelListCollapseSettings,
   chord: KeyChord,
) -> Option<&'static str> {
   chord_actions(settings)
      .into_iter()
      .find(|(existing, _)| *existing == chord)
      .map(|(_, action)| action)
}

/// The comma-separated list of server ids that were collapsed by hand.
pub fn serialize_store(collapsed: &BTreeSet<String>) -> String {
   collapsed
      .iter()
      .map(String::as_str)
      .collect::<Vec<_>>()
      .join(",")
}

/// Parses a stored list, keeping only server snowflakes and at most
/// [`MAX_COLLAPSED_GUILDS`] entries.
pub fn parse_store(raw: &str) -> BTreeSet<String> {
   raw.split(',')
      .map(str::trim)
      .filter(|id| !id.is_empty() && id.len() <= 20 && id.bytes().all(|b| b.is_ascii_digit()))
      .filter(|id| id.parse::<u64>().is_ok_and(is_snowflake_u64))
      .take(MAX_COLLAPSED_GUILDS)
      .map(str::to_owned)
      .collect()
}

/// The comma-separated whitelist of collapsed global panel ids.
pub fn serialize_panels(collapsed: &BTreeSet<&'static str>) -> String {
   collapsed.iter().copied().collect::<Vec<_>>().join(",")
}

/// Parses stored panel ids, keeping only supported global panel ids and at
/// most [`MAX_COLLAPSED_PANELS`] entries.
pub fn parse_panels(raw: &str) -> BTreeSet<&'static str> {
   raw.split(',')
      .map(str::trim)
      .filter_map(global_panel_id)
      .take(MAX_COLLAPSED_PANELS)
      .collect()
}

/// Dynamic CSS for the collapsed panels, using the registry's element ids.
/// Empty when nothing is collapsed.
pub fn dynamic_css(collapsed_panels: &BTreeSet<&'static str>, channel_collapsed: bool) -> String {
   let mut css = String::new();
   for panel in PANELS {
      if !panel.supported {
         continue;
      }
      let collapsed = if panel.scope == PanelScope::PerServer {
         channel_collapsed
      } else {
         collapsed_panels.contains(panel.id)
      };
      if !collapsed {
         continue;
      }
      let Some(id) = panel.hide_id else {
         continue;
      };
      css.push('#');
      css.push_str(id);
      css.push_str(" { display: none; }\n");
      if panel.id == "profile" {
         css.push('#');
         css.push_str(PROFILE_ASIDE_ID);
         css.push_str(" { display: none; }\n");
      }
   }
   css
}
