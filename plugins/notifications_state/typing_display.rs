//! TypingIndicator and TypingTweaks plugins.

use std::collections::HashMap;
use std::sync::{LazyLock, PoisonError, RwLock};

use serde_json::Value;

use crate::plugins::api::{
    parse_hex_color, HookCaps, NativePlugin, PluginContext, PluginSpec, SelectChoice, SettingDef,
    SettingKind,
};

use super::helpers::{read_select_u8, unix_ms_now, MAX_CACHE_ENTRIES};

// ---------------------------------------------------------------------------
// 17. TypingIndicator
// ---------------------------------------------------------------------------

static TYPING_INDICATOR_MODE_OPTIONS: &[SelectChoice] = &[
    SelectChoice {
        label: "Avatars and animated dots",
        value: "3",
    },
    SelectChoice {
        label: "Animated dots",
        value: "1",
    },
    SelectChoice {
        label: "Avatars",
        value: "2",
    },
];

static TYPING_INDICATOR_SETTINGS: &[SettingDef] = &[
    SettingDef {
        key: "includeCurrentChannel",
        label: "Include Current Channel",
        description: "Whether to show the typing indicator for the currently selected channel",
        kind: SettingKind::Bool { default: true },
        requires_restart: false,
    },
    SettingDef {
        key: "includeMutedChannels",
        label: "Include Muted Channels",
        description: "Whether to show the typing indicator for muted channels.",
        kind: SettingKind::Bool { default: false },
        requires_restart: false,
    },
    SettingDef {
        key: "includeIgnoredUsers",
        label: "Include Ignored Users",
        description: "Whether to show the typing indicator for ignored users.",
        kind: SettingKind::Bool { default: false },
        requires_restart: false,
    },
    SettingDef {
        key: "includeBlockedUsers",
        label: "Include Blocked Users",
        description: "Whether to show the typing indicator for blocked users.",
        kind: SettingKind::Bool { default: false },
        requires_restart: false,
    },
    SettingDef {
        key: "indicatorMode",
        label: "Indicator Mode",
        description: "How should the indicator be displayed?",
        kind: SettingKind::Select {
            default: "3",
            options: TYPING_INDICATOR_MODE_OPTIONS,
        },
        requires_restart: false,
    },
];

pub static TYPING_INDICATOR_SPEC: PluginSpec = PluginSpec {
    id: "typingIndicator",
    name: "TypingIndicator",
    description: "Adds an indicator if someone is typing on a channel.",
    authors: &["aerosstube"],
    tags: &["Notifications", "Appearance", "Servers"],
    required: false,
    hidden: false,
    requires_restart: false,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps(HookCaps::DYNAMIC_THEME.0 | HookCaps::GATEWAY.0),
    settings: TYPING_INDICATOR_SETTINGS,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TypingIndicatorMode {
    Dots = 1,
    Avatars = 2,
    DotsAndAvatars = 3,
}

impl TypingIndicatorMode {
    pub fn show_dots(self) -> bool {
        matches!(self, Self::Dots | Self::DotsAndAvatars)
    }

    pub fn show_avatars(self) -> bool {
        matches!(self, Self::Avatars | Self::DotsAndAvatars)
    }
}

/// Shared metadata for a user currently typing in a channel (used by `TypingIndicator` and `TypingTweaks`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TypingUserInfo {
    pub user_id: String,
    pub display_name: String,
    pub avatar_url: Option<String>,
    pub role_color: Option<String>,
    pub is_blocked: bool,
    pub is_ignored: bool,
}

/// Resolves the configured `TypingIndicatorMode` from `indicatorMode`.
pub fn typing_indicator_mode(ctx: &PluginContext<'_>) -> TypingIndicatorMode {
    match read_select_u8(ctx, "indicatorMode", 3) {
        1 => TypingIndicatorMode::Dots,
        2 => TypingIndicatorMode::Avatars,
        _ => TypingIndicatorMode::DotsAndAvatars,
    }
}

