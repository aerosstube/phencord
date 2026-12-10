use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::Read as _;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{OnceLock, RwLock};

use anyhow::Result;
use phencord_common::{PhencordConfig, PhencordPaths};
use phencord_sigscan::ManaThemeSigs;
use serde::{Deserialize, Serialize};

use crate::color::Color;
use crate::css::{parse_theme_css, ParsedTheme, ThemeMode};

type SemanticGetMutFn = unsafe extern "C" fn(*mut u8, *const u8, usize) -> *mut u32;

/// Maximum `.theme.css` / `quickcss.css` file size (2 MiB).
const MAX_CSS_BYTES: u64 = 2 * 1024 * 1024;

fn read_css_bounded(path: &Path) -> Result<String> {
    let pre_meta = fs::metadata(path)?;
    if !pre_meta.is_file() {
        anyhow::bail!("CSS path is not a regular file: {}", path.display());
    }
    let file = File::open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() {
        anyhow::bail!("CSS path is not a regular file: {}", path.display());
    }
    if meta.len() > MAX_CSS_BYTES {
        anyhow::bail!(
            "CSS file {} exceeds 2 MiB limit ({} bytes)",
            path.display(),
            meta.len()
        );
    }
    let mut buf = Vec::with_capacity((meta.len() as usize).min(256 * 1024));
    file.take(MAX_CSS_BYTES + 1).read_to_end(&mut buf)?;
    if buf.len() as u64 > MAX_CSS_BYTES {
        anyhow::bail!("CSS file {} exceeds 2 MiB limit", path.display());
    }
    String::from_utf8(buf)
        .map_err(|e| anyhow::anyhow!("CSS file {} is not valid UTF-8: {e}", path.display()))
}

