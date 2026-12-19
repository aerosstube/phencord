//! Wasmtime Pulley64 host runtime and capability sandbox for Phencord WASM plugins.

#![deny(unsafe_code)]

mod backend;
mod bindings;
mod breaker;
mod convert;
mod engine;
mod host;
mod imports_core;
mod imports_discord;
mod instance;
mod limits;
mod manifest;
mod manifest_validate;
mod mock_backend;
mod store_state;

#[cfg(test)]
mod tests;

pub use backend::HostBackend;
pub use breaker::{BreakerOutcome, CircuitBreaker, PluginHealth, BREAKER_MAX_TRAPS, BREAKER_WINDOW_MS};
pub use engine::{build_pulley_engine, EpochWatchdog, InFlightGuard, EPOCH_TICK_INTERVAL};
pub use host::{ScanReport, WasmPluginHost};
pub use limits::{
    build_store_limits, truncate_utf8, CallBudget, TokenBucket, BUDGET_EVENT, BUDGET_HOT_VOICE,
    BUDGET_LIFECYCLE, BUDGET_MANIFEST, DENIAL_WARN_WINDOW_MS, HOSTCALL_FUEL_BYTES, LOG_WINDOW_MS,
    MAX_BADGES, MAX_COMPONENT_HANDLES, MAX_CSS_BYTES, MAX_DENIAL_WARNS_PER_WINDOW,
    MAX_DISCOVERED_PLUGINS, MAX_ID_BYTES, MAX_INSTANCES, MAX_LOGS_PER_WINDOW, MAX_LOG_BYTES,
    MAX_MEMORIES, MAX_MEMORY_BYTES, MAX_MENU_ITEMS, MAX_MESSAGE_GROWTH_BYTES,
    MAX_MODIFIED_MESSAGE_BYTES, MAX_NARRATOR_OPS_PER_WINDOW, MAX_NARRATOR_RATE,
    MAX_NARRATOR_VOLUME, MAX_NOTICE_BYTES, MAX_NOTICES_PER_WINDOW, MAX_PANEL_ITEMS,
    MAX_REFRESHES_PER_WINDOW, MAX_SOUND_DECISION_VOLUME, MAX_STORE_KEYS, MAX_STORE_KEY_BYTES,
    MAX_STORE_MUTATIONS_PER_WINDOW, MAX_STORE_TOTAL_BYTES, MAX_STORE_VALUE_BYTES,
    MAX_STREAMER_MODE_OPS_PER_WINDOW, MAX_TABLES, MAX_TABLE_ELEMENTS, MAX_TEXT_BYTES,
    MAX_THEME_TOKENS, MAX_TOASTS_PER_WINDOW, MAX_VOICE_DECISION_VOLUME, MIN_NARRATOR_RATE,
    NARRATOR_WINDOW_MS, NOTICE_WINDOW_MS, REFRESH_WINDOW_MS, STORE_MUTATION_WINDOW_MS,
    STREAMER_MODE_WINDOW_MS, TOAST_WINDOW_MS,
};
pub use manifest::{
    cross_check_manifests, extract_manifest_from_wasm, is_allowed_import, is_valid_plugin_id,
    validate_manifest, GrantSet, HostInitError, MANIFEST_SECTION_NAME, MAX_MANIFEST_BYTES,
    MAX_PLUGIN_ID_LEN, MAX_SETTING_KEY_LEN, MAX_WASM_BYTES,
};
pub use mock_backend::{MockHostBackend, MockHostState};
