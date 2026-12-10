//! PermissionsViewer plugin and Discord permission bitfield decoder.

use std::collections::BTreeMap;
use std::sync::{LazyLock, RwLock};

use serde_json::Value;

use crate::plugins::api::{
    HookCaps, NativePlugin, PluginContext, PluginSpec, SelectChoice, SettingDef, SettingKind,
};

use super::helpers::read_select_setting;

// ============================================================================
// 18. PermissionsViewer (Complete Discord Permission Bitfield Decoder 0..=46+)
// ============================================================================

const PERMISSIONS_SORT_ORDER_OPTIONS: &[SelectChoice] = &[
    SelectChoice {
        label: "Highest Role",
        value: "0",
    },
    SelectChoice {
        label: "Lowest Role",
        value: "1",
    },
];

const PERMISSIONS_VIEWER_SETTINGS: &[SettingDef] = &[SettingDef {
    key: "permissionsSortOrder",
    label: "Permissions Sort Order",
    description: "The sort method used for defining which role grants an user a certain permission",
    kind: SettingKind::Select {
        default: "0",
        options: PERMISSIONS_SORT_ORDER_OPTIONS,
    },
    requires_restart: false,
}];

const PERMISSIONS_VIEWER_SPEC: PluginSpec = PluginSpec {
    id: "permissionsViewer",
    name: "PermissionsViewer",
    description: "View the permissions a user or channel has, and the roles of a server",
    authors: &["aerosstube"],
    tags: &["Servers", "Roles", "Utility"],
    required: false,
    hidden: false,
    requires_restart: false,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps::GATEWAY.union(HookCaps::DYNAMIC_THEME),
    settings: PERMISSIONS_VIEWER_SETTINGS,
};

type GuildRolesMap = BTreeMap<String, (String, Vec<RolePermissionInput>)>;

static LIVE_GUILD_ROLES: LazyLock<RwLock<GuildRolesMap>> =
    LazyLock::new(|| RwLock::new(BTreeMap::new()));

