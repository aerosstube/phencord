//! Native Phencord implementations of the `permissions_rpc_dev` Vencord plugin batch (28 plugins):
//! role/permission inspection & UI helpers, Rich Presence / activity management, Spotify client UX,
//! and developer diagnostics.
//!
//! Strictly client-side UX, formatting, CSS customization, permission bitfield decoding, local
//! presence/activity payload builders, and developer diagnostics. Disabled plugins incur zero
//! runtime hook overhead.

#![cfg_attr(not(test), allow(dead_code))]

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::net::IpAddr;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{LazyLock, PoisonError, RwLock};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use serde_json::{json, Map, Value};

use crate::plugins::api::{
    mutate_json_content, parse_id_list, snowflake_timestamp_ms, HookCaps, NativePlugin,
    PluginContext, PluginSpec, SelectChoice, SettingDef, SettingKind,
};

// ============================================================================
// Shared Pure-Rust Helpers
// ============================================================================

/// Validates a Discord numeric snowflake string (1..=20 ASCII digits, non-zero `u64`).
pub fn validate_snowflake(raw: &str) -> Option<&str> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 20 || !trimmed.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let parsed: u64 = trimmed.parse().ok()?;
    if parsed == 0 {
        return None;
    }
    Some(trimmed)
}

fn is_bidi_control(c: char) -> bool {
    matches!(
        c,
        '\u{061C}' | '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}'
    )
}

fn is_disallowed_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let [a, b, ..] = v4.octets();
            let is_cgnat = a == 100 && (b & 0xC0) == 64;
            let is_benchmark = a == 198 && (b == 18 || b == 19);
            v4.is_loopback()
                || v4.is_private()
                || v4.is_link_local()
                || v4.is_unspecified()
                || v4.is_broadcast()
                || v4.is_multicast()
                || v4.is_documentation()
                || a == 0
                || is_cgnat
                || is_benchmark
        }
        IpAddr::V6(v6) => {
            if let Some(mapped) = v6.to_ipv4_mapped() {
                return is_disallowed_ip(IpAddr::V4(mapped));
            }
            let seg0 = v6.segments()[0];
            let is_unique_local = (seg0 & 0xFE00) == 0xFC00;
            let is_link_local = (seg0 & 0xFFC0) == 0xFE80;
            v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_multicast()
                || is_unique_local
                || is_link_local
        }
    }
}

/// Validates an HTTPS URL rejecting userinfo (`@`), backslashes, whitespace, control/BiDi
/// characters, and loopback/private/local network hosts.
pub fn is_valid_http_url(raw: &str) -> bool {
    let s = raw.trim();
    let Some(rest) = s.strip_prefix("https://") else {
        return false;
    };
    if rest.is_empty() {
        return false;
    }
    if s.chars().any(|c| {
        c.is_whitespace()
            || c.is_control()
            || is_bidi_control(c)
            || matches!(c, '\\' | '"' | '\'' | '<' | '>')
    }) {
        return false;
    }
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    if authority.is_empty() || authority.contains('@') {
        return false;
    }

    let (host_str, port_opt) = if let Some(after_open) = authority.strip_prefix('[') {
        let Some((ipv6_inner, after_close)) = after_open.split_once(']') else {
            return false;
        };
        let port = if after_close.is_empty() {
            None
        } else if let Some(p) = after_close.strip_prefix(':') {
            Some(p)
        } else {
            return false;
        };
        (ipv6_inner, port)
    } else if let Some((h, p)) = authority.rsplit_once(':') {
        if h.contains(':') {
            // Unbracketed IPv6 literal is malformed in URLs.
            return false;
        }
        (h, Some(p))
    } else {
        (authority, None)
    };

    if let Some(port) = port_opt {
        if port.is_empty()
            || !port.bytes().all(|b| b.is_ascii_digit())
            || port.parse::<u16>().ok().is_none_or(|p| p == 0)
        {
            return false;
        }
    }

    let host_lower = host_str.to_ascii_lowercase();
    if host_lower.is_empty()
        || host_lower.starts_with('.')
        || host_lower.ends_with('.')
        || host_lower.contains("..")
    {
        return false;
    }
    if host_lower == "localhost"
        || host_lower.ends_with(".localhost")
        || host_lower.ends_with(".local")
        || host_lower.ends_with(".internal")
        || host_lower.ends_with(".home.arpa")
    {
        return false;
    }

    if let Ok(ip) = host_lower.parse::<IpAddr>() {
        return !is_disallowed_ip(ip);
    }

    // Reject single-label intranet hosts and numeric/hex/octal obfuscated IPv4 addresses.
    if !host_lower.contains('.') {
        return false;
    }
    if !host_lower
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-'))
    {
        return false;
    }
    let Some(tld) = host_lower.rsplit('.').next() else {
        return false;
    };
    if tld.len() < 2 || !tld.bytes().all(|b| b.is_ascii_alphabetic()) {
        return false;
    }
    host_lower
        .split('.')
        .all(|label| !label.is_empty() && !label.starts_with('-') && !label.ends_with('-'))
}

/// Validates a Discord Streaming activity URL (Twitch or YouTube).
pub fn is_valid_stream_url(raw: &str) -> bool {
    let s = raw.trim();
    if !is_valid_http_url(s) {
        return false;
    }
    let after_scheme = s
        .strip_prefix("https://")
        .or_else(|| s.strip_prefix("http://"))
        .unwrap_or("");
    let host = after_scheme
        .split(['/', '?', '#'])
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    matches!(
        host.as_str(),
        "twitch.tv"
            | "www.twitch.tv"
            | "m.twitch.tv"
            | "youtube.com"
            | "www.youtube.com"
            | "m.youtube.com"
            | "youtu.be"
    )
}

/// Formats a Discord 24-bit integer role color as lowercase `#rrggbb` (returns `None` for 0).
pub fn format_role_color_hex(color: u32) -> Option<String> {
    let rgb = color & 0x00FF_FFFF;
    if rgb == 0 {
        None
    } else {
        Some(format!("#{rgb:06x}"))
    }
}

/// Reads a select setting that may be stored either as a JSON string (`"0"`) or integer (`0`).
fn read_select_setting(ctx: &PluginContext<'_>, key: &str, default: &str) -> String {
    if let Some(val) = ctx
        .config
        .plugin_settings
        .get(ctx.spec.id)
        .and_then(|m| m.get(key))
    {
        if let Some(s) = val.as_str() {
            return s.to_owned();
        }
        if let Some(i) = val.as_i64() {
            return i.to_string();
        }
        if let Some(u) = val.as_u64() {
            return u.to_string();
        }
    }
    let fallback = ctx.str(key);
    if fallback.is_empty() {
        default.to_owned()
    } else {
        fallback.to_owned()
    }
}

fn current_epoch_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn current_epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Sanitizes an arbitrary string before interpolating into CSS custom property values.
fn sanitize_css_ident(raw: &str) -> String {
    raw.chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
        .collect()
}

// ============================================================================
// 1. AlwaysExpandRoles
// ============================================================================

const ALWAYS_EXPAND_ROLES_SPEC: PluginSpec = PluginSpec {
    id: "alwaysExpandRoles",
    name: "AlwaysExpandRoles",
    description: "Always expands the role list in profile popouts",
    authors: &["aerosstube"],
    tags: &["Appearance", "Roles"],
    required: false,
    hidden: false,
    requires_restart: true,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps::DYNAMIC_THEME,
    settings: &[],
};

struct AlwaysExpandRolesPlugin;

impl NativePlugin for AlwaysExpandRolesPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &ALWAYS_EXPAND_ROLES_SPEC
    }

    fn dynamic_css(&self, _ctx: &PluginContext<'_>) -> Option<String> {
        Some(
            "/* Phencord: AlwaysExpandRoles */\n\
             [class*=\"userPopout\"] [class*=\"rolesList\"],\n\
             [class*=\"profile\"] [class*=\"roles\"] {\n\
               max-height: none !important;\n\
               overflow: visible !important;\n\
               flex-wrap: wrap !important;\n\
             }\n\
             [class*=\"userPopout\"] [class*=\"expandButton\"] {\n\
               display: none !important;\n\
             }\n"
            .to_owned(),
        )
    }
}

// ============================================================================
// 2. AutoDNDWhilePlaying
// ============================================================================

const AUTO_DND_STATUS_OPTIONS: &[SelectChoice] = &[
    SelectChoice {
        label: "Online",
        value: "online",
    },
    SelectChoice {
        label: "Idle",
        value: "idle",
    },
    SelectChoice {
        label: "Do Not Disturb",
        value: "dnd",
    },
    SelectChoice {
        label: "Invisible",
        value: "invisible",
    },
];

const AUTO_DND_SETTINGS: &[SettingDef] = &[SettingDef {
    key: "statusToSet",
    label: "Status To Set",
    description: "Status to set while playing a game",
    kind: SettingKind::Select {
        default: "dnd",
        options: AUTO_DND_STATUS_OPTIONS,
    },
    requires_restart: false,
}];

const AUTO_DND_SPEC: PluginSpec = PluginSpec {
    id: "autoDndWhilePlaying.discordDesktop",
    name: "AutoDNDWhilePlaying",
    description: "Automatically updates your online status (online, idle, dnd) when launching games",
    authors: &["aerosstube"],
    tags: &["Activity", "Utility"],
    required: false,
    hidden: false,
    requires_restart: false,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps::LOCAL_STORE,
    settings: AUTO_DND_SETTINGS,
};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AutoDndState {
    pub saved_status: Option<String>,
    pub active_status: String,
    pub running_games: Vec<String>,
}

static AUTO_DND_STATE: LazyLock<RwLock<AutoDndState>> =
    LazyLock::new(|| RwLock::new(AutoDndState::default()));

/// Normalizes a Discord online status string to one of `online`, `idle`, `dnd`, `invisible`.
pub fn normalize_online_status(raw: &str) -> &'static str {
    match raw.trim().to_ascii_lowercase().as_str() {
        "online" => "online",
        "idle" => "idle",
        "invisible" => "invisible",
        _ => "dnd",
    }
}

/// Computes the next client status and saved pre-game status when running games change.
pub fn resolve_auto_dnd_transition(
    running_games: &[&str],
    current_status: &str,
    saved_status: Option<&str>,
    target_status: &str,
) -> (String, Option<String>) {
    let target = normalize_online_status(target_status);
    let current = normalize_online_status(current_status);
    let has_games = running_games.iter().any(|g| !g.trim().is_empty());

    if has_games {
        let preserved = saved_status
            .map(normalize_online_status)
            .unwrap_or(current)
            .to_owned();
        (target.to_owned(), Some(preserved))
    } else if let Some(prev) = saved_status {
        (normalize_online_status(prev).to_owned(), None)
    } else {
        (current.to_owned(), None)
    }
}

struct AutoDndWhilePlayingPlugin;

impl NativePlugin for AutoDndWhilePlayingPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &AUTO_DND_SPEC
    }

    fn on_enable(&self, ctx: &PluginContext<'_>) {
        let target = normalize_online_status(ctx.str("statusToSet"));
        if let Ok(mut st) = AUTO_DND_STATE.write() {
            st.active_status = target.to_owned();
        }
        ctx.save_store(&json!({ "statusToSet": target }));
    }

    fn on_settings_changed(&self, ctx: &PluginContext<'_>) {
        let target = normalize_online_status(ctx.str("statusToSet"));
        if let Ok(mut st) = AUTO_DND_STATE.write() {
            if !st.running_games.is_empty() {
                st.active_status = target.to_owned();
            }
        }
        ctx.save_store(&json!({ "statusToSet": target }));
    }

    fn on_disable(&self, ctx: &PluginContext<'_>) {
        if let Ok(mut st) = AUTO_DND_STATE.write() {
            if let Some(prev) = st.saved_status.take() {
                st.active_status = prev;
            }
            st.running_games.clear();
        }
        ctx.clear_css();
    }
}

// ============================================================================
// 3. BetterRoleContext
// ============================================================================

const ROLE_ICON_FORMAT_OPTIONS: &[SelectChoice] = &[
    SelectChoice {
        label: "png",
        value: "png",
    },
    SelectChoice {
        label: "webp",
        value: "webp",
    },
    SelectChoice {
        label: "jpg",
        value: "jpg",
    },
];

const BETTER_ROLE_CONTEXT_SETTINGS: &[SettingDef] = &[SettingDef {
    key: "roleIconFileFormat",
    label: "Role Icon File Format",
    description: "File format to use when viewing role icons",
    kind: SettingKind::Select {
        default: "png",
        options: ROLE_ICON_FORMAT_OPTIONS,
    },
    requires_restart: false,
}];

const BETTER_ROLE_CONTEXT_SPEC: PluginSpec = PluginSpec {
    id: "betterRoleContext",
    name: "BetterRoleContext",
    description: "Adds options to copy role color / edit role / view role icon when right clicking roles in the user profile or in the member list",
    authors: &["aerosstube"],
    tags: &["Roles", "Appearance"],
    required: false,
    hidden: false,
    requires_restart: true,
    default_enabled: false,
    dependencies: &["_api/userSettings"],
    capabilities: HookCaps::DYNAMIC_THEME,
    settings: BETTER_ROLE_CONTEXT_SETTINGS,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RoleContextActions {
    pub copy_role_color: Option<String>,
    pub view_role_icon_url: Option<String>,
    pub can_edit_role: bool,
}

/// Builds a Discord CDN role icon URL respecting `roleIconFileFormat` (`png`, `webp`, `jpg`).
pub fn build_role_icon_url(role_id: &str, icon_hash: &str, format: &str) -> Option<String> {
    let rid = validate_snowflake(role_id)?;
    let hash = icon_hash.trim();
    if hash.is_empty() || !hash.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
        return None;
    }
    let ext = match format.trim().to_ascii_lowercase().as_str() {
        "webp" => "webp",
        "jpg" | "jpeg" => "jpg",
        _ => "png",
    };
    Some(format!(
        "https://cdn.discordapp.com/role-icons/{rid}/{hash}.{ext}?size=4096"
    ))
}

/// Builds available role context menu actions for a guild role.
pub fn build_role_context_actions(
    role_id: &str,
    color: u32,
    icon_hash: Option<&str>,
    can_manage_roles: bool,
    ctx: &PluginContext<'_>,
) -> RoleContextActions {
    let fmt = ctx.str("roleIconFileFormat");
    RoleContextActions {
        copy_role_color: format_role_color_hex(color),
        view_role_icon_url: icon_hash.and_then(|h| build_role_icon_url(role_id, h, fmt)),
        can_edit_role: can_manage_roles && validate_snowflake(role_id).is_some(),
    }
}

struct BetterRoleContextPlugin;

impl NativePlugin for BetterRoleContextPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &BETTER_ROLE_CONTEXT_SPEC
    }

    fn dynamic_css(&self, ctx: &PluginContext<'_>) -> Option<String> {
        let fmt = sanitize_css_ident(ctx.str("roleIconFileFormat"));
        let fmt = if fmt.is_empty() { "png" } else { fmt.as_str() };
        Some(format!(
            "/* Phencord: BetterRoleContext (format={fmt}) */\n\
             :root {{ --phencord-role-icon-format: \"{fmt}\"; }}\n\
             [class*=\"role_\"][class*=\"pill\"] {{ cursor: context-menu; }}\n"
        ))
    }
}

// ============================================================================
// 4. BetterRoleDot
// ============================================================================

const BETTER_ROLE_DOT_SETTINGS: &[SettingDef] = &[
    SettingDef {
        key: "bothStyles",
        label: "Both Styles",
        description: "Show both role dot and coloured names",
        kind: SettingKind::Bool { default: false },
        requires_restart: true,
    },
    SettingDef {
        key: "copyRoleColorInProfilePopout",
        label: "Copy Role Color In Profile Popout",
        description: "Allow click on role dot in profile popout to copy role color",
        kind: SettingKind::Bool { default: false },
        requires_restart: true,
    },
];

const BETTER_ROLE_DOT_SPEC: PluginSpec = PluginSpec {
    id: "betterRoleDot",
    name: "BetterRoleDot",
    description: "Copy role colour on RoleDot (accessibility setting) click. Also allows using both RoleDot and coloured names simultaneously",
    authors: &["aerosstube"],
    tags: &["Roles", "Appearance"],
    required: false,
    hidden: false,
    requires_restart: true,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps::DYNAMIC_THEME,
    settings: BETTER_ROLE_DOT_SETTINGS,
};

/// Resolves the hex color copied when clicking a RoleDot, honoring `copyRoleColorInProfilePopout`.
pub fn role_dot_copy_color(
    role_color: u32,
    in_profile_popout: bool,
    ctx: &PluginContext<'_>,
) -> Option<String> {
    if in_profile_popout && !ctx.bool("copyRoleColorInProfilePopout") {
        return None;
    }
    format_role_color_hex(role_color)
}

struct BetterRoleDotPlugin;

impl NativePlugin for BetterRoleDotPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &BETTER_ROLE_DOT_SPEC
    }

    fn dynamic_css(&self, ctx: &PluginContext<'_>) -> Option<String> {
        let both_styles = ctx.bool("bothStyles");
        let copy_in_popout = ctx.bool("copyRoleColorInProfilePopout");

        let mut css = String::from(
            "/* Phencord: BetterRoleDot */\n\
             [class*=\"roleDot\"] { cursor: pointer; }\n",
        );
        if both_styles {
            css.push_str(
                ":root { --phencord-role-dot-both-styles: 1; }\n\
                 [class*=\"username\"][style*=\"color\"] + [class*=\"roleDot\"],\n\
                 [class*=\"roleDot\"] + [class*=\"username\"] {\n\
                   display: inline-flex !important;\n\
                   opacity: 1 !important;\n\
                 }\n",
            );
        }
        if copy_in_popout {
            css.push_str(
                ":root { --phencord-role-dot-popout-copy: 1; }\n\
                 [class*=\"userPopout\"] [class*=\"roleCircle\"],\n\
                 [class*=\"userPopout\"] [class*=\"roleDot\"] {\n\
                   cursor: copy !important;\n\
                 }\n",
            );
        }
        Some(css)
    }
}

// ============================================================================
// 5. ConsoleShortcuts
// ============================================================================

const CONSOLE_SHORTCUTS_SPEC: PluginSpec = PluginSpec {
    id: "consoleShortcuts",
    name: "ConsoleShortcuts",
    description: "Adds shorter Aliases for many things on the window. Run `shortcutList` for a list.",
    authors: &["aerosstube"],
    tags: &["Developers", "Console", "Shortcuts", "Utility"],
    required: false,
    hidden: false,
    requires_restart: true,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps::LOCAL_STORE,
    settings: &[],
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ConsoleShortcut {
    pub alias: &'static str,
    pub target: &'static str,
    pub summary: &'static str,
}

pub const CONSOLE_SHORTCUT_CATALOG: &[ConsoleShortcut] = &[
    ConsoleShortcut {
        alias: "shortcutList",
        target: "Phencord.ConsoleShortcuts.list()",
        summary: "Lists all registered console shortcut aliases",
    },
    ConsoleShortcut {
        alias: "find",
        target: "Phencord.Runtime.findModule",
        summary: "Finds a module matching a predicate",
    },
    ConsoleShortcut {
        alias: "findByProps",
        target: "Phencord.Runtime.findByProps",
        summary: "Finds a module exporting the given properties",
    },
    ConsoleShortcut {
        alias: "findStore",
        target: "Phencord.Runtime.findStore",
        summary: "Looks up a Flux store by display name",
    },
    ConsoleShortcut {
        alias: "FluxDispatcher",
        target: "Phencord.Flux.Dispatcher",
        summary: "Client Flux event dispatcher",
    },
    ConsoleShortcut {
        alias: "UserStore",
        target: "Phencord.Stores.UserStore",
        summary: "Cached Discord user store",
    },
    ConsoleShortcut {
        alias: "GuildStore",
        target: "Phencord.Stores.GuildStore",
        summary: "Cached Discord guild store",
    },
    ConsoleShortcut {
        alias: "ChannelStore",
        target: "Phencord.Stores.ChannelStore",
        summary: "Cached Discord channel store",
    },
    ConsoleShortcut {
        alias: "MessageStore",
        target: "Phencord.Stores.MessageStore",
        summary: "Cached Discord message store",
    },
    ConsoleShortcut {
        alias: "ThemeEngine",
        target: "Phencord.Themes.Engine",
        summary: "Native Phencord CSS and ManaTheme token engine",
    },
    ConsoleShortcut {
        alias: "Plugins",
        target: "Phencord.Plugins.Registry",
        summary: "Native Phencord plugin registry and active state",
    },
];

/// Resolves a developer console shortcut alias to its target descriptor.
pub fn resolve_console_shortcut(alias: &str) -> Option<&'static ConsoleShortcut> {
    let needle = alias.trim();
    CONSOLE_SHORTCUT_CATALOG
        .iter()
        .find(|entry| entry.alias == needle)
}

