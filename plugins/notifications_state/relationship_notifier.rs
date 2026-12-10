//! RelationshipNotifier runtime state, gateway observer, and plugin implementation.

use std::collections::HashSet;
use std::sync::{LazyLock, Mutex, PoisonError};

use serde_json::Value;

use crate::plugins::api::{NativePlugin, PluginContext, PluginSpec};

use super::helpers::{MAX_CACHE_ENTRIES, MAX_PERSISTED_ENTRIES};
use super::relationship_notifier_diff::{
    diff_relationship_snapshots, RelationshipRemovalEvent, RelationshipSnapshot,
    RELATIONSHIP_NOTIFIER_SPEC,
};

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

fn emit_removal_notifications(events: &[RelationshipRemovalEvent], ctx: &PluginContext<'_>) {
    if let [ev] = events {
        ctx.notify(&ev.title, &ev.body);
    } else if events.len() > 1 {
        let summary = format!(
            "{} relationship removals detected (including: {})",
            events.len(),
            events[0].body
        );
        ctx.notify("RelationshipNotifier", &summary);
    }
}

fn queue_pending_notices(st: &mut RelationshipNotifierState, events: &[RelationshipRemovalEvent]) {
    for ev in events {
        if ev.show_notice {
            if st.pending_notices.len() >= MAX_PERSISTED_ENTRIES {
                let excess = st.pending_notices.len() - MAX_PERSISTED_ENTRIES + 1;
                st.pending_notices.drain(0..excess);
            }
            st.pending_notices.push(ev.clone());
        }
    }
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
        queue_pending_notices(&mut st, &events);
        events
    };

    ctx.save_store(&current.to_json());
    emit_removal_notifications(&events, ctx);
    events
}

fn sync_gateway_ready_snapshot(mut current: RelationshipSnapshot, ctx: &PluginContext<'_>) {
    current.enforce_caps();
    let (events, to_persist) = {
        let mut st = RELATIONSHIP_NOTIFIER_STATE
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let events = match &st.snapshot {
            Some(prev) => {
                diff_relationship_snapshots(prev, &current, &st.manually_removed, true, ctx)
            }
            None => Vec::new(),
        };
        st.manually_removed.clear();
        let changed = st.snapshot.as_ref() != Some(&current);
        let json = changed.then(|| current.to_json());
        st.snapshot = Some(current);
        queue_pending_notices(&mut st, &events);
        (events, json)
    };
    if let Some(val) = to_persist {
        ctx.save_store_async(val);
    }
    emit_removal_notifications(&events, ctx);
}

fn apply_incremental_gateway_update(
    ctx: &PluginContext<'_>,
    mutate: impl FnOnce(&mut RelationshipSnapshot) -> bool,
) {
    let (events, to_persist) = {
        let mut st = RELATIONSHIP_NOTIFIER_STATE
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let Some(prev) = st.snapshot.as_ref() else {
            return;
        };
        let mut current = prev.clone();
        if !mutate(&mut current) {
            return;
        }
        current.enforce_caps();
        let events = diff_relationship_snapshots(prev, &current, &st.manually_removed, false, ctx);
        let changed = *prev != current;
        st.manually_removed.clear();
        let json = changed.then(|| current.to_json());
        st.snapshot = Some(current);
        queue_pending_notices(&mut st, &events);
        (events, json)
    };
    if let Some(val) = to_persist {
        ctx.save_store_async(val);
    }
    emit_removal_notifications(&events, ctx);
}

/// Drains queued top-of-screen removal notices (populated when `notices` is enabled).
pub fn relationship_notifier_take_notices() -> Vec<RelationshipRemovalEvent> {
    let mut st = RELATIONSHIP_NOTIFIER_STATE
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    std::mem::take(&mut st.pending_notices)
}

