//! BetterSessions plugin.

use std::collections::BTreeMap;
use std::sync::{LazyLock, PoisonError, RwLock};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::plugins::api::{
    HookCaps, NativePlugin, PluginContext, PluginSpec, SettingDef, SettingKind,
};

use super::helpers::{
    cap_btree_before_insert, cap_btree_len, truncate_chars, MAX_PERSISTED_ENTRIES,
};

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
    requires_restart: false,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps(
        HookCaps::GATEWAY.0
            | HookCaps::DYNAMIC_THEME.0
            | HookCaps::LOCAL_STORE.0
            | HookCaps::NOTIFICATIONS.0,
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

fn reconcile_inner(
    active_sessions: &[SessionSnapshot],
    ctx: &PluginContext<'_>,
    async_save: bool,
) -> Vec<SessionSnapshot> {
    let notify_new = ctx.bool("backgroundCheck");
    let (new_sessions, persisted_json) = {
        let mut st = BETTER_SESSIONS_STATE
            .write()
            .unwrap_or_else(PoisonError::into_inner);
        let had_baseline = !st.data.known_sessions.is_empty();
        let mut newly_seen = Vec::new();
        let mut changed = false;
        for sess in active_sessions {
            if sess.id_hash.is_empty() {
                continue;
            }
            let prev = st.data.known_sessions.get(&sess.id_hash);
            if had_baseline && prev.is_none() {
                newly_seen.push(sess.clone());
            }
            let metadata_changed = prev.is_none_or(|p| {
                p.os != sess.os || p.platform != sess.platform || p.location != sess.location
            });
            if metadata_changed {
                changed = true;
            }
            if prev.is_none() {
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
        let val = if changed {
            serde_json::to_value(&st.data).ok()
        } else {
            None
        };
        (newly_seen, val)
    };

    if let Some(val) = persisted_json {
        if async_save {
            ctx.save_store_async(val);
        } else {
            ctx.save_store(&val);
        }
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

/// Reconciles active sessions against previously known sessions, returning newly detected sessions
/// and emitting desktop notifications when `backgroundCheck` is enabled.
pub fn better_sessions_reconcile(
    active_sessions: &[SessionSnapshot],
    ctx: &PluginContext<'_>,
) -> Vec<SessionSnapshot> {
    reconcile_inner(active_sessions, ctx, false)
}

pub(super) struct BetterSessionsPlugin;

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

    fn on_gateway_event(&self, event: &str, data: &Value, ctx: &PluginContext<'_>) {
        let raw_sessions = match event {
            "READY" => data.get("sessions").and_then(Value::as_array),
            "SESSIONS_REPLACE" => data.as_array(),
            _ => None,
        };
        let Some(items) = raw_sessions else {
            return;
        };
        let now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);
        let mut snaps = Vec::with_capacity(items.len());
        for item in items {
            let id_hash = item
                .get("session_id")
                .or_else(|| item.get("id_hash"))
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned();
            if id_hash.is_empty() {
                continue;
            }
            let client_info = item.get("client_info");
            let os = client_info
                .and_then(|c| c.get("os"))
                .and_then(Value::as_str)
                .unwrap_or("unknown")
                .to_owned();
            let platform = client_info
                .and_then(|c| c.get("client"))
                .and_then(Value::as_str)
                .unwrap_or("desktop")
                .to_owned();
            let location = client_info
                .and_then(|c| c.get("location"))
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned();
            snaps.push(SessionSnapshot {
                id_hash,
                os,
                platform,
                location,
                last_active_ms: now_ms,
            });
        }
        if !snaps.is_empty() {
            let _ = reconcile_inner(&snaps, ctx, true);
        }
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
