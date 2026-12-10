//! Native Phencord implementations of Vencord's `notifications_state` plugin batch (19 plugins).
//!
//! Covers notifications, Flux/store state tracking, typing indicators/suppression, and console
//! hygiene. Every plugin stays completely inert until enabled (`default_enabled: false`).

// `phencord-loader` is a `cdylib`; exported helper APIs for runtime hooks are exercised by tests.
#![cfg_attr(not(test), allow(dead_code))]

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{LazyLock, Mutex, PoisonError, RwLock};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::plugins::api::{
    parse_hex_color, parse_id_list, HookCaps, NativePlugin, PluginContext, PluginSpec,
    SelectChoice, SettingDef, SettingKind,
};

const MAX_CACHE_ENTRIES: usize = 4096;
const MAX_PERSISTED_ENTRIES: usize = 2048;
const MAX_CRASH_ERROR_CHARS: usize = 256;
const MAX_RELATIONSHIP_NAME_CHARS: usize = 128;
const MAX_XSOVERLAY_PAYLOAD_BYTES: usize = 4096;
const MAX_XSOVERLAY_TITLE_CHARS: usize = 128;
const MAX_XSOVERLAY_CONTENT_CHARS: usize = 1024;
const MAX_XSOVERLAY_BURST: usize = 5;
const XSOVERLAY_BURST_WINDOW_MS: u64 = 2_000;
const XSOVERLAY_HISTORY_MAX_AGE_MS: u64 = 60_000;
const MAX_XSOVERLAY_SEEN_IDS: usize = 256;

fn truncate_chars(s: &str, max_chars: usize) -> String {
    s.chars().take(max_chars).collect()
}

fn cap_btree_len<V>(map: &mut BTreeMap<String, V>, max_entries: usize) {
    while map.len() > max_entries {
        if map.pop_first().is_none() {
            break;
        }
    }
}

/// Evicts oldest keys until `map.len() < max_entries` before inserting `key`.
fn cap_btree_before_insert<V>(map: &mut BTreeMap<String, V>, key: &str, max_entries: usize) {
    if !map.contains_key(key) {
        while map.len() >= max_entries {
            if map.pop_first().is_none() {
                break;
            }
        }
    }
}

// ---------------------------------------------------------------------------
// 1. BetterSessions
// ---------------------------------------------------------------------------

static BETTER_SESSIONS_SETTINGS: &[SettingDef] = &[
    SettingDef {
        key: "backgroundCheck",
        label: "Background Check",
        description: "Check for new sessions in the background, and display notifications when they are detected",
        kind: SettingKind::Bool { default: false },
        requires_restart: true,
    },
    SettingDef {
        key: "checkInterval",
        label: "Check Interval",
        description: "How often to check for new sessions in the background (if enabled), in minutes",
        kind: SettingKind::Number {
            default: 20.0,
            min: 1.0,
            max: 1440.0,
            step: 1.0,
            unit: "min",
        },
        requires_restart: true,
    },
];

pub static BETTER_SESSIONS_SPEC: PluginSpec = PluginSpec {
    id: "betterSessions",
    name: "BetterSessions",
    description: "Enhances the sessions (devices) menu. Allows you to view exact timestamps, give each session a custom name, and receive notifications about new sessions.",
    authors: &["aerosstube"],
    tags: &["Notifications", "Customisation", "Utility"],
    required: false,
    hidden: false,
    requires_restart: true,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps(
        HookCaps::DYNAMIC_THEME.0 | HookCaps::LOCAL_STORE.0 | HookCaps::NOTIFICATIONS.0,
    ),
    settings: BETTER_SESSIONS_SETTINGS,
};

/// Active Discord auth session metadata tracked by `BetterSessions`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionSnapshot {
    pub id_hash: String,
    pub os: String,
    pub platform: String,
    pub location: String,
    pub last_active_ms: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
struct BetterSessionsPersisted {
    custom_names: BTreeMap<String, String>,
    known_sessions: BTreeMap<String, SessionSnapshot>,
}

impl BetterSessionsPersisted {
    fn enforce_caps(&mut self) {
        cap_btree_len(&mut self.custom_names, MAX_PERSISTED_ENTRIES);
        while self.known_sessions.len() > MAX_PERSISTED_ENTRIES {
            let Some(oldest) = self
                .known_sessions
                .iter()
                .min_by_key(|(_, snap)| snap.last_active_ms)
                .map(|(k, _)| k.clone())
            else {
                break;
            };
            self.known_sessions.remove(&oldest);
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BetterSessionsPolicy {
    pub active: bool,
    pub background_check: bool,
    pub check_interval_minutes: u64,
}

impl BetterSessionsPolicy {
    pub fn check_interval_ms(&self) -> u64 {
        self.check_interval_minutes.max(1).saturating_mul(60_000)
    }
}

#[derive(Default)]
struct BetterSessionsState {
    policy: BetterSessionsPolicy,
    data: BetterSessionsPersisted,
}

static BETTER_SESSIONS_STATE: LazyLock<RwLock<BetterSessionsState>> =
    LazyLock::new(|| RwLock::new(BetterSessionsState::default()));

/// Returns the current runtime policy for `BetterSessions`.
pub fn better_sessions_policy() -> BetterSessionsPolicy {
    BETTER_SESSIONS_STATE
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .policy
        .clone()
}

/// Saves a user-defined display name for a session hash and persists it to the plugin store.
pub fn better_sessions_set_name(
    id_hash: &str,
    custom_name: &str,
    ctx: Option<&PluginContext<'_>>,
) {
    let trimmed = custom_name.trim();
    let snapshot_val = {
        let mut st = BETTER_SESSIONS_STATE
            .write()
            .unwrap_or_else(PoisonError::into_inner);
        if trimmed.is_empty() {
            st.data.custom_names.remove(id_hash);
        } else {
            cap_btree_before_insert(&mut st.data.custom_names, id_hash, MAX_PERSISTED_ENTRIES);
            st.data
                .custom_names
                .insert(id_hash.to_owned(), truncate_chars(trimmed, 128));
        }
        serde_json::to_value(&st.data).ok()
    };
    if let (Some(c), Some(val)) = (ctx, snapshot_val) {
        c.save_store(&val);
    }
}

/// Resolves the custom name for a session hash if one was assigned, otherwise returns `fallback`.
pub fn better_sessions_display_name(id_hash: &str, fallback: &str) -> String {
    let st = BETTER_SESSIONS_STATE
        .read()
        .unwrap_or_else(PoisonError::into_inner);
    st.data
        .custom_names
        .get(id_hash)
        .cloned()
        .unwrap_or_else(|| fallback.to_owned())
}

/// Reconciles active sessions against previously known sessions, returning newly detected sessions
/// and emitting desktop notifications when `backgroundCheck` is enabled.
pub fn better_sessions_reconcile(
    active_sessions: &[SessionSnapshot],
    ctx: &PluginContext<'_>,
) -> Vec<SessionSnapshot> {
    let notify_new = ctx.bool("backgroundCheck");
    let (new_sessions, persisted_json) = {
        let mut st = BETTER_SESSIONS_STATE
            .write()
            .unwrap_or_else(PoisonError::into_inner);
        let had_baseline = !st.data.known_sessions.is_empty();
        let mut newly_seen = Vec::new();
        for sess in active_sessions {
            if sess.id_hash.is_empty() {
                continue;
            }
            if had_baseline && !st.data.known_sessions.contains_key(&sess.id_hash) {
                newly_seen.push(sess.clone());
            }
            if !st.data.known_sessions.contains_key(&sess.id_hash) {
                while st.data.known_sessions.len() >= MAX_PERSISTED_ENTRIES {
                    let Some(oldest) = st
                        .data
                        .known_sessions
                        .iter()
                        .min_by_key(|(_, s)| s.last_active_ms)
                        .map(|(k, _)| k.clone())
                    else {
                        break;
                    };
                    st.data.known_sessions.remove(&oldest);
                }
            }
            st.data
                .known_sessions
                .insert(sess.id_hash.clone(), sess.clone());
        }
        let val = serde_json::to_value(&st.data).ok();
        (newly_seen, val)
    };

    if let Some(val) = persisted_json {
        ctx.save_store(&val);
    }
    if notify_new && !new_sessions.is_empty() {
        if let [sess] = new_sessions.as_slice() {
            let label = format!("{} ({})", sess.platform, sess.os);
            let body = if sess.location.is_empty() {
                format!("New Discord session detected: {label}")
            } else {
                format!("New Discord session detected: {label} - {}", sess.location)
            };
            ctx.notify("BetterSessions: New Login", &body);
        } else {
            let first = &new_sessions[0];
            let first_label = format!("{} ({})", first.platform, first.os);
            let body = format!(
                "{} new Discord sessions detected (including {first_label}).",
                new_sessions.len()
            );
            ctx.notify("BetterSessions: New Logins", &body);
        }
    }
    new_sessions
}

struct BetterSessionsPlugin;

impl BetterSessionsPlugin {
    fn sync_state(&self, ctx: &PluginContext<'_>, load_persisted: bool) {
        let background_check = ctx.bool("backgroundCheck");
        let check_interval_minutes = ctx.f64("checkInterval").max(1.0).round() as u64;
        let persisted = if load_persisted {
            serde_json::from_value::<BetterSessionsPersisted>(ctx.load_store())
                .ok()
                .map(|mut data| {
                    data.enforce_caps();
                    data
                })
        } else {
            None
        };
        let mut st = BETTER_SESSIONS_STATE
            .write()
            .unwrap_or_else(PoisonError::into_inner);
        st.policy = BetterSessionsPolicy {
            active: true,
            background_check,
            check_interval_minutes,
        };
        if let Some(data) = persisted {
            st.data = data;
        }
    }
}

impl NativePlugin for BetterSessionsPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &BETTER_SESSIONS_SPEC
    }

    fn on_enable(&self, ctx: &PluginContext<'_>) {
        self.sync_state(ctx, true);
        self.sync_theme(ctx);
        log::debug!(
            "betterSessions: enabled (backgroundCheck={}, checkInterval={}m)",
            ctx.bool("backgroundCheck"),
            ctx.usize("checkInterval")
        );
    }

    fn on_settings_changed(&self, ctx: &PluginContext<'_>) {
        self.sync_state(ctx, false);
        self.sync_theme(ctx);
    }

    fn on_disable(&self, ctx: &PluginContext<'_>) {
        let mut st = BETTER_SESSIONS_STATE
            .write()
            .unwrap_or_else(PoisonError::into_inner);
        st.policy.active = false;
        st.data.custom_names.clear();
        st.data.known_sessions.clear();
        drop(st);
        ctx.clear_css();
        ctx.clear_semantic_tokens();
    }

    fn dynamic_css(&self, _ctx: &PluginContext<'_>) -> Option<String> {
        Some(
            "/* Phencord: BetterSessions */\n\
             [class*=\"sessionInfoRow\"] [class*=\"sessionMoreButton\"] { opacity: 0.9; }\n\
             .vc-betterSessions-timestamp { font-variant-numeric: tabular-nums; opacity: 0.85; }\n\
             .vc-betterSessions-rename-btn { margin-left: 6px; cursor: pointer; }\n"
                .to_owned(),
        )
    }
}

// ---------------------------------------------------------------------------
// 2. ConsoleJanitor
// ---------------------------------------------------------------------------

static CONSOLE_JANITOR_SETTINGS: &[SettingDef] = &[
    SettingDef {
        key: "disableLoggers",
        label: "Disable Loggers",
        description: "Disables Discords loggers",
        kind: SettingKind::Bool { default: false },
        requires_restart: true,
    },
    SettingDef {
        key: "disableSpotifyLogger",
        label: "Disable Spotify Logger",
        description: "Disable the Spotify logger, which leaks account information and access token",
        kind: SettingKind::Bool { default: true },
        requires_restart: true,
    },
    SettingDef {
        key: "whitelistedLoggers",
        label: "Whitelisted Loggers",
        description: "Semicolon (;) separated list of loggers to allow even if others are hidden",
        kind: SettingKind::String {
            default: "GatewaySocket; Routing/Utils",
            placeholder: "GatewaySocket; Routing/Utils",
        },
        requires_restart: false,
    },
    SettingDef {
        key: "allowLevel",
        label: "Allow Level",
        description: "",
        kind: SettingKind::String {
            default: "error",
            placeholder: "error, warn, trace, log, info, debug",
        },
        requires_restart: false,
    },
];

pub static CONSOLE_JANITOR_SPEC: PluginSpec = PluginSpec {
    id: "consoleJanitor",
    name: "ConsoleJanitor",
    description: "Disables annoying console messages/errors",
    authors: &["aerosstube"],
    tags: &["Developers", "Console", "Utility"],
    required: false,
    hidden: false,
    requires_restart: true,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps::NONE,
    settings: CONSOLE_JANITOR_SETTINGS,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ConsoleLevel {
    Error,
    Warn,
    Trace,
    Log,
    Info,
    Debug,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ConsoleAllowedLevels {
    pub error: bool,
    pub warn: bool,
    pub trace: bool,
    pub log: bool,
    pub info: bool,
    pub debug: bool,
}

impl Default for ConsoleAllowedLevels {
    fn default() -> Self {
        Self {
            error: true,
            warn: false,
            trace: false,
            log: false,
            info: false,
            debug: false,
        }
    }
}

impl ConsoleAllowedLevels {
    pub fn allows(&self, level: ConsoleLevel) -> bool {
        match level {
            ConsoleLevel::Error => self.error,
            ConsoleLevel::Warn => self.warn,
            ConsoleLevel::Trace => self.trace,
            ConsoleLevel::Log => self.log,
            ConsoleLevel::Info => self.info,
            ConsoleLevel::Debug => self.debug,
        }
    }

    pub fn from_context(ctx: &PluginContext<'_>) -> Self {
        if let Some(raw) = ctx
            .config
            .plugin_settings
            .get(CONSOLE_JANITOR_SPEC.id)
            .and_then(|m| m.get("allowLevel"))
        {
            if let Some(obj) = raw.as_object() {
                let d = Self::default();
                return Self {
                    error: obj.get("error").and_then(Value::as_bool).unwrap_or(d.error),
                    warn: obj.get("warn").and_then(Value::as_bool).unwrap_or(d.warn),
                    trace: obj.get("trace").and_then(Value::as_bool).unwrap_or(d.trace),
                    log: obj.get("log").and_then(Value::as_bool).unwrap_or(d.log),
                    info: obj.get("info").and_then(Value::as_bool).unwrap_or(d.info),
                    debug: obj.get("debug").and_then(Value::as_bool).unwrap_or(d.debug),
                };
            }
            if let Some(s) = raw.as_str() {
                return Self::from_delimited_str(s);
            }
        }
        Self::from_delimited_str(ctx.str("allowLevel"))
    }

    fn from_delimited_str(raw: &str) -> Self {
        let mut levels = Self {
            error: false,
            warn: false,
            trace: false,
            log: false,
            info: false,
            debug: false,
        };
        for token in parse_id_list(raw) {
            match token.to_ascii_lowercase().as_str() {
                "error" => levels.error = true,
                "warn" | "warning" => levels.warn = true,
                "trace" => levels.trace = true,
                "log" => levels.log = true,
                "info" => levels.info = true,
                "debug" => levels.debug = true,
                _ => {}
            }
        }
        levels
    }
}

#[derive(Clone, Debug, Default)]
pub struct ConsoleJanitorPolicy {
    pub active: bool,
    pub disable_loggers: bool,
    pub disable_spotify_logger: bool,
    pub whitelisted_loggers: Vec<String>,
    pub allow_level: ConsoleAllowedLevels,
}

impl ConsoleJanitorPolicy {
    pub fn from_context(ctx: &PluginContext<'_>, active: bool) -> Self {
        let whitelisted_loggers = ctx
            .str("whitelistedLoggers")
            .split(';')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| s.to_ascii_lowercase())
            .collect();
        Self {
            active,
            disable_loggers: ctx.bool("disableLoggers"),
            disable_spotify_logger: ctx.bool("disableSpotifyLogger"),
            whitelisted_loggers,
            allow_level: ConsoleAllowedLevels::from_context(ctx),
        }
    }

    pub fn should_allow(&self, logger: &str, level: ConsoleLevel, message: &str) -> bool {
        if !self.active {
            return true;
        }
        let logger_lower = logger.trim().to_ascii_lowercase();
        let msg_lower = message.to_ascii_lowercase();

        if self.disable_spotify_logger
            && (logger_lower.contains("spotify")
                || (msg_lower.contains("spotify") && msg_lower.contains("access_token")))
        {
            return false;
        }

        const NOISY_PATTERNS: &[&str] = &[
            "could not find locale",
            "invalid locale",
            "finddomnode is deprecated",
            "componentwillmount has been renamed",
            "componentwillreceiveprops has been renamed",
            "spellchecker",
            "sentry: ",
            "defaultprops will be removed",
        ];
        if NOISY_PATTERNS.iter().any(|p| msg_lower.contains(p)) {
            return false;
        }

        if self.disable_loggers {
            if self
                .whitelisted_loggers
                .iter()
                .any(|allowed| allowed == &logger_lower)
            {
                return true;
            }
            return self.allow_level.allows(level);
        }

        true
    }
}

static CONSOLE_JANITOR_STATE: LazyLock<RwLock<ConsoleJanitorPolicy>> =
    LazyLock::new(|| RwLock::new(ConsoleJanitorPolicy::default()));
static CONSOLE_JANITOR_SUPPRESSED: AtomicU64 = AtomicU64::new(0);

/// Evaluates whether a console/logger entry should pass `ConsoleJanitor` using an explicit context.
pub fn console_janitor_should_allow(
    logger: &str,
    level: ConsoleLevel,
    message: &str,
    ctx: &PluginContext<'_>,
) -> bool {
    let policy = ConsoleJanitorPolicy::from_context(ctx, true);
    let allowed = policy.should_allow(logger, level, message);
    if !allowed {
        CONSOLE_JANITOR_SUPPRESSED.fetch_add(1, Ordering::Relaxed);
    }
    allowed
}

/// Evaluates whether a console/logger entry should pass the currently active `ConsoleJanitor` state.
pub fn should_allow_console_log(logger: &str, level: ConsoleLevel, message: &str) -> bool {
    let allowed = CONSOLE_JANITOR_STATE
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .should_allow(logger, level, message);
    if !allowed {
        CONSOLE_JANITOR_SUPPRESSED.fetch_add(1, Ordering::Relaxed);
    }
    allowed
}

/// Total console entries filtered out by `ConsoleJanitor` in this process.
pub fn console_janitor_suppressed_count() -> u64 {
    CONSOLE_JANITOR_SUPPRESSED.load(Ordering::Relaxed)
}

struct ConsoleJanitorPlugin;

impl NativePlugin for ConsoleJanitorPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &CONSOLE_JANITOR_SPEC
    }