/// Formats the `shortcutList` developer reference table.
pub fn format_console_shortcut_list() -> String {
    let mut out = String::from("Phencord Console Shortcuts:\n");
    for s in CONSOLE_SHORTCUT_CATALOG {
        out.push_str(&format!("  {} -> {} ({})\n", s.alias, s.target, s.summary));
    }
    out
}

static CONSOLE_SHORTCUTS_ACTIVE: AtomicBool = AtomicBool::new(false);

struct ConsoleShortcutsPlugin;

impl NativePlugin for ConsoleShortcutsPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &CONSOLE_SHORTCUTS_SPEC
    }

    fn on_enable(&self, ctx: &PluginContext<'_>) {
        CONSOLE_SHORTCUTS_ACTIVE.store(true, Ordering::Release);
        let names: Vec<&str> = CONSOLE_SHORTCUT_CATALOG.iter().map(|s| s.alias).collect();
        ctx.save_store(&json!({ "enabled": true, "shortcuts": names }));
        log::debug!("consoleShortcuts: registered {} aliases", names.len());
    }

    fn on_disable(&self, ctx: &PluginContext<'_>) {
        CONSOLE_SHORTCUTS_ACTIVE.store(false, Ordering::Release);
        ctx.save_store(&json!({ "enabled": false }));
    }
}

// ============================================================================
// 6. CopyUserURLs
// ============================================================================

const COPY_USER_URLS_SPEC: PluginSpec = PluginSpec {
    id: "copyUserURLs",
    name: "CopyUserURLs",
    description: "Adds a 'Copy User URL' option to the user context menu.",
    authors: &["aerosstube"],
    tags: &["Utility", "Friends"],
    required: false,
    hidden: false,
    requires_restart: false,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps::NONE,
    settings: &[],
};

/// Generates the canonical `<https://discord.com/users/{id}>` link for a validated user snowflake.
pub fn format_user_url(user_id: &str) -> Option<String> {
    let id = validate_snowflake(user_id)?;
    Some(format!("<https://discord.com/users/{id}>"))
}

/// Extracts `author.id` (or `id`) from a Discord JSON object and builds its canonical user URL.
pub fn format_user_url_from_json(obj: &Value) -> Option<String> {
    let id = obj
        .get("author")
        .and_then(|a| a.get("id"))
        .and_then(Value::as_str)
        .or_else(|| obj.get("id").and_then(Value::as_str))?;
    format_user_url(id)
}

struct CopyUserUrlsPlugin;

impl NativePlugin for CopyUserUrlsPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &COPY_USER_URLS_SPEC
    }
}

// ============================================================================
// 7. CustomIdle
// ============================================================================

const CUSTOM_IDLE_SETTINGS: &[SettingDef] = &[
    SettingDef {
        key: "idleTimeout",
        label: "Idle Timeout",
        description: "Minutes before Discord goes idle (0 to disable auto-idle)",
        kind: SettingKind::Number {
            default: 10.0,
            min: 0.0,
            max: 1440.0,
            step: 1.0,
            unit: "min",
        },
        requires_restart: true,
    },
    SettingDef {
        key: "remainInIdle",
        label: "Remain In Idle",
        description: "When you come back to Discord, remain idle until you confirm you want to go online",
        kind: SettingKind::Bool { default: true },
        requires_restart: false,
    },
];

const CUSTOM_IDLE_SPEC: PluginSpec = PluginSpec {
    id: "customIdle",
    name: "CustomIdle",
    description: "Allows you to set the time before Discord goes idle (or disable auto-idle)",
    authors: &["aerosstube"],
    tags: &["Activity", "Customisation"],
    required: false,
    hidden: false,
    requires_restart: true,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps::LOCAL_STORE,
    settings: CUSTOM_IDLE_SETTINGS,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IdlePolicy {
    /// `None` means auto-idle is disabled (`idleTimeout == 0`).
    pub timeout_ms: Option<u64>,
    pub remain_in_idle: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IdleTransition {
    StayOnline,
    GoIdle,
    RemainIdleAwaitingConfirm,
    ReturnOnline,
}

/// Computes the active idle timeout policy from `CustomIdle` settings.
pub fn custom_idle_policy(ctx: &PluginContext<'_>) -> IdlePolicy {
    let minutes = ctx.f64("idleTimeout").max(0.0).round() as u64;
    let timeout_ms = if minutes == 0 {
        None
    } else {
        Some(minutes.saturating_mul(60_000))
    };
    IdlePolicy {
        timeout_ms,
        remain_in_idle: ctx.bool("remainInIdle"),
    }
}

/// Evaluates whether the client should enter idle, remain idle, or return online.
pub fn evaluate_idle_transition(
    inactive_ms: u64,
    currently_idle: bool,
    user_confirmed_return: bool,
    policy: IdlePolicy,
) -> IdleTransition {
    match policy.timeout_ms {
        None => {
            if currently_idle {
                if policy.remain_in_idle && !user_confirmed_return {
                    IdleTransition::RemainIdleAwaitingConfirm
                } else {
                    IdleTransition::ReturnOnline
                }
            } else {
                IdleTransition::StayOnline
            }
        }
        Some(threshold_ms) => {
            if !currently_idle {
                if inactive_ms >= threshold_ms {
                    IdleTransition::GoIdle
                } else {
                    IdleTransition::StayOnline
                }
            } else if inactive_ms < threshold_ms {
                if policy.remain_in_idle && !user_confirmed_return {
                    IdleTransition::RemainIdleAwaitingConfirm
                } else {
                    IdleTransition::ReturnOnline
                }
            } else {
                IdleTransition::GoIdle
            }
        }
    }
}

struct CustomIdlePlugin;

impl NativePlugin for CustomIdlePlugin {
    fn spec(&self) -> &'static PluginSpec {
        &CUSTOM_IDLE_SPEC
    }

    fn on_enable(&self, ctx: &PluginContext<'_>) {
        let policy = custom_idle_policy(ctx);
        ctx.save_store(&json!({
            "timeoutMs": policy.timeout_ms,
            "remainInIdle": policy.remain_in_idle,
        }));
    }

    fn on_settings_changed(&self, ctx: &PluginContext<'_>) {
        self.on_enable(ctx);
    }
}

// ============================================================================
// 8. CustomRPC
// ============================================================================

const CUSTOM_RPC_TYPE_OPTIONS: &[SelectChoice] = &[
    SelectChoice {
        label: "Playing",
        value: "0",
    },
    SelectChoice {
        label: "Streaming",
        value: "1",
    },
    SelectChoice {
        label: "Listening",
        value: "2",
    },
    SelectChoice {
        label: "Watching",
        value: "3",
    },
    SelectChoice {
        label: "Competing",
        value: "5",
    },
];

const CUSTOM_RPC_TIMESTAMP_OPTIONS: &[SelectChoice] = &[
    SelectChoice {
        label: "None",
        value: "0",
    },
    SelectChoice {
        label: "Since Discord opened",
        value: "1",
    },
    SelectChoice {
        label: "Since your current local time",
        value: "2",
    },
    SelectChoice {
        label: "Custom",
        value: "3",
    },
];

const CUSTOM_RPC_SETTINGS: &[SettingDef] = &[
    SettingDef {
        key: "enablePresence",
        label: "Enable Presence",
        description: "Whether to show the presence",
        kind: SettingKind::Bool { default: true },
        requires_restart: false,
    },
    SettingDef {
        key: "config",
        label: "Config",
        description: "",
        kind: SettingKind::String {
            default: "",
            placeholder: "Optional JSON Rich Presence config",
        },
        requires_restart: false,
    },
    SettingDef {
        key: "appID",
        label: "Application ID",
        description: "Discord Application ID (numeric snowflake)",
        kind: SettingKind::String {
            default: "",
            placeholder: "123456789012345678",
        },
        requires_restart: false,
    },
    SettingDef {
        key: "appName",
        label: "Application Name",
        description: "Name shown as the Rich Presence activity title",
        kind: SettingKind::String {
            default: "",
            placeholder: "Phencord",
        },
        requires_restart: false,
    },
    SettingDef {
        key: "details",
        label: "Details",
        description: "First line below the activity name",
        kind: SettingKind::String {
            default: "",
            placeholder: "Details text",
        },
        requires_restart: false,
    },
    SettingDef {
        key: "state",
        label: "State",
        description: "Second line below details",
        kind: SettingKind::String {
            default: "",
            placeholder: "State text",
        },
        requires_restart: false,
    },
    SettingDef {
        key: "type",
        label: "Activity Type",
        description: "Activity type displayed on your profile",
        kind: SettingKind::Select {
            default: "0",
            options: CUSTOM_RPC_TYPE_OPTIONS,
        },
        requires_restart: false,
    },
    SettingDef {
        key: "streamLink",
        label: "Stream Link",
        description: "Twitch or YouTube URL (required when type is Streaming)",
        kind: SettingKind::String {
            default: "",
            placeholder: "https://twitch.tv/...",
        },
        requires_restart: false,
    },
    SettingDef {
        key: "timestampMode",
        label: "Timestamp Mode",
        description: "How elapsed/remaining timestamps are attached",
        kind: SettingKind::Select {
            default: "0",
            options: CUSTOM_RPC_TIMESTAMP_OPTIONS,
        },
        requires_restart: false,
    },
    SettingDef {
        key: "startTime",
        label: "Custom Start Time",
        description: "Unix timestamp in seconds (when Timestamp Mode is Custom)",
        kind: SettingKind::Number {
            default: 0.0,
            min: 0.0,
            max: 4_102_444_800.0,
            step: 1.0,
            unit: "s",
        },
        requires_restart: false,
    },
    SettingDef {
        key: "endTime",
        label: "Custom End Time",
        description: "Unix timestamp in seconds (when Timestamp Mode is Custom)",
        kind: SettingKind::Number {
            default: 0.0,
            min: 0.0,
            max: 4_102_444_800.0,
            step: 1.0,
            unit: "s",
        },
        requires_restart: false,
    },
    SettingDef {
        key: "imageBig",
        label: "Large Image",
        description: "Large image asset key or external HTTPS URL",
        kind: SettingKind::String {
            default: "",
            placeholder: "https://... or asset_key",
        },
        requires_restart: false,
    },
    SettingDef {
        key: "imageBigTooltip",
        label: "Large Image Tooltip",
        description: "Hover text for the large image",
        kind: SettingKind::String {
            default: "",
            placeholder: "Tooltip text",
        },
        requires_restart: false,
    },
    SettingDef {
        key: "imageSmall",
        label: "Small Image",
        description: "Small image asset key or external HTTPS URL",
        kind: SettingKind::String {
            default: "",
            placeholder: "https://... or asset_key",
        },
        requires_restart: false,
    },
    SettingDef {
        key: "imageSmallTooltip",
        label: "Small Image Tooltip",
        description: "Hover text for the small image",
        kind: SettingKind::String {
            default: "",
            placeholder: "Tooltip text",
        },
        requires_restart: false,
    },
    SettingDef {
        key: "buttonOneText",
        label: "Button 1 Text",
        description: "Label for the first Rich Presence button (max 32 chars)",
        kind: SettingKind::String {
            default: "",
            placeholder: "Visit Website",
        },
        requires_restart: false,
    },
    SettingDef {
        key: "buttonOneURL",
        label: "Button 1 URL",
        description: "Target URL for the first button",
        kind: SettingKind::String {
            default: "",
            placeholder: "https://example.com",
        },
        requires_restart: false,
    },
    SettingDef {
        key: "buttonTwoText",
        label: "Button 2 Text",
        description: "Label for the second Rich Presence button (max 32 chars)",
        kind: SettingKind::String {
            default: "",
            placeholder: "Source Code",
        },
        requires_restart: false,
    },
    SettingDef {
        key: "buttonTwoURL",
        label: "Button 2 URL",
        description: "Target URL for the second button",
        kind: SettingKind::String {
            default: "",
            placeholder: "https://example.com",
        },
        requires_restart: false,
    },
];

const CUSTOM_RPC_SPEC: PluginSpec = PluginSpec {
    id: "customRPC",
    name: "CustomRPC",
    description: "Add a fully customisable Rich Presence (Game status) to your Discord profile",
    authors: &["aerosstube"],
    tags: &["Activity", "Customisation"],
    required: false,
    hidden: false,
    requires_restart: false,
    default_enabled: false,
    dependencies: &["_api/userSettings"],
    capabilities: HookCaps::DYNAMIC_THEME.union(HookCaps::LOCAL_STORE),
    settings: CUSTOM_RPC_SETTINGS,
};

static APP_OPENED_EPOCH_MS: LazyLock<u64> = LazyLock::new(current_epoch_ms);

fn resolve_rpc_field(ctx: &PluginContext<'_>, key: &str, cfg_obj: Option<&Map<String, Value>>) -> String {
    let direct = ctx.str(key).trim();
    if !direct.is_empty() {
        return direct.to_owned();
    }
    if let Some(obj) = cfg_obj {
        if let Some(val) = obj.get(key) {
            if let Some(s) = val.as_str() {
                return s.trim().to_owned();
            }
            if let Some(n) = val.as_i64() {
                return n.to_string();
            }
            if let Some(n) = val.as_u64() {
                return n.to_string();
            }
        }
    }
    String::new()
}

fn resolve_rpc_u64(ctx: &PluginContext<'_>, key: &str, cfg_obj: Option<&Map<String, Value>>) -> u64 {
    let direct = ctx.f64(key);
    if direct > 0.0 {
        return direct.round() as u64;
    }
    if let Some(obj) = cfg_obj {
        if let Some(val) = obj.get(key) {
            if let Some(u) = val.as_u64() {
                return u;
            }
            if let Some(f) = val.as_f64() {
                if f > 0.0 {
                    return f.round() as u64;
                }
            }
        }
    }
    0
}

fn sanitize_rpc_text(raw: &str, max_chars: usize) -> String {
    raw.trim().chars().take(max_chars).collect()
}

/// Constructs a validated Discord Rich Presence activity JSON payload from `CustomRPC` settings.
///
/// Returns `Ok(None)` when `enablePresence` is `false`, `Ok(Some(activity))` when valid, or
/// `Err(reason)` if required fields or URLs fail validation.
pub fn build_custom_rpc_activity(
    ctx: &PluginContext<'_>,
    app_started_ms: u64,
    now_ms: u64,
) -> Result<Option<Value>, String> {
    if !ctx.bool("enablePresence") {
        return Ok(None);
    }

    let parsed_cfg_value: Option<Value> = {
        let raw_cfg = ctx.str("config").trim();
        if raw_cfg.is_empty() {
            None
        } else {
            serde_json::from_str::<Value>(raw_cfg).ok()
        }
    };
    let cfg_obj = parsed_cfg_value.as_ref().and_then(Value::as_object);

    let app_id_raw = resolve_rpc_field(ctx, "appID", cfg_obj);
    let app_id = validate_snowflake(&app_id_raw)
        .ok_or_else(|| "CustomRPC requires a valid numeric Discord Application ID".to_owned())?;

    let app_name = sanitize_rpc_text(&resolve_rpc_field(ctx, "appName", cfg_obj), 128);
    if app_name.is_empty() {
        return Err("CustomRPC requires a non-empty Application Name".to_owned());
    }

    let type_str = {
        let s = read_select_setting(ctx, "type", "0");
        if s.is_empty() {
            resolve_rpc_field(ctx, "type", cfg_obj)
        } else {
            s
        }
    };
    let activity_type: u8 = match type_str.trim() {
        "" | "0" | "Playing" | "playing" => 0,
        "1" | "Streaming" | "streaming" => 1,
        "2" | "Listening" | "listening" => 2,
        "3" | "Watching" | "watching" => 3,
        "5" | "Competing" | "competing" => 5,
        other => {
            return Err(format!("Unsupported CustomRPC activity type: {other}"));
        }
    };

    let mut activity = Map::new();
    activity.insert("application_id".to_owned(), Value::String(app_id.to_owned()));
    activity.insert("name".to_owned(), Value::String(app_name));
    activity.insert("type".to_owned(), Value::from(activity_type));

    if activity_type == 1 {
        let stream_link = resolve_rpc_field(ctx, "streamLink", cfg_obj);
        if !is_valid_stream_url(&stream_link) {
            return Err(
                "CustomRPC Streaming type requires a valid Twitch or YouTube streamLink".to_owned(),
            );
        }
        activity.insert("url".to_owned(), Value::String(stream_link));
    }

    let details = sanitize_rpc_text(&resolve_rpc_field(ctx, "details", cfg_obj), 128);
    if !details.is_empty() {
        activity.insert("details".to_owned(), Value::String(details));
    }

    let state = sanitize_rpc_text(&resolve_rpc_field(ctx, "state", cfg_obj), 128);
    if !state.is_empty() {
        activity.insert("state".to_owned(), Value::String(state));
    }

    // Timestamps
    let ts_mode = {
        let s = read_select_setting(ctx, "timestampMode", "0");
        if s.is_empty() {
            resolve_rpc_field(ctx, "timestampMode", cfg_obj)
        } else {
            s
        }
    };
    let mut timestamps = Map::new();
    match ts_mode.trim() {
        "1" => {
            timestamps.insert("start".to_owned(), Value::from(app_started_ms));
        }
        "2" => {
            timestamps.insert("start".to_owned(), Value::from(now_ms));
        }
        "3" => {
            let start_s = resolve_rpc_u64(ctx, "startTime", cfg_obj);
            let end_s = resolve_rpc_u64(ctx, "endTime", cfg_obj);
            if start_s > 0 && end_s > 0 && end_s < start_s {
                return Err("CustomRPC endTime cannot be earlier than startTime".to_owned());
            }
            if start_s > 0 {
                timestamps.insert(
                    "start".to_owned(),
                    Value::from(start_s.saturating_mul(1000)),
                );
            }
            if end_s > 0 {
                timestamps.insert("end".to_owned(), Value::from(end_s.saturating_mul(1000)));
            }
        }
        _ => {}
    }
    if !timestamps.is_empty() {
        activity.insert("timestamps".to_owned(), Value::Object(timestamps));
    }

    // Assets (imageBig / imageSmall)
    let mut assets = Map::new();
    let img_big = resolve_rpc_field(ctx, "imageBig", cfg_obj);
    if !img_big.is_empty() {
        assets.insert("large_image".to_owned(), Value::String(img_big));
        let tip = sanitize_rpc_text(&resolve_rpc_field(ctx, "imageBigTooltip", cfg_obj), 128);
        if !tip.is_empty() {
            assets.insert("large_text".to_owned(), Value::String(tip));
        }
    }
    let img_small = resolve_rpc_field(ctx, "imageSmall", cfg_obj);
    if !img_small.is_empty() {
        assets.insert("small_image".to_owned(), Value::String(img_small));
        let tip = sanitize_rpc_text(&resolve_rpc_field(ctx, "imageSmallTooltip", cfg_obj), 128);
        if !tip.is_empty() {
            assets.insert("small_text".to_owned(), Value::String(tip));
        }
    }
    if !assets.is_empty() {
        activity.insert("assets".to_owned(), Value::Object(assets));
    }

    // Buttons (up to 2)
    let mut buttons: Vec<Value> = Vec::new();
    let mut button_urls: Vec<Value> = Vec::new();
    for (text_key, url_key) in [
        ("buttonOneText", "buttonOneURL"),
        ("buttonTwoText", "buttonTwoURL"),
    ] {
        let label = sanitize_rpc_text(&resolve_rpc_field(ctx, text_key, cfg_obj), 32);
        let url = resolve_rpc_field(ctx, url_key, cfg_obj);
        if !label.is_empty() {
            if !is_valid_http_url(&url) {
                return Err(format!(
                    "CustomRPC button '{label}' requires a valid http(s) URL"
                ));
            }
            buttons.push(Value::String(label));
            button_urls.push(Value::String(url));
        }
    }
    if !buttons.is_empty() {
        activity.insert("buttons".to_owned(), Value::Array(buttons));
        activity.insert(
            "metadata".to_owned(),
            json!({ "button_urls": button_urls }),
        );
    }

    Ok(Some(Value::Object(activity)))
}

struct CustomRpcPlugin;

impl NativePlugin for CustomRpcPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &CUSTOM_RPC_SPEC
    }

    fn on_enable(&self, ctx: &PluginContext<'_>) {
        self.sync_theme(ctx);
        if let Ok(Some(payload)) = build_custom_rpc_activity(ctx, *APP_OPENED_EPOCH_MS, current_epoch_ms()) {
            ctx.save_store(&payload);
        }
    }

    fn on_settings_changed(&self, ctx: &PluginContext<'_>) {
        self.on_enable(ctx);
    }

    fn dynamic_css(&self, ctx: &PluginContext<'_>) -> Option<String> {
        if !ctx.bool("enablePresence") {
            return None;
        }
        Some(
            "/* Phencord: CustomRPC */\n\
             [class*=\"activity\"][class*=\"customRpc\"] [class*=\"buttons\"] {\n\
               display: flex;\n\
               flex-direction: column;\n\
               gap: 6px;\n\
             }\n"
            .to_owned(),
        )
    }
}

