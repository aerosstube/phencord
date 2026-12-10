//! Core required plugins and lazy `_api/*` dependency modules ported natively from Vencord
//! (plus Phencord's built-in `AccessGate`).
//!
//! - Required plugins (`required: true, hidden: false, default_enabled: true`) appear in
//!   Settings -> Plugins -> **Required Plugins** and activate at boot.
//! - Non-required `_api/*` modules (`required: false, hidden: true, default_enabled: false`)
//!   stay hidden from the main Plugins grid and activate strictly lazily when a dependent
//!   plugin enables them, cleaning up all state in `on_disable()`.

use std::collections::{BTreeMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, PoisonError, RwLock};

use phencord_common::health::{self, SubsystemStatus};
use phencord_common::PhencordConfig;
use phencord_themes::ThemeEngine;
use serde::{Deserialize, Serialize};

use crate::plugins::api::{
    filter_url_query_params, mutate_json_content, rewrite_urls_in_text, HookCaps, NativePlugin,
    PluginContext, PluginSpec, SelectChoice, SettingDef, SettingKind,
};

// ---------------------------------------------------------------------------
// Lock helpers & shared capacity limits (poison-safe, zero `.unwrap()`)
// ---------------------------------------------------------------------------

const MAX_NOTICES_QUEUE: usize = 64;
const MAX_API_REGISTRY_ENTRIES: usize = 256;

fn read_lock<T>(lock: &RwLock<T>) -> std::sync::RwLockReadGuard<'_, T> {
    lock.read().unwrap_or_else(PoisonError::into_inner)
}

fn write_lock<T>(lock: &RwLock<T>) -> std::sync::RwLockWriteGuard<'_, T> {
    lock.write().unwrap_or_else(PoisonError::into_inner)
}

// ---------------------------------------------------------------------------
// 1. AccessGate (`_core/accessGate`) — Phencord Required Core
// ---------------------------------------------------------------------------

static ACCESS_GATE_ACTIVE: AtomicBool = AtomicBool::new(false);

const ACCESS_GATE_SPEC: PluginSpec = PluginSpec {
    id: "_core/accessGate",
    name: "AccessGate",
    description: "Unlocks Discord Phoenix client access and disables beta locks",
    authors: &["aerosstube"],
    tags: &[],
    required: true,
    hidden: false,
    requires_restart: true,
    default_enabled: true,
    dependencies: &[],
    capabilities: HookCaps::NONE,
    settings: &[],
};

struct AccessGatePlugin;

impl NativePlugin for AccessGatePlugin {
    fn spec(&self) -> &'static PluginSpec {
        &ACCESS_GATE_SPEC
    }

    fn on_enable(&self, _ctx: &PluginContext<'_>) {
        ACCESS_GATE_ACTIVE.store(true, Ordering::Release);
        if let Some(status) = access_gate_status() {
            log::debug!(
                "core_api/accessGate: active (state={:?}, detail={})",
                status.state,
                status.detail
            );
        }
    }

    fn on_disable(&self, _ctx: &PluginContext<'_>) {
        ACCESS_GATE_ACTIVE.store(false, Ordering::Release);
    }
}

#[allow(dead_code)]
pub fn is_access_gate_active() -> bool {
    ACCESS_GATE_ACTIVE.load(Ordering::Acquire)
}

#[allow(dead_code)]
pub fn access_gate_status() -> Option<SubsystemStatus> {
    health::snapshot().subsystems.remove("access_gate")
}

// ---------------------------------------------------------------------------
// 2. Settings (`_core/settings`) — Required Core
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[allow(dead_code)]
pub enum SettingsLocation {
    Top,
    #[default]
    AboveNitro,
    BelowNitro,
    AboveActivity,
    BelowActivity,
    Bottom,
}

impl SettingsLocation {
    pub fn from_setting_str(raw: &str) -> Self {
        match raw.trim() {
            "top" => Self::Top,
            "aboveNitro" => Self::AboveNitro,
            "belowNitro" => Self::BelowNitro,
            "aboveActivity" => Self::AboveActivity,
            "belowActivity" => Self::BelowActivity,
            "bottom" => Self::Bottom,
            _ => Self::AboveNitro,
        }
    }

    #[allow(dead_code)]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Top => "top",
            Self::AboveNitro => "aboveNitro",
            Self::BelowNitro => "belowNitro",
            Self::AboveActivity => "aboveActivity",
            Self::BelowActivity => "belowActivity",
            Self::Bottom => "bottom",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[allow(dead_code)]
pub struct SettingsStateSnapshot {
    pub active: bool,
    pub settings_location: SettingsLocation,
    pub use_quick_css: bool,
    pub include_vencord_info_when_copying: bool,
}

impl Default for SettingsStateSnapshot {
    fn default() -> Self {
        Self {
            active: false,
            settings_location: SettingsLocation::AboveNitro,
            use_quick_css: true,
            include_vencord_info_when_copying: true,
        }
    }
}

static SETTINGS_STATE: LazyLock<RwLock<SettingsStateSnapshot>> =
    LazyLock::new(|| RwLock::new(SettingsStateSnapshot::default()));

const SETTINGS_LOCATION_CHOICES: &[SelectChoice] = &[
    SelectChoice {
        label: "At the very top",
        value: "top",
    },
    SelectChoice {
        label: "Above the Nitro section",
        value: "aboveNitro",
    },
    SelectChoice {
        label: "Below the Nitro section",
        value: "belowNitro",
    },
    SelectChoice {
        label: "Above Activity Settings",
        value: "aboveActivity",
    },
    SelectChoice {
        label: "Below Activity Settings",
        value: "belowActivity",
    },
    SelectChoice {
        label: "At the very bottom",
        value: "bottom",
    },
];

const SETTINGS_DEFS: &[SettingDef] = &[
    SettingDef {
        key: "settingsLocation",
        label: "Settings Location",
        description: "Where to put the Vencord settings section",
        kind: SettingKind::Select {
            default: "aboveNitro",
            options: SETTINGS_LOCATION_CHOICES,
        },
        requires_restart: false,
    },
    SettingDef {
        key: "useQuickCss",
        label: "Use QuickCSS",
        description: "Enable QuickCSS custom styling",
        kind: SettingKind::Bool { default: true },
        requires_restart: false,
    },
    SettingDef {
        key: "includeVencordInfoWhenCopying",
        label: "Include Vencord Info When Copying",
        description: "Also copy Vencord info (Vencord, Electron, Chromium) when clicking the version info in the bottom left area of the Settings page",
        kind: SettingKind::Bool { default: true },
        requires_restart: false,
    },
];

const SETTINGS_SPEC: PluginSpec = PluginSpec {
    id: "_core/settings",
    name: "Settings",
    description: "Adds Settings UI and debug info",
    authors: &["aerosstube"],
    tags: &[],
    required: true,
    hidden: false,
    requires_restart: true,
    default_enabled: true,
    dependencies: &[],
    capabilities: HookCaps::NONE,
    settings: SETTINGS_DEFS,
};

struct SettingsPlugin;

impl SettingsPlugin {
    fn sync_state(ctx: &PluginContext<'_>) {
        let location = SettingsLocation::from_setting_str(ctx.str("settingsLocation"));
        let use_quick_css = ctx.bool("useQuickCss") && ctx.config.custom_css_enabled;
        let include_info = ctx.bool("includeVencordInfoWhenCopying");
        let mut st = write_lock(&SETTINGS_STATE);
        st.active = true;
        st.settings_location = location;
        st.use_quick_css = use_quick_css;
        st.include_vencord_info_when_copying = include_info;
    }
}

impl NativePlugin for SettingsPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &SETTINGS_SPEC
    }

    fn on_enable(&self, ctx: &PluginContext<'_>) {
        Self::sync_state(ctx);
    }

    fn on_settings_changed(&self, ctx: &PluginContext<'_>) {
        Self::sync_state(ctx);
    }

    fn on_disable(&self, _ctx: &PluginContext<'_>) {
        *write_lock(&SETTINGS_STATE) = SettingsStateSnapshot::default();
    }
}

#[allow(dead_code)]
pub fn settings_state() -> SettingsStateSnapshot {
    *read_lock(&SETTINGS_STATE)
}

#[allow(dead_code)]
pub fn format_version_copy_info(base_version: &str) -> String {
    let st = settings_state();
    if !st.active || !st.include_vencord_info_when_copying {
        return base_version.to_owned();
    }
    let trimmed = base_version.trim_end();
    format!(
        "{trimmed}\nPhencord Native ({}/{}), QuickCSS: {}",
        std::env::consts::OS,
        std::env::consts::ARCH,
        if st.use_quick_css { "on" } else { "off" }
    )
}

// ---------------------------------------------------------------------------
// 3. NoTrack (`_core/noTrack`) — Required Core
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[allow(dead_code)]
pub struct NoTrackSnapshot {
    pub active: bool,
    pub disable_analytics: bool,
    pub allow_badge_tracking: bool,
    pub enable_sentry: bool,
    pub blocked_events: u64,
    pub stripped_fields: u64,
}

impl Default for NoTrackSnapshot {
    fn default() -> Self {
        Self {
            active: false,
            disable_analytics: true,
            allow_badge_tracking: true,
            enable_sentry: false,
            blocked_events: 0,
            stripped_fields: 0,
        }
    }
}

static NO_TRACK_STATE: LazyLock<RwLock<NoTrackSnapshot>> =
    LazyLock::new(|| RwLock::new(NoTrackSnapshot::default()));

const NO_TRACK_SETTINGS: &[SettingDef] = &[
    SettingDef {
        key: "disableAnalytics",
        label: "Disable Analytics",
        description: "Block Discord's tracking analytics",
        kind: SettingKind::Bool { default: true },
        requires_restart: true,
    },
    SettingDef {
        key: "allowBadgeTracking",
        label: "Allow Badge Tracking",
        description: "Still send the events needed for badges to track your progress (eg: hours played, hours streamed)",
        kind: SettingKind::Bool { default: true },
        requires_restart: true,
    },
    SettingDef {
        key: "enableSentry",
        label: "Enable Sentry",
        description: "Allow Sentry crash reporting (disabled by default)",
        kind: SettingKind::Bool { default: false },
        requires_restart: true,
    },
];

const NO_TRACK_SPEC: PluginSpec = PluginSpec {
    id: "_core/noTrack",
    name: "NoTrack",
    description: "Disable Discord's tracking (analytics/'science'), metrics and Sentry crash reporting",
    authors: &["aerosstube"],
    tags: &[],
    required: true,
    hidden: false,
    requires_restart: true,
    default_enabled: true,
    dependencies: &[],
    capabilities: HookCaps::NONE,
    settings: NO_TRACK_SETTINGS,
};

const ANALYTICS_PAYLOAD_KEYS: &[&str] = &[
    "analytics_location",
    "analytics_source",
    "client_track_timestamp",
    "science_context",
    "telemetry",
];

const SENTRY_PAYLOAD_KEYS: &[&str] = &["sentry_trace", "baggage"];

const BADGE_PROGRESS_EVENTS: &[&str] = &[
    "running_game_update",
    "game_console_activity",
    "launch_game",
    "activity_updated",
    "stream_started",
    "stream_ended",
    "quest_heartbeat",
    "quest_progress",
];

const DISCORD_ANALYTICS_QUERY_PARAMS: &[&str] = &[
    "utm_source",
    "utm_medium",
    "utm_campaign",
    "utm_term",
    "utm_content",
    "discord_analytics",
    "client_track_timestamp",
];

fn is_discord_app_url(url: &str) -> bool {
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
        .unwrap_or("");
    let host = rest
        .split(['/', '?', '#'])
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    matches!(
        host.as_str(),
        "discord.com" | "www.discord.com" | "ptb.discord.com" | "canary.discord.com" | "discordapp.com"
    )
}

fn sanitize_discord_tracking_url(url: &str) -> Option<String> {
    if !is_discord_app_url(url) {
        return None;
    }
    filter_url_query_params(url, |key| {
        let lower = key.to_ascii_lowercase();
        DISCORD_ANALYTICS_QUERY_PARAMS.contains(&lower.as_str())
    })
}

struct NoTrackPlugin;

impl NoTrackPlugin {
    fn sync_state(ctx: &PluginContext<'_>) {
        let mut st = write_lock(&NO_TRACK_STATE);
        st.active = true;
        st.disable_analytics = ctx.bool("disableAnalytics");
        st.allow_badge_tracking = ctx.bool("allowBadgeTracking");
        st.enable_sentry = ctx.bool("enableSentry");
    }
}

