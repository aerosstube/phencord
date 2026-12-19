//! Guest and native-testable SDK for Phencord WebAssembly Component plugins.

#![cfg_attr(not(target_arch = "wasm32"), forbid(unsafe_code))]
#![deny(unsafe_code)]

extern crate self as phencord_sdk;

pub mod context;
pub mod helpers;
pub mod plugin;
pub mod settings;
pub mod testing;
pub mod types;

#[cfg(target_arch = "wasm32")] pub mod wit_abi;

#[cfg(target_arch = "wasm32")] pub use wit_bindgen;

#[cfg(test)] mod tests;

pub use context::{
   Cx,
   GatewayHandle,
   LogHandle,
   MessagesHandle,
   StoreHandle,
   TimeHandle,
   UiHandle,
   VoiceHandle,
};
pub use helpers::{
   BoundedCache,
   deserialize_opt_id,
   filter_url_query_params,
   json_id_str,
   normalize_whitespace,
};
pub use phencord_sdk_macros::{
   Settings,
   plugin,
};
pub use plugin::{
   HostApi,
   Plugin,
   PluginError,
};
pub use settings::{
   NoSettings,
   SettingReader,
   Settings,
   clamp_number,
   read_bool,
   read_number,
   read_select,
   read_string,
   validate_select,
};
pub use types::{
   ABI_VERSION,
   ALL_PLUGIN_TAGS,
   GatewayEvent,
   Grant,
   HostError,
   LogLevel,
   NarratorUtterance,
   NumberRange,
   PluginManifest,
   SelectChoice,
   SelectSpec,
   SettingDef,
   SettingKind,
   SettingValue,
   SoundDecision,
   SoundPlayEvent,
   StringSpec,
   ThemeToken,
   UiActionEvent,
   UiBadge,
   UiMenuItem,
   UiPanelItem,
   UiSurfaceKind,
   Verdict,
   VoiceDecision,
   VoiceEvent,
   VoiceJoinCheck,
};
