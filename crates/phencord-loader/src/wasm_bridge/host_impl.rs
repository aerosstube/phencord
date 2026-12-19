//! [`HostBackend`] implementation bridging granted WASM imports to Phencord loader services.

#![forbid(unsafe_code)]

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, OnceLock, PoisonError, RwLock};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use phencord_common::{PhencordConfig, PhencordPaths};
use phencord_sdk::types::{
    HostError, LogLevel, NarratorUtterance, ThemeToken, UiBadge, UiMenuItem, UiPanelItem,
};
use phencord_themes::color::parse_css_color;
use phencord_themes::Color;
use phencord_wasm_host::HostBackend;
#[cfg(any(target_os = "macos", target_os = "windows", test))]
use phencord_wasm_host::MAX_TEXT_BYTES;

use super::host_ui::{ThemeOwners, UiDescriptors};
#[cfg(any(target_os = "macos", target_os = "windows", test))]
use super::host_ui::validate_opt_id;
use super::store;
use super::voice_hooks;

#[cfg(test)]
pub(crate) use super::host_ui::{
    reset_theme_notify_count_for_tests, theme_notify_count_for_tests, wasm_theme_key,
};

static MONOTONIC_START: OnceLock<Instant> = OnceLock::new();

/// Returns monotonic host elapsed milliseconds since first bridge clock access.
pub(crate) fn monotonic_now_ms() -> u64 {
    let start = MONOTONIC_START.get_or_init(Instant::now);
    Instant::now()
        .saturating_duration_since(*start)
        .as_millis()
        .min(u128::from(u64::MAX)) as u64
}

fn unix_now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        .min(u128::from(u64::MAX)) as u64
}

type StoreCacheEntry = Result<BTreeMap<String, String>, HostError>;
type StoreCacheMap = BTreeMap<String, StoreCacheEntry>;

/// Trusted loader backend implementing [`HostBackend`] for all active WASM plugins.
///
/// Per-plugin KV stores are preloaded into `store_cache` strictly off hot hooks so `store_load`
/// performs zero synchronous disk I/O during message, voice, or gateway callbacks.
pub(crate) struct LoaderHostBackend {
    config: Arc<RwLock<Arc<PhencordConfig>>>,
    store_paths: RwLock<Option<PhencordPaths>>,
    store_cache: Mutex<StoreCacheMap>,
    ui_descriptors: Mutex<UiDescriptors>,
    theme_owners: ThemeOwners,
    narrator_users: Mutex<BTreeSet<String>>,
}

impl LoaderHostBackend {
    pub(crate) fn new(config: Arc<RwLock<Arc<PhencordConfig>>>) -> Self {
        Self {
            config,
            store_paths: RwLock::new(None),
            store_cache: Mutex::new(BTreeMap::new()),
            ui_descriptors: Mutex::new(UiDescriptors::default()),
            theme_owners: ThemeOwners::default(),
            narrator_users: Mutex::new(BTreeSet::new()),
        }
    }

    pub(crate) fn set_paths(&self, paths: &PhencordPaths) {
        if let Ok(mut guard) = self.store_paths.write() {
            *guard = Some(paths.clone());
        }
    }

    /// Preloads KV stores from disk off hot hooks for plugins holding `Grant::LocalStore`.
    ///
    /// Active instances and plugins with pending debounced writes keep their in-memory cache so
    /// live writes are never clobbered by stale disk contents.
    pub(crate) fn preload_stores(&self, store_ids: &BTreeSet<String>, active_ids: &BTreeSet<String>) {
        let Some(paths) = self.store_paths.read().ok().and_then(|g| g.clone()) else {
            return;
        };
        for id in store_ids {
            let keep_ram = {
                let cache = self.store_cache.lock().unwrap_or_else(PoisonError::into_inner);
                cache.contains_key(id)
                    && (active_ids.contains(id) || store::has_pending_write(&paths, id))
            };
            if keep_ram {
                continue;
            }
            let loaded = store::load_store_file_from(&paths, id);
            if let Err(ref err) = loaded {
                log::warn!("wasm_plugins: store preload failed for `{id}`: {err}");
            }
            self.store_cache
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .insert(id.clone(), loaded);
        }
    }

    #[cfg(test)]
    pub(crate) fn preload_store_for_tests(&self, paths: &PhencordPaths, plugin_id: &str) {
        self.set_paths(paths);
        let loaded = store::load_store_file_from(paths, plugin_id);
        self.store_cache
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(plugin_id.to_owned(), loaded);
    }

    #[cfg(test)]
    pub(crate) fn descriptor_counts(&self, plugin_id: &str) -> (usize, usize, usize) {
        self.ui_descriptors
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .counts(plugin_id)
    }

