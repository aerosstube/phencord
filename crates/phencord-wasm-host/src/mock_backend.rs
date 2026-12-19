//! Controllable in-memory [`HostBackend`] implementation for unit and E2E tests.

#![forbid(unsafe_code)]

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Mutex;

use phencord_sdk::types::{
    HostError, LogLevel, NarratorUtterance, SettingValue, ThemeToken, UiBadge, UiMenuItem,
    UiPanelItem,
};

use crate::backend::HostBackend;

/// Recorded state and side effects stored inside [`MockHostBackend`].
#[derive(Clone, Debug, Default)]
pub struct MockHostState {
    pub now_ms: u64,
    pub unix_ms: u64,
    pub settings: BTreeMap<String, BTreeMap<String, SettingValue>>,
    pub stores: BTreeMap<String, BTreeMap<String, String>>,
    pub current_user_id: Option<String>,
    pub own_accounts: BTreeSet<String>,
    pub active_channel_id: Option<String>,
    pub active_guild_id: Option<String>,
    pub os_double_click_ms: Option<u64>,

    pub logs: Vec<(String, LogLevel, String)>,
    pub notices: Vec<(String, String, String)>,
    pub call_idle_policies: BTreeMap<String, (bool, bool)>,
    pub notification_volume_scales: BTreeMap<String, f32>,
    pub volume_boosts: BTreeMap<String, f64>,
    pub streamer_mode_requests: Vec<(String, bool)>,
    pub streamer_mode_owners: BTreeSet<String>,
    pub narrator_utterances: Vec<(String, NarratorUtterance)>,
    pub narrator_stops: Vec<String>,
    pub toasts: Vec<(String, String, String)>,
    pub badges: BTreeMap<String, BTreeMap<String, UiBadge>>,
    pub panel_items: BTreeMap<String, BTreeMap<String, UiPanelItem>>,
    pub menu_items: BTreeMap<String, BTreeMap<String, UiMenuItem>>,
    pub css: BTreeMap<String, String>,
    pub semantic_tokens: BTreeMap<String, Vec<ThemeToken>>,
    pub refreshes: Vec<String>,
    pub revoked_plugins: Vec<String>,
}

/// Thread-safe mock host backend with controllable clock, settings, KV store, and call log.
#[derive(Debug, Default)]
pub struct MockHostBackend {
    state: Mutex<MockHostState>,
}

impl MockHostBackend {
    /// Creates an empty mock host backend at timestamp `0`.
    pub fn new() -> Self {
        Self::default()
    }

    /// Executes `f` with exclusive mutable access to the mock state.
    pub fn with_state_mut<R>(&self, f: impl FnOnce(&mut MockHostState) -> R) -> R {
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        f(&mut guard)
    }

    /// Returns a cloned snapshot of the recorded mock state.
    pub fn snapshot(&self) -> MockHostState {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub fn set_now_ms(&self, now_ms: u64) {
        self.with_state_mut(|s| s.now_ms = now_ms);
    }

    pub fn set_unix_ms(&self, unix_ms: u64) {
        self.with_state_mut(|s| s.unix_ms = unix_ms);
    }

    pub fn advance_ms(&self, delta_ms: u64) {
        self.with_state_mut(|s| {
            s.now_ms = s.now_ms.saturating_add(delta_ms);
            s.unix_ms = s.unix_ms.saturating_add(delta_ms);
        });
    }

    pub fn set_bool(&self, plugin_id: &str, key: &str, value: bool) {
        self.with_state_mut(|s| {
            s.settings
                .entry(plugin_id.to_owned())
                .or_default()
                .insert(key.to_owned(), SettingValue::Bool(value));
        });
    }

    pub fn set_string(&self, plugin_id: &str, key: &str, value: &str) {
        self.with_state_mut(|s| {
            s.settings
                .entry(plugin_id.to_owned())
                .or_default()
                .insert(key.to_owned(), SettingValue::String(value.to_owned()));
        });
    }

    pub fn set_number(&self, plugin_id: &str, key: &str, value: f64) {
        self.with_state_mut(|s| {
            s.settings
                .entry(plugin_id.to_owned())
                .or_default()
                .insert(key.to_owned(), SettingValue::Number(value));
        });
    }

    pub fn set_current_user_id(&self, user_id: Option<&str>) {
        self.with_state_mut(|s| s.current_user_id = user_id.map(str::to_owned));
    }

    pub fn add_own_account(&self, user_id: &str) {
        self.with_state_mut(|s| {
            s.own_accounts.insert(user_id.to_owned());
        });
    }

    pub fn set_active_channel_id(&self, channel_id: Option<&str>) {
        self.with_state_mut(|s| s.active_channel_id = channel_id.map(str::to_owned));
    }

    pub fn set_active_guild_id(&self, guild_id: Option<&str>) {
        self.with_state_mut(|s| s.active_guild_id = guild_id.map(str::to_owned));
    }

    pub fn set_os_double_click_ms(&self, ms: Option<u64>) {
        self.with_state_mut(|s| s.os_double_click_ms = ms);
    }

    pub fn store_snapshot(&self, plugin_id: &str) -> BTreeMap<String, String> {
        self.with_state_mut(|s| s.stores.get(plugin_id).cloned().unwrap_or_default())
    }
}

impl HostBackend for MockHostBackend {
    fn log(&self, plugin_id: &str, level: LogLevel, message: &str) {
        self.with_state_mut(|s| {
            s.logs
                .push((plugin_id.to_owned(), level, message.to_owned()));
        });
    }