impl NativePlugin for NoTrackPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &NO_TRACK_SPEC
    }

    fn on_enable(&self, ctx: &PluginContext<'_>) {
        Self::sync_state(ctx);
    }

    fn on_settings_changed(&self, ctx: &PluginContext<'_>) {
        Self::sync_state(ctx);
    }

    fn on_disable(&self, _ctx: &PluginContext<'_>) {
        *write_lock(&NO_TRACK_STATE) = NoTrackSnapshot::default();
    }

    fn on_outgoing_message(&self, msg: &mut serde_json::Value, ctx: &PluginContext<'_>) -> bool {
        let disable_analytics = ctx.bool("disableAnalytics");
        let enable_sentry = ctx.bool("enableSentry");
        let mut modified = false;
        let mut stripped = 0u64;

        if let Some(obj) = msg.as_object_mut() {
            if disable_analytics {
                for &key in ANALYTICS_PAYLOAD_KEYS {
                    if obj.remove(key).is_some() {
                        modified = true;
                        stripped += 1;
                    }
                }
            }
            if !enable_sentry {
                for &key in SENTRY_PAYLOAD_KEYS {
                    if obj.remove(key).is_some() {
                        modified = true;
                        stripped += 1;
                    }
                }
            }
        }

        if disable_analytics
            && mutate_json_content(msg, |content| {
                rewrite_urls_in_text(content, sanitize_discord_tracking_url)
            })
        {
            modified = true;
            stripped += 1;
        }

        if stripped > 0 {
            let mut st = write_lock(&NO_TRACK_STATE);
            st.stripped_fields = st.stripped_fields.saturating_add(stripped);
        }

        modified
    }
}

#[allow(dead_code)]
pub fn no_track_snapshot() -> NoTrackSnapshot {
    *read_lock(&NO_TRACK_STATE)
}

/// Returns `true` when `NoTrack` is active and `url_or_path` targets a Discord analytics,
/// metrics, or (unless `enableSentry` is enabled) Sentry crash-reporting endpoint.
#[allow(dead_code)]
pub fn should_block_telemetry_endpoint(url_or_path: &str) -> bool {
    let lower = url_or_path.to_ascii_lowercase();
    let (active, disable_analytics, enable_sentry) = {
        let st = read_lock(&NO_TRACK_STATE);
        (st.active, st.disable_analytics, st.enable_sentry)
    };
    if !active {
        return false;
    }

    let is_sentry = lower.contains("sentry.io")
        || lower.contains("/error-reporting-proxy")
        || lower.contains("/sentry/");
    if is_sentry && !enable_sentry {
        let mut st = write_lock(&NO_TRACK_STATE);
        st.blocked_events = st.blocked_events.saturating_add(1);
        return true;
    }

    let is_analytics = lower.contains("/science")
        || lower.contains("/metrics")
        || lower.contains("/track")
        || lower.contains("analytics.discord");
    if is_analytics && disable_analytics {
        let mut st = write_lock(&NO_TRACK_STATE);
        st.blocked_events = st.blocked_events.saturating_add(1);
        return true;
    }

    false
}

/// Returns `true` when a Flux `TRACK` event should be dropped under current `NoTrack` settings.
#[allow(dead_code)]
pub fn should_block_track_event(event_name: &str) -> bool {
    let (active, disable_analytics, allow_badge_tracking) = {
        let st = read_lock(&NO_TRACK_STATE);
        (st.active, st.disable_analytics, st.allow_badge_tracking)
    };
    if !active || !disable_analytics {
        return false;
    }
    let normalized = event_name.trim().to_ascii_lowercase();
    if allow_badge_tracking && BADGE_PROGRESS_EVENTS.contains(&normalized.as_str()) {
        return false;
    }
    let mut st = write_lock(&NO_TRACK_STATE);
    st.blocked_events = st.blocked_events.saturating_add(1);
    true
}

// ---------------------------------------------------------------------------
// 4. FixDiscordCss (`_core/fixDiscordCss`) — Required Core
// ---------------------------------------------------------------------------

static FIX_DISCORD_CSS_ACTIVE: AtomicBool = AtomicBool::new(false);

/// Non-destructive CSS polish & performance fixes (avoids overriding semantic color tokens
/// so native Light/Dark/Ash/Onyx/Nitro themes remain untouched).
const FIX_DISCORD_CSS_RULES: &str = r#"/* Phencord FixDiscordCss — mitigates Discord's expensive :has(.gameOption_) layout lag & scroll jank */
:root {
    --phencord-fix-discord-css: 1;
}
[class*="gameOption_"],
[class*="membersWrap_"],
[class*="messagesWrapper_"] {
    contain: layout style;
}
[class*="scroller_"] {
    overflow-anchor: auto;
    will-change: auto;
}
[class*="layerContainer_"] [class*="backdrop_"] {
    contain: strict;
}
"#;

const FIX_DISCORD_CSS_SPEC: PluginSpec = PluginSpec {
    id: "_core/fixDiscordCss",
    name: "FixDiscordCss",
    description: "Fixes Discord's css lag",
    authors: &["aerosstube"],
    tags: &[],
    required: true,
    hidden: false,
    requires_restart: false,
    default_enabled: true,
    dependencies: &[],
    capabilities: HookCaps::DYNAMIC_THEME,
    settings: &[],
};

struct FixDiscordCssPlugin;

impl NativePlugin for FixDiscordCssPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &FIX_DISCORD_CSS_SPEC
    }

    fn on_enable(&self, ctx: &PluginContext<'_>) {
        FIX_DISCORD_CSS_ACTIVE.store(true, Ordering::Release);
        self.sync_theme(ctx);
    }

    fn on_disable(&self, ctx: &PluginContext<'_>) {
        FIX_DISCORD_CSS_ACTIVE.store(false, Ordering::Release);
        ctx.clear_css();
        ctx.clear_semantic_tokens();
    }

    fn dynamic_css(&self, _ctx: &PluginContext<'_>) -> Option<String> {
        Some(FIX_DISCORD_CSS_RULES.to_owned())
    }
}

#[allow(dead_code)]
pub fn is_fix_discord_css_active() -> bool {
    FIX_DISCORD_CSS_ACTIVE.load(Ordering::Acquire)
}

// ---------------------------------------------------------------------------
// 5. ConcatenatedComponentExtractor (`_core/concatenatedComponentExtractor`) — Required Core
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[allow(dead_code)]
pub struct ExtractedComponent {
    pub name: String,
    pub module_group: String,
    pub available: bool,
}

#[derive(Default)]
struct ExtractedComponentsState {
    active: bool,
    components: BTreeMap<String, ExtractedComponent>,
}

static EXTRACTED_COMPONENTS: LazyLock<RwLock<ExtractedComponentsState>> =
    LazyLock::new(|| RwLock::new(ExtractedComponentsState::default()));

const EXTRACTOR_SPEC: PluginSpec = PluginSpec {
    id: "_core/concatenatedComponentExtractor",
    name: "ConcatenatedComponentExtractor",
    description: "Extract components that have been concatenated by the bundler",
    authors: &["aerosstube"],
    tags: &[],
    required: true,
    hidden: false,
    requires_restart: true,
    default_enabled: true,
    dependencies: &[],
    capabilities: HookCaps::NONE,
    settings: &[],
};

struct ConcatenatedComponentExtractorPlugin;

impl NativePlugin for ConcatenatedComponentExtractorPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &EXTRACTOR_SPEC
    }

    fn on_enable(&self, _ctx: &PluginContext<'_>) {
        let mut st = write_lock(&EXTRACTED_COMPONENTS);
        st.active = true;
        st.components.clear();
        for (name, group) in [
            ("ColorPicker", "ui.color"),
            ("Slider", "ui.controls"),
            ("RoleMention", "chat.mentions"),
            ("Switch", "ui.controls"),
            ("Select", "ui.controls"),
        ] {
            st.components.insert(
                name.to_owned(),
                ExtractedComponent {
                    name: name.to_owned(),
                    module_group: group.to_owned(),
                    available: true,
                },
            );
        }
    }

    fn on_disable(&self, _ctx: &PluginContext<'_>) {
        let mut st = write_lock(&EXTRACTED_COMPONENTS);
        st.active = false;
        st.components.clear();
    }
}

#[allow(dead_code)]
pub fn register_extracted_component(name: &str, module_group: &str) -> bool {
    let mut st = write_lock(&EXTRACTED_COMPONENTS);
    if !st.active || name.trim().is_empty() {
        return false;
    }
    if !st.components.contains_key(name) && st.components.len() >= MAX_API_REGISTRY_ENTRIES {
        return false;
    }
    st.components.insert(
        name.to_owned(),
        ExtractedComponent {
            name: name.to_owned(),
            module_group: module_group.to_owned(),
            available: true,
        },
    );
    true
}

#[allow(dead_code)]
pub fn get_extracted_component(name: &str) -> Option<ExtractedComponent> {
    let st = read_lock(&EXTRACTED_COMPONENTS);
    if !st.active {
        return None;
    }
    st.components.get(name).cloned()
}

#[allow(dead_code)]
pub fn list_extracted_components() -> Vec<ExtractedComponent> {
    let st = read_lock(&EXTRACTED_COMPONENTS);
    if !st.active {
        return Vec::new();
    }
    st.components.values().cloned().collect()
}

// ---------------------------------------------------------------------------
// 6. SupportHelper (`_core/supportHelper`) — Required Core
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[allow(dead_code)]
pub struct SupportDiagnosticsSnapshot {
    pub active: bool,
    pub os: String,
    pub arch: String,
    pub safe_mode: bool,
    pub active_theme: Option<String>,
    pub plugin_override_count: usize,
    pub configured_enabled_plugins: Vec<String>,
    pub subsystem_states: BTreeMap<String, String>,
}

static SUPPORT_HELPER_STATE: LazyLock<RwLock<SupportDiagnosticsSnapshot>> =
    LazyLock::new(|| RwLock::new(SupportDiagnosticsSnapshot::default()));

const SUPPORT_HELPER_SPEC: PluginSpec = PluginSpec {
    id: "_core/supportHelper",
    name: "SupportHelper",
    description: "Helps us provide support to you",
    authors: &["aerosstube"],
    tags: &[],
    required: true,
    hidden: false,
    requires_restart: true,
    default_enabled: true,
    dependencies: &["_api/userSettings"],
    capabilities: HookCaps::NONE,
    settings: &[],
};

/// Redacts OS user home directories and local filesystem paths from support debug strings so
/// usernames and machine paths are never accidentally leaked into public support channels.
pub fn redact_local_paths(raw: &str) -> String {
    let mut text = raw.to_owned();
    for env_key in ["HOME", "USERPROFILE"] {
        if let Ok(home) = std::env::var(env_key) {
            let trimmed = home.trim_end_matches(['/', '\\']);
            if trimmed.len() >= 3 {
                text = text.replace(trimmed, "<home>");
            }
        }
    }

    // Redact generic `/Users/<name>` and `/home/<name>` prefixes.
    for prefix in ["/Users/", "/home/"] {
        let mut out = String::with_capacity(text.len());
        let mut rest = text.as_str();
        while let Some(pos) = rest.find(prefix) {
            out.push_str(&rest[..pos]);
            let after = &rest[pos + prefix.len()..];
            let user_len = after
                .find(['/', '\\', ' ', '\t', '\n', '\r', '"', '\'', ')', '`', ',', ';'])
                .unwrap_or(after.len());
            if user_len > 0 {
                out.push_str("<home>");
                rest = &after[user_len..];
            } else {
                out.push_str(prefix);
                rest = after;
            }
        }
        out.push_str(rest);
        text = out;
    }

    // Redact Windows `C:\Users\<name>` / `C:/Users/<name>` prefixes (any ASCII drive letter).
    let mut out = String::with_capacity(text.len());
    let bytes = text.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if i + 9 <= bytes.len()
            && bytes[i].is_ascii_alphabetic()
            && bytes[i + 1] == b':'
            && matches!(bytes[i + 2], b'\\' | b'/')
            && text[i + 3..].len() >= 6
            && text[i + 3..i + 8].eq_ignore_ascii_case("users")
            && matches!(bytes[i + 8], b'\\' | b'/')
        {
            let after = &text[i + 9..];
            let user_len = after
                .find(['/', '\\', ' ', '\t', '\n', '\r', '"', '\'', ')', '`', ',', ';'])
                .unwrap_or(after.len());
            if user_len > 0 {
                out.push_str("<home>");
                i += 9 + user_len;
                continue;
            }
        }
        if let Some(ch) = text[i..].chars().next() {
            out.push(ch);
            i += ch.len_utf8();
        } else {
            break;
        }
    }
    out
}

fn sanitize_theme_name_for_support(raw: &str) -> String {
    if raw.contains('/') || raw.contains('\\') {
        let base = raw.rsplit(['/', '\\']).next().unwrap_or(raw);
        if !base.is_empty() {
            return base.to_owned();
        }
    }
    redact_local_paths(raw)
}