    fn read_setting<T>(&self, f: impl FnOnce(&PhencordConfig) -> Option<T>) -> Option<T> {
        let cfg = self.config.read().ok()?;
        f(&cfg)
    }
}

impl HostBackend for LoaderHostBackend {
    fn log(&self, plugin_id: &str, level: LogLevel, message: &str) {
        match level {
            LogLevel::Trace => log::trace!("wasm[{plugin_id}]: {message}"),
            LogLevel::Debug => log::debug!("wasm[{plugin_id}]: {message}"),
            LogLevel::Info => log::info!("wasm[{plugin_id}]: {message}"),
            LogLevel::Warn => log::warn!("wasm[{plugin_id}]: {message}"),
            LogLevel::Error => log::error!("wasm[{plugin_id}]: {message}"),
        }
    }

    fn now_ms(&self) -> u64 {
        monotonic_now_ms()
    }

    fn unix_ms(&self) -> u64 {
        unix_now_ms()
    }

    fn get_setting_bool(&self, plugin_id: &str, key: &str) -> Option<bool> {
        self.read_setting(|cfg| cfg.plugin_settings.get(plugin_id)?.get(key)?.as_bool())
    }

    fn get_setting_string(&self, plugin_id: &str, key: &str) -> Option<String> {
        self.read_setting(|cfg| {
            cfg.plugin_settings
                .get(plugin_id)?
                .get(key)?
                .as_str()
                .map(str::to_owned)
        })
    }

    fn get_setting_number(&self, plugin_id: &str, key: &str) -> Option<f64> {
        self.read_setting(|cfg| {
            cfg.plugin_settings
                .get(plugin_id)?
                .get(key)?
                .as_f64()
                .filter(|v| v.is_finite())
        })
    }

    fn store_load(&self, plugin_id: &str) -> Result<BTreeMap<String, String>, HostError> {
        // Strictly RAM-only: zero filesystem I/O allowed during hot hooks.
        self.store_cache
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(plugin_id)
            .cloned()
            .unwrap_or(Err(HostError::Unavailable))
    }

    fn store_save_async(
        &self,
        plugin_id: &str,
        entries: BTreeMap<String, String>,
    ) -> Result<(), HostError> {
        store::validate_store_entries(&entries)?;
        {
            let cache = self.store_cache.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(Err(err)) = cache.get(plugin_id) {
                return Err(*err);
            }
        }
        let Some(paths) = self.store_paths.read().ok().and_then(|g| g.clone()) else {
            return Err(HostError::Unavailable);
        };
        store::enqueue_async_store_write(&paths, plugin_id, entries.clone())?;
        self.store_cache
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(plugin_id.to_owned(), Ok(entries));
        Ok(())
    }

    fn current_user_id(&self) -> Result<Option<String>, HostError> {
        Ok(crate::plugins::api::current_user_id().map(|id| id.to_string()))
    }

    fn is_own_account(&self, user_id: &str) -> Result<bool, HostError> {
        let Some(id) = user_id.trim().parse::<u64>().ok() else {
            return Ok(false);
        };
        Ok(crate::plugins::api::is_own_account(id))
    }

    fn is_foreign_user(&self, user_id: &str) -> Result<bool, HostError> {
        let Some(id) = user_id.trim().parse::<u64>().ok() else {
            return Ok(false);
        };
        Ok(crate::plugins::api::is_foreign_user(id))
    }

    fn active_channel_id(&self) -> Result<Option<String>, HostError> {
        Ok(None)
    }

    fn active_guild_id(&self) -> Result<Option<String>, HostError> {
        Ok(None)
    }

    fn emit_local_notice(
        &self,
        _plugin_id: &str,
        _channel_id: &str,
        _body: &str,
    ) -> Result<(), HostError> {
        Err(HostError::Unavailable)
    }

    fn set_call_idle_policy(
        &self,
        plugin_id: &str,
        suppress_dm_disconnect: bool,
        suppress_afk_move: bool,
    ) -> Result<(), HostError> {
        voice_hooks::set_call_idle_policy(plugin_id, suppress_dm_disconnect, suppress_afk_move);
        Ok(())
    }

    fn set_notification_volume_scale(
        &self,
        plugin_id: &str,
        scale: Option<f32>,
    ) -> Result<(), HostError> {
        voice_hooks::set_notification_volume_scale(plugin_id, scale);
        #[cfg(not(test))]
        crate::plugin_bus::sync_mac_notifications();
        Ok(())
    }

    fn set_volume_boost(&self, plugin_id: &str, multiplier: Option<f64>) -> Result<(), HostError> {
        voice_hooks::set_volume_boost(plugin_id, multiplier);
        Ok(())
    }

    fn os_double_click_ms(&self) -> Result<Option<u64>, HostError> {
        Ok(voice_hooks::os_double_click_ms())
    }

