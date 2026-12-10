//! Unified Native Plugin Registry & Strictly Lazy Lifecycle Manager.
//!
//! Every built-in native plugin lives in the top-level `plugins/` directory:
//! - `plugins/api.rs` — shared `NativePlugin` trait, `PluginSpec`, `SettingDef`, `HookCaps`, helpers
//! - `plugins/fakenitro/mod.rs` — native FakeNitro (emoji/sticker/GoLive/client themes)
//! - `plugins/core_api/mod.rs` — required core plugins & lazy `_api/*` dependency modules
//! - `plugins/message_pipeline/mod.rs` — message logging, filtering, formatting & embeds
//! - `plugins/chat_input/mod.rs` — chat composer, commands, attachments, reactions & shortcuts
//! - `plugins/network_urls/mod.rs` — URL sanitizers, embed fixers, translation & external tools
//! - `plugins/css_theming/mod.rs` — live CSS & `ManaTheme` `SemanticColors` customization plugins
//! - `plugins/ui_rendering_a/mod.rs` — UI/UX enhancements (A–M)
//! - `plugins/ui_rendering_b/mod.rs` — UI/UX enhancements (M–V)
//! - `plugins/voice_audio/mod.rs` — voice channels, call UX, audio & stream helpers
//! - `plugins/notifications_state/mod.rs` — notifications, state tracking, typing & telemetry hygiene
//! - `plugins/permissions_rpc_dev/mod.rs` — roles/permissions, rich presence, devtools & menus
//!
//! **Lazy loading guarantee:** disabled plugins NEVER invoke `on_enable()`, NEVER attach native
//! hooks, NEVER register CSS/theme tokens, and NEVER execute on message/UI hot paths.

#[path = "../../../plugins/api.rs"]
pub mod api;

#[path = "../../../plugins/fakenitro/mod.rs"]
pub mod fakenitro;

#[path = "../../../plugins/core_api/mod.rs"]
pub mod core_api;

#[path = "../../../plugins/message_pipeline/mod.rs"]
pub mod message_pipeline;

#[path = "../../../plugins/chat_input/mod.rs"]
pub mod chat_input;

#[path = "../../../plugins/network_urls/mod.rs"]
pub mod network_urls;

#[path = "../../../plugins/css_theming/mod.rs"]
pub mod css_theming;

#[path = "../../../plugins/ui_rendering_a/mod.rs"]
pub mod ui_rendering_a;

#[path = "../../../plugins/ui_rendering_b/mod.rs"]
pub mod ui_rendering_b;

#[path = "../../../plugins/voice_audio/mod.rs"]
pub mod voice_audio;

#[path = "../../../plugins/notifications_state/mod.rs"]
pub mod notifications_state;

#[path = "../../../plugins/permissions_rpc_dev/mod.rs"]
pub mod permissions_rpc_dev;

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, LazyLock, Mutex, PoisonError, RwLock};

use phencord_common::PhencordConfig;

use self::api::{HookCaps, NativePlugin, PluginContext, PluginSpec};

/// Returns `true` when the native `NoF1` plugin is currently enabled.
#[cfg_attr(not(any(target_os = "macos", target_os = "windows", test)), allow(dead_code))]
pub fn is_no_f1_active() -> bool {
    chat_input::is_no_f1_active()
}

/// Legacy slug aliases preserved so existing user `config.json` entries keep working seamlessly.
pub fn canonical_plugin_id(id: &str) -> &str {
    match id {
        "fakenitro" => "fakeNitro",
        "message-logger" => "messageLogger",
        "no-telemetry" => "_core/noTrack",
        "silent-typing" => "silentTyping",
        other => other,
    }
}

/// Returns legacy alias key (if any) for reading backwards-compatible `config.plugins` maps.
fn legacy_alias(canonical: &str) -> Option<&'static str> {
    match canonical {
        "fakeNitro" => Some("fakenitro"),
        "messageLogger" => Some("message-logger"),
        "_core/noTrack" => Some("no-telemetry"),
        "silentTyping" => Some("silent-typing"),
        _ => None,
    }
}

/// Built-in metadata for `FakeNitro` (its native hooks & config live in `plugins/fakenitro/mod.rs`).
pub const FAKENITRO_SPEC: PluginSpec = PluginSpec {
    id: "fakeNitro",
    name: "FakeNitro",
    description: "Allows you to send fake emojis/stickers, use nitro themes, and stream in nitro quality",
    authors: &[
        "Arjix", "D3SOX", "Ven", "fawn", "captain", "Nuckyz", "AutumnVN", "sadan",
    ],
    tags: &["Emotes", "Appearance", "Customisation", "Chat"],
    required: false,
    hidden: false,
    requires_restart: true,
    default_enabled: true,
    dependencies: &[],
    capabilities: HookCaps(
        HookCaps::OUTGOING_MESSAGE.0
            | HookCaps::EDIT_MESSAGE.0
            | HookCaps::INCOMING_MESSAGE.0
            | HookCaps::NITRO_CAPABILITIES.0,
    ),
    settings: &[],
};

struct Registry {
    plugins: Vec<Box<dyn NativePlugin>>,
    by_id: HashMap<&'static str, usize>,
}

impl Registry {
    fn build() -> Self {
        let mut plugins: Vec<Box<dyn NativePlugin>> = Vec::with_capacity(192);
        plugins.extend(core_api::plugins());
        plugins.extend(message_pipeline::plugins());
        plugins.extend(chat_input::plugins());
        plugins.extend(network_urls::plugins());
        plugins.extend(css_theming::plugins());
        plugins.extend(ui_rendering_a::plugins());
        plugins.extend(ui_rendering_b::plugins());
        plugins.extend(voice_audio::plugins());
        plugins.extend(notifications_state::plugins());
        plugins.extend(permissions_rpc_dev::plugins());

        let mut by_id = HashMap::with_capacity(plugins.len());
        for (idx, p) in plugins.iter().enumerate() {
            let id = p.spec().id;
            debug_assert!(
                !by_id.contains_key(id),
                "duplicate native plugin id registered: {id}"
            );
            by_id.insert(id, idx);
        }
        Self { plugins, by_id }
    }
}

static REGISTRY: LazyLock<Registry> = LazyLock::new(Registry::build);

struct ManagerState {
    boot_initialized: bool,
    boot_enabled: HashSet<&'static str>,
    active: HashSet<&'static str>,
    /// Active plugins sorted stably by registration index for deterministic dispatch.
    active_outgoing: Vec<usize>,
    active_edit: Vec<usize>,
    active_incoming: Vec<usize>,
    last_config: Arc<PhencordConfig>,
}