fn collect_support_snapshot(cfg: &PhencordConfig) -> SupportDiagnosticsSnapshot {
    let health_snap = health::snapshot();
    let theme_snap = ThemeEngine::global().snapshot();
    let mut configured_enabled: Vec<String> = cfg
        .plugins
        .iter()
        .filter_map(|(k, &v)| if v { Some(k.clone()) } else { None })
        .collect();
    if cfg.fake_nitro.enabled {
        configured_enabled.push("fakeNitro".to_owned());
    }
    configured_enabled.sort();
    configured_enabled.dedup();

    let subsystem_states = health_snap
        .subsystems
        .into_iter()
        .map(|(k, v)| (k, format!("{:?}: {}", v.state, redact_local_paths(&v.detail))))
        .collect();

    SupportDiagnosticsSnapshot {
        active: true,
        os: std::env::consts::OS.to_owned(),
        arch: std::env::consts::ARCH.to_owned(),
        safe_mode: cfg.safe_mode || health_snap.safe_mode,
        active_theme: theme_snap
            .active_theme
            .map(|t| sanitize_theme_name_for_support(&t)),
        plugin_override_count: ThemeEngine::global().plugin_override_count(),
        configured_enabled_plugins: configured_enabled,
        subsystem_states,
    }
}

#[allow(dead_code)]
pub fn support_diagnostics_snapshot() -> SupportDiagnosticsSnapshot {
    read_lock(&SUPPORT_HELPER_STATE).clone()
}

#[allow(dead_code)]
pub fn format_support_debug_report(snap: &SupportDiagnosticsSnapshot) -> String {
    let theme = snap
        .active_theme
        .as_deref()
        .map(sanitize_theme_name_for_support)
        .unwrap_or_else(|| "none".to_owned());
    let mut lines = vec![
        "**Phencord Debug Info**".to_owned(),
        format!("- Platform: `{}/{}`", snap.os, snap.arch),
        format!("- Safe Mode: `{}`", snap.safe_mode),
        format!("- Active Theme: `{theme}`"),
        format!("- Theme Plugin Overrides: `{}`", snap.plugin_override_count),
        format!(
            "- Enabled Plugins (config): `{}`",
            snap.configured_enabled_plugins.len()
        ),
    ];
    for (name, status) in &snap.subsystem_states {
        lines.push(format!("- Subsystem `{name}`: {}", redact_local_paths(status)));
    }
    lines.join("\n")
}

struct SupportHelperPlugin;

impl NativePlugin for SupportHelperPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &SUPPORT_HELPER_SPEC
    }

    fn on_enable(&self, ctx: &PluginContext<'_>) {
        *write_lock(&SUPPORT_HELPER_STATE) = collect_support_snapshot(ctx.config);
    }

    fn on_settings_changed(&self, ctx: &PluginContext<'_>) {
        *write_lock(&SUPPORT_HELPER_STATE) = collect_support_snapshot(ctx.config);
    }

    fn on_disable(&self, _ctx: &PluginContext<'_>) {
        *write_lock(&SUPPORT_HELPER_STATE) = SupportDiagnosticsSnapshot::default();
    }

    fn on_outgoing_message(&self, msg: &mut serde_json::Value, ctx: &PluginContext<'_>) -> bool {
        mutate_json_content(msg, |content| {
            let trimmed = content.trim();
            if trimmed == "/vencord-debug" || trimmed == "/phencord-debug" {
                let snap = collect_support_snapshot(ctx.config);
                *write_lock(&SUPPORT_HELPER_STATE) = snap.clone();
                Some(format_support_debug_report(&snap))
            } else if trimmed == "/vencord-plugins" || trimmed == "/phencord-plugins" {
                let snap = collect_support_snapshot(ctx.config);
                let list = if snap.configured_enabled_plugins.is_empty() {
                    "(none)".to_owned()
                } else {
                    snap.configured_enabled_plugins.join(", ")
                };
                Some(format!("**Enabled Plugins:** {list}"))
            } else {
                None
            }
        })
    }
}

// ---------------------------------------------------------------------------
// 7. NoticesAPI (`_api/notices`) — Required API
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[allow(dead_code)]
pub enum NoticeType {
    Generic,
    Danger,
    Warning,
    Info,
    Brand,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[allow(dead_code)]
pub struct NoticeEntry {
    pub id: u64,
    pub plugin_id: String,
    pub notice_type: NoticeType,
    pub message: String,
    pub button_text: Option<String>,
    pub persistent: bool,
}

#[derive(Default)]
struct NoticesState {
    active: bool,
    queue: VecDeque<NoticeEntry>,
}

static NOTICES_STATE: LazyLock<RwLock<NoticesState>> =
    LazyLock::new(|| RwLock::new(NoticesState::default()));
static NOTICE_SEQ: AtomicU64 = AtomicU64::new(1);

const NOTICES_API_SPEC: PluginSpec = PluginSpec {
    id: "_api/notices",
    name: "NoticesAPI",
    description: "Fixes notices being automatically dismissed",
    authors: &["aerosstube"],
    tags: &[],
    required: true,
    hidden: false,
    requires_restart: true,
    default_enabled: true,
    dependencies: &[],
    capabilities: HookCaps::NOTIFICATIONS,
    settings: &[],
};

struct NoticesApiPlugin;

impl NativePlugin for NoticesApiPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &NOTICES_API_SPEC
    }

    fn on_enable(&self, _ctx: &PluginContext<'_>) {
        write_lock(&NOTICES_STATE).active = true;
    }

    fn on_disable(&self, _ctx: &PluginContext<'_>) {
        let mut st = write_lock(&NOTICES_STATE);
        st.active = false;
        st.queue.clear();
    }
}

#[allow(dead_code)]
pub fn push_notice(
    plugin_id: &str,
    notice_type: NoticeType,
    message: &str,
    button_text: Option<&str>,
    persistent: bool,
) -> Option<u64> {
    let mut st = write_lock(&NOTICES_STATE);
    if !st.active || message.trim().is_empty() {
        return None;
    }
    while st.queue.len() >= MAX_NOTICES_QUEUE {
        st.queue.pop_front();
    }
    let id = NOTICE_SEQ.fetch_add(1, Ordering::Relaxed);
    st.queue.push_back(NoticeEntry {
        id,
        plugin_id: plugin_id.to_owned(),
        notice_type,
        message: message.to_owned(),
        button_text: button_text.map(str::to_owned),
        persistent,
    });
    Some(id)
}

#[allow(dead_code)]
pub fn current_notice() -> Option<NoticeEntry> {
    let st = read_lock(&NOTICES_STATE);
    if !st.active {
        return None;
    }
    st.queue.front().cloned()
}

#[allow(dead_code)]
pub fn dismiss_notice(id: u64) -> bool {
    let mut st = write_lock(&NOTICES_STATE);
    let before = st.queue.len();
    st.queue.retain(|n| n.id != id);
    st.queue.len() != before
}

#[allow(dead_code)]
pub fn pending_notice_count() -> usize {
    let st = read_lock(&NOTICES_STATE);
    if !st.active {
        return 0;
    }
    st.queue.len()
}

// ---------------------------------------------------------------------------
// 8. BadgeAPI (`_api/badges`) — Required API
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[allow(dead_code)]
pub enum BadgePosition {
    #[default]
    Start,
    End,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[allow(dead_code)]
pub struct UserBadge {
    pub id: String,
    pub plugin_id: String,
    pub description: String,
    pub icon_url: Option<String>,
    pub link: Option<String>,
    pub position: BadgePosition,
    /// `None` applies globally; `Some(user_id)` applies only to that Discord user ID.
    pub target_user_id: Option<String>,
}

#[derive(Default)]
struct BadgeState {
    active: bool,
    badges: BTreeMap<String, UserBadge>,
}

static BADGE_STATE: LazyLock<RwLock<BadgeState>> =
    LazyLock::new(|| RwLock::new(BadgeState::default()));

const BADGE_API_SPEC: PluginSpec = PluginSpec {
    id: "_api/badges",
    name: "BadgeAPI",
    description: "API to add badges to users",
    authors: &["aerosstube"],
    tags: &[],
    required: true,
    hidden: false,
    requires_restart: true,
    default_enabled: true,
    dependencies: &[],
    capabilities: HookCaps::NONE,
    settings: &[],
};

struct BadgeApiPlugin;

impl NativePlugin for BadgeApiPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &BADGE_API_SPEC
    }

    fn on_enable(&self, _ctx: &PluginContext<'_>) {
        write_lock(&BADGE_STATE).active = true;
    }

    fn on_disable(&self, _ctx: &PluginContext<'_>) {
        let mut st = write_lock(&BADGE_STATE);
        st.active = false;
        st.badges.clear();
    }
}

#[allow(dead_code)]
pub fn register_badge(badge: UserBadge) -> bool {
    let mut st = write_lock(&BADGE_STATE);
    if !st.active || badge.id.trim().is_empty() {
        return false;
    }
    if !st.badges.contains_key(&badge.id) && st.badges.len() >= MAX_API_REGISTRY_ENTRIES {
        return false;
    }
    st.badges.insert(badge.id.clone(), badge);
    true
}

#[allow(dead_code)]
pub fn unregister_badge(id: &str) -> bool {
    write_lock(&BADGE_STATE).badges.remove(id).is_some()
}

#[allow(dead_code)]
pub fn badges_for_user(user_id: &str) -> Vec<UserBadge> {
    let st = read_lock(&BADGE_STATE);
    if !st.active {
        return Vec::new();
    }
    st.badges
        .values()
        .filter(|b| {
            b.target_user_id
                .as_deref()
                .is_none_or(|target| target == user_id)
        })
        .cloned()
        .collect()
}

// ---------------------------------------------------------------------------
// 9. ContextMenuAPI (`_api/contextMenu`) — Required API
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[allow(dead_code)]
pub struct ContextMenuItem {
    pub id: String,
    pub plugin_id: String,
    pub nav_id: String,
    pub label: String,
    pub danger: bool,
    pub priority: i32,
}

#[derive(Default)]
struct ContextMenuState {
    active: bool,
    items: BTreeMap<String, Vec<ContextMenuItem>>,
}

static CONTEXT_MENU_STATE: LazyLock<RwLock<ContextMenuState>> =
    LazyLock::new(|| RwLock::new(ContextMenuState::default()));

const CONTEXT_MENU_API_SPEC: PluginSpec = PluginSpec {
    id: "_api/contextMenu",
    name: "ContextMenuAPI",
    description: "API for adding/removing items to/from context menus.",
    authors: &["aerosstube"],
    tags: &[],
    required: true,
    hidden: false,
    requires_restart: true,
    default_enabled: true,
    dependencies: &[],
    capabilities: HookCaps::NONE,
    settings: &[],
};

struct ContextMenuApiPlugin;

impl NativePlugin for ContextMenuApiPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &CONTEXT_MENU_API_SPEC
    }

    fn on_enable(&self, _ctx: &PluginContext<'_>) {
        write_lock(&CONTEXT_MENU_STATE).active = true;
    }

    fn on_disable(&self, _ctx: &PluginContext<'_>) {
        let mut st = write_lock(&CONTEXT_MENU_STATE);
        st.active = false;
        st.items.clear();
    }
}

#[allow(dead_code)]
pub fn add_context_menu_patch(item: ContextMenuItem) -> bool {
    let mut st = write_lock(&CONTEXT_MENU_STATE);
    if !st.active || item.nav_id.trim().is_empty() || item.id.trim().is_empty() {
        return false;
    }
    let already_exists = st
        .items
        .get(&item.nav_id)
        .is_some_and(|list| list.iter().any(|existing| existing.id == item.id));
    if !already_exists {
        let total_items: usize = st.items.values().map(Vec::len).sum();
        if total_items >= MAX_API_REGISTRY_ENTRIES
            || (!st.items.contains_key(&item.nav_id) && st.items.len() >= MAX_API_REGISTRY_ENTRIES)
        {
            return false;
        }
    }
    let list = st.items.entry(item.nav_id.clone()).or_default();
    list.retain(|existing| existing.id != item.id);
    list.push(item);
    list.sort_by(|a, b| a.priority.cmp(&b.priority).then_with(|| a.id.cmp(&b.id)));
    true
}

#[allow(dead_code)]
pub fn remove_context_menu_patch(nav_id: &str, item_id: &str) -> bool {
    let mut st = write_lock(&CONTEXT_MENU_STATE);
    let removed = {
        let Some(list) = st.items.get_mut(nav_id) else {
            return false;
        };
        let before = list.len();
        list.retain(|item| item.id != item_id);
        list.len() != before
    };
    if st.items.get(nav_id).is_some_and(Vec::is_empty) {
        st.items.remove(nav_id);
    }
    removed
}

