//! `PlatformIndicators` and `ReplyTimestamp` native plugins.

use std::collections::BTreeMap;
use std::sync::{LazyLock, PoisonError, RwLock};

use serde_json::Value;

use super::helpers::{
    MAX_CACHE_ENTRIES, format_iso8601_utc, non_empty_str, parse_iso_date_hm,
    utc_components_from_ms,
};
use crate::plugins::api::{
    HookCaps, NativePlugin, PluginContext, PluginSpec, SettingDef, SettingKind,
    snowflake_timestamp_ms,
};

// ===========================================================================
// 6. PlatformIndicators (`platformIndicators`)
// ===========================================================================

const PLATFORM_INDICATORS_SETTINGS: &[SettingDef] = &[
    SettingDef {
        key: "list",
        label: "List",
        description: "Show indicators in the member list",
        kind: SettingKind::Bool { default: true },
        requires_restart: true,
    },
    SettingDef {
        key: "badges",
        label: "Badges",
        description: "Show indicators in user profiles, as badges",
        kind: SettingKind::Bool { default: true },
        requires_restart: true,
    },
    SettingDef {
        key: "messages",
        label: "Messages",
        description: "Show indicators inside messages",
        kind: SettingKind::Bool { default: true },
        requires_restart: true,
    },
    SettingDef {
        key: "colorMobileIndicator",
        label: "Color Mobile Indicator",
        description: "Whether to make the mobile indicator match the color of the user status.",
        kind: SettingKind::Bool { default: true },
        requires_restart: true,
    },
];

/// Returns the CSS color value for a mobile indicator given Discord presence `status`.
pub fn platform_indicator_color(status: &str, color_mobile: bool) -> &'static str {
    if !color_mobile {
        return "var(--status-positive, #23a55a)";
    }
    match status {
        "online" => "var(--status-positive, #23a55a)",
        "idle" => "var(--status-warning, #f0b232)",
        "dnd" => "var(--status-danger, #f23f43)",
        _ => "var(--interactive-muted, #80848e)",
    }
}

pub struct PlatformIndicatorsPlugin;

pub const PLATFORM_INDICATORS_SPEC: PluginSpec = PluginSpec {
    id: "platformIndicators",
    name: "PlatformIndicators",
    description: "Adds platform indicators (Desktop, Mobile, Web...) to users",
    authors: &["aerosstube"],
    tags: &["Appearance"],
    required: false,
    hidden: false,
    requires_restart: false,
    default_enabled: false,
    dependencies: &["_api/messageDecorations", "_api/memberListDecorators"],
    capabilities: HookCaps(
        HookCaps::DYNAMIC_THEME.0 | HookCaps::GATEWAY.0 | HookCaps::INCOMING_MESSAGE.0,
    ),
    settings: PLATFORM_INDICATORS_SETTINGS,
};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct UserClientPlatforms {
    pub desktop: bool,
    pub mobile: bool,
    pub web: bool,
}

impl UserClientPlatforms {
    pub fn badge_text(&self) -> Option<String> {
        let mut icons = String::new();
        if self.desktop {
            icons.push('🖥');
        }
        if self.mobile {
            icons.push('📱');
        }
        if self.web {
            icons.push('🌐');
        }
        if icons.is_empty() {
            None
        } else {
            Some(format!(" [{icons}]"))
        }
    }
}

static PLATFORM_PRESENCE_CACHE: LazyLock<RwLock<BTreeMap<String, UserClientPlatforms>>> =
    LazyLock::new(|| RwLock::new(BTreeMap::new()));

fn parse_client_platforms(presence: &Value) -> Option<(String, UserClientPlatforms)> {
    let uid = presence
        .get("user")
        .and_then(|u| u.get("id"))
        .and_then(|v| {
            v.as_str()
                .map(str::to_owned)
                .or_else(|| v.as_u64().map(|n| n.to_string()))
        })?;
    let cs = presence.get("client_status")?.as_object()?;
    let active = |k: &str| {
        cs.get(k)
            .and_then(Value::as_str)
            .is_some_and(|s| !s.is_empty() && s != "offline")
    };
    Some((
        uid,
        UserClientPlatforms {
            desktop: active("desktop"),
            mobile: active("mobile"),
            web: active("web"),
        },
    ))
}

