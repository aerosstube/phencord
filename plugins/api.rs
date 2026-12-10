//! Unified Native Plugin API for Phencord.
//!
//! Every built-in native plugin lives inside the top-level `plugins/` directory and implements
//! [`NativePlugin`]. Plugins declare their exact Vencord metadata, tags, settings schema, and
//! required [`HookCaps`]. Disabled plugins NEVER activate, install ZERO native hooks, and consume
//! ZERO runtime CPU or memory.

use std::collections::BTreeMap;
#[cfg(not(test))]
use std::fs;
use std::path::PathBuf;

use phencord_common::{PhencordConfig, PhencordPaths};
use phencord_themes::{Color, ThemeEngine};

#[cfg(test)]
pub static THEME_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Bitmask of native runtime hooks a plugin subscribes to when enabled.
///
/// Phencord attaches each underlying hook lazily on first enabled subscriber, so disabled plugins
/// incur zero hook overhead.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct HookCaps(pub u32);

impl HookCaps {
    pub const NONE: Self = Self(0);
    /// Inspect/mutate outgoing Discord message JSON (`create_msg` / `sched_msg`).
    pub const OUTGOING_MESSAGE: Self = Self(1 << 0);
    /// Inspect/mutate edited Discord message text (`PATCH /channels/{id}/messages/{id}`).
    pub const EDIT_MESSAGE: Self = Self(1 << 1);
    /// Inspect/mutate incoming Discord `Message` JSON (`from_str_Message`).
    pub const INCOMING_MESSAGE: Self = Self(1 << 2);
    /// Contribute live CSS rules and/or `ManaTheme` `SemanticColors` token overrides.
    pub const DYNAMIC_THEME: Self = Self(1 << 3);
    /// Emit desktop toast / in-app notifications.
    pub const NOTIFICATIONS: Self = Self(1 << 4);
    /// Persist structured per-plugin state in `<phencord_home>/plugin-data/<id>.json`.
    pub const LOCAL_STORE: Self = Self(1 << 5);
    /// Native Nitro / GoLive / Picker capability hooks (`FakeNitro`).
    pub const NITRO_CAPABILITIES: Self = Self(1 << 6);
    /// Intercept outbound typing indicator requests (`POST /channels/{id}/typing`).
    pub const TYPING: Self = Self(1 << 7);

    #[inline]
    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    #[inline]
    pub const fn contains(self, other: Self) -> bool {
        (self.0 & other.0) == other.0
    }

    #[inline]
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }
}

/// Official Vencord 21-tag taxonomy used by `Filter by Tags` in the Plugins UI.
pub const ALL_PLUGIN_TAGS: &[&str] = &[
    "Utility",
    "Appearance",
    "Chat",
    "Customisation",
    "Servers",
    "Media",
    "Emotes",
    "Notifications",
    "Shortcuts",
    "Voice",
    "Developers",
    "Friends",
    "Activity",
    "Roles",
    "Privacy",
    "Organisation",
    "Fun",
    "Accessibility",
    "Commands",
    "Console",
    "Reactions",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SelectChoice {
    pub label: &'static str,
    pub value: &'static str,
}

#[derive(Clone, Copy, Debug)]
pub enum SettingKind {
    Bool {
        default: bool,
    },
    Select {
        default: &'static str,
        options: &'static [SelectChoice],
    },
    String {
        default: &'static str,
        placeholder: &'static str,
    },
    Number {
        default: f64,
        min: f64,
        max: f64,
        step: f64,
        unit: &'static str,
    },
}

#[derive(Clone, Copy, Debug)]
pub struct SettingDef {
    pub key: &'static str,
    pub label: &'static str,
    pub description: &'static str,
    pub kind: SettingKind,
    pub requires_restart: bool,
}

#[derive(Clone, Copy, Debug)]
pub struct PluginSpec {
    /// Canonical Vencord plugin ID (e.g. `"clearURLs"`, `"messageLogger"`, `"fakeNitro"`).
    pub id: &'static str,
    /// Display name matching Vencord 1-to-1.
    pub name: &'static str,
    /// One-line description matching Vencord 1-to-1.
    pub description: &'static str,
    /// Original Vencord author list.
    pub authors: &'static [&'static str],
    /// Subset of [`ALL_PLUGIN_TAGS`].
    pub tags: &'static [&'static str],
    /// Core/required plugin shown in the `Required Plugins` section (cannot be disabled).
    pub required: bool,
    /// Hidden from the main plugin grid (e.g. internal `_api/*` dependency or hidden utility).
    pub hidden: bool,
    /// Whether toggling this plugin prompts the amber `Restart required!` banner.
    pub requires_restart: bool,
    /// Default enabled state for fresh installations.
    pub default_enabled: bool,
    /// IDs of `_api/*` or helper plugins auto-enabled when this plugin is active.
    pub dependencies: &'static [&'static str],
    /// Lazy native hook capabilities requested ONLY when this plugin is enabled.
    pub capabilities: HookCaps,
    /// Auto-rendered native Discord settings modal controls.
    pub settings: &'static [SettingDef],
}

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
}