impl Default for ManagerState {
    fn default() -> Self {
        Self {
            boot_initialized: false,
            boot_enabled: HashSet::new(),
            active: HashSet::new(),
            active_outgoing: Vec::new(),
            active_edit: Vec::new(),
            active_incoming: Vec::new(),
            last_config: Arc::new(PhencordConfig::default()),
        }
    }
}

static STATE: LazyLock<RwLock<ManagerState>> = LazyLock::new(|| RwLock::new(ManagerState::default()));
static APPLY_LOCK: Mutex<()> = Mutex::new(());
static ACTIVE_CAPS_MASK: AtomicU32 = AtomicU32::new(0);

/// Returns all registered native plugin specifications (excluding `FakeNitro`, which is handled
/// alongside them via [`all_specs_including_fakenitro`]).
#[allow(dead_code)]
pub fn all_native_specs() -> Vec<&'static PluginSpec> {
    REGISTRY.plugins.iter().map(|p| p.spec()).collect()
}

/// Returns every built-in plugin specification including `FakeNitro`.
pub fn all_specs_including_fakenitro() -> Vec<&'static PluginSpec> {
    let mut out = Vec::with_capacity(REGISTRY.plugins.len() + 1);
    out.push(&FAKENITRO_SPEC);
    out.extend(REGISTRY.plugins.iter().map(|p| p.spec()));
    out
}

/// Looks up a registered native plugin spec by canonical or legacy ID.
pub fn find_spec(id: &str) -> Option<&'static PluginSpec> {
    let cid = canonical_plugin_id(id);
    if cid == FAKENITRO_SPEC.id {
        return Some(&FAKENITRO_SPEC);
    }
    let idx = *REGISTRY.by_id.get(cid)?;
    Some(REGISTRY.plugins[idx].spec())
}

/// Computes whether `spec` is enabled under `cfg`, honoring `required`, legacy aliases,
/// and `default_enabled`.
pub fn is_enabled(cfg: &PhencordConfig, spec: &PluginSpec) -> bool {
    if spec.required {
        return true;
    }
    if spec.id == FAKENITRO_SPEC.id {
        return cfg.fake_nitro.enabled;
    }
    if let Some(&v) = cfg.plugins.get(spec.id) {
        return v;
    }
    if let Some(alias) = legacy_alias(spec.id) {
        if let Some(&v) = cfg.plugins.get(alias) {
            return v;
        }
    }
    spec.default_enabled
}

/// Returns whether a plugin ID is currently active in RAM.
#[allow(dead_code)]
pub fn is_active(id: &str) -> bool {
    let cid = canonical_plugin_id(id);
    if cid == FAKENITRO_SPEC.id {
        return fakenitro::was_hooked_at_boot();
    }
    STATE
        .read()
        .map(|st| st.active.contains(cid))
        .unwrap_or(false)
}

/// Returns the number of currently active (enabled) native plugins (excluding FakeNitro).
#[allow(dead_code)]
pub fn active_count() -> usize {
    STATE.read().map(|st| st.active.len()).unwrap_or(0)
}

/// Fast lock-free check whether any currently active native plugin subscribes to `cap`.
#[inline]
pub fn has_active_cap(cap: HookCaps) -> bool {
    (ACTIVE_CAPS_MASK.load(Ordering::Acquire) & cap.0) != 0
}

/// Expands transitive `_api/*` (and non-restart dependency) closure starting from `seeds`.
fn expand_dependencies(seeds: HashSet<&'static str>) -> HashSet<&'static str> {
    let mut result = seeds;
    let mut stack: Vec<&'static str> = result.iter().copied().collect();

    while let Some(id) = stack.pop() {
        if let Some(&idx) = REGISTRY.by_id.get(id) {
            for &dep in REGISTRY.plugins[idx].spec().dependencies {
                if let Some(&dep_idx) = REGISTRY.by_id.get(dep) {
                    let dep_id = REGISTRY.plugins[dep_idx].spec().id;
                    if result.insert(dep_id) {
                        stack.push(dep_id);
                    }
                }
            }
        }
    }

    result
}

/// Resolves the desired active set including transitive `_api/*` dependencies.
fn compute_desired_active(cfg: &PhencordConfig) -> HashSet<&'static str> {
    let mut seeds: HashSet<&'static str> = HashSet::new();

    for p in &REGISTRY.plugins {
        let spec = p.spec();
        if is_enabled(cfg, spec) {
            seeds.insert(spec.id);
        }
    }

    // Lazily pull in dependencies of enabled plugins only (disabled plugins never pull deps).
    expand_dependencies(seeds)
}

fn collect_active_indices(active: &HashSet<&'static str>) -> (Vec<usize>, Vec<usize>, Vec<usize>, HookCaps) {
    let mut caps = HookCaps::NONE;
    let mut out_idx = Vec::new();
    let mut edit_idx = Vec::new();
    let mut in_idx = Vec::new();

    for (idx, p) in REGISTRY.plugins.iter().enumerate() {
        let spec = p.spec();
        if active.contains(spec.id) {
            caps = caps.union(spec.capabilities);
            if spec.capabilities.contains(HookCaps::OUTGOING_MESSAGE) {
                out_idx.push(idx);
            }
            if spec.capabilities.contains(HookCaps::EDIT_MESSAGE) {
                edit_idx.push(idx);
            }
            if spec.capabilities.contains(HookCaps::INCOMING_MESSAGE) {
                in_idx.push(idx);
            }
        }
    }

    (out_idx, edit_idx, in_idx, caps)
}

/// Boot-time lazy initialization: enables ONLY plugins enabled in `cfg` (plus required ones),
/// attaches ONLY the native hook capabilities requested by enabled plugins, and records the
/// boot snapshot so toggling `requires_restart` plugins triggers the amber restart banner.
pub fn init_at_boot(cfg: &PhencordConfig) {
    let _apply_guard = APPLY_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    init_at_boot_locked(cfg);
}