impl NativePlugin for PlatformIndicatorsPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &PLATFORM_INDICATORS_SPEC
    }

    fn on_disable(&self, ctx: &PluginContext<'_>) {
        PLATFORM_PRESENCE_CACHE
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
        ctx.clear_css();
        ctx.clear_semantic_tokens();
    }

    fn on_gateway_event(&self, event: &str, data: &Value, _ctx: &PluginContext<'_>) {
        match event {
            "READY" => {
                if let Some(presences) = data.get("presences").and_then(Value::as_array) {
                    let mut cache = PLATFORM_PRESENCE_CACHE
                        .write()
                        .unwrap_or_else(PoisonError::into_inner);
                    for p in presences {
                        if let Some((uid, plats)) = parse_client_platforms(p) {
                            if cache.len() >= MAX_CACHE_ENTRIES && !cache.contains_key(&uid) {
                                break;
                            }
                            cache.insert(uid, plats);
                        }
                    }
                }
            }
            "PRESENCE_UPDATE" => {
                if let Some((uid, plats)) = parse_client_platforms(data) {
                    let mut cache = PLATFORM_PRESENCE_CACHE
                        .write()
                        .unwrap_or_else(PoisonError::into_inner);
                    if !plats.desktop && !plats.mobile && !plats.web {
                        cache.remove(&uid);
                    } else {
                        if cache.len() >= MAX_CACHE_ENTRIES && !cache.contains_key(&uid) {
                            if let Some(evict) = cache.keys().next().cloned() {
                                cache.remove(&evict);
                            }
                        }
                        cache.insert(uid, plats);
                    }
                }
            }
            _ => {}
        }
    }

    fn on_incoming_message(&self, msg: &mut Value, ctx: &PluginContext<'_>) -> bool {
        if !ctx.bool("messages") {
            return false;
        }
        let Some(uid) = msg
            .get("author")
            .and_then(|a| non_empty_str(a, "id"))
            .map(str::to_owned)
        else {
            return false;
        };
        let badge = PLATFORM_PRESENCE_CACHE
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&uid)
            .and_then(UserClientPlatforms::badge_text);
        let Some(badge) = badge else {
            return false;
        };
        let Some(author) = msg.get_mut("author").and_then(Value::as_object_mut) else {
            return false;
        };
        if let Some(gn) = author.get("global_name").and_then(Value::as_str) {
            if !gn.is_empty() && !gn.contains(&badge) {
                author.insert(
                    "global_name".to_owned(),
                    Value::String(format!("{gn}{badge}")),
                );
                return true;
            }
        }
        if let Some(un) = author.get("username").and_then(Value::as_str) {
            if !un.is_empty() && !un.contains(&badge) {
                author.insert("username".to_owned(), Value::String(format!("{un}{badge}")));
                return true;
            }
        }
        false
    }

    fn dynamic_css(&self, ctx: &PluginContext<'_>) -> Option<String> {
        let show_list = ctx.bool("list");
        let show_badges = ctx.bool("badges");
        let show_messages = ctx.bool("messages");
        let color_mobile = ctx.bool("colorMobileIndicator");

        let list_disp = if show_list { "inline-flex" } else { "none" };
        let badge_disp = if show_badges { "inline-flex" } else { "none" };
        let msg_disp = if show_messages { "inline-flex" } else { "none" };
        let mobile_idle = platform_indicator_color("idle", color_mobile);
        let mobile_dnd = platform_indicator_color("dnd", color_mobile);

        Some(format!(
            ":root {{\n\
               --phencord-platform-list: {};\n\
               --phencord-platform-badges: {};\n\
               --phencord-platform-messages: {};\n\
               --phencord-platform-color-mobile: {};\n\
             }}\n\
             .vc-platform-indicator {{ align-items: center; gap: 3px; margin-left: 4px; }}\n\
             .vc-platform-indicator-list {{ display: {list_disp} !important; }}\n\
             .vc-platform-indicator-badge {{ display: {badge_disp} !important; }}\n\
             .vc-platform-indicator-message {{ display: {msg_disp} !important; }}\n\
             .vc-platform-indicator-mobile[data-status=\"idle\"] {{ color: {mobile_idle}; }}\n\
             .vc-platform-indicator-mobile[data-status=\"dnd\"] {{ color: {mobile_dnd}; }}\n",
            u8::from(show_list),
            u8::from(show_badges),
            u8::from(show_messages),
            u8::from(color_mobile),
        ))
    }
}

