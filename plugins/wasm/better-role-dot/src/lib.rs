//! WASM v0.2 port of `BetterRoleDot` (`betterRoleDot`).

#![cfg_attr(not(target_arch = "wasm32"), forbid(unsafe_code))]
#![deny(unsafe_code)]

use std::collections::{
   HashMap,
   VecDeque,
};

use phencord_sdk::{
   Cx,
   CxV2,
   DispatchPhase,
   MouseButton,
   Plugin,
   PluginError,
   PluginManifest,
   PluginManifestV2,
   PluginV2,
   SettingValue,
   Settings,
   TextContext,
   ToastKind,
   UiColor,
   UiLeafTarget,
   UiMouseBinding,
   UiMouseEvent,
   UiMouseVerdict,
   UiNodeSnapshot,
   UiOp,
   UiTarget,
   UiTextOp,
   UiTextSnapshot,
};

/// The view Discord draws a dot with, wherever it is.
const ROLE_DOT_ID: &str = "leyline::hosted::role_dot::RoleDot";
/// What Discord puts around the dots in chat and in the member list to show
/// the name of the role.
const HINT_ID: &str = "{}-{}";
/// A message, its number is the message.
const MESSAGE_ID: &str = "msg";
const MESSAGE_AUTHOR_PREFIX: &str = "message-author-";
/// A person in the member list, its number is the person.
const MEMBER_ID: &str = "member";
const MEMBER_LIST_ID: &str = "member-list";
/// A profile, the element around a dot is the whole role there.
const PROFILE_ID: &str = "profile-body";
const ACTION_COPY: &str = "role-dot-copy";
const MAX_COLORS: usize = 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Settings)]
pub struct BetterRoleDotSettings {
   #[setting(
      key = "bothStyles",
      label = "Both Styles",
      description = "Show both role dot and coloured names",
      default = false
   )]
   pub both_styles:                       bool,
   #[setting(
      key = "copyRoleColorInProfilePopout",
      label = "Copy Role Color In Profile Popout",
      description = "Allow click on role dot in profile popout to copy role color",
      default = false
   )]
   pub copy_role_color_in_profile_popout: bool,
}

/// What has the color of a dot.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Colored {
   /// The dot itself, by the number of the element it is in.
   Dot(u64),
   /// The author of a message.
   Author(u64),
   Member(u64),
}

/// The colors of the dots Discord has drawn last.
#[derive(Debug, Default)]
struct Colors {
   map:   HashMap<Colored, u32>,
   order: VecDeque<Colored>,
}

impl Colors {
   /// `true` if the color is not the one that was there.
   fn insert(&mut self, name: Colored, rgb: u32) -> bool {
      let old = self.map.insert(name, rgb);
      if old.is_none() {
         self.order.push_back(name);
         if self.order.len() > MAX_COLORS {
            if let Some(oldest) = self.order.pop_front() {
               self.map.remove(&oldest);
            }
         }
      }
      old != Some(rgb)
   }
}

fn targets(settings: BetterRoleDotSettings) -> Vec<UiTarget> {
   let id = |id: &str| UiLeafTarget::Id(id.to_owned());
   let mut targets = vec![
      UiTarget::Within(id(ROLE_DOT_ID)),
      UiTarget::Leaf(id(HINT_ID)),
   ];
   if settings.copy_role_color_in_profile_popout {
      targets.push(UiTarget::Within(id(PROFILE_ID)));
   }
   targets
}

fn text_scopes(settings: BetterRoleDotSettings) -> Vec<UiTarget> {
   if !settings.both_styles {
      return Vec::new();
   }
   [MESSAGE_ID, MEMBER_LIST_ID]
      .map(|id| UiTarget::Leaf(UiLeafTarget::Id(id.to_owned())))
      .to_vec()
}

/// The color of the circle in a dot. What is around it has a child.
fn circle_color(node: &UiNodeSnapshot) -> Option<u32> {
   let rgba = node.background_rgba.filter(|_| node.child_count == 0)?;
   (rgba & 0xFF != 0).then_some(rgba >> 8)
}

fn name_next_to(node: &UiNodeSnapshot) -> Option<Colored> {
   // From the square the circle is in up to the row.
   let mut in_line = 0;
   for around in &node.ancestors {
      match (around.id_name.as_deref(), around.id_number) {
         // The author stands in a line of their own. The dot of the message
         // this one answers has no such line around it.
         (Some(MESSAGE_ID), Some(message)) if in_line == 3 => {
            return Some(Colored::Author(message));
         },
         (Some(MEMBER_ID), Some(user)) => return Some(Colored::Member(user)),
         (Some("el"), _) => in_line += 1,
         (None | Some(HINT_ID | "chat-visit-{}"), _) => {},
         _ => return None,
      }
   }
   None
}