/// Filters active channel typers honoring `includeCurrentChannel`, `includeMutedChannels`,
/// `includeIgnoredUsers`, and `includeBlockedUsers`.
pub fn filter_channel_typers(
    channel_id: &str,
    current_channel_id: Option<&str>,
    is_channel_muted: bool,
    typers: &[TypingUserInfo],
    ctx: &PluginContext<'_>,
) -> Vec<TypingUserInfo> {
    if is_channel_muted && !ctx.bool("includeMutedChannels") {
        return Vec::new();
    }
    if current_channel_id.is_some_and(|cur| cur == channel_id)
        && !ctx.bool("includeCurrentChannel")
    {
        return Vec::new();
    }
    let allow_blocked = ctx.bool("includeBlockedUsers");
    let allow_ignored = ctx.bool("includeIgnoredUsers");

    typers
        .iter()
        .filter(|u| (allow_blocked || !u.is_blocked) && (allow_ignored || !u.is_ignored))
        .cloned()
        .collect()
}

type ActiveTypersMap = HashMap<String, Vec<(String, u64)>>;

static ACTIVE_TYPERS: LazyLock<RwLock<ActiveTypersMap>> =
    LazyLock::new(|| RwLock::new(HashMap::new()));

/// Returns live user IDs currently typing in `channel_id` (within Discord's 10s typing window).
#[allow(dead_code)]
pub fn active_typers_in_channel(channel_id: &str) -> Vec<String> {
    let now = unix_ms_now();
    ACTIVE_TYPERS
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .get(channel_id)
        .map(|list| {
            list.iter()
                .filter(|(_, ts)| now.saturating_sub(*ts) <= 10_000)
                .map(|(u, _)| u.clone())
                .collect()
        })
        .unwrap_or_default()
}

pub(super) struct TypingIndicatorPlugin;

impl NativePlugin for TypingIndicatorPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &TYPING_INDICATOR_SPEC
    }

    fn on_disable(&self, ctx: &PluginContext<'_>) {
        ACTIVE_TYPERS
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
        ctx.clear_css();
        ctx.clear_semantic_tokens();
    }

    fn on_gateway_event(&self, event: &str, data: &Value, _ctx: &PluginContext<'_>) {
        if event != "TYPING_START" {
            return;
        }
        let Some(ch) = data
            .get("channel_id")
            .and_then(|v| v.as_str().map(str::to_owned).or_else(|| v.as_u64().map(|n| n.to_string())))
        else {
            return;
        };
        let Some(uid) = data
            .get("user_id")
            .and_then(|v| v.as_str().map(str::to_owned).or_else(|| v.as_u64().map(|n| n.to_string())))
        else {
            return;
        };
        let now = unix_ms_now();
        let mut map = ACTIVE_TYPERS
            .write()
            .unwrap_or_else(PoisonError::into_inner);
        if !map.contains_key(&ch) && map.len() >= MAX_CACHE_ENTRIES {
            if let Some(evict) = map.keys().next().cloned() {
                map.remove(&evict);
            }
        }
        let list = map.entry(ch).or_default();
        list.retain(|(u, ts)| u != &uid && now.saturating_sub(*ts) <= 10_000);
        if list.len() < 16 {
            list.push((uid, now));
        }
    }

    fn dynamic_css(&self, ctx: &PluginContext<'_>) -> Option<String> {
        let mode = typing_indicator_mode(ctx);
        let dots_rule = if mode.show_dots() { "flex" } else { "none" };
        let avatars_rule = if mode.show_avatars() { "flex" } else { "none" };
        Some(format!(
            "/* Phencord: TypingIndicator */\n\
             .vc-typing-indicator {{ display: inline-flex; align-items: center; gap: 4px; margin-left: 6px; }}\n\
             .vc-typing-indicator-dots {{ display: {dots_rule}; align-items: center; }}\n\
             .vc-typing-indicator-avatars {{ display: {avatars_rule}; align-items: center; }}\n\
             .vc-typing-indicator-avatar {{ width: 16px; height: 16px; border-radius: 50%; margin-left: -4px; }}\n"
        ))
    }
}