fn init_at_boot_locked(cfg: &PhencordConfig) {
    let desired = compute_desired_active(cfg);

    // Invoke `on_enable` BEFORE publishing enabled indices into `st.active_*` so no concurrent
    // dispatch can observe a half-initialized plugin.
    for p in &REGISTRY.plugins {
        let spec = p.spec();
        if desired.contains(spec.id) {
            let ctx = PluginContext::new(spec, cfg);
            p.on_enable(&ctx);
        }
    }

    let (out_idx, edit_idx, in_idx, caps) = collect_active_indices(&desired);
    {
        let mut st = STATE.write().unwrap_or_else(PoisonError::into_inner);
        st.boot_initialized = true;
        st.boot_enabled = desired.clone();
        st.active = desired.clone();
        st.active_outgoing = out_idx;
        st.active_edit = edit_idx;
        st.active_incoming = in_idx;
        st.last_config = Arc::new(cfg.clone());
    }
    ACTIVE_CAPS_MASK.store(caps.0, Ordering::Release);

    // Attach ONLY the native hooks required by enabled plugins (plus FakeNitro if enabled).
    let mut total_bus_caps = caps;
    if cfg.fake_nitro.enabled {
        total_bus_caps = total_bus_caps.union(
            HookCaps::OUTGOING_MESSAGE
                .union(HookCaps::EDIT_MESSAGE)
                .union(HookCaps::INCOMING_MESSAGE),
        );
    }
    #[cfg(not(test))]
    if !total_bus_caps.is_empty() {
        unsafe {
            crate::plugin_bus::ensure_caps(total_bus_caps);
        }
    }

    let total = REGISTRY.plugins.len() + 1;
    let enabled_total = desired.len() + usize::from(cfg.fake_nitro.enabled);
    log::info!(
        "plugins: lazy boot complete ({total} native plugins registered, {enabled_total} active, {} skipped with 0 hooks, caps={:#x})",
        total.saturating_sub(enabled_total),
        total_bus_caps.0
    );
}

/// Synchronizes live enabled/disabled transitions and settings changes when `config.json` updates.
/// Hot-reload plugins (`requires_restart == false`) activate/deactivate immediately and attach
/// hooks lazily on demand; restart-required plugins stay in their boot state until relaunch.
pub fn apply_config(cfg: &PhencordConfig) {
    let _apply_guard = APPLY_LOCK.lock().unwrap_or_else(PoisonError::into_inner);

    let (next_active, to_enable, to_disable, to_refresh) = {
        let mut st = STATE.write().unwrap_or_else(PoisonError::into_inner);

        if !st.boot_initialized {
            drop(st);
            init_at_boot_locked(cfg);
            return;
        }

        // Compute effective non-dependency roots first so `_api/*` dependencies stay strictly
        // synchronized with plugins that are actually active (respecting `requires_restart`).
        let mut effective_roots: HashSet<&'static str> = HashSet::new();
        for p in &REGISTRY.plugins {
            let spec = p.spec();
            if spec.id.starts_with("_api/") && !spec.required {
                continue;
            }
            let effective_on = if !spec.requires_restart {
                is_enabled(cfg, spec)
            } else {
                st.active.contains(spec.id)
            };
            if effective_on {
                effective_roots.insert(spec.id);
            }
        }
        let next_active = expand_dependencies(effective_roots);

        let mut to_enable: Vec<usize> = Vec::new();
        let mut to_disable: Vec<usize> = Vec::new();
        let mut to_refresh: Vec<usize> = Vec::new();

        for (idx, p) in REGISTRY.plugins.iter().enumerate() {
            let spec = p.spec();
            let want = next_active.contains(spec.id);
            let is_on = st.active.contains(spec.id);

            if want && !is_on {
                to_enable.push(idx);
            } else if !want && is_on {
                to_disable.push(idx);
            } else if is_on && want {
                let prev_settings = st.last_config.plugin_settings.get(spec.id);
                let next_settings = cfg.plugin_settings.get(spec.id);
                if prev_settings != next_settings {
                    to_refresh.push(idx);
                }
            }
        }

        // Remove disabled plugins from `st.active_*` BEFORE calling `on_disable`, and hold off
        // inserting newly enabled plugins until AFTER their `on_enable` completes.
        if !to_disable.is_empty() {
            for &idx in &to_disable {
                st.active.remove(REGISTRY.plugins[idx].spec().id);
            }
            let (out_idx, edit_idx, in_idx, kept_caps) = collect_active_indices(&st.active);
            st.active_outgoing = out_idx;
            st.active_edit = edit_idx;
            st.active_incoming = in_idx;
            ACTIVE_CAPS_MASK.store(kept_caps.0, Ordering::Release);
        }
        st.last_config = Arc::new(cfg.clone());

        (next_active, to_enable, to_disable, to_refresh)
    };

    for idx in to_disable {
        let p = &REGISTRY.plugins[idx];
        let ctx = PluginContext::new(p.spec(), cfg);
        p.on_disable(&ctx);
    }
    for idx in &to_enable {
        let p = &REGISTRY.plugins[*idx];
        let ctx = PluginContext::new(p.spec(), cfg);
        p.on_enable(&ctx);
    }
    for idx in to_refresh {
        let p = &REGISTRY.plugins[idx];
        let ctx = PluginContext::new(p.spec(), cfg);
        p.on_settings_changed(&ctx);
    }

    let new_caps = {
        let mut st = STATE.write().unwrap_or_else(PoisonError::into_inner);
        st.active = next_active;
        let (out_idx, edit_idx, in_idx, caps) = collect_active_indices(&st.active);
        st.active_outgoing = out_idx;
        st.active_edit = edit_idx;
        st.active_incoming = in_idx;
        caps
    };

    ACTIVE_CAPS_MASK.store(new_caps.0, Ordering::Release);

    #[cfg(not(test))]
    {
        let mut bus_caps = new_caps;
        if cfg.fake_nitro.enabled && fakenitro::was_hooked_at_boot() {
            bus_caps = bus_caps.union(
                HookCaps::OUTGOING_MESSAGE
                    .union(HookCaps::EDIT_MESSAGE)
                    .union(HookCaps::INCOMING_MESSAGE),
            );
        }
        unsafe {
            crate::plugin_bus::ensure_caps(bus_caps);
        }
    }
}

/// Returns `true` if `FakeNitro` or any `requires_restart` native plugin's enabled state differs
/// from its boot-time state (drives the amber `Restart required!` banner in Plugins UI).
pub fn needs_restart(cfg: &PhencordConfig) -> bool {
    if cfg.fake_nitro.enabled != fakenitro::was_hooked_at_boot() {
        return true;
    }
    let Ok(st) = STATE.read() else {
        return false;
    };
    if !st.boot_initialized {
        return false;
    }
    for p in &REGISTRY.plugins {
        let spec = p.spec();
        if spec.requires_restart && !spec.required && !spec.hidden {
            let want = is_enabled(cfg, spec);
            let was = st.boot_enabled.contains(spec.id);
            if want != was {
                return true;
            }
        }
    }
    false
}