    fn on_enable(&self, ctx: &PluginContext<'_>) {
        let policy = ConsoleJanitorPolicy::from_context(ctx, true);
        *CONSOLE_JANITOR_STATE
            .write()
            .unwrap_or_else(PoisonError::into_inner) = policy;
    }

    fn on_settings_changed(&self, ctx: &PluginContext<'_>) {
        let policy = ConsoleJanitorPolicy::from_context(ctx, true);
        *CONSOLE_JANITOR_STATE
            .write()
            .unwrap_or_else(PoisonError::into_inner) = policy;
    }

    fn on_disable(&self, _ctx: &PluginContext<'_>) {
        *CONSOLE_JANITOR_STATE
            .write()
            .unwrap_or_else(PoisonError::into_inner) = ConsoleJanitorPolicy::default();
        CONSOLE_JANITOR_SUPPRESSED.store(0, Ordering::Relaxed);
    }
}

// ---------------------------------------------------------------------------
// 3. CrashHandler
// ---------------------------------------------------------------------------

static CRASH_HANDLER_SETTINGS: &[SettingDef] = &[
    SettingDef {
        key: "attemptToPreventCrashes",
        label: "Attempt To Prevent Crashes",
        description: "Whether to attempt to prevent Discord crashes.",
        kind: SettingKind::Bool { default: true },
        requires_restart: false,
    },
    SettingDef {
        key: "attemptToNavigateToHome",
        label: "Attempt To Navigate To Home",
        description: "Whether to attempt to navigate to the home when preventing Discord crashes.",
        kind: SettingKind::Bool { default: false },
        requires_restart: false,
    },
];

pub static CRASH_HANDLER_SPEC: PluginSpec = PluginSpec {
    id: "crashHandler",
    name: "CrashHandler",
    description: "Utility plugin for handling and possibly recovering from crashes without a restart",
    authors: &["aerosstube"],
    tags: &["Utility", "Developers"],
    required: false,
    hidden: false,
    requires_restart: true,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps(HookCaps::NOTIFICATIONS.0 | HookCaps::LOCAL_STORE.0),
    settings: CRASH_HANDLER_SETTINGS,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CrashRecoveryAction {
    Disabled,
    Recover {
        clear_modals: bool,
        navigate_home: bool,
    },
    AbortCrashLoop {
        recent_crashes: usize,
    },
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct CrashIncident {
    pub timestamp_ms: u64,
    pub error: String,
    pub recovered: bool,
    pub navigated_home: bool,
}

#[derive(Default)]
struct CrashHandlerState {
    active: bool,
    recent_timestamps_ms: Vec<u64>,
    last_incident: Option<CrashIncident>,
    total_recovered: u64,
    crash_loop_notified: bool,
}

static CRASH_HANDLER_STATE: LazyLock<Mutex<CrashHandlerState>> =
    LazyLock::new(|| Mutex::new(CrashHandlerState::default()));

fn sanitize_crash_error(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len().min(MAX_CRASH_ERROR_CHARS));
    for ch in raw.chars().take(MAX_CRASH_ERROR_CHARS) {
        if ch.is_control() {
            out.push(' ');
        } else {
            out.push(ch);
        }
    }
    out.trim().to_owned()
}

/// Handles an unexpected UI/runtime crash boundary event, enforcing crash-loop protection
/// (>= 3 crashes within 10s aborts recovery) and honoring both `CrashHandler` settings.
pub fn crash_handler_handle_crash(
    error_summary: &str,
    now_ms: u64,
    ctx: &PluginContext<'_>,
) -> CrashRecoveryAction {
    if !ctx.bool("attemptToPreventCrashes") {
        return CrashRecoveryAction::Disabled;
    }
    let navigate_home = ctx.bool("attemptToNavigateToHome");
    let capped_error = sanitize_crash_error(error_summary);

    let (action, incident, should_emit) = {
        let mut st = CRASH_HANDLER_STATE
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        st.recent_timestamps_ms
            .retain(|&ts| now_ms.saturating_sub(ts) <= 10_000);
        if st.recent_timestamps_ms.len() < 3 {
            st.crash_loop_notified = false;
        }
        if st.recent_timestamps_ms.len() >= MAX_CACHE_ENTRIES {
            let excess = st.recent_timestamps_ms.len() - MAX_CACHE_ENTRIES + 1;
            st.recent_timestamps_ms.drain(0..excess);
        }
        st.recent_timestamps_ms.push(now_ms);

        let recent = st.recent_timestamps_ms.len();
        if recent >= 3 {
            let first_abort = !st.crash_loop_notified;
            st.crash_loop_notified = true;
            let inc = CrashIncident {
                timestamp_ms: now_ms,
                error: capped_error.clone(),
                recovered: false,
                navigated_home: false,
            };
            st.last_incident = Some(inc.clone());
            (
                CrashRecoveryAction::AbortCrashLoop {
                    recent_crashes: recent,
                },
                inc,
                first_abort,
            )
        } else {
            st.total_recovered = st.total_recovered.saturating_add(1);
            let inc = CrashIncident {
                timestamp_ms: now_ms,
                error: capped_error.clone(),
                recovered: true,
                navigated_home: navigate_home,
            };
            st.last_incident = Some(inc.clone());
            (
                CrashRecoveryAction::Recover {
                    clear_modals: true,
                    navigate_home,
                },
                inc,
                true,
            )
        }
    };

    if should_emit {
        if let Ok(val) = serde_json::to_value(&incident) {
            ctx.save_store(&val);
        }

        match &action {
            CrashRecoveryAction::Recover { navigate_home, .. } => {
                let suffix = if *navigate_home {
                    " and navigated home"
                } else {
                    ""
                };
                ctx.notify(
                    "CrashHandler",
                    &format!("Recovered from a Discord crash{suffix}: {capped_error}"),
                );
            }
            CrashRecoveryAction::AbortCrashLoop { recent_crashes } => {
                ctx.notify(
                    "CrashHandler",
                    &format!(
                        "Detected crash loop ({recent_crashes} crashes in 10s); skipping recovery."
                    ),
                );
            }
            CrashRecoveryAction::Disabled => {}
        }
    }

    action
}

/// Returns the most recent crash incident recorded by `CrashHandler`, if any.
pub fn crash_handler_last_incident() -> Option<CrashIncident> {
    CRASH_HANDLER_STATE
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .last_incident
        .clone()
}

/// Returns total crashes recovered by `CrashHandler` in this process.
pub fn crash_handler_total_recovered() -> u64 {
    CRASH_HANDLER_STATE
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .total_recovered
}

struct CrashHandlerPlugin;

impl NativePlugin for CrashHandlerPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &CRASH_HANDLER_SPEC
    }

    fn on_enable(&self, ctx: &PluginContext<'_>) {
        // Read persisted store before acquiring lock.
        let loaded = serde_json::from_value::<CrashIncident>(ctx.load_store())
            .ok()
            .map(|mut inc| {
                inc.error = sanitize_crash_error(&inc.error);
                inc
            });
        let mut st = CRASH_HANDLER_STATE
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        st.active = true;
        st.crash_loop_notified = false;
        if let Some(inc) = loaded {
            st.last_incident = Some(inc);
        }
    }

    fn on_disable(&self, _ctx: &PluginContext<'_>) {
        let mut st = CRASH_HANDLER_STATE
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        st.active = false;
        st.recent_timestamps_ms.clear();
        st.last_incident = None;
        st.total_recovered = 0;
        st.crash_loop_notified = false;
    }
}

// ---------------------------------------------------------------------------
// 4. ImplicitRelationships
// ---------------------------------------------------------------------------

static IMPLICIT_RELATIONSHIPS_SETTINGS: &[SettingDef] = &[SettingDef {
    key: "sortByAffinity",
    label: "Sort By Affinity",
    description: "Whether to sort implicit relationships by their affinity to you.",
    kind: SettingKind::Bool { default: true },
    requires_restart: true,
}];

pub static IMPLICIT_RELATIONSHIPS_SPEC: PluginSpec = PluginSpec {
    id: "implicitRelationships",
    name: "ImplicitRelationships",
    description: "Shows your implicit relationships in the Friends tab.",
    authors: &["aerosstube"],
    tags: &["Friends", "Servers"],
    required: false,
    hidden: false,
    requires_restart: true,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps::LOCAL_STORE,
    settings: IMPLICIT_RELATIONSHIPS_SETTINGS,
};

#[derive(Clone, Debug, PartialEq)]
pub struct ImplicitRelationshipEntry {
    pub user_id: String,
    pub username: String,
    pub affinity: f64,
    pub mutual_guilds: u32,
    pub is_explicit_friend: bool,
}

static IMPLICIT_RELATIONSHIPS_SORT_BY_AFFINITY: AtomicBool = AtomicBool::new(true);

/// Filters out explicit friends and sorts implicit relationships according to `sortByAffinity`.
pub fn implicit_relationships_filter_and_sort(
    entries: &[ImplicitRelationshipEntry],
    ctx: &PluginContext<'_>,
) -> Vec<ImplicitRelationshipEntry> {
    let sort_by_affinity = ctx.bool("sortByAffinity");
    let mut out: Vec<ImplicitRelationshipEntry> = entries
        .iter()
        .filter(|e| !e.is_explicit_friend && (e.affinity > 0.0 || e.mutual_guilds > 0))
        .cloned()
        .collect();

    if sort_by_affinity {
        out.sort_by(|a, b| {
            b.affinity
                .total_cmp(&a.affinity)
                .then_with(|| b.mutual_guilds.cmp(&a.mutual_guilds))
                .then_with(|| {
                    a.username
                        .to_ascii_lowercase()
                        .cmp(&b.username.to_ascii_lowercase())
                })
                .then_with(|| a.user_id.cmp(&b.user_id))
        });
    } else {
        out.sort_by(|a, b| {
            a.username
                .to_ascii_lowercase()
                .cmp(&b.username.to_ascii_lowercase())
                .then_with(|| a.user_id.cmp(&b.user_id))
        });
    }
    out
}

/// Returns whether `ImplicitRelationships` currently prefers affinity sorting.
pub fn implicit_relationships_sort_by_affinity() -> bool {
    IMPLICIT_RELATIONSHIPS_SORT_BY_AFFINITY.load(Ordering::Acquire)
}

struct ImplicitRelationshipsPlugin;

impl NativePlugin for ImplicitRelationshipsPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &IMPLICIT_RELATIONSHIPS_SPEC
    }

    fn on_enable(&self, ctx: &PluginContext<'_>) {
        IMPLICIT_RELATIONSHIPS_SORT_BY_AFFINITY
            .store(ctx.bool("sortByAffinity"), Ordering::Release);
    }

    fn on_settings_changed(&self, ctx: &PluginContext<'_>) {
        IMPLICIT_RELATIONSHIPS_SORT_BY_AFFINITY
            .store(ctx.bool("sortByAffinity"), Ordering::Release);
    }

    fn on_disable(&self, _ctx: &PluginContext<'_>) {
        IMPLICIT_RELATIONSHIPS_SORT_BY_AFFINITY.store(true, Ordering::Release);
    }
}

// ---------------------------------------------------------------------------
// 5. KeepCurrentChannel
// ---------------------------------------------------------------------------

pub static KEEP_CURRENT_CHANNEL_SPEC: PluginSpec = PluginSpec {
    id: "keepCurrentChannel",
    name: "KeepCurrentChannel",
    description: "Attempt to navigate to the channel you were in before switching accounts or loading Discord.",
    authors: &["aerosstube"],
    tags: &["Utility", "Organisation"],
    required: false,
    hidden: false,
    requires_restart: true,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps::LOCAL_STORE,
    settings: &[],
};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedChannelLocation {
    pub guild_id: Option<String>,
    pub channel_id: String,
    pub saved_at_ms: u64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct KeepCurrentChannelPersisted {
    last_location: Option<SavedChannelLocation>,
    by_account: BTreeMap<String, SavedChannelLocation>,
}

impl KeepCurrentChannelPersisted {
    fn enforce_caps(&mut self) {
        while self.by_account.len() > MAX_PERSISTED_ENTRIES {
            let Some(oldest) = self
                .by_account
                .iter()
                .min_by_key(|(_, loc)| loc.saved_at_ms)
                .map(|(k, _)| k.clone())
            else {
                break;
            };
            self.by_account.remove(&oldest);
        }
    }
}

static KEEP_CURRENT_CHANNEL_STATE: LazyLock<RwLock<KeepCurrentChannelPersisted>> =
    LazyLock::new(|| RwLock::new(KeepCurrentChannelPersisted::default()));

/// Persists the currently active guild/channel location (globally and optionally per account).
pub fn keep_current_channel_record(
    account_id: Option<&str>,
    guild_id: Option<&str>,
    channel_id: &str,
    now_ms: u64,
    ctx: Option<&PluginContext<'_>>,
) {
    if channel_id.trim().is_empty() {
        return;
    }
    let loc = SavedChannelLocation {
        guild_id: guild_id
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned),
        channel_id: channel_id.trim().to_owned(),
        saved_at_ms: now_ms,
    };
    let serialized = {
        let mut st = KEEP_CURRENT_CHANNEL_STATE
            .write()
            .unwrap_or_else(PoisonError::into_inner);
        st.last_location = Some(loc.clone());
        if let Some(acct) = account_id.map(str::trim).filter(|s| !s.is_empty()) {
            if !st.by_account.contains_key(acct) {
                while st.by_account.len() >= MAX_PERSISTED_ENTRIES {
                    let Some(oldest) = st
                        .by_account
                        .iter()
                        .min_by_key(|(_, loc)| loc.saved_at_ms)
                        .map(|(k, _)| k.clone())
                    else {
                        break;
                    };
                    st.by_account.remove(&oldest);
                }
            }
            st.by_account.insert(acct.to_owned(), loc);
        }
        serde_json::to_value(&*st).ok()
    };
    if let (Some(c), Some(val)) = (ctx, serialized) {
        c.save_store(&val);
    }
}

/// Returns the saved channel location to navigate back to on `CONNECTION_OPEN` / account switch.
pub fn keep_current_channel_restore(account_id: Option<&str>) -> Option<SavedChannelLocation> {
    let st = KEEP_CURRENT_CHANNEL_STATE
        .read()
        .unwrap_or_else(PoisonError::into_inner);
    if let Some(acct) = account_id.map(str::trim).filter(|s| !s.is_empty()) {
        if let Some(loc) = st.by_account.get(acct) {
            return Some(loc.clone());
        }
    }
    st.last_location.clone()
}

struct KeepCurrentChannelPlugin;

