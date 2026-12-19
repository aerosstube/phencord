//! `noF1` ABI v2 WASM Component plugin for Phencord.

#![cfg_attr(not(target_arch = "wasm32"), forbid(unsafe_code))]
#![deny(unsafe_code)]

#[cfg(test)]
mod tests;

use phencord_sdk::{
    Cx, CxV2, NoSettings, Plugin, PluginError, PluginManifest, PluginManifestV2, PluginV2,
};

/// Dynamic CSS matching native `chat_input::input_and_mentions::NoF1`.
pub const NO_F1_CSS: &str = "\
:root { --vc-no-f1: 1; }\n\
a[href*=\"support.discord.com\"][class*=\"anchor\"] { pointer-events: auto; }\n";

/// Disables the F1 help keybind via `host-system::set-input-policy` and dynamic CSS.
#[phencord_sdk::plugin_v2(
    id = "noF1",
    name = "NoF1",
    description = "Disables F1 help bind.",
    authors = ["aerosstube"],
    tags = ["Utility"],
    needs = [DynamicTheme],
    needs_v2 = [InputPolicy],
)]
#[derive(Default)]
pub struct NoF1Plugin {
    active: bool,
}

impl NoF1Plugin {
    /// Returns whether this plugin instance is currently active.
    pub fn is_active(&self) -> bool {
        self.active
    }

    /// Enables `NoF1` CSS and input policy (`no_f1 = Some(true)`) on an ABI v2 context.
    pub fn enable_v2(&mut self, cx: &mut CxV2<'_, NoSettings>) -> Result<(), PluginError> {
        cx.ui().set_css(NO_F1_CSS)?;
        cx.system().set_input_policy(Some(true), None)?;
        self.active = true;
        Ok(())
    }

    /// Clears `NoF1` CSS and disables `no_f1` input policy on an ABI v2 context.
    pub fn disable_v2(&mut self, cx: &mut CxV2<'_, NoSettings>) {
        self.active = false;
        let _ = cx.system().set_input_policy(Some(false), None);
        let _ = cx.ui().clear_css();
    }
}

impl Plugin for NoF1Plugin {
    type Settings = NoSettings;

    fn manifest() -> PluginManifest {
        NoF1Plugin::manifest()
    }

    fn enable(&mut self, cx: &mut Cx<'_, Self::Settings>) -> Result<(), PluginError> {
        cx.ui().set_css(NO_F1_CSS)?;
        // `Plugin::enable` only receives v0.1 `Cx`; bridge `host-system` on wasm32 via `WasmHostApiV2`.
        #[cfg(target_arch = "wasm32")]
        {
            let mut host = phencord_sdk::wit_abi_v2::WasmHostApiV2;
            let mut cx_v2 = CxV2::with_settings(&mut host, *cx.settings());
            cx_v2.system().set_input_policy(Some(true), None)?;
        }
        self.active = true;
        Ok(())
    }

    fn disable(&mut self, cx: &mut Cx<'_, Self::Settings>) {
        self.active = false;
        #[cfg(target_arch = "wasm32")]
        {
            let mut host = phencord_sdk::wit_abi_v2::WasmHostApiV2;
            let mut cx_v2 = CxV2::with_settings(&mut host, *cx.settings());
            let _ = cx_v2.system().set_input_policy(Some(false), None);
        }
        let _ = cx.ui().clear_css();
    }
}

impl PluginV2 for NoF1Plugin {
    fn manifest_v2() -> PluginManifestV2 {
        NoF1Plugin::manifest_v2()
    }
}