// ============================================================================
// 9. Experiments
// ============================================================================

const EXPERIMENTS_SPEC: PluginSpec = PluginSpec {
    id: "experiments",
    name: "Experiments",
    description: "Enable Access to Experiments & other dev-only features in Discord!",
    authors: &["aerosstube"],
    tags: &["Developers", "Utility"],
    required: false,
    hidden: false,
    requires_restart: true,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps::DYNAMIC_THEME.union(HookCaps::LOCAL_STORE),
    settings: &[],
};

const MAX_EXPERIMENT_OVERRIDES: usize = 256;

static LOCAL_EXPERIMENT_OVERRIDES: LazyLock<RwLock<BTreeMap<String, i32>>> =
    LazyLock::new(|| RwLock::new(BTreeMap::new()));

/// Records a local client-side developer experiment bucket override (capped at 256 entries).
pub fn set_local_experiment_bucket(experiment_id: &str, bucket: i32) {
    let key = experiment_id.trim();
    if key.is_empty() || key.len() > 128 {
        return;
    }
    let mut map = LOCAL_EXPERIMENT_OVERRIDES
        .write()
        .unwrap_or_else(PoisonError::into_inner);
    if !map.contains_key(key) && map.len() >= MAX_EXPERIMENT_OVERRIDES {
        let _ = map.pop_first();
    }
    map.insert(key.to_owned(), bucket);
}

/// Reads a local client-side developer experiment bucket override if set.
pub fn get_local_experiment_bucket(experiment_id: &str) -> Option<i32> {
    LOCAL_EXPERIMENT_OVERRIDES
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .get(experiment_id.trim())
        .copied()
}

/// Clears all local client-side developer experiment overrides.
pub fn clear_local_experiment_buckets() {
    LOCAL_EXPERIMENT_OVERRIDES
        .write()
        .unwrap_or_else(PoisonError::into_inner)
        .clear();
}

struct ExperimentsPlugin;

impl NativePlugin for ExperimentsPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &EXPERIMENTS_SPEC
    }

    fn on_enable(&self, ctx: &PluginContext<'_>) {
        self.sync_theme(ctx);
        let overrides = LOCAL_EXPERIMENT_OVERRIDES
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        ctx.save_store(&json!({ "developerUiVisible": true, "overrides": overrides }));
    }

    fn on_disable(&self, ctx: &PluginContext<'_>) {
        clear_local_experiment_buckets();
        ctx.clear_css();
        ctx.save_store(&json!({ "developerUiVisible": false }));
    }

    fn dynamic_css(&self, _ctx: &PluginContext<'_>) -> Option<String> {
        Some(
            "/* Phencord: Experiments developer diagnostics indicator */\n\
             :root { --phencord-experiments-panel: 1; }\n"
                .to_owned(),
        )
    }
}

// ============================================================================
// 10. F8Break
// ============================================================================

const F8_BREAK_SPEC: PluginSpec = PluginSpec {
    id: "f8break",
    name: "F8Break",
    description: "Pause the client when you press F8 with DevTools (+ breakpoints) open.",
    authors: &["aerosstube"],
    tags: &["Developers", "Shortcuts"],
    required: false,
    hidden: false,
    requires_restart: false,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps::NONE,
    settings: &[],
};

static F8_BREAK_ENABLED: AtomicBool = AtomicBool::new(false);
static F8_BREAK_TRIGGER_COUNT: AtomicU64 = AtomicU64::new(0);

/// Evaluates whether a key event should trigger the F8 DevTools breakpoint helper.
pub fn should_trigger_f8_break(key: &str, devtools_open: bool) -> bool {
    if !F8_BREAK_ENABLED.load(Ordering::Acquire) || !devtools_open {
        return false;
    }
    if key.eq_ignore_ascii_case("F8") {
        F8_BREAK_TRIGGER_COUNT.fetch_add(1, Ordering::Relaxed);
        true
    } else {
        false
    }
}

/// Returns how many times the F8 diagnostic break helper fired in this session.
pub fn f8_break_trigger_count() -> u64 {
    F8_BREAK_TRIGGER_COUNT.load(Ordering::Relaxed)
}

struct F8BreakPlugin;

impl NativePlugin for F8BreakPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &F8_BREAK_SPEC
    }

    fn on_enable(&self, _ctx: &PluginContext<'_>) {
        F8_BREAK_ENABLED.store(true, Ordering::Release);
    }

    fn on_disable(&self, _ctx: &PluginContext<'_>) {
        F8_BREAK_ENABLED.store(false, Ordering::Release);
    }
}

// ============================================================================
// 11. ForceOwnerCrown
// ============================================================================

const FORCE_OWNER_CROWN_SPEC: PluginSpec = PluginSpec {
    id: "forceOwnerCrown",
    name: "ForceOwnerCrown",
    description: "Force the owner crown next to usernames even if the server is large.",
    authors: &["aerosstube"],
    tags: &["Roles", "Appearance", "Servers"],
    required: false,
    hidden: false,
    requires_restart: true,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps::DYNAMIC_THEME,
    settings: &[],
};

/// Determines whether the guild owner crown should be displayed next to `user_id`.
pub fn should_show_owner_crown(
    user_id: &str,
    guild_owner_id: &str,
    force_enabled: bool,
    has_hoisted_admin_role: bool,
) -> bool {
    let Some(uid) = validate_snowflake(user_id) else {
        return false;
    };
    let Some(oid) = validate_snowflake(guild_owner_id) else {
        return false;
    };
    if uid != oid {
        return false;
    }
    force_enabled || !has_hoisted_admin_role
}

struct ForceOwnerCrownPlugin;

impl NativePlugin for ForceOwnerCrownPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &FORCE_OWNER_CROWN_SPEC
    }

    fn dynamic_css(&self, _ctx: &PluginContext<'_>) -> Option<String> {
        Some(
            "/* Phencord: ForceOwnerCrown */\n\
             [class*=\"ownerIcon\"] {\n\
               display: inline-flex !important;\n\
               visibility: visible !important;\n\
             }\n"
            .to_owned(),
        )
    }
}

// ============================================================================
// 12. FullSearchContext
// ============================================================================

const FULL_SEARCH_CONTEXT_SPEC: PluginSpec = PluginSpec {
    id: "fullSearchContext",
    name: "FullSearchContext",
    description: "Makes the message context menu in message search results have all options you'd expect",
    authors: &["aerosstube"],
    tags: &["Utility"],
    required: false,
    hidden: false,
    requires_restart: true,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps::DYNAMIC_THEME,
    settings: &[],
};

/// Returns the complete set of message context menu actions exposed for search result messages.
pub fn full_search_context_actions(is_own_message: bool, can_manage_messages: bool) -> Vec<&'static str> {
    let mut actions = vec![
        "add-reaction",
        "reply",
        "copy-text",
        "copy-link",
        "copy-id",
        "mark-unread",
        "jump-to-message",
    ];
    if can_manage_messages {
        actions.push("pin-message");
    }
    if is_own_message {
        actions.push("edit-message");
    }
    if is_own_message || can_manage_messages {
        actions.push("delete-message");
    }
    actions
}

struct FullSearchContextPlugin;

impl NativePlugin for FullSearchContextPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &FULL_SEARCH_CONTEXT_SPEC
    }

    fn dynamic_css(&self, _ctx: &PluginContext<'_>) -> Option<String> {
        Some(
            "/* Phencord: FullSearchContext */\n\
             [class*=\"searchResult\"] [class*=\"buttons\"] {\n\
               display: flex !important;\n\
             }\n"
            .to_owned(),
        )
    }
}

// ============================================================================
// 13. GameActivityToggle
// ============================================================================

const GAME_ACTIVITY_LOCATION_OPTIONS: &[SelectChoice] = &[
    SelectChoice {
        label: "Next to Mute/Deafen",
        value: "PANEL",
    },
    SelectChoice {
        label: "Vencord Toolbox",
        value: "TOOLBOX",
    },
];

const GAME_ACTIVITY_TOGGLE_SETTINGS: &[SettingDef] = &[
    SettingDef {
        key: "oldIcon",
        label: "Old Icon",
        description: "Use the old icon style before Discord icon redesign",
        kind: SettingKind::Bool { default: false },
        requires_restart: false,
    },
    SettingDef {
        key: "location",
        label: "Location",
        description: "Where to show the game activity toggle button",
        kind: SettingKind::Select {
            default: "PANEL",
            options: GAME_ACTIVITY_LOCATION_OPTIONS,
        },
        requires_restart: false,
    },
];

const GAME_ACTIVITY_TOGGLE_SPEC: PluginSpec = PluginSpec {
    id: "gameActivityToggle",
    name: "GameActivityToggle",
    description: "Adds a button next to the mic and deafen button to toggle game activity. Right click it to toggle Spotify activity.",
    authors: &["aerosstube"],
    tags: &["Activity", "Shortcuts"],
    required: false,
    hidden: false,
    requires_restart: true,
    default_enabled: false,
    dependencies: &["_api/userSettings"],
    capabilities: HookCaps::DYNAMIC_THEME.union(HookCaps::LOCAL_STORE),
    settings: GAME_ACTIVITY_TOGGLE_SETTINGS,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GameActivityState {
    pub show_current_game: bool,
    pub show_spotify_activity: bool,
}

static GAME_ACTIVITY_STATE: LazyLock<RwLock<GameActivityState>> = LazyLock::new(|| {
    RwLock::new(GameActivityState {
        show_current_game: true,
        show_spotify_activity: true,
    })
});

/// Toggles local game activity visibility (left-click behavior) and returns the updated state.
pub fn toggle_game_activity() -> GameActivityState {
    if let Ok(mut st) = GAME_ACTIVITY_STATE.write() {
        st.show_current_game = !st.show_current_game;
        *st
    } else {
        GameActivityState {
            show_current_game: true,
            show_spotify_activity: true,
        }
    }
}

/// Toggles local Spotify activity visibility (right-click behavior) and returns the updated state.
pub fn toggle_spotify_activity() -> GameActivityState {
    if let Ok(mut st) = GAME_ACTIVITY_STATE.write() {
        st.show_spotify_activity = !st.show_spotify_activity;
        *st
    } else {
        GameActivityState {
            show_current_game: true,
            show_spotify_activity: true,
        }
    }
}

/// Returns whether the legacy controller icon should be rendered (honors `oldIcon` and legacy `oldGameActivity`).
pub fn game_activity_uses_old_icon(ctx: &PluginContext<'_>) -> bool {
    ctx.bool("oldIcon")
        || ctx
            .config
            .plugin_setting_bool(ctx.spec.id, "oldGameActivity", false)
}

struct GameActivityTogglePlugin;

impl NativePlugin for GameActivityTogglePlugin {
    fn spec(&self) -> &'static PluginSpec {
        &GAME_ACTIVITY_TOGGLE_SPEC
    }

    fn on_enable(&self, ctx: &PluginContext<'_>) {
        self.sync_theme(ctx);
        let st = GAME_ACTIVITY_STATE
            .read()
            .map(|s| *s)
            .unwrap_or(GameActivityState {
                show_current_game: true,
                show_spotify_activity: true,
            });
        ctx.save_store(&json!({
            "showCurrentGame": st.show_current_game,
            "showSpotifyActivity": st.show_spotify_activity,
            "oldIcon": game_activity_uses_old_icon(ctx),
            "location": ctx.str("location"),
        }));
    }

    fn on_settings_changed(&self, ctx: &PluginContext<'_>) {
        self.on_enable(ctx);
    }

    fn dynamic_css(&self, ctx: &PluginContext<'_>) -> Option<String> {
        let old_icon = if game_activity_uses_old_icon(ctx) { 1 } else { 0 };
        let loc = match ctx.str("location") {
            "TOOLBOX" => "toolbox",
            _ => "panel",
        };
        Some(format!(
            "/* Phencord: GameActivityToggle (location={loc}, oldIcon={old_icon}) */\n\
             :root {{\n\
               --phencord-game-toggle-old-icon: {old_icon};\n\
               --phencord-game-toggle-location: \"{loc}\";\n\
             }}\n\
             [class*=\"accountPanel\"] .phencord-game-activity-btn {{ display: inline-flex; }}\n"
        ))
    }
}

// ============================================================================
// 14. IgnoreActivities
// ============================================================================

const IGNORE_LIST_MODE_OPTIONS: &[SelectChoice] = &[
    SelectChoice {
        label: "Whitelist",
        value: "0",
    },
    SelectChoice {
        label: "Blacklist",
        value: "1",
    },
];

const IGNORE_ACTIVITIES_SETTINGS: &[SettingDef] = &[
    SettingDef {
        key: "importCustomRPC",
        label: "Import Custom RPC",
        description: "",
        kind: SettingKind::Bool { default: false },
        requires_restart: false,
    },
    SettingDef {
        key: "listMode",
        label: "List Mode",
        description: "Change the mode of the filter list",
        kind: SettingKind::Select {
            default: "0",
            options: IGNORE_LIST_MODE_OPTIONS,
        },
        requires_restart: false,
    },
    SettingDef {
        key: "idsList",
        label: "Ids List",
        description: "",
        kind: SettingKind::String {
            default: "",
            placeholder: "Comma-separated application IDs",
        },
        requires_restart: false,
    },
    SettingDef {
        key: "ignorePlaying",
        label: "Ignore Playing",
        description: "Ignore all playing activities (These are usually game and RPC activities)",
        kind: SettingKind::Bool { default: false },
        requires_restart: false,
    },
    SettingDef {
        key: "ignoreStreaming",
        label: "Ignore Streaming",
        description: "Ignore all streaming activities",
        kind: SettingKind::Bool { default: false },
        requires_restart: false,
    },
    SettingDef {
        key: "ignoreListening",
        label: "Ignore Listening",
        description: "Ignore all listening activities (These are usually Spotify activities)",
        kind: SettingKind::Bool { default: false },
        requires_restart: false,
    },
    SettingDef {
        key: "ignoreWatching",
        label: "Ignore Watching",
        description: "Ignore all watching activities",
        kind: SettingKind::Bool { default: false },
        requires_restart: false,
    },
    SettingDef {
        key: "ignoreCompeting",
        label: "Ignore Competing",
        description: "Ignore all competing activities (These are normally special game activities)",
        kind: SettingKind::Bool { default: false },
        requires_restart: false,
    },
    SettingDef {
        key: "ignoredActivities",
        label: "Ignored Activities",
        description: "",
        kind: SettingKind::String {
            default: "[]",
            placeholder: "JSON array of ignored activity IDs or names",
        },
        requires_restart: false,
    },
];

const IGNORE_ACTIVITIES_SPEC: PluginSpec = PluginSpec {
    id: "ignoreActivities",
    name: "IgnoreActivities",
    description: "Ignore activities from showing up on your status ONLY. You can configure which ones are specifically ignored from the Registered Games and Activities tabs, or use the general settings below",
    authors: &["aerosstube"],
    tags: &["Activity", "Privacy", "Customisation"],
    required: false,
    hidden: false,
    requires_restart: true,
    default_enabled: false,
    dependencies: &["_api/userSettings"],
    capabilities: HookCaps::LOCAL_STORE,
    settings: IGNORE_ACTIVITIES_SETTINGS,
};

fn parse_ignored_activities_set(ctx: &PluginContext<'_>) -> HashSet<String> {
    let mut set = HashSet::new();
    let raw_val = ctx
        .config
        .plugin_settings
        .get(ctx.spec.id)
        .and_then(|m| m.get("ignoredActivities"));

    if let Some(Value::Array(arr)) = raw_val {
        for item in arr {
            collect_ignored_entry(item, &mut set);
        }
        return set;
    }

    let raw_str = ctx.str("ignoredActivities").trim();
    if raw_str.is_empty() || raw_str == "[]" {
        return set;
    }
    if let Ok(Value::Array(arr)) = serde_json::from_str::<Value>(raw_str) {
        for item in arr {
            collect_ignored_entry(&item, &mut set);
        }
    } else {
        for entry in parse_id_list(raw_str) {
            set.insert(entry.to_ascii_lowercase());
        }
    }
    set
}

fn collect_ignored_entry(item: &Value, set: &mut HashSet<String>) {
    if let Some(s) = item.as_str() {
        let t = s.trim();
        if !t.is_empty() {
            set.insert(t.to_ascii_lowercase());
        }
    } else if let Some(obj) = item.as_object() {
        for field in ["id", "application_id", "name"] {
            if let Some(s) = obj.get(field).and_then(Value::as_str) {
                let t = s.trim();
                if !t.is_empty() {
                    set.insert(t.to_ascii_lowercase());
                }
            }
        }
    }
}

/// Evaluates whether a Discord activity payload should be hidden from the user's status.
pub fn should_ignore_activity(activity: &Value, ctx: &PluginContext<'_>) -> bool {
    let act_type = activity.get("type").and_then(Value::as_u64).unwrap_or(0);
    let type_ignored = match act_type {
        0 => ctx.bool("ignorePlaying"),
        1 => ctx.bool("ignoreStreaming"),
        2 => ctx.bool("ignoreListening"),
        3 => ctx.bool("ignoreWatching"),
        5 => ctx.bool("ignoreCompeting"),
        _ => false,
    };
    if type_ignored {
        return true;
    }

    let app_id = activity
        .get("application_id")
        .or_else(|| activity.get("id"))
        .and_then(Value::as_str)
        .map(|s| s.trim().to_ascii_lowercase())
        .unwrap_or_default();
    let name = activity
        .get("name")
        .and_then(Value::as_str)
        .map(|s| s.trim().to_ascii_lowercase())
        .unwrap_or_default();

    let ignored_set = parse_ignored_activities_set(ctx);
    if (!app_id.is_empty() && ignored_set.contains(&app_id))
        || (!name.is_empty() && ignored_set.contains(&name))
    {
        return true;
    }

    let ids_list: HashSet<String> = parse_id_list(ctx.str("idsList"))
        .into_iter()
        .map(|s| s.to_ascii_lowercase())
        .collect();
    if ids_list.is_empty() {
        return false;
    }

    let in_list = (!app_id.is_empty() && ids_list.contains(&app_id))
        || (!name.is_empty() && ids_list.contains(&name));
    let mode = read_select_setting(ctx, "listMode", "0");
    match mode.trim() {
        "1" => in_list,  // Blacklist: ignore listed items
        _ => !in_list,   // Whitelist: ignore everything not in list
    }
}