fn name_in_text(snap: &UiTextSnapshot) -> Option<Colored> {
   let nearest = snap.id_path.last()?;
   if snap.context == TextContext::MessageAuthor {
      let message = nearest.strip_prefix(MESSAGE_AUTHOR_PREFIX)?;
      return message.parse().ok().map(Colored::Author);
   }
   // `mh.0.kmember-list-rows.k<user>.kmb-<user>.1.0.0`
   let (_, user) = nearest.split_once(".kmb-")?;
   user.split('.').next()?.parse().ok().map(Colored::Member)
}

#[phencord_sdk::plugin_v2(
    id = "betterRoleDot",
    name = "BetterRoleDot",
    description = "Copy role colour on RoleDot (accessibility setting) click. Also allows using both RoleDot and coloured names simultaneously",
    authors = ["aerosstube"],
    tags = ["Roles", "Appearance"],
    default_enabled = false,
    requires_restart = false,
    needs = [Notifications],
    needs_v2 = [UiTapLayout, UiTapText, UiTapMouse, ClipboardWrite],
    hooks = [UiLayout, UiText, UiMouse],
)]
#[derive(Debug, Default)]
pub struct BetterRoleDot {
   enabled: bool,
   colors:  Colors,
}

impl Plugin for BetterRoleDot {
   type Settings = BetterRoleDotSettings;

   fn manifest() -> PluginManifest {
      BetterRoleDot::manifest()
   }

   fn enable(&mut self, _cx: &mut Cx<'_, Self::Settings>) -> Result<(), PluginError> {
      Ok(())
   }
}

impl PluginV2 for BetterRoleDot {
   fn manifest_v2() -> PluginManifestV2 {
      BetterRoleDot::manifest_v2()
   }

   fn enable_v2(&mut self, cx: &mut CxV2<'_, Self::Settings>) -> Result<(), PluginError> {
      self.enabled = true;
      let settings = *cx.settings();
      cx.ui_tap().set_ui_targets(&targets(settings))?;
      cx.ui_tap().set_ui_text_scopes(&text_scopes(settings))?;
      Ok(())
   }

   fn disable_v2(&mut self, cx: &mut CxV2<'_, Self::Settings>) {
      *self = Self::default();
      let _ = cx.ui_tap().set_ui_targets(&[]);
      let _ = cx.ui_tap().set_ui_text_scopes(&[]);
   }

   fn on_setting_changed_v2(
      &mut self,
      cx: &mut CxV2<'_, Self::Settings>,
      _key: &str,
      _value: &SettingValue,
   ) {
      if self.enabled {
         let settings = *cx.settings();
         let _ = cx.ui_tap().set_ui_targets(&targets(settings));
         let _ = cx.ui_tap().set_ui_text_scopes(&text_scopes(settings));
         let _ = cx.ui().request_refresh();
      }
   }

   fn on_ui(&mut self, cx: &mut CxV2<'_, Self::Settings>, node: &UiNodeSnapshot) -> Vec<UiOp> {
      if node.matched_target_idx == 0 {
         let Some(rgb) = circle_color(node) else {
            return Vec::new();
         };
         // The circle is in a square, and that is in what gets clicked.
         let dot = node.ancestors.get(1).and_then(|around| around.id_number);
         let next_to = cx
            .settings()
            .both_styles
            .then(|| name_next_to(node))
            .flatten();
         for colored in dot.map(Colored::Dot).into_iter().chain(next_to) {
            // Both were there before the circle.
            if self.colors.insert(colored, rgb) {
               let _ = cx.ui().request_refresh();
            }
         }
         return Vec::new();
      }
      // Discord does not tell the dot itself about clicks.
      node
         .id_number
         .and_then(|id| self.colors.map.get(&Colored::Dot(id)))
         .map(|rgb| {
            UiOp::AttachMouseDown(UiMouseBinding {
               action_id:    ACTION_COPY.to_owned(),
               button:       MouseButton::Left,
               phase:        DispatchPhase::Bubble,
               target_id:    Some(format!("#{rgb:06x}")),
               payload_json: None,
            })
         })
         .into_iter()
         .collect()
   }

   fn on_ui_text(
      &mut self,
      _cx: &mut CxV2<'_, Self::Settings>,
      snap: &UiTextSnapshot,
   ) -> Vec<UiTextOp> {
      name_in_text(snap)
         .and_then(|name| self.colors.map.get(&name))
         .map(|rgb| UiTextOp::SetColor(UiColor::Rgba((rgb << 8) | 0xFF)))
         .into_iter()
         .collect()
   }

   fn on_ui_mouse_action(
      &mut self,
      cx: &mut CxV2<'_, Self::Settings>,
      ev: &UiMouseEvent,
   ) -> UiMouseVerdict {
      let color = ev
         .target_id
         .as_deref()
         .filter(|_| ev.action_id == ACTION_COPY);
      if let Some(color) = color {
         if cx.system().copy_text(color).is_ok() {
            let _ = cx
               .system()
               .show_typed_toast(&format!("Copied {color}"), ToastKind::Success);
         }
      }
      UiMouseVerdict {
         // The member under the dot would open their profile.
         stop_propagation: color.is_some(),
      }
   }
}

#[cfg(test)] mod tests;
