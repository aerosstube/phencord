//! WASM v0.2 port of `ForceOwnerCrown` (`forceOwnerCrown`).

#![cfg_attr(not(target_arch = "wasm32"), forbid(unsafe_code))]
#![deny(unsafe_code)]

mod parse;

use std::collections::{
   BTreeMap,
   BTreeSet,
   VecDeque,
};

pub use parse::MAX_GUILDS;
use parse::{
   GuildDeletePayload,
   GuildOwnerPayload,
   ReadyPayload,
   RoleEventPayload,
   is_snowflake_u64,
};
use phencord_sdk::{
   Cx,
   CxV2,
   GatewayEvent,
   NoSettings,
   Plugin,
   PluginError,
   PluginManifest,
   PluginManifestV2,
   PluginV2,
   UiBoxSpec,
   UiColor,
   UiElement,
   UiIconSpec,
   UiLeafElement,
   UiLeafTarget,
   UiNodeSnapshot,
   UiOp,
   UiTarget,
};

/// The list of channels, its number is the open server.
const CHANNEL_LIST_ID: &str = "channel-list-box";
/// What stands in its place when no server is open. Groups have a member list
/// too.
const DM_LIST_ID: &str = "dm-list-box";
/// A person in the member list, its number is the person.
const MEMBER_ID: &str = "member";
/// What Discord calls its own crown, at the end of the row's label.
const DISCORDS_CROWN: &str = "Server Owner";
const OWNER_ICON_NAME: &str = "Crown";
const ICON_PX: f32 = 14.0;
const COLOR_OWNER_GOLD: u32 = 0xF0B2_32FF;

#[derive(Clone, Debug, PartialEq, Eq)]
struct Guild {
   owner_id:     String,
   /// The administrator roles that have a group of their own in the member
   /// list. Discord leaves its crown out where there is one. `None` when it did
   /// not tell the roles.
   admin_groups: Option<BTreeSet<String>>,
}

fn member_list_targets() -> Vec<UiTarget> {
   vec![
      UiTarget::Leaf(UiLeafTarget::Id(CHANNEL_LIST_ID.to_owned())),
      UiTarget::Leaf(UiLeafTarget::Id(DM_LIST_ID.to_owned())),
      UiTarget::Leaf(UiLeafTarget::Id(MEMBER_ID.to_owned())),
   ]
}

/// An icon alone would take all the room of the row, name included.
fn crown() -> UiElement {
   UiElement::Row(UiBoxSpec {
      gap_px:     None,
      padding_px: None,
      children:   vec![UiLeafElement::Icon(UiIconSpec {
         icon_name: OWNER_ICON_NAME.to_owned(),
         size_px:   Some(ICON_PX),
         color:     Some(UiColor::Rgba(COLOR_OWNER_GOLD)),
         tooltip:   None,
      })],
   })
}

#[phencord_sdk::plugin_v2(
    id = "forceOwnerCrown",
    name = "ForceOwnerCrown",
    description = "Shows the owner's gold crown in the member list of servers where Discord leaves it out",
    authors = ["aerosstube"],
    tags = ["Roles", "Appearance", "Servers"],
    default_enabled = false,
    requires_restart = false,
    needs = [Gateway],
    needs_v2 = [UiTapLayout],
    gateway_events = [
        "READY",
        "GUILD_CREATE",
        "GUILD_UPDATE",
        "GUILD_DELETE",
        "GUILD_ROLE_CREATE",
        "GUILD_ROLE_UPDATE",
        "GUILD_ROLE_DELETE",
    ],
    hooks = [GatewayEvent, UiLayout],
)]
#[derive(Debug, Default)]
pub struct ForceOwnerCrown {
   enabled:         bool,
   guilds:          BTreeMap<String, Guild>,
   order:           VecDeque<String>,
   active_guild_id: Option<String>,
}

impl ForceOwnerCrown {
   pub fn guild_count(&self) -> usize {
      self.guilds.len()
   }

   pub fn is_owner_in_guild(&self, guild_id: &str, user_id: &str) -> bool {
      self
         .guilds
         .get(guild_id)
         .is_some_and(|guild| guild.owner_id == user_id)
   }

   fn upsert_guild(&mut self, payload: GuildOwnerPayload) -> bool {
      let Some(gid) = payload.id.as_deref().filter(|s| !s.is_empty()) else {
         return false;
      };
      let known = self.guilds.get(gid);
      let Some(owner_id) = payload
         .resolved_owner_id()
         .map(str::to_owned)
         .or_else(|| known.map(|guild| guild.owner_id.clone()))
      else {
         return false;
      };
      let admin_groups = match payload.roles {
         Some(roles) => {
            Some(
               roles
                  .into_iter()
                  .filter(|role| role.is_admin_group())
                  .filter_map(|role| role.id)
                  .collect(),
            )
         },
         None => known.and_then(|guild| guild.admin_groups.clone()),
      };
      let guild = Guild {
         owner_id,
         admin_groups,
      };
      if known == Some(&guild) {
         return false;
      }
      if known.is_none() {
         while self.guilds.len() >= MAX_GUILDS {
            let Some(oldest) = self.order.pop_front() else {
               break;
            };
            self.guilds.remove(&oldest);
         }
         self.order.push_back(gid.to_owned());
      }
      self.guilds.insert(gid.to_owned(), guild);
      true
   }