// ---------------------------------------------------------------------------
// Shared Pure-Rust Helpers for Native Plugins
// ---------------------------------------------------------------------------

/// Parses a `#RGB`, `#RRGGBB`, `RRGGBB`, or `#RRGGBBAA` hex color string into [`Color`].
pub fn parse_hex_color(input: &str) -> Option<Color> {
    let s = input.trim().trim_start_matches('#');
    if !s.is_ascii() {
        return None;
    }
    match s.len() {
        3 => {
            let r = u8::from_str_radix(&s[0..1], 16).ok()? * 17;
            let g = u8::from_str_radix(&s[1..2], 16).ok()? * 17;
            let b = u8::from_str_radix(&s[2..3], 16).ok()? * 17;
            Some(Color::rgba(r, g, b, 255))
        }
        6 => {
            let r = u8::from_str_radix(&s[0..2], 16).ok()?;
            let g = u8::from_str_radix(&s[2..4], 16).ok()?;
            let b = u8::from_str_radix(&s[4..6], 16).ok()?;
            Some(Color::rgba(r, g, b, 255))
        }
        8 => {
            let r = u8::from_str_radix(&s[0..2], 16).ok()?;
            let g = u8::from_str_radix(&s[2..4], 16).ok()?;
            let b = u8::from_str_radix(&s[4..6], 16).ok()?;
            let a = u8::from_str_radix(&s[6..8], 16).ok()?;
            Some(Color::rgba(r, g, b, a))
        }
        _ => None,
    }
}

/// Converts HSL (`h` in `0..360`, `s`/`l` in `0..=100`) into opaque RGB [`Color`].
pub fn hsl_to_color(h: f64, s: f64, l: f64) -> Color {
    let h = h.rem_euclid(360.0);
    let s = (s / 100.0).clamp(0.0, 1.0);
    let l = (l / 100.0).clamp(0.0, 1.0);
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let x = c * (1.0 - ((h / 60.0) % 2.0 - 1.0).abs());
    let m = l - c / 2.0;
    let (r1, g1, b1) = if h < 60.0 {
        (c, x, 0.0)
    } else if h < 120.0 {
        (x, c, 0.0)
    } else if h < 180.0 {
        (0.0, c, x)
    } else if h < 240.0 {
        (0.0, x, c)
    } else if h < 300.0 {
        (x, 0.0, c)
    } else {
        (c, 0.0, x)
    };
    Color::rgba(
        ((r1 + m) * 255.0).round().clamp(0.0, 255.0) as u8,
        ((g1 + m) * 255.0).round().clamp(0.0, 255.0) as u8,
        ((b1 + m) * 255.0).round().clamp(0.0, 255.0) as u8,
        255,
    )
}

/// Generates a deterministic IRC-style color from a Discord user ID and optional seed string.
#[allow(dead_code)]
pub fn deterministic_irc_color(user_id: &str, seed: &str, saturation: f64, lightness: f64) -> Color {
    // FNV-1a 64-bit hash for crisp, deterministic hue distribution.
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for b in user_id.bytes().chain(b":" .iter().copied()).chain(seed.bytes()) {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    let hue = (hash % 360) as f64;
    hsl_to_color(hue, saturation, lightness)
}

/// Applies `transform` only to segments of `text` that lie outside fenced (```) and inline (`)
/// Markdown code spans, preventing accidental corruption of pasted code.
pub fn transform_outside_code<F>(text: &str, mut transform: F) -> String
where
    F: FnMut(&str) -> String,
{
    if text.is_empty() {
        return String::new();
    }
    let bytes = text.as_bytes();
    if !bytes.contains(&b'`') {
        return transform(text);
    }

    // Single linear pass to index all backtick runs by length (guarantees O(N) even on
    // pathological unmatched backtick sequences of varying lengths).
    let mut runs: Vec<(usize, usize)> = Vec::new();
    let mut by_len: std::collections::HashMap<usize, (Vec<usize>, usize)> =
        std::collections::HashMap::new();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'`' {
            let start = i;
            while i < bytes.len() && bytes[i] == b'`' {
                i += 1;
            }
            let len = i - start;
            let idx = runs.len();
            runs.push((start, len));
            by_len.entry(len).or_insert_with(|| (Vec::new(), 0)).0.push(idx);
        } else {
            i += 1;
        }
    }

    let mut out = String::with_capacity(text.len());
    let mut plain_start = 0usize;
    let mut r = 0usize;
    while r < runs.len() {
        let (start, ticks) = runs[r];
        let mut matched_close: Option<usize> = None;
        if let Some((indices, cursor)) = by_len.get_mut(&ticks) {
            while *cursor < indices.len() && indices[*cursor] <= r {
                *cursor += 1;
            }
            if *cursor < indices.len() {
                matched_close = Some(indices[*cursor]);
                *cursor += 1;
            }
        }
        if let Some(close_r) = matched_close {
            let (close_start, close_ticks) = runs[close_r];
            let end = close_start + close_ticks;
            if plain_start < start {
                out.push_str(&transform(&text[plain_start..start]));
            }
            out.push_str(&text[start..end]);
            plain_start = end;
            r = close_r + 1;
        } else {
            r += 1;
        }
    }

    if plain_start < text.len() {
        out.push_str(&transform(&text[plain_start..]));
    }
    out
}