#[allow(dead_code)]
pub fn context_menu_items(nav_id: &str) -> Vec<ContextMenuItem> {
    let st = read_lock(&CONTEXT_MENU_STATE);
    if !st.active {
        return Vec::new();
    }
    st.items.get(nav_id).cloned().unwrap_or_default()
}

// ---------------------------------------------------------------------------
// 10. ChatInputButtonAPI (`_api/chatButtons`) — Lazy Hidden API
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[allow(dead_code)]
pub struct ChatInputButton {
    pub id: String,
    pub plugin_id: String,
    pub tooltip: String,
    pub icon_name: String,
    pub order: i32,
}

#[derive(Default)]
struct ChatButtonsState {
    active: bool,
    buttons: BTreeMap<String, ChatInputButton>,
}

static CHAT_BUTTONS_STATE: LazyLock<RwLock<ChatButtonsState>> =
    LazyLock::new(|| RwLock::new(ChatButtonsState::default()));

const CHAT_BUTTONS_API_SPEC: PluginSpec = PluginSpec {
    id: "_api/chatButtons",
    name: "ChatInputButtonAPI",
    description: "API to add buttons to the chat input",
    authors: &["aerosstube"],
    tags: &[],
    required: false,
    hidden: true,
    requires_restart: true,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps::NONE,
    settings: &[],
};

struct ChatInputButtonApiPlugin;

impl NativePlugin for ChatInputButtonApiPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &CHAT_BUTTONS_API_SPEC
    }

    fn on_enable(&self, _ctx: &PluginContext<'_>) {
        write_lock(&CHAT_BUTTONS_STATE).active = true;
    }

    fn on_disable(&self, _ctx: &PluginContext<'_>) {
        let mut st = write_lock(&CHAT_BUTTONS_STATE);
        st.active = false;
        st.buttons.clear();
    }
}

#[allow(dead_code)]
pub fn register_chat_input_button(btn: ChatInputButton) -> bool {
    let mut st = write_lock(&CHAT_BUTTONS_STATE);
    if !st.active || btn.id.trim().is_empty() {
        return false;
    }
    if !st.buttons.contains_key(&btn.id) && st.buttons.len() >= MAX_API_REGISTRY_ENTRIES {
        return false;
    }
    st.buttons.insert(btn.id.clone(), btn);
    true
}

#[allow(dead_code)]
pub fn unregister_chat_input_button(id: &str) -> bool {
    write_lock(&CHAT_BUTTONS_STATE).buttons.remove(id).is_some()
}

#[allow(dead_code)]
pub fn chat_input_buttons() -> Vec<ChatInputButton> {
    let st = read_lock(&CHAT_BUTTONS_STATE);
    if !st.active {
        return Vec::new();
    }
    let mut out: Vec<ChatInputButton> = st.buttons.values().cloned().collect();
    out.sort_by(|a, b| a.order.cmp(&b.order).then_with(|| a.id.cmp(&b.id)));
    out
}

// ---------------------------------------------------------------------------
// 11. CommandsAPI (`_api/commands`) — Lazy Hidden API
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[allow(dead_code)]
pub struct CommandOptionSpec {
    pub name: String,
    pub description: String,
    pub required: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[allow(dead_code)]
pub struct CommandSpec {
    pub name: String,
    pub plugin_id: String,
    pub description: String,
    pub options: Vec<CommandOptionSpec>,
}

#[allow(dead_code)]
pub type CommandHandler = Arc<dyn Fn(&str) -> Option<String> + Send + Sync>;

struct RegisteredCommand {
    spec: CommandSpec,
    handler: CommandHandler,
}

#[derive(Default)]
struct CommandsState {
    active: bool,
    commands: BTreeMap<String, RegisteredCommand>,
}

static COMMANDS_STATE: LazyLock<RwLock<CommandsState>> =
    LazyLock::new(|| RwLock::new(CommandsState::default()));

const COMMANDS_API_SPEC: PluginSpec = PluginSpec {
    id: "_api/commands",
    name: "CommandsAPI",
    description: "Api required by anything that uses commands",
    authors: &["aerosstube"],
    tags: &[],
    required: false,
    hidden: true,
    requires_restart: true,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps::OUTGOING_MESSAGE,
    settings: &[],
};

struct CommandsApiPlugin;

impl NativePlugin for CommandsApiPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &COMMANDS_API_SPEC
    }

    fn on_enable(&self, _ctx: &PluginContext<'_>) {
        write_lock(&COMMANDS_STATE).active = true;
    }

    fn on_disable(&self, _ctx: &PluginContext<'_>) {
        let mut st = write_lock(&COMMANDS_STATE);
        st.active = false;
        st.commands.clear();
    }

    fn on_outgoing_message(&self, msg: &mut serde_json::Value, _ctx: &PluginContext<'_>) -> bool {
        mutate_json_content(msg, execute_slash_command)
    }
}

#[allow(dead_code)]
pub fn register_command(spec: CommandSpec, handler: CommandHandler) -> bool {
    let key = spec.name.trim().trim_start_matches('/').to_ascii_lowercase();
    if key.is_empty() {
        return false;
    }
    let mut st = write_lock(&COMMANDS_STATE);
    if !st.active {
        return false;
    }
    if !st.commands.contains_key(&key) && st.commands.len() >= MAX_API_REGISTRY_ENTRIES {
        return false;
    }
    st.commands.insert(key, RegisteredCommand { spec, handler });
    true
}

#[allow(dead_code)]
pub fn unregister_command(name: &str) -> bool {
    let key = name.trim().trim_start_matches('/').to_ascii_lowercase();
    write_lock(&COMMANDS_STATE).commands.remove(&key).is_some()
}

#[allow(dead_code)]
pub fn list_commands() -> Vec<CommandSpec> {
    let st = read_lock(&COMMANDS_STATE);
    if !st.active {
        return Vec::new();
    }
    st.commands.values().map(|c| c.spec.clone()).collect()
}

#[allow(dead_code)]
pub fn execute_slash_command(input: &str) -> Option<String> {
    let trimmed = input.trim();
    let rest = trimmed.strip_prefix('/')?;
    let (cmd_name, args) = match rest.split_once(char::is_whitespace) {
        Some((n, a)) => (n.to_ascii_lowercase(), a.trim()),
        None => (rest.to_ascii_lowercase(), ""),
    };
    let handler = {
        let st = read_lock(&COMMANDS_STATE);
        if !st.active {
            return None;
        }
        st.commands.get(&cmd_name).map(|c| Arc::clone(&c.handler))
    }?;
    handler(args)
}

// ---------------------------------------------------------------------------
// 12. DynamicImageModalAPI (`_api/dynamicImageModalApi`) — Lazy Hidden API
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[allow(dead_code)]
pub struct DynamicImageModalSpec {
    pub url: String,
    pub proxy_url: Option<String>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub alt: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(dead_code)]
pub struct ResolvedImageDimensions {
    pub width: u32,
    pub height: u32,
}

#[derive(Default)]
struct DynamicImageModalState {
    active: bool,
    last_modal: Option<DynamicImageModalSpec>,
}

static DYNAMIC_IMAGE_MODAL_STATE: LazyLock<RwLock<DynamicImageModalState>> =
    LazyLock::new(|| RwLock::new(DynamicImageModalState::default()));

const DYNAMIC_IMAGE_MODAL_API_SPEC: PluginSpec = PluginSpec {
    id: "_api/dynamicImageModalApi",
    name: "DynamicImageModalAPI",
    description: "Allows you to omit either width or height when opening an image modal",
    authors: &["aerosstube"],
    tags: &[],
    required: false,
    hidden: true,
    requires_restart: true,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps::NONE,
    settings: &[],
};

struct DynamicImageModalApiPlugin;

impl NativePlugin for DynamicImageModalApiPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &DYNAMIC_IMAGE_MODAL_API_SPEC
    }

    fn on_enable(&self, _ctx: &PluginContext<'_>) {
        write_lock(&DYNAMIC_IMAGE_MODAL_STATE).active = true;
    }

    fn on_disable(&self, _ctx: &PluginContext<'_>) {
        let mut st = write_lock(&DYNAMIC_IMAGE_MODAL_STATE);
        st.active = false;
        st.last_modal = None;
    }
}

#[allow(dead_code)]
pub fn open_dynamic_image_modal(modal: DynamicImageModalSpec) -> bool {
    let mut st = write_lock(&DYNAMIC_IMAGE_MODAL_STATE);
    if !st.active || modal.url.trim().is_empty() {
        return false;
    }
    st.last_modal = Some(modal);
    true
}

#[allow(dead_code)]
pub fn last_dynamic_image_modal() -> Option<DynamicImageModalSpec> {
    let st = read_lock(&DYNAMIC_IMAGE_MODAL_STATE);
    if !st.active {
        return None;
    }
    st.last_modal.clone()
}

/// Computes aspect-preserving dimensions when width or height is omitted.
#[allow(dead_code)]
pub fn resolve_dynamic_image_dimensions(
    modal: &DynamicImageModalSpec,
    intrinsic_width: u32,
    intrinsic_height: u32,
) -> Option<ResolvedImageDimensions> {
    let iw = intrinsic_width.max(1);
    let ih = intrinsic_height.max(1);
    match (modal.width, modal.height) {
        (Some(w), Some(h)) if w > 0 && h > 0 => Some(ResolvedImageDimensions {
            width: w,
            height: h,
        }),
        (Some(w), _) if w > 0 => {
            let h = ((u64::from(w) * u64::from(ih)) / u64::from(iw))
                .clamp(1, u64::from(u32::MAX)) as u32;
            Some(ResolvedImageDimensions {
                width: w,
                height: h,
            })
        }
        (_, Some(h)) if h > 0 => {
            let w = ((u64::from(h) * u64::from(iw)) / u64::from(ih))
                .clamp(1, u64::from(u32::MAX)) as u32;
            Some(ResolvedImageDimensions {
                width: w,
                height: h,
            })
        }
        _ => Some(ResolvedImageDimensions {
            width: iw,
            height: ih,
        }),
    }
}

// ---------------------------------------------------------------------------
// 13. MemberListDecoratorsAPI (`_api/memberListDecorators`) — Lazy Hidden API
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[allow(dead_code)]
pub struct MemberListDecorator {
    pub id: String,
    pub plugin_id: String,
    pub label: String,
    pub priority: i32,
    pub show_in_guilds: bool,
    pub show_in_dms: bool,
}

#[derive(Default)]
struct MemberListDecoratorsState {
    active: bool,
    decorators: BTreeMap<String, MemberListDecorator>,
}

static MEMBER_LIST_DECORATORS_STATE: LazyLock<RwLock<MemberListDecoratorsState>> =
    LazyLock::new(|| RwLock::new(MemberListDecoratorsState::default()));

const MEMBER_LIST_DECORATORS_CSS: &str = r#"/* Phencord MemberListDecoratorsAPI layout rules */
.pc-member-decorator {
    display: inline-flex;
    align-items: center;
    gap: 4px;
    flex-shrink: 0;
}
"#;

const MEMBER_LIST_DECORATORS_API_SPEC: PluginSpec = PluginSpec {
    id: "_api/memberListDecorators",
    name: "MemberListDecoratorsAPI",
    description: "API to add decorators to member list (both in servers and DMs)",
    authors: &["aerosstube"],
    tags: &[],
    required: false,
    hidden: true,
    requires_restart: true,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps::DYNAMIC_THEME,
    settings: &[],
};

struct MemberListDecoratorsApiPlugin;

impl NativePlugin for MemberListDecoratorsApiPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &MEMBER_LIST_DECORATORS_API_SPEC
    }

    fn on_enable(&self, ctx: &PluginContext<'_>) {
        write_lock(&MEMBER_LIST_DECORATORS_STATE).active = true;
        self.sync_theme(ctx);
    }

    fn on_disable(&self, ctx: &PluginContext<'_>) {
        let mut st = write_lock(&MEMBER_LIST_DECORATORS_STATE);
        st.active = false;
        st.decorators.clear();
        drop(st);
        ctx.clear_css();
        ctx.clear_semantic_tokens();
    }

    fn dynamic_css(&self, _ctx: &PluginContext<'_>) -> Option<String> {
        Some(MEMBER_LIST_DECORATORS_CSS.to_owned())
    }
}

#[allow(dead_code)]
pub fn register_member_list_decorator(decorator: MemberListDecorator) -> bool {
    let mut st = write_lock(&MEMBER_LIST_DECORATORS_STATE);
    if !st.active || decorator.id.trim().is_empty() {
        return false;
    }
    if !st.decorators.contains_key(&decorator.id)
        && st.decorators.len() >= MAX_API_REGISTRY_ENTRIES
    {
        return false;
    }
    st.decorators.insert(decorator.id.clone(), decorator);
    true
}