impl NativePlugin for KeepCurrentChannelPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &KEEP_CURRENT_CHANNEL_SPEC
    }

    fn on_enable(&self, ctx: &PluginContext<'_>) {
        if let Ok(mut loaded) =
            serde_json::from_value::<KeepCurrentChannelPersisted>(ctx.load_store())
        {
            loaded.enforce_caps();
            *KEEP_CURRENT_CHANNEL_STATE
                .write()
                .unwrap_or_else(PoisonError::into_inner) = loaded;
        }
    }

    fn on_disable(&self, ctx: &PluginContext<'_>) {
        *KEEP_CURRENT_CHANNEL_STATE
            .write()
            .unwrap_or_else(PoisonError::into_inner) = KeepCurrentChannelPersisted::default();
        ctx.clear_css();
        ctx.clear_semantic_tokens();
    }
}

// ---------------------------------------------------------------------------
// 6. MutedServersActivityBadge
// ---------------------------------------------------------------------------

pub static MUTED_SERVERS_ACTIVITY_BADGE_SPEC: PluginSpec = PluginSpec {
    id: "mutedServersActivityBadge",
    name: "MutedServersActivityBadge",
    description: "Keeps the servers activity badge visible even when server is muted.",
    authors: &["aerosstube"],
    tags: &["Servers", "Appearance", "Activity", "Voice"],
    required: false,
    hidden: false,
    requires_restart: true,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps::DYNAMIC_THEME,
    settings: &[],
};

static MUTED_SERVERS_ACTIVITY_BADGE_ACTIVE: AtomicBool = AtomicBool::new(false);

/// Returns whether a server icon's voice/activity badge should be rendered.
pub fn should_show_guild_activity_badge(is_guild_muted: bool, has_activity: bool) -> bool {
    if !has_activity {
        return false;
    }
    !is_guild_muted || MUTED_SERVERS_ACTIVITY_BADGE_ACTIVE.load(Ordering::Acquire)
}

struct MutedServersActivityBadgePlugin;

impl NativePlugin for MutedServersActivityBadgePlugin {
    fn spec(&self) -> &'static PluginSpec {
        &MUTED_SERVERS_ACTIVITY_BADGE_SPEC
    }

    fn on_enable(&self, ctx: &PluginContext<'_>) {
        MUTED_SERVERS_ACTIVITY_BADGE_ACTIVE.store(true, Ordering::Release);
        self.sync_theme(ctx);
    }

    fn on_disable(&self, ctx: &PluginContext<'_>) {
        MUTED_SERVERS_ACTIVITY_BADGE_ACTIVE.store(false, Ordering::Release);
        ctx.clear_css();
        ctx.clear_semantic_tokens();
    }

    fn dynamic_css(&self, _ctx: &PluginContext<'_>) -> Option<String> {
        Some(
            "/* Phencord: MutedServersActivityBadge */\n\
             [class*=\"listItem\"] [class*=\"upperBadge\"] [class*=\"iconBadge\"] {\n\
               display: flex !important;\n\
               opacity: 1 !important;\n\
               visibility: visible !important;\n\
             }\n"
            .to_owned(),
        )
    }
}

// ---------------------------------------------------------------------------
// 7. NewGuildSettings
// ---------------------------------------------------------------------------

static NEW_GUILD_MESSAGES_OPTIONS: &[SelectChoice] = &[
    SelectChoice {
        label: "All messages",
        value: "0",
    },
    SelectChoice {
        label: "Only @mentions",
        value: "1",
    },
    SelectChoice {
        label: "Nothing",
        value: "2",
    },
    SelectChoice {
        label: "Server default",
        value: "3",
    },
];

static NEW_GUILD_SETTINGS_DEFS: &[SettingDef] = &[
    SettingDef {
        key: "guild",
        label: "Guild",
        description: "Mute Guild automatically",
        kind: SettingKind::Bool { default: true },
        requires_restart: false,
    },
    SettingDef {
        key: "messages",
        label: "Messages",
        description: "Server Notification Settings",
        kind: SettingKind::Select {
            default: "3",
            options: NEW_GUILD_MESSAGES_OPTIONS,
        },
        requires_restart: false,
    },
    SettingDef {
        key: "everyone",
        label: "Everyone",
        description: "Suppress @everyone and @here",
        kind: SettingKind::Bool { default: true },
        requires_restart: false,
    },
    SettingDef {
        key: "role",
        label: "Role",
        description: "Suppress All Role @mentions",
        kind: SettingKind::Bool { default: true },
        requires_restart: false,
    },
    SettingDef {
        key: "highlights",
        label: "Highlights",
        description: "Suppress Highlights automatically",
        kind: SettingKind::Bool { default: true },
        requires_restart: false,
    },
    SettingDef {
        key: "events",
        label: "Events",
        description: "Mute New Events automatically",
        kind: SettingKind::Bool { default: true },
        requires_restart: false,
    },
    SettingDef {
        key: "showAllChannels",
        label: "Show All Channels",
        description: "Show all channels automatically",
        kind: SettingKind::Bool { default: true },
        requires_restart: false,
    },
];

pub static NEW_GUILD_SETTINGS_SPEC: PluginSpec = PluginSpec {
    id: "newGuildSettings",
    name: "NewGuildSettings",
    description: "Automatically mute new servers and change various other settings upon joining",
    authors: &["aerosstube"],
    tags: &["Servers", "Customisation"],
    required: false,
    hidden: false,
    requires_restart: true,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps::NONE,
    settings: NEW_GUILD_SETTINGS_DEFS,
};

/// Discord `UserGuildSettings` flag bit disabling opt-in channels (shows all channels).
const USER_GUILD_SETTINGS_SHOW_ALL_CHANNELS_FLAG: u64 = 1 << 14;

fn read_select_u8(ctx: &PluginContext<'_>, key: &str, default: u8) -> u8 {
    if let Some(raw) = ctx
        .config
        .plugin_settings
        .get(ctx.spec.id)
        .and_then(|m| m.get(key))
    {
        if let Some(n) = raw.as_u64() {
            return n.min(u64::from(u8::MAX)) as u8;
        }
        if let Some(s) = raw.as_str() {
            if let Ok(n) = s.trim().parse::<u8>() {
                return n;
            }
        }
    }
    ctx.str(key).trim().parse::<u8>().unwrap_or(default)
}

/// Builds the Discord `PATCH /users/@me/guilds/{guild_id}/settings` payload applied when joining
/// a new server, honoring all 7 `NewGuildSettings` options.
pub fn build_new_guild_settings_payload(ctx: &PluginContext<'_>) -> Value {
    let mut obj = serde_json::Map::new();
    obj.insert("muted".to_owned(), Value::Bool(ctx.bool("guild")));
    obj.insert(
        "suppress_everyone".to_owned(),
        Value::Bool(ctx.bool("everyone")),
    );
    obj.insert("suppress_roles".to_owned(), Value::Bool(ctx.bool("role")));
    obj.insert(
        "mute_scheduled_events".to_owned(),
        Value::Bool(ctx.bool("events")),
    );
    obj.insert(
        "notify_highlights".to_owned(),
        Value::from(if ctx.bool("highlights") { 1u8 } else { 0u8 }),
    );

    let msg_level = read_select_u8(ctx, "messages", 3);
    if msg_level <= 2 {
        obj.insert("message_notifications".to_owned(), Value::from(msg_level));
    }

    if ctx.bool("showAllChannels") {
        obj.insert(
            "flags".to_owned(),
            Value::from(USER_GUILD_SETTINGS_SHOW_ALL_CHANNELS_FLAG),
        );
    }

    Value::Object(obj)
}

static NEW_GUILD_SETTINGS_ACTIVE: AtomicBool = AtomicBool::new(false);

/// Returns whether `NewGuildSettings` is currently active.
pub fn new_guild_settings_active() -> bool {
    NEW_GUILD_SETTINGS_ACTIVE.load(Ordering::Acquire)
}

struct NewGuildSettingsPlugin;

impl NativePlugin for NewGuildSettingsPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &NEW_GUILD_SETTINGS_SPEC
    }

    fn on_enable(&self, _ctx: &PluginContext<'_>) {
        NEW_GUILD_SETTINGS_ACTIVE.store(true, Ordering::Release);
    }

    fn on_disable(&self, _ctx: &PluginContext<'_>) {
        NEW_GUILD_SETTINGS_ACTIVE.store(false, Ordering::Release);
    }
}

// ---------------------------------------------------------------------------
// 8. NoDevtoolsWarning
// ---------------------------------------------------------------------------

pub static NO_DEVTOOLS_WARNING_SPEC: PluginSpec = PluginSpec {
    id: "noDevtoolsWarning",
    name: "NoDevtoolsWarning",
    description: "Disables the 'HOLD UP' banner in the console. As a side effect, also prevents Discord from hiding your token, which prevents random logouts.",
    authors: &["aerosstube"],
    tags: &["Developers", "Console"],
    required: false,
    hidden: false,
    requires_restart: true,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps::NONE,
    settings: &[],
};

static NO_DEVTOOLS_WARNING_ACTIVE: AtomicBool = AtomicBool::new(false);

/// Returns whether `NoDevtoolsWarning` is enabled and suppressing the DevTools warning/token-wipe.
pub fn no_devtools_warning_active() -> bool {
    NO_DEVTOOLS_WARNING_ACTIVE.load(Ordering::Acquire)
}

/// Returns `true` if a console message is Discord's "Hold Up!" self-XSS banner and should be dropped.
pub fn should_suppress_devtools_banner(message: &str) -> bool {
    if !NO_DEVTOOLS_WARNING_ACTIVE.load(Ordering::Acquire) {
        return false;
    }
    let lower = message.to_ascii_lowercase();
    lower.contains("hold up!")
        || lower.contains("copy/paste something here")
        || lower.contains("self-xss")
        || lower.contains("setdevtoolscallbacks")
}

/// Returns `true` when Discord should keep the auth token intact instead of wiping localStorage
/// upon opening DevTools.
pub fn should_preserve_auth_token_on_devtools() -> bool {
    NO_DEVTOOLS_WARNING_ACTIVE.load(Ordering::Acquire)
}

struct NoDevtoolsWarningPlugin;

impl NativePlugin for NoDevtoolsWarningPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &NO_DEVTOOLS_WARNING_SPEC
    }

    fn on_enable(&self, _ctx: &PluginContext<'_>) {
        NO_DEVTOOLS_WARNING_ACTIVE.store(true, Ordering::Release);
    }

    fn on_disable(&self, _ctx: &PluginContext<'_>) {
        NO_DEVTOOLS_WARNING_ACTIVE.store(false, Ordering::Release);
    }
}

// ---------------------------------------------------------------------------
// 9. NoPendingCount
// ---------------------------------------------------------------------------

static NO_PENDING_COUNT_SETTINGS: &[SettingDef] = &[
    SettingDef {
        key: "hideFriendRequestsCount",
        label: "Hide Friend Requests Count",
        description: "Hide incoming friend requests count",
        kind: SettingKind::Bool { default: true },
        requires_restart: true,
    },
    SettingDef {
        key: "hideMessageRequestsCount",
        label: "Hide Message Requests Count",
        description: "Hide message requests count",
        kind: SettingKind::Bool { default: true },
        requires_restart: true,
    },
    SettingDef {
        key: "hidePremiumOffersCount",
        label: "Hide Premium Offers Count",
        description: "Hide nitro offers count",
        kind: SettingKind::Bool { default: true },
        requires_restart: true,
    },
];

pub static NO_PENDING_COUNT_SPEC: PluginSpec = PluginSpec {
    id: "noPendingCount",
    name: "NoPendingCount",
    description: "Removes the ping count of incoming friend requests, message requests, and nitro offers.",
    authors: &["aerosstube"],
    tags: &["Notifications", "Appearance"],
    required: false,
    hidden: false,
    requires_restart: true,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps::DYNAMIC_THEME,
    settings: NO_PENDING_COUNT_SETTINGS,
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PendingCounts {
    pub friend_requests: u32,
    pub message_requests: u32,
    pub premium_offers: u32,
}

impl PendingCounts {
    pub fn total(&self) -> u32 {
        self.friend_requests
            .saturating_add(self.message_requests)
            .saturating_add(self.premium_offers)
    }
}

/// Applies `NoPendingCount` settings to raw pending badge counters.
pub fn no_pending_count_filter(counts: PendingCounts, ctx: &PluginContext<'_>) -> PendingCounts {
    PendingCounts {
        friend_requests: if ctx.bool("hideFriendRequestsCount") {
            0
        } else {
            counts.friend_requests
        },
        message_requests: if ctx.bool("hideMessageRequestsCount") {
            0
        } else {
            counts.message_requests
        },
        premium_offers: if ctx.bool("hidePremiumOffersCount") {
            0
        } else {
            counts.premium_offers
        },
    }
}

struct NoPendingCountPlugin;

impl NativePlugin for NoPendingCountPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &NO_PENDING_COUNT_SPEC
    }

    fn dynamic_css(&self, ctx: &PluginContext<'_>) -> Option<String> {
        let mut selectors = Vec::new();
        if ctx.bool("hideFriendRequestsCount") {
            selectors.push("[data-list-item-id*=\"friends\"] [class*=\"numberBadge\"]");
            selectors.push("[aria-label*=\"Friends\"] [class*=\"numberBadge\"]");
        }
        if ctx.bool("hideMessageRequestsCount") {
            selectors.push("[data-list-item-id*=\"message-requests\"] [class*=\"numberBadge\"]");
            selectors.push("[aria-label*=\"Message Requests\"] [class*=\"numberBadge\"]");
        }
        if ctx.bool("hidePremiumOffersCount") {
            selectors.push("[data-list-item-id*=\"nitro\"] [class*=\"numberBadge\"]");
            selectors.push("[data-list-item-id*=\"shop\"] [class*=\"numberBadge\"]");
        }
        if selectors.is_empty() {
            return None;
        }
        Some(format!(
            "/* Phencord: NoPendingCount */\n{} {{ display: none !important; }}\n",
            selectors.join(",\n")
        ))
    }
}

// ---------------------------------------------------------------------------
// 10. NoSystemBadge (noSystemBadge.discordDesktop)
// ---------------------------------------------------------------------------

pub static NO_SYSTEM_BADGE_SPEC: PluginSpec = PluginSpec {
    id: "noSystemBadge.discordDesktop",
    name: "NoSystemBadge",
    description: "Disables the taskbar and system tray unread count badge.",
    authors: &["aerosstube"],
    tags: &["Notifications", "Appearance"],
    required: false,
    hidden: false,
    requires_restart: true,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps::NONE,
    settings: &[],
};

static NO_SYSTEM_BADGE_ACTIVE: AtomicBool = AtomicBool::new(false);

/// Returns `true` when taskbar/tray unread badges should be suppressed.
pub fn should_suppress_system_badge() -> bool {
    NO_SYSTEM_BADGE_ACTIVE.load(Ordering::Acquire)
}

/// Computes the effective taskbar/system tray unread badge count.
pub fn effective_system_badge_count(raw_unread: u32) -> u32 {
    if should_suppress_system_badge() {
        0
    } else {
        raw_unread
    }
}

struct NoSystemBadgePlugin;

impl NativePlugin for NoSystemBadgePlugin {
    fn spec(&self) -> &'static PluginSpec {
        &NO_SYSTEM_BADGE_SPEC
    }

    fn on_enable(&self, _ctx: &PluginContext<'_>) {
        NO_SYSTEM_BADGE_ACTIVE.store(true, Ordering::Release);
    }

    fn on_disable(&self, _ctx: &PluginContext<'_>) {
        NO_SYSTEM_BADGE_ACTIVE.store(false, Ordering::Release);
    }
}

// ---------------------------------------------------------------------------
// 11. NoTypingAnimation
// ---------------------------------------------------------------------------

pub static NO_TYPING_ANIMATION_SPEC: PluginSpec = PluginSpec {
    id: "noTypingAnimation",
    name: "NoTypingAnimation",
    description: "Disables the CPU-intensive typing dots animation",
    authors: &["aerosstube"],
    tags: &["Appearance"],
    required: false,
    hidden: false,
    requires_restart: true,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps::DYNAMIC_THEME,
    settings: &[],
};

static NO_TYPING_ANIMATION_ACTIVE: AtomicBool = AtomicBool::new(false);

/// Returns whether typing dots bounce animations are currently disabled.
pub fn is_typing_animation_disabled() -> bool {
    NO_TYPING_ANIMATION_ACTIVE.load(Ordering::Acquire)
}

struct NoTypingAnimationPlugin;

