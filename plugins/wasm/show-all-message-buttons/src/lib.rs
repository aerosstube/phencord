//! `showAllMessageButtons` ABI v2 WASM Component plugin for Phencord.

#![cfg_attr(not(target_arch = "wasm32"), forbid(unsafe_code))]
#![deny(unsafe_code)]

#[cfg(test)]
mod tests;

use phencord_sdk::{
    ClientUiPolicyPatch, Cx, CxV2, Plugin, PluginError, PluginManifest, PluginManifestV2, PluginV2,
    SettingValue, ShowAllButtonsConfig,
};

/// Live hover-bar state matching native `ui_rendering_b::buttons_and_connections`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HoverBarState {
    pub enabled: bool,
    pub no_reactions: bool,
}

/// Settings schema for `showAllMessageButtons`.
#[derive(Clone, Debug, Default, PartialEq, Eq, phencord_sdk::Settings)]
pub struct ShowAllMessageButtonsSettings {
    #[setting(
        key = "noReactions",
        label = "Hide Quick Reactions",
        description = "Hide the quick reaction buttons in the expanded message actions bar",
        default = false,
    )]
    pub no_reactions: bool,
}

/// Always shows all message action buttons regardless of whether Shift is held.
#[phencord_sdk::plugin_v2(
    id = "showAllMessageButtons",
    name = "ShowAllMessageButtons",
    description = "Always show all message buttons no matter if you are holding the shift key or not.",
    authors = ["aerosstube"],
    tags = ["Chat", "Utility"],
    needs_v2 = [ClientUiPolicy],
)]
#[derive(Default)]
pub struct ShowAllMessageButtonsPlugin {
    state: HoverBarState,
}

impl ShowAllMessageButtonsPlugin {
    /// Returns the plugin's current hover-bar state (`enabled` and `no_reactions`).
    pub fn show_all_buttons_config(&self) -> HoverBarState {
        self.state
    }

    fn policy_patch() -> ClientUiPolicyPatch {
        // Keep `no_delete_safety: false` because WIT `show-all-buttons-config` does not yet
        // carry a `no_reactions` field; never conflate hiding quick reactions with delete safety.
        ClientUiPolicyPatch::ShowAllMessageButtons(Some(ShowAllButtonsConfig {
            no_delete_safety: false,
        }))
    }

    /// Enables `ShowAllMessageButtons` policy and records `noReactions` on an ABI v2 context.
    pub fn enable_v2(
        &mut self,
        cx: &mut CxV2<'_, ShowAllMessageButtonsSettings>,
    ) -> Result<(), PluginError> {
        cx.system().set_client_ui_policy(&Self::policy_patch())?;
        self.state = HoverBarState {
            enabled: true,
            no_reactions: cx.settings().no_reactions,
        };
        Ok(())
    }

    /// Updates `noReactions` state and refreshes the policy patch on an ABI v2 context.
    pub fn on_setting_changed_v2(
        &mut self,
        cx: &mut CxV2<'_, ShowAllMessageButtonsSettings>,
        key: &str,
        value: &SettingValue,
    ) {
        if key != "noReactions" {
            return;
        }
        let no_reactions = match value {
            SettingValue::Bool(v) => *v,
            _ => cx.settings().no_reactions,
        };
        self.state = HoverBarState {
            enabled: true,
            no_reactions,
        };
        let _ = cx.system().set_client_ui_policy(&Self::policy_patch());
    }

    /// Clears `ShowAllMessageButtons` policy and resets state on an ABI v2 context.
    pub fn disable_v2(&mut self, cx: &mut CxV2<'_, ShowAllMessageButtonsSettings>) {
        self.state = HoverBarState::default();
        let _ = cx
            .system()
            .set_client_ui_policy(&ClientUiPolicyPatch::ShowAllMessageButtons(None));
    }
}

impl Plugin for ShowAllMessageButtonsPlugin {
    type Settings = ShowAllMessageButtonsSettings;

    fn manifest() -> PluginManifest {
        ShowAllMessageButtonsPlugin::manifest()
    }

    fn enable(&mut self, cx: &mut Cx<'_, Self::Settings>) -> Result<(), PluginError> {
        // `Plugin::enable` only receives v0.1 `Cx`; bridge `host-system` on wasm32 via `WasmHostApiV2`.
        #[cfg(target_arch = "wasm32")]
        {
            let mut host = phencord_sdk::wit_abi_v2::WasmHostApiV2;
            let mut cx_v2 = CxV2::with_settings(&mut host, cx.settings().clone());
            self.enable_v2(&mut cx_v2)?;
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.state = HoverBarState {
                enabled: true,
                no_reactions: cx.settings().no_reactions,
            };
        }
        Ok(())
    }

    fn on_setting_changed(
        &mut self,
        cx: &mut Cx<'_, Self::Settings>,
        key: &str,
        value: &SettingValue,
    ) {
        #[cfg(target_arch = "wasm32")]
        {
            let mut host = phencord_sdk::wit_abi_v2::WasmHostApiV2;
            let mut cx_v2 = CxV2::with_settings(&mut host, cx.settings().clone());
            self.on_setting_changed_v2(&mut cx_v2, key, value);
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            if key != "noReactions" {
                return;
            }
            let no_reactions = match value {
                SettingValue::Bool(v) => *v,
                _ => cx.settings().no_reactions,
            };
            self.state = HoverBarState {
                enabled: true,
                no_reactions,
            };
        }
    }

    fn disable(&mut self, _cx: &mut Cx<'_, Self::Settings>) {
        #[cfg(target_arch = "wasm32")]
        {
            let mut host = phencord_sdk::wit_abi_v2::WasmHostApiV2;
            let mut cx_v2 = CxV2::with_settings(&mut host, _cx.settings().clone());
            self.disable_v2(&mut cx_v2);
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.state = HoverBarState::default();
        }
    }
}

impl PluginV2 for ShowAllMessageButtonsPlugin {
    fn manifest_v2() -> PluginManifestV2 {
        ShowAllMessageButtonsPlugin::manifest_v2()
    }
}