/// Dispatches an outgoing Discord message JSON object through every currently active subscriber.
pub fn dispatch_outgoing_message(msg: &mut serde_json::Value) -> bool {
    let (indices, cfg) = {
        let Ok(st) = STATE.read() else {
            return false;
        };
        if st.active_outgoing.is_empty() {
            return false;
        }
        (st.active_outgoing.clone(), Arc::clone(&st.last_config))
    };
    let mut modified = false;
    for idx in indices {
        let p = &REGISTRY.plugins[idx];
        let ctx = PluginContext::new(p.spec(), &cfg);
        if p.on_outgoing_message(msg, &ctx) {
            modified = true;
        }
    }
    modified
}

/// Dispatches an edited Discord message string through every currently active subscriber.
pub fn dispatch_edit_message(content: &mut String) -> bool {
    let (indices, cfg) = {
        let Ok(st) = STATE.read() else {
            return false;
        };
        if st.active_edit.is_empty() {
            return false;
        }
        (st.active_edit.clone(), Arc::clone(&st.last_config))
    };
    let mut modified = false;
    for idx in indices {
        let p = &REGISTRY.plugins[idx];
        let ctx = PluginContext::new(p.spec(), &cfg);
        if p.on_edit_message(content, &ctx) {
            modified = true;
        }
    }
    modified
}

/// Dispatches an incoming Discord `Message` JSON object through every currently active subscriber.
pub fn dispatch_incoming_message(msg: &mut serde_json::Value) -> bool {
    let (indices, cfg) = {
        let Ok(st) = STATE.read() else {
            return false;
        };
        if st.active_incoming.is_empty() {
            return false;
        }
        (st.active_incoming.clone(), Arc::clone(&st.last_config))
    };
    let mut modified = false;
    for idx in indices {
        let p = &REGISTRY.plugins[idx];
        let ctx = PluginContext::new(p.spec(), &cfg);
        if p.on_incoming_message(msg, &ctx) {
            modified = true;
        }
    }
    modified
}