/// Filters a slice of Discord activity payloads using `IgnoreActivities` settings.
pub fn filter_activities(activities: &[Value], ctx: &PluginContext<'_>) -> Vec<Value> {
    activities
        .iter()
        .filter(|act| !should_ignore_activity(act, ctx))
        .cloned()
        .collect()
}

struct IgnoreActivitiesPlugin;

impl NativePlugin for IgnoreActivitiesPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &IGNORE_ACTIVITIES_SPEC
    }

    fn on_enable(&self, ctx: &PluginContext<'_>) {
        ctx.save_store(&json!({
            "listMode": read_select_setting(ctx, "listMode", "0"),
            "importCustomRPC": ctx.bool("importCustomRPC"),
        }));
    }

    fn on_settings_changed(&self, ctx: &PluginContext<'_>) {
        self.on_enable(ctx);
    }
}

// ============================================================================
// 15. MusicRichPresence
// ============================================================================

const MUSIC_BACKEND_OPTIONS: &[SelectChoice] = &[
    SelectChoice {
        label: "Last.FM",
        value: "lastfm",
    },
    SelectChoice {
        label: "ListenBrainz",
        value: "listenbrainz",
    },
    SelectChoice {
        label: "ListenBrainz Compatible (self-hosted)",
        value: "listenbrainz-compatible",
    },
];

const MUSIC_STATUS_DISPLAY_OPTIONS: &[SelectChoice] = &[
    SelectChoice {
        label: "Don't show (shows generic listening message)",
        value: "off",
    },
    SelectChoice {
        label: "Show artist name",
        value: "artist",
    },
    SelectChoice {
        label: "Show track name",
        value: "track",
    },
];

const MUSIC_NAME_FORMAT_OPTIONS: &[SelectChoice] = &[
    SelectChoice {
        label: "Use custom status name",
        value: "status-name",
    },
    SelectChoice {
        label: "Use music service name (falls back to custom status text)",
        value: "service-name",
    },
    SelectChoice {
        label: "Use format 'artist - song'",
        value: "artist-first",
    },
    SelectChoice {
        label: "Use format 'song - artist'",
        value: "song-first",
    },
    SelectChoice {
        label: "Use artist name only",
        value: "artist",
    },
    SelectChoice {
        label: "Use song name only",
        value: "song",
    },
    SelectChoice {
        label: "Use album name (falls back to custom status text if song has no album)",
        value: "album",
    },
];

const MUSIC_MISSING_ART_OPTIONS: &[SelectChoice] = &[
    SelectChoice {
        label: "Use large scrobbler logo",
        value: "logo",
    },
    SelectChoice {
        label: "Use generic placeholder",
        value: "placeholder",
    },
];

const MUSIC_RICH_PRESENCE_SETTINGS: &[SettingDef] = &[
    SettingDef {
        key: "scrobblerBackend",
        label: "Scrobbler Backend",
        description: "The scrobbler backend to use.",
        kind: SettingKind::Select {
            default: "lastfm",
            options: MUSIC_BACKEND_OPTIONS,
        },
        requires_restart: false,
    },
    SettingDef {
        key: "instanceBaseURL",
        label: "Instance Base URL",
        description: "The base url of your ListenBrainz instance.",
        kind: SettingKind::String {
            default: "",
            placeholder: "https://listenbrainz.org",
        },
        requires_restart: false,
    },
    SettingDef {
        key: "instanceAPIBaseUrl",
        label: "Instance API Base Url",
        description: "The base url of your ListenBrainz API.",
        kind: SettingKind::String {
            default: "",
            placeholder: "https://api.listenbrainz.org",
        },
        requires_restart: false,
    },
    SettingDef {
        key: "apiKey",
        label: "API Key",
        description: "Last.fm API key. A Last.fm Pro account is required",
        kind: SettingKind::String {
            default: "",
            placeholder: "Last.fm API key",
        },
        requires_restart: false,
    },
    SettingDef {
        key: "username",
        label: "Username",
        description: "Username",
        kind: SettingKind::String {
            default: "",
            placeholder: "Scrobbler username",
        },
        requires_restart: false,
    },
    SettingDef {
        key: "shareUsername",
        label: "Share Username",
        description: "Show link to scrobbler profile",
        kind: SettingKind::Bool { default: false },
        requires_restart: false,
    },
    SettingDef {
        key: "clickableLinks",
        label: "Clickable Links",
        description: "Make track, artist and album names clickable links",
        kind: SettingKind::Bool { default: true },
        requires_restart: false,
    },
    SettingDef {
        key: "hideWithSpotify",
        label: "Hide With Spotify",
        description: "Hide presence if Spotify is running",
        kind: SettingKind::Bool { default: true },
        requires_restart: false,
    },
    SettingDef {
        key: "hideWithActivity",
        label: "Hide With Activity",
        description: "Hide presence if you have any other presence",
        kind: SettingKind::Bool { default: false },
        requires_restart: false,
    },
    SettingDef {
        key: "statusName",
        label: "Status Name",
        description: "Custom status text. You can use the following variables: {artist} | {album} | {title}",
        kind: SettingKind::String {
            default: "some music",
            placeholder: "some music",
        },
        requires_restart: false,
    },
    SettingDef {
        key: "statusDisplayType",
        label: "Status Display Type",
        description: "Show the track / artist name in the member list",
        kind: SettingKind::Select {
            default: "artist",
            options: MUSIC_STATUS_DISPLAY_OPTIONS,
        },
        requires_restart: false,
    },
    SettingDef {
        key: "nameFormat",
        label: "Name Format",
        description: "Show name of song and artist in status name",
        kind: SettingKind::Select {
            default: "status-name",
            options: MUSIC_NAME_FORMAT_OPTIONS,
        },
        requires_restart: false,
    },
    SettingDef {
        key: "useListeningStatus",
        label: "Use Listening Status",
        description: "Show \"Listening to\" status instead of \"Playing\"",
        kind: SettingKind::Bool { default: false },
        requires_restart: false,
    },
    SettingDef {
        key: "missingArt",
        label: "Missing Art",
        description: "When album or album art is missing",
        kind: SettingKind::Select {
            default: "logo",
            options: MUSIC_MISSING_ART_OPTIONS,
        },
        requires_restart: false,
    },
    SettingDef {
        key: "showLogo",
        label: "Show Scrobbler Logo",
        description: "Show the scrobbler service logo by the album cover",
        kind: SettingKind::Bool { default: true },
        requires_restart: false,
    },
    SettingDef {
        key: "showAlbumCover",
        label: "Show Album Cover",
        description: "Show album cover. Disabling this will display a placeholder. Useful if your music has inappropriate art",
        kind: SettingKind::Bool { default: true },
        requires_restart: false,
    },
];

const MUSIC_RICH_PRESENCE_SPEC: PluginSpec = PluginSpec {
    id: "musicRichPresence",
    name: "MusicRichPresence",
    description: "Rich Presence for Last.FM/Listenbrainz",
    authors: &["aerosstube"],
    tags: &["Activity", "Media"],
    required: false,
    hidden: false,
    requires_restart: false,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps::LOCAL_STORE,
    settings: MUSIC_RICH_PRESENCE_SETTINGS,
};

#[derive(Clone, Debug, Default)]
pub struct MusicTrackInfo {
    pub title: String,
    pub artist: String,
    pub album: String,
    pub track_url: Option<String>,
    pub artist_url: Option<String>,
    pub album_url: Option<String>,
    pub album_art_url: Option<String>,
    pub service_name: Option<String>,
}

fn percent_encode_path_segment(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for &b in raw.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Single-pass template expansion for `{artist}`, `{album}`, and `{title}` (never re-scans
/// substituted track metadata).
fn expand_music_status_template(template: &str, artist: &str, album: &str, title: &str) -> String {
    let mut out = String::with_capacity(template.len().min(256));
    let mut rest = template;
    while !rest.is_empty() && out.len() < 256 {
        if let Some(after) = rest.strip_prefix("{artist}") {
            out.push_str(artist);
            rest = after;
        } else if let Some(after) = rest.strip_prefix("{album}") {
            out.push_str(album);
            rest = after;
        } else if let Some(after) = rest.strip_prefix("{title}") {
            out.push_str(title);
            rest = after;
        } else if let Some(ch) = rest.chars().next() {
            out.push(ch);
            rest = &rest[ch.len_utf8()..];
        } else {
            break;
        }
    }
    sanitize_rpc_text(&out, 128)
}

/// Resolves the scrobbler profile URL and API base URL from `MusicRichPresence` settings.
pub fn resolve_music_backend_urls(ctx: &PluginContext<'_>) -> (String, String, &'static str) {
    let backend = ctx.str("scrobblerBackend");
    let username = ctx.str("username").trim();
    let encoded_user = percent_encode_path_segment(username);
    match backend {
        "listenbrainz" => {
            let profile = if encoded_user.is_empty() {
                String::new()
            } else {
                format!("https://listenbrainz.org/user/{encoded_user}")
            };
            (
                profile,
                "https://api.listenbrainz.org/1".to_owned(),
                "ListenBrainz",
            )
        }
        "listenbrainz-compatible" => {
            let base = ctx.str("instanceBaseURL").trim().trim_end_matches('/');
            let api_base = ctx.str("instanceAPIBaseUrl").trim().trim_end_matches('/');
            let effective_base = if is_valid_http_url(base) {
                base
            } else {
                "https://listenbrainz.org"
            };
            let effective_api = if is_valid_http_url(api_base) {
                api_base.to_owned()
            } else {
                format!("{effective_base}/1")
            };
            let profile = if encoded_user.is_empty() {
                String::new()
            } else {
                format!("{effective_base}/user/{encoded_user}")
            };
            (profile, effective_api, "ListenBrainz")
        }
        _ => {
            let profile = if encoded_user.is_empty() {
                String::new()
            } else {
                format!("https://www.last.fm/user/{encoded_user}")
            };
            (
                profile,
                "https://ws.audioscrobbler.com/2.0/".to_owned(),
                "Last.fm",
            )
        }
    }
}

/// Builds a Discord Rich Presence activity JSON payload for a currently scrobbling track,
/// honoring all 16 `MusicRichPresence` settings.
pub fn build_music_rich_presence(
    track: &MusicTrackInfo,
    spotify_running: bool,
    other_activity_running: bool,
    ctx: &PluginContext<'_>,
) -> Option<Value> {
    if spotify_running && ctx.bool("hideWithSpotify") {
        return None;
    }
    if other_activity_running && ctx.bool("hideWithActivity") {
        return None;
    }

    let title = track.title.trim();
    let artist = track.artist.trim();
    let album = track.album.trim();
    if title.is_empty() {
        return None;
    }

    let (profile_url, _api_endpoint, backend_label) = resolve_music_backend_urls(ctx);
    let backend_key = ctx.str("scrobblerBackend");
    let custom_status_raw = ctx.str("statusName");
    let custom_status = expand_music_status_template(custom_status_raw, artist, album, title);
    let custom_status = if custom_status.is_empty() {
        "some music".to_owned()
    } else {
        custom_status
    };

    let activity_name = match ctx.str("nameFormat") {
        "service-name" => track
            .service_name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| custom_status.clone()),
        "artist-first" => {
            if artist.is_empty() {
                title.to_owned()
            } else {
                format!("{artist} - {title}")
            }
        }
        "song-first" => {
            if artist.is_empty() {
                title.to_owned()
            } else {
                format!("{title} - {artist}")
            }
        }
        "artist" => {
            if artist.is_empty() {
                custom_status.clone()
            } else {
                artist.to_owned()
            }
        }
        "song" => title.to_owned(),
        "album" => {
            if album.is_empty() {
                custom_status.clone()
            } else {
                album.to_owned()
            }
        }
        _ => custom_status.clone(),
    };

    let activity_type: u8 = if ctx.bool("useListeningStatus") { 2 } else { 0 };
    let status_display_type: u8 = match ctx.str("statusDisplayType") {
        "off" => 0,
        "track" => 2,
        _ => 1, // "artist"
    };

    let mut assets = Map::new();
    let logo_asset = if backend_key == "lastfm" {
        "lastfm_logo"
    } else {
        "listenbrainz_logo"
    };
    let large_image = if ctx.bool("showAlbumCover") {
        if let Some(url) = track.album_art_url.as_deref().filter(|u| is_valid_http_url(u)) {
            url.to_owned()
        } else if ctx.str("missingArt") == "placeholder" {
            "music_placeholder".to_owned()
        } else {
            logo_asset.to_owned()
        }
    } else {
        "music_placeholder".to_owned()
    };
    assets.insert("large_image".to_owned(), Value::String(large_image));
    if !album.is_empty() {
        assets.insert("large_text".to_owned(), Value::String(album.to_owned()));
    }
    if ctx.bool("showLogo") {
        assets.insert("small_image".to_owned(), Value::String(logo_asset.to_owned()));
        assets.insert("small_text".to_owned(), Value::String(backend_label.to_owned()));
    }

    let clickable = ctx.bool("clickableLinks");
    let mut buttons: Vec<Value> = Vec::new();
    let mut button_urls: Vec<Value> = Vec::new();
    if ctx.bool("shareUsername") && is_valid_http_url(&profile_url) {
        buttons.push(Value::String(format!("View {backend_label} Profile")));
        button_urls.push(Value::String(profile_url));
    }
    if clickable {
        if let Some(t_url) = track.track_url.as_deref().filter(|u| is_valid_http_url(u)) {
            buttons.push(Value::String("View Track".to_owned()));
            button_urls.push(Value::String(t_url.to_owned()));
        }
    }

    let mut activity = Map::new();
    activity.insert(
        "application_id".to_owned(),
        Value::String("1108588077900898414".to_owned()),
    );
    activity.insert("name".to_owned(), Value::String(activity_name));
    activity.insert("type".to_owned(), Value::from(activity_type));
    activity.insert(
        "status_display_type".to_owned(),
        Value::from(status_display_type),
    );
    activity.insert("details".to_owned(), Value::String(title.to_owned()));
    if !artist.is_empty() {
        activity.insert("state".to_owned(), Value::String(artist.to_owned()));
    }
    if clickable {
        if let Some(u) = track.track_url.as_deref().filter(|u| is_valid_http_url(u)) {
            activity.insert("details_url".to_owned(), Value::String(u.to_owned()));
        }
        if let Some(u) = track.artist_url.as_deref().filter(|u| is_valid_http_url(u)) {
            activity.insert("state_url".to_owned(), Value::String(u.to_owned()));
        }
        if let Some(u) = track.album_url.as_deref().filter(|u| is_valid_http_url(u)) {
            assets.insert("large_url".to_owned(), Value::String(u.to_owned()));
        }
    }
    activity.insert("assets".to_owned(), Value::Object(assets));
    if !buttons.is_empty() {
        activity.insert("buttons".to_owned(), Value::Array(buttons));
        activity.insert(
            "metadata".to_owned(),
            json!({
                "button_urls": button_urls,
            }),
        );
    }

    Some(Value::Object(activity))
}

struct MusicRichPresencePlugin;

impl NativePlugin for MusicRichPresencePlugin {
    fn spec(&self) -> &'static PluginSpec {
        &MUSIC_RICH_PRESENCE_SPEC
    }

    fn on_enable(&self, ctx: &PluginContext<'_>) {
        let (_, api_endpoint, backend_label) = resolve_music_backend_urls(ctx);
        ctx.save_store(&json!({
            "backend": backend_label,
            "apiEndpoint": api_endpoint,
            "useListeningStatus": ctx.bool("useListeningStatus"),
            "nameFormat": ctx.str("nameFormat"),
        }));
    }

    fn on_settings_changed(&self, ctx: &PluginContext<'_>) {
        self.on_enable(ctx);
    }
}

// ============================================================================
// 16. PauseInvitesForever
// ============================================================================

const PAUSE_INVITES_FOREVER_SPEC: PluginSpec = PluginSpec {
    id: "pauseInvitesForever",
    name: "PauseInvitesForever",
    description: "Brings back the option to pause invites indefinitely that stupit Discord removed.",
    authors: &["aerosstube"],
    tags: &["Servers"],
    required: false,
    hidden: false,
    requires_restart: true,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps::DYNAMIC_THEME,
    settings: &[],
};

/// Builds a Discord guild PATCH payload toggling the `INVITES_DISABLED` feature flag cleanly.
pub fn build_pause_invites_payload(existing_features: &[&str], pause: bool) -> Value {
    let mut features: Vec<String> = existing_features
        .iter()
        .map(|s| (*s).to_owned())
        .filter(|s| s != "INVITES_DISABLED")
        .collect();
    if pause {
        features.push("INVITES_DISABLED".to_owned());
    }
    json!({ "features": features })
}

struct PauseInvitesForeverPlugin;

impl NativePlugin for PauseInvitesForeverPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &PAUSE_INVITES_FOREVER_SPEC
    }

    fn dynamic_css(&self, _ctx: &PluginContext<'_>) -> Option<String> {
        Some(
            "/* Phencord: PauseInvitesForever */\n\
             :root { --phencord-pause-invites-forever: 1; }\n"
                .to_owned(),
        )
    }
}

// ============================================================================
// 17. PermissionFreeWill
// ============================================================================

const PERMISSION_FREE_WILL_SETTINGS: &[SettingDef] = &[
    SettingDef {
        key: "lockout",
        label: "Lockout",
        description: "Bypass the permission lockout prevention (\"Pretty sure you don't want to do this\")",
        kind: SettingKind::Bool { default: true },
        requires_restart: true,
    },
    SettingDef {
        key: "onboarding",
        label: "Onboarding",
        description: "Bypass the onboarding requirements (\"Making this change will make your server incompatible [...]\")",
        kind: SettingKind::Bool { default: true },
        requires_restart: true,
    },
];

const PERMISSION_FREE_WILL_SPEC: PluginSpec = PluginSpec {
    id: "permissionFreeWill",
    name: "PermissionFreeWill",
    description: "Disables the client-side restrictions for channel permission management.",
    authors: &["aerosstube"],
    tags: &["Servers", "Roles"],
    required: false,
    hidden: false,
    requires_restart: true,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps::DYNAMIC_THEME,
    settings: PERMISSION_FREE_WILL_SETTINGS,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PermissionEditorUiPolicy {
    pub suppress_lockout_prompt: bool,
    pub suppress_onboarding_prompt: bool,
}

/// Evaluates client-side UI prompt preferences for channel permission editing.
pub fn permission_editor_ui_policy(ctx: &PluginContext<'_>) -> PermissionEditorUiPolicy {
    PermissionEditorUiPolicy {
        suppress_lockout_prompt: ctx.bool("lockout"),
        suppress_onboarding_prompt: ctx.bool("onboarding"),
    }
}

struct PermissionFreeWillPlugin;

impl NativePlugin for PermissionFreeWillPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &PERMISSION_FREE_WILL_SPEC
    }

    fn dynamic_css(&self, ctx: &PluginContext<'_>) -> Option<String> {
        let policy = permission_editor_ui_policy(ctx);
        let lockout = usize::from(policy.suppress_lockout_prompt);
        let onboarding = usize::from(policy.suppress_onboarding_prompt);
        Some(format!(
            "/* Phencord: PermissionFreeWill (lockout={lockout}, onboarding={onboarding}) */\n\
             :root {{\n\
               --phencord-perm-freewill-lockout: {lockout};\n\
               --phencord-perm-freewill-onboarding: {onboarding};\n\
             }}\n"
        ))
    }
}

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
    requires_restart: true,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps::DYNAMIC_THEME,
    settings: PERMISSIONS_VIEWER_SETTINGS,
};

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

