//! What to color by role.

#![forbid(unsafe_code)]

use phencord_sdk::Settings;

#[derive(Clone, Copy, Debug, PartialEq, Settings)]
pub struct RoleColorEverywhereSettings {
   #[setting(
      key = "chatMentions",
      label = "Chat Mentions",
      description = "Show role colors in chat mentions (including in the message box)",
      default = true,
      requires_restart = false
   )]
   pub chat_mentions:       bool,
   #[setting(
      key = "memberList",
      label = "Member List",
      description = "Show role colors in member list role headers",
      default = true,
      requires_restart = false
   )]
   pub member_list:         bool,
   #[setting(
      key = "voiceUsers",
      label = "Voice Users",
      description = "Show role colors in the voice chat user list",
      default = true,
      requires_restart = false
   )]
   pub voice_users:         bool,
   #[setting(
      key = "reactorsList",
      label = "Reactors List",
      description = "Show role colors in the reactors list",
      default = true,
      requires_restart = false
   )]
   pub reactors_list:       bool,
   #[setting(
      key = "pollResults",
      label = "Poll Results",
      description = "Show role colors in the poll results",
      default = true,
      requires_restart = false
   )]
   pub poll_results:        bool,
   #[setting(
      key = "colorChatMessages",
      label = "Color Chat Messages",
      description = "Color chat messages based on the author's role color",
      default = false,
      requires_restart = false
   )]
   pub color_chat_messages: bool,
   #[setting(
      key = "messageSaturation",
      label = "Message Saturation",
      description = "Intensity of message coloring.",
      default = 30.0,
      min = 0.0,
      max = 100.0,
      step = 1.0,
      unit = "%",
      requires_restart = false
   )]
   pub message_saturation:  f64,
}