#[cfg(test)]
pub fn reset_for_tests() {
    if let Ok(mut st) = STATE.write() {
        *st = ManagerState::default();
    }
    ACTIVE_CAPS_MASK.store(0, Ordering::Release);
    phencord_themes::ThemeEngine::global().clear_plugin_overrides();
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;
    use std::sync::{Mutex, MutexGuard, PoisonError};

    use phencord_common::PhencordConfig;
    use phencord_themes::{Color, ThemeEngine};
    use serde_json::json;

    use super::*;
    use crate::plugins::api::{ALL_PLUGIN_TAGS, SettingKind};

    static MANAGER_TEST_LOCK: Mutex<()> = Mutex::new(());

    /// Serializes tests that touch global plugin manager + `ThemeEngine` + `FakeNitro` state,
    /// resetting everything cleanly on acquire and drop (while still holding both locks).
    struct TestEnvGuard {
        _theme_guard: MutexGuard<'static, ()>,
        _mgr_guard: MutexGuard<'static, ()>,
    }

    impl TestEnvGuard {
        fn acquire() -> Self {
            let mgr_guard = MANAGER_TEST_LOCK
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            let theme_guard = crate::plugins::api::THEME_TEST_LOCK
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            reset_for_tests();
            fakenitro::apply_config(&PhencordConfig::default().fake_nitro);
            Self {
                _theme_guard: theme_guard,
                _mgr_guard: mgr_guard,
            }
        }
    }

    impl Drop for TestEnvGuard {
        fn drop(&mut self) {
            reset_for_tests();
            fakenitro::apply_config(&PhencordConfig::default().fake_nitro);
        }
    }

    fn base_config_matching_boot_fakenitro() -> PhencordConfig {
        let mut cfg = PhencordConfig::default();
        cfg.fake_nitro.enabled = fakenitro::was_hooked_at_boot();
        cfg
    }

    #[test]
    fn inventory_has_180_unique_plugins_and_valid_schema() {
        let native = all_native_specs();
        let all = all_specs_including_fakenitro();

        assert_eq!(
            all.len(),
            180,
            "expected 180 total plugins (179 bundled Vencord + _core/accessGate), got {}",
            all.len()
        );
        assert_eq!(native.len(), 179);

        let mut seen_ids = HashSet::with_capacity(all.len());
        let mut duplicate_ids = Vec::new();
        let mut empty_metadata = Vec::new();
        let mut invalid_tags = Vec::new();
        let mut invalid_settings = Vec::new();
        let mut visibility_errors = Vec::new();
        let mut required_ids = Vec::new();
        let mut non_required_api_ids = Vec::new();

        for spec in &all {
            if !seen_ids.insert(spec.id) {
                duplicate_ids.push(spec.id);
            }
            if spec.id.trim().is_empty()
                || spec.name.trim().is_empty()
                || spec.description.trim().is_empty()
            {
                empty_metadata.push(format!(
                    "id={:?} name={:?} desc_empty={}",
                    spec.id,
                    spec.name,
                    spec.description.trim().is_empty()
                ));
            }
            assert!(
                find_spec(spec.id).is_some(),
                "find_spec failed for registered id '{}'",
                spec.id
            );

            let mut seen_tags = HashSet::new();
            for &tag in spec.tags {
                if !ALL_PLUGIN_TAGS.contains(&tag) {
                    invalid_tags.push(format!("{}: invalid tag '{tag}'", spec.id));
                }
                if !seen_tags.insert(tag) {
                    invalid_tags.push(format!("{}: duplicate tag '{tag}'", spec.id));
                }
            }

            let mut seen_setting_keys = HashSet::new();
            for setting in spec.settings {
                if setting.key.trim().is_empty() || setting.label.trim().is_empty() {
                    invalid_settings.push(format!(
                        "{}: setting with empty key/label (key={:?}, label={:?})",
                        spec.id, setting.key, setting.label
                    ));
                }
                if !seen_setting_keys.insert(setting.key) {
                    invalid_settings.push(format!(
                        "{}: duplicate setting key '{}'",
                        spec.id, setting.key
                    ));
                }
                match setting.kind {
                    SettingKind::Select { default, options } => {
                        if options.is_empty() {
                            invalid_settings.push(format!(
                                "{}.{}: Select has empty options",
                                spec.id, setting.key
                            ));
                        } else {
                            if !options.iter().any(|o| o.value == default) {
                                let vals: Vec<&str> = options.iter().map(|o| o.value).collect();
                                invalid_settings.push(format!(
                                    "{}.{}: Select default {:?} not in options {:?}",
                                    spec.id, setting.key, default, vals
                                ));
                            }
                            let mut seen_vals = HashSet::new();
                            for opt in options {
                                if opt.label.trim().is_empty() {
                                    invalid_settings.push(format!(
                                        "{}.{}: Select option value {:?} has empty label",
                                        spec.id, setting.key, opt.value
                                    ));
                                }
                                if !seen_vals.insert(opt.value) {
                                    invalid_settings.push(format!(
                                        "{}.{}: duplicate Select option value {:?}",
                                        spec.id, setting.key, opt.value
                                    ));
                                }
                            }
                        }
                    }
                    SettingKind::Number {
                        default,
                        min,
                        max,
                        step,
                        ..
                    } => {
                        if !default.is_finite()
                            || !min.is_finite()
                            || !max.is_finite()
                            || !step.is_finite()
                            || min > max
                            || default < min
                            || default > max
                            || step < 0.0
                        {
                            invalid_settings.push(format!(
                                "{}.{}: Number out of bounds (default={default}, min={min}, max={max}, step={step})",
                                spec.id, setting.key
                            ));
                        }
                    }
                    SettingKind::Bool { .. } | SettingKind::String { .. } => {}
                }
            }

            if spec.required {
                required_ids.push(spec.id);
                if spec.hidden || !spec.default_enabled {
                    visibility_errors.push(format!(
                        "{}: required plugin must have hidden=false, default_enabled=true (got hidden={}, default_enabled={})",
                        spec.id, spec.hidden, spec.default_enabled
                    ));
                }
            } else if spec.id.starts_with("_api/") {
                non_required_api_ids.push(spec.id);
                if !spec.hidden || spec.default_enabled {
                    visibility_errors.push(format!(
                        "{}: non-required _api/* plugin must have hidden=true, default_enabled=false (got hidden={}, default_enabled={})",
                        spec.id, spec.hidden, spec.default_enabled
                    ));
                }
            } else if spec.id != FAKENITRO_SPEC.id && spec.default_enabled {
                visibility_errors.push(format!(
                    "{}: non-required user plugin should default to disabled",
                    spec.id
                ));
            }
        }

        assert!(
            duplicate_ids.is_empty(),
            "duplicate plugin IDs: {duplicate_ids:?}"
        );
        assert!(
            empty_metadata.is_empty(),
            "empty plugin metadata: {empty_metadata:#?}"
        );
        assert!(invalid_tags.is_empty(), "invalid tags: {invalid_tags:#?}");
        assert!(
            invalid_settings.is_empty(),
            "invalid settings schema:\n{}",
            invalid_settings.join("\n")
        );
        assert!(
            visibility_errors.is_empty(),
            "visibility/required invariants failed:\n{}",
            visibility_errors.join("\n")
        );
        assert_eq!(
            required_ids.len(),
            9,
            "expected exactly 9 required plugins (AccessGate + 8 Vencord required), got {}: {:?}",
            required_ids.len(),
            required_ids
        );
        assert_eq!(
            non_required_api_ids.len(),
            11,
            "expected 11 non-required hidden _api/* dependency plugins, got {}: {:?}",
            non_required_api_ids.len(),
            non_required_api_ids
        );
        for expected in [
            "_core/accessGate",
            "_core/settings",
            "_core/noTrack",
            "_core/fixDiscordCss",
            "_core/concatenatedComponentExtractor",
            "_core/supportHelper",
            "_api/badges",
            "_api/contextMenu",
            "_api/notices",
        ] {
            assert!(
                required_ids.contains(&expected),
                "missing required plugin '{expected}'"
            );
        }
    }

    #[test]
    fn inventory_all_plugin_dependencies_resolve_via_find_spec() {
        let mut unresolved_deps = Vec::new();
        for spec in all_specs_including_fakenitro() {
            for &dep in spec.dependencies {
                if find_spec(dep).is_none() {
                    unresolved_deps.push(format!("{} -> {:?}", spec.id, dep));
                }
            }
        }
        assert!(
            unresolved_deps.is_empty(),
            "unresolved plugin dependencies (must use canonical IDs like `_api/...` so `compute_desired_active` resolves them):\n{}",
            unresolved_deps.join("\n")
        );
    }

    #[test]
    fn strict_lazy_loading_activates_only_required_and_disabled_plugins_never_mutate() {
        let _env = TestEnvGuard::acquire();

        let mut cfg = PhencordConfig::default();
        // Pre-populate settings for disabled plugins to prove settings alone never activate them.
        cfg.set_plugin_setting("textReplace", "stringRules", json!("hello=>HACKED"));
        cfg.set_plugin_setting("clientTheme", "color", json!("ff0066"));

        let caps_before = crate::plugin_bus::attached_caps();
        init_at_boot(&cfg);

        // `init_at_boot` itself never attaches inline hooks in test mode.
        assert_eq!(crate::plugin_bus::attached_caps(), caps_before);

        // Only required plugins (9) + their transitive `_api/*` dependencies (`_api/userSettings`) are active.
        assert!(
            active_count() <= 12,
            "expected <= 12 active plugins at default boot, got {}",
            active_count()
        );
        assert_eq!(active_count(), 10, "expected 9 required plugins + _api/userSettings");
        assert!(is_active("_api/userSettings"));

        // Non-required `_api/*` modules not depended on by required plugins stay lazily inactive.
        for lazy_api in [
            "_api/chatButtons",
            "_api/commands",
            "_api/dynamicImageModalApi",
            "_api/memberListDecorators",
            "_api/messageAccessories",
            "_api/messageDecorations",
            "_api/messageEvents",
            "_api/messagePopover",
            "_api/messageUpdater",
            "_api/serverList",
        ] {
            assert!(
                !is_active(lazy_api),
                "unreferenced lazy dependency '{lazy_api}' must stay inactive at default boot"
            );
        }

        for spec in all_native_specs() {
            if spec.required {
                assert!(
                    is_active(spec.id),
                    "required plugin '{}' must be active at boot",
                    spec.id
                );
            } else if !spec.id.starts_with("_api/") {
                assert!(
                    !is_active(spec.id),
                    "non-required user plugin '{}' must NOT be active under default config",
                    spec.id
                );
            }
        }

        for disabled_id in [
            "clearURLs",
            "textReplace",
            "silentMessageToggle",
            "unindent",
            "revealAllSpoilers",
            "clientTheme",
        ] {
            assert!(
                !is_active(disabled_id),
                "disabled plugin '{disabled_id}' must not be active"
            );
        }

        // Disabled `clientTheme` must not inject any SemanticColors tokens.
        let palette = ThemeEngine::global().effective_palette(None);
        assert!(
            palette.is_empty(),
            "disabled theming plugins must not register ThemeEngine semantic tokens, got {:?}",
            palette.keys().collect::<Vec<_>>()
        );

        // Disable FakeNitro live rewriting so bus tests isolate native plugins cleanly.
        cfg.fake_nitro.enabled = false;
        fakenitro::apply_config(&cfg.fake_nitro);

        // Outgoing message: disabled plugins (`clearURLs`, `textReplace`, `silentMessageToggle`, `unindent`)
        // must NOT touch a non-Discord URL, replace text, set silent flag, or unindent codeblocks.
        let raw_out = br#"{"channel_id":"100","content":"hello https://example.com/p?id=1&utm_source=ads&fbclid=xyz\n```rs\n    let x = 1;\n```","flags":0}"#;
        assert!(
            crate::plugin_bus::dispatch_outgoing_json(raw_out).is_none(),
            "disabled plugins must not mutate outgoing message JSON"
        );

        // Edit message: disabled plugins must not mutate edited content.
        let edit_text = "hello https://example.com/p?utm_source=ads\n```\n    indented();\n```";
        assert!(
            crate::plugin_bus::dispatch_edit_content(edit_text).is_none(),
            "disabled plugins must not mutate edited message content"
        );

        // Incoming message: disabled `revealAllSpoilers` & `clearURLs` must not mutate spoilers or URLs.
        let raw_in = br#"{"id":"1","content":"||secret|| https://example.com/p?utm_campaign=z","attachments":[{"filename":"SPOILER_img.png","spoiler":true}]}"#;
        assert!(
            crate::plugin_bus::dispatch_incoming_json(raw_in).is_none(),
            "disabled plugins must not mutate incoming message JSON"
        );
    }

    #[test]
    fn plugin_bus_has_zero_attached_hooks_in_test_mode() {
        let _env = TestEnvGuard::acquire();
        let cfg = PhencordConfig::default();
        init_at_boot(&cfg);
        assert_eq!(
            crate::plugin_bus::attached_caps(),
            HookCaps::NONE,
            "test process must have zero native inline hooks attached (`lib.rs` CONSTRUCTOR should be `#[cfg(not(test))]`)"
        );
    }

    #[test]
    fn hot_reload_enable_disable_updates_runtime_and_cleans_up_without_restart() {
        let _env = TestEnvGuard::acquire();

        let mut cfg = base_config_matching_boot_fakenitro();
        fakenitro::apply_config(&cfg.fake_nitro);
        init_at_boot(&cfg);
        assert!(!needs_restart(&cfg));
        let boot_override_count = ThemeEngine::global().plugin_override_count();

        let hot_plugins = [
            "clearURLs",
            "clientTheme",
            "silentMessageToggle",
            "textReplace",
            "sendTimestamps",
        ];
        for id in hot_plugins {
            assert!(
                !find_spec(id).expect("spec must exist").requires_restart,
                "'{id}' must be hot-reloadable (requires_restart == false)"
            );
            assert!(!is_active(id));
            cfg.plugins.insert(id.to_owned(), true);
        }
        cfg.set_plugin_setting("clientTheme", "color", json!("2244aa"));
        cfg.set_plugin_setting("textReplace", "stringRules", json!("brb=>be right back"));
        cfg.set_plugin_setting("silentMessageToggle", "autoDisable", json!(false));

        apply_config(&cfg);

        for id in hot_plugins {
            assert!(is_active(id), "hot-reload plugin '{id}' should activate immediately");
        }
        assert!(
            !needs_restart(&cfg),
            "enabling hot-reload plugins must not trigger restart banner"
        );
        assert!(
            ThemeEngine::global().plugin_override_count() >= boot_override_count + 3,
            "clientTheme + textReplace + sendTimestamps must register live CSS/tokens"
        );

        // `clientTheme` immediately registers live SemanticColors palette tokens.
        let pal1 = ThemeEngine::global().effective_palette(None);
        assert_eq!(
            pal1.get("background-base-low").copied(),
            Some(Color::rgba(0x22, 0x44, 0xaa, 255))
        );
        assert!(pal1.contains_key("background-brand"));

        // Live setting change updates `clientTheme` tokens via `on_settings_changed`.
        cfg.set_plugin_setting("clientTheme", "color", json!("aa2244"));
        apply_config(&cfg);
        let pal2 = ThemeEngine::global().effective_palette(None);
        assert_eq!(
            pal2.get("background-base-low").copied(),
            Some(Color::rgba(0xaa, 0x22, 0x44, 255))
        );
        assert!(!needs_restart(&cfg));

        // Outgoing & incoming message transformations work immediately while enabled.
        let mut out_msg = json!({
            "channel_id": "42",
            "content": "@silent brb https://example.com/x?a=1&utm_source=ref at 2026-01-15 12:30Z:f",
            "flags": 0
        });
        assert!(dispatch_outgoing_message(&mut out_msg));
        let out_content = out_msg["content"].as_str().unwrap();
        assert!(!out_content.starts_with("@silent "));
        assert!(out_content.contains("be right back"));
        assert!(out_content.contains("https://example.com/x?a=1"));
        assert!(!out_content.contains("utm_source"));
        assert!(out_content.contains("<t:1768480200:f>"));
        assert_eq!(out_msg["flags"].as_u64().unwrap() & 4096, 4096);

        let mut in_msg = json!({
            "id": "9",
            "content": "look https://example.com/y?k=2&fbclid=trackme",
            "embeds": [{"url": "https://example.com/y?k=2&utm_medium=email"}]
        });
        assert!(dispatch_incoming_message(&mut in_msg));
        assert_eq!(in_msg["content"].as_str(), Some("look https://example.com/y?k=2"));
        assert_eq!(
            in_msg["embeds"][0]["url"].as_str(),
            Some("https://example.com/y?k=2")
        );

        // Disable all 5 hot-reload plugins and verify immediate cleanup.
        for id in hot_plugins {
            cfg.plugins.insert(id.to_owned(), false);
        }
        apply_config(&cfg);

        for id in hot_plugins {
            assert!(!is_active(id), "disabling '{id}' must deactivate immediately");
        }
        assert!(!needs_restart(&cfg));
        assert!(
            ThemeEngine::global().effective_palette(None).is_empty(),
            "disabling clientTheme must remove all SemanticColors overrides"
        );
        assert_eq!(
            ThemeEngine::global().plugin_override_count(),
            boot_override_count,
            "disabling hot-reload CSS plugins must remove all their live CSS overrides"
        );

        // Messages are no longer mutated once disabled.
        let mut untouched_out = json!({
            "channel_id": "42",
            "content": "brb https://example.com/x?a=1&utm_source=ref at 2026-01-15 12:30Z:f",
            "flags": 0
        });
        assert!(!dispatch_outgoing_message(&mut untouched_out));
        let mut untouched_in = json!({
            "id": "10",
            "content": "look https://example.com/y?k=2&fbclid=trackme"
        });
        assert!(!dispatch_incoming_message(&mut untouched_in));
    }

    #[test]
    fn requires_restart_plugins_set_banner_and_defer_activation_until_relaunch() {
        let _env = TestEnvGuard::acquire();

        let mut cfg = base_config_matching_boot_fakenitro();
        init_at_boot(&cfg);
        assert!(!needs_restart(&cfg));

        for restart_id in ["messageLogger", "noReplyMention", "blurNsfw"] {
            let spec = find_spec(restart_id).expect("spec must exist");
            assert!(
                spec.requires_restart,
                "'{restart_id}' must declare requires_restart == true"
            );

            // Enable mid-session: banner activates, plugin stays inactive until restart.
            cfg.plugins.insert(restart_id.to_owned(), true);
            apply_config(&cfg);
            assert!(
                needs_restart(&cfg),
                "enabling '{restart_id}' mid-session must trigger needs_restart"
            );
            assert!(
                !is_active(restart_id),
                "'{restart_id}' must NOT activate mid-session before restart"
            );

            // Revert toggle: banner clears immediately.
            cfg.plugins.insert(restart_id.to_owned(), false);
            apply_config(&cfg);
            assert!(
                !needs_restart(&cfg),
                "reverting '{restart_id}' to boot state must clear needs_restart"
            );
            assert!(!is_active(restart_id));
        }

        // FakeNitro toggle away from boot state also triggers restart banner.
        cfg.fake_nitro.enabled = !fakenitro::was_hooked_at_boot();
        assert!(needs_restart(&cfg));
        cfg.fake_nitro.enabled = fakenitro::was_hooked_at_boot();
        assert!(!needs_restart(&cfg));

        // Booting with a `requires_restart` plugin already enabled activates it, and disabling
        // mid-session triggers `needs_restart` while keeping it active until relaunch.
        reset_for_tests();
        cfg.plugins.insert("blurNsfw".to_owned(), true);
        init_at_boot(&cfg);
        assert!(is_active("blurNsfw"));
        assert!(!needs_restart(&cfg));

        cfg.plugins.insert("blurNsfw".to_owned(), false);
        apply_config(&cfg);
        assert!(needs_restart(&cfg));
        assert!(
            is_active("blurNsfw"),
            "requires_restart plugin enabled at boot must remain active until relaunch"
        );

        cfg.plugins.insert("blurNsfw".to_owned(), true);
        apply_config(&cfg);
        assert!(!needs_restart(&cfg));
    }

    #[test]
    fn api_dependencies_follow_effective_active_set_for_requires_restart_plugins() {
        let _env = TestEnvGuard::acquire();

        // Find a non-required `requires_restart` plugin that declares at least one non-required `_api/*` dependency.
        let target = all_native_specs()
            .into_iter()
            .find(|s| {
                s.requires_restart
                    && !s.required
                    && s.dependencies.iter().any(|&dep| {
                        dep.starts_with("_api/")
                            && find_spec(dep).is_some_and(|ds| !ds.required)
                            && dep != "_api/userSettings"
                    })
            })
            .expect("expected at least one requires_restart plugin with a lazy _api/* dependency");
        let lazy_dep = target
            .dependencies
            .iter()
            .copied()
            .find(|&dep| {
                dep.starts_with("_api/")
                    && find_spec(dep).is_some_and(|ds| !ds.required)
                    && dep != "_api/userSettings"
            })
            .unwrap();

        // 1. Disabled at boot -> enabling mid-session must NOT prematurely activate its `_api/*` dep.
        let mut cfg = base_config_matching_boot_fakenitro();
        init_at_boot(&cfg);
        assert!(!is_active(target.id));
        assert!(!is_active(lazy_dep));

        cfg.plugins.insert(target.id.to_owned(), true);
        apply_config(&cfg);
        assert!(!is_active(target.id));
        assert!(
            !is_active(lazy_dep),
            "lazy dependency '{lazy_dep}' must stay inactive while requires_restart '{}' is deferred",
            target.id
        );

        // 2. Enabled at boot -> disabling mid-session must KEEP its `_api/*` dep active until relaunch.
        reset_for_tests();
        init_at_boot(&cfg);
        assert!(is_active(target.id));
        assert!(is_active(lazy_dep));

        cfg.plugins.insert(target.id.to_owned(), false);
        apply_config(&cfg);
        assert!(is_active(target.id));
        assert!(
            is_active(lazy_dep),
            "lazy dependency '{lazy_dep}' must remain active while boot-enabled '{}' stays active",
            target.id
        );
    }

    #[test]
    fn multi_plugin_pipeline_composes_outgoing_edit_and_incoming_via_plugin_bus() {
        let _env = TestEnvGuard::acquire();

        let mut cfg = base_config_matching_boot_fakenitro();
        cfg.fake_nitro.enabled = false;
        fakenitro::apply_config(&cfg.fake_nitro);
        // Enable `revealAllSpoilers` at boot (requires_restart == true) to compose with `clearURLs` on incoming.
        cfg.plugins.insert("revealAllSpoilers".to_owned(), true);
        init_at_boot(&cfg);

        // Hot-enable all four outgoing/edit pipeline plugins simultaneously.
        for id in [
            "clearURLs",
            "silentMessageToggle",
            "textReplace",
            "sendTimestamps",
        ] {
            cfg.plugins.insert(id.to_owned(), true);
        }
        cfg.set_plugin_setting("textReplace", "stringRules", json!("omw=>on my way"));
        cfg.set_plugin_setting("silentMessageToggle", "autoDisable", json!(false));
        apply_config(&cfg);

        // 1. Outgoing JSON single-pass composition (`plugin_bus::dispatch_outgoing_json`).
        let outgoing_raw = br#"{"channel_id":"555","content":"@silent omw check https://example.com/post?id=7&utm_source=ig&fbclid=abc at 2026-01-15 12:30Z:f","flags":0}"#;
        let rewritten_out = crate::plugin_bus::dispatch_outgoing_json(outgoing_raw)
            .expect("multi-plugin outgoing bus must produce rewritten JSON");
        let parsed_out: serde_json::Value =
            serde_json::from_slice(&rewritten_out).expect("bus output must be valid JSON");

        assert_eq!(parsed_out["channel_id"].as_str(), Some("555"));
        assert_eq!(
            parsed_out["flags"].as_u64().unwrap() & 4096,
            4096,
            "silentMessageToggle must set SUPPRESS_NOTIFICATIONS flag (1 << 12)"
        );
        let content_out = parsed_out["content"].as_str().unwrap();
        assert!(
            !content_out.starts_with("@silent "),
            "silentMessageToggle must strip literal @silent prefix on REST payload: got {content_out:?}"
        );
        assert!(
            content_out.contains("on my way") && !content_out.contains("omw"),
            "textReplace must rewrite 'omw' -> 'on my way': got {content_out:?}"
        );
        assert!(
            content_out.contains("https://example.com/post?id=7")
                && !content_out.contains("utm_source")
                && !content_out.contains("fbclid"),
            "clearURLs must strip tracking params while preserving id=7: got {content_out:?}"
        );
        assert!(
            content_out.contains("<t:1768480200:f>")
                && !content_out.contains("2026-01-15 12:30Z:f"),
            "sendTimestamps must convert UTC timestamp: got {content_out:?}"
        );

        // 2. Edit message composition (`plugin_bus::dispatch_edit_content`).
        let edit_in = "omw https://example.com/item?k=1&utm_medium=social at 2026-01-15 12:30Z:f";
        let edited = crate::plugin_bus::dispatch_edit_content(edit_in)
            .expect("multi-plugin edit bus must rewrite content");
        assert!(edited.contains("on my way") && !edited.contains("omw"));
        assert!(edited.contains("https://example.com/item?k=1") && !edited.contains("utm_medium"));
        assert!(edited.contains("<t:1768480200:f>"));

        // 3. Incoming JSON composition (`plugin_bus::dispatch_incoming_json`): `clearURLs` + `revealAllSpoilers`.
        // Without an explicit UI trigger, spoilers stay intact while `clearURLs` strips tracking params.
        let incoming_raw = br#"{"id":"77","content":"||top secret|| https://example.com/doc?v=2&utm_campaign=promo","embeds":[{"url":"https://example.com/doc?v=2&fbclid=xyz"}],"attachments":[{"filename":"SPOILER_photo.png","spoiler":true}]}"#;
        let untrig_in = crate::plugin_bus::dispatch_incoming_json(incoming_raw)
            .expect("clearURLs must rewrite incoming tracking URLs even before spoiler reveal");
        let parsed_untrig: serde_json::Value =
            serde_json::from_slice(&untrig_in).expect("incoming output must be valid JSON");
        assert_eq!(
            parsed_untrig["content"].as_str(),
            Some("||top secret|| https://example.com/doc?v=2"),
            "spoilers must not be stripped without explicit user trigger"
        );
        assert_eq!(
            parsed_untrig["attachments"][0]["spoiler"].as_bool(),
            Some(true)
        );

        // After explicit UI trigger for message "77", `revealAllSpoilers` + `clearURLs` both compose.
        crate::plugins::ui_rendering_b::mark_message_spoilers_revealed("77");
        let rewritten_in = crate::plugin_bus::dispatch_incoming_json(incoming_raw)
            .expect("multi-plugin incoming bus must produce rewritten JSON");
        let parsed_in: serde_json::Value =
            serde_json::from_slice(&rewritten_in).expect("incoming output must be valid JSON");

        let content_in = parsed_in["content"].as_str().unwrap();
        assert_eq!(
            content_in,
            "top secret https://example.com/doc?v=2",
            "expected revealAllSpoilers + clearURLs composition on incoming content"
        );
        assert_eq!(
            parsed_in["embeds"][0]["url"].as_str(),
            Some("https://example.com/doc?v=2")
        );
        assert_eq!(
            parsed_in["attachments"][0]["filename"].as_str(),
            Some("photo.png")
        );
        assert_eq!(
            parsed_in["attachments"][0]["spoiler"].as_bool(),
            Some(false)
        );
    }

    #[test]
    fn legacy_aliases_resolve_cleanly_in_canonical_id_find_spec_and_is_enabled() {
        assert_eq!(canonical_plugin_id("fakenitro"), "fakeNitro");
        assert_eq!(canonical_plugin_id("message-logger"), "messageLogger");
        assert_eq!(canonical_plugin_id("no-telemetry"), "_core/noTrack");
        assert_eq!(canonical_plugin_id("silent-typing"), "silentTyping");
        assert_eq!(canonical_plugin_id("clearURLs"), "clearURLs");

        let fn_spec = find_spec("fakenitro").expect("fakenitro alias");
        assert_eq!(fn_spec.id, "fakeNitro");
        let ml_spec = find_spec("message-logger").expect("message-logger alias");
        assert_eq!(ml_spec.id, "messageLogger");
        let nt_spec = find_spec("no-telemetry").expect("no-telemetry alias");
        assert_eq!(nt_spec.id, "_core/noTrack");
        let st_spec = find_spec("silent-typing").expect("silent-typing alias");
        assert_eq!(st_spec.id, "silentTyping");

        let mut cfg = PhencordConfig::default();
        cfg.plugins.clear();

        // FakeNitro honors `cfg.fake_nitro.enabled`.
        cfg.fake_nitro.enabled = true;
        assert!(is_enabled(&cfg, fn_spec));
        cfg.fake_nitro.enabled = false;
        assert!(!is_enabled(&cfg, fn_spec));

        // Required `_core/noTrack` stays enabled even if legacy key is false.
        cfg.plugins.insert("no-telemetry".to_owned(), false);
        assert!(is_enabled(&cfg, nt_spec));

        // Legacy slugs enable/disable their canonical plugins when canonical key is absent.
        assert!(!is_enabled(&cfg, ml_spec));
        cfg.plugins.insert("message-logger".to_owned(), true);
        assert!(is_enabled(&cfg, ml_spec));

        assert!(!is_enabled(&cfg, st_spec));
        cfg.plugins.insert("silent-typing".to_owned(), true);
        assert!(is_enabled(&cfg, st_spec));

        // Canonical key overrides legacy alias when both are present.
        cfg.plugins.insert("messageLogger".to_owned(), false);
        assert!(!is_enabled(&cfg, ml_spec));
        cfg.plugins.insert("silentTyping".to_owned(), false);
        assert!(!is_enabled(&cfg, st_spec));
    }
}