struct PermissionsViewerPlugin;

impl NativePlugin for PermissionsViewerPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &PERMISSIONS_VIEWER_SPEC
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

// ============================================================================
// 19. ReactErrorDecoder
// ============================================================================

const REACT_ERROR_DECODER_SPEC: PluginSpec = PluginSpec {
    id: "reactErrorDecoder",
    name: "ReactErrorDecoder",
    description: "Replaces \"Minified React Error\" with the actual error.",
    authors: &["aerosstube"],
    tags: &["Developers"],
    required: false,
    hidden: false,
    requires_restart: true,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps::NONE,
    settings: &[],
};

/// Built-in local map of common React production error codes -> human-readable templates.
fn react_error_template(code: u32) -> Option<&'static str> {
    match code {
        31 => Some("Objects are not valid as a React child (found: %s). If you meant to render a collection of children, use an array instead."),
        32 => Some("Unable to find element with ID %s."),
        62 => Some("The `style` prop expects a mapping from style properties to values, not a string."),
        130 => Some("Element type is invalid: expected a string (for built-in components) or a class/function (for composite components) but got: %s.%s"),
        152 => Some("%s(...): Nothing was returned from render. This usually means a return statement is missing."),
        185 => Some("Maximum update depth exceeded. This can happen when a component repeatedly calls setState inside componentWillUpdate or componentDidUpdate."),
        299 => Some("Target container is not a DOM element."),
        300 => Some("Rendered fewer hooks than expected. This may be caused by an accidental early return statement."),
        301 => Some("Too many re-renders. React limits the number of renders to prevent an infinite loop."),
        310 => Some("Rendered more hooks than during the previous render."),
        321 => Some("Invalid hook call. Hooks can only be called inside of the body of a function component."),
        418 => Some("Hydration failed because the initial UI does not match what was rendered on the server."),
        423 => Some("There was an error while hydrating. Because the error happened outside of a Suspense boundary, the entire root will switch to client rendering."),
        425 => Some("Text content does not match server-rendered HTML."),
        _ => None,
    }
}

/// Decodes a `"Minified React error #<CODE>"` message (and optional `args[]=` query args)
/// into its full human-readable React diagnostic text.
pub fn decode_minified_react_error(raw: &str) -> Option<String> {
    let marker = "Minified React error #";
    let start = raw.find(marker)? + marker.len();
    let tail = &raw[start..];
    let digits_len = tail.bytes().take_while(u8::is_ascii_digit).count();
    if digits_len == 0 {
        return None;
    }
    let code: u32 = tail[..digits_len].parse().ok()?;
    let template = react_error_template(code)?;

    let mut args: Vec<String> = Vec::new();
    if let Some(q_idx) = raw.find('?') {
        let query = &raw[q_idx + 1..];
        let query = query.split_whitespace().next().unwrap_or(query);
        for pair in query.split('&') {
            if let Some(val) = pair.strip_prefix("args[]=").or_else(|| pair.strip_prefix("args%5B%5D=")) {
                args.push(percent_decode_simple(val));
            }
        }
    }

    let mut rendered = String::with_capacity(template.len() + 32);
    let mut arg_iter = args.into_iter();
    let mut rest = template;
    while let Some(pos) = rest.find("%s") {
        rendered.push_str(&rest[..pos]);
        rendered.push_str(&arg_iter.next().unwrap_or_else(|| "<unknown>".to_owned()));
        rest = &rest[pos + 2..];
    }
    rendered.push_str(rest);
    Some(format!("React Error #{code}: {rendered}"))
}

fn percent_decode_simple(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(hex) = std::str::from_utf8(&bytes[i + 1..i + 3]) {
                if let Ok(val) = u8::from_str_radix(hex, 16) {
                    out.push(val);
                    i += 3;
                    continue;
                }
            }
        } else if bytes[i] == b'+' {
            out.push(b' ');
            i += 1;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

struct ReactErrorDecoderPlugin;

impl NativePlugin for ReactErrorDecoderPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &REACT_ERROR_DECODER_SPEC
    }
}

// ============================================================================
// 20. ServerInfo
// ============================================================================

const SERVER_INFO_SPEC: PluginSpec = PluginSpec {
    id: "serverInfo",
    name: "ServerInfo",
    description: "Allows you to view info about a server",
    authors: &["aerosstube"],
    tags: &["Servers", "Utility"],
    required: false,
    hidden: false,
    requires_restart: false,
    default_enabled: false,
    dependencies: &["_api/dynamicImageModalApi"],
    capabilities: HookCaps::DYNAMIC_THEME,
    settings: &[],
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServerInfoSummary {
    pub id: String,
    pub name: String,
    pub owner_id: Option<String>,
    pub created_at_ms: Option<u64>,
    pub verification_level: &'static str,
    pub boost_tier: u64,
    pub boost_count: u64,
    pub member_count: u64,
    pub channel_count: usize,
    pub role_count: usize,
    pub emoji_count: usize,
    pub icon_url: Option<String>,
    pub banner_url: Option<String>,
    pub features: Vec<String>,
}

/// Formats structured guild metadata for the ServerInfo inspection modal.
pub fn extract_server_info(guild: &Value) -> Option<ServerInfoSummary> {
    let id = validate_snowflake(guild.get("id").and_then(Value::as_str)?)?.to_owned();
    let name = guild
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or("Unknown Server")
        .to_owned();
    let owner_id = guild
        .get("owner_id")
        .and_then(Value::as_str)
        .and_then(validate_snowflake)
        .map(str::to_owned);
    let created_at_ms = snowflake_timestamp_ms(&id);
    let verification_level = match guild.get("verification_level").and_then(Value::as_u64).unwrap_or(0) {
        1 => "Low",
        2 => "Medium",
        3 => "High",
        4 => "Highest",
        _ => "None",
    };
    let boost_tier = guild.get("premium_tier").and_then(Value::as_u64).unwrap_or(0);
    let boost_count = guild
        .get("premium_subscription_count")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let member_count = guild
        .get("member_count")
        .or_else(|| guild.get("approximate_member_count"))
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let channel_count = guild
        .get("channels")
        .and_then(Value::as_array)
        .map(Vec::len)
        .unwrap_or(0);
    let role_count = guild
        .get("roles")
        .and_then(Value::as_array)
        .map(Vec::len)
        .unwrap_or(0);
    let emoji_count = guild
        .get("emojis")
        .and_then(Value::as_array)
        .map(Vec::len)
        .unwrap_or(0);

    let icon_url = guild
        .get("icon")
        .and_then(Value::as_str)
        .filter(|h| !h.is_empty() && h.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'))
        .map(|h| {
            let ext = if h.starts_with("a_") { "gif" } else { "png" };
            format!("https://cdn.discordapp.com/icons/{id}/{h}.{ext}?size=1024")
        });
    let banner_url = guild
        .get("banner")
        .and_then(Value::as_str)
        .filter(|h| !h.is_empty() && h.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'))
        .map(|h| {
            let ext = if h.starts_with("a_") { "gif" } else { "png" };
            format!("https://cdn.discordapp.com/banners/{id}/{h}.{ext}?size=1024")
        });
    let features = guild
        .get("features")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();

    Some(ServerInfoSummary {
        id,
        name,
        owner_id,
        created_at_ms,
        verification_level,
        boost_tier,
        boost_count,
        member_count,
        channel_count,
        role_count,
        emoji_count,
        icon_url,
        banner_url,
        features,
    })
}

struct ServerInfoPlugin;

impl NativePlugin for ServerInfoPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &SERVER_INFO_SPEC
    }

    fn dynamic_css(&self, _ctx: &PluginContext<'_>) -> Option<String> {
        Some(
            "/* Phencord: ServerInfo */\n\
             .phencord-serverinfo-grid {\n\
               display: grid;\n\
               grid-template-columns: repeat(2, minmax(0, 1fr));\n\
               gap: 12px;\n\
             }\n"
            .to_owned(),
        )
    }
}

// ============================================================================
// 21. ShowHiddenChannels
// ============================================================================

const CHANNEL_FILTER_OPTIONS: &[SelectChoice] = &[
    SelectChoice {
        label: "All hidden channels",
        value: "0",
    },
    SelectChoice {
        label: "Only voice and stage channels",
        value: "1",
    },
    SelectChoice {
        label: "Only voice and stage channels with users connected",
        value: "2",
    },
];

const SHOW_MODE_OPTIONS: &[SelectChoice] = &[
    SelectChoice {
        label: "Plain style with Lock Icon instead",
        value: "0",
    },
    SelectChoice {
        label: "Muted style with hidden eye icon on the right",
        value: "1",
    },
];

const SHOW_HIDDEN_CHANNELS_SETTINGS: &[SettingDef] = &[
    SettingDef {
        key: "channelFilter",
        label: "Channel Filter",
        description: "Which hidden channels to show. Other hidden channels only show their name and topic if Discord didn't hide them, but in voice channels you can still see who's connected.",
        kind: SettingKind::Select {
            default: "0",
            options: CHANNEL_FILTER_OPTIONS,
        },
        requires_restart: true,
    },
    SettingDef {
        key: "showMode",
        label: "Show Mode",
        description: "The mode used to display hidden channels.",
        kind: SettingKind::Select {
            default: "0",
            options: SHOW_MODE_OPTIONS,
        },
        requires_restart: true,
    },
];

const SHOW_HIDDEN_CHANNELS_SPEC: PluginSpec = PluginSpec {
    id: "showHiddenChannels",
    name: "ShowHiddenChannels",
    description: "Shows hidden channels. Discord heavily limited this functionality. More info in the plugin settings.",
    authors: &["aerosstube"],
    tags: &["Servers", "Utility"],
    required: false,
    hidden: false,
    requires_restart: true,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps::DYNAMIC_THEME,
    settings: SHOW_HIDDEN_CHANNELS_SETTINGS,
};

/// Evaluates whether a locked/hidden channel should be displayed in the channel sidebar
/// according to `channelFilter` (Discord channel types: 2 = GuildVoice, 13 = GuildStageVoice).
pub fn should_show_hidden_channel(
    channel_type: u8,
    connected_users: usize,
    ctx: &PluginContext<'_>,
) -> bool {
    let is_voice_or_stage = matches!(channel_type, 2 | 13);
    match read_select_setting(ctx, "channelFilter", "0").trim() {
        "1" => is_voice_or_stage,
        "2" => is_voice_or_stage && connected_users > 0,
        _ => true,
    }
}

struct ShowHiddenChannelsPlugin;

impl NativePlugin for ShowHiddenChannelsPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &SHOW_HIDDEN_CHANNELS_SPEC
    }

    fn dynamic_css(&self, ctx: &PluginContext<'_>) -> Option<String> {
        let mode = read_select_setting(ctx, "showMode", "0");
        let filter = match read_select_setting(ctx, "channelFilter", "0").trim() {
            "1" => "1",
            "2" => "2",
            _ => "0",
        };
        if mode.trim() == "1" {
            Some(format!(
                "/* Phencord: ShowHiddenChannels (mode=muted, filter={filter}) */\n\
                 :root {{ --phencord-shc-filter: {filter}; --phencord-shc-mode: 1; }}\n\
                 .phencord-hidden-channel {{ opacity: 0.55; }}\n"
            ))
        } else {
            Some(format!(
                "/* Phencord: ShowHiddenChannels (mode=lock, filter={filter}) */\n\
                 :root {{ --phencord-shc-filter: {filter}; --phencord-shc-mode: 0; }}\n\
                 .phencord-hidden-channel {{ opacity: 1; }}\n"
            ))
        }
    }
}

// ============================================================================
// 22. ShowHiddenThings
// ============================================================================

const SHOW_HIDDEN_THINGS_SETTINGS: &[SettingDef] = &[
    SettingDef {
        key: "showTimeouts",
        label: "Show Timeouts",
        description: "Show member timeout icons in chat.",
        kind: SettingKind::Bool { default: true },
        requires_restart: true,
    },
    SettingDef {
        key: "showInvitesPaused",
        label: "Show Invites Paused",
        description: "Show the invites paused tooltip in the server list.",
        kind: SettingKind::Bool { default: true },
        requires_restart: true,
    },
    SettingDef {
        key: "showModView",
        label: "Show Mod View",
        description: "Show the member mod view context menu item in all servers.",
        kind: SettingKind::Bool { default: true },
        requires_restart: true,
    },
];

const SHOW_HIDDEN_THINGS_SPEC: PluginSpec = PluginSpec {
    id: "showHiddenThings",
    name: "ShowHiddenThings",
    description: "Displays various hidden & moderator-only things regardless of permissions.",
    authors: &["aerosstube"],
    tags: &["Servers", "Utility"],
    required: false,
    hidden: false,
    requires_restart: true,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps::DYNAMIC_THEME,
    settings: SHOW_HIDDEN_THINGS_SETTINGS,
};

struct ShowHiddenThingsPlugin;

impl NativePlugin for ShowHiddenThingsPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &SHOW_HIDDEN_THINGS_SPEC
    }

    fn dynamic_css(&self, ctx: &PluginContext<'_>) -> Option<String> {
        let timeouts = usize::from(ctx.bool("showTimeouts"));
        let invites = usize::from(ctx.bool("showInvitesPaused"));
        let mod_view = usize::from(ctx.bool("showModView"));
        Some(format!(
            "/* Phencord: ShowHiddenThings */\n\
             :root {{\n\
               --phencord-show-timeouts: {timeouts};\n\
               --phencord-show-invites-paused: {invites};\n\
               --phencord-show-mod-view: {mod_view};\n\
             }}\n"
        ))
    }
}

// ============================================================================
// 23. ShowTimeoutDuration (ISO-8601 Parser & Remaining Duration Formatter)
// ============================================================================

const TIMEOUT_DISPLAY_STYLE_OPTIONS: &[SelectChoice] = &[
    SelectChoice {
        label: "In the Tooltip",
        value: "tooltip",
    },
    SelectChoice {
        label: "Next to the timeout icon",
        value: "ssalggnikool",
    },
];

const SHOW_TIMEOUT_DURATION_SETTINGS: &[SettingDef] = &[SettingDef {
    key: "displayStyle",
    label: "Display Style",
    description: "How to display the timeout duration",
    kind: SettingKind::Select {
        default: "ssalggnikool",
        options: TIMEOUT_DISPLAY_STYLE_OPTIONS,
    },
    requires_restart: false,
}];

const SHOW_TIMEOUT_DURATION_SPEC: PluginSpec = PluginSpec {
    id: "showTimeoutDuration",
    name: "ShowTimeoutDuration",
    description: "Shows how much longer a user's timeout will last, either in the timeout icon tooltip or next to it",
    authors: &["aerosstube"],
    tags: &["Servers", "Utility"],
    required: false,
    hidden: false,
    requires_restart: true,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps::INCOMING_MESSAGE.union(HookCaps::DYNAMIC_THEME),
    settings: SHOW_TIMEOUT_DURATION_SETTINGS,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TimeoutDurationInfo {
    pub until: String,
    pub remaining_secs: u64,
    pub formatted: String,
    pub display_style: String,
}

const MAX_TIMEOUT_CACHE_ENTRIES: usize = 512;

#[derive(Default)]
struct TimeoutCacheState {
    entries: HashMap<String, TimeoutDurationInfo>,
    order: VecDeque<String>,
}

impl TimeoutCacheState {
    fn insert(&mut self, uid: String, info: TimeoutDurationInfo) {
        if !self.entries.contains_key(&uid) {
            while self.entries.len() >= MAX_TIMEOUT_CACHE_ENTRIES {
                if let Some(oldest) = self.order.pop_front() {
                    self.entries.remove(&oldest);
                } else {
                    self.entries.clear();
                    break;
                }
            }
            self.order.push_back(uid.clone());
        }
        self.entries.insert(uid, info);
    }

    fn clear(&mut self) {
        self.entries.clear();
        self.order.clear();
    }
}

static TIMEOUT_CACHE: LazyLock<RwLock<TimeoutCacheState>> =
    LazyLock::new(|| RwLock::new(TimeoutCacheState::default()));

fn is_leap_year(year: i64) -> bool {
    (year % 4 == 0 && year % 100 != 0) || (year % 400 == 0)
}

fn days_in_month(year: i64, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if is_leap_year(year) {
                29
            } else {
                28
            }
        }
        _ => 0,
    }
}

/// Converts a validated Gregorian `(year, month, day)` to days since `1970-01-01`.
fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400) as u64;
    let m = u64::from(month);
    let d = u64::from(day);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + (doe as i64) - 719_468
}

/// Parses an RFC 3339 / ISO-8601 timestamp (e.g. `2026-12-10T01:30:00.000000+00:00` or `...Z`)
/// into UTC Unix epoch seconds without external dependencies.
pub fn parse_iso8601_epoch_secs(ts: &str) -> Option<i64> {
    let s = ts.trim();
    let bytes = s.as_bytes();
    if bytes.len() < 20 {
        return None;
    }
    if bytes.get(4) != Some(&b'-')
        || bytes.get(7) != Some(&b'-')
        || !matches!(bytes.get(10), Some(b'T' | b't' | b' '))
        || bytes.get(13) != Some(&b':')
        || bytes.get(16) != Some(&b':')
    {
        return None;
    }

    let year: i64 = s.get(0..4)?.parse().ok()?;
    let month: u32 = s.get(5..7)?.parse().ok()?;
    let day: u32 = s.get(8..10)?.parse().ok()?;
    let hour: u32 = s.get(11..13)?.parse().ok()?;
    let minute: u32 = s.get(14..16)?.parse().ok()?;
    let second: u32 = s.get(17..19)?.parse().ok()?;

    if !(1..=12).contains(&month)
        || day == 0
        || day > days_in_month(year, month)
        || hour > 23
        || minute > 59
        || second > 59
    {
        return None;
    }

    let mut idx = 19usize;
    if bytes.get(idx) == Some(&b'.') {
        idx += 1;
        let frac_start = idx;
        while idx < bytes.len() && bytes[idx].is_ascii_digit() {
            idx += 1;
        }
        if idx == frac_start {
            return None;
        }
    }

    let tz_tail = s.get(idx..)?;
    let offset_secs: i64 = if tz_tail.eq_ignore_ascii_case("Z") {
        0
    } else {
        let sign_byte = tz_tail.as_bytes().first().copied()?;
        let sign: i64 = match sign_byte {
            b'+' => 1,
            b'-' => -1,
            _ => return None,
        };
        let rest = &tz_tail[1..];
        let (tz_h, tz_m): (u32, u32) = if rest.len() == 5 && rest.as_bytes().get(2) == Some(&b':') {
            (rest.get(0..2)?.parse().ok()?, rest.get(3..5)?.parse().ok()?)
        } else if rest.len() == 4 {
            (rest.get(0..2)?.parse().ok()?, rest.get(2..4)?.parse().ok()?)
        } else {
            return None;
        };
        if tz_h > 23 || tz_m > 59 {
            return None;
        }
        sign * (i64::from(tz_h) * 3600 + i64::from(tz_m) * 60)
    };

    let days = days_from_civil(year, month, day);
    let local_secs = days
        .checked_mul(86_400)?
        .checked_add(i64::from(hour) * 3600 + i64::from(minute) * 60 + i64::from(second))?;
    local_secs.checked_sub(offset_secs)
}

/// Computes remaining timeout seconds from an ISO-8601 `communication_disabled_until` timestamp.
/// Returns `None` if malformed or already expired.
pub fn remaining_timeout_secs(communication_disabled_until: &str, now_epoch_secs: i64) -> Option<u64> {
    let until = parse_iso8601_epoch_secs(communication_disabled_until)?;
    let diff = until.checked_sub(now_epoch_secs)?;
    if diff > 0 {
        Some(diff as u64)
    } else {
        None
    }
}

