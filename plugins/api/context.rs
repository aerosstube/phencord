//! Runtime [`PluginContext`] and [`NativePlugin`] lifecycle/hook trait.

use std::collections::BTreeMap;
#[cfg(not(test))]
use std::fs;
use std::path::PathBuf;

use phencord_common::{PhencordConfig, PhencordPaths};
use phencord_themes::{Color, ThemeEngine};

use super::types::{PluginSpec, SettingDef, SettingKind};

/// Runtime context passed to a [`NativePlugin`] during lifecycle and hook callbacks.
pub struct PluginContext<'a> {
    pub spec: &'static PluginSpec,
    pub config: &'a PhencordConfig,
}

impl<'a> PluginContext<'a> {
    pub fn new(spec: &'static PluginSpec, config: &'a PhencordConfig) -> Self {
        Self { spec, config }
    }

    pub fn setting_def(&self, key: &str) -> Option<&'static SettingDef> {
        self.spec.settings.iter().find(|s| s.key == key)
    }

    pub fn bool(&self, key: &str) -> bool {
        let default = self
            .setting_def(key)
            .and_then(|d| match d.kind {
                SettingKind::Bool { default } => Some(default),
                _ => None,
            })
            .unwrap_or(false);
        self.config.plugin_setting_bool(self.spec.id, key, default)
    }

    pub fn str<'b>(&'b self, key: &str) -> &'b str
    where
        'a: 'b,
    {
        let default = self
            .setting_def(key)
            .and_then(|d| match d.kind {
                SettingKind::String { default, .. } => Some(default),
                SettingKind::Select { default, .. } => Some(default),
                _ => None,
            })
            .unwrap_or("");
        self.config.plugin_setting_str(self.spec.id, key, default)
    }

    pub fn f64(&self, key: &str) -> f64 {
        let (default, min, max) = self
            .setting_def(key)
            .and_then(|d| match d.kind {
                SettingKind::Number {
                    default, min, max, ..
                } => Some((default, min, max)),
                _ => None,
            })
            .unwrap_or((0.0, f64::MIN, f64::MAX));
        self.config
            .plugin_setting_f64(self.spec.id, key, default)
            .clamp(min, max)
    }

    pub fn i64(&self, key: &str) -> i64 {
        self.f64(key).round() as i64
    }

    pub fn usize(&self, key: &str) -> usize {
        self.f64(key).max(0.0).round() as usize
    }

    /// Injects or replaces live CSS contributed by this plugin in [`ThemeEngine`].
    pub fn set_css(&self, css: &str) {
        ThemeEngine::global().set_plugin_css(self.spec.id, css);
    }

    /// Removes any live CSS contributed by this plugin.
    pub fn clear_css(&self) {
        ThemeEngine::global().remove_plugin_css(self.spec.id);
    }

    /// Injects explicit `ManaTheme` `SemanticColors` token overrides for this plugin.
    pub fn set_semantic_tokens(&self, tokens: BTreeMap<String, Color>) {
        ThemeEngine::global().set_plugin_tokens(self.spec.id, tokens);
    }

    /// Removes explicit `ManaTheme` `SemanticColors` overrides for this plugin.
    pub fn clear_semantic_tokens(&self) {
        ThemeEngine::global().remove_plugin_tokens(self.spec.id);
    }

    /// Emits a native desktop notification / toast when running outside unit tests.
    pub fn notify(&self, title: &str, body: &str) {
        #[cfg(not(test))]
        phencord_backdrop::toast::show_update_toast(title, body);
        #[cfg(test)]
        let _ = (title, body);
    }

    /// Path to this plugin's persistent JSON data file (`<phencord_home>/plugin-data/<safe_id>.json`).
    #[cfg_attr(test, allow(dead_code))]
    pub fn store_path(&self) -> Option<PathBuf> {
        let paths = PhencordPaths::resolve().ok()?;
        let safe_id: String = self
            .spec
            .id
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        Some(paths.root.join("plugin-data").join(format!("{safe_id}.json")))
    }

    /// Reads this plugin's persisted JSON store value (returns `Value::Null` if absent).
    pub fn load_store(&self) -> serde_json::Value {
        #[cfg(test)]
        {
            serde_json::Value::Null
        }
        #[cfg(not(test))]
        {
            let Some(path) = self.store_path() else {
                return serde_json::Value::Null;
            };
            fs::read_to_string(path)
                .ok()
                .and_then(|raw| serde_json::from_str(&raw).ok())
                .unwrap_or(serde_json::Value::Null)
        }
    }

    /// Persists a JSON value to this plugin's local store atomically (no-op in unit tests).
    pub fn save_store(&self, val: &serde_json::Value) {
        #[cfg(test)]
        {
            let _ = val;
        }
        #[cfg(not(test))]
        {
            use std::io::Write;
            let Some(path) = self.store_path() else {
                return;
            };
            if let Some(parent) = path.parent() {
                let _ = fs::create_dir_all(parent);
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    let _ = fs::set_permissions(parent, fs::Permissions::from_mode(0o700));
                }
            }
            if let Ok(text) = serde_json::to_string_pretty(val) {
                static TMP_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
                let pid = std::process::id();
                let seq = TMP_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                let tmp = path.with_extension(format!("json.{pid}.{seq}.tmp"));
                let mut opts = fs::OpenOptions::new();
                opts.write(true).create_new(true);
                #[cfg(unix)]
                {
                    use std::os::unix::fs::OpenOptionsExt;
                    opts.mode(0o600);
                }
                let write_ok = opts.open(&tmp).and_then(|mut f| {
                    #[cfg(unix)]
                    {
                        use std::os::unix::fs::PermissionsExt;
                        let _ = f.set_permissions(fs::Permissions::from_mode(0o600));
                    }
                    f.write_all(text.as_bytes())
                });
                if write_ok.is_ok() {
                    if fs::rename(&tmp, &path).is_err() {
                        let _ = fs::remove_file(&tmp);
                    }
                } else {
                    let _ = fs::remove_file(&tmp);
                }
            }
        }
    }
}