pub(super) struct RelationshipNotifierPlugin;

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

    fn on_gateway_event(&self, event: &str, data: &Value, ctx: &PluginContext<'_>) {
        fn id_str(v: Option<&Value>) -> Option<String> {
            let v = v?;
            v.as_str()
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty())
                .or_else(|| v.as_u64().map(|n| n.to_string()))
        }
        fn rel_name(rel: &Value, fallback_id: &str) -> String {
            rel.get("user")
                .and_then(|u| {
                    u.get("global_name")
                        .and_then(Value::as_str)
                        .filter(|s| !s.trim().is_empty())
                        .or_else(|| u.get("username").and_then(Value::as_str))
                })
                .or_else(|| rel.get("nickname").and_then(Value::as_str))
                .filter(|s| !s.trim().is_empty())
                .unwrap_or(fallback_id)
                .to_owned()
        }

        match event {
            "READY" => {
                let mut snap = RelationshipSnapshot::default();
                if let Some(rels) = data.get("relationships").and_then(Value::as_array) {
                    for rel in rels {
                        let Some(id) = id_str(rel.get("id")) else {
                            continue;
                        };
                        let name = rel_name(rel, &id);
                        match rel.get("type").and_then(Value::as_u64) {
                            Some(1) => {
                                snap.friends.insert(id, name);
                            }
                            Some(3) => {
                                snap.incoming_requests.insert(id, name);
                            }
                            Some(4) => {
                                snap.outgoing_requests.insert(id, name);
                            }
                            _ => {}
                        }
                    }
                }
                if let Some(guilds) = data.get("guilds").and_then(Value::as_array) {
                    for g in guilds {
                        let Some(id) = id_str(g.get("id")) else {
                            continue;
                        };
                        let name = g
                            .get("properties")
                            .and_then(|p| p.get("name"))
                            .and_then(Value::as_str)
                            .or_else(|| g.get("name").and_then(Value::as_str))
                            .filter(|s| !s.trim().is_empty())
                            .unwrap_or(&id)
                            .to_owned();
                        snap.guilds.insert(id, name);
                    }
                }
                if let Some(chs) = data.get("private_channels").and_then(Value::as_array) {
                    for ch in chs {
                        if ch.get("type").and_then(Value::as_u64) != Some(3) {
                            continue;
                        }
                        let Some(id) = id_str(ch.get("id")) else {
                            continue;
                        };
                        let name = ch
                            .get("name")
                            .and_then(Value::as_str)
                            .filter(|s| !s.trim().is_empty())
                            .unwrap_or("Group DM")
                            .to_owned();
                        snap.groups.insert(id, name);
                    }
                }
                sync_gateway_ready_snapshot(snap, ctx);
            }
            "RELATIONSHIP_ADD" => {
                let Some(id) = id_str(data.get("id")) else {
                    return;
                };
                let name = rel_name(data, &id);
                let kind = data.get("type").and_then(Value::as_u64);
                if !matches!(kind, Some(1 | 3 | 4)) {
                    return;
                }
                apply_incremental_gateway_update(ctx, |cur| {
                    cur.friends.remove(&id);
                    cur.incoming_requests.remove(&id);
                    cur.outgoing_requests.remove(&id);
                    match kind {
                        Some(1) => {
                            cur.friends.insert(id, name);
                        }
                        Some(3) => {
                            cur.incoming_requests.insert(id, name);
                        }
                        Some(4) => {
                            cur.outgoing_requests.insert(id, name);
                        }
                        _ => return false,
                    }
                    true
                });
            }
            "RELATIONSHIP_REMOVE" => {
                let Some(id) = id_str(data.get("id")) else {
                    return;
                };
                apply_incremental_gateway_update(ctx, |cur| {
                    cur.friends.remove(&id).is_some()
                        | cur.incoming_requests.remove(&id).is_some()
                        | cur.outgoing_requests.remove(&id).is_some()
                });
            }
            "GUILD_CREATE" => {
                let Some(id) = id_str(data.get("id")) else {
                    return;
                };
                let name = data
                    .get("properties")
                    .and_then(|p| p.get("name"))
                    .and_then(Value::as_str)
                    .or_else(|| data.get("name").and_then(Value::as_str))
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or(&id)
                    .to_owned();
                apply_incremental_gateway_update(ctx, |cur| {
                    if cur.guilds.get(&id).map(String::as_str) != Some(name.as_str()) {
                        cur.guilds.insert(id, name);
                        true
                    } else {
                        false
                    }
                });
            }
            "GUILD_DELETE" => {
                if data.get("unavailable").and_then(Value::as_bool) == Some(true) {
                    return;
                }
                let Some(id) = id_str(data.get("id")) else {
                    return;
                };
                apply_incremental_gateway_update(ctx, |cur| cur.guilds.remove(&id).is_some());
            }
            "CHANNEL_CREATE" if data.get("type").and_then(Value::as_u64) == Some(3) => {
                let Some(id) = id_str(data.get("id")) else {
                    return;
                };
                let name = data
                    .get("name")
                    .and_then(Value::as_str)
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or("Group DM")
                    .to_owned();
                apply_incremental_gateway_update(ctx, |cur| {
                    if cur.groups.get(&id).map(String::as_str) != Some(name.as_str()) {
                        cur.groups.insert(id, name);
                        true
                    } else {
                        false
                    }
                });
            }
            "CHANNEL_DELETE" if data.get("type").and_then(Value::as_u64) == Some(3) => {
                let Some(id) = id_str(data.get("id")) else {
                    return;
                };
                apply_incremental_gateway_update(ctx, |cur| cur.groups.remove(&id).is_some());
            }
            _ => {}
        }
    }
}