    fn request_streamer_mode(&self, plugin_id: &str, enable: bool) -> Result<(), HostError> {
        voice_hooks::request_streamer_mode(plugin_id, enable);
        Ok(())
    }

    fn narrator_speak(
        &self,
        plugin_id: &str,
        utterance: &NarratorUtterance,
    ) -> Result<(), HostError> {
        #[cfg(all(not(any(target_os = "macos", target_os = "windows")), not(test)))]
        {
            let _ = (plugin_id, utterance);
            Err(HostError::Unavailable)
        }
        #[cfg(any(target_os = "macos", target_os = "windows", test))]
        {
            if utterance.text.is_empty() || utterance.text.len() > MAX_TEXT_BYTES {
                return Err(HostError::LimitExceeded);
            }
            validate_opt_id(utterance.voice.as_deref())?;
            if !utterance.volume.is_finite() || !utterance.rate.is_finite() {
                return Err(HostError::InvalidArgument);
            }
            self.narrator_users
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .insert(plugin_id.to_owned());
            crate::narrator::speak(crate::plugins::voice_audio::NarratorUtterance {
                text: utterance.text.clone(),
                voice: utterance.voice.clone(),
                volume: utterance.volume,
                rate: utterance.rate,
            });
            Ok(())
        }
    }

    fn narrator_stop(&self, plugin_id: &str) -> Result<(), HostError> {
        #[cfg(all(not(any(target_os = "macos", target_os = "windows")), not(test)))]
        {
            let _ = plugin_id;
            Err(HostError::Unavailable)
        }
        #[cfg(any(target_os = "macos", target_os = "windows", test))]
        {
            let _ = plugin_id;
            crate::narrator::stop();
            Ok(())
        }
    }

    fn show_toast(&self, _plugin_id: &str, title: &str, body: &str) -> Result<(), HostError> {
        #[cfg(not(test))]
        phencord_backdrop::toast::show_update_toast(title, body);
        #[cfg(test)]
        let _ = (title, body);
        Ok(())
    }

    fn upsert_badge(&self, plugin_id: &str, badge: &UiBadge) -> Result<(), HostError> {
        self.ui_descriptors
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .upsert_badge(plugin_id, badge)
    }

    fn remove_badge(&self, plugin_id: &str, id: &str) -> Result<(), HostError> {
        self.ui_descriptors
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove_badge(plugin_id, id);
        Ok(())
    }

    fn upsert_panel_item(&self, plugin_id: &str, item: &UiPanelItem) -> Result<(), HostError> {
        self.ui_descriptors
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .upsert_panel_item(plugin_id, item)
    }

    fn remove_panel_item(&self, plugin_id: &str, id: &str) -> Result<(), HostError> {
        self.ui_descriptors
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove_panel_item(plugin_id, id);
        Ok(())
    }

    fn register_menu_item(&self, plugin_id: &str, item: &UiMenuItem) -> Result<(), HostError> {
        self.ui_descriptors
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .register_menu_item(plugin_id, item)
    }

    fn unregister_menu_item(&self, plugin_id: &str, id: &str) -> Result<(), HostError> {
        self.ui_descriptors
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .unregister_menu_item(plugin_id, id);
        Ok(())
    }

    fn set_css(&self, plugin_id: &str, css: &str) -> Result<(), HostError> {
        self.theme_owners.set_css(plugin_id, css);
        Ok(())
    }

    fn clear_css(&self, plugin_id: &str) -> Result<(), HostError> {
        self.theme_owners.clear_css(plugin_id);
        Ok(())
    }

    fn set_semantic_tokens(
        &self,
        plugin_id: &str,
        tokens: &[ThemeToken],
    ) -> Result<(), HostError> {
        let mut parsed: BTreeMap<String, Color> = BTreeMap::new();
        for tok in tokens {
            let color = parse_css_color(&tok.rgba_hex).ok_or(HostError::InvalidArgument)?;
            parsed.insert(tok.name.clone(), color);
        }
        self.theme_owners.set_tokens(plugin_id, parsed);
        Ok(())
    }

    fn clear_semantic_tokens(&self, plugin_id: &str) -> Result<(), HostError> {
        self.theme_owners.clear_tokens(plugin_id);
        Ok(())
    }

    fn request_refresh(&self, _plugin_id: &str) -> Result<(), HostError> {
        #[cfg(not(test))]
        crate::ui_tap::request_refresh();
        Ok(())
    }

    fn revoke_plugin_resources(&self, plugin_id: &str) {
        self.theme_owners.revoke(plugin_id);
        voice_hooks::clear_voice_policies_for(plugin_id);

        let used_narrator = self
            .narrator_users
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(plugin_id);
        if used_narrator {
            crate::narrator::stop();
        }

        self.ui_descriptors
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove_plugin(plugin_id);
    }
}