// ===========================================================================
// 7. ReplyTimestamp (`replyTimestamp`)
// ===========================================================================

fn resolve_message_timestamp(msg: &Value) -> Option<(Option<u64>, String, String)> {
    let ts_ms = non_empty_str(msg, "id").and_then(snowflake_timestamp_ms);
    if let Some(iso) = non_empty_str(msg, "timestamp") {
        if let Some((date, hm)) = parse_iso_date_hm(iso) {
            return Some((ts_ms, date, hm));
        }
    }
    let ms = ts_ms?;
    let (y, mo, d, h, mi, _) = utc_components_from_ms(ms);
    Some((
        Some(ms),
        format!("{y:04}-{mo:02}-{d:02}"),
        format!("{h:02}:{mi:02}"),
    ))
}

pub struct ReplyTimestampPlugin;

pub const REPLY_TIMESTAMP_SPEC: PluginSpec = PluginSpec {
    id: "replyTimestamp",
    name: "ReplyTimestamp",
    description: "Shows a timestamp on replied-message previews",
    authors: &["aerosstube"],
    tags: &["Chat", "Appearance"],
    required: false,
    hidden: false,
    requires_restart: false,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps(HookCaps::INCOMING_MESSAGE.0 | HookCaps::DYNAMIC_THEME.0),
    settings: &[],
};

impl NativePlugin for ReplyTimestampPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &REPLY_TIMESTAMP_SPEC
    }

    fn dynamic_css(&self, _ctx: &PluginContext<'_>) -> Option<String> {
        Some(
            ":root { --phencord-reply-timestamp: 1; }\n\
             .vc-reply-timestamp { margin-left: 4px; font-size: 0.75rem; line-height: 1.375rem; color: var(--text-muted); vertical-align: baseline; }\n"
                .to_owned(),
        )
    }

    fn on_incoming_message(&self, msg: &mut Value, _ctx: &PluginContext<'_>) -> bool {
        let parent_date = resolve_message_timestamp(msg).map(|(_, d, _)| d);
        let Some(ref_msg) = msg.get_mut("referenced_message") else {
            return false;
        };
        if !ref_msg.is_object() {
            return false;
        }
        let Some((ref_ms, ref_date, ref_hm)) = resolve_message_timestamp(ref_msg) else {
            return false;
        };

        let formatted = if parent_date.as_deref() == Some(ref_date.as_str()) {
            format!("{ref_hm} UTC")
        } else {
            format!("{ref_date} {ref_hm} UTC")
        };

        let Some(obj) = ref_msg.as_object_mut() else {
            return false;
        };
        let mut modified = false;
        if obj.get("timestamp").and_then(Value::as_str).is_none() {
            if let Some(ms) = ref_ms {
                obj.insert("timestamp".to_owned(), Value::String(format_iso8601_utc(ms)));
                modified = true;
            }
        }
        if obj
            .get("reply_timestamp_formatted")
            .and_then(Value::as_str)
            != Some(formatted.as_str())
        {
            obj.insert(
                "reply_timestamp_formatted".to_owned(),
                Value::String(formatted),
            );
            modified = true;
        }
        if let Some(ms) = ref_ms {
            if obj.get("reply_timestamp_ms").and_then(Value::as_u64) != Some(ms) {
                obj.insert("reply_timestamp_ms".to_owned(), Value::from(ms));
                modified = true;
            }
        }
        modified
    }
}