    fn now_ms(&self) -> u64 {
        self.with_state_mut(|s| s.now_ms)
    }

    fn unix_ms(&self) -> u64 {
        self.with_state_mut(|s| s.unix_ms)
    }

    fn get_setting_bool(&self, plugin_id: &str, key: &str) -> Option<bool> {
        self.with_state_mut(|s| match s.settings.get(plugin_id)?.get(key) {
            Some(SettingValue::Bool(v)) => Some(*v),
            _ => None,
        })
    }

    fn get_setting_string(&self, plugin_id: &str, key: &str) -> Option<String> {
        self.with_state_mut(|s| match s.settings.get(plugin_id)?.get(key) {
            Some(SettingValue::String(v)) => Some(v.clone()),
            _ => None,
        })
    }

    fn get_setting_number(&self, plugin_id: &str, key: &str) -> Option<f64> {
        self.with_state_mut(|s| match s.settings.get(plugin_id)?.get(key) {
            Some(SettingValue::Number(v)) => Some(*v),
            _ => None,
        })
    }

    fn store_load(&self, plugin_id: &str) -> Result<BTreeMap<String, String>, HostError> {
        Ok(self.store_snapshot(plugin_id))
    }

    fn store_save_async(
        &self,
        plugin_id: &str,
        entries: BTreeMap<String, String>,
    ) -> Result<(), HostError> {
        self.with_state_mut(|s| {
            s.stores.insert(plugin_id.to_owned(), entries);
        });
        Ok(())
    }

    fn current_user_id(&self) -> Result<Option<String>, HostError> {
        Ok(self.with_state_mut(|s| s.current_user_id.clone()))
    }

    fn is_own_account(&self, user_id: &str) -> Result<bool, HostError> {
        Ok(self.with_state_mut(|s| {
            s.own_accounts.contains(user_id) || s.current_user_id.as_deref() == Some(user_id)
        }))
    }

    fn is_foreign_user(&self, user_id: &str) -> Result<bool, HostError> {
        Ok(self.with_state_mut(|s| {
            let has_known = s.current_user_id.is_some() || !s.own_accounts.is_empty();
            let is_own =
                s.own_accounts.contains(user_id) || s.current_user_id.as_deref() == Some(user_id);
            has_known && !is_own
        }))
    }

    fn active_channel_id(&self) -> Result<Option<String>, HostError> {
        Ok(self.with_state_mut(|s| s.active_channel_id.clone()))
    }

    fn active_guild_id(&self) -> Result<Option<String>, HostError> {
        Ok(self.with_state_mut(|s| s.active_guild_id.clone()))
    }

    fn emit_local_notice(
        &self,
        plugin_id: &str,
        channel_id: &str,
        body: &str,
    ) -> Result<(), HostError> {
        self.with_state_mut(|s| {
            s.notices
                .push((plugin_id.to_owned(), channel_id.to_owned(), body.to_owned()));
        });
        Ok(())
    }

    fn set_call_idle_policy(
        &self,
        plugin_id: &str,
        suppress_dm_disconnect: bool,
        suppress_afk_move: bool,
    ) -> Result<(), HostError> {
        self.with_state_mut(|s| {
            if !suppress_dm_disconnect && !suppress_afk_move {
                s.call_idle_policies.remove(plugin_id);
            } else {
                s.call_idle_policies
                    .insert(plugin_id.to_owned(), (suppress_dm_disconnect, suppress_afk_move));
            }
        });
        Ok(())
    }

    fn set_notification_volume_scale(
        &self,
        plugin_id: &str,
        scale: Option<f32>,
    ) -> Result<(), HostError> {
        self.with_state_mut(|s| match scale {
            Some(v) => {
                s.notification_volume_scales
                    .insert(plugin_id.to_owned(), v);
            }
            None => {
                s.notification_volume_scales.remove(plugin_id);
            }
        });
        Ok(())
    }

    fn set_volume_boost(&self, plugin_id: &str, multiplier: Option<f64>) -> Result<(), HostError> {
        self.with_state_mut(|s| match multiplier {
            Some(v) => {
                s.volume_boosts.insert(plugin_id.to_owned(), v);
            }
            None => {
                s.volume_boosts.remove(plugin_id);
            }
        });
        Ok(())
    }

    fn os_double_click_ms(&self) -> Result<Option<u64>, HostError> {
        Ok(self.with_state_mut(|s| s.os_double_click_ms))
    }