/// Formats a timeout duration in seconds for `ssalggnikool` (compact badge) or `human`/`tooltip`.
pub fn format_timeout_duration(remaining_secs: u64, display_style: &str) -> String {
    let days = remaining_secs / 86_400;
    let hours = (remaining_secs % 86_400) / 3_600;
    let minutes = (remaining_secs % 3_600) / 60;
    let seconds = remaining_secs % 60;

    if display_style.eq_ignore_ascii_case("human") || display_style.eq_ignore_ascii_case("tooltip") {
        let mut parts: Vec<String> = Vec::new();
        if days > 0 {
            parts.push(format!("{days} {}", if days == 1 { "day" } else { "days" }));
        }
        if hours > 0 {
            parts.push(format!(
                "{hours} {}",
                if hours == 1 { "hour" } else { "hours" }
            ));
        }
        if minutes > 0 {
            parts.push(format!(
                "{minutes} {}",
                if minutes == 1 { "minute" } else { "minutes" }
            ));
        }
        if seconds > 0 || parts.is_empty() {
            parts.push(format!(
                "{seconds} {}",
                if seconds == 1 { "second" } else { "seconds" }
            ));
        }
        format!("{} remaining", parts.join(", "))
    } else {
        let mut parts: Vec<String> = Vec::new();
        if days > 0 {
            parts.push(format!("{days}d"));
        }
        if hours > 0 {
            parts.push(format!("{hours}h"));
        }
        if minutes > 0 {
            parts.push(format!("{minutes}m"));
        }
        if seconds > 0 || parts.is_empty() {
            parts.push(format!("{seconds}s"));
        }
        parts.join(" ")
    }
}

/// Computes remaining timeout information from an incoming Discord message JSON payload
/// at a specific Unix epoch timestamp (deterministic for tests & runtime).
pub fn compute_timeout_from_message(
    msg: &Value,
    now_epoch_secs: i64,
    display_style: &str,
) -> Option<TimeoutDurationInfo> {
    let until = msg
        .get("member")
        .and_then(|m| m.get("communication_disabled_until"))
        .and_then(Value::as_str)
        .or_else(|| {
            msg.get("communication_disabled_until")
                .and_then(Value::as_str)
        })?;
    let remaining_secs = remaining_timeout_secs(until, now_epoch_secs)?;
    let formatted = format_timeout_duration(remaining_secs, display_style);
    Some(TimeoutDurationInfo {
        until: until.to_owned(),
        remaining_secs,
        formatted,
        display_style: display_style.to_owned(),
    })
}

/// Retrieves cached timeout duration for a user ID from recently seen messages.
pub fn cached_timeout_duration(user_id: &str) -> Option<TimeoutDurationInfo> {
    TIMEOUT_CACHE
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .entries
        .get(user_id)
        .cloned()
}

struct ShowTimeoutDurationPlugin;

impl NativePlugin for ShowTimeoutDurationPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &SHOW_TIMEOUT_DURATION_SPEC
    }

    fn on_disable(&self, ctx: &PluginContext<'_>) {
        TIMEOUT_CACHE
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
        ctx.clear_css();
    }

    fn dynamic_css(&self, ctx: &PluginContext<'_>) -> Option<String> {
        let style = match ctx.str("displayStyle").trim() {
            "tooltip" => "tooltip",
            _ => "ssalggnikool",
        };
        Some(format!(
            "/* Phencord: ShowTimeoutDuration (style={style}) */\n\
             :root {{ --phencord-timeout-style: \"{style}\"; }}\n\
             .phencord-timeout-badge {{\n\
               display: inline-flex;\n\
               align-items: center;\n\
               gap: 4px;\n\
               font-size: 0.75rem;\n\
               opacity: 0.9;\n\
             }}\n"
        ))
    }

    fn on_incoming_message(&self, msg: &mut Value, ctx: &PluginContext<'_>) -> bool {
        let style = ctx.str("displayStyle");
        let Some(info) = compute_timeout_from_message(msg, current_epoch_secs(), style) else {
            return false;
        };

        if let Some(uid) = msg
            .get("author")
            .and_then(|a| a.get("id"))
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty() && id.len() <= 64)
        {
            TIMEOUT_CACHE
                .write()
                .unwrap_or_else(PoisonError::into_inner)
                .insert(uid.to_owned(), info.clone());
        }

        if let Some(obj) = msg.as_object_mut() {
            obj.insert(
                "_phencord_timeout_duration".to_owned(),
                json!({
                    "until": info.until,
                    "remaining_secs": info.remaining_secs,
                    "formatted": info.formatted,
                    "display_style": info.display_style,
                }),
            );
            true
        } else {
            false
        }
    }
}

// ============================================================================
// 24. SpotifyControls
// ============================================================================

const SPOTIFY_CONTROLS_SETTINGS: &[SettingDef] = &[
    SettingDef {
        key: "hoverControls",
        label: "Hover Controls",
        description: "Show controls on hover",
        kind: SettingKind::Bool { default: false },
        requires_restart: false,
    },
    SettingDef {
        key: "useSpotifyUris",
        label: "Use Spotify Uris",
        description: "Open Spotify URIs instead of Spotify URLs. Will only work if you have Spotify installed and might not work on all platforms",
        kind: SettingKind::Bool { default: false },
        requires_restart: false,
    },
    SettingDef {
        key: "previousButtonRestartsTrack",
        label: "Previous Button Restarts Track",
        description: "Restart currently playing track when pressing the previous button if playtime is >3s",
        kind: SettingKind::Bool { default: true },
        requires_restart: false,
    },
];

const SPOTIFY_CONTROLS_SPEC: PluginSpec = PluginSpec {
    id: "spotifyControls",
    name: "SpotifyControls",
    description: "Adds a Spotify player above the account panel",
    authors: &["aerosstube"],
    tags: &["Media", "Activity"],
    required: false,
    hidden: false,
    requires_restart: true,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps::DYNAMIC_THEME.union(HookCaps::LOCAL_STORE),
    settings: SPOTIFY_CONTROLS_SETTINGS,
};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SpotifyTrackState {
    pub track_id: String,
    pub album_id: String,
    pub artist_id: String,
    pub title: String,
    pub artist: String,
    pub position_ms: u64,
    pub duration_ms: u64,
    pub is_playing: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpotifyPrevAction {
    RestartTrack,
    PreviousTrack,
}

static SPOTIFY_TRACK_STATE: LazyLock<RwLock<Option<SpotifyTrackState>>> =
    LazyLock::new(|| RwLock::new(None));

/// Updates the local client-side Spotify mini-player track snapshot.
pub fn set_spotify_track_state(state: Option<SpotifyTrackState>) {
    if let Ok(mut guard) = SPOTIFY_TRACK_STATE.write() {
        *guard = state;
    }
}

/// Reads the current local client-side Spotify track snapshot.
pub fn get_spotify_track_state() -> Option<SpotifyTrackState> {
    SPOTIFY_TRACK_STATE.read().ok().and_then(|g| g.clone())
}

/// Formats a Spotify resource link as `spotify:{kind}:{id}` or `https://open.spotify.com/{kind}/{id}`.
pub fn format_spotify_link(kind: &str, id: &str, use_spotify_uris: bool) -> Option<String> {
    let valid_kind = match kind.trim().to_ascii_lowercase().as_str() {
        "track" => "track",
        "album" => "album",
        "artist" => "artist",
        "playlist" => "playlist",
        _ => return None,
    };
    let clean_id = id.trim();
    if clean_id.is_empty()
        || clean_id.len() > 64
        || !clean_id.bytes().all(|b| b.is_ascii_alphanumeric())
    {
        return None;
    }
    if use_spotify_uris {
        Some(format!("spotify:{valid_kind}:{clean_id}"))
    } else {
        Some(format!("https://open.spotify.com/{valid_kind}/{clean_id}"))
    }
}

/// Determines whether clicking Previous restarts the current track (>3s) or skips backward.
pub fn spotify_previous_action(position_ms: u64, ctx: &PluginContext<'_>) -> SpotifyPrevAction {
    if ctx.bool("previousButtonRestartsTrack") && position_ms > 3_000 {
        SpotifyPrevAction::RestartTrack
    } else {
        SpotifyPrevAction::PreviousTrack
    }
}

struct SpotifyControlsPlugin;

impl NativePlugin for SpotifyControlsPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &SPOTIFY_CONTROLS_SPEC
    }

    fn on_enable(&self, ctx: &PluginContext<'_>) {
        self.sync_theme(ctx);
        ctx.save_store(&json!({
            "hoverControls": ctx.bool("hoverControls"),
            "useSpotifyUris": ctx.bool("useSpotifyUris"),
            "previousButtonRestartsTrack": ctx.bool("previousButtonRestartsTrack"),
        }));
    }

    fn on_settings_changed(&self, ctx: &PluginContext<'_>) {
        self.on_enable(ctx);
    }

    fn on_disable(&self, ctx: &PluginContext<'_>) {
        set_spotify_track_state(None);
        ctx.clear_css();
    }

    fn dynamic_css(&self, ctx: &PluginContext<'_>) -> Option<String> {
        let mut css = String::from(
            "/* Phencord: SpotifyControls */\n\
             .phencord-spotify-player {\n\
               display: flex;\n\
               flex-direction: column;\n\
               padding: 8px 10px;\n\
               gap: 6px;\n\
             }\n",
        );
        if ctx.bool("hoverControls") {
            css.push_str(
                ".phencord-spotify-player .phencord-spotify-controls { opacity: 0; transition: opacity 150ms ease; }\n\
                 .phencord-spotify-player:hover .phencord-spotify-controls { opacity: 1; }\n",
            );
        }
        Some(css)
    }
}

// ============================================================================
// 25. SpotifyCrack (Client-Side Auto-Pause & Idle Presence Preferences)
// ============================================================================

const SPOTIFY_CRACK_SETTINGS: &[SettingDef] = &[
    SettingDef {
        key: "noSpotifyAutoPause",
        label: "No Spotify Auto Pause",
        description: "Disable Spotify auto-pause",
        kind: SettingKind::Bool { default: true },
        requires_restart: true,
    },
    SettingDef {
        key: "keepSpotifyActivityOnIdle",
        label: "Keep Spotify Activity On Idle",
        description: "Keep Spotify activity playing when idling",
        kind: SettingKind::Bool { default: false },
        requires_restart: true,
    },
];

const SPOTIFY_CRACK_SPEC: PluginSpec = PluginSpec {
    id: "spotifyCrack",
    name: "SpotifyCrack",
    description: "Free listen along, no auto-pausing in voice chat, and allows activity to continue playing when idling",
    authors: &["aerosstube"],
    tags: &["Media", "Utility", "Activity"],
    required: false,
    hidden: false,
    requires_restart: true,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps::LOCAL_STORE,
    settings: SPOTIFY_CRACK_SETTINGS,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SpotifyAutoPausePreferences {
    pub no_spotify_auto_pause: bool,
    pub keep_spotify_activity_on_idle: bool,
}

/// Reads client-side Spotify voice auto-pause and idle activity preference state.
pub fn spotify_auto_pause_preferences(ctx: &PluginContext<'_>) -> SpotifyAutoPausePreferences {
    SpotifyAutoPausePreferences {
        no_spotify_auto_pause: ctx.bool("noSpotifyAutoPause"),
        keep_spotify_activity_on_idle: ctx.bool("keepSpotifyActivityOnIdle"),
    }
}

struct SpotifyCrackPlugin;

impl NativePlugin for SpotifyCrackPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &SPOTIFY_CRACK_SPEC
    }

    fn on_enable(&self, ctx: &PluginContext<'_>) {
        let prefs = spotify_auto_pause_preferences(ctx);
        ctx.save_store(&json!({
            "noSpotifyAutoPause": prefs.no_spotify_auto_pause,
            "keepSpotifyActivityOnIdle": prefs.keep_spotify_activity_on_idle,
        }));
    }

    fn on_settings_changed(&self, ctx: &PluginContext<'_>) {
        self.on_enable(ctx);
    }
}

// ============================================================================
// 26. SpotifyShareCommands
// ============================================================================

const SPOTIFY_SHARE_COMMANDS_SPEC: PluginSpec = PluginSpec {
    id: "spotifyShareCommands",
    name: "SpotifyShareCommands",
    description: "Share your current Spotify track, album or artist via slash command (/track, /album, /artist)",
    authors: &["aerosstube"],
    tags: &["Media", "Commands"],
    required: false,
    hidden: false,
    requires_restart: false,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps::OUTGOING_MESSAGE,
    settings: &[],
};

fn extract_spotify_id(kind: &str, token: &str) -> Option<String> {
    let t = token.trim();
    if t.is_empty() {
        return None;
    }
    let uri_prefix = format!("spotify:{kind}:");
    if let Some(rest) = t.strip_prefix(&uri_prefix) {
        let id = rest.split(['?', '#', '/']).next().unwrap_or("");
        return format_spotify_link(kind, id, false);
    }
    let url_marker = format!("open.spotify.com/{kind}/");
    if let Some(pos) = t.find(&url_marker) {
        let after = &t[pos + url_marker.len()..];
        let id = after.split(['?', '#', '/']).next().unwrap_or("");
        return format_spotify_link(kind, id, false);
    }
    format_spotify_link(kind, t, false)
}

/// Expands `/track`, `/album`, or `/artist` outgoing chat helper commands into canonical
/// `https://open.spotify.com/{kind}/{id}` links using an explicit argument or current track state.
pub fn expand_spotify_share_command(
    content: &str,
    current_track: Option<&SpotifyTrackState>,
) -> Option<String> {
    let trimmed = content.trim();
    let (kind, rest) = trimmed
        .strip_prefix("/track")
        .map(|r| ("track", r))
        .or_else(|| trimmed.strip_prefix("/album").map(|r| ("album", r)))
        .or_else(|| trimmed.strip_prefix("/artist").map(|r| ("artist", r)))?;

    // Ensure command boundary (end of string or whitespace after `/track` etc.).
    if !rest.is_empty() && !rest.starts_with(char::is_whitespace) {
        return None;
    }

    let arg = rest.trim();
    if arg.is_empty() {
        let state = current_track?;
        let id = match kind {
            "track" => state.track_id.as_str(),
            "album" => state.album_id.as_str(),
            "artist" => state.artist_id.as_str(),
            _ => return None,
        };
        format_spotify_link(kind, id, false)
    } else {
        let mut parts = arg.splitn(2, char::is_whitespace);
        let first = parts.next().unwrap_or("");
        let trailing = parts.next().map(str::trim).unwrap_or("");
        let url = extract_spotify_id(kind, first)?;
        if trailing.is_empty() {
            Some(url)
        } else {
            Some(format!("{url} {trailing}"))
        }
    }
}

struct SpotifyShareCommandsPlugin;

impl NativePlugin for SpotifyShareCommandsPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &SPOTIFY_SHARE_COMMANDS_SPEC
    }

    fn on_outgoing_message(&self, msg: &mut Value, _ctx: &PluginContext<'_>) -> bool {
        let current = get_spotify_track_state();
        mutate_json_content(msg, |content| {
            expand_spotify_share_command(content, current.as_ref())
        })
    }
}

// ============================================================================
// 27. StartupTimings (Real Monotonic Boot/Enable Timings)
// ============================================================================

const STARTUP_TIMINGS_SPEC: PluginSpec = PluginSpec {
    id: "startupTimings",
    name: "StartupTimings",
    description: "Adds Startup Timings to the Settings menu",
    authors: &["aerosstube"],
    tags: &["Developers"],
    required: false,
    hidden: false,
    requires_restart: false,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps::LOCAL_STORE,
    settings: &[],
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StartupTimingMark {
    pub label: String,
    pub since_boot_us: u64,
    pub delta_us: u64,
}

static PROCESS_BOOT_INSTANT: LazyLock<Instant> = LazyLock::new(Instant::now);

static STARTUP_TIMING_MARKS: LazyLock<RwLock<Vec<StartupTimingMark>>> = LazyLock::new(|| {
    let _ = *PROCESS_BOOT_INSTANT;
    RwLock::new(vec![StartupTimingMark {
        label: "boot:clock_init".to_owned(),
        since_boot_us: 0,
        delta_us: 0,
    }])
});

/// Records a real monotonic startup/lifecycle timing mark relative to process boot.
pub fn record_startup_timing(label: &str) -> StartupTimingMark {
    let since_boot_us = PROCESS_BOOT_INSTANT.elapsed().as_micros() as u64;
    let clean_label = label.trim();
    let label_str = if clean_label.is_empty() {
        "mark".to_owned()
    } else {
        clean_label.to_owned()
    };

    if let Ok(mut marks) = STARTUP_TIMING_MARKS.write() {
        let prev_us = marks.last().map(|m| m.since_boot_us).unwrap_or(0);
        let since_boot_us = since_boot_us.max(prev_us);
        let mark = StartupTimingMark {
            label: label_str,
            since_boot_us,
            delta_us: since_boot_us.saturating_sub(prev_us),
        };
        if marks.len() >= 256 {
            marks.remove(1);
        }
        marks.push(mark.clone());
        mark
    } else {
        StartupTimingMark {
            label: label_str,
            since_boot_us,
            delta_us: 0,
        }
    }
}

/// Returns all recorded monotonic startup timing marks in chronological order.
pub fn startup_timings_snapshot() -> Vec<StartupTimingMark> {
    STARTUP_TIMING_MARKS
        .read()
        .map(|v| v.clone())
        .unwrap_or_default()
}

/// Renders a human-readable diagnostics report of recorded startup timings.
pub fn format_startup_timings_report() -> String {
    let marks = startup_timings_snapshot();
    let mut out = String::from("Phencord Startup Timings:\n");
    for mark in marks {
        out.push_str(&format!(
            "  {:<32} {:>9.3} ms (+{:.3} ms)\n",
            mark.label,
            mark.since_boot_us as f64 / 1000.0,
            mark.delta_us as f64 / 1000.0,
        ));
    }
    out
}

struct StartupTimingsPlugin;

impl NativePlugin for StartupTimingsPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &STARTUP_TIMINGS_SPEC
    }

    fn on_enable(&self, ctx: &PluginContext<'_>) {
        let mark = record_startup_timing("plugin:startupTimings:enabled");
        let snapshot: Vec<Value> = startup_timings_snapshot()
            .into_iter()
            .map(|m| {
                json!({
                    "label": m.label,
                    "since_boot_us": m.since_boot_us,
                    "delta_us": m.delta_us,
                })
            })
            .collect();
        ctx.save_store(&json!({ "marks": snapshot }));
        log::info!(
            "startupTimings: enabled at {:.3}ms (+{:.3}ms)",
            mark.since_boot_us as f64 / 1000.0,
            mark.delta_us as f64 / 1000.0,
        );
    }

    fn on_disable(&self, _ctx: &PluginContext<'_>) {
        let _ = record_startup_timing("plugin:startupTimings:disabled");
    }
}

// ============================================================================
// 28. ViewRaw
// ============================================================================

const VIEW_RAW_CLICK_OPTIONS: &[SelectChoice] = &[
    SelectChoice {
        label: "Left Click to view the raw content.",
        value: "Left",
    },
    SelectChoice {
        label: "Right click to view the raw content.",
        value: "Right",
    },
];

const VIEW_RAW_SETTINGS: &[SettingDef] = &[
    SettingDef {
        key: "clickMethod",
        label: "Click Method",
        description: "Change the button to view the raw content/data of any message.",
        kind: SettingKind::Select {
            default: "Left",
            options: VIEW_RAW_CLICK_OPTIONS,
        },
        requires_restart: false,
    },
    SettingDef {
        key: "messageContextMenu",
        label: "Message Context Menu",
        description: "Show in message context menu",
        kind: SettingKind::Bool { default: false },
        requires_restart: false,
    },
    SettingDef {
        key: "sortKeys",
        label: "Sort Keys",
        description: "Alphabetically sort the keys of the raw data.",
        kind: SettingKind::Bool { default: true },
        requires_restart: false,
    },
    SettingDef {
        key: "stripSensitiveData",
        label: "Strip Sensitive Data",
        description: "Remove sensitive data from the raw data, such as your email and phone number.",
        kind: SettingKind::Bool { default: true },
        requires_restart: false,
    },
    SettingDef {
        key: "showRawMessage",
        label: "Show Raw Message",
        description: "Allow viewing raw JSON data of messages",
        kind: SettingKind::Bool { default: true },
        requires_restart: false,
    },
    SettingDef {
        key: "showRawGuild",
        label: "Show Raw Guild",
        description: "Allow viewing raw JSON data of servers",
        kind: SettingKind::Bool { default: true },
        requires_restart: false,
    },
    SettingDef {
        key: "showRawUser",
        label: "Show Raw User",
        description: "Allow viewing raw JSON data of users",
        kind: SettingKind::Bool { default: true },
        requires_restart: false,
    },
];