fn semantic_ptr_in_bounds(table_ptr: *mut u8, table_bytes: usize, ptr: *mut u32) -> bool {
    if table_ptr.is_null() || ptr.is_null() {
        return false;
    }
    let start = table_ptr as usize;
    let p = ptr as usize;
    if p < start || !(p - start).is_multiple_of(4) {
        return false;
    }
    if table_bytes == 0 {
        return true;
    }
    if table_bytes < 4 {
        return false;
    }
    let Some(end) = start.checked_add(table_bytes) else {
        return false;
    };
    let Some(p_end) = p.checked_add(4) else {
        return false;
    };
    p_end <= end
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ThemeStateSnapshot {
    pub active_theme: Option<String>,
    pub theme_name: Option<String>,
    pub token_count: usize,
    pub backdrop_drawn: bool,
    pub get_mut_verified: bool,
}

/// Global runtime state of the Phencord theming engine.
pub struct ThemeEngine {
    active_file: RwLock<Option<String>>,
    parsed: RwLock<Option<ParsedTheme>>,
    /// Per-plugin live CSS rules injected by enabled native plugins.
    plugin_css: RwLock<BTreeMap<String, String>>,
    /// Pre-parsed semantic color tokens derived once per `set_plugin_css` call (never re-parsed per frame).
    plugin_css_tokens: RwLock<BTreeMap<String, BTreeMap<String, Color>>>,
    /// Per-plugin explicit `SemanticColors` token overrides injected by enabled native plugins.
    plugin_tokens: RwLock<BTreeMap<String, BTreeMap<String, Color>>>,
    backdrop_drawn: AtomicBool,
    get_mut_fn: OnceLock<SemanticGetMutFn>,
    get_mut_verified: AtomicBool,
    semantic_table_bytes: AtomicUsize,
}

static ENGINE: OnceLock<ThemeEngine> = OnceLock::new();

impl ThemeEngine {
    pub fn global() -> &'static Self {
        ENGINE.get_or_init(|| Self {
            active_file: RwLock::new(None),
            parsed: RwLock::new(None),
            plugin_css: RwLock::new(BTreeMap::new()),
            plugin_css_tokens: RwLock::new(BTreeMap::new()),
            plugin_tokens: RwLock::new(BTreeMap::new()),
            backdrop_drawn: AtomicBool::new(false),
            get_mut_fn: OnceLock::new(),
            get_mut_verified: AtomicBool::new(false),
            semantic_table_bytes: AtomicUsize::new(0),
        })
    }

    /// Registers or replaces live CSS contributed by an enabled native plugin.
    /// Parses any embedded CSS custom properties once upfront so frame hot-paths stay O(1).
    pub fn set_plugin_css(&self, plugin_id: &str, css: &str) {
        if css.trim().is_empty() {
            self.remove_plugin_css(plugin_id);
            return;
        }
        let parsed = parse_theme_css(css, ThemeMode::Dark);
        if let Ok(mut map) = self.plugin_css.write() {
            map.insert(plugin_id.to_owned(), css.to_owned());
        }
        if let Ok(mut tok) = self.plugin_css_tokens.write() {
            if parsed.semantic_colors.is_empty() {
                tok.remove(plugin_id);
            } else {
                tok.insert(plugin_id.to_owned(), parsed.semantic_colors);
            }
        }
    }

    /// Removes any live CSS previously contributed by `plugin_id`.
    pub fn remove_plugin_css(&self, plugin_id: &str) {
        if let Ok(mut map) = self.plugin_css.write() {
            map.remove(plugin_id);
        }
        if let Ok(mut tok) = self.plugin_css_tokens.write() {
            tok.remove(plugin_id);
        }
    }

    /// Registers or replaces explicit `SemanticColors` overrides contributed by an enabled native plugin.
    pub fn set_plugin_tokens(&self, plugin_id: &str, tokens: BTreeMap<String, Color>) {
        if let Ok(mut map) = self.plugin_tokens.write() {
            if tokens.is_empty() {
                map.remove(plugin_id);
            } else {
                map.insert(plugin_id.to_owned(), tokens);
            }
        }
    }

    /// Removes any explicit `SemanticColors` overrides previously contributed by `plugin_id`.
    pub fn remove_plugin_tokens(&self, plugin_id: &str) {
        if let Ok(mut map) = self.plugin_tokens.write() {
            map.remove(plugin_id);
        }
    }

    /// Clears all dynamic plugin CSS and semantic color overrides (used on disable/reset/tests).
    pub fn clear_plugin_overrides(&self) {
        if let Ok(mut map) = self.plugin_css.write() {
            map.clear();
        }
        if let Ok(mut map) = self.plugin_css_tokens.write() {
            map.clear();
        }
        if let Ok(mut map) = self.plugin_tokens.write() {
            map.clear();
        }
    }

    /// Returns the number of active plugins currently contributing CSS or semantic tokens.
    pub fn plugin_override_count(&self) -> usize {
        let mut ids = std::collections::BTreeSet::new();
        if let Ok(map) = self.plugin_css.read() {
            ids.extend(map.keys().cloned());
        }
        if let Ok(map) = self.plugin_tokens.read() {
            ids.extend(map.keys().cloned());
        }
        ids.len()
    }

    /// Updates whether the native backdrop renderer has successfully drawn a frame.
    /// When `false`, translucent background tokens automatically fall back to opaque (`a=255`).
    pub fn set_backdrop_drawn(&self, drawn: bool) {
        self.backdrop_drawn.store(drawn, Ordering::Release);
    }

    pub fn is_backdrop_drawn(&self) -> bool {
        self.backdrop_drawn.load(Ordering::Acquire)
    }

    /// Reloads the active `.theme.css` file (and optional `quickcss.css`) from disk according to `cfg`.
    pub fn reload_from_config(
        &self,
        paths: &PhencordPaths,
        cfg: &PhencordConfig,
    ) -> Result<Option<ParsedTheme>> {
        let mut combined_css = String::new();
        let mut active_name = cfg.active_theme.clone();

        if let Some(ref filename) = cfg.active_theme {
            if let Some(full_path) = paths.resolve_contained(&format!("themes/{filename}")) {
                if full_path.exists() {
                    combined_css.push_str(&read_css_bounded(&full_path)?);
                    combined_css.push('\n');
                } else {
                    log::warn!("active theme {} does not exist on disk", full_path.display());
                    active_name = None;
                }
            } else {
                anyhow::bail!("invalid theme filename: {filename}");
            }
        }

        if cfg.custom_css_enabled {
            let quickcss = paths.root.join("quickcss.css");
            if quickcss.exists() {
                match read_css_bounded(&quickcss) {
                    Ok(extra) => {
                        combined_css.push_str(&extra);
                        combined_css.push('\n');
                    }
                    Err(e) => {
                        log::warn!("skipping quickcss.css: {e}");
                    }
                }
            }
        }

        if combined_css.trim().is_empty() {
            if let Ok(mut f) = self.active_file.write() {
                *f = None;
            }
            if let Ok(mut p) = self.parsed.write() {
                *p = None;
            }
            return Ok(None);
        }

        let parsed = parse_theme_css(&combined_css, ThemeMode::Dark);
        log::info!(
            "loaded theme '{}' ({} semantic tokens, translucent={})",
            if !parsed.meta.name.is_empty() {
                parsed.meta.name.as_str()
            } else {
                active_name.as_deref().unwrap_or("QuickCSS")
            },
            parsed.semantic_colors.len(),
            parsed.wants_translucent_backdrop()
        );

        if let Ok(mut f) = self.active_file.write() {
            *f = active_name;
        }
        if let Ok(mut p) = self.parsed.write() {
            *p = Some(parsed.clone());
        }
        Ok(Some(parsed))
    }

    /// Self-tests Discord's `SemanticColors::get_mut` against a scratch buffer before ever
    /// mutating live Discord theme state.
    ///
    /// # Safety
    /// `base_live` must be the live base virtual address of the Discord Phoenix image.
    pub unsafe fn bind_and_selftest(&self, base_live: usize, sigs: &ManaThemeSigs) -> bool {
        let Some(rva) = sigs.semantic_get_mut_rva else {
            log::warn!("themes: SemanticColors::get_mut RVA missing");
            return false;
        };
        let addr = base_live.wrapping_add(rva as usize);
        let get_mut: SemanticGetMutFn = unsafe { std::mem::transmute(addr) };

        // Scratch table large enough for any SemanticColors table (16 KiB = 4096 u32 tokens).
        let mut scratch = vec![0u32; 4096];
        let base_ptr = scratch.as_mut_ptr().cast::<u8>();
        let probe = b"background-base-low";

        let slot = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| unsafe {
            get_mut(base_ptr, probe.as_ptr(), probe.len())
        }));

        match slot {
            Ok(ptr) if !ptr.is_null() => {
                let start = base_ptr as usize;
                let end = start + scratch.len() * 4;
                let p = ptr as usize;
                if p >= start && p + 4 <= end && (p - start).is_multiple_of(4) {
                    let _ = self.get_mut_fn.set(get_mut);
                    self.semantic_table_bytes
                        .store(sigs.semantic_table_bytes, Ordering::Release);
                    self.get_mut_verified.store(true, Ordering::Release);
                    log::info!(
                        "themes: SemanticColors::get_mut self-test passed (offset +{:#x}, table={} bytes)",
                        p - start,
                        sigs.semantic_table_bytes
                    );
                    return true;
                }
                log::warn!("themes: SemanticColors::get_mut returned out-of-bounds pointer {p:#x}");
            }
            Ok(_) => log::warn!("themes: SemanticColors::get_mut returned null for probe token"),
            Err(_) => log::error!("themes: SemanticColors::get_mut panicked during self-test"),
        }
        false
    }

    /// Computes effective RGBA palette respecting the `backdrop_drawn` safety gate,
    /// merging active `.theme.css` / QuickCSS with live enabled plugin CSS and semantic overrides.
    pub fn effective_palette(&self, surface_opacity_override: Option<f32>) -> BTreeMap<String, Color> {
        let allow_alpha = self.is_backdrop_drawn();
        let mut merged = BTreeMap::new();

        if let Ok(guard) = self.parsed.read() {
            if let Some(ref theme) = *guard {
                for (token, &color) in &theme.semantic_colors {
                    merged.insert(token.clone(), color);
                }
            }
        }

        if let Ok(pcss) = self.plugin_css_tokens.read() {
            for tokens in pcss.values() {
                for (token, &color) in tokens {
                    merged.insert(token.clone(), color);
                }
            }
        }

        if let Ok(ptok) = self.plugin_tokens.read() {
            for tokens in ptok.values() {
                for (token, &color) in tokens {
                    merged.insert(token.clone(), color);
                }
            }
        }

        let mut out = BTreeMap::new();
        for (token, color) in merged {
            let mut effective = color;
            let is_surface = token.starts_with("background-")
                || token.starts_with("bg-")
                || token.starts_with("card-background-")
                || token.starts_with("modal-")
                || token.starts_with("surface-")
                || matches!(
                    token.as_str(),
                    "channeltextarea-background" | "input-background"
                );
            if is_surface {
                if !allow_alpha {
                    // Never leave Discord transparent onto the desktop when backdrop is not active.
                    effective = effective.with_alpha(255);
                } else if let Some(op) = surface_opacity_override.filter(|v| v.is_finite()) {
                    let max_a = (op.clamp(0.05, 1.0) * 255.0).round() as u8;
                    effective = effective.with_alpha(effective.a.min(max_a));
                }
            }
            out.insert(token, effective);
        }
        out
    }

    /// Returns `true` if a custom `.theme.css`, QuickCSS, or any enabled plugin actually has
    /// resolved `SemanticColors` tokens to patch (layout-only CSS returns `false` to keep
    /// `ManaTheme` lookups on the lock-free fast path).
    pub fn has_active_tokens(&self) -> bool {
        let theme_has = self
            .parsed
            .read()
            .ok()
            .and_then(|g| g.as_ref().map(|t| !t.semantic_colors.is_empty()))
            .unwrap_or(false);
        if theme_has {
            return true;
        }
        let ptok_has = self
            .plugin_tokens
            .read()
            .ok()
            .is_some_and(|m| m.values().any(|t| !t.is_empty()));
        if ptok_has {
            return true;
        }
        self.plugin_css_tokens
            .read()
            .ok()
            .is_some_and(|m| m.values().any(|t| !t.is_empty()))
    }

    /// Resolves the byte offset of a `SemanticColors` token by probing Discord's self-tested
    /// `get_mut` against a local scratch buffer (never touches live Discord memory).
    pub fn token_offset(&self, name: &str) -> Option<usize> {
        if !self.get_mut_verified.load(Ordering::Acquire) {
            return None;
        }
        let &get_mut = self.get_mut_fn.get()?;
        let mut scratch = vec![0u32; 4096];
        let base_ptr = scratch.as_mut_ptr().cast::<u8>();
        let ptr = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| unsafe {
            get_mut(base_ptr, name.as_ptr(), name.len())
        }))
        .ok()?;
        if ptr.is_null() {
            return None;
        }
        let start = base_ptr as usize;
        let end = start + scratch.len() * 4;
        let p = ptr as usize;
        if p >= start && p + 4 <= end && (p - start).is_multiple_of(4) {
            Some(p - start)
        } else {
            None
        }
    }

    /// Applies the effective theme palette onto a live `SemanticColors` table buffer using
    /// the self-tested `SemanticColors::get_mut` function.
    ///
    /// When `backdrop_surface_opacity` is `Some(op)` AND `is_backdrop_drawn()` is true,
    /// Discord's main background surface tokens are also made translucent (even if no custom
    /// `.theme.css` is active) so the GPU wallpaper layer shows through cleanly.
    ///
    /// # Safety
    /// `table_ptr` must point to an owned, mutable `SemanticColors` table buffer.
    pub unsafe fn apply_to_semantic_table(
        &self,
        table_ptr: *mut u8,
        backdrop_surface_opacity: Option<f32>,
    ) -> usize {
        if table_ptr.is_null() || !self.get_mut_verified.load(Ordering::Acquire) {
            return 0;
        }
        let Some(&get_mut) = self.get_mut_fn.get() else {
            return 0;
        };
        let table_bytes = self.semantic_table_bytes.load(Ordering::Acquire);
        let mut applied = 0usize;

        // 1. If a wallpaper backdrop is active & drawn, reduce alpha of core canvas surfaces
        //    so the Metal/GPU wallpaper shines through even with Discord's default dark theme.
        if self.is_backdrop_drawn() {
            if let Some(op) = backdrop_surface_opacity.filter(|v| v.is_finite()) {
                let max_a = (op.clamp(0.08, 1.0) * 255.0).round() as u8;
                const BACKDROP_SURFACES: &[&str] = &[
                    "background-base-low",
                    "background-base-lower",
                    "background-base-lowest",
                    "background-surface-high",
                    "background-surface-higher",
                    "background-surface-highest",
                    "bg-base-primary",
                    "bg-base-secondary",
                    "bg-base-tertiary",
                    "background-primary",
                    "background-secondary",
                    "background-tertiary",
                    "channeltextarea-background",
                ];
                for &tok in BACKDROP_SURFACES {
                    let ptr = unsafe { get_mut(table_ptr, tok.as_ptr(), tok.len()) };
                    if semantic_ptr_in_bounds(table_ptr, table_bytes, ptr) {
                        let cur = unsafe { ptr.read() };
                        let cur_a = (cur & 0xff) as u8;
                        let new_a = cur_a.min(max_a);
                        unsafe { ptr.write((cur & 0xffff_ff00) | u32::from(new_a)) };
                        applied += 1;
                    }
                }
            }
        }

        // 2. Apply explicit `.theme.css` / QuickCSS semantic color overrides on top.
        let palette = self.effective_palette(backdrop_surface_opacity);
        for (token, color) in palette {
            let ptr = unsafe { get_mut(table_ptr, token.as_ptr(), token.len()) };
            if semantic_ptr_in_bounds(table_ptr, table_bytes, ptr) {
                unsafe {
                    ptr.write(color.to_rgba_u32());
                }
                applied += 1;
            }
        }
        applied
    }

    pub fn snapshot(&self) -> ThemeStateSnapshot {
        let active_theme = self.active_file.read().ok().and_then(|g| g.clone());
        let (theme_name, token_count) = self
            .parsed
            .read()
            .ok()
            .and_then(|g| {
                g.as_ref()
                    .map(|t| (Some(t.meta.name.clone()), t.semantic_colors.len()))
            })
            .unwrap_or((None, 0));

        ThemeStateSnapshot {
            active_theme,
            theme_name,
            token_count,
            backdrop_drawn: self.is_backdrop_drawn(),
            get_mut_verified: self.get_mut_verified.load(Ordering::Acquire),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opaque_fallback_protects_surfaces_when_backdrop_not_drawn() {
        let eng = ThemeEngine {
            active_file: RwLock::new(Some("glass.theme.css".to_owned())),
            parsed: RwLock::new(Some(parse_theme_css(
                ":root { --background-primary: rgba(18, 20, 28, 0.5); }",
                ThemeMode::Dark,
            ))),
            plugin_css: RwLock::new(BTreeMap::new()),
            plugin_css_tokens: RwLock::new(BTreeMap::new()),
            plugin_tokens: RwLock::new(BTreeMap::new()),
            backdrop_drawn: AtomicBool::new(false),
            get_mut_fn: OnceLock::new(),
            get_mut_verified: AtomicBool::new(false),
            semantic_table_bytes: AtomicUsize::new(0),
        };

        let pal_opaque = eng.effective_palette(None);
        assert_eq!(pal_opaque["background-base-low"].a, 255);

        eng.set_backdrop_drawn(true);
        let pal_trans = eng.effective_palette(None);
        assert_eq!(pal_trans["background-base-low"].a, 128);

        // Plugin dynamic CSS & semantic tokens merge live and revert cleanly on disable.
        eng.set_plugin_css("clientTheme", ":root { --brand-experiment: #ff5500; }");
        assert_eq!(eng.plugin_override_count(), 1);
        let pal_with_plugin = eng.effective_palette(None);
        assert_eq!(
            pal_with_plugin.get("background-brand").copied(),
            Some(Color::rgba(0xff, 0x55, 0x00, 255))
        );
        eng.remove_plugin_css("clientTheme");
        assert_eq!(eng.plugin_override_count(), 0);
    }

    unsafe extern "C" fn mock_get_mut(base: *mut u8, name: *const u8, len: usize) -> *mut u32 {
        let tok = unsafe { std::slice::from_raw_parts(name, len) };
        if tok == b"background-base-low" {
            base.cast::<u32>()
        } else if tok == b"background-brand" {
            // Deliberately out-of-bounds pointer past a 16-byte table.
            unsafe { base.add(64).cast::<u32>() }
        } else {
            std::ptr::null_mut()
        }
    }

    #[test]
    fn apply_to_semantic_table_checks_null_and_bounds() {
        let eng = ThemeEngine {
            active_file: RwLock::new(None),
            parsed: RwLock::new(Some(parse_theme_css(
                ":root { --background-primary: #112233; --brand-500: #abcdef; }",
                ThemeMode::Dark,
            ))),
            plugin_css: RwLock::new(BTreeMap::new()),
            plugin_css_tokens: RwLock::new(BTreeMap::new()),
            plugin_tokens: RwLock::new(BTreeMap::new()),
            backdrop_drawn: AtomicBool::new(false),
            get_mut_fn: OnceLock::new(),
            get_mut_verified: AtomicBool::new(true),
            semantic_table_bytes: AtomicUsize::new(16),
        };
        let _ = eng.get_mut_fn.set(mock_get_mut);

        // Null table pointer must be rejected safely.
        assert_eq!(unsafe { eng.apply_to_semantic_table(std::ptr::null_mut(), None) }, 0);

        // Only in-bounds slot 0 is written; OOB `background-brand` pointer (+64) is ignored.
        let mut table = [0u32; 4];
        let applied = unsafe {
            eng.apply_to_semantic_table(table.as_mut_ptr().cast::<u8>(), None)
        };
        assert_eq!(applied, 1);
        assert_eq!(table[0], Color::rgba(0x11, 0x22, 0x33, 255).to_rgba_u32());
    }

    #[test]
    fn reload_rejects_oversized_css_file() {
        let tmp = std::env::temp_dir().join(format!("phencord-theme-size-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        let paths = PhencordPaths::from_root(tmp.clone());
        paths.ensure_dirs().unwrap();
        let big = vec![b'a'; (MAX_CSS_BYTES as usize) + 64];
        fs::write(paths.themes_dir.join("huge.theme.css"), &big).unwrap();

        let eng = ThemeEngine {
            active_file: RwLock::new(None),
            parsed: RwLock::new(None),
            plugin_css: RwLock::new(BTreeMap::new()),
            plugin_css_tokens: RwLock::new(BTreeMap::new()),
            plugin_tokens: RwLock::new(BTreeMap::new()),
            backdrop_drawn: AtomicBool::new(false),
            get_mut_fn: OnceLock::new(),
            get_mut_verified: AtomicBool::new(false),
            semantic_table_bytes: AtomicUsize::new(0),
        };
        let cfg = PhencordConfig {
            active_theme: Some("huge.theme.css".to_owned()),
            ..Default::default()
        };
        assert!(eng.reload_from_config(&paths, &cfg).is_err());

        let _ = fs::remove_dir_all(&tmp);
    }
}