impl NativePlugin for NoTypingAnimationPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &NO_TYPING_ANIMATION_SPEC
    }

    fn on_enable(&self, ctx: &PluginContext<'_>) {
        NO_TYPING_ANIMATION_ACTIVE.store(true, Ordering::Release);
        self.sync_theme(ctx);
    }

    fn on_disable(&self, ctx: &PluginContext<'_>) {
        NO_TYPING_ANIMATION_ACTIVE.store(false, Ordering::Release);
        ctx.clear_css();
        ctx.clear_semantic_tokens();
    }

    fn dynamic_css(&self, _ctx: &PluginContext<'_>) -> Option<String> {
        Some(
            "/* Phencord: NoTypingAnimation */\n\
             [class*=\"typingDots\"] *,\n\
             [class*=\"pulsingEllipsis\"] *,\n\
             [class*=\"ellipsis_\"] *,\n\
             [class*=\"dots_\"] circle,\n\
             [class*=\"spinnerItem\"] {\n\
               animation: none !important;\n\
               transition: none !important;\n\
               transform: none !important;\n\
             }\n"
            .to_owned(),
        )
    }
}

// ---------------------------------------------------------------------------
// 12. OnePingPerDM
// ---------------------------------------------------------------------------

static ONE_PING_CHANNEL_OPTIONS: &[SelectChoice] = &[
    SelectChoice {
        label: "Both",
        value: "both_dms",
    },
    SelectChoice {
        label: "User DMs",
        value: "user_dm",
    },
    SelectChoice {
        label: "Group DMs",
        value: "group_dm",
    },
];

static ONE_PING_PER_DM_SETTINGS: &[SettingDef] = &[
    SettingDef {
        key: "channelToAffect",
        label: "Channel To Affect",
        description: "Select the type of DM for the plugin to affect",
        kind: SettingKind::Select {
            default: "both_dms",
            options: ONE_PING_CHANNEL_OPTIONS,
        },
        requires_restart: false,
    },
    SettingDef {
        key: "allowMentions",
        label: "Allow Mentions",
        description: "Receive audio pings for @mentions",
        kind: SettingKind::Bool { default: false },
        requires_restart: false,
    },
    SettingDef {
        key: "allowEveryone",
        label: "Allow Everyone",
        description: "Receive audio pings for @everyone and @here in group DMs",
        kind: SettingKind::Bool { default: false },
        requires_restart: false,
    },
];

pub static ONE_PING_PER_DM_SPEC: PluginSpec = PluginSpec {
    id: "onePingPerDM",
    name: "OnePingPerDM",
    description: "If unread messages are sent by a user in DMs multiple times, you'll only receive one audio ping. Read the messages to reset the limit",
    authors: &["aerosstube"],
    tags: &["Notifications", "Customisation"],
    required: false,
    hidden: false,
    requires_restart: true,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps(HookCaps::INCOMING_MESSAGE.0 | HookCaps::NOTIFICATIONS.0),
    settings: ONE_PING_PER_DM_SETTINGS,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DmChannelKind {
    UserDm,
    GroupDm,
    GuildChannel,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DmPingChannelState {
    pub pinged_once: bool,
    pub suppressed_pings: u32,
    pub last_message_id: Option<String>,
}

/// Per-DM-channel notification deduplication tracker honoring `channelToAffect`, `allowMentions`,
/// and `allowEveryone`.
#[derive(Clone, Debug, Default)]
pub struct OnePingTracker {
    channels: HashMap<String, DmPingChannelState>,
    order: VecDeque<String>,
}

impl OnePingTracker {
    pub fn new() -> Self {
        Self::default()
    }

    /// Evaluates whether an incoming message should trigger an audio ping and updates unread state.
    pub fn should_play_ping(
        &mut self,
        channel_id: &str,
        kind: DmChannelKind,
        is_direct_mention: bool,
        mentions_everyone: bool,
        message_id: Option<&str>,
        ctx: &PluginContext<'_>,
    ) -> bool {
        let affected = match (ctx.str("channelToAffect"), kind) {
            ("user_dm", DmChannelKind::UserDm) => true,
            ("group_dm", DmChannelKind::GroupDm) => true,
            ("both_dms", DmChannelKind::UserDm | DmChannelKind::GroupDm) => true,
            (_, DmChannelKind::GuildChannel) => false,
            _ => false,
        };
        if !affected {
            return true;
        }

        if !self.channels.contains_key(channel_id) {
            while self.channels.len() >= MAX_CACHE_ENTRIES {
                if let Some(oldest) = self.order.pop_front() {
                    self.channels.remove(&oldest);
                } else if let Some(any_key) = self.channels.keys().next().cloned() {
                    self.channels.remove(&any_key);
                } else {
                    break;
                }
            }
            self.order.push_back(channel_id.to_owned());
        }

        let entry = self.channels.entry(channel_id.to_owned()).or_default();
        if let Some(mid) = message_id {
            entry.last_message_id = Some(mid.to_owned());
        }

        if is_direct_mention && ctx.bool("allowMentions") {
            entry.pinged_once = true;
            return true;
        }
        if mentions_everyone && kind == DmChannelKind::GroupDm && ctx.bool("allowEveryone") {
            entry.pinged_once = true;
            return true;
        }

        if !entry.pinged_once {
            entry.pinged_once = true;
            true
        } else {
            entry.suppressed_pings = entry.suppressed_pings.saturating_add(1);
            false
        }
    }

    /// Resets the unread ping limit for `channel_id` once the user reads messages in that DM.
    pub fn mark_channel_read(&mut self, channel_id: &str) {
        if self.channels.remove(channel_id).is_some() {
            if let Some(pos) = self.order.iter().position(|id| id == channel_id) {
                self.order.remove(pos);
            }
        }
    }

    /// Returns the tracked state for a DM channel if unread pings have been seen.
    pub fn channel_state(&self, channel_id: &str) -> Option<&DmPingChannelState> {
        self.channels.get(channel_id)
    }

    pub fn clear(&mut self) {
        self.channels.clear();
        self.order.clear();
    }
}

static ONE_PING_TRACKER: LazyLock<Mutex<OnePingTracker>> =
    LazyLock::new(|| Mutex::new(OnePingTracker::new()));

/// Evaluates whether an incoming DM message should play an audio ping using the global tracker.
pub fn one_ping_should_play(
    channel_id: &str,
    kind: DmChannelKind,
    is_direct_mention: bool,
    mentions_everyone: bool,
    message_id: Option<&str>,
    ctx: &PluginContext<'_>,
) -> bool {
    ONE_PING_TRACKER
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .should_play_ping(
            channel_id,
            kind,
            is_direct_mention,
            mentions_everyone,
            message_id,
            ctx,
        )
}

/// Resets the global `OnePingPerDM` state for a channel when it is read.
pub fn one_ping_mark_read(channel_id: &str) {
    ONE_PING_TRACKER
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .mark_channel_read(channel_id);
}

fn infer_dm_kind_from_message(msg: &Value) -> DmChannelKind {
    if msg
        .get("guild_id")
        .and_then(Value::as_str)
        .is_some_and(|g| !g.is_empty())
    {
        return DmChannelKind::GuildChannel;
    }
    match msg.get("channel_type").and_then(Value::as_u64) {
        Some(3) => DmChannelKind::GroupDm,
        Some(1) => DmChannelKind::UserDm,
        _ => {
            let is_group = msg
                .get("recipients")
                .and_then(Value::as_array)
                .is_some_and(|r| r.len() > 1);
            if is_group {
                DmChannelKind::GroupDm
            } else {
                DmChannelKind::UserDm
            }
        }
    }
}

struct OnePingPerDmPlugin;

impl NativePlugin for OnePingPerDmPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &ONE_PING_PER_DM_SPEC
    }

    fn on_disable(&self, _ctx: &PluginContext<'_>) {
        ONE_PING_TRACKER
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
    }

    fn on_incoming_message(&self, msg: &mut Value, ctx: &PluginContext<'_>) -> bool {
        let Some(channel_id) = msg.get("channel_id").and_then(Value::as_str) else {
            return false;
        };
        let kind = infer_dm_kind_from_message(msg);
        if kind == DmChannelKind::GuildChannel {
            return false;
        }
        let is_direct_mention = msg
            .get("mentions")
            .and_then(Value::as_array)
            .is_some_and(|arr| !arr.is_empty());
        let mentions_everyone = msg
            .get("mention_everyone")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let message_id = msg.get("id").and_then(Value::as_str);

        let _play = one_ping_should_play(
            channel_id,
            kind,
            is_direct_mention,
            mentions_everyone,
            message_id,
            ctx,
        );
        false
    }
}

// ---------------------------------------------------------------------------
// 13. ReadAllNotificationsButton
// ---------------------------------------------------------------------------

pub static READ_ALL_NOTIFICATIONS_BUTTON_SPEC: PluginSpec = PluginSpec {
    id: "readAllNotificationsButton",
    name: "ReadAllNotificationsButton",
    description: "Read all server notifications with a single button click!",
    authors: &["aerosstube"],
    tags: &["Notifications", "Shortcuts"],
    required: false,
    hidden: false,
    requires_restart: false,
    default_enabled: false,
    dependencies: &["_api/serverList"],
    capabilities: HookCaps::DYNAMIC_THEME,
    settings: &[],
};

/// Builds a deduplicated Discord `BULK_ACK` payload for marking all unread channels as read.
pub fn build_bulk_ack_payload(unread_channels: &[(String, String)]) -> Value {
    let mut dedup: BTreeMap<&str, &str> = BTreeMap::new();
    for (channel_id, message_id) in unread_channels {
        let cid = channel_id.trim();
        let mid = message_id.trim();
        if !cid.is_empty() && !mid.is_empty() {
            dedup.insert(cid, mid);
        }
    }
    let channels: Vec<Value> = dedup
        .into_iter()
        .map(|(channel_id, message_id)| {
            json!({
                "channel_id": channel_id,
                "message_id": message_id,
                "read_state_type": 0,
            })
        })
        .collect();
    json!({
        "type": "BULK_ACK",
        "channels": channels,
    })
}

struct ReadAllNotificationsButtonPlugin;

impl NativePlugin for ReadAllNotificationsButtonPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &READ_ALL_NOTIFICATIONS_BUTTON_SPEC
    }

    fn dynamic_css(&self, _ctx: &PluginContext<'_>) -> Option<String> {
        Some(
            "/* Phencord: ReadAllNotificationsButton */\n\
             .vc-ranb-button {\n\
               font-size: 11px;\n\
               line-height: 1.2;\n\
               padding: 4px 6px;\n\
               min-height: 24px;\n\
               width: 48px;\n\
               border-radius: 8px;\n\
               margin: 4px auto;\n\
             }\n"
            .to_owned(),
        )
    }
}

// ---------------------------------------------------------------------------
// 14. RelationshipNotifier
// ---------------------------------------------------------------------------

static RELATIONSHIP_NOTIFIER_SETTINGS: &[SettingDef] = &[
    SettingDef {
        key: "notices",
        label: "Notices",
        description: "Also show a notice at the top of your screen when removed (use this if you don't want to miss any notifications).",
        kind: SettingKind::Bool { default: false },
        requires_restart: false,
    },
    SettingDef {
        key: "offlineRemovals",
        label: "Offline Removals",
        description: "Notify you when starting discord if you were removed while offline.",
        kind: SettingKind::Bool { default: true },
        requires_restart: false,
    },
    SettingDef {
        key: "friends",
        label: "Friends",
        description: "Notify when a friend removes you",
        kind: SettingKind::Bool { default: true },
        requires_restart: false,
    },
    SettingDef {
        key: "friendRequestCancels",
        label: "Friend Request Cancels",
        description: "Notify when a friend request is cancelled",
        kind: SettingKind::Bool { default: true },
        requires_restart: false,
    },
    SettingDef {
        key: "servers",
        label: "Servers",
        description: "Notify when removed from a server",
        kind: SettingKind::Bool { default: true },
        requires_restart: false,
    },
    SettingDef {
        key: "groups",
        label: "Groups",
        description: "Notify when removed from a group chat",
        kind: SettingKind::Bool { default: true },
        requires_restart: false,
    },
];

pub static RELATIONSHIP_NOTIFIER_SPEC: PluginSpec = PluginSpec {
    id: "relationshipNotifier",
    name: "RelationshipNotifier",
    description: "Notifies you when a friend, group chat, or server removes you.",
    authors: &["aerosstube"],
    tags: &["Friends", "Notifications"],
    required: false,
    hidden: false,
    requires_restart: true,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps(HookCaps::LOCAL_STORE.0 | HookCaps::NOTIFICATIONS.0),
    settings: RELATIONSHIP_NOTIFIER_SETTINGS,
};

/// Persisted snapshot of known friends, pending friend requests, servers, and group DMs.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RelationshipSnapshot {
    pub friends: BTreeMap<String, String>,
    pub incoming_requests: BTreeMap<String, String>,
    pub outgoing_requests: BTreeMap<String, String>,
    pub guilds: BTreeMap<String, String>,
    pub groups: BTreeMap<String, String>,
}

impl RelationshipSnapshot {
    fn enforce_caps(&mut self) {
        for map in [
            &mut self.friends,
            &mut self.incoming_requests,
            &mut self.outgoing_requests,
            &mut self.guilds,
            &mut self.groups,
        ] {
            cap_btree_len(map, MAX_PERSISTED_ENTRIES);
            for name in map.values_mut() {
                if name.chars().count() > MAX_RELATIONSHIP_NAME_CHARS {
                    *name = truncate_chars(name, MAX_RELATIONSHIP_NAME_CHARS);
                }
            }
        }
    }

    pub fn to_json(&self) -> Value {
        serde_json::to_value(self).unwrap_or(Value::Null)
    }