// ---------------------------------------------------------------------------
// 18. TypingTweaks
// ---------------------------------------------------------------------------

static TYPING_TWEAKS_SETTINGS: &[SettingDef] = &[
    SettingDef {
        key: "showAvatars",
        label: "Show Avatars",
        description: "Show avatars in the typing indicator",
        kind: SettingKind::Bool { default: true },
        requires_restart: false,
    },
    SettingDef {
        key: "showRoleColors",
        label: "Show Role Colors",
        description: "Show role colors in the typing indicator",
        kind: SettingKind::Bool { default: true },
        requires_restart: false,
    },
    SettingDef {
        key: "alternativeFormatting",
        label: "Alternative Formatting",
        description: "Show a more useful message when several users are typing",
        kind: SettingKind::Bool { default: true },
        requires_restart: false,
    },
];

pub static TYPING_TWEAKS_SPEC: PluginSpec = PluginSpec {
    id: "typingTweaks",
    name: "TypingTweaks",
    description: "Show avatars and role colours in the typing indicator",
    authors: &["aerosstube"],
    tags: &["Appearance", "Customisation"],
    required: false,
    hidden: false,
    requires_restart: true,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps::DYNAMIC_THEME,
    settings: TYPING_TWEAKS_SETTINGS,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TypingUserDisplay {
    pub display_name: String,
    pub avatar_url: Option<String>,
    pub role_color_hex: Option<String>,
}

/// Formats the typing bar status text honoring `alternativeFormatting`.
pub fn format_typing_users(typers: &[TypingUserInfo], ctx: &PluginContext<'_>) -> String {
    match typers {
        [] => String::new(),
        [a] => format!("{} is typing...", a.display_name),
        [a, b] => format!("{} and {} are typing...", a.display_name, b.display_name),
        [a, b, c] => format!(
            "{}, {}, and {} are typing...",
            a.display_name, b.display_name, c.display_name
        ),
        [a, b, rest @ ..] => {
            if ctx.bool("alternativeFormatting") {
                format!(
                    "{}, {}, and {} others are typing...",
                    a.display_name,
                    b.display_name,
                    rest.len()
                )
            } else {
                "Several people are typing...".to_owned()
            }
        }
    }
}

/// Resolves per-user typing display styling honoring `showAvatars` and `showRoleColors`.
pub fn format_typing_user_style(
    typer: &TypingUserInfo,
    ctx: &PluginContext<'_>,
) -> TypingUserDisplay {
    let avatar_url = if ctx.bool("showAvatars") {
        typer.avatar_url.clone().filter(|u| !u.trim().is_empty())
    } else {
        None
    };
    let role_color_hex = if ctx.bool("showRoleColors") {
        typer.role_color.as_deref().and_then(|raw| {
            let c = parse_hex_color(raw)?;
            Some(format!("#{:02x}{:02x}{:02x}", c.r, c.g, c.b))
        })
    } else {
        None
    };
    TypingUserDisplay {
        display_name: typer.display_name.clone(),
        avatar_url,
        role_color_hex,
    }
}

pub(super) struct TypingTweaksPlugin;

impl NativePlugin for TypingTweaksPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &TYPING_TWEAKS_SPEC
    }

    fn dynamic_css(&self, ctx: &PluginContext<'_>) -> Option<String> {
        let show_avatars = ctx.bool("showAvatars");
        let show_colors = ctx.bool("showRoleColors");
        if !show_avatars && !show_colors {
            return None;
        }
        let mut css = String::from("/* Phencord: TypingTweaks */\n");
        if show_avatars {
            css.push_str(
                ".vc-typing-tweaks-avatar {\n\
                   width: 16px;\n\
                   height: 16px;\n\
                   border-radius: 50%;\n\
                   margin-right: 4px;\n\
                   vertical-align: -3px;\n\
                 }\n",
            );
        }
        if show_colors {
            css.push_str(
                ".vc-typing-tweaks-user { font-weight: 600; color: var(--vc-typing-role-color, inherit); }\n",
            );
        }
        Some(css)
    }
}
