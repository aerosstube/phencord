//! Settings for ChannelListCollapse.
//!
//! The seven keys and their values stay compatible with earlier rounds. The
//! shortcut options all use the Ctrl+Shift family. Legacy values (`f8` to
//! `f12`, `ctrl-alt-backspace`, `off`) are still accepted or mapped by
//! [`crate::registry::chord_for`] so an old config keeps working.

use phencord_sdk::Settings;

#[derive(Clone, Debug, PartialEq, Eq, Settings)]
pub struct ChannelListCollapseSettings {
   #[setting(
      key = "showButton",
      label = "▾ Channel list",
      description = "Show the header button",
      default = true
   )]
   pub show_button:            bool,
   #[setting(
      key = "collapseTarget",
      label = "◧ Collapse target",
      description = "Whole sidebar or list only",
      default = "sidebar",
      options = [
            ("Whole sidebar", "sidebar"),
            ("List only", "channels"),
        ]
   )]
   pub collapse_target:        String,
   #[setting(
      key = "shortcut",
      label = "⌨ Channel list",
      description = "Default: Ctrl+Shift+Backspace",
      default = "ctrl-shift-backspace",
      options = [
            ("Off", "off"),
            ("Ctrl+Shift+Backspace", "ctrl-shift-backspace"),
            ("Ctrl+Shift+Delete", "ctrl-shift-delete"),
            ("Ctrl+Shift+Enter", "ctrl-shift-enter"),
            ("Ctrl+Shift+Tab", "ctrl-shift-tab"),
            ("Ctrl+Shift+F8", "f8"),
            ("Ctrl+Shift+F9", "f9"),
            ("Ctrl+Shift+F10", "f10"),
            ("Ctrl+Shift+F11", "f11"),
            ("Ctrl+Shift+F12", "f12"),
        ]
   )]
   pub shortcut:               String,
   #[setting(
      key = "showServerListButton",
      label = "▤ Server list",
      description = "Show the header button",
      default = true
   )]
   pub show_server_list:       bool,
   #[setting(
      key = "shortcutServerList",
      label = "⌨ Server list",
      description = "Default: Ctrl+Shift+F8",
      default = "f8",
      options = [
            ("Off", "off"),
            ("Ctrl+Shift+Backspace", "ctrl-shift-backspace"),
            ("Ctrl+Shift+Delete", "ctrl-shift-delete"),
            ("Ctrl+Shift+Enter", "ctrl-shift-enter"),
            ("Ctrl+Shift+Tab", "ctrl-shift-tab"),
            ("Ctrl+Shift+F8", "f8"),
            ("Ctrl+Shift+F9", "f9"),
            ("Ctrl+Shift+F10", "f10"),
            ("Ctrl+Shift+F11", "f11"),
            ("Ctrl+Shift+F12", "f12"),
        ]
   )]
   pub shortcut_server_list:   String,
   #[setting(
      key = "showMessageInputButton",
      label = "✎ Message input",
      description = "Show the header button",
      default = true
   )]
   pub show_message_input:     bool,
   #[setting(
      key = "shortcutMessageInput",
      label = "⌨ Message input",
      description = "Default: Ctrl+Shift+F9",
      default = "f9",
      options = [
            ("Off", "off"),
            ("Ctrl+Shift+Backspace", "ctrl-shift-backspace"),
            ("Ctrl+Shift+Delete", "ctrl-shift-delete"),
            ("Ctrl+Shift+Enter", "ctrl-shift-enter"),
            ("Ctrl+Shift+Tab", "ctrl-shift-tab"),
            ("Ctrl+Shift+F8", "f8"),
            ("Ctrl+Shift+F9", "f9"),
            ("Ctrl+Shift+F10", "f10"),
            ("Ctrl+Shift+F11", "f11"),
            ("Ctrl+Shift+F12", "f12"),
        ]
   )]
   pub shortcut_message_input: String,
   #[setting(
      key = "showProfileButton",
      label = "◉ Profile popout",
      description = "Put the native profile button in the icon row",
      default = true
   )]
   pub show_profile:           bool,
   #[setting(
      key = "shortcutProfile",
      label = "⌨ Profile popout",
      description = "Default: Ctrl+Shift+F10",
      default = "f10",
      options = [
            ("Off", "off"),
            ("Ctrl+Shift+Backspace", "ctrl-shift-backspace"),
            ("Ctrl+Shift+Delete", "ctrl-shift-delete"),
            ("Ctrl+Shift+Enter", "ctrl-shift-enter"),
            ("Ctrl+Shift+Tab", "ctrl-shift-tab"),
            ("Ctrl+Shift+F8", "f8"),
            ("Ctrl+Shift+F9", "f9"),
            ("Ctrl+Shift+F10", "f10"),
            ("Ctrl+Shift+F11", "f11"),
            ("Ctrl+Shift+F12", "f12"),
        ]
   )]
   pub shortcut_profile:       String,
}

impl ChannelListCollapseSettings {
   /// Whether the header button of a global panel is shown.
   pub fn show_button_for(&self, panel_id: &str) -> bool {
      match panel_id {
         "server-list" => self.show_server_list,
         "message-input" => self.show_message_input,
         "profile" => self.show_profile,
         _ => false,
      }
   }

   /// The shortcut setting value of a global panel, `None` when it has none.
   pub fn panel_shortcut(&self, panel_id: &str) -> Option<&str> {
      match panel_id {
         "server-list" => Some(self.shortcut_server_list.as_str()),
         "message-input" => Some(self.shortcut_message_input.as_str()),
         "profile" => Some(self.shortcut_profile.as_str()),
         _ => None,
      }
   }
}