    pub fn from_json(val: Value) -> Option<Self> {
        if val.is_null() {
            return None;
        }
        serde_json::from_value::<Self>(val).ok().map(|mut snap| {
            snap.enforce_caps();
            snap
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RelationshipRemovalKind {
    FriendRemoved,
    FriendRequestCancelled,
    ServerRemoved,
    GroupRemoved,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RelationshipRemovalEvent {
    pub kind: RelationshipRemovalKind,
    pub id: String,
    pub name: String,
    pub offline: bool,
    pub show_notice: bool,
    pub title: String,
    pub body: String,
}

/// Computes diff notifications between `prev` and `current` relationship snapshots, respecting
/// self-initiated removals (`manually_removed`) and all 6 `RelationshipNotifier` settings.
pub fn diff_relationship_snapshots(
    prev: &RelationshipSnapshot,
    current: &RelationshipSnapshot,
    manually_removed: &HashSet<String>,
    offline: bool,
    ctx: &PluginContext<'_>,
) -> Vec<RelationshipRemovalEvent> {
    if offline && !ctx.bool("offlineRemovals") {
        return Vec::new();
    }

    let show_notice = ctx.bool("notices");
    let mut events = Vec::new();

    if ctx.bool("friends") {
        for (id, name) in &prev.friends {
            if !current.friends.contains_key(id) && !manually_removed.contains(id) {
                events.push(RelationshipRemovalEvent {
                    kind: RelationshipRemovalKind::FriendRemoved,
                    id: id.clone(),
                    name: name.clone(),
                    offline,
                    show_notice,
                    title: "Friend Removed".to_owned(),
                    body: format!("{name} removed you as a friend."),
                });
            }
        }
    }

    if ctx.bool("friendRequestCancels") {
        for (id, name) in prev
            .incoming_requests
            .iter()
            .chain(prev.outgoing_requests.iter())
        {
            let still_pending = current.incoming_requests.contains_key(id)
                || current.outgoing_requests.contains_key(id);
            let became_friend = current.friends.contains_key(id);
            if !still_pending && !became_friend && !manually_removed.contains(id) {
                events.push(RelationshipRemovalEvent {
                    kind: RelationshipRemovalKind::FriendRequestCancelled,
                    id: id.clone(),
                    name: name.clone(),
                    offline,
                    show_notice,
                    title: "Friend Request Cancelled".to_owned(),
                    body: format!("A friend request with {name} was cancelled."),
                });
            }
        }
    }

    if ctx.bool("servers") {
        for (id, name) in &prev.guilds {
            if !current.guilds.contains_key(id) && !manually_removed.contains(id) {
                events.push(RelationshipRemovalEvent {
                    kind: RelationshipRemovalKind::ServerRemoved,
                    id: id.clone(),
                    name: name.clone(),
                    offline,
                    show_notice,
                    title: "Removed From Server".to_owned(),
                    body: format!("You were removed from the server {name}."),
                });
            }
        }
    }

    if ctx.bool("groups") {
        for (id, name) in &prev.groups {
            if !current.groups.contains_key(id) && !manually_removed.contains(id) {
                events.push(RelationshipRemovalEvent {
                    kind: RelationshipRemovalKind::GroupRemoved,
                    id: id.clone(),
                    name: name.clone(),
                    offline,
                    show_notice,
                    title: "Removed From Group".to_owned(),
                    body: format!("You were removed from the group {name}."),
                });
            }
        }
    }

    events
}

#[derive(Default)]
struct RelationshipNotifierState {
    snapshot: Option<RelationshipSnapshot>,
    manually_removed: HashSet<String>,
    pending_notices: Vec<RelationshipRemovalEvent>,
}

static RELATIONSHIP_NOTIFIER_STATE: LazyLock<Mutex<RelationshipNotifierState>> =
    LazyLock::new(|| Mutex::new(RelationshipNotifierState::default()));

/// Marks an entity ID (user/guild/group) as intentionally removed by the local user so the next
/// snapshot sync will not emit a false removal notification.
pub fn relationship_notifier_mark_manual_removal(id: &str) {
    let mut st = RELATIONSHIP_NOTIFIER_STATE
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    if !st.manually_removed.contains(id) && st.manually_removed.len() >= MAX_CACHE_ENTRIES {
        if let Some(evict) = st.manually_removed.iter().next().cloned() {
            st.manually_removed.remove(&evict);
        }
    }
    st.manually_removed.insert(id.to_owned());
}

/// Replaces the persisted snapshot, computes removal notifications against the previous snapshot,
/// saves the updated snapshot to `ctx.save_store()`, and dispatches notifications/notices.
pub fn relationship_notifier_sync_snapshot(
    mut current: RelationshipSnapshot,
    offline: bool,
    ctx: &PluginContext<'_>,
) -> Vec<RelationshipRemovalEvent> {
    current.enforce_caps();

    // Load baseline from disk BEFORE holding RELATIONSHIP_NOTIFIER_STATE lock.
    let needs_load = RELATIONSHIP_NOTIFIER_STATE
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .snapshot
        .is_none();
    let disk_baseline = if needs_load {
        RelationshipSnapshot::from_json(ctx.load_store())
    } else {
        None
    };

    let events = {
        let mut st = RELATIONSHIP_NOTIFIER_STATE
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if st.snapshot.is_none() {
            st.snapshot = disk_baseline;
        }
        let events = match &st.snapshot {
            Some(prev) => {
                diff_relationship_snapshots(prev, &current, &st.manually_removed, offline, ctx)
            }
            None => Vec::new(),
        };
        st.manually_removed.clear();
        st.snapshot = Some(current.clone());
        for ev in &events {
            if ev.show_notice {
                if st.pending_notices.len() >= MAX_PERSISTED_ENTRIES {
                    let excess = st.pending_notices.len() - MAX_PERSISTED_ENTRIES + 1;
                    st.pending_notices.drain(0..excess);
                }
                st.pending_notices.push(ev.clone());
            }
        }
        events
    };

    ctx.save_store(&current.to_json());
    if let [ev] = events.as_slice() {
        ctx.notify(&ev.title, &ev.body);
    } else if events.len() > 1 {
        let summary = format!(
            "{} relationship removals detected (including: {})",
            events.len(),
            events[0].body
        );
        ctx.notify("RelationshipNotifier", &summary);
    }
    events
}

/// Drains queued top-of-screen removal notices (populated when `notices` is enabled).
pub fn relationship_notifier_take_notices() -> Vec<RelationshipRemovalEvent> {
    let mut st = RELATIONSHIP_NOTIFIER_STATE
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    std::mem::take(&mut st.pending_notices)
}

struct RelationshipNotifierPlugin;

impl NativePlugin for RelationshipNotifierPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &RELATIONSHIP_NOTIFIER_SPEC
    }

    fn on_enable(&self, ctx: &PluginContext<'_>) {
        if let Some(loaded) = RelationshipSnapshot::from_json(ctx.load_store()) {
            RELATIONSHIP_NOTIFIER_STATE
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .snapshot = Some(loaded);
        }
    }

    fn on_disable(&self, _ctx: &PluginContext<'_>) {
        let mut st = RELATIONSHIP_NOTIFIER_STATE
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        st.snapshot = None;
        st.manually_removed.clear();
        st.pending_notices.clear();
    }
}

// ---------------------------------------------------------------------------
// 15. SilentTyping
// ---------------------------------------------------------------------------

static SILENT_TYPING_SETTINGS: &[SettingDef] = &[
    SettingDef {
        key: "showIcon",
        label: "Show Icon",
        description: "Show an icon for toggling the plugin",
        kind: SettingKind::Bool { default: false },
        requires_restart: true,
    },
    SettingDef {
        key: "contextMenu",
        label: "Context Menu",
        description: "Add option to toggle the functionality in the chat input context menu",
        kind: SettingKind::Bool { default: true },
        requires_restart: false,
    },
    SettingDef {
        key: "isEnabled",
        label: "Is Enabled",
        description: "Toggle functionality",
        kind: SettingKind::Bool { default: true },
        requires_restart: false,
    },
    SettingDef {
        key: "showTypingIn",
        label: "Show Typing In",
        description: "Comma-separated list of channel IDs to always show typing in",
        kind: SettingKind::String {
            default: "",
            placeholder: "channel_id_1, channel_id_2",
        },
        requires_restart: false,
    },
];

pub static SILENT_TYPING_SPEC: PluginSpec = PluginSpec {
    id: "silentTyping",
    name: "SilentTyping",
    description: "Hide that you are typing",
    authors: &["aerosstube"],
    tags: &["Chat", "Privacy"],
    required: false,
    hidden: false,
    requires_restart: false,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps::DYNAMIC_THEME.union(HookCaps::TYPING),
    settings: SILENT_TYPING_SETTINGS,
};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SilentTypingPolicy {
    pub active: bool,
    pub show_icon: bool,
    pub context_menu: bool,
    pub is_enabled: bool,
    pub excluded_locations: HashSet<String>,
}

impl SilentTypingPolicy {
    pub fn from_context(ctx: &PluginContext<'_>, active: bool) -> Self {
        let mut excluded_locations: HashSet<String> = parse_id_list(ctx.str("showTypingIn"))
            .into_iter()
            .map(str::to_owned)
            .collect();
        // Also honor legacy `disabledLocations` key if present in user config.
        let legacy = ctx
            .config
            .plugin_setting_str(SILENT_TYPING_SPEC.id, "disabledLocations", "");
        for id in parse_id_list(legacy) {
            excluded_locations.insert(id.to_owned());
        }
        Self {
            active,
            show_icon: ctx.bool("showIcon"),
            context_menu: ctx.bool("contextMenu"),
            is_enabled: ctx.bool("isEnabled"),
            excluded_locations,
        }
    }

    pub fn should_suppress(&self, channel_id: &str, guild_id: Option<&str>) -> bool {
        if !self.active || !self.is_enabled {
            return false;
        }
        let cid = channel_id.trim();
        if !cid.is_empty() && self.excluded_locations.contains(cid) {
            return false;
        }
        if let Some(gid) = guild_id.map(str::trim).filter(|s| !s.is_empty()) {
            if self.excluded_locations.contains(gid) {
                return false;
            }
        }
        true
    }
}

static SILENT_TYPING_STATE: LazyLock<RwLock<SilentTypingPolicy>> =
    LazyLock::new(|| RwLock::new(SilentTypingPolicy::default()));

/// Returns whether outbound typing indicators should be suppressed for `(channel_id, guild_id)`
/// according to the active `SilentTyping` policy.
pub fn should_suppress_typing(channel_id: &str, guild_id: Option<&str>) -> bool {
    SILENT_TYPING_STATE
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .should_suppress(channel_id, guild_id)
}

/// Evaluates typing suppression directly against an explicit `PluginContext`.
pub fn should_suppress_typing_with_ctx(
    channel_id: &str,
    guild_id: Option<&str>,
    ctx: &PluginContext<'_>,
) -> bool {
    SilentTypingPolicy::from_context(ctx, true).should_suppress(channel_id, guild_id)
}

/// Returns a snapshot of the active `SilentTyping` policy (`showIcon`, `contextMenu`, `isEnabled`,
/// excluded channel/guild IDs).
pub fn silent_typing_policy() -> SilentTypingPolicy {
    SILENT_TYPING_STATE
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .clone()
}

/// Toggles the live `SilentTyping` suppression switch and returns the new `is_enabled` state.
pub fn silent_typing_toggle() -> bool {
    let mut st = SILENT_TYPING_STATE
        .write()
        .unwrap_or_else(PoisonError::into_inner);
    st.is_enabled = !st.is_enabled;
    st.is_enabled
}

struct SilentTypingPlugin;

impl NativePlugin for SilentTypingPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &SILENT_TYPING_SPEC
    }

    fn on_enable(&self, ctx: &PluginContext<'_>) {
        *SILENT_TYPING_STATE
            .write()
            .unwrap_or_else(PoisonError::into_inner) = SilentTypingPolicy::from_context(ctx, true);
        self.sync_theme(ctx);
    }

    fn on_settings_changed(&self, ctx: &PluginContext<'_>) {
        *SILENT_TYPING_STATE
            .write()
            .unwrap_or_else(PoisonError::into_inner) = SilentTypingPolicy::from_context(ctx, true);
        self.sync_theme(ctx);
    }

    fn on_disable(&self, ctx: &PluginContext<'_>) {
        *SILENT_TYPING_STATE
            .write()
            .unwrap_or_else(PoisonError::into_inner) = SilentTypingPolicy::default();
        ctx.clear_css();
        ctx.clear_semantic_tokens();
    }

    fn dynamic_css(&self, ctx: &PluginContext<'_>) -> Option<String> {
        if !ctx.bool("showIcon") {
            return None;
        }
        Some(
            "/* Phencord: SilentTyping chatbar toggle icon */\n\
             .vc-silent-typing-icon { display: inline-flex; align-items: center; padding: 0 4px; }\n"
                .to_owned(),
        )
    }
}

// ---------------------------------------------------------------------------
// 16. SortFriendRequests
// ---------------------------------------------------------------------------

static SORT_FRIEND_REQUESTS_SETTINGS: &[SettingDef] = &[SettingDef {
    key: "showDates",
    label: "Show Dates",
    description: "Show dates on friend requests",
    kind: SettingKind::Bool { default: false },
    requires_restart: true,
}];

pub static SORT_FRIEND_REQUESTS_SPEC: PluginSpec = PluginSpec {
    id: "sortFriendRequests",
    name: "SortFriendRequests",
    description: "Sorts friend requests by date of receipt",
    authors: &["aerosstube"],
    tags: &["Friends", "Organisation"],
    required: false,
    hidden: false,
    requires_restart: true,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps::DYNAMIC_THEME,
    settings: SORT_FRIEND_REQUESTS_SETTINGS,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FriendRequestEntry {
    pub user_id: String,
    pub username: String,
    pub since_ms: Option<u64>,
}

/// Converts a UTC Unix timestamp in milliseconds to `(year, month, day)`.
fn epoch_ms_to_ymd(ms: u64) -> (i64, u32, u32) {
    let days = (ms / 86_400_000) as i64;
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };
    (year, m as u32, d as u32)
}

/// Sorts friend requests newest-first by receipt timestamp (`since_ms`), putting missing dates last.
pub fn sort_friend_requests(entries: &mut [FriendRequestEntry]) {
    entries.sort_by(|a, b| match (a.since_ms, b.since_ms) {
        (Some(ta), Some(tb)) => tb.cmp(&ta).then_with(|| a.user_id.cmp(&b.user_id)),
        (Some(_), None) => std::cmp::Ordering::Less,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (None, None) => a.user_id.cmp(&b.user_id),
    });
}

/// Formats a friend request subtitle honoring `showDates`.
pub fn format_friend_request_label(entry: &FriendRequestEntry, ctx: &PluginContext<'_>) -> String {
    if ctx.bool("showDates") {
        if let Some(ms) = entry.since_ms {
            let (year, month, day) = epoch_ms_to_ymd(ms);
            return format!("{} - {year:04}-{month:02}-{day:02}", entry.username);
        }
    }
    entry.username.clone()
}

struct SortFriendRequestsPlugin;

impl NativePlugin for SortFriendRequestsPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &SORT_FRIEND_REQUESTS_SPEC
    }

    fn dynamic_css(&self, ctx: &PluginContext<'_>) -> Option<String> {
        if !ctx.bool("showDates") {
            return None;
        }
        Some(
            "/* Phencord: SortFriendRequests */\n\
             .vc-sort-friend-requests-date {\n\
               display: inline-flex;\n\
               align-items: center;\n\
               gap: 4px;\n\
               font-size: 12px;\n\
               opacity: 0.78;\n\
             }\n"
            .to_owned(),
        )
    }
}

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
    requires_restart: true,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps::DYNAMIC_THEME,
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

struct TypingIndicatorPlugin;

impl NativePlugin for TypingIndicatorPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &TYPING_INDICATOR_SPEC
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

struct TypingTweaksPlugin;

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

// ---------------------------------------------------------------------------
// 19. XSOverlay
// ---------------------------------------------------------------------------

static XSOVERLAY_SETTINGS: &[SettingDef] = &[
    SettingDef {
        key: "webSocketPort",
        label: "Web Socket Port",
        description: "Websocket port",
        kind: SettingKind::Number {
            default: 42070.0,
            min: 1024.0,
            max: 65535.0,
            step: 1.0,
            unit: "",
        },
        requires_restart: false,
    },
    SettingDef {
        key: "preferUDP",
        label: "Prefer UDP",
        description: "Enable if you use an older build of XSOverlay unable to connect through websockets. This setting is ignored on web.",
        kind: SettingKind::Bool { default: false },
        requires_restart: false,
    },
    SettingDef {
        key: "botNotifications",
        label: "Bot Notifications",
        description: "Allow bot notifications",
        kind: SettingKind::Bool { default: false },
        requires_restart: false,
    },
    SettingDef {
        key: "serverNotifications",
        label: "Server Notifications",
        description: "Allow server notifications",
        kind: SettingKind::Bool { default: true },
        requires_restart: false,
    },
    SettingDef {
        key: "dmNotifications",
        label: "DM Notifications",
        description: "Allow Direct Message notifications",
        kind: SettingKind::Bool { default: true },
        requires_restart: false,
    },
    SettingDef {
        key: "groupDmNotifications",
        label: "Group DM Notifications",
        description: "Allow Group DM notifications",
        kind: SettingKind::Bool { default: true },
        requires_restart: false,
    },
    SettingDef {
        key: "callNotifications",
        label: "Call Notifications",
        description: "Allow call notifications",
        kind: SettingKind::Bool { default: true },
        requires_restart: false,
    },
    SettingDef {
        key: "pingColor",
        label: "Ping Color",
        description: "User mention color",
        kind: SettingKind::String {
            default: "#7289da",
            placeholder: "#7289da",
        },
        requires_restart: false,
    },
    SettingDef {
        key: "channelPingColor",
        label: "Channel Ping Color",
        description: "Channel mention color",
        kind: SettingKind::String {
            default: "#8a2be2",
            placeholder: "#8a2be2",
        },
        requires_restart: false,
    },
    SettingDef {
        key: "soundPath",
        label: "Sound Path",
        description: "Notification sound (default/warning/error)",
        kind: SettingKind::String {
            default: "default",
            placeholder: "default",
        },
        requires_restart: false,
    },
    SettingDef {
        key: "timeout",
        label: "Timeout",
        description: "Notification duration (secs)",
        kind: SettingKind::Number {
            default: 3.0,
            min: 0.5,
            max: 60.0,
            step: 0.5,
            unit: "s",
        },
        requires_restart: false,
    },
    SettingDef {
        key: "lengthBasedTimeout",
        label: "Length Based Timeout",
        description: "Extend duration with message length",
        kind: SettingKind::Bool { default: true },
        requires_restart: false,
    },
    SettingDef {
        key: "opacity",
        label: "Opacity",
        description: "Notif opacity",
        kind: SettingKind::Number {
            default: 1.0,
            min: 0.0,
            max: 1.0,
            step: 0.1,
            unit: "",
        },
        requires_restart: false,
    },
    SettingDef {
        key: "volume",
        label: "Volume",
        description: "Volume",
        kind: SettingKind::Number {
            default: 0.2,
            min: 0.0,
            max: 1.0,
            step: 0.1,
            unit: "",
        },
        requires_restart: false,
    },
];

