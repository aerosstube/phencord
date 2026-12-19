//! `betterSettings` ABI v2 WASM Component plugin for Phencord.

#![cfg_attr(not(target_arch = "wasm32"), forbid(unsafe_code))]
#![deny(unsafe_code)]

use phencord_sdk::{
    ClientUiPolicyPatch, Cx, CxV2, Plugin, PluginError, PluginManifest, PluginManifestV2,
    PluginV2, SettingValue, Settings,
};

/// Typed settings matching native `betterSettings`.
#[derive(Clone, Debug, PartialEq, Settings)]
pub struct BetterSettingsConfig {
    #[setting(
        key = "disableFade",
        label = "Disable Fade",
        description = "Disable floating overlay and modal crossfade animations",
        default = true
    )]
    pub disable_fade: bool,
}

/// Disables floating overlay and modal fade animations when opening settings and popouts.
#[phencord_sdk::plugin_v2(
    id = "betterSettings",
    name = "BetterSettings",
    description = "Disables floating overlay and modal fade animations when opening settings and popouts",
    authors = ["aerosstube"],
    tags = ["Appearance", "Customisation"],
    needs_v2 = [ClientUiPolicy],
)]
#[derive(Default)]
pub struct BetterSettingsPlugin {
    fade_disabled: bool,
}

impl BetterSettingsPlugin {
    pub fn is_fade_disabled(&self) -> bool {
        self.fade_disabled
    }

    pub fn enable_v2(&mut self, cx: &mut CxV2<'_, BetterSettingsConfig>) -> Result<(), PluginError> {
        let disabled = cx.settings().disable_fade;
        cx.system()
            .set_client_ui_policy(&ClientUiPolicyPatch::MotionFadeDisabled(disabled))?;
        self.fade_disabled = disabled;
        Ok(())
    }

    pub fn on_setting_changed_v2(
        &mut self,
        cx: &mut CxV2<'_, BetterSettingsConfig>,
        _key: &str,
        _value: &SettingValue,
    ) {
        let disabled = cx.settings().disable_fade;
        if cx
            .system()
            .set_client_ui_policy(&ClientUiPolicyPatch::MotionFadeDisabled(disabled))
            .is_ok()
        {
            self.fade_disabled = disabled;
        }
    }

    pub fn disable_v2(&mut self, cx: &mut CxV2<'_, BetterSettingsConfig>) {
        self.fade_disabled = false;
        let _ = cx
            .system()
            .set_client_ui_policy(&ClientUiPolicyPatch::MotionFadeDisabled(false));
    }
}

impl Plugin for BetterSettingsPlugin {
    type Settings = BetterSettingsConfig;

    fn manifest() -> PluginManifest {
        BetterSettingsPlugin::manifest()
    }

    fn enable(&mut self, cx: &mut Cx<'_, Self::Settings>) -> Result<(), PluginError> {
        #[cfg(target_arch = "wasm32")]
        {
            let mut host = phencord_sdk::wit_abi_v2::WasmHostApiV2;
            let mut v2 = CxV2::with_settings(&mut host, cx.settings().clone());
            self.enable_v2(&mut v2)
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            let _ = cx;
            Ok(())
        }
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
            let mut v2 = CxV2::with_settings(&mut host, cx.settings().clone());
            self.on_setting_changed_v2(&mut v2, key, value);
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            let _ = (cx, key, value);
        }
    }

    fn disable(&mut self, cx: &mut Cx<'_, Self::Settings>) {
        #[cfg(target_arch = "wasm32")]
        {
            let mut host = phencord_sdk::wit_abi_v2::WasmHostApiV2;
            let mut v2 = CxV2::with_settings(&mut host, cx.settings().clone());
            self.disable_v2(&mut v2);
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            let _ = cx;
        }
    }
}

impl PluginV2 for BetterSettingsPlugin {
    fn manifest_v2() -> PluginManifestV2 {
        BetterSettingsPlugin::manifest_v2()
    }
}

#[cfg(test)]
mod tests;
