//! Lazy bridge connecting `phencord-wasm-host` to `phencord-loader` with zero idle overhead.
//!
//! When `<phencord_home>/plugins/` contains zero `*.wasm` files (or zero enabled `*.wasm`
//! plugins), Wasmtime's Pulley64 `Engine` is never constructed and zero watchdog threads spawn.

mod dispatch;
mod host_impl;
mod host_ui;
mod registry;
mod settings_diff;
mod store;
pub(crate) mod voice_hooks;

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_fixes;
#[cfg(test)]
mod tests_store;

use std::collections::{BTreeSet, HashSet};
use std::fs;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, OnceLock, PoisonError, RwLock};

use phencord_common::health::{self, HookState};
use phencord_common::{PhencordConfig, PhencordPaths};
use phencord_sdk::types::{Grant, SettingDef};
use phencord_wasm_host::{GrantSet, PluginHealth, WasmPluginHost};

use host_impl::LoaderHostBackend;

#[cfg(test)]
use dispatch::{apply_modified_json, MAX_MODIFIED_PAYLOAD_BYTES};
pub(crate) use dispatch::{
    dispatch_edit_message, dispatch_gateway_event, dispatch_incoming_message,
    dispatch_outgoing_message,
};
use dispatch::dispatch_voice_event;
#[cfg(test)]
use registry::WASM_ACTIVE_GRANTS;
#[cfg(test)]
pub(crate) use registry::{grants_to_hook_caps, is_shadowed, shadowed_count};
pub(crate) use registry::{
    active_hook_caps, has_active_grant, is_plugin_active, is_shadow_forbidden,
    shadowed_ids_snapshot,
};
use registry::{publish_active_snapshot, set_shadowed_snapshot, WASM_SHADOWED_COUNT};

static BRIDGE: OnceLock<Mutex<WasmBridgeState>> = OnceLock::new();

pub(super) struct WasmBridgeState {
    pub(super) host: Option<WasmPluginHost>,
    backend: Option<Arc<LoaderHostBackend>>,
    config: Arc<RwLock<Arc<PhencordConfig>>>,
    last_rejected: usize,
    last_forbidden: usize,
}

impl WasmBridgeState {
    fn new() -> Self {
        Self {
            host: None,
            backend: None,
            config: Arc::new(RwLock::new(Arc::new(PhencordConfig::default()))),
            last_rejected: 0,
            last_forbidden: 0,
        }
    }

    fn swap_config(&self, cfg: &PhencordConfig) -> Arc<PhencordConfig> {
        let next = Arc::new(cfg.clone());
        match self.config.write() {
            Ok(mut guard) => std::mem::replace(&mut *guard, next),
            Err(poison) => {
                let mut guard = poison.into_inner();
                std::mem::replace(&mut *guard, next)
            }
        }
    }

    fn ensure_host(&mut self) -> (&mut WasmPluginHost, Arc<LoaderHostBackend>) {
        let backend = self
            .backend
            .get_or_insert_with(|| Arc::new(LoaderHostBackend::new(Arc::clone(&self.config))))
            .clone();
        let host = self
            .host
            .get_or_insert_with(|| WasmPluginHost::new(Arc::clone(&backend) as Arc<_>));
        (host, backend)
    }

    pub(super) fn publish_atomics(&self) {
        let mut active_set = HashSet::new();
        let grants = self.host.as_ref().map_or(GrantSet::EMPTY, |host| {
            let mut combined = host.active_grants();
            for m in host.discovered_manifests() {
                if is_shadow_forbidden(&m.id) {
                    continue;
                }
                let is_active = host.is_active(&m.id);
                let needs_restart = matches!(host.plugin_health(&m.id), PluginHealth::NeedsRestart);
                if is_active {
                    active_set.insert(crate::plugins::canonical_plugin_id(&m.id).to_owned());
                }
                // Preserve grants/caps while a plugin awaits lazy auto-restart after a transient trap.
                if is_active || needs_restart {
                    combined |= GrantSet::from_grants(&m.needs);
                }
            }
            combined
        });
        publish_active_snapshot(active_set, grants);
    }