#[allow(dead_code)]
pub fn unregister_member_list_decorator(id: &str) -> bool {
    write_lock(&MEMBER_LIST_DECORATORS_STATE)
        .decorators
        .remove(id)
        .is_some()
}

#[allow(dead_code)]
pub fn member_list_decorators(in_dm: bool) -> Vec<MemberListDecorator> {
    let st = read_lock(&MEMBER_LIST_DECORATORS_STATE);
    if !st.active {
        return Vec::new();
    }
    let mut out: Vec<MemberListDecorator> = st
        .decorators
        .values()
        .filter(|d| if in_dm { d.show_in_dms } else { d.show_in_guilds })
        .cloned()
        .collect();
    out.sort_by(|a, b| a.priority.cmp(&b.priority).then_with(|| a.id.cmp(&b.id)));
    out
}

// ---------------------------------------------------------------------------
// 14. MessageAccessoriesAPI (`_api/messageAccessories`) — Lazy Hidden API
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[allow(dead_code)]
pub struct MessageAccessory {
    pub id: String,
    pub plugin_id: String,
    pub position: i32,
    pub label: String,
}

#[derive(Default)]
struct MessageAccessoriesState {
    active: bool,
    accessories: BTreeMap<String, MessageAccessory>,
}

static MESSAGE_ACCESSORIES_STATE: LazyLock<RwLock<MessageAccessoriesState>> =
    LazyLock::new(|| RwLock::new(MessageAccessoriesState::default()));

const MESSAGE_ACCESSORIES_API_SPEC: PluginSpec = PluginSpec {
    id: "_api/messageAccessories",
    name: "MessageAccessoriesAPI",
    description: "API to add message accessories.",
    authors: &["aerosstube"],
    tags: &[],
    required: false,
    hidden: true,
    requires_restart: true,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps::NONE,
    settings: &[],
};

struct MessageAccessoriesApiPlugin;

impl NativePlugin for MessageAccessoriesApiPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &MESSAGE_ACCESSORIES_API_SPEC
    }

    fn on_enable(&self, _ctx: &PluginContext<'_>) {
        write_lock(&MESSAGE_ACCESSORIES_STATE).active = true;
    }

    fn on_disable(&self, _ctx: &PluginContext<'_>) {
        let mut st = write_lock(&MESSAGE_ACCESSORIES_STATE);
        st.active = false;
        st.accessories.clear();
    }
}

#[allow(dead_code)]
pub fn register_message_accessory(accessory: MessageAccessory) -> bool {
    let mut st = write_lock(&MESSAGE_ACCESSORIES_STATE);
    if !st.active || accessory.id.trim().is_empty() {
        return false;
    }
    if !st.accessories.contains_key(&accessory.id)
        && st.accessories.len() >= MAX_API_REGISTRY_ENTRIES
    {
        return false;
    }
    st.accessories.insert(accessory.id.clone(), accessory);
    true
}

#[allow(dead_code)]
pub fn unregister_message_accessory(id: &str) -> bool {
    write_lock(&MESSAGE_ACCESSORIES_STATE)
        .accessories
        .remove(id)
        .is_some()
}

#[allow(dead_code)]
pub fn message_accessories() -> Vec<MessageAccessory> {
    let st = read_lock(&MESSAGE_ACCESSORIES_STATE);
    if !st.active {
        return Vec::new();
    }
    let mut out: Vec<MessageAccessory> = st.accessories.values().cloned().collect();
    out.sort_by(|a, b| a.position.cmp(&b.position).then_with(|| a.id.cmp(&b.id)));
    out
}

// ---------------------------------------------------------------------------
// 15. MessageDecorationsAPI (`_api/messageDecorations`) — Lazy Hidden API
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[allow(dead_code)]
pub struct MessageDecoration {
    pub id: String,
    pub plugin_id: String,
    pub label: String,
    pub priority: i32,
}

#[derive(Default)]
struct MessageDecorationsState {
    active: bool,
    decorations: BTreeMap<String, MessageDecoration>,
}

static MESSAGE_DECORATIONS_STATE: LazyLock<RwLock<MessageDecorationsState>> =
    LazyLock::new(|| RwLock::new(MessageDecorationsState::default()));

const MESSAGE_DECORATIONS_CSS: &str = r#"/* Phencord MessageDecorationsAPI layout rules */
.pc-message-decoration {
    display: inline-flex;
    align-items: center;
    vertical-align: middle;
    margin-left: 4px;
}
"#;

const MESSAGE_DECORATIONS_API_SPEC: PluginSpec = PluginSpec {
    id: "_api/messageDecorations",
    name: "MessageDecorationsAPI",
    description: "API to add decorations to messages",
    authors: &["aerosstube"],
    tags: &[],
    required: false,
    hidden: true,
    requires_restart: true,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps::DYNAMIC_THEME,
    settings: &[],
};

struct MessageDecorationsApiPlugin;

impl NativePlugin for MessageDecorationsApiPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &MESSAGE_DECORATIONS_API_SPEC
    }

    fn on_enable(&self, ctx: &PluginContext<'_>) {
        write_lock(&MESSAGE_DECORATIONS_STATE).active = true;
        self.sync_theme(ctx);
    }

    fn on_disable(&self, ctx: &PluginContext<'_>) {
        let mut st = write_lock(&MESSAGE_DECORATIONS_STATE);
        st.active = false;
        st.decorations.clear();
        drop(st);
        ctx.clear_css();
        ctx.clear_semantic_tokens();
    }

    fn dynamic_css(&self, _ctx: &PluginContext<'_>) -> Option<String> {
        Some(MESSAGE_DECORATIONS_CSS.to_owned())
    }
}

#[allow(dead_code)]
pub fn register_message_decoration(decoration: MessageDecoration) -> bool {
    let mut st = write_lock(&MESSAGE_DECORATIONS_STATE);
    if !st.active || decoration.id.trim().is_empty() {
        return false;
    }
    if !st.decorations.contains_key(&decoration.id)
        && st.decorations.len() >= MAX_API_REGISTRY_ENTRIES
    {
        return false;
    }
    st.decorations.insert(decoration.id.clone(), decoration);
    true
}

#[allow(dead_code)]
pub fn unregister_message_decoration(id: &str) -> bool {
    write_lock(&MESSAGE_DECORATIONS_STATE)
        .decorations
        .remove(id)
        .is_some()
}

#[allow(dead_code)]
pub fn message_decorations() -> Vec<MessageDecoration> {
    let st = read_lock(&MESSAGE_DECORATIONS_STATE);
    if !st.active {
        return Vec::new();
    }
    let mut out: Vec<MessageDecoration> = st.decorations.values().cloned().collect();
    out.sort_by(|a, b| a.priority.cmp(&b.priority).then_with(|| a.id.cmp(&b.id)));
    out
}

// ---------------------------------------------------------------------------
// 16. MessageEventsAPI (`_api/messageEvents`) — Lazy Hidden API
// ---------------------------------------------------------------------------

#[allow(dead_code)]
pub type PreSendListener = Arc<dyn Fn(&mut serde_json::Value) -> bool + Send + Sync>;
#[allow(dead_code)]
pub type PreEditListener = Arc<dyn Fn(&mut String) -> bool + Send + Sync>;
#[allow(dead_code)]
pub type MessageClickListener = Arc<dyn Fn(&str, &str) + Send + Sync>;

#[derive(Default)]
struct MessageEventsState {
    active: bool,
    pre_send: BTreeMap<String, PreSendListener>,
    pre_edit: BTreeMap<String, PreEditListener>,
    click: BTreeMap<String, MessageClickListener>,
}

static MESSAGE_EVENTS_STATE: LazyLock<RwLock<MessageEventsState>> =
    LazyLock::new(|| RwLock::new(MessageEventsState::default()));

const MESSAGE_EVENTS_API_SPEC: PluginSpec = PluginSpec {
    id: "_api/messageEvents",
    name: "MessageEventsAPI",
    description: "Api required by anything using message events.",
    authors: &["aerosstube"],
    tags: &[],
    required: false,
    hidden: true,
    requires_restart: true,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps::OUTGOING_MESSAGE.union(HookCaps::EDIT_MESSAGE),
    settings: &[],
};

struct MessageEventsApiPlugin;

impl NativePlugin for MessageEventsApiPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &MESSAGE_EVENTS_API_SPEC
    }

    fn on_enable(&self, _ctx: &PluginContext<'_>) {
        write_lock(&MESSAGE_EVENTS_STATE).active = true;
    }

    fn on_disable(&self, _ctx: &PluginContext<'_>) {
        let mut st = write_lock(&MESSAGE_EVENTS_STATE);
        st.active = false;
        st.pre_send.clear();
        st.pre_edit.clear();
        st.click.clear();
    }

    fn on_outgoing_message(&self, msg: &mut serde_json::Value, _ctx: &PluginContext<'_>) -> bool {
        let listeners: Vec<PreSendListener> = {
            let st = read_lock(&MESSAGE_EVENTS_STATE);
            if !st.active || st.pre_send.is_empty() {
                return false;
            }
            st.pre_send.values().cloned().collect()
        };
        let mut modified = false;
        for listener in listeners {
            if listener(msg) {
                modified = true;
            }
        }
        modified
    }

    fn on_edit_message(&self, content: &mut String, _ctx: &PluginContext<'_>) -> bool {
        let listeners: Vec<PreEditListener> = {
            let st = read_lock(&MESSAGE_EVENTS_STATE);
            if !st.active || st.pre_edit.is_empty() {
                return false;
            }
            st.pre_edit.values().cloned().collect()
        };
        let mut modified = false;
        for listener in listeners {
            if listener(content) {
                modified = true;
            }
        }
        modified
    }
}

#[allow(dead_code)]
pub fn add_message_pre_send_listener(id: &str, listener: PreSendListener) -> bool {
    let mut st = write_lock(&MESSAGE_EVENTS_STATE);
    if !st.active || id.trim().is_empty() {
        return false;
    }
    if !st.pre_send.contains_key(id) && st.pre_send.len() >= MAX_API_REGISTRY_ENTRIES {
        return false;
    }
    st.pre_send.insert(id.to_owned(), listener);
    true
}

#[allow(dead_code)]
pub fn remove_message_pre_send_listener(id: &str) -> bool {
    write_lock(&MESSAGE_EVENTS_STATE).pre_send.remove(id).is_some()
}

#[allow(dead_code)]
pub fn add_message_pre_edit_listener(id: &str, listener: PreEditListener) -> bool {
    let mut st = write_lock(&MESSAGE_EVENTS_STATE);
    if !st.active || id.trim().is_empty() {
        return false;
    }
    if !st.pre_edit.contains_key(id) && st.pre_edit.len() >= MAX_API_REGISTRY_ENTRIES {
        return false;
    }
    st.pre_edit.insert(id.to_owned(), listener);
    true
}

#[allow(dead_code)]
pub fn remove_message_pre_edit_listener(id: &str) -> bool {
    write_lock(&MESSAGE_EVENTS_STATE).pre_edit.remove(id).is_some()
}

#[allow(dead_code)]
pub fn add_message_click_listener(id: &str, listener: MessageClickListener) -> bool {
    let mut st = write_lock(&MESSAGE_EVENTS_STATE);
    if !st.active || id.trim().is_empty() {
        return false;
    }
    if !st.click.contains_key(id) && st.click.len() >= MAX_API_REGISTRY_ENTRIES {
        return false;
    }
    st.click.insert(id.to_owned(), listener);
    true
}

#[allow(dead_code)]
pub fn emit_message_click(channel_id: &str, message_id: &str) {
    let listeners: Vec<MessageClickListener> = {
        let st = read_lock(&MESSAGE_EVENTS_STATE);
        if !st.active || st.click.is_empty() {
            return;
        }
        st.click.values().cloned().collect()
    };
    for listener in listeners {
        listener(channel_id, message_id);
    }
}

// ---------------------------------------------------------------------------
// 17. MessagePopoverAPI (`_api/messagePopover`) — Lazy Hidden API
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[allow(dead_code)]
pub struct MessagePopoverButton {
    pub id: String,
    pub plugin_id: String,
    pub label: String,
    pub icon_name: String,
    pub priority: i32,
}

#[derive(Default)]
struct MessagePopoverState {
    active: bool,
    buttons: BTreeMap<String, MessagePopoverButton>,
}

static MESSAGE_POPOVER_STATE: LazyLock<RwLock<MessagePopoverState>> =
    LazyLock::new(|| RwLock::new(MessagePopoverState::default()));