/// Extracts a Discord snowflake's UTC creation timestamp in milliseconds since Unix epoch.
pub fn snowflake_timestamp_ms(id: &str) -> Option<u64> {
    let raw: u64 = id.trim().parse().ok()?;
    Some((raw >> 22) + 1_420_070_400_000)
}

/// Splits a comma/semicolon/newline-separated list setting into trimmed non-empty entries.
pub fn parse_id_list(raw: &str) -> Vec<&str> {
    raw.split(|c: char| c == ',' || c == ';' || c == '\n' || c.is_whitespace())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect()
}

/// Replaces every HTTP(S) URL inside `text` by passing it to `rewrite_url`.
/// Returns `Some(updated)` only when at least one URL changed.
pub fn rewrite_urls_in_text<F>(text: &str, mut rewrite_url: F) -> Option<String>
where
    F: FnMut(&str) -> Option<String>,
{
    let mut changed = false;
    let out = transform_outside_code(text, |chunk| {
        let mut res = String::with_capacity(chunk.len());
        let mut rest = chunk;
        while let Some(pos) = rest.find("http://").into_iter().chain(rest.find("https://")).min() {
            res.push_str(&rest[..pos]);
            let after = &rest[pos..];
            let end = after
                .find(|c: char| c.is_whitespace() || matches!(c, '<' | '>' | ')' | ']' | '"' | '\''))
                .unwrap_or(after.len());
            let mut url = &after[..end];
            let mut trailing = "";
            while let Some(last) = url.chars().last() {
                if matches!(last, '.' | ',' | ';' | '!' | '?') {
                    let split = url.len() - last.len_utf8();
                    trailing = &after[split..end];
                    url = &url[..split];
                } else {
                    break;
                }
            }
            if let Some(new_url) = rewrite_url(url) {
                if new_url != url {
                    changed = true;
                }
                res.push_str(&new_url);
            } else {
                res.push_str(url);
            }
            res.push_str(trailing);
            rest = &after[end..];
        }
        res.push_str(rest);
        res
    });
    if changed { Some(out) } else { None }
}

/// Helper to read & mutate `msg["content"]` safely on a Discord JSON message object.
pub fn mutate_json_content<F>(msg: &mut serde_json::Value, mut f: F) -> bool
where
    F: FnMut(&str) -> Option<String>,
{
    let Some(content) = msg.get("content").and_then(|v| v.as_str()) else {
        return false;
    };
    let Some(updated) = f(content) else {
        return false;
    };
    if updated == content {
        return false;
    }
    if let Some(obj) = msg.as_object_mut() {
        obj.insert("content".to_owned(), serde_json::Value::String(updated));
        true
    } else {
        false
    }
}

/// Strips a query parameter set from a URL cleanly (preserves path, remaining params, and fragment).
pub fn filter_url_query_params<F>(url: &str, mut should_drop: F) -> Option<String>
where
    F: FnMut(&str) -> bool,
{
    let (before_frag, frag) = match url.find('#') {
        Some(f) => (&url[..f], &url[f..]),
        None => (url, ""),
    };
    let q_pos = before_frag.find('?')?;
    let (base, after_q) = before_frag.split_at(q_pos);
    let query = &after_q[1..];
    let mut kept = Vec::new();
    let mut dropped = false;
    for pair in query.split('&') {
        if pair.is_empty() {
            continue;
        }
        let key = pair.split('=').next().unwrap_or("");
        if should_drop(key) {
            dropped = true;
        } else {
            kept.push(pair);
        }
    }
    if !dropped {
        return None;
    }
    let mut rebuilt = String::with_capacity(url.len());
    rebuilt.push_str(base);
    if !kept.is_empty() {
        rebuilt.push('?');
        rebuilt.push_str(&kept.join("&"));
    }
    rebuilt.push_str(frag);
    Some(rebuilt)
}