    fn summary_and_health(&self) -> (usize, usize, usize, usize, bool, HookState, String) {
        let shadowed = WASM_SHADOWED_COUNT.load(Ordering::Acquire);
        let rejected = self.last_rejected + self.last_forbidden;
        let Some(host) = self.host.as_ref() else {
            let (state, detail) = if rejected > 0 {
                (HookState::Failed, format!("0 discovered, {rejected} rejected"))
            } else {
                (
                    HookState::Skipped,
                    "no .wasm plugins found (0 engine bytes)".to_owned(),
                )
            };
            return (0, shadowed, 0, rejected, false, state, detail);
        };
        let discovered = host
            .discovered_manifests()
            .into_iter()
            .filter(|m| !is_shadow_forbidden(&m.id))
            .count();
        let active = host
            .discovered_manifests()
            .into_iter()
            .filter(|m| !is_shadow_forbidden(&m.id) && host.is_active(&m.id))
            .count();
        let engine_up = host.has_engine();
        let (state, detail) = if discovered == 0 && rejected == 0 {
            (
                HookState::Skipped,
                "no .wasm plugins found (0 engine bytes)".to_owned(),
            )
        } else if rejected > 0 && active == 0 && discovered == 0 {
            (HookState::Failed, format!("0 discovered, {rejected} rejected"))
        } else {
            (
                HookState::Active,
                format!("{active}/{discovered} active, {rejected} rejected, engine={engine_up}"),
            )
        };
        (discovered, shadowed, active, rejected, engine_up, state, detail)
    }
}

pub(super) fn bridge_get() -> Option<&'static Mutex<WasmBridgeState>> {
    BRIDGE.get()
}

fn bridge_lock() -> &'static Mutex<WasmBridgeState> {
    BRIDGE.get_or_init(|| Mutex::new(WasmBridgeState::new()))
}

fn dir_has_wasm_file(dir: &std::path::Path) -> bool {
    let Ok(entries) = fs::read_dir(dir) else {
        return false;
    };
    entries
        .flatten()
        .any(|entry| entry.file_name().to_str().is_some_and(|n| n.ends_with(".wasm")))
}

/// Computes explicitly enabled non-forbidden plugin IDs. Never trusts `manifest.default_enabled`.
fn enabled_ids_for_host(host: &WasmPluginHost, cfg: &PhencordConfig) -> BTreeSet<String> {
    host.discovered_manifests()
        .into_iter()
        .filter(|manifest| !is_shadow_forbidden(&manifest.id))
        .filter(|manifest| cfg.plugins.get(&manifest.id).copied().unwrap_or(false))
        .map(|manifest| manifest.id.clone())
        .collect()
}

fn collect_shadowed_and_count_forbidden(host: &WasmPluginHost) -> (HashSet<String>, usize) {
    let mut shadowed = HashSet::new();
    let mut forbidden = 0usize;
    for manifest in host.discovered_manifests() {
        if is_shadow_forbidden(&manifest.id) {
            forbidden += 1;
            log::warn!(
                "wasm_plugins: rejecting forbidden shadow plugin id `{}`",
                manifest.id
            );
            continue;
        }
        shadowed.insert(crate::plugins::canonical_plugin_id(&manifest.id).to_owned());
    }
    (shadowed, forbidden)
}

/// Scans `paths.plugins_dir` before native boot without initializing Wasmtime or enabling plugins.
pub(crate) fn pre_scan_for_boot(paths: &PhencordPaths) {
    if !dir_has_wasm_file(&paths.plugins_dir) {
        health::set_subsystem(
            "wasm_plugins",
            HookState::Skipped,
            "no .wasm plugins found (0 engine bytes)",
        );
        return;
    }
    let mut st = bridge_lock()
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let (host, backend) = st.ensure_host();
    backend.set_paths(paths);
    match host.scan_dir(&paths.plugins_dir) {
        Ok(report) => {
            let (shadowed, forbidden) = collect_shadowed_and_count_forbidden(host);
            let discovered = shadowed.len();
            let rejected = report.rejected.len();
            let engine_up = host.has_engine();
            st.last_rejected = rejected;
            st.last_forbidden = forbidden;
            set_shadowed_snapshot(shadowed);
            let shadowed_count = WASM_SHADOWED_COUNT.load(Ordering::Acquire);
            log::info!(
                "wasm_plugins: pre-scan complete (discovered={discovered}, shadowed={shadowed_count}, active=0, rejected={}, engine_initialized={engine_up})",
                rejected + forbidden,
            );
        }
        Err(err) => {
            log::warn!("wasm_plugins: pre-scan failed: {err}");
            health::set_subsystem("wasm_plugins", HookState::Failed, err.to_string());
        }
    }
}