/// Returns live `(guild_name, permissions_summary)` rows collected from Gateway data.
pub fn live_permissions_snapshot() -> Vec<(String, String)> {
    let Ok(map) = LIVE_GUILD_ROLES.read() else {
        return Vec::new();
    };
    map.values()
        .take(8)
        .map(|(name, roles)| {
            let granted =
                resolve_role_permissions(roles, PermissionsSortOrder::HighestRole);
            let sample: Vec<&str> = granted.iter().take(4).map(|g| g.flag.name).collect();
            let line = format!(
                "{} role(s), {} permission(s) ({})",
                roles.len(),
                granted.len(),
                sample.join(", ")
            );
            (name.clone(), line)
        })
        .collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct PermissionFlag {
    pub bit: u8,
    pub key: &'static str,
    pub name: &'static str,
}

impl PermissionFlag {
    #[inline]
    pub const fn mask(self) -> u64 {
        match 1u64.checked_shl(self.bit as u32) {
            Some(v) => v,
            None => 0,
        }
    }
}

/// Complete standard Discord permission bitfield table covering bits `1 << 0` .. `1 << 46`
/// plus newer standard bits `48..=50`.
pub const DISCORD_PERMISSIONS: &[PermissionFlag] = &[
    PermissionFlag { bit: 0, key: "CREATE_INSTANT_INVITE", name: "Create Invite" },
    PermissionFlag { bit: 1, key: "KICK_MEMBERS", name: "Kick Members" },
    PermissionFlag { bit: 2, key: "BAN_MEMBERS", name: "Ban Members" },
    PermissionFlag { bit: 3, key: "ADMINISTRATOR", name: "Administrator" },
    PermissionFlag { bit: 4, key: "MANAGE_CHANNELS", name: "Manage Channels" },
    PermissionFlag { bit: 5, key: "MANAGE_GUILD", name: "Manage Server" },
    PermissionFlag { bit: 6, key: "ADD_REACTIONS", name: "Add Reactions" },
    PermissionFlag { bit: 7, key: "VIEW_AUDIT_LOG", name: "View Audit Log" },
    PermissionFlag { bit: 8, key: "PRIORITY_SPEAKER", name: "Priority Speaker" },
    PermissionFlag { bit: 9, key: "STREAM", name: "Video" },
    PermissionFlag { bit: 10, key: "VIEW_CHANNEL", name: "View Channels" },
    PermissionFlag { bit: 11, key: "SEND_MESSAGES", name: "Send Messages" },
    PermissionFlag { bit: 12, key: "SEND_TTS_MESSAGES", name: "Send Text-to-Speech Messages" },
    PermissionFlag { bit: 13, key: "MANAGE_MESSAGES", name: "Manage Messages" },
    PermissionFlag { bit: 14, key: "EMBED_LINKS", name: "Embed Links" },
    PermissionFlag { bit: 15, key: "ATTACH_FILES", name: "Attach Files" },
    PermissionFlag { bit: 16, key: "READ_MESSAGE_HISTORY", name: "Read Message History" },
    PermissionFlag { bit: 17, key: "MENTION_EVERYONE", name: "Mention @everyone, @here, and All Roles" },
    PermissionFlag { bit: 18, key: "USE_EXTERNAL_EMOJIS", name: "Use External Emojis" },
    PermissionFlag { bit: 19, key: "VIEW_GUILD_INSIGHTS", name: "View Server Insights" },
    PermissionFlag { bit: 20, key: "CONNECT", name: "Connect" },
    PermissionFlag { bit: 21, key: "SPEAK", name: "Speak" },
    PermissionFlag { bit: 22, key: "MUTE_MEMBERS", name: "Mute Members" },
    PermissionFlag { bit: 23, key: "DEAFEN_MEMBERS", name: "Deafen Members" },
    PermissionFlag { bit: 24, key: "MOVE_MEMBERS", name: "Move Members" },
    PermissionFlag { bit: 25, key: "USE_VAD", name: "Use Voice Activity" },
    PermissionFlag { bit: 26, key: "CHANGE_NICKNAME", name: "Change Nickname" },
    PermissionFlag { bit: 27, key: "MANAGE_NICKNAMES", name: "Manage Nicknames" },
    PermissionFlag { bit: 28, key: "MANAGE_ROLES", name: "Manage Roles" },
    PermissionFlag { bit: 29, key: "MANAGE_WEBHOOKS", name: "Manage Webhooks" },
    PermissionFlag { bit: 30, key: "MANAGE_GUILD_EXPRESSIONS", name: "Manage Expressions" },
    PermissionFlag { bit: 31, key: "USE_APPLICATION_COMMANDS", name: "Use Application Commands" },
    PermissionFlag { bit: 32, key: "REQUEST_TO_SPEAK", name: "Request to Speak" },
    PermissionFlag { bit: 33, key: "MANAGE_EVENTS", name: "Manage Events" },
    PermissionFlag { bit: 34, key: "MANAGE_THREADS", name: "Manage Threads" },
    PermissionFlag { bit: 35, key: "CREATE_PUBLIC_THREADS", name: "Create Public Threads" },
    PermissionFlag { bit: 36, key: "CREATE_PRIVATE_THREADS", name: "Create Private Threads" },
    PermissionFlag { bit: 37, key: "USE_EXTERNAL_STICKERS", name: "Use External Stickers" },
    PermissionFlag { bit: 38, key: "SEND_MESSAGES_IN_THREADS", name: "Send Messages in Threads" },
    PermissionFlag { bit: 39, key: "USE_EMBEDDED_ACTIVITIES", name: "Use Activities" },
    PermissionFlag { bit: 40, key: "MODERATE_MEMBERS", name: "Timeout Members" },
    PermissionFlag { bit: 41, key: "VIEW_CREATOR_MONETIZATION_ANALYTICS", name: "View Creator Monetization Analytics" },
    PermissionFlag { bit: 42, key: "USE_SOUNDBOARD", name: "Use Soundboard" },
    PermissionFlag { bit: 43, key: "CREATE_GUILD_EXPRESSIONS", name: "Create Expressions" },
    PermissionFlag { bit: 44, key: "CREATE_EVENTS", name: "Create Events" },
    PermissionFlag { bit: 45, key: "USE_EXTERNAL_SOUNDS", name: "Use External Sounds" },
    PermissionFlag { bit: 46, key: "SEND_VOICE_MESSAGES", name: "Send Voice Messages" },
    PermissionFlag { bit: 48, key: "SET_VOICE_CHANNEL_STATUS", name: "Set Voice Channel Status" },
    PermissionFlag { bit: 49, key: "SEND_POLLS", name: "Create Polls" },
    PermissionFlag { bit: 50, key: "USE_EXTERNAL_APPS", name: "Use External Apps" },
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PermissionsSortOrder {
    HighestRole,
    LowestRole,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RolePermissionInput {
    pub id: String,
    pub name: String,
    pub position: i32,
    pub permissions: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GrantedPermission {
    pub flag: PermissionFlag,
    pub granted_by_role_id: String,
    pub granted_by_role_name: String,
    pub granted_by_position: i32,
}

/// Parses a Discord decimal or `0x`-prefixed hexadecimal permission bitfield string safely.
pub fn parse_permissions_bitfield(raw: &str) -> Option<u64> {
    let trimmed = raw.trim();
    if let Some(hex) = trimmed
        .strip_prefix("0x")
        .or_else(|| trimmed.strip_prefix("0X"))
    {
        u64::from_str_radix(hex, 16).ok()
    } else {
        trimmed.parse::<u64>().ok()
    }
}

/// Decodes a Discord permission bitfield into a human-readable list sorted alphabetically by name.
pub fn decode_permissions(bitfield: u64) -> Vec<PermissionFlag> {
    let mut flags: Vec<PermissionFlag> = DISCORD_PERMISSIONS
        .iter()
        .copied()
        .filter(|flag| (bitfield & flag.mask()) != 0)
        .collect();
    flags.sort_by(|a, b| a.name.cmp(b.name).then_with(|| a.bit.cmp(&b.bit)));
    flags
}

/// Reads the configured `permissionsSortOrder` setting (`0` = HighestRole, `1` = LowestRole).
pub fn permissions_sort_order_from_ctx(ctx: &PluginContext<'_>) -> PermissionsSortOrder {
    match read_select_setting(ctx, "permissionsSortOrder", "0").trim() {
        "1" | "lowest" | "LowestRole" => PermissionsSortOrder::LowestRole,
        _ => PermissionsSortOrder::HighestRole,
    }
}

/// Resolves every permission granted across a member's roles, attributing each permission to
/// either the highest or lowest role granting it according to `permissionsSortOrder`.
pub fn resolve_role_permissions(
    roles: &[RolePermissionInput],
    sort_order: PermissionsSortOrder,
) -> Vec<GrantedPermission> {
    let mut ordered: Vec<&RolePermissionInput> = roles.iter().collect();
    match sort_order {
        PermissionsSortOrder::HighestRole => {
            ordered.sort_by(|a, b| {
                b.position
                    .cmp(&a.position)
                    .then_with(|| a.id.cmp(&b.id))
            });
        }
        PermissionsSortOrder::LowestRole => {
            ordered.sort_by(|a, b| {
                a.position
                    .cmp(&b.position)
                    .then_with(|| b.id.cmp(&a.id))
            });
        }
    }

    let mut granted = Vec::new();
    for &flag in DISCORD_PERMISSIONS {
        if let Some(role) = ordered
            .iter()
            .find(|r| (r.permissions & flag.mask()) != 0)
        {
            granted.push(GrantedPermission {
                flag,
                granted_by_role_id: role.id.clone(),
                granted_by_role_name: role.name.clone(),
                granted_by_position: role.position,
            });
        }
    }
    granted.sort_by(|a, b| a.flag.name.cmp(b.flag.name));
    granted
}

pub(super) struct PermissionsViewerPlugin;

impl NativePlugin for PermissionsViewerPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &PERMISSIONS_VIEWER_SPEC
    }

    fn on_gateway_event(&self, event: &str, data: &Value, _ctx: &PluginContext<'_>) {
        fn ingest_guild_roles(
            map: &mut BTreeMap<String, (String, Vec<RolePermissionInput>)>,
            g: &Value,
        ) {
            let Some(gid) = g.get("id").and_then(Value::as_str) else {
                return;
            };
            let gname = g
                .get("properties")
                .and_then(|p| p.get("name"))
                .or_else(|| g.get("name"))
                .and_then(Value::as_str)
                .unwrap_or(gid)
                .to_owned();
            let Some(arr) = g.get("roles").and_then(Value::as_array) else {
                return;
            };
            let roles: Vec<RolePermissionInput> = arr
                .iter()
                .filter_map(|r| {
                    let id = r.get("id").and_then(Value::as_str)?.to_owned();
                    let name = r.get("name").and_then(Value::as_str).unwrap_or("").to_owned();
                    let pos = r.get("position").and_then(Value::as_i64).unwrap_or(0) as i32;
                    let perms = r
                        .get("permissions")
                        .and_then(|v| {
                            v.as_u64()
                                .or_else(|| v.as_str().and_then(|s| s.parse::<u64>().ok()))
                        })
                        .unwrap_or(0);
                    Some(RolePermissionInput {
                        id,
                        name,
                        position: pos,
                        permissions: perms,
                    })
                })
                .collect();
            if map.len() < 64 || map.contains_key(gid) {
                map.insert(gid.to_owned(), (gname, roles));
            }
        }
        let Ok(mut map) = LIVE_GUILD_ROLES.write() else {
            return;
        };
        match event {
            "READY" => {
                if let Some(guilds) = data.get("guilds").and_then(Value::as_array) {
                    for g in guilds {
                        ingest_guild_roles(&mut map, g);
                    }
                }
            }
            "GUILD_CREATE" | "GUILD_UPDATE" => ingest_guild_roles(&mut map, data),
            "GUILD_DELETE" => {
                if let Some(id) = data.get("id").and_then(Value::as_str) {
                    map.remove(id);
                }
            }
            _ => {}
        }
    }

    fn on_disable(&self, ctx: &PluginContext<'_>) {
        if let Ok(mut map) = LIVE_GUILD_ROLES.write() {
            map.clear();
        }
        ctx.clear_css();
    }

    fn dynamic_css(&self, ctx: &PluginContext<'_>) -> Option<String> {
        let order = match permissions_sort_order_from_ctx(ctx) {
            PermissionsSortOrder::HighestRole => "highest",
            PermissionsSortOrder::LowestRole => "lowest",
        };
        Some(format!(
            "/* Phencord: PermissionsViewer (sort={order}) */\n\
             :root {{ --phencord-permissions-sort: \"{order}\"; }}\n\
             .phencord-permviewer-list {{\n\
               display: grid;\n\
               grid-template-columns: repeat(auto-fill, minmax(220px, 1fr));\n\
               gap: 6px;\n\
             }}\n"
        ))
    }
}