   fn remove_guild(&mut self, gid: &str) -> bool {
      self.order.retain(|id| id != gid);
      self.guilds.remove(gid).is_some()
   }

   fn change_role(&mut self, event: RoleEventPayload) -> bool {
      let admin_groups = event
         .guild_id
         .and_then(|gid| self.guilds.get_mut(&gid))
         .and_then(|guild| guild.admin_groups.as_mut());
      let Some(admin_groups) = admin_groups else {
         return false;
      };
      match (event.role, event.role_id) {
         (Some(role), _) => {
            let is_admin_group = role.is_admin_group();
            match role.id {
               Some(id) if is_admin_group => admin_groups.insert(id),
               Some(id) => admin_groups.remove(&id),
               None => false,
            }
         },
         (None, Some(id)) => admin_groups.remove(&id),
         (None, None) => false,
      }
   }

   fn clear_all(&mut self) {
      self.guilds.clear();
      self.order.clear();
   }

   /// Whether the row of this person lacks a crown that Discord leaves out.
   fn lacks_crown(&self, user_id: u64, label: Option<&str>) -> bool {
      let guild = self
         .active_guild_id
         .as_deref()
         .and_then(|gid| self.guilds.get(gid));
      guild.is_some_and(|guild| {
         guild.owner_id == user_id.to_string()
            && match &guild.admin_groups {
               Some(admin_groups) => !admin_groups.is_empty(),
               None => !label.is_some_and(|label| label.contains(DISCORDS_CROWN)),
            }
      })
   }
}

impl Plugin for ForceOwnerCrown {
   type Settings = NoSettings;

   fn manifest() -> PluginManifest {
      ForceOwnerCrown::manifest()
   }

   fn enable(&mut self, _cx: &mut Cx<'_, Self::Settings>) -> Result<(), PluginError> {
      Ok(())
   }
}

impl PluginV2 for ForceOwnerCrown {
   fn manifest_v2() -> PluginManifestV2 {
      ForceOwnerCrown::manifest_v2()
   }

   fn enable_v2(&mut self, cx: &mut CxV2<'_, Self::Settings>) -> Result<(), PluginError> {
      self.enabled = true;
      cx.ui_tap().set_ui_targets(&member_list_targets())?;
      Ok(())
   }

   fn disable_v2(&mut self, cx: &mut CxV2<'_, Self::Settings>) {
      self.enabled = false;
      self.clear_all();
      self.active_guild_id = None;
      let _ = cx.ui_tap().set_ui_targets(&[]);
   }

   fn on_gateway_event_v2(&mut self, cx: &mut CxV2<'_, Self::Settings>, event: &GatewayEvent) {
      if !self.enabled {
         return;
      }
      let changed = match event.name.as_str() {
         "READY" => {
            let Ok(ready) = serde_json::from_str::<ReadyPayload>(&event.payload_json) else {
               return;
            };
            self.clear_all();
            let mut any = false;
            for guild in ready.guilds {
               any |= self.upsert_guild(guild);
            }
            any
         },
         "GUILD_CREATE" | "GUILD_UPDATE" => {
            let Ok(guild) = serde_json::from_str::<GuildOwnerPayload>(&event.payload_json) else {
               return;
            };
            self.upsert_guild(guild)
         },
         "GUILD_DELETE" => {
            let Ok(del) = serde_json::from_str::<GuildDeletePayload>(&event.payload_json) else {
               return;
            };
            if del.unavailable == Some(true) {
               return;
            }
            del.id.as_deref().is_some_and(|id| self.remove_guild(id))
         },
         "GUILD_ROLE_CREATE" | "GUILD_ROLE_UPDATE" | "GUILD_ROLE_DELETE" => {
            let Ok(role) = serde_json::from_str::<RoleEventPayload>(&event.payload_json) else {
               return;
            };
            self.change_role(role)
         },
         _ => return,
      };
      if changed {
         let _ = cx.ui().request_refresh();
      }
   }

   fn on_ui(&mut self, _cx: &mut CxV2<'_, Self::Settings>, node: &UiNodeSnapshot) -> Vec<UiOp> {
      if !self.enabled {
         return Vec::new();
      }
      let number = node.id_number.filter(|&id| is_snowflake_u64(id));
      match (node.id_name.as_deref(), number) {
         (Some(CHANNEL_LIST_ID), Some(guild)) => self.active_guild_id = Some(guild.to_string()),
         (Some(DM_LIST_ID), _) => self.active_guild_id = None,
         (Some(MEMBER_ID), Some(user)) if self.lacks_crown(user, node.label.as_deref()) => {
            return vec![UiOp::PushElement(crown())];
         },
         _ => {},
      }
      Vec::new()
   }
}

#[cfg(test)] mod tests;