    fn request_streamer_mode(&self, plugin_id: &str, enable: bool) -> Result<(), HostError> {
        self.with_state_mut(|s| {
            s.streamer_mode_requests.push((plugin_id.to_owned(), enable));
            if enable {
                s.streamer_mode_owners.insert(plugin_id.to_owned());
            } else {
                s.streamer_mode_owners.remove(plugin_id);
            }
        });
        Ok(())
    }

    fn narrator_speak(
        &self,
        plugin_id: &str,
        utterance: &NarratorUtterance,
    ) -> Result<(), HostError> {
        self.with_state_mut(|s| {
            s.narrator_utterances
                .push((plugin_id.to_owned(), utterance.clone()));
        });
        Ok(())
    }

    fn narrator_stop(&self, plugin_id: &str) -> Result<(), HostError> {
        self.with_state_mut(|s| {
            s.narrator_stops.push(plugin_id.to_owned());
        });
        Ok(())
    }

    fn show_toast(&self, plugin_id: &str, title: &str, body: &str) -> Result<(), HostError> {
        self.with_state_mut(|s| {
            s.toasts
                .push((plugin_id.to_owned(), title.to_owned(), body.to_owned()));
        });
        Ok(())
    }

    fn upsert_badge(&self, plugin_id: &str, badge: &UiBadge) -> Result<(), HostError> {
        self.with_state_mut(|s| {
            s.badges
                .entry(plugin_id.to_owned())
                .or_default()
                .insert(badge.id.clone(), badge.clone());
        });
        Ok(())
    }

    fn remove_badge(&self, plugin_id: &str, id: &str) -> Result<(), HostError> {
        self.with_state_mut(|s| {
            if let Some(map) = s.badges.get_mut(plugin_id) {
                map.remove(id);
                if map.is_empty() {
                    s.badges.remove(plugin_id);
                }
            }
        });
        Ok(())
    }

    fn upsert_panel_item(&self, plugin_id: &str, item: &UiPanelItem) -> Result<(), HostError> {
        self.with_state_mut(|s| {
            s.panel_items
                .entry(plugin_id.to_owned())
                .or_default()
                .insert(item.id.clone(), item.clone());
        });
        Ok(())
    }

    fn remove_panel_item(&self, plugin_id: &str, id: &str) -> Result<(), HostError> {
        self.with_state_mut(|s| {
            if let Some(map) = s.panel_items.get_mut(plugin_id) {
                map.remove(id);
                if map.is_empty() {
                    s.panel_items.remove(plugin_id);
                }
            }
        });
        Ok(())
    }

    fn register_menu_item(&self, plugin_id: &str, item: &UiMenuItem) -> Result<(), HostError> {
        self.with_state_mut(|s| {
            s.menu_items
                .entry(plugin_id.to_owned())
                .or_default()
                .insert(item.id.clone(), item.clone());
        });
        Ok(())
    }

    fn unregister_menu_item(&self, plugin_id: &str, id: &str) -> Result<(), HostError> {
        self.with_state_mut(|s| {
            if let Some(map) = s.menu_items.get_mut(plugin_id) {
                map.remove(id);
                if map.is_empty() {
                    s.menu_items.remove(plugin_id);
                }
            }
        });
        Ok(())
    }

    fn set_css(&self, plugin_id: &str, css: &str) -> Result<(), HostError> {
        self.with_state_mut(|s| {
            s.css.insert(plugin_id.to_owned(), css.to_owned());
        });
        Ok(())
    }

    fn clear_css(&self, plugin_id: &str) -> Result<(), HostError> {
        self.with_state_mut(|s| {
            s.css.remove(plugin_id);
        });
        Ok(())
    }

    fn set_semantic_tokens(
        &self,
        plugin_id: &str,
        tokens: &[ThemeToken],
    ) -> Result<(), HostError> {
        self.with_state_mut(|s| {
            s.semantic_tokens
                .insert(plugin_id.to_owned(), tokens.to_vec());
        });
        Ok(())
    }

    fn clear_semantic_tokens(&self, plugin_id: &str) -> Result<(), HostError> {
        self.with_state_mut(|s| {
            s.semantic_tokens.remove(plugin_id);
        });
        Ok(())
    }

    fn request_refresh(&self, plugin_id: &str) -> Result<(), HostError> {
        self.with_state_mut(|s| {
            s.refreshes.push(plugin_id.to_owned());
        });
        Ok(())
    }

    fn revoke_plugin_resources(&self, plugin_id: &str) {
        self.with_state_mut(|s| {
            s.call_idle_policies.remove(plugin_id);
            s.notification_volume_scales.remove(plugin_id);
            s.volume_boosts.remove(plugin_id);
            s.badges.remove(plugin_id);
            s.panel_items.remove(plugin_id);
            s.menu_items.remove(plugin_id);
            s.css.remove(plugin_id);
            s.semantic_tokens.remove(plugin_id);
            if s.streamer_mode_owners.remove(plugin_id) {
                s.streamer_mode_requests.push((plugin_id.to_owned(), false));
            }
            s.revoked_plugins.push(plugin_id.to_owned());
        });
    }
}