/// Trait implemented by every built-in native Phencord plugin.
///
/// All methods have lightweight default no-ops so each plugin only implements the callbacks it
/// actually uses.
pub trait NativePlugin: Send + Sync {
    fn spec(&self) -> &'static PluginSpec;

    /// Called lazily ONLY when this plugin transitions from disabled -> enabled.
    fn on_enable(&self, ctx: &PluginContext<'_>) {
        self.sync_theme(ctx);
    }

    /// Called when this plugin transitions from enabled -> disabled.
    fn on_disable(&self, ctx: &PluginContext<'_>) {
        ctx.clear_css();
        ctx.clear_semantic_tokens();
    }

    /// Called whenever a setting belonging to this plugin changes while it is enabled.
    fn on_settings_changed(&self, ctx: &PluginContext<'_>) {
        self.sync_theme(ctx);
    }

    /// Optional live CSS string applied to [`ThemeEngine`] while enabled.
    fn dynamic_css(&self, _ctx: &PluginContext<'_>) -> Option<String> {
        None
    }

    /// Optional explicit `ManaTheme` `SemanticColors` token overrides applied while enabled.
    fn semantic_overrides(&self, _ctx: &PluginContext<'_>) -> BTreeMap<String, Color> {
        BTreeMap::new()
    }

    /// Convenience helper invoked by default `on_enable` / `on_settings_changed`.
    fn sync_theme(&self, ctx: &PluginContext<'_>) {
        if let Some(css) = self.dynamic_css(ctx) {
            ctx.set_css(&css);
        } else {
            ctx.clear_css();
        }
        let tokens = self.semantic_overrides(ctx);
        if tokens.is_empty() {
            ctx.clear_semantic_tokens();
        } else {
            ctx.set_semantic_tokens(tokens);
        }
    }

    /// Mutates an outgoing Discord message JSON payload (`POST /channels/{id}/messages`).
    /// Return `true` if `msg` was modified.
    fn on_outgoing_message(&self, _msg: &mut serde_json::Value, _ctx: &PluginContext<'_>) -> bool {
        false
    }

    /// Mutates edited message text (`PATCH /channels/{id}/messages/{id}`).
    /// Return `true` if `content` was modified.
    fn on_edit_message(&self, _content: &mut String, _ctx: &PluginContext<'_>) -> bool {
        false
    }

    /// Mutates an incoming Discord `Message` JSON payload during deserialization.
    /// Return `true` if `msg` was modified.
    fn on_incoming_message(&self, _msg: &mut serde_json::Value, _ctx: &PluginContext<'_>) -> bool {
        false
    }

    /// Observes a live Discord Gateway dispatch event (`event_name`, parsed JSON payload).
    ///
    /// Called strictly lazily ONLY when this plugin declares [`HookCaps::GATEWAY`] and is active.
    fn on_gateway_event(&self, _event: &str, _data: &serde_json::Value, _ctx: &PluginContext<'_>) {}
}