/// Scans `paths.plugins_dir`, updates shadow snapshots first, tears down shadowed native plugins
/// before enabling WASM counterparts, and refreshes `plugin_bus` capabilities on any change.
///
/// Returns `true` when `crate::plugins::apply_config(cfg)` was already invoked.
pub(crate) fn reload_from_disk(paths: &PhencordPaths, cfg: &PhencordConfig) -> bool {
    let has_files = dir_has_wasm_file(&paths.plugins_dir);
    if !has_files && BRIDGE.get().is_none() {
        health::set_subsystem(
            "wasm_plugins",
            HookState::Skipped,
            "no .wasm plugins found (0 engine bytes)",
        );
        log::info!(
            "wasm_plugins: reload complete (discovered=0, shadowed=0, active=0, rejected=0, engine_initialized=false)"
        );
        return false;
    }

    {
        let mut st = bridge_lock()
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if !has_files {
            st.host = None;
            st.last_rejected = 0;
            st.last_forbidden = 0;
            if let Some(backend) = st.backend.as_ref() {
                backend.set_paths(paths);
            }
            set_shadowed_snapshot(HashSet::new());
            st.publish_atomics();
        } else {
            let (host, backend) = st.ensure_host();
            backend.set_paths(paths);
            let report = match host.scan_dir(&paths.plugins_dir) {
                Ok(r) => r,
                Err(err) => {
                    log::warn!("wasm_plugins: scan failed: {err}");
                    st.publish_atomics();
                    drop(st);
                    health::set_subsystem("wasm_plugins", HookState::Failed, err.to_string());
                    return false;
                }
            };
            let (next_shadowed, forbidden) = collect_shadowed_and_count_forbidden(host);
            let rejected = report.rejected.len();
            let discovered = next_shadowed.len();
            if discovered == 0 && rejected == 0 {
                st.host = None;
            }
            st.last_rejected = rejected;
            st.last_forbidden = forbidden;
            set_shadowed_snapshot(next_shadowed);
            st.publish_atomics();
        }
    }

    // Reconciles shadowed native plugins, runs `sync_config(cfg)` once, and refreshes
    // `plugin_bus` caps (including FakeNitro's message caps) without a redundant second sync.
    crate::plugins::apply_config(cfg);
    true
}

/// Synchronizes enabled state, preloads KV stores off hot hooks, dispatches `on_setting_changed`,
/// updates atomics/health, and emits a summary log line without rescanning disk.
pub(crate) fn sync_config(cfg: &PhencordConfig) {
    let Some(lock) = BRIDGE.get() else {
        return;
    };
    let (discovered, shadowed, active, rejected, engine_up, health_state, health_detail) = {
        let mut st = lock.lock().unwrap_or_else(PoisonError::into_inner);
        let prev_cfg = st.swap_config(cfg);
        let backend = st.backend.clone();

        if let Some(host) = st.host.as_mut() {
            let enabled = enabled_ids_for_host(host, cfg);
            let was_active: BTreeSet<String> = host
                .discovered_manifests()
                .into_iter()
                .filter(|m| host.is_active(&m.id))
                .map(|m| m.id.clone())
                .collect();
            let store_ids: BTreeSet<String> = host
                .discovered_manifests()
                .into_iter()
                .filter(|m| enabled.contains(&m.id) && m.needs.contains(&Grant::LocalStore))
                .map(|m| m.id.clone())
                .collect();
            if let Some(ref b) = backend {
                b.preload_stores(&store_ids, &was_active);
            }

            host.sync_enabled(&enabled);

            // Dispatch live setting updates to plugins that stayed active across `sync_enabled`.
            let setting_defs: Vec<(String, Vec<SettingDef>)> = host
                .discovered_manifests()
                .into_iter()
                .filter(|m| was_active.contains(&m.id) && host.is_active(&m.id))
                .map(|m| (m.id.clone(), m.settings.clone()))
                .collect();
            for (id, defs) in setting_defs {
                let changes = settings_diff::diff_plugin_settings(&prev_cfg, cfg, &id, &defs);
                for (key, val) in changes {
                    host.dispatch_setting_changed(&id, &key, &val);
                }
            }
        }
        st.publish_atomics();
        st.summary_and_health()
    };

    health::set_subsystem("wasm_plugins", health_state, health_detail);
    log::info!(
        "wasm_plugins: sync complete (discovered={discovered}, shadowed={shadowed}, active={active}, rejected={rejected}, engine_initialized={engine_up})"
    );
}

/// Clears all WASM host state, shadow markers, atomics, and voice hooks between unit tests.
#[cfg(test)]
pub(crate) fn reset_for_tests() {
    if let Some(lock) = BRIDGE.get() {
        let mut st = lock.lock().unwrap_or_else(PoisonError::into_inner);
        st.host = None;
        st.backend = None;
        st.last_rejected = 0;
        st.last_forbidden = 0;
        st.swap_config(&PhencordConfig::default());
    }
    registry::reset_snapshots_for_tests();
    host_impl::reset_theme_notify_count_for_tests();
    voice_hooks::reset_for_tests();
}

#[cfg(test)]
pub(super) fn has_engine_for_tests() -> bool {
    BRIDGE
        .get()
        .map(|lock| {
            lock.lock()
                .unwrap_or_else(PoisonError::into_inner)
                .host
                .as_ref()
                .is_some_and(WasmPluginHost::has_engine)
        })
        .unwrap_or(false)
}