const MESSAGE_POPOVER_API_SPEC: PluginSpec = PluginSpec {
    id: "_api/messagePopover",
    name: "MessagePopoverAPI",
    description: "API to add buttons to message popovers.",
    authors: &["aerosstube"],
    tags: &[],
    required: false,
    hidden: true,
    requires_restart: true,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps::NONE,
    settings: &[],
};

struct MessagePopoverApiPlugin;

impl NativePlugin for MessagePopoverApiPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &MESSAGE_POPOVER_API_SPEC
    }

    fn on_enable(&self, _ctx: &PluginContext<'_>) {
        write_lock(&MESSAGE_POPOVER_STATE).active = true;
    }

    fn on_disable(&self, _ctx: &PluginContext<'_>) {
        let mut st = write_lock(&MESSAGE_POPOVER_STATE);
        st.active = false;
        st.buttons.clear();
    }
}

#[allow(dead_code)]
pub fn register_message_popover_button(button: MessagePopoverButton) -> bool {
    let mut st = write_lock(&MESSAGE_POPOVER_STATE);
    if !st.active || button.id.trim().is_empty() {
        return false;
    }
    if !st.buttons.contains_key(&button.id) && st.buttons.len() >= MAX_API_REGISTRY_ENTRIES {
        return false;
    }
    st.buttons.insert(button.id.clone(), button);
    true
}

#[allow(dead_code)]
pub fn unregister_message_popover_button(id: &str) -> bool {
    write_lock(&MESSAGE_POPOVER_STATE).buttons.remove(id).is_some()
}

#[allow(dead_code)]
pub fn message_popover_buttons() -> Vec<MessagePopoverButton> {
    let st = read_lock(&MESSAGE_POPOVER_STATE);
    if !st.active {
        return Vec::new();
    }
    let mut out: Vec<MessagePopoverButton> = st.buttons.values().cloned().collect();
    out.sort_by(|a, b| a.priority.cmp(&b.priority).then_with(|| a.id.cmp(&b.id)));
    out
}

// ---------------------------------------------------------------------------
// 18. MessageUpdaterAPI (`_api/messageUpdater`) — Lazy Hidden API
// ---------------------------------------------------------------------------

const MAX_TRACKED_MESSAGES: usize = 4096;

#[derive(Default)]
struct MessageUpdaterState {
    active: bool,
    revisions: BTreeMap<(String, String), u64>,
    order: VecDeque<(String, String)>,
    pending: VecDeque<(String, String)>,
}

static MESSAGE_UPDATER_STATE: LazyLock<RwLock<MessageUpdaterState>> =
    LazyLock::new(|| RwLock::new(MessageUpdaterState::default()));

const MESSAGE_UPDATER_API_SPEC: PluginSpec = PluginSpec {
    id: "_api/messageUpdater",
    name: "MessageUpdaterAPI",
    description: "API for updating and re-rendering messages.",
    authors: &["aerosstube"],
    tags: &[],
    required: false,
    hidden: true,
    requires_restart: true,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps::NONE,
    settings: &[],
};

struct MessageUpdaterApiPlugin;

impl NativePlugin for MessageUpdaterApiPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &MESSAGE_UPDATER_API_SPEC
    }

    fn on_enable(&self, _ctx: &PluginContext<'_>) {
        write_lock(&MESSAGE_UPDATER_STATE).active = true;
    }

    fn on_disable(&self, _ctx: &PluginContext<'_>) {
        let mut st = write_lock(&MESSAGE_UPDATER_STATE);
        st.active = false;
        st.revisions.clear();
        st.order.clear();
        st.pending.clear();
    }
}

#[allow(dead_code)]
pub fn request_message_update(channel_id: &str, message_id: &str) -> Option<u64> {
    let mut st = write_lock(&MESSAGE_UPDATER_STATE);
    if !st.active || channel_id.trim().is_empty() || message_id.trim().is_empty() {
        return None;
    }
    let key = (channel_id.to_owned(), message_id.to_owned());
    if !st.revisions.contains_key(&key) {
        while st.revisions.len() >= MAX_TRACKED_MESSAGES {
            if let Some(oldest) = st.order.pop_front() {
                st.revisions.remove(&oldest);
            } else {
                st.revisions.clear();
                break;
            }
        }
        st.order.push_back(key.clone());
    }
    let rev = st.revisions.entry(key.clone()).or_insert(0);
    *rev = rev.saturating_add(1);
    let next = *rev;
    if !st.pending.contains(&key) {
        while st.pending.len() >= MAX_TRACKED_MESSAGES {
            st.pending.pop_front();
        }
        st.pending.push_back(key);
    }
    Some(next)
}

#[allow(dead_code)]
pub fn message_update_revision(channel_id: &str, message_id: &str) -> u64 {
    let st = read_lock(&MESSAGE_UPDATER_STATE);
    if !st.active {
        return 0;
    }
    st.revisions
        .get(&(channel_id.to_owned(), message_id.to_owned()))
        .copied()
        .unwrap_or(0)
}

#[allow(dead_code)]
pub fn take_pending_message_updates() -> Vec<(String, String)> {
    let mut st = write_lock(&MESSAGE_UPDATER_STATE);
    if !st.active {
        return Vec::new();
    }
    st.pending.drain(..).collect()
}

// ---------------------------------------------------------------------------
// 19. ServerListAPI (`_api/serverList`) — Lazy Hidden API
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[allow(dead_code)]
pub enum ServerListRenderPosition {
    Above,
    In,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[allow(dead_code)]
pub struct ServerListElement {
    pub id: String,
    pub plugin_id: String,
    pub position: ServerListRenderPosition,
    pub label: String,
    pub priority: i32,
}

#[derive(Default)]
struct ServerListState {
    active: bool,
    elements: BTreeMap<String, ServerListElement>,
}

static SERVER_LIST_STATE: LazyLock<RwLock<ServerListState>> =
    LazyLock::new(|| RwLock::new(ServerListState::default()));

const SERVER_LIST_API_SPEC: PluginSpec = PluginSpec {
    id: "_api/serverList",
    name: "ServerListAPI",
    description: "Api required for plugins that modify the server list",
    authors: &["aerosstube"],
    tags: &[],
    required: false,
    hidden: true,
    requires_restart: true,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps::NONE,
    settings: &[],
};

struct ServerListApiPlugin;

impl NativePlugin for ServerListApiPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &SERVER_LIST_API_SPEC
    }

    fn on_enable(&self, _ctx: &PluginContext<'_>) {
        write_lock(&SERVER_LIST_STATE).active = true;
    }

    fn on_disable(&self, _ctx: &PluginContext<'_>) {
        let mut st = write_lock(&SERVER_LIST_STATE);
        st.active = false;
        st.elements.clear();
    }
}

#[allow(dead_code)]
pub fn add_server_list_element(element: ServerListElement) -> bool {
    let mut st = write_lock(&SERVER_LIST_STATE);
    if !st.active || element.id.trim().is_empty() {
        return false;
    }
    if !st.elements.contains_key(&element.id) && st.elements.len() >= MAX_API_REGISTRY_ENTRIES {
        return false;
    }
    st.elements.insert(element.id.clone(), element);
    true
}

#[allow(dead_code)]
pub fn remove_server_list_element(id: &str) -> bool {
    write_lock(&SERVER_LIST_STATE).elements.remove(id).is_some()
}

#[allow(dead_code)]
pub fn server_list_elements(position: ServerListRenderPosition) -> Vec<ServerListElement> {
    let st = read_lock(&SERVER_LIST_STATE);
    if !st.active {
        return Vec::new();
    }
    let mut out: Vec<ServerListElement> = st
        .elements
        .values()
        .filter(|e| e.position == position)
        .cloned()
        .collect();
    out.sort_by(|a, b| a.priority.cmp(&b.priority).then_with(|| a.id.cmp(&b.id)));
    out
}

// ---------------------------------------------------------------------------
// 20. UserSettingsAPI (`_api/userSettings`) — Lazy Hidden API
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[allow(dead_code)]
pub struct UserSettingEntry {
    pub group: String,
    pub name: String,
    pub value: serde_json::Value,
}

#[derive(Default)]
struct UserSettingsState {
    active: bool,
    entries: BTreeMap<(String, String), serde_json::Value>,
}

static USER_SETTINGS_STATE: LazyLock<RwLock<UserSettingsState>> =
    LazyLock::new(|| RwLock::new(UserSettingsState::default()));

const USER_SETTINGS_API_SPEC: PluginSpec = PluginSpec {
    id: "_api/userSettings",
    name: "UserSettingsAPI",
    description: "Patches Discord's UserSettings to expose their group and name.",
    authors: &["aerosstube"],
    tags: &[],
    required: false,
    hidden: true,
    requires_restart: true,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps::NONE,
    settings: &[],
};

struct UserSettingsApiPlugin;

impl NativePlugin for UserSettingsApiPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &USER_SETTINGS_API_SPEC
    }

    fn on_enable(&self, _ctx: &PluginContext<'_>) {
        write_lock(&USER_SETTINGS_STATE).active = true;
    }

    fn on_disable(&self, _ctx: &PluginContext<'_>) {
        let mut st = write_lock(&USER_SETTINGS_STATE);
        st.active = false;
        st.entries.clear();
    }
}

#[allow(dead_code)]
pub fn set_user_setting(group: &str, name: &str, value: serde_json::Value) -> bool {
    let mut st = write_lock(&USER_SETTINGS_STATE);
    if !st.active || group.trim().is_empty() || name.trim().is_empty() {
        return false;
    }
    let key = (group.to_owned(), name.to_owned());
    if !st.entries.contains_key(&key) && st.entries.len() >= MAX_API_REGISTRY_ENTRIES {
        return false;
    }
    st.entries.insert(key, value);
    true
}

#[allow(dead_code)]
pub fn get_user_setting(group: &str, name: &str) -> Option<serde_json::Value> {
    let st = read_lock(&USER_SETTINGS_STATE);
    if !st.active {
        return None;
    }
    st.entries
        .get(&(group.to_owned(), name.to_owned()))
        .cloned()
}