const VIEW_RAW_SPEC: PluginSpec = PluginSpec {
    id: "viewRaw",
    name: "ViewRaw",
    description: "Copy and view the raw content/data of any message, channel or guild",
    authors: &["aerosstube"],
    tags: &["Chat", "Developers"],
    required: false,
    hidden: false,
    requires_restart: false,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps::INCOMING_MESSAGE.union(HookCaps::DYNAMIC_THEME),
    settings: VIEW_RAW_SETTINGS,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(dead_code)]
pub enum RawInspectKind {
    Message,
    Guild,
    User,
}

const MAX_RAW_MESSAGE_CACHE_ENTRIES: usize = 64;
const MAX_RAW_MESSAGE_COMPACT_BYTES: usize = 64 * 1024;

#[derive(Clone, Debug)]
struct CachedRawMessage {
    id: String,
    compact_json: String,
    sort_keys: bool,
    strip_sensitive: bool,
}

static RAW_MESSAGE_CACHE: LazyLock<RwLock<VecDeque<CachedRawMessage>>> =
    LazyLock::new(|| RwLock::new(VecDeque::new()));

fn is_sensitive_json_key(key: &str) -> bool {
    matches!(
        key.to_ascii_lowercase().as_str(),
        "email"
            | "phone"
            | "token"
            | "access_token"
            | "refresh_token"
            | "webhook_token"
            | "authorization"
            | "cookie"
            | "cookies"
            | "session_id"
            | "backup_codes"
            | "totp"
            | "billing"
            | "payment"
            | "password"
            | "secret"
            | "mfa_enabled"
            | "authenticator_types"
            | "personal_connection_id"
            | "analytics_token"
            | "ip"
    )
}

/// Recursively strips sensitive personal fields (email, phone, tokens, etc.) from a JSON value.
pub fn strip_sensitive_json(value: &Value) -> Value {
    match value {
        Value::Object(map) => {
            let mut out = Map::new();
            for (k, v) in map {
                if !is_sensitive_json_key(k) {
                    out.insert(k.clone(), strip_sensitive_json(v));
                }
            }
            Value::Object(out)
        }
        Value::Array(arr) => Value::Array(arr.iter().map(strip_sensitive_json).collect()),
        other => other.clone(),
    }
}

/// Recursively sorts all JSON object keys alphabetically.
pub fn sort_json_keys(value: &Value) -> Value {
    match value {
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            let mut out = Map::new();
            for k in keys {
                if let Some(v) = map.get(k) {
                    out.insert(k.clone(), sort_json_keys(v));
                }
            }
            Value::Object(out)
        }
        Value::Array(arr) => Value::Array(arr.iter().map(sort_json_keys).collect()),
        other => other.clone(),
    }
}

/// Formats a pretty-printed raw JSON inspection string honoring `sortKeys` and `stripSensitiveData`.
pub fn format_raw_json(value: &Value, sort_keys: bool, strip_sensitive: bool) -> String {
    let mut processed = if strip_sensitive {
        strip_sensitive_json(value)
    } else {
        value.clone()
    };
    if sort_keys {
        processed = sort_json_keys(&processed);
    }
    serde_json::to_string_pretty(&processed).unwrap_or_else(|_| "{}".to_owned())
}

/// Formats raw JSON inspection for a Discord message, guild, or user object honoring all
/// `ViewRaw` settings (`showRawMessage`, `showRawGuild`, `showRawUser`, `sortKeys`, `stripSensitiveData`).
pub fn inspect_raw_object(
    kind: RawInspectKind,
    value: &Value,
    ctx: &PluginContext<'_>,
) -> Option<String> {
    let allowed = match kind {
        RawInspectKind::Message => ctx.bool("showRawMessage"),
        RawInspectKind::Guild => ctx.bool("showRawGuild"),
        RawInspectKind::User => ctx.bool("showRawUser"),
    };
    if !allowed {
        return None;
    }
    Some(format_raw_json(
        value,
        ctx.bool("sortKeys"),
        ctx.bool("stripSensitiveData"),
    ))
}

/// Lazily formats the most recent raw JSON captured for `message_id`.
pub fn cached_raw_message(message_id: &str) -> Option<String> {
    let entry = RAW_MESSAGE_CACHE
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .iter()
        .rev()
        .find(|e| e.id == message_id)
        .cloned()?;
    let parsed: Value = serde_json::from_str(&entry.compact_json).ok()?;
    Some(format_raw_json(
        &parsed,
        entry.sort_keys,
        entry.strip_sensitive,
    ))
}

struct ViewRawPlugin;

impl NativePlugin for ViewRawPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &VIEW_RAW_SPEC
    }

    fn on_disable(&self, ctx: &PluginContext<'_>) {
        RAW_MESSAGE_CACHE
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
        ctx.clear_css();
    }

    fn dynamic_css(&self, ctx: &PluginContext<'_>) -> Option<String> {
        let click = match ctx.str("clickMethod") {
            "Right" => "right",
            _ => "left",
        };
        let ctx_menu = usize::from(ctx.bool("messageContextMenu"));
        Some(format!(
            "/* Phencord: ViewRaw (click={click}, contextMenu={ctx_menu}) */\n\
             :root {{\n\
               --phencord-viewraw-click: \"{click}\";\n\
               --phencord-viewraw-context-menu: {ctx_menu};\n\
             }}\n\
             .phencord-viewraw-modal pre {{\n\
               font-family: var(--font-code);\n\
               white-space: pre-wrap;\n\
               word-break: break-word;\n\
             }}\n"
        ))
    }

    fn on_incoming_message(&self, msg: &mut Value, ctx: &PluginContext<'_>) -> bool {
        if !ctx.bool("showRawMessage") {
            return false;
        }
        let Some(id) = msg
            .get("id")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty() && s.len() <= 64)
        else {
            return false;
        };
        // Store compact JSON lazily on the hot path; sorting/stripping/pretty-printing happen
        // only on demand when the user opens View Raw.
        if let Ok(compact_json) = serde_json::to_string(msg) {
            if compact_json.len() <= MAX_RAW_MESSAGE_COMPACT_BYTES {
                let mut ring = RAW_MESSAGE_CACHE
                    .write()
                    .unwrap_or_else(PoisonError::into_inner);
                if ring.len() >= MAX_RAW_MESSAGE_CACHE_ENTRIES {
                    ring.pop_front();
                }
                ring.push_back(CachedRawMessage {
                    id: id.to_owned(),
                    compact_json,
                    sort_keys: ctx.bool("sortKeys"),
                    strip_sensitive: ctx.bool("stripSensitiveData"),
                });
            }
        }
        false
    }
}

// ============================================================================
// Plugin Batch Registration (28 Native Plugins)
// ============================================================================

pub fn plugins() -> Vec<Box<dyn NativePlugin>> {
    vec![
        Box::new(AlwaysExpandRolesPlugin),
        Box::new(AutoDndWhilePlayingPlugin),
        Box::new(BetterRoleContextPlugin),
        Box::new(BetterRoleDotPlugin),
        Box::new(ConsoleShortcutsPlugin),
        Box::new(CopyUserUrlsPlugin),
        Box::new(CustomIdlePlugin),
        Box::new(CustomRpcPlugin),
        Box::new(ExperimentsPlugin),
        Box::new(F8BreakPlugin),
        Box::new(ForceOwnerCrownPlugin),
        Box::new(FullSearchContextPlugin),
        Box::new(GameActivityTogglePlugin),
        Box::new(IgnoreActivitiesPlugin),
        Box::new(MusicRichPresencePlugin),
        Box::new(PauseInvitesForeverPlugin),
        Box::new(PermissionFreeWillPlugin),
        Box::new(PermissionsViewerPlugin),
        Box::new(ReactErrorDecoderPlugin),
        Box::new(ServerInfoPlugin),
        Box::new(ShowHiddenChannelsPlugin),
        Box::new(ShowHiddenThingsPlugin),
        Box::new(ShowTimeoutDurationPlugin),
        Box::new(SpotifyControlsPlugin),
        Box::new(SpotifyCrackPlugin),
        Box::new(SpotifyShareCommandsPlugin),
        Box::new(StartupTimingsPlugin),
        Box::new(ViewRawPlugin),
    ]
}