pub static XSOVERLAY_SPEC: PluginSpec = PluginSpec {
    id: "xsOverlay",
    name: "XSOverlay",
    description: "Forwards discord notifications to XSOverlay, for easy viewing in VR",
    authors: &["aerosstube"],
    tags: &["Notifications"],
    required: false,
    hidden: false,
    requires_restart: false,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps(HookCaps::INCOMING_MESSAGE.0 | HookCaps::NOTIFICATIONS.0),
    settings: XSOVERLAY_SETTINGS,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum XsOverlayEventKind {
    ServerMessage,
    DirectMessage,
    GroupDm,
    Call,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct XsOverlayInput {
    pub kind: XsOverlayEventKind,
    pub title: String,
    pub content: String,
    pub is_bot: bool,
    pub icon_base64: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum XsOverlayEndpoint {
    Udp { host: &'static str, port: u16 },
    WebSocket { url: String },
}

/// Official XSOverlay VR notification JSON wire payload (UDP port 42069 / WebSocket API).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct XsOverlayPayload {
    pub message_type: u8,
    pub index: u32,
    pub timeout: f32,
    pub height: f32,
    pub opacity: f32,
    pub volume: f32,
    pub audio_path: String,
    pub title: String,
    pub content: String,
    pub use_base64_icon: bool,
    pub icon: String,
    pub source_app: String,
}

fn normalized_hex(raw: &str, fallback: &str) -> String {
    if let Some(c) = parse_hex_color(raw) {
        format!("#{:02x}{:02x}{:02x}", c.r, c.g, c.b)
    } else {
        fallback.to_owned()
    }
}

/// Escapes `<` and `>` into HTML/TextMeshPro entities so untrusted user text cannot inject
/// rich-text tags (such as `<size=999>`, `<sprite=...>`, or `</color>`) into XSOverlay.
fn escape_tmp_markup(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            other => out.push(other),
        }
    }
    out
}

fn format_xsoverlay_mentions(content: &str, ping_hex: &str, channel_hex: &str) -> String {
    let escaped = escape_tmp_markup(content);
    let mut out = String::with_capacity(escaped.len() + 32);
    let bytes = escaped.as_bytes();
    let mut i = 0usize;

    while i < bytes.len() {
        if escaped[i..].starts_with("&lt;") {
            let after_lt = i + 4;
            if after_lt < bytes.len() && (bytes[after_lt] == b'@' || bytes[after_lt] == b'#') {
                let is_channel = bytes[after_lt] == b'#';
                let mut j = after_lt + 1;
                if !is_channel && j < bytes.len() && (bytes[j] == b'!' || bytes[j] == b'&') {
                    j += 1;
                }
                let digits_start = j;
                while j < bytes.len() && bytes[j].is_ascii_digit() {
                    j += 1;
                }
                if j > digits_start && escaped[j..].starts_with("&gt;") {
                    let end = j + 4;
                    let token = &escaped[i..end];
                    let color = if is_channel { channel_hex } else { ping_hex };
                    out.push_str("<color=");
                    out.push_str(color);
                    out.push('>');
                    out.push_str(token);
                    out.push_str("</color>");
                    i = end;
                    continue;
                }
            }
        }

        if escaped[i..].starts_with("@everyone") {
            out.push_str("<color=");
            out.push_str(ping_hex);
            out.push_str(">@everyone</color>");
            i += "@everyone".len();
            continue;
        }
        if escaped[i..].starts_with("@here") {
            out.push_str("<color=");
            out.push_str(ping_hex);
            out.push_str(">@here</color>");
            i += "@here".len();
            continue;
        }

        if let Some(ch) = escaped[i..].chars().next() {
            out.push(ch);
            i += ch.len_utf8();
        } else {
            break;
        }
    }

    out
}

fn calculate_xsoverlay_height(char_count: usize) -> f32 {
    if char_count <= 100 {
        110.0
    } else if char_count <= 200 {
        150.0
    } else if char_count <= 300 {
        200.0
    } else {
        250.0
    }
}

/// Builds an XSOverlay VR notification payload and transport endpoint honoring all 14 settings.
/// Returns `None` if the event is filtered out by notification category or bot filters.
pub fn build_xsoverlay_notification(
    input: &XsOverlayInput,
    ctx: &PluginContext<'_>,
) -> Option<(XsOverlayEndpoint, XsOverlayPayload)> {
    if input.is_bot && !ctx.bool("botNotifications") {
        return None;
    }
    let category_allowed = match input.kind {
        XsOverlayEventKind::ServerMessage => ctx.bool("serverNotifications"),
        XsOverlayEventKind::DirectMessage => ctx.bool("dmNotifications"),
        XsOverlayEventKind::GroupDm => ctx.bool("groupDmNotifications"),
        XsOverlayEventKind::Call => ctx.bool("callNotifications"),
    };
    if !category_allowed {
        return None;
    }

    let ping_hex = normalized_hex(ctx.str("pingColor"), "#7289da");
    let chan_hex = normalized_hex(ctx.str("channelPingColor"), "#8a2be2");
    let capped_title = escape_tmp_markup(&truncate_chars(
        input.title.trim(),
        MAX_XSOVERLAY_TITLE_CHARS,
    ));
    let mut raw_content = truncate_chars(&input.content, MAX_XSOVERLAY_CONTENT_CHARS);
    let formatted_content = format_xsoverlay_mentions(&raw_content, &ping_hex, &chan_hex);

    let base_timeout = ctx.f64("timeout").clamp(0.5, 60.0);
    let char_count = raw_content.chars().count();
    let timeout = if ctx.bool("lengthBasedTimeout") {
        (base_timeout + ((char_count as f64) * 0.05).min(10.0)) as f32
    } else {
        base_timeout as f32
    };

    let sound = ctx.str("soundPath").trim();
    let audio_path = if sound.is_empty() {
        "default".to_owned()
    } else {
        truncate_chars(sound, 128)
    };

    let (use_base64_icon, icon) = match input
        .icon_base64
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(b64) if b64.len() <= MAX_XSOVERLAY_PAYLOAD_BYTES / 2 => (true, b64.to_owned()),
        _ => (false, "default".to_owned()),
    };

    let mut payload = XsOverlayPayload {
        message_type: 1,
        index: 0,
        timeout,
        height: calculate_xsoverlay_height(char_count),
        opacity: ctx.f64("opacity").clamp(0.0, 1.0) as f32,
        volume: ctx.f64("volume").clamp(0.0, 1.0) as f32,
        audio_path,
        title: capped_title,
        content: formatted_content,
        use_base64_icon,
        icon,
        source_app: "Phencord".to_owned(),
    };

    // Guarantee wire JSON payload never exceeds `MAX_XSOVERLAY_PAYLOAD_BYTES` (4 KiB).
    if serde_json::to_string(&payload)
        .map(|s| s.len())
        .unwrap_or(usize::MAX)
        > MAX_XSOVERLAY_PAYLOAD_BYTES
    {
        payload.use_base64_icon = false;
        payload.icon = "default".to_owned();
    }
    while serde_json::to_string(&payload)
        .map(|s| s.len())
        .unwrap_or(usize::MAX)
        > MAX_XSOVERLAY_PAYLOAD_BYTES
    {
        let next_chars = raw_content.chars().count() / 2;
        if next_chars == 0 {
            payload.content.clear();
            break;
        }
        raw_content = truncate_chars(&raw_content, next_chars);
        payload.content = format_xsoverlay_mentions(&raw_content, &ping_hex, &chan_hex);
    }

    let endpoint = if ctx.bool("preferUDP") {
        XsOverlayEndpoint::Udp {
            host: "127.0.0.1",
            port: 42069,
        }
    } else {
        let port = ctx.f64("webSocketPort").clamp(1024.0, 65535.0).round() as u16;
        XsOverlayEndpoint::WebSocket {
            url: format!("ws://127.0.0.1:{port}/?client=Phencord"),
        }
    };

    Some((endpoint, payload))
}

/// Serializes an [`XsOverlayPayload`] to UTF-8 JSON bytes ready for UDP/WebSocket delivery,
/// rejecting payloads exceeding 4 KiB.
pub fn encode_xsoverlay_udp_json(payload: &XsOverlayPayload) -> Option<String> {
    let encoded = serde_json::to_string(payload).ok()?;
    if encoded.len() > MAX_XSOVERLAY_PAYLOAD_BYTES {
        return None;
    }
    Some(encoded)
}

#[cfg(not(test))]
struct XsOverlayUdpWorker {
    tx: std::sync::mpsc::SyncSender<(&'static str, u16, String)>,
    handle: Option<std::thread::JoinHandle<()>>,
}

#[cfg(not(test))]
static XSOVERLAY_UDP_WORKER: LazyLock<Mutex<Option<XsOverlayUdpWorker>>> =
    LazyLock::new(|| Mutex::new(None));

#[cfg(not(test))]
fn start_xsoverlay_udp_worker_if_needed() {
    let mut guard = XSOVERLAY_UDP_WORKER
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    if guard.is_some() {
        return;
    }
    let (tx, rx) = std::sync::mpsc::sync_channel::<(&'static str, u16, String)>(64);
    let handle = std::thread::Builder::new()
        .name("phencord-xsoverlay-udp".to_owned())
        .spawn(move || {
            let Ok(sock) = std::net::UdpSocket::bind("127.0.0.1:0") else {
                return;
            };
            let _ = sock.set_nonblocking(true);
            while let Ok((host, port, json)) = rx.recv() {
                let _ = sock.send_to(json.as_bytes(), (host, port));
            }
        })
        .ok();
    if handle.is_some() {
        *guard = Some(XsOverlayUdpWorker { tx, handle });
    }
}

#[cfg(not(test))]
fn stop_xsoverlay_udp_worker() {
    let worker = XSOVERLAY_UDP_WORKER
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take();
    if let Some(XsOverlayUdpWorker { tx, handle }) = worker {
        drop(tx);
        if let Some(h) = handle {
            let _ = h.join();
        }
    }
}

#[cfg(not(test))]
fn enqueue_xsoverlay_udp(host: &'static str, port: u16, payload: &XsOverlayPayload) {
    let Some(json) = encode_xsoverlay_udp_json(payload) else {
        return;
    };
    start_xsoverlay_udp_worker_if_needed();
    let guard = XSOVERLAY_UDP_WORKER
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    if let Some(worker) = guard.as_ref() {
        // Bounded non-blocking enqueue onto the dedicated UDP worker so Discord's message parser
        // thread never synchronously opens/binds a socket or performs network syscalls.
        let _ = worker.tx.try_send((host, port, json));
    }
}

#[derive(Default)]
struct XsOverlayGateState {
    recent_send_ms: VecDeque<u64>,
    seen_ids: HashSet<String>,
    seen_order: VecDeque<String>,
}

impl XsOverlayGateState {
    fn allow_and_record(&mut self, msg_id: Option<&str>, now_ms: u64) -> bool {
        if let Some(id) = msg_id.filter(|s| !s.is_empty()) {
            if self.seen_ids.contains(id) {
                return false;
            }
            if let Some(sf_ms) = crate::plugins::api::snowflake_timestamp_ms(id) {
                if now_ms.saturating_sub(sf_ms) > XSOVERLAY_HISTORY_MAX_AGE_MS {
                    return false;
                }
            }
        }
        while let Some(&front) = self.recent_send_ms.front() {
            if now_ms.saturating_sub(front) > XSOVERLAY_BURST_WINDOW_MS {
                self.recent_send_ms.pop_front();
            } else {
                break;
            }
        }
        if self.recent_send_ms.len() >= MAX_XSOVERLAY_BURST {
            return false;
        }
        self.recent_send_ms.push_back(now_ms);
        if let Some(id) = msg_id.filter(|s| !s.is_empty()) {
            while self.seen_ids.len() >= MAX_XSOVERLAY_SEEN_IDS {
                if let Some(oldest) = self.seen_order.pop_front() {
                    self.seen_ids.remove(&oldest);
                } else {
                    break;
                }
            }
            self.seen_order.push_back(id.to_owned());
            self.seen_ids.insert(id.to_owned());
        }
        true
    }

    fn clear(&mut self) {
        self.recent_send_ms.clear();
        self.seen_ids.clear();
        self.seen_order.clear();
    }
}

static XSOVERLAY_GATE: LazyLock<Mutex<XsOverlayGateState>> =
    LazyLock::new(|| Mutex::new(XsOverlayGateState::default()));

static XSOVERLAY_LAST_PAYLOAD: LazyLock<Mutex<Option<(XsOverlayEndpoint, XsOverlayPayload)>>> =
    LazyLock::new(|| Mutex::new(None));

fn current_unix_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis().min(u128::from(u64::MAX)) as u64)
        .unwrap_or(0)
}

/// Returns the most recently formatted XSOverlay notification payload, if any.
pub fn xsoverlay_last_payload() -> Option<(XsOverlayEndpoint, XsOverlayPayload)> {
    XSOVERLAY_LAST_PAYLOAD
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone()
}

struct XsOverlayPlugin;

impl NativePlugin for XsOverlayPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &XSOVERLAY_SPEC
    }

    fn on_disable(&self, _ctx: &PluginContext<'_>) {
        #[cfg(not(test))]
        stop_xsoverlay_udp_worker();
        *XSOVERLAY_LAST_PAYLOAD
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = None;
        XSOVERLAY_GATE
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
    }

    fn on_incoming_message(&self, msg: &mut Value, ctx: &PluginContext<'_>) -> bool {
        let content = msg
            .get("content")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim();
        if content.is_empty() {
            return false;
        }
        let author = msg.get("author");
        let is_self = msg
            .get("is_self")
            .and_then(Value::as_bool)
            .unwrap_or(false)
            || author
                .and_then(|a| a.get("is_self"))
                .and_then(Value::as_bool)
                .unwrap_or(false);
        if is_self {
            return false;
        }

        let msg_id = msg.get("id").and_then(Value::as_str);
        let allowed = XSOVERLAY_GATE
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .allow_and_record(msg_id, current_unix_ms());
        if !allowed {
            return false;
        }

        let is_bot = author
            .and_then(|a| a.get("bot"))
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let title = author
            .and_then(|a| {
                a.get("global_name")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .or_else(|| {
                        a.get("username")
                            .and_then(Value::as_str)
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                    })
            })
            .unwrap_or("Discord")
            .to_owned();

        let kind = match infer_dm_kind_from_message(msg) {
            DmChannelKind::GuildChannel => XsOverlayEventKind::ServerMessage,
            DmChannelKind::UserDm => XsOverlayEventKind::DirectMessage,
            DmChannelKind::GroupDm => XsOverlayEventKind::GroupDm,
        };

        let input = XsOverlayInput {
            kind,
            title,
            content: content.to_owned(),
            is_bot,
            icon_base64: None,
        };

        if let Some((endpoint, payload)) = build_xsoverlay_notification(&input, ctx) {
            #[cfg(not(test))]
            if let XsOverlayEndpoint::Udp { host, port } = &endpoint {
                enqueue_xsoverlay_udp(host, *port, &payload);
            }
            *XSOVERLAY_LAST_PAYLOAD
                .lock()
                .unwrap_or_else(PoisonError::into_inner) = Some((endpoint, payload));
        }

        false
    }
}

// ---------------------------------------------------------------------------
// Batch Registration
// ---------------------------------------------------------------------------

pub fn plugins() -> Vec<Box<dyn NativePlugin>> {
    vec![
        Box::new(BetterSessionsPlugin),
        Box::new(ConsoleJanitorPlugin),
        Box::new(CrashHandlerPlugin),
        Box::new(ImplicitRelationshipsPlugin),
        Box::new(KeepCurrentChannelPlugin),
        Box::new(MutedServersActivityBadgePlugin),
        Box::new(NewGuildSettingsPlugin),
        Box::new(NoDevtoolsWarningPlugin),
        Box::new(NoPendingCountPlugin),
        Box::new(NoSystemBadgePlugin),
        Box::new(NoTypingAnimationPlugin),
        Box::new(OnePingPerDmPlugin),
        Box::new(ReadAllNotificationsButtonPlugin),
        Box::new(RelationshipNotifierPlugin),
        Box::new(SilentTypingPlugin),
        Box::new(SortFriendRequestsPlugin),
        Box::new(TypingIndicatorPlugin),
        Box::new(TypingTweaksPlugin),
        Box::new(XsOverlayPlugin),
    ]
}

