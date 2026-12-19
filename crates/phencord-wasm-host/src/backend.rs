//! Decoupled host backend trait bridging WASM imports to Discord/OS services or test mocks.

#![forbid(unsafe_code)]

use std::collections::BTreeMap;

use phencord_sdk::types::{
    HostError, LogLevel, NarratorUtterance, ThemeToken, UiBadge, UiMenuItem, UiPanelItem,
};

/// Trusted host implementation backing every granted WASM import.
///
/// Completely decoupled from `phencord-loader` so `phencord-wasm-host` can be built and tested
/// standalone against [`crate::MockHostBackend`].
///
/// # Concurrency & Ordering Contract
/// - **Non-reentrant:** [`crate::WasmPluginHost`] holds `&mut self` for the duration of every
///   guest-to-host callback. Implementations MUST NOT synchronously re-enter `WasmPluginHost`
///   from inside any trait method (otherwise callers guarding `WasmPluginHost` with a `Mutex` or
///   `RwLock` will deadlock).
/// - **Settings ordering:** Persist updated settings into the backing store returned by
///   `get_setting_*` *before* calling [`crate::WasmPluginHost::dispatch_setting_changed`].
pub trait HostBackend: Send + Sync {
    /// Emits a truncated, rate-limited log line attributed to `plugin_id`.
    fn log(&self, plugin_id: &str, level: LogLevel, message: &str);

    /// Monotonic host clock in milliseconds.
    fn now_ms(&self) -> u64;

    /// Unix wall-clock timestamp in milliseconds.
    fn unix_ms(&self) -> u64;

    /// Reads a boolean setting scoped strictly to `plugin_id`.
    fn get_setting_bool(&self, plugin_id: &str, key: &str) -> Option<bool>;

    /// Reads a string setting scoped strictly to `plugin_id`.
    fn get_setting_string(&self, plugin_id: &str, key: &str) -> Option<String>;

    /// Reads a numeric setting scoped strictly to `plugin_id`.
    fn get_setting_number(&self, plugin_id: &str, key: &str) -> Option<f64>;

    /// Loads the persisted KV map for `plugin_id` (called lazily once on first store access).
    fn store_load(&self, plugin_id: &str) -> Result<BTreeMap<String, String>, HostError>;

    /// Persists the updated KV map asynchronously without blocking hot callbacks.
    fn store_save_async(
        &self,
        plugin_id: &str,
        entries: BTreeMap<String, String>,
    ) -> Result<(), HostError>;

    /// Returns the currently logged-in Discord user ID, if known.
    fn current_user_id(&self) -> Result<Option<String>, HostError>;

    /// Returns `true` if `user_id` belongs to the local user's account.
    fn is_own_account(&self, user_id: &str) -> Result<bool, HostError>;

    /// Returns `true` if `user_id` is known to belong to another user.
    fn is_foreign_user(&self, user_id: &str) -> Result<bool, HostError>;

    /// Returns the currently active channel ID, if any.
    fn active_channel_id(&self) -> Result<Option<String>, HostError>;

    /// Returns the currently active guild ID, if any.
    fn active_guild_id(&self) -> Result<Option<String>, HostError>;

    /// Displays a local-only notice message in `channel_id`.
    fn emit_local_notice(
        &self,
        plugin_id: &str,
        channel_id: &str,
        body: &str,
    ) -> Result<(), HostError>;

    /// Sets call-idle suppression flags owned by `plugin_id`.
    fn set_call_idle_policy(
        &self,
        plugin_id: &str,
        suppress_dm_disconnect: bool,
        suppress_afk_move: bool,
    ) -> Result<(), HostError>;

    /// Sets or clears notification sound volume scaling (`0.0..=1.0`) owned by `plugin_id`.
    fn set_notification_volume_scale(
        &self,
        plugin_id: &str,
        scale: Option<f32>,
    ) -> Result<(), HostError>;

    /// Sets or clears voice volume boost multiplier (`1.0..=5.0`) owned by `plugin_id`.
    fn set_volume_boost(&self, plugin_id: &str, multiplier: Option<f64>) -> Result<(), HostError>;

    /// Returns the OS double-click interval in milliseconds when available.
    fn os_double_click_ms(&self) -> Result<Option<u64>, HostError>;

    /// Queues a UI-thread request to enable streamer mode or restore it when `enable` is `false`.
    ///
    /// When `enable` is `false`, implementations must restore streamer mode only if it was
    /// previously enabled by a plugin request (do not override user-enabled streamer mode).
    fn request_streamer_mode(&self, plugin_id: &str, enable: bool) -> Result<(), HostError>;

    /// Enqueues a non-blocking OS TTS utterance.
    fn narrator_speak(
        &self,
        plugin_id: &str,
        utterance: &NarratorUtterance,
    ) -> Result<(), HostError>;

    /// Immediately cancels queued or active OS TTS output.
    fn narrator_stop(&self, plugin_id: &str) -> Result<(), HostError>;

    /// Displays a rate-limited toast notification.
    fn show_toast(&self, plugin_id: &str, title: &str, body: &str) -> Result<(), HostError>;

    /// Inserts or updates a pure-data UI badge owned by `plugin_id`.
    fn upsert_badge(&self, plugin_id: &str, badge: &UiBadge) -> Result<(), HostError>;

    /// Removes a previously registered UI badge owned by `plugin_id`.
    fn remove_badge(&self, plugin_id: &str, id: &str) -> Result<(), HostError>;

    /// Inserts or updates a pure-data UI panel item owned by `plugin_id`.
    fn upsert_panel_item(&self, plugin_id: &str, item: &UiPanelItem) -> Result<(), HostError>;

    /// Removes a previously registered UI panel item owned by `plugin_id`.
    fn remove_panel_item(&self, plugin_id: &str, id: &str) -> Result<(), HostError>;

    /// Registers or updates a pure-data context menu item owned by `plugin_id`.
    fn register_menu_item(&self, plugin_id: &str, item: &UiMenuItem) -> Result<(), HostError>;

    /// Unregisters a previously registered context menu item owned by `plugin_id`.
    fn unregister_menu_item(&self, plugin_id: &str, id: &str) -> Result<(), HostError>;

    /// Applies dynamic CSS owned by `plugin_id`.
    fn set_css(&self, plugin_id: &str, css: &str) -> Result<(), HostError>;

    /// Clears dynamic CSS owned by `plugin_id`.
    fn clear_css(&self, plugin_id: &str) -> Result<(), HostError>;

    /// Applies semantic theme tokens owned by `plugin_id`.
    fn set_semantic_tokens(
        &self,
        plugin_id: &str,
        tokens: &[ThemeToken],
    ) -> Result<(), HostError>;

    /// Clears semantic theme tokens owned by `plugin_id`.
    fn clear_semantic_tokens(&self, plugin_id: &str) -> Result<(), HostError>;

    /// Requests a UI/theme refresh pass.
    fn request_refresh(&self, plugin_id: &str) -> Result<(), HostError>;

    /// Deterministically revokes every host resource and policy owned by `plugin_id`.
    ///
    /// Implementations must also release/restore any active streamer-mode hold owned by
    /// `plugin_id` (matching `request_streamer_mode(plugin_id, false)`).
    fn revoke_plugin_resources(&self, plugin_id: &str);
}