// ============================================================================
// Unit Tests
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use phencord_common::PhencordConfig;
    use crate::plugins::api::ALL_PLUGIN_TAGS;

    fn find_plugin<'a>(list: &'a [Box<dyn NativePlugin>], id: &str) -> &'a dyn NativePlugin {
        list.iter()
            .find(|p| p.spec().id == id)
            .map(Box::as_ref)
            .expect("plugin id should exist in batch")
    }

    #[test]
    fn batch_has_exact_28_unique_plugins_with_valid_metadata() {
        let list = plugins();
        assert_eq!(list.len(), 28);

        let mut seen = HashSet::new();
        for p in &list {
            let spec = p.spec();
            assert!(seen.insert(spec.id), "duplicate plugin id: {}", spec.id);
            assert!(!spec.default_enabled, "plugin {} must default to disabled", spec.id);
            assert!(!spec.name.is_empty());
            assert!(!spec.description.is_empty());
            assert!(!spec.authors.is_empty());
            for &tag in spec.tags {
                assert!(
                    ALL_PLUGIN_TAGS.contains(&tag),
                    "unknown tag '{tag}' on plugin '{}'",
                    spec.id
                );
            }
        }
    }

    #[test]
    fn permissions_viewer_decodes_all_standard_bits_0_to_46_and_respects_sort_order() {
        // Verify all 47 standard Discord bits 0..=46 are decoded cleanly.
        let all_0_to_46 = (1u64 << 47) - 1;
        let decoded = decode_permissions(all_0_to_46);
        assert_eq!(decoded.len(), 47);

        // Verify alphabetically sorted human-readable names.
        for pair in decoded.windows(2) {
            assert!(pair[0].name <= pair[1].name);
        }

        // Verify bit 0, bit 3 (Administrator), bit 40 (Timeout Members), bit 46 (Send Voice Messages).
        let bitfield = (1u64 << 0) | (1u64 << 3) | (1u64 << 40) | (1u64 << 46);
        let parsed = parse_permissions_bitfield(&bitfield.to_string()).expect("valid bitfield");
        let subset = decode_permissions(parsed);
        let keys: Vec<&str> = subset.iter().map(|f| f.key).collect();
        assert_eq!(
            keys,
            vec![
                "ADMINISTRATOR",
                "CREATE_INSTANT_INVITE",
                "SEND_VOICE_MESSAGES",
                "MODERATE_MEMBERS",
            ]
        );

        // Verify permissionsSortOrder setting (HighestRole vs LowestRole).
        let roles = vec![
            RolePermissionInput {
                id: "100".to_owned(),
                name: "Member".to_owned(),
                position: 1,
                permissions: 1u64 << 11, // SEND_MESSAGES
            },
            RolePermissionInput {
                id: "200".to_owned(),
                name: "Moderator".to_owned(),
                position: 10,
                permissions: (1u64 << 11) | (1u64 << 13), // SEND_MESSAGES | MANAGE_MESSAGES
            },
        ];

        let list = plugins();
        let plugin = find_plugin(&list, "permissionsViewer");

        let mut cfg = PhencordConfig::default();
        let ctx_high = PluginContext::new(plugin.spec(), &cfg);
        assert_eq!(
            permissions_sort_order_from_ctx(&ctx_high),
            PermissionsSortOrder::HighestRole
        );
        let granted_high =
            resolve_role_permissions(&roles, permissions_sort_order_from_ctx(&ctx_high));
        let send_high = granted_high
            .iter()
            .find(|g| g.flag.key == "SEND_MESSAGES")
            .expect("SEND_MESSAGES granted");
        assert_eq!(send_high.granted_by_role_name, "Moderator");

        cfg.set_plugin_setting("permissionsViewer", "permissionsSortOrder", json!("1"));
        let ctx_low = PluginContext::new(plugin.spec(), &cfg);
        assert_eq!(
            permissions_sort_order_from_ctx(&ctx_low),
            PermissionsSortOrder::LowestRole
        );
        let granted_low =
            resolve_role_permissions(&roles, permissions_sort_order_from_ctx(&ctx_low));
        let send_low = granted_low
            .iter()
            .find(|g| g.flag.key == "SEND_MESSAGES")
            .expect("SEND_MESSAGES granted");
        assert_eq!(send_low.granted_by_role_name, "Member");
    }

    #[test]
    fn show_timeout_duration_parses_iso8601_and_formats_styles() {
        let now = parse_iso8601_epoch_secs("2026-12-09T22:00:00Z").expect("valid base time");
        let until_str = "2026-12-10T01:15:30+02:00"; // 2026-12-09T23:15:30Z -> +1h 15m 30s
        let rem = remaining_timeout_secs(until_str, now).expect("future timeout");
        assert_eq!(rem, 3600 + 15 * 60 + 30);

        assert_eq!(format_timeout_duration(rem, "ssalggnikool"), "1h 15m 30s");
        assert_eq!(
            format_timeout_duration(rem, "human"),
            "1 hour, 15 minutes, 30 seconds remaining"
        );
        assert_eq!(
            format_timeout_duration(rem, "tooltip"),
            "1 hour, 15 minutes, 30 seconds remaining"
        );

        // Expired and malformed timestamps return None safely.
        assert!(remaining_timeout_secs("2026-12-09T21:59:59Z", now).is_none());
        assert!(remaining_timeout_secs("not-a-timestamp", now).is_none());
        assert!(parse_iso8601_epoch_secs("2025-02-29T00:00:00Z").is_none()); // non-leap year

        // Incoming message helper honors communication_disabled_until.
        let msg = json!({
            "id": "999",
            "author": { "id": "42" },
            "member": { "communication_disabled_until": "2026-12-11T00:00:00Z" }
        });
        let info = compute_timeout_from_message(&msg, now, "ssalggnikool").expect("active timeout");
        assert_eq!(info.formatted, "1d 2h");
    }

    #[test]
    fn copy_user_urls_validates_and_formats_canonical_links() {
        assert_eq!(
            format_user_url("123456789012345678").as_deref(),
            Some("<https://discord.com/users/123456789012345678>")
        );
        assert_eq!(
            format_user_url_from_json(&json!({ "author": { "id": "80351110224678912" } })).as_deref(),
            Some("<https://discord.com/users/80351110224678912>")
        );
        assert!(format_user_url("").is_none());
        assert!(format_user_url("0").is_none());
        assert!(format_user_url("not-a-snowflake").is_none());
        assert!(format_user_url("12345/evil").is_none());
    }

    #[test]
    fn custom_rpc_validates_and_builds_discord_activity_payload() {
        let list = plugins();
        let plugin = find_plugin(&list, "customRPC");

        let mut cfg = PhencordConfig::default();
        cfg.set_plugin_setting("customRPC", "enablePresence", json!(true));
        cfg.set_plugin_setting("customRPC", "appID", json!("1108588077900898414"));
        cfg.set_plugin_setting("customRPC", "appName", json!("Phencord Native"));
        cfg.set_plugin_setting("customRPC", "details", json!("Building Rust plugins"));
        cfg.set_plugin_setting("customRPC", "state", json!("28/28 passing"));
        cfg.set_plugin_setting("customRPC", "type", json!("0"));
        cfg.set_plugin_setting("customRPC", "timestampMode", json!("1"));
        cfg.set_plugin_setting("customRPC", "imageBig", json!("https://example.com/big.png"));
        cfg.set_plugin_setting("customRPC", "imageBigTooltip", json!("Large Icon"));
        cfg.set_plugin_setting("customRPC", "imageSmall", json!("rust_badge"));
        cfg.set_plugin_setting("customRPC", "buttonOneText", json!("Docs"));
        cfg.set_plugin_setting("customRPC", "buttonOneURL", json!("https://example.com/docs"));

        let ctx = PluginContext::new(plugin.spec(), &cfg);
        let payload = build_custom_rpc_activity(&ctx, 1_700_000_000_000, 1_700_000_060_000)
            .expect("valid CustomRPC")
            .expect("presence enabled");

        assert_eq!(payload["application_id"], "1108588077900898414");
        assert_eq!(payload["name"], "Phencord Native");
        assert_eq!(payload["type"], 0);
        assert_eq!(payload["details"], "Building Rust plugins");
        assert_eq!(payload["state"], "28/28 passing");
        assert_eq!(payload["timestamps"]["start"], 1_700_000_000_000u64);
        assert_eq!(payload["assets"]["large_image"], "https://example.com/big.png");
        assert_eq!(payload["assets"]["small_image"], "rust_badge");
        assert_eq!(payload["buttons"], json!(["Docs"]));
        assert_eq!(
            payload["metadata"]["button_urls"],
            json!(["https://example.com/docs"])
        );

        // Streaming requires a valid Twitch/YouTube URL.
        cfg.set_plugin_setting("customRPC", "type", json!("1"));
        cfg.set_plugin_setting("customRPC", "streamLink", json!("https://evil.invalid/live"));
        let ctx_bad_stream = PluginContext::new(plugin.spec(), &cfg);
        assert!(build_custom_rpc_activity(&ctx_bad_stream, 0, 0).is_err());

        cfg.set_plugin_setting("customRPC", "streamLink", json!("https://twitch.tv/phencord"));
        let ctx_good_stream = PluginContext::new(plugin.spec(), &cfg);
        let stream_payload = build_custom_rpc_activity(&ctx_good_stream, 0, 0)
            .expect("valid streaming RPC")
            .expect("presence enabled");
        assert_eq!(stream_payload["url"], "https://twitch.tv/phencord");

        // Disabled presence returns Ok(None).
        cfg.set_plugin_setting("customRPC", "enablePresence", json!(false));
        let ctx_off = PluginContext::new(plugin.spec(), &cfg);
        assert_eq!(build_custom_rpc_activity(&ctx_off, 0, 0).expect("ok"), None);
    }

    #[test]
    fn view_raw_sorts_keys_strips_sensitive_data_and_honors_target_toggles() {
        let list = plugins();
        let plugin = find_plugin(&list, "viewRaw");

        let mut cfg = PhencordConfig::default();
        cfg.set_plugin_setting("viewRaw", "clickMethod", json!("Right"));
        cfg.set_plugin_setting("viewRaw", "sortKeys", json!(true));
        cfg.set_plugin_setting("viewRaw", "stripSensitiveData", json!(true));
        cfg.set_plugin_setting("viewRaw", "showRawGuild", json!(false));

        let ctx = PluginContext::new(plugin.spec(), &cfg);
        let user_obj = json!({
            "z_field": 1,
            "email": "secret@example.com",
            "phone": "+15550001234",
            "a_field": "hello",
            "id": "123456789012345678"
        });

        let formatted = inspect_raw_object(RawInspectKind::User, &user_obj, &ctx)
            .expect("showRawUser defaults to true");
        assert!(!formatted.contains("secret@example.com"));
        assert!(!formatted.contains("+15550001234"));
        let pos_a = formatted.find("\"a_field\"").expect("a_field");
        let pos_id = formatted.find("\"id\"").expect("id");
        let pos_z = formatted.find("\"z_field\"").expect("z_field");
        assert!(pos_a < pos_id && pos_id < pos_z);

        // Disabled guild inspection returns None.
        assert!(inspect_raw_object(RawInspectKind::Guild, &json!({"id": "1"}), &ctx).is_none());

        // Dynamic CSS honors clickMethod = Right.
        let css = plugin.dynamic_css(&ctx).expect("viewRaw CSS");
        assert!(css.contains("--phencord-viewraw-click: \"right\""));

        // Incoming message observer populates raw message cache without mutating message.
        let mut msg = json!({ "id": "msg_raw_1", "content": "raw inspect me" });
        assert!(!plugin.on_incoming_message(&mut msg, &ctx));
        let cached = cached_raw_message("msg_raw_1").expect("cached raw message");
        assert!(cached.contains("raw inspect me"));
    }

    #[test]
    fn startup_timings_records_real_monotonic_marks() {
        let list = plugins();
        let plugin = find_plugin(&list, "startupTimings");
        let cfg = PhencordConfig::default();
        let ctx = PluginContext::new(plugin.spec(), &cfg);

        let before_len = startup_timings_snapshot().len();
        plugin.on_enable(&ctx);
        let m1 = record_startup_timing("test:phase_1");
        let m2 = record_startup_timing("test:phase_2");
        assert!(m2.since_boot_us >= m1.since_boot_us);

        let marks = startup_timings_snapshot();
        assert!(marks.len() >= before_len + 3);
        let report = format_startup_timings_report();
        assert!(report.contains("plugin:startupTimings:enabled"));
        assert!(report.contains("test:phase_2"));
    }

    #[test]
    fn better_role_dot_honors_both_styles_and_popout_copy() {
        let list = plugins();
        let plugin = find_plugin(&list, "betterRoleDot");

        let mut cfg = PhencordConfig::default();
        let ctx_default = PluginContext::new(plugin.spec(), &cfg);
        assert_eq!(role_dot_copy_color(0x5865F2, false, &ctx_default).as_deref(), Some("#5865f2"));
        assert_eq!(role_dot_copy_color(0x5865F2, true, &ctx_default), None);
        let css_default = plugin.dynamic_css(&ctx_default).expect("css");
        assert!(!css_default.contains("--phencord-role-dot-both-styles"));

        cfg.set_plugin_setting("betterRoleDot", "bothStyles", json!(true));
        cfg.set_plugin_setting("betterRoleDot", "copyRoleColorInProfilePopout", json!(true));
        let ctx_enabled = PluginContext::new(plugin.spec(), &cfg);
        assert_eq!(role_dot_copy_color(0x5865F2, true, &ctx_enabled).as_deref(), Some("#5865f2"));
        let css_enabled = plugin.dynamic_css(&ctx_enabled).expect("css");
        assert!(css_enabled.contains("--phencord-role-dot-both-styles: 1"));
        assert!(css_enabled.contains("--phencord-role-dot-popout-copy: 1"));
    }

    #[test]
    fn custom_idle_calculates_timeouts_and_remain_in_idle_transitions() {
        let list = plugins();
        let plugin = find_plugin(&list, "customIdle");

        let mut cfg = PhencordConfig::default();
        cfg.set_plugin_setting("customIdle", "idleTimeout", json!(15));
        cfg.set_plugin_setting("customIdle", "remainInIdle", json!(true));
        let ctx = PluginContext::new(plugin.spec(), &cfg);
        let policy = custom_idle_policy(&ctx);
        assert_eq!(policy.timeout_ms, Some(900_000));
        assert!(policy.remain_in_idle);

        assert_eq!(
            evaluate_idle_transition(899_999, false, false, policy),
            IdleTransition::StayOnline
        );
        assert_eq!(
            evaluate_idle_transition(900_000, false, false, policy),
            IdleTransition::GoIdle
        );
        assert_eq!(
            evaluate_idle_transition(1_000, true, false, policy),
            IdleTransition::RemainIdleAwaitingConfirm
        );
        assert_eq!(
            evaluate_idle_transition(1_000, true, true, policy),
            IdleTransition::ReturnOnline
        );

        // 0 disables auto-idle.
        cfg.set_plugin_setting("customIdle", "idleTimeout", json!(0));
        let ctx_disabled = PluginContext::new(plugin.spec(), &cfg);
        let disabled_policy = custom_idle_policy(&ctx_disabled);
        assert_eq!(disabled_policy.timeout_ms, None);
        assert_eq!(
            evaluate_idle_transition(99_999_999, false, false, disabled_policy),
            IdleTransition::StayOnline
        );
    }

    #[test]
    fn music_rich_presence_and_spotify_share_commands_work() {
        let list = plugins();
        let mrp = find_plugin(&list, "musicRichPresence");
        let mut cfg = PhencordConfig::default();
        cfg.set_plugin_setting("musicRichPresence", "scrobblerBackend", json!("listenbrainz"));
        cfg.set_plugin_setting("musicRichPresence", "username", json!("phencord_user"));
        cfg.set_plugin_setting("musicRichPresence", "shareUsername", json!(true));
        cfg.set_plugin_setting("musicRichPresence", "useListeningStatus", json!(true));
        cfg.set_plugin_setting("musicRichPresence", "nameFormat", json!("artist-first"));
        cfg.set_plugin_setting("musicRichPresence", "hideWithSpotify", json!(true));
        let ctx = PluginContext::new(mrp.spec(), &cfg);

        let track = MusicTrackInfo {
            title: "Resonance".to_owned(),
            artist: "HOME".to_owned(),
            album: "Odyssey".to_owned(),
            track_url: Some("https://listenbrainz.org/track/abc".to_owned()),
            artist_url: None,
            album_url: None,
            album_art_url: None,
            service_name: Some("ListenBrainz".to_owned()),
        };

        // Hidden when Spotify is active and hideWithSpotify = true.
        assert!(build_music_rich_presence(&track, true, false, &ctx).is_none());

        let act = build_music_rich_presence(&track, false, false, &ctx).expect("activity");
        assert_eq!(act["type"], 2);
        assert_eq!(act["name"], "HOME - Resonance");
        assert_eq!(act["assets"]["large_image"], "listenbrainz_logo");
        assert_eq!(act["buttons"][0], "View ListenBrainz Profile");

        // SpotifyShareCommands outgoing expansion.
        let share = find_plugin(&list, "spotifyShareCommands");
        let share_cfg = PhencordConfig::default();
        let share_ctx = PluginContext::new(share.spec(), &share_cfg);
        let mut msg = json!({ "content": "/track 4cOdK2wGLETKBW3PvgPWqT" });
        assert!(share.on_outgoing_message(&mut msg, &share_ctx));
        assert_eq!(
            msg["content"],
            "https://open.spotify.com/track/4cOdK2wGLETKBW3PvgPWqT"
        );
    }

    #[test]
    fn ignore_activities_and_react_error_decoder_work() {
        let list = plugins();
        let ia = find_plugin(&list, "ignoreActivities");
        let mut cfg = PhencordConfig::default();
        cfg.set_plugin_setting("ignoreActivities", "ignoreListening", json!(true));
        cfg.set_plugin_setting("ignoreActivities", "listMode", json!("1")); // Blacklist
        cfg.set_plugin_setting("ignoreActivities", "idsList", json!("bad_app_id"));
        let ctx = PluginContext::new(ia.spec(), &cfg);

        let acts = vec![
            json!({ "type": 2, "name": "Spotify", "application_id": "sp" }),
            json!({ "type": 0, "name": "Hidden Game", "application_id": "bad_app_id" }),
            json!({ "type": 0, "name": "Allowed Game", "application_id": "good_app_id" }),
        ];
        let kept = filter_activities(&acts, &ctx);
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0]["name"], "Allowed Game");

        let decoded = decode_minified_react_error(
            "Error: Minified React error #130; visit https://reactjs.org/docs/error-decoder.html?invariant=130&args[]=undefined&args[]=",
        )
        .expect("decoded React error #130");
        assert!(decoded.contains("Element type is invalid"));
        assert!(decoded.contains("undefined"));
    }

    #[test]
    fn roles_presence_spotify_and_dev_helpers_work_end_to_end() {
        let list = plugins();
        let mut cfg = PhencordConfig::default();

        // AlwaysExpandRoles CSS
        let aer = find_plugin(&list, "alwaysExpandRoles");
        let aer_ctx = PluginContext::new(aer.spec(), &cfg);
        assert!(aer.dynamic_css(&aer_ctx).expect("css").contains("max-height: none"));

        // AutoDNDWhilePlaying transition
        let (next, saved) = resolve_auto_dnd_transition(&["Elden Ring"], "online", None, "dnd");
        assert_eq!(next, "dnd");
        assert_eq!(saved.as_deref(), Some("online"));
        let (restored, saved_after) =
            resolve_auto_dnd_transition(&[], &next, saved.as_deref(), "dnd");
        assert_eq!(restored, "online");
        assert_eq!(saved_after, None);

        // BetterRoleContext
        let brc = find_plugin(&list, "betterRoleContext");
        cfg.set_plugin_setting("betterRoleContext", "roleIconFileFormat", json!("webp"));
        let brc_ctx = PluginContext::new(brc.spec(), &cfg);
        let actions =
            build_role_context_actions("123456789012345678", 0xE74C3C, Some("abc_123"), true, &brc_ctx);
        assert_eq!(actions.copy_role_color.as_deref(), Some("#e74c3c"));
        assert_eq!(
            actions.view_role_icon_url.as_deref(),
            Some("https://cdn.discordapp.com/role-icons/123456789012345678/abc_123.webp?size=4096")
        );
        assert!(actions.can_edit_role);

        // ConsoleShortcuts
        assert_eq!(
            resolve_console_shortcut("FluxDispatcher").map(|s| s.target),
            Some("Phencord.Flux.Dispatcher")
        );
        assert!(format_console_shortcut_list().contains("shortcutList"));

        // Experiments local bucket overrides
        set_local_experiment_bucket("2026-01_test_exp", 2);
        assert_eq!(get_local_experiment_bucket("2026-01_test_exp"), Some(2));
        clear_local_experiment_buckets();
        assert_eq!(get_local_experiment_bucket("2026-01_test_exp"), None);

        // F8Break
        let f8 = find_plugin(&list, "f8break");
        let f8_ctx = PluginContext::new(f8.spec(), &cfg);
        f8.on_enable(&f8_ctx);
        let prev_count = f8_break_trigger_count();
        assert!(!should_trigger_f8_break("F8", false));
        assert!(should_trigger_f8_break("F8", true));
        assert_eq!(f8_break_trigger_count(), prev_count + 1);
        f8.on_disable(&f8_ctx);
        assert!(!should_trigger_f8_break("F8", true));

        // ForceOwnerCrown & FullSearchContext
        assert!(should_show_owner_crown("10001", "10001", true, true));
        assert!(!should_show_owner_crown("10001", "10001", false, true));
        let search_actions = full_search_context_actions(true, false);
        assert!(search_actions.contains(&"edit-message"));
        assert!(search_actions.contains(&"delete-message"));
        assert!(!search_actions.contains(&"pin-message"));

        // GameActivityToggle
        let g1 = toggle_game_activity();
        let g2 = toggle_game_activity();
        assert_ne!(g1.show_current_game, g2.show_current_game);
        let s1 = toggle_spotify_activity();
        let s2 = toggle_spotify_activity();
        assert_ne!(s1.show_spotify_activity, s2.show_spotify_activity);

        // PauseInvitesForever & PermissionFreeWill
        let paused = build_pause_invites_payload(&["COMMUNITY"], true);
        assert_eq!(paused["features"], json!(["COMMUNITY", "INVITES_DISABLED"]));
        let unpaused = build_pause_invites_payload(&["COMMUNITY", "INVITES_DISABLED"], false);
        assert_eq!(unpaused["features"], json!(["COMMUNITY"]));
        let pfw = find_plugin(&list, "permissionFreeWill");
        let pfw_ctx = PluginContext::new(pfw.spec(), &cfg);
        assert_eq!(
            permission_editor_ui_policy(&pfw_ctx),
            PermissionEditorUiPolicy {
                suppress_lockout_prompt: true,
                suppress_onboarding_prompt: true,
            }
        );

        // ServerInfo
        let info = extract_server_info(&json!({
            "id": "80351110224678912",
            "name": "Phencord Lab",
            "owner_id": "123456789012345678",
            "verification_level": 3,
            "premium_tier": 2,
            "premium_subscription_count": 7,
            "member_count": 420,
            "icon": "a_1234abcd",
            "features": ["COMMUNITY"]
        }))
        .expect("server info");
        assert_eq!(info.verification_level, "High");
        assert!(info.created_at_ms.is_some());
        assert_eq!(
            info.icon_url.as_deref(),
            Some("https://cdn.discordapp.com/icons/80351110224678912/a_1234abcd.gif?size=1024")
        );

        // ShowHiddenChannels & ShowHiddenThings
        let shc = find_plugin(&list, "showHiddenChannels");
        cfg.set_plugin_setting("showHiddenChannels", "channelFilter", json!("2"));
        let shc_ctx = PluginContext::new(shc.spec(), &cfg);
        assert!(!should_show_hidden_channel(0, 5, &shc_ctx)); // text channel excluded
        assert!(!should_show_hidden_channel(2, 0, &shc_ctx)); // empty voice excluded
        assert!(should_show_hidden_channel(2, 3, &shc_ctx)); // occupied voice shown
        assert!(should_show_hidden_channel(13, 1, &shc_ctx)); // occupied stage shown

        let sht = find_plugin(&list, "showHiddenThings");
        let sht_ctx = PluginContext::new(sht.spec(), &cfg);
        assert!(sht
            .dynamic_css(&sht_ctx)
            .expect("css")
            .contains("--phencord-show-timeouts: 1"));

        // ShowTimeoutDuration live incoming hook & cache
        let std_plugin = find_plugin(&list, "showTimeoutDuration");
        let std_ctx = PluginContext::new(std_plugin.spec(), &cfg);
        let mut live_msg = json!({
            "id": "msg_timeout_live",
            "author": { "id": "user_timeout_42" },
            "member": { "communication_disabled_until": "2099-01-01T00:00:00Z" }
        });
        assert!(std_plugin.on_incoming_message(&mut live_msg, &std_ctx));
        assert!(live_msg.get("_phencord_timeout_duration").is_some());
        assert!(cached_timeout_duration("user_timeout_42").is_some());

        // SpotifyControls, SpotifyCrack, and SpotifyShareCommands current-track fallback
        let sc = find_plugin(&list, "spotifyControls");
        cfg.set_plugin_setting("spotifyControls", "hoverControls", json!(true));
        cfg.set_plugin_setting("spotifyControls", "useSpotifyUris", json!(true));
        cfg.set_plugin_setting("spotifyControls", "previousButtonRestartsTrack", json!(true));
        let sc_ctx = PluginContext::new(sc.spec(), &cfg);
        assert_eq!(
            format_spotify_link("track", "4cOdK2wGLETKBW3PvgPWqT", sc_ctx.bool("useSpotifyUris")).as_deref(),
            Some("spotify:track:4cOdK2wGLETKBW3PvgPWqT")
        );
        assert_eq!(spotify_previous_action(4_500, &sc_ctx), SpotifyPrevAction::RestartTrack);
        assert_eq!(spotify_previous_action(1_500, &sc_ctx), SpotifyPrevAction::PreviousTrack);
        assert!(sc.dynamic_css(&sc_ctx).expect("css").contains(":hover"));

        set_spotify_track_state(Some(SpotifyTrackState {
            track_id: "track123".to_owned(),
            album_id: "album456".to_owned(),
            artist_id: "artist789".to_owned(),
            title: "Song".to_owned(),
            artist: "Band".to_owned(),
            position_ms: 5_000,
            duration_ms: 180_000,
            is_playing: true,
        }));
        let share = find_plugin(&list, "spotifyShareCommands");
        let share_ctx = PluginContext::new(share.spec(), &cfg);
        let mut album_msg = json!({ "content": "/album" });
        assert!(share.on_outgoing_message(&mut album_msg, &share_ctx));
        assert_eq!(album_msg["content"], "https://open.spotify.com/album/album456");
        set_spotify_track_state(None);

        let crack = find_plugin(&list, "spotifyCrack");
        let crack_ctx = PluginContext::new(crack.spec(), &cfg);
        assert_eq!(
            spotify_auto_pause_preferences(&crack_ctx),
            SpotifyAutoPausePreferences {
                no_spotify_auto_pause: true,
                keep_spotify_activity_on_idle: false,
            }
        );
    }

    #[test]
    fn security_hardening_urls_masks_rpc_metadata_and_view_raw() {
        // PermissionFlag::mask never shifts >= 64 (returns 0 safely).
        let oob = PermissionFlag {
            bit: 64,
            key: "OUT_OF_RANGE",
            name: "Out of Range",
        };
        assert_eq!(oob.mask(), 0);

        // is_valid_http_url enforces HTTPS, rejects loopback/private IPs and BiDi chars.
        assert!(is_valid_http_url("https://example.com/ok"));
        assert!(!is_valid_http_url("http://example.com/insecure"));
        assert!(!is_valid_http_url("https://127.0.0.1/secret"));
        assert!(!is_valid_http_url("https://10.0.0.1/internal"));
        assert!(!is_valid_http_url("https://192.168.1.1/router"));
        assert!(!is_valid_http_url("https://[::1]/loopback"));
        assert!(!is_valid_http_url("https://localhost/admin"));
        assert!(!is_valid_http_url("https://example.com/\u{202E}spoof"));

        // MusicRichPresence: percent-encodes username, single-pass statusName, strips scrobbler_api/has_api_key.
        let list = plugins();
        let mrp = find_plugin(&list, "musicRichPresence");
        let mut cfg = PhencordConfig::default();
        cfg.set_plugin_setting("musicRichPresence", "scrobblerBackend", json!("lastfm"));
        cfg.set_plugin_setting("musicRichPresence", "username", json!("a/b?c#d"));
        cfg.set_plugin_setting("musicRichPresence", "shareUsername", json!(true));
        cfg.set_plugin_setting("musicRichPresence", "apiKey", json!("super_secret_key"));
        cfg.set_plugin_setting("musicRichPresence", "statusName", json!("{artist} - {title}"));
        let ctx = PluginContext::new(mrp.spec(), &cfg);
        let track = MusicTrackInfo {
            title: "Song".to_owned(),
            artist: "{title}".to_owned(), // Must NOT be re-expanded into "Song"!
            album: "Alb".to_owned(),
            ..Default::default()
        };
        let act = build_music_rich_presence(&track, false, false, &ctx).expect("activity");
        assert_eq!(act["name"], "{title} - Song");
        assert_eq!(
            act["metadata"]["button_urls"][0],
            "https://www.last.fm/user/a%2Fb%3Fc%23d"
        );
        assert!(act["metadata"].get("scrobbler_api").is_none());
        assert!(act["metadata"].get("has_api_key").is_none());

        // ViewRaw: strips expanded sensitive keys and clears cache on disable.
        let vr = find_plugin(&list, "viewRaw");
        let vr_ctx = PluginContext::new(vr.spec(), &cfg);
        let sensitive = json!({
            "id": "msg_sens_1",
            "access_token": "tok1",
            "refresh_token": "tok2",
            "webhook_token": "tok3",
            "authorization": "Bearer xyz",
            "cookie": "sid=1",
            "session_id": "sess",
            "backup_codes": ["111"],
            "totp": "123456",
            "billing": { "card": "4242" },
            "payment": { "iban": "DE00" },
            "content": "public"
        });
        let rendered = inspect_raw_object(RawInspectKind::Message, &sensitive, &vr_ctx)
            .expect("raw message");
        for leak in [
            "tok1", "tok2", "tok3", "Bearer xyz", "sid=1", "sess", "111", "123456", "4242", "DE00",
        ] {
            assert!(!rendered.contains(leak), "leaked sensitive value {leak}");
        }
        assert!(rendered.contains("public"));
        let mut msg = sensitive.clone();
        assert!(!vr.on_incoming_message(&mut msg, &vr_ctx));
        assert!(cached_raw_message("msg_sens_1").is_some());
        vr.on_disable(&vr_ctx);
        assert!(cached_raw_message("msg_sens_1").is_none());
    }
}