// ---------------------------------------------------------------------------
// Unit Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use phencord_common::PhencordConfig;
    use phencord_themes::ThemeEngine;

    static GLOBAL_TEST_LOCK: LazyLock<Mutex<()>> = LazyLock::new(|| Mutex::new(()));

    fn find_plugin(id: &str) -> Box<dyn NativePlugin> {
        plugins()
            .into_iter()
            .find(|p| p.spec().id == id)
            .expect("plugin should exist in notifications_state batch")
    }

    #[test]
    fn batch_contains_all_19_unique_plugins_disabled_by_default() {
        let list = plugins();
        assert_eq!(list.len(), 19);

        let mut ids = HashSet::new();
        for p in &list {
            let spec = p.spec();
            assert!(ids.insert(spec.id), "duplicate plugin id: {}", spec.id);
            assert!(
                !spec.default_enabled,
                "plugin {} must have default_enabled == false",
                spec.id
            );
            assert!(!spec.name.is_empty());
            assert!(!spec.description.is_empty());
            assert!(!spec.authors.is_empty());
            assert!(!spec.tags.is_empty());
        }

        let expected = [
            "betterSessions",
            "consoleJanitor",
            "crashHandler",
            "implicitRelationships",
            "keepCurrentChannel",
            "mutedServersActivityBadge",
            "newGuildSettings",
            "noDevtoolsWarning",
            "noPendingCount",
            "noSystemBadge.discordDesktop",
            "noTypingAnimation",
            "onePingPerDM",
            "readAllNotificationsButton",
            "relationshipNotifier",
            "silentTyping",
            "sortFriendRequests",
            "typingIndicator",
            "typingTweaks",
            "xsOverlay",
        ];
        for id in expected {
            assert!(ids.contains(id), "missing expected plugin id: {id}");
        }
    }

    #[test]
    fn silent_typing_honors_all_settings_and_locations() {
        let _theme_guard = crate::plugins::api::THEME_TEST_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let _guard = GLOBAL_TEST_LOCK
            .lock()
            .unwrap_or_else(PoisonError::into_inner);

        let plugin = find_plugin("silentTyping");
        let mut cfg = PhencordConfig::default();
        cfg.set_plugin_setting("silentTyping", "showIcon", json!(true));
        cfg.set_plugin_setting("silentTyping", "contextMenu", json!(false));
        cfg.set_plugin_setting("silentTyping", "isEnabled", json!(true));
        cfg.set_plugin_setting("silentTyping", "showTypingIn", json!("1001, 2002"));

        let ctx = PluginContext::new(plugin.spec(), &cfg);
        plugin.on_enable(&ctx);

        let pol = silent_typing_policy();
        assert!(pol.show_icon);
        assert!(!pol.context_menu);
        assert!(pol.is_enabled);
        assert!(plugin.dynamic_css(&ctx).is_some());

        // Normal channel/guild is suppressed.
        assert!(should_suppress_typing("9999", Some("5000")));
        // Excluded channel is NOT suppressed.
        assert!(!should_suppress_typing("1001", Some("5000")));
        // Excluded guild is NOT suppressed.
        assert!(!should_suppress_typing("9999", Some("2002")));

        // Legacy `disabledLocations` key also works.
        cfg.set_plugin_setting("silentTyping", "disabledLocations", json!("7777"));
        let ctx_legacy = PluginContext::new(plugin.spec(), &cfg);
        assert!(!should_suppress_typing_with_ctx("7777", None, &ctx_legacy));
        assert!(should_suppress_typing_with_ctx("8888", None, &ctx_legacy));
        plugin.on_settings_changed(&ctx_legacy);
        assert!(!should_suppress_typing("7777", None));

        // Toggling `isEnabled` off stops suppression everywhere.
        assert!(!silent_typing_toggle());
        assert!(!should_suppress_typing("9999", Some("5000")));

        // Disabling plugin clears suppression and CSS.
        plugin.on_disable(&ctx_legacy);
        assert!(!should_suppress_typing("9999", Some("5000")));
    }

    #[test]
    fn one_ping_per_dm_deduplicates_and_honors_mentions_and_channel_type() {
        let mut cfg = PhencordConfig::default();
        let ctx = PluginContext::new(&ONE_PING_PER_DM_SPEC, &cfg);
        let mut tracker = OnePingTracker::new();

        // First DM pings, second unread DM is suppressed, read resets limit.
        assert!(tracker.should_play_ping(
            "dm-1",
            DmChannelKind::UserDm,
            false,
            false,
            Some("m1"),
            &ctx
        ));
        assert!(!tracker.should_play_ping(
            "dm-1",
            DmChannelKind::UserDm,
            false,
            false,
            Some("m2"),
            &ctx
        ));
        assert_eq!(
            tracker.channel_state("dm-1").map(|s| s.suppressed_pings),
            Some(1)
        );
        tracker.mark_channel_read("dm-1");
        assert!(tracker.should_play_ping(
            "dm-1",
            DmChannelKind::UserDm,
            false,
            false,
            Some("m3"),
            &ctx
        ));

        // Guild channels are never suppressed.
        assert!(tracker.should_play_ping(
            "guild-ch",
            DmChannelKind::GuildChannel,
            false,
            false,
            None,
            &ctx
        ));
        assert!(tracker.should_play_ping(
            "guild-ch",
            DmChannelKind::GuildChannel,
            false,
            false,
            None,
            &ctx
        ));

        // `allowMentions` & `allowEveryone` overrides in group DMs.
        cfg.set_plugin_setting("onePingPerDM", "channelToAffect", json!("group_dm"));
        cfg.set_plugin_setting("onePingPerDM", "allowMentions", json!(true));
        cfg.set_plugin_setting("onePingPerDM", "allowEveryone", json!(true));
        let ctx2 = PluginContext::new(&ONE_PING_PER_DM_SPEC, &cfg);

        // User DM unaffected when channelToAffect == group_dm.
        assert!(tracker.should_play_ping(
            "dm-user-2",
            DmChannelKind::UserDm,
            false,
            false,
            None,
            &ctx2
        ));
        assert!(tracker.should_play_ping(
            "dm-user-2",
            DmChannelKind::UserDm,
            false,
            false,
            None,
            &ctx2
        ));

        // Group DM: first pings, second normal suppressed, @mention and @everyone allowed.
        assert!(tracker.should_play_ping(
            "gdm-1",
            DmChannelKind::GroupDm,
            false,
            false,
            None,
            &ctx2
        ));
        assert!(!tracker.should_play_ping(
            "gdm-1",
            DmChannelKind::GroupDm,
            false,
            false,
            None,
            &ctx2
        ));
        assert!(tracker.should_play_ping(
            "gdm-1",
            DmChannelKind::GroupDm,
            true,
            false,
            None,
            &ctx2
        ));
        assert!(tracker.should_play_ping(
            "gdm-1",
            DmChannelKind::GroupDm,
            false,
            true,
            None,
            &ctx2
        ));

        // Global incoming message hook & mark_read reset.
        let _guard = GLOBAL_TEST_LOCK
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let plugin = find_plugin("onePingPerDM");
        let mut msg = json!({
            "id": "m100",
            "channel_id": "global-dm-1",
            "channel_type": 3,
            "mentions": [],
            "mention_everyone": false
        });
        assert!(!plugin.on_incoming_message(&mut msg, &ctx2));
        one_ping_mark_read("global-dm-1");
        plugin.on_disable(&ctx2);
    }

    #[test]
    fn relationship_notifier_diffs_snapshots_and_honors_all_6_settings() {
        let mut prev = RelationshipSnapshot::default();
        prev.friends.insert("u1".into(), "Alice".into());
        prev.friends.insert("u2".into(), "Bob".into());
        prev.incoming_requests.insert("u3".into(), "Charlie".into());
        prev.incoming_requests.insert("u4".into(), "Dana".into());
        prev.guilds.insert("g1".into(), "Rust Guild".into());
        prev.groups.insert("gr1".into(), "Weekend Squad".into());

        // Roundtrip serialization check (store format).
        let decoded = RelationshipSnapshot::from_json(prev.to_json())
            .expect("snapshot JSON should roundtrip");
        assert_eq!(prev, decoded);

        let mut current = RelationshipSnapshot::default();
        // u1 removed, u2 stayed, u3 accepted as friend (NOT a cancel), u4 cancelled, g1/gr1 removed.
        current.friends.insert("u2".into(), "Bob".into());
        current.friends.insert("u3".into(), "Charlie".into());

        let mut cfg = PhencordConfig::default();
        cfg.set_plugin_setting("relationshipNotifier", "notices", json!(true));
        let ctx = PluginContext::new(&RELATIONSHIP_NOTIFIER_SPEC, &cfg);

        let events = diff_relationship_snapshots(&prev, &current, &HashSet::new(), false, &ctx);
        assert_eq!(events.len(), 4);
        assert!(events.iter().all(|e| e.show_notice));
        assert!(events
            .iter()
            .any(|e| e.kind == RelationshipRemovalKind::FriendRemoved && e.id == "u1"));
        assert!(events
            .iter()
            .any(|e| e.kind == RelationshipRemovalKind::FriendRequestCancelled && e.id == "u4"));
        assert!(events
            .iter()
            .any(|e| e.kind == RelationshipRemovalKind::ServerRemoved && e.id == "g1"));
        assert!(events
            .iter()
            .any(|e| e.kind == RelationshipRemovalKind::GroupRemoved && e.id == "gr1"));

        // Self-initiated manual removals are suppressed.
        let mut manual = HashSet::new();
        manual.insert("u1".to_owned());
        manual.insert("g1".to_owned());
        let events_manual = diff_relationship_snapshots(&prev, &current, &manual, false, &ctx);
        assert_eq!(events_manual.len(), 2);

        // Offline removals disabled suppresses offline diff completely.
        cfg.set_plugin_setting("relationshipNotifier", "offlineRemovals", json!(false));
        let ctx_no_offline = PluginContext::new(&RELATIONSHIP_NOTIFIER_SPEC, &cfg);
        assert!(
            diff_relationship_snapshots(&prev, &current, &HashSet::new(), true, &ctx_no_offline)
                .is_empty()
        );

        // Category toggles filter selectively.
        cfg.set_plugin_setting("relationshipNotifier", "friends", json!(false));
        cfg.set_plugin_setting("relationshipNotifier", "servers", json!(false));
        let ctx_filtered = PluginContext::new(&RELATIONSHIP_NOTIFIER_SPEC, &cfg);
        let events_filtered =
            diff_relationship_snapshots(&prev, &current, &HashSet::new(), false, &ctx_filtered);
        assert_eq!(events_filtered.len(), 2);
        assert!(events_filtered.iter().all(|e| matches!(
            e.kind,
            RelationshipRemovalKind::FriendRequestCancelled | RelationshipRemovalKind::GroupRemoved
        )));

        // Stateful sync + manual removal + queued notices.
        let _guard = GLOBAL_TEST_LOCK
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let plugin = find_plugin("relationshipNotifier");
        let ctx_state = PluginContext::new(plugin.spec(), &cfg);
        plugin.on_enable(&ctx_state);
        let _ = relationship_notifier_sync_snapshot(prev.clone(), false, &ctx_state);
        relationship_notifier_mark_manual_removal("g1");
        let synced = relationship_notifier_sync_snapshot(current, false, &ctx_state);
        assert_eq!(synced.len(), 2);
        let notices = relationship_notifier_take_notices();
        assert_eq!(notices.len(), 2);
        plugin.on_disable(&ctx_state);
    }

    #[test]
    fn xsoverlay_builds_udp_and_ws_json_payloads_honoring_all_14_settings() {
        let mut cfg = PhencordConfig::default();
        cfg.set_plugin_setting("xsOverlay", "preferUDP", json!(true));
        cfg.set_plugin_setting("xsOverlay", "pingColor", json!("#ff00aa"));
        cfg.set_plugin_setting("xsOverlay", "channelPingColor", json!("#00ccff"));
        cfg.set_plugin_setting("xsOverlay", "soundPath", json!("warning"));
        cfg.set_plugin_setting("xsOverlay", "timeout", json!(4.0));
        cfg.set_plugin_setting("xsOverlay", "lengthBasedTimeout", json!(true));
        cfg.set_plugin_setting("xsOverlay", "opacity", json!(0.8));
        cfg.set_plugin_setting("xsOverlay", "volume", json!(0.5));
        let ctx = PluginContext::new(&XSOVERLAY_SPEC, &cfg);

        // Bots filtered by default (`botNotifications: false`).
        let bot_input = XsOverlayInput {
            kind: XsOverlayEventKind::ServerMessage,
            title: "Bot".into(),
            content: "hello".into(),
            is_bot: true,
            icon_base64: None,
        };
        assert!(build_xsoverlay_notification(&bot_input, &ctx).is_none());

        // Real server message builds UDP endpoint and formats mentions + JSON cleanly.
        let input = XsOverlayInput {
            kind: XsOverlayEventKind::ServerMessage,
            title: "Alice (#general)".into(),
            content: "Hey <@123456> check <#789012> and @here".into(),
            is_bot: false,
            icon_base64: Some("iVBORw0KGgo=".into()),
        };
        let (endpoint, payload) =
            build_xsoverlay_notification(&input, &ctx).expect("notification should be built");
        assert_eq!(
            endpoint,
            XsOverlayEndpoint::Udp {
                host: "127.0.0.1",
                port: 42069
            }
        );
        assert_eq!(payload.message_type, 1);
        assert_eq!(payload.audio_path, "warning");
        assert_eq!(payload.source_app, "Phencord");
        assert!(payload.use_base64_icon);
        assert_eq!(payload.icon, "iVBORw0KGgo=");
        assert!((payload.opacity - 0.8).abs() < 1e-5);
        assert!((payload.volume - 0.5).abs() < 1e-5);
        assert!(payload.timeout > 4.0);
        assert!(payload.content.contains("<color=#ff00aa>&lt;@123456&gt;</color>"));
        assert!(payload.content.contains("<color=#00ccff>&lt;#789012&gt;</color>"));
        assert!(payload.content.contains("<color=#ff00aa>@here</color>"));

        // TextMeshPro tag injection is escaped in both title and content.
        let tmp_inject = XsOverlayInput {
            kind: XsOverlayEventKind::DirectMessage,
            title: "<b>Mallory</b>".into(),
            content: "<size=999>boom</size>".into(),
            is_bot: false,
            icon_base64: None,
        };
        let (_, tmp_payload) =
            build_xsoverlay_notification(&tmp_inject, &ctx).expect("escaped notification");
        assert_eq!(tmp_payload.title, "&lt;b&gt;Mallory&lt;/b&gt;");
        assert_eq!(tmp_payload.content, "&lt;size=999&gt;boom&lt;/size&gt;");

        let wire = encode_xsoverlay_udp_json(&payload).expect("valid JSON");
        let parsed: Value = serde_json::from_str(&wire).expect("parseable JSON");
        assert_eq!(parsed["messageType"], json!(1));
        assert_eq!(parsed["sourceApp"], json!("Phencord"));
        assert_eq!(parsed["useBase64Icon"], json!(true));

        // WebSocket mode honors custom port and category toggles.
        cfg.set_plugin_setting("xsOverlay", "preferUDP", json!(false));
        cfg.set_plugin_setting("xsOverlay", "webSocketPort", json!(42123));
        cfg.set_plugin_setting("xsOverlay", "callNotifications", json!(false));
        let ctx_ws = PluginContext::new(&XSOVERLAY_SPEC, &cfg);

        let call_in = XsOverlayInput {
            kind: XsOverlayEventKind::Call,
            title: "Incoming Call".into(),
            content: "Ringing...".into(),
            is_bot: false,
            icon_base64: None,
        };
        assert!(build_xsoverlay_notification(&call_in, &ctx_ws).is_none());

        let dm_in = XsOverlayInput {
            kind: XsOverlayEventKind::DirectMessage,
            title: "Bob".into(),
            content: "hi".into(),
            is_bot: false,
            icon_base64: None,
        };
        let (ws_ep, _) = build_xsoverlay_notification(&dm_in, &ctx_ws).expect("DM allowed");
        assert_eq!(
            ws_ep,
            XsOverlayEndpoint::WebSocket {
                url: "ws://127.0.0.1:42123/?client=Phencord".to_owned()
            }
        );

        // Incoming message hook populates `xsoverlay_last_payload` and handles `global_name: null`.
        let _guard = GLOBAL_TEST_LOCK
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let plugin = find_plugin("xsOverlay");
        let mut incoming = json!({
            "channel_id": "dm-99",
            "content": "VR ping!",
            "author": { "global_name": null, "username": "Alice", "bot": false }
        });
        assert!(!plugin.on_incoming_message(&mut incoming, &ctx_ws));
        let (_, last) = xsoverlay_last_payload().expect("last payload cached");
        assert_eq!(last.title, "Alice");
        assert_eq!(last.content, "VR ping!");
        plugin.on_disable(&ctx_ws);
        assert!(xsoverlay_last_payload().is_none());
    }

    #[test]
    fn no_typing_animation_injects_css_disabling_bounce_animation() {
        let _theme_guard = crate::plugins::api::THEME_TEST_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let _guard = GLOBAL_TEST_LOCK
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        ThemeEngine::global().clear_plugin_overrides();

        let plugin = find_plugin("noTypingAnimation");
        assert!(plugin.spec().capabilities.contains(HookCaps::DYNAMIC_THEME));

        let cfg = PhencordConfig::default();
        let ctx = PluginContext::new(plugin.spec(), &cfg);
        let css = plugin
            .dynamic_css(&ctx)
            .expect("noTypingAnimation must emit CSS");
        assert!(css.contains("typingDots"));
        assert!(css.contains("animation: none !important"));

        plugin.on_enable(&ctx);
        assert!(is_typing_animation_disabled());
        assert_eq!(ThemeEngine::global().plugin_override_count(), 1);

        plugin.on_disable(&ctx);
        assert!(!is_typing_animation_disabled());
        assert_eq!(ThemeEngine::global().plugin_override_count(), 0);
    }

    #[test]
    fn no_pending_count_filters_badges_and_emits_css_per_setting() {
        let mut cfg = PhencordConfig::default();
        let raw = PendingCounts {
            friend_requests: 5,
            message_requests: 3,
            premium_offers: 2,
        };

        // Defaults hide all 3 counts.
        let ctx_all = PluginContext::new(&NO_PENDING_COUNT_SPEC, &cfg);
        let filtered_all = no_pending_count_filter(raw, &ctx_all);
        assert_eq!(filtered_all.total(), 0);

        // Selectively show message requests while keeping friend + nitro hidden.
        cfg.set_plugin_setting("noPendingCount", "hideMessageRequestsCount", json!(false));
        let ctx_partial = PluginContext::new(&NO_PENDING_COUNT_SPEC, &cfg);
        let filtered_partial = no_pending_count_filter(raw, &ctx_partial);
        assert_eq!(filtered_partial.friend_requests, 0);
        assert_eq!(filtered_partial.message_requests, 3);
        assert_eq!(filtered_partial.premium_offers, 0);
        assert_eq!(filtered_partial.total(), 3);

        let plugin = find_plugin("noPendingCount");
        let css = plugin.dynamic_css(&ctx_partial).expect("CSS expected");
        assert!(css.contains("friends"));
        assert!(!css.contains("message-requests"));
        assert!(css.contains("nitro"));
    }

    #[test]
    fn console_janitor_filters_spotify_spam_and_respects_whitelist_and_levels() {
        let mut cfg = PhencordConfig::default();
        cfg.set_plugin_setting("consoleJanitor", "disableLoggers", json!(true));
        cfg.set_plugin_setting("consoleJanitor", "disableSpotifyLogger", json!(true));
        cfg.set_plugin_setting(
            "consoleJanitor",
            "whitelistedLoggers",
            json!("GatewaySocket; Routing/Utils"),
        );
        cfg.set_plugin_setting(
            "consoleJanitor",
            "allowLevel",
            json!({
                "error": true,
                "warn": false,
                "trace": false,
                "log": false,
                "info": false,
                "debug": false
            }),
        );
        let ctx = PluginContext::new(&CONSOLE_JANITOR_SPEC, &cfg);

        // Spotify logger blocked even at Error level.
        assert!(!console_janitor_should_allow(
            "Spotify",
            ConsoleLevel::Error,
            "access_token=secret",
            &ctx
        ));
        // Whitelisted logger allowed at Info level.
        assert!(console_janitor_should_allow(
            "GatewaySocket",
            ConsoleLevel::Info,
            "heartbeat ack",
            &ctx
        ));
        // Non-whitelisted logger blocked at Warn, allowed at Error.
        assert!(!console_janitor_should_allow(
            "VoiceEngine",
            ConsoleLevel::Warn,
            "minor jitter",
            &ctx
        ));
        assert!(console_janitor_should_allow(
            "VoiceEngine",
            ConsoleLevel::Error,
            "fatal codec error",
            &ctx
        ));
        // Known noisy React/locale spam always filtered.
        assert!(!console_janitor_should_allow(
            "GatewaySocket",
            ConsoleLevel::Error,
            "Could not find locale xx-YY",
            &ctx
        ));
        assert!(!console_janitor_should_allow(
            "VoiceEngine",
            ConsoleLevel::Trace,
            "trace msg",
            &ctx
        ));
        assert!(!console_janitor_should_allow(
            "VoiceEngine",
            ConsoleLevel::Log,
            "log msg",
            &ctx
        ));
        assert!(!console_janitor_should_allow(
            "VoiceEngine",
            ConsoleLevel::Debug,
            "debug msg",
            &ctx
        ));

        // Global lifecycle check + suppressed counter.
        let _guard = GLOBAL_TEST_LOCK
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let plugin = find_plugin("consoleJanitor");
        let before = console_janitor_suppressed_count();
        plugin.on_enable(&ctx);
        assert!(!should_allow_console_log(
            "Spotify",
            ConsoleLevel::Info,
            "token leak"
        ));
        assert!(console_janitor_suppressed_count() > before);
        plugin.on_disable(&ctx);
        assert!(should_allow_console_log(
            "Spotify",
            ConsoleLevel::Info,
            "disabled passes through"
        ));
    }

    #[test]
    fn typing_indicator_and_typing_tweaks_and_new_guild_settings_work() {
        // TypingIndicator filters & CSS
        let mut cfg = PhencordConfig::default();
        cfg.set_plugin_setting("typingIndicator", "includeCurrentChannel", json!(false));
        cfg.set_plugin_setting("typingIndicator", "includeBlockedUsers", json!(false));
        cfg.set_plugin_setting("typingIndicator", "indicatorMode", json!("2"));
        let ti_ctx = PluginContext::new(&TYPING_INDICATOR_SPEC, &cfg);

        let typers = vec![
            TypingUserInfo {
                user_id: "1".into(),
                display_name: "Alice".into(),
                avatar_url: Some("https://cdn.discordapp.com/a.png".into()),
                role_color: Some("#5865f2".into()),
                is_blocked: false,
                is_ignored: false,
            },
            TypingUserInfo {
                user_id: "2".into(),
                display_name: "BlockedUser".into(),
                avatar_url: None,
                role_color: None,
                is_blocked: true,
                is_ignored: false,
            },
        ];
        assert!(filter_channel_typers("ch1", Some("ch1"), false, &typers, &ti_ctx).is_empty());
        let visible = filter_channel_typers("ch2", Some("ch1"), false, &typers, &ti_ctx);
        assert_eq!(visible.len(), 1);
        assert_eq!(visible[0].display_name, "Alice");
        assert_eq!(typing_indicator_mode(&ti_ctx), TypingIndicatorMode::Avatars);

        // TypingTweaks formatting & style
        let tt_ctx = PluginContext::new(&TYPING_TWEAKS_SPEC, &cfg);
        let style = format_typing_user_style(&typers[0], &tt_ctx);
        assert_eq!(style.role_color_hex.as_deref(), Some("#5865f2"));
        assert!(style.avatar_url.is_some());

        let four_typers = vec![
            typers[0].clone(),
            TypingUserInfo {
                user_id: "2".into(),
                display_name: "Bob".into(),
                avatar_url: None,
                role_color: None,
                is_blocked: false,
                is_ignored: false,
            },
            TypingUserInfo {
                user_id: "3".into(),
                display_name: "Charlie".into(),
                avatar_url: None,
                role_color: None,
                is_blocked: false,
                is_ignored: false,
            },
            TypingUserInfo {
                user_id: "4".into(),
                display_name: "Dana".into(),
                avatar_url: None,
                role_color: None,
                is_blocked: false,
                is_ignored: false,
            },
        ];
        assert_eq!(
            format_typing_users(&four_typers, &tt_ctx),
            "Alice, Bob, and 2 others are typing..."
        );

        // NewGuildSettings payload
        cfg.set_plugin_setting("newGuildSettings", "messages", json!("1"));
        let ngs_ctx = PluginContext::new(&NEW_GUILD_SETTINGS_SPEC, &cfg);
        let payload = build_new_guild_settings_payload(&ngs_ctx);
        assert_eq!(payload["muted"], json!(true));
        assert_eq!(payload["message_notifications"], json!(1));
        assert_eq!(payload["suppress_everyone"], json!(true));
        assert_eq!(payload["flags"], json!(16384));
    }

    #[test]
    fn remaining_state_hygiene_and_utility_plugins_behave_correctly() {
        let _theme_guard = crate::plugins::api::THEME_TEST_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let _guard = GLOBAL_TEST_LOCK
            .lock()
            .unwrap_or_else(PoisonError::into_inner);

        // CrashHandler recovery & crash-loop protection
        let mut cfg = PhencordConfig::default();
        cfg.set_plugin_setting("crashHandler", "attemptToNavigateToHome", json!(true));
        let ch_plugin = find_plugin("crashHandler");
        let ch_ctx = PluginContext::new(ch_plugin.spec(), &cfg);
        ch_plugin.on_enable(&ch_ctx);
        assert_eq!(
            crash_handler_handle_crash("TypeError: boom", 1_000, &ch_ctx),
            CrashRecoveryAction::Recover {
                clear_modals: true,
                navigate_home: true,
            }
        );
        assert_eq!(
            crash_handler_handle_crash("TypeError: boom 2", 2_000, &ch_ctx),
            CrashRecoveryAction::Recover {
                clear_modals: true,
                navigate_home: true,
            }
        );
        assert_eq!(
            crash_handler_handle_crash("TypeError: boom 3", 3_000, &ch_ctx),
            CrashRecoveryAction::AbortCrashLoop { recent_crashes: 3 }
        );
        assert!(crash_handler_last_incident().is_some());
        assert!(crash_handler_total_recovered() >= 2);
        ch_plugin.on_disable(&ch_ctx);

        // BetterSessions custom names & new-session detection
        let bs_plugin = find_plugin("betterSessions");
        cfg.set_plugin_setting("betterSessions", "backgroundCheck", json!(true));
        cfg.set_plugin_setting("betterSessions", "checkInterval", json!(15));
        let bs_ctx = PluginContext::new(bs_plugin.spec(), &cfg);
        bs_plugin.on_enable(&bs_ctx);
        assert_eq!(better_sessions_policy().check_interval_ms(), 15 * 60_000);
        better_sessions_set_name("hash-1", "Work MacBook", Some(&bs_ctx));
        assert_eq!(
            better_sessions_display_name("hash-1", "macOS"),
            "Work MacBook"
        );
        let s1 = SessionSnapshot {
            id_hash: "hash-1".into(),
            os: "macOS".into(),
            platform: "Discord Client".into(),
            location: "Berlin".into(),
            last_active_ms: 100,
        };
        let s2 = SessionSnapshot {
            id_hash: "hash-2".into(),
            os: "iOS".into(),
            platform: "Discord Mobile".into(),
            location: "Munich".into(),
            last_active_ms: 200,
        };
        assert!(better_sessions_reconcile(std::slice::from_ref(&s1), &bs_ctx).is_empty());
        let newly_detected = better_sessions_reconcile(&[s1, s2.clone()], &bs_ctx);
        assert_eq!(newly_detected, vec![s2]);
        bs_plugin.on_disable(&bs_ctx);

        // KeepCurrentChannel record & restore
        keep_current_channel_record(Some("acct-1"), Some("g-10"), "ch-42", 5_000, None);
        let restored = keep_current_channel_restore(Some("acct-1")).expect("saved channel");
        assert_eq!(restored.guild_id.as_deref(), Some("g-10"));
        assert_eq!(restored.channel_id, "ch-42");

        // ImplicitRelationships filtering & affinity sorting
        let ir_plugin = find_plugin("implicitRelationships");
        let ir_ctx = PluginContext::new(ir_plugin.spec(), &cfg);
        ir_plugin.on_enable(&ir_ctx);
        assert!(implicit_relationships_sort_by_affinity());
        let ir_entries = vec![
            ImplicitRelationshipEntry {
                user_id: "1".into(),
                username: "Zed".into(),
                affinity: 0.9,
                mutual_guilds: 2,
                is_explicit_friend: false,
            },
            ImplicitRelationshipEntry {
                user_id: "2".into(),
                username: "Amy".into(),
                affinity: 0.2,
                mutual_guilds: 1,
                is_explicit_friend: false,
            },
            ImplicitRelationshipEntry {
                user_id: "3".into(),
                username: "Bestie".into(),
                affinity: 1.0,
                mutual_guilds: 5,
                is_explicit_friend: true,
            },
        ];
        let sorted_ir = implicit_relationships_filter_and_sort(&ir_entries, &ir_ctx);
        assert_eq!(sorted_ir.len(), 2);
        assert_eq!(sorted_ir[0].username, "Zed");

        // NewGuildSettings lifecycle
        let ngs_plugin = find_plugin("newGuildSettings");
        let ngs_ctx = PluginContext::new(ngs_plugin.spec(), &cfg);
        ngs_plugin.on_enable(&ngs_ctx);
        assert!(new_guild_settings_active());
        ngs_plugin.on_disable(&ngs_ctx);
        assert!(!new_guild_settings_active());

        // MutedServersActivityBadge, NoDevtoolsWarning, NoSystemBadge
        let ms_plugin = find_plugin("mutedServersActivityBadge");
        let ms_ctx = PluginContext::new(ms_plugin.spec(), &cfg);
        assert!(!should_show_guild_activity_badge(true, true));
        ms_plugin.on_enable(&ms_ctx);
        assert!(should_show_guild_activity_badge(true, true));
        ms_plugin.on_disable(&ms_ctx);

        let nd_plugin = find_plugin("noDevtoolsWarning");
        let nd_ctx = PluginContext::new(nd_plugin.spec(), &cfg);
        nd_plugin.on_enable(&nd_ctx);
        assert!(should_suppress_devtools_banner("Hold Up! If someone told you to copy/paste something here"));
        assert!(should_preserve_auth_token_on_devtools());
        nd_plugin.on_disable(&nd_ctx);
        assert!(!no_devtools_warning_active());

        let sb_plugin = find_plugin("noSystemBadge.discordDesktop");
        let sb_ctx = PluginContext::new(sb_plugin.spec(), &cfg);
        assert_eq!(effective_system_badge_count(7), 7);
        sb_plugin.on_enable(&sb_ctx);
        assert_eq!(effective_system_badge_count(7), 0);
        sb_plugin.on_disable(&sb_ctx);

        // ReadAllNotificationsButton BULK_ACK payload
        let bulk = build_bulk_ack_payload(&[
            ("c1".into(), "m1".into()),
            ("c1".into(), "m2".into()),
            ("c2".into(), "m9".into()),
        ]);
        assert_eq!(bulk["type"], json!("BULK_ACK"));
        assert_eq!(bulk["channels"].as_array().map(Vec::len), Some(2));

        // SortFriendRequests ordering & UTC date formatting
        cfg.set_plugin_setting("sortFriendRequests", "showDates", json!(true));
        let sfr_ctx = PluginContext::new(&SORT_FRIEND_REQUESTS_SPEC, &cfg);
        let mut reqs = vec![
            FriendRequestEntry {
                user_id: "1".into(),
                username: "Older".into(),
                since_ms: Some(1_709_164_800_000), // 2024-02-29
            },
            FriendRequestEntry {
                user_id: "2".into(),
                username: "Newer".into(),
                since_ms: Some(1_710_460_800_000), // 2024-03-15
            },
            FriendRequestEntry {
                user_id: "3".into(),
                username: "NoDate".into(),
                since_ms: None,
            },
        ];
        sort_friend_requests(&mut reqs);
        assert_eq!(reqs[0].username, "Newer");
        assert_eq!(reqs[1].username, "Older");
        assert_eq!(reqs[2].username, "NoDate");
        assert_eq!(
            format_friend_request_label(&reqs[0], &sfr_ctx),
            "Newer - 2024-03-15"
        );
        assert_eq!(
            format_friend_request_label(&reqs[1], &sfr_ctx),
            "Older - 2024-02-29"
        );
    }

    #[test]
    fn read_all_dependency_and_bounded_caches_clear_on_disable() {
        let _theme_guard = crate::plugins::api::THEME_TEST_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let _guard = GLOBAL_TEST_LOCK
            .lock()
            .unwrap_or_else(PoisonError::into_inner);

        assert_eq!(
            READ_ALL_NOTIFICATIONS_BUTTON_SPEC.dependencies,
            &["_api/serverList"]
        );

        let cfg = PhencordConfig::default();
        let ctx = PluginContext::new(&ONE_PING_PER_DM_SPEC, &cfg);
        let mut tracker = OnePingTracker::new();
        for i in 0..(MAX_CACHE_ENTRIES + 32) {
            let cid = format!("dm_{i:05}");
            assert!(tracker.should_play_ping(
                &cid,
                DmChannelKind::UserDm,
                false,
                false,
                None,
                &ctx,
            ));
        }
        assert!(tracker.channels.len() <= MAX_CACHE_ENTRIES);
        assert_eq!(tracker.channels.len(), tracker.order.len());
        // Oldest channel was evicted once capacity exceeded MAX_CACHE_ENTRIES.
        assert!(tracker.channel_state("dm_00000").is_none());
        assert!(tracker
            .channel_state(&format!("dm_{:05}", MAX_CACHE_ENTRIES + 31))
            .is_some());

        // KeepCurrentChannel clears global cache on disable.
        keep_current_channel_record(Some("acct_cap"), Some("g1"), "ch1", 100, None);
        assert!(keep_current_channel_restore(Some("acct_cap")).is_some());
        let kcc = find_plugin("keepCurrentChannel");
        kcc.on_disable(&PluginContext::new(kcc.spec(), &cfg));
        assert!(keep_current_channel_restore(Some("acct_cap")).is_none());
    }
}