#[allow(dead_code)]
pub fn list_user_settings_in_group(group: &str) -> Vec<UserSettingEntry> {
    let st = read_lock(&USER_SETTINGS_STATE);
    if !st.active {
        return Vec::new();
    }
    st.entries
        .iter()
        .filter(|((g, _), _)| g == group)
        .map(|((g, n), v)| UserSettingEntry {
            group: g.clone(),
            name: n.clone(),
            value: v.clone(),
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Batch Registration
// ---------------------------------------------------------------------------

pub fn plugins() -> Vec<Box<dyn NativePlugin>> {
    vec![
        // Required core & API plugins (9 total — visible in `Required Plugins`)
        Box::new(AccessGatePlugin),
        Box::new(BadgeApiPlugin),
        Box::new(ConcatenatedComponentExtractorPlugin),
        Box::new(ContextMenuApiPlugin),
        Box::new(FixDiscordCssPlugin),
        Box::new(NoticesApiPlugin),
        Box::new(NoTrackPlugin),
        Box::new(SettingsPlugin),
        Box::new(SupportHelperPlugin),
        // Non-required `_api/*` modules (11 total — hidden & strictly lazy)
        Box::new(ChatInputButtonApiPlugin),
        Box::new(CommandsApiPlugin),
        Box::new(DynamicImageModalApiPlugin),
        Box::new(MemberListDecoratorsApiPlugin),
        Box::new(MessageAccessoriesApiPlugin),
        Box::new(MessageDecorationsApiPlugin),
        Box::new(MessageEventsApiPlugin),
        Box::new(MessagePopoverApiPlugin),
        Box::new(MessageUpdaterApiPlugin),
        Box::new(ServerListApiPlugin),
        Box::new(UserSettingsApiPlugin),
    ]
}

// ---------------------------------------------------------------------------
// Unit Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use std::collections::HashSet;
    use std::sync::Mutex;

    use super::*;

    static TEST_LOCK: LazyLock<Mutex<()>> = LazyLock::new(|| Mutex::new(()));

    fn find_plugin<'a>(list: &'a [Box<dyn NativePlugin>], id: &str) -> &'a dyn NativePlugin {
        list.iter()
            .find(|p| p.spec().id == id)
            .map(Box::as_ref)
            .expect("plugin should exist in core_api batch")
    }

    #[test]
    fn core_api_inventory_count_uniqueness_and_visibility() {
        let list = plugins();
        assert_eq!(list.len(), 20, "expected 19 Vencord core_api + AccessGate");

        let mut ids = HashSet::new();
        let mut required_count = 0usize;
        let mut hidden_api_count = 0usize;

        for p in &list {
            let spec = p.spec();
            assert!(ids.insert(spec.id), "duplicate plugin id: {}", spec.id);
            assert!(!spec.name.is_empty());
            assert!(!spec.description.is_empty());
            assert!(!spec.authors.is_empty());

            if spec.required {
                required_count += 1;
                assert!(
                    !spec.hidden,
                    "required plugin {} must be visible in Required Plugins",
                    spec.id
                );
                assert!(
                    spec.default_enabled,
                    "required plugin {} must default_enabled = true",
                    spec.id
                );
            } else {
                assert!(
                    spec.id.starts_with("_api/"),
                    "non-required core_api module {} must be _api/*",
                    spec.id
                );
                hidden_api_count += 1;
                assert!(
                    spec.hidden,
                    "non-required _api/* module {} must be hidden",
                    spec.id
                );
                assert!(
                    !spec.default_enabled,
                    "non-required _api/* module {} must be lazy (default_enabled = false)",
                    spec.id
                );
            }
        }

        assert_eq!(required_count, 9);
        assert_eq!(hidden_api_count, 11);
        assert!(ids.contains("_core/accessGate"));
        assert!(ids.contains("_core/settings"));
        assert!(ids.contains("_core/noTrack"));
        assert!(ids.contains("_core/fixDiscordCss"));
        assert!(ids.contains("_core/supportHelper"));
        assert!(ids.contains("_core/concatenatedComponentExtractor"));
        assert!(ids.contains("_api/badges"));
        assert!(ids.contains("_api/contextMenu"));
        assert!(ids.contains("_api/notices"));
        assert!(ids.contains("_api/userSettings"));

        let support = find_plugin(&list, "_core/supportHelper").spec();
        assert_eq!(support.dependencies, &["_api/userSettings"]);
        assert!(
            !support.capabilities.contains(HookCaps::OUTGOING_MESSAGE),
            "required plugin _core/supportHelper must not attach OUTGOING_MESSAGE hook at boot"
        );
        for p in &list {
            let spec = p.spec();
            if spec.required {
                assert!(
                    !spec.capabilities.contains(HookCaps::OUTGOING_MESSAGE),
                    "required plugin {} must not declare HookCaps::OUTGOING_MESSAGE",
                    spec.id
                );
            }
        }
    }

    #[test]
    fn settings_plugin_schema_and_runtime_behavior() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
        let list = plugins();
        let plugin = find_plugin(&list, "_core/settings");
        let spec = plugin.spec();

        let loc_def = spec
            .settings
            .iter()
            .find(|s| s.key == "settingsLocation")
            .expect("settingsLocation setting missing");
        match loc_def.kind {
            SettingKind::Select { default, options } => {
                assert_eq!(default, "aboveNitro");
                assert_eq!(options.len(), 6);
                let values: Vec<&str> = options.iter().map(|o| o.value).collect();
                assert_eq!(
                    values,
                    vec![
                        "top",
                        "aboveNitro",
                        "belowNitro",
                        "aboveActivity",
                        "belowActivity",
                        "bottom",
                    ]
                );
            }
            _ => panic!("settingsLocation must be SettingKind::Select"),
        }

        let quickcss_def = spec
            .settings
            .iter()
            .find(|s| s.key == "useQuickCss")
            .expect("useQuickCss setting missing");
        assert!(matches!(
            quickcss_def.kind,
            SettingKind::Bool { default: true }
        ));

        let copy_def = spec
            .settings
            .iter()
            .find(|s| s.key == "includeVencordInfoWhenCopying")
            .expect("includeVencordInfoWhenCopying setting missing");
        assert!(matches!(copy_def.kind, SettingKind::Bool { default: true }));

        let mut cfg = PhencordConfig::default();
        let ctx = PluginContext::new(spec, &cfg);
        plugin.on_enable(&ctx);
        let st = settings_state();
        assert!(st.active);
        assert_eq!(st.settings_location, SettingsLocation::AboveNitro);
        assert!(st.use_quick_css);
        assert!(format_version_copy_info("Phoenix 1.0").contains("Phencord Native"));

        cfg.set_plugin_setting("_core/settings", "settingsLocation", serde_json::json!("bottom"));
        cfg.set_plugin_setting("_core/settings", "useQuickCss", serde_json::json!(false));
        cfg.set_plugin_setting(
            "_core/settings",
            "includeVencordInfoWhenCopying",
            serde_json::json!(false),
        );
        let ctx2 = PluginContext::new(spec, &cfg);
        plugin.on_settings_changed(&ctx2);
        let st2 = settings_state();
        assert_eq!(st2.settings_location, SettingsLocation::Bottom);
        assert!(!st2.use_quick_css);
        assert_eq!(format_version_copy_info("Phoenix 1.0"), "Phoenix 1.0");

        plugin.on_disable(&ctx2);
        assert!(!settings_state().active);
    }

    #[test]
    fn no_track_settings_and_analytics_hygiene() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
        let list = plugins();
        let plugin = find_plugin(&list, "_core/noTrack");
        let spec = plugin.spec();
        assert!(!spec.capabilities.contains(HookCaps::OUTGOING_MESSAGE));
        assert_eq!(spec.capabilities, HookCaps::NONE);

        let da = spec
            .settings
            .iter()
            .find(|s| s.key == "disableAnalytics")
            .expect("disableAnalytics missing");
        assert!(matches!(da.kind, SettingKind::Bool { default: true }));

        let es = spec
            .settings
            .iter()
            .find(|s| s.key == "enableSentry")
            .expect("enableSentry missing");
        assert!(matches!(es.kind, SettingKind::Bool { default: false }));

        let abt = spec
            .settings
            .iter()
            .find(|s| s.key == "allowBadgeTracking")
            .expect("allowBadgeTracking missing");
        assert!(matches!(abt.kind, SettingKind::Bool { default: true }));

        let mut cfg = PhencordConfig::default();
        let ctx = PluginContext::new(spec, &cfg);
        plugin.on_enable(&ctx);

        assert!(should_block_telemetry_endpoint("https://discord.com/api/v9/science"));
        assert!(should_block_telemetry_endpoint("https://o123.ingest.sentry.io/api/1/envelope/"));
        assert!(!should_block_telemetry_endpoint("https://discord.com/api/v9/channels/123/messages"));
        assert!(should_block_track_event("open_modal"));
        assert!(!should_block_track_event("running_game_update"));

        let mut msg = serde_json::json!({
            "content": "look https://discord.com/channels/1/2?utm_source=app&tab=chat and https://cdn.discordapp.com/attachments/1/2/a.png?ex=1&is=2&hm=3",
            "analytics_location": "chat_input",
            "sentry_trace": "abc-123"
        });
        assert!(plugin.on_outgoing_message(&mut msg, &ctx));
        assert!(msg.get("analytics_location").is_none());
        assert!(msg.get("sentry_trace").is_none());
        let content = msg["content"].as_str().unwrap_or("");
        assert!(!content.contains("utm_source"));
        assert!(content.contains("tab=chat"));
        assert!(content.contains("ex=1&is=2&hm=3"));

        // Enabling Sentry stops blocking Sentry endpoints and keeps sentry_trace untouched.
        cfg.set_plugin_setting("_core/noTrack", "enableSentry", serde_json::json!(true));
        cfg.set_plugin_setting("_core/noTrack", "allowBadgeTracking", serde_json::json!(false));
        let ctx_sentry = PluginContext::new(spec, &cfg);
        plugin.on_settings_changed(&ctx_sentry);
        assert!(!should_block_telemetry_endpoint("https://o123.ingest.sentry.io/api/1/envelope/"));
        assert!(should_block_track_event("running_game_update"));

        plugin.on_disable(&ctx_sentry);
        assert!(!no_track_snapshot().active);
        assert!(!should_block_telemetry_endpoint("https://discord.com/api/v9/science"));
    }

    #[test]
    fn fix_discord_css_injects_and_cleans_up_polish_rules() {
        let _theme_guard = crate::plugins::api::THEME_TEST_LOCK
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let _guard = TEST_LOCK.lock().unwrap_or_else(PoisonError::into_inner);

        let list = plugins();
        let plugin = find_plugin(&list, "_core/fixDiscordCss");
        let spec = plugin.spec();
        assert!(spec.capabilities.contains(HookCaps::DYNAMIC_THEME));
        assert!(!spec.requires_restart);

        let cfg = PhencordConfig::default();
        let ctx = PluginContext::new(spec, &cfg);
        plugin.on_disable(&ctx);

        let css = plugin.dynamic_css(&ctx).expect("FixDiscordCss must emit CSS");
        assert!(css.contains("gameOption_"));
        assert!(css.contains("contain:"));
        // Must not stomp on Discord semantic color tokens (Light/Dark/Onyx stay intact).
        let parsed = phencord_themes::css::parse_theme_css(&css, phencord_themes::ThemeMode::Dark);
        assert!(parsed.semantic_colors.is_empty());

        let eng = ThemeEngine::global();
        eng.clear_plugin_overrides();
        let before = eng.plugin_override_count();
        plugin.on_enable(&ctx);
        assert!(is_fix_discord_css_active());
        // Layout-only CSS has no SemanticColors tokens, keeping ManaTheme on its fast path.
        assert!(!eng.has_active_tokens());
        assert_eq!(eng.plugin_override_count(), before + 1);

        plugin.on_disable(&ctx);
        assert!(!is_fix_discord_css_active());
        assert_eq!(eng.plugin_override_count(), before);
    }

    #[test]
    fn api_registries_stay_strictly_lazy_and_clean_up_on_disable() {
        let _theme_guard = crate::plugins::api::THEME_TEST_LOCK
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let _guard = TEST_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
        let list = plugins();
        let cfg = PhencordConfig::default();

        // AccessGate lifecycle
        let gate = find_plugin(&list, "_core/accessGate");
        let g_ctx = PluginContext::new(gate.spec(), &cfg);
        gate.on_enable(&g_ctx);
        assert!(is_access_gate_active());
        gate.on_disable(&g_ctx);
        assert!(!is_access_gate_active());

        // ConcatenatedComponentExtractor lifecycle
        let ext = find_plugin(&list, "_core/concatenatedComponentExtractor");
        let ext_ctx = PluginContext::new(ext.spec(), &cfg);
        ext.on_disable(&ext_ctx);
        assert!(list_extracted_components().is_empty());
        ext.on_enable(&ext_ctx);
        assert!(get_extracted_component("ColorPicker").is_some());
        assert!(register_extracted_component("CustomWidget", "ui.custom"));
        assert!(get_extracted_component("CustomWidget").is_some());
        ext.on_disable(&ext_ctx);
        assert!(list_extracted_components().is_empty());

        // BadgeAPI lifecycle
        let badges = find_plugin(&list, "_api/badges");
        let b_ctx = PluginContext::new(badges.spec(), &cfg);
        badges.on_disable(&b_ctx);
        assert!(!register_badge(UserBadge {
            id: "b1".to_owned(),
            plugin_id: "test".to_owned(),
            description: "Donor".to_owned(),
            icon_url: None,
            link: None,
            position: BadgePosition::Start,
            target_user_id: Some("42".to_owned()),
        }));
        badges.on_enable(&b_ctx);
        assert!(register_badge(UserBadge {
            id: "b1".to_owned(),
            plugin_id: "test".to_owned(),
            description: "Donor".to_owned(),
            icon_url: None,
            link: None,
            position: BadgePosition::Start,
            target_user_id: Some("42".to_owned()),
        }));
        assert_eq!(badges_for_user("42").len(), 1);
        assert!(badges_for_user("99").is_empty());
        badges.on_disable(&b_ctx);
        assert!(badges_for_user("42").is_empty());

        // ContextMenuAPI lifecycle
        let cm = find_plugin(&list, "_api/contextMenu");
        let cm_ctx = PluginContext::new(cm.spec(), &cfg);
        cm.on_enable(&cm_ctx);
        assert!(add_context_menu_patch(ContextMenuItem {
            id: "copy-id".to_owned(),
            plugin_id: "test".to_owned(),
            nav_id: "user-context".to_owned(),
            label: "Copy ID".to_owned(),
            danger: false,
            priority: 10,
        }));
        assert_eq!(context_menu_items("user-context").len(), 1);
        cm.on_disable(&cm_ctx);
        assert!(context_menu_items("user-context").is_empty());

        // ChatInputButtonAPI lifecycle
        let cb = find_plugin(&list, "_api/chatButtons");
        let cb_ctx = PluginContext::new(cb.spec(), &cfg);
        cb.on_disable(&cb_ctx);
        assert!(!register_chat_input_button(ChatInputButton {
            id: "silent".to_owned(),
            plugin_id: "silentMessageToggle".to_owned(),
            tooltip: "Silent".to_owned(),
            icon_name: "bell-off".to_owned(),
            order: 1,
        }));
        cb.on_enable(&cb_ctx);
        assert!(register_chat_input_button(ChatInputButton {
            id: "silent".to_owned(),
            plugin_id: "silentMessageToggle".to_owned(),
            tooltip: "Silent".to_owned(),
            icon_name: "bell-off".to_owned(),
            order: 1,
        }));
        assert_eq!(chat_input_buttons().len(), 1);
        cb.on_disable(&cb_ctx);
        assert!(chat_input_buttons().is_empty());

        // CommandsAPI lifecycle & outgoing dispatch
        let commands = find_plugin(&list, "_api/commands");
        let cmd_ctx = PluginContext::new(commands.spec(), &cfg);
        commands.on_disable(&cmd_ctx);
        assert!(!register_command(
            CommandSpec {
                name: "ping".to_owned(),
                plugin_id: "test".to_owned(),
                description: "pong".to_owned(),
                options: Vec::new(),
            },
            Arc::new(|_| Some("pong".to_owned())),
        ));
        commands.on_enable(&cmd_ctx);
        assert!(register_command(
            CommandSpec {
                name: "shrug".to_owned(),
                plugin_id: "test".to_owned(),
                description: "append shrug".to_owned(),
                options: Vec::new(),
            },
            Arc::new(|args| Some(format!("{args} ¯\\_(ツ)_/¯").trim().to_owned())),
        ));
        let mut msg = serde_json::json!({ "content": "/shrug hello" });
        assert!(commands.on_outgoing_message(&mut msg, &cmd_ctx));
        assert_eq!(msg["content"].as_str(), Some("hello ¯\\_(ツ)_/¯"));
        commands.on_disable(&cmd_ctx);
        assert!(list_commands().is_empty());

        // NoticesAPI lifecycle
        let notices = find_plugin(&list, "_api/notices");
        let n_ctx = PluginContext::new(notices.spec(), &cfg);
        notices.on_enable(&n_ctx);
        let nid = push_notice("test", NoticeType::Info, "Hello", Some("OK"), true)
            .expect("notice should enqueue while enabled");
        assert_eq!(pending_notice_count(), 1);
        assert_eq!(current_notice().map(|n| n.id), Some(nid));
        assert!(dismiss_notice(nid));
        notices.on_disable(&n_ctx);
        assert!(push_notice("test", NoticeType::Info, "Ignored", None, false).is_none());

        // DynamicImageModalAPI lifecycle & aspect-ratio resolution
        let dim = find_plugin(&list, "_api/dynamicImageModalApi");
        let dim_ctx = PluginContext::new(dim.spec(), &cfg);
        dim.on_enable(&dim_ctx);
        let modal = DynamicImageModalSpec {
            url: "https://example.com/a.png".to_owned(),
            proxy_url: None,
            width: Some(400),
            height: None,
            alt: None,
        };
        assert!(open_dynamic_image_modal(modal.clone()));
        assert!(last_dynamic_image_modal().is_some());
        let dims = resolve_dynamic_image_dimensions(&modal, 1600, 800).expect("dims");
        assert_eq!(dims, ResolvedImageDimensions { width: 400, height: 200 });
        dim.on_disable(&dim_ctx);
        assert!(last_dynamic_image_modal().is_none());

        // MemberListDecoratorsAPI, MessageAccessoriesAPI, MessageDecorationsAPI
        let mld = find_plugin(&list, "_api/memberListDecorators");
        let mld_ctx = PluginContext::new(mld.spec(), &cfg);
        mld.on_enable(&mld_ctx);
        assert!(register_member_list_decorator(MemberListDecorator {
            id: "platform".to_owned(),
            plugin_id: "platformIndicators".to_owned(),
            label: "Desktop".to_owned(),
            priority: 1,
            show_in_guilds: true,
            show_in_dms: false,
        }));
        assert_eq!(member_list_decorators(false).len(), 1);
        assert!(member_list_decorators(true).is_empty());
        mld.on_disable(&mld_ctx);
        assert!(member_list_decorators(false).is_empty());

        let acc = find_plugin(&list, "_api/messageAccessories");
        let acc_ctx = PluginContext::new(acc.spec(), &cfg);
        acc.on_enable(&acc_ctx);
        assert!(register_message_accessory(MessageAccessory {
            id: "translate".to_owned(),
            plugin_id: "translate".to_owned(),
            position: 0,
            label: "Translation".to_owned(),
        }));
        assert_eq!(message_accessories().len(), 1);
        acc.on_disable(&acc_ctx);
        assert!(message_accessories().is_empty());

        let dec = find_plugin(&list, "_api/messageDecorations");
        let dec_ctx = PluginContext::new(dec.spec(), &cfg);
        dec.on_enable(&dec_ctx);
        assert!(register_message_decoration(MessageDecoration {
            id: "pronouns".to_owned(),
            plugin_id: "pronoundb".to_owned(),
            label: "they/them".to_owned(),
            priority: 0,
        }));
        assert_eq!(message_decorations().len(), 1);
        dec.on_disable(&dec_ctx);
        assert!(message_decorations().is_empty());

        // MessageEventsAPI lifecycle
        let events = find_plugin(&list, "_api/messageEvents");
        let e_ctx = PluginContext::new(events.spec(), &cfg);
        events.on_enable(&e_ctx);
        assert!(add_message_pre_edit_listener(
            "upper",
            Arc::new(|s| {
                *s = s.to_uppercase();
                true
            }),
        ));
        let mut edit = "hello".to_owned();
        assert!(events.on_edit_message(&mut edit, &e_ctx));
        assert_eq!(edit, "HELLO");
        events.on_disable(&e_ctx);
        let mut edit2 = "hello".to_owned();
        assert!(!events.on_edit_message(&mut edit2, &e_ctx));

        // MessagePopoverAPI, MessageUpdaterAPI, ServerListAPI, UserSettingsAPI
        let pop = find_plugin(&list, "_api/messagePopover");
        let pop_ctx = PluginContext::new(pop.spec(), &cfg);
        pop.on_enable(&pop_ctx);
        assert!(register_message_popover_button(MessagePopoverButton {
            id: "raw".to_owned(),
            plugin_id: "viewRaw".to_owned(),
            label: "View Raw".to_owned(),
            icon_name: "code".to_owned(),
            priority: 5,
        }));
        assert_eq!(message_popover_buttons().len(), 1);
        pop.on_disable(&pop_ctx);
        assert!(message_popover_buttons().is_empty());

        let upd = find_plugin(&list, "_api/messageUpdater");
        let upd_ctx = PluginContext::new(upd.spec(), &cfg);
        upd.on_enable(&upd_ctx);
        assert_eq!(request_message_update("c1", "m1"), Some(1));
        assert_eq!(message_update_revision("c1", "m1"), 1);
        assert_eq!(take_pending_message_updates(), vec![("c1".to_owned(), "m1".to_owned())]);
        upd.on_disable(&upd_ctx);
        assert_eq!(message_update_revision("c1", "m1"), 0);

        let sl = find_plugin(&list, "_api/serverList");
        let sl_ctx = PluginContext::new(sl.spec(), &cfg);
        sl.on_enable(&sl_ctx);
        assert!(add_server_list_element(ServerListElement {
            id: "unread".to_owned(),
            plugin_id: "serverListIndicators".to_owned(),
            position: ServerListRenderPosition::Above,
            label: "3 online".to_owned(),
            priority: 0,
        }));
        assert_eq!(server_list_elements(ServerListRenderPosition::Above).len(), 1);
        sl.on_disable(&sl_ctx);
        assert!(server_list_elements(ServerListRenderPosition::Above).is_empty());

        let us = find_plugin(&list, "_api/userSettings");
        let us_ctx = PluginContext::new(us.spec(), &cfg);
        us.on_enable(&us_ctx);
        assert!(set_user_setting("textAndImages", "inlineEmbedMedia", serde_json::json!(true)));
        assert_eq!(
            get_user_setting("textAndImages", "inlineEmbedMedia"),
            Some(serde_json::json!(true))
        );
        assert_eq!(list_user_settings_in_group("textAndImages").len(), 1);
        us.on_disable(&us_ctx);
        assert!(get_user_setting("textAndImages", "inlineEmbedMedia").is_none());

        // SupportHelper diagnostics command
        let support = find_plugin(&list, "_core/supportHelper");
        let s_ctx = PluginContext::new(support.spec(), &cfg);
        support.on_enable(&s_ctx);
        assert!(support_diagnostics_snapshot().active);
        let mut dbg_msg = serde_json::json!({ "content": "/vencord-debug" });
        assert!(support.on_outgoing_message(&mut dbg_msg, &s_ctx));
        assert!(dbg_msg["content"]
            .as_str()
            .is_some_and(|s| s.contains("Phencord Debug Info")));
        support.on_disable(&s_ctx);
        assert!(!support_diagnostics_snapshot().active);
    }

    #[test]
    fn message_updater_bounds_tracked_messages_and_evicts_oldest() {
        let _theme_guard = crate::plugins::api::THEME_TEST_LOCK
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let _guard = TEST_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
        let list = plugins();
        let cfg = PhencordConfig::default();
        let upd = find_plugin(&list, "_api/messageUpdater");
        let upd_ctx = PluginContext::new(upd.spec(), &cfg);

        upd.on_disable(&upd_ctx);
        upd.on_enable(&upd_ctx);

        let extra = 16usize;
        for i in 0..(MAX_TRACKED_MESSAGES + extra) {
            let mid = format!("msg_{i}");
            assert_eq!(request_message_update("chan_1", &mid), Some(1));
        }

        {
            let st = read_lock(&MESSAGE_UPDATER_STATE);
            assert_eq!(st.revisions.len(), MAX_TRACKED_MESSAGES);
            assert_eq!(st.order.len(), MAX_TRACKED_MESSAGES);
            assert_eq!(st.pending.len(), MAX_TRACKED_MESSAGES);
        }

        // Oldest entries were evicted; newest entries remain tracked.
        for i in 0..extra {
            assert_eq!(message_update_revision("chan_1", &format!("msg_{i}")), 0);
        }
        assert_eq!(
            message_update_revision("chan_1", &format!("msg_{}", MAX_TRACKED_MESSAGES + extra - 1)),
            1
        );

        let pending = take_pending_message_updates();
        assert_eq!(pending.len(), MAX_TRACKED_MESSAGES);

        upd.on_disable(&upd_ctx);
        {
            let st = read_lock(&MESSAGE_UPDATER_STATE);
            assert!(st.revisions.is_empty());
            assert!(st.order.is_empty());
            assert!(st.pending.is_empty());
        }
    }

    #[test]
    fn api_caps_dimension_clamping_key_pruning_and_path_redaction() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
        let list = plugins();
        let cfg = PhencordConfig::default();

        // Dimension overflow clamps safely to u32::MAX instead of wrapping.
        let huge = DynamicImageModalSpec {
            url: "https://example.com/huge.png".to_owned(),
            proxy_url: None,
            width: Some(u32::MAX),
            height: None,
            alt: None,
        };
        let dims = resolve_dynamic_image_dimensions(&huge, 1, 100).expect("clamped dims");
        assert_eq!(dims.height, u32::MAX);

        // Notices queue is capped at MAX_NOTICES_QUEUE (64).
        let notices = find_plugin(&list, "_api/notices");
        let n_ctx = PluginContext::new(notices.spec(), &cfg);
        notices.on_enable(&n_ctx);
        for i in 0..100 {
            assert!(push_notice("test", NoticeType::Info, &format!("msg-{i}"), None, false).is_some());
        }
        assert_eq!(pending_notice_count(), MAX_NOTICES_QUEUE);
        notices.on_disable(&n_ctx);

        // ContextMenuAPI prunes empty nav_id buckets on remove.
        let cm = find_plugin(&list, "_api/contextMenu");
        let cm_ctx = PluginContext::new(cm.spec(), &cfg);
        cm.on_enable(&cm_ctx);
        assert!(add_context_menu_patch(ContextMenuItem {
            id: "item-1".to_owned(),
            plugin_id: "test".to_owned(),
            nav_id: "ephemeral-nav".to_owned(),
            label: "Click".to_owned(),
            danger: false,
            priority: 0,
        }));
        assert!(remove_context_menu_patch("ephemeral-nav", "item-1"));
        assert!(!read_lock(&CONTEXT_MENU_STATE).items.contains_key("ephemeral-nav"));
        cm.on_disable(&cm_ctx);

        // SupportHelper redacts local user home paths on Unix and Windows.
        assert_eq!(
            redact_local_paths("Loaded /Users/alice/phencord/theme.css and /home/bob/.config"),
            "Loaded <home>/phencord/theme.css and <home>/.config"
        );
        assert_eq!(
            redact_local_paths(r"Path C:\Users\eve\AppData\Roaming\phencord"),
            r"Path <home>\AppData\Roaming\phencord"
        );
    }
}
