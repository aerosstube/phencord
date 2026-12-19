//! `moreQuickReactions` ABI v2 WASM Component plugin for Phencord.

#![cfg_attr(not(target_arch = "wasm32"), forbid(unsafe_code))]
#![deny(unsafe_code)]

use phencord_sdk::{
    ClientUiPolicyPatch, Cx, CxV2, Plugin, PluginError, PluginManifest, PluginManifestV2,
    PluginV2, SettingValue, Settings,
};

const MAX_QUICK_REACTION_COUNT: u32 = 42;

/// Typed settings matching native `moreQuickReactions`.
#[derive(Clone, Debug, PartialEq, Settings)]
pub struct MoreQuickReactionsSettings {
    #[setting(
        key = "reactionCount",
        label = "Reaction Count",
        description = "Number of reactions (0-42)",
        default = 5,
        min = 0,
        max = 42,
        step = 1
    )]
    pub reaction_count: u32,
}

/// Increases the number of reactions available in the Quick React hover menu.
#[phencord_sdk::plugin_v2(
    id = "moreQuickReactions",
    name = "MoreQuickReactions",
    description = "Increases the number of reactions available in the Quick React hover menu",
    authors = ["aerosstube"],
    tags = ["Emotes", "Reactions", "Customisation", "Shortcuts"],
    needs_v2 = [ClientUiPolicy],
)]
#[derive(Default)]
pub struct MoreQuickReactionsPlugin {
    active_count: Option<u32>,
}

impl MoreQuickReactionsPlugin {
    pub fn active_count(&self) -> Option<u32> {
        self.active_count
    }

    pub fn enable_v2(
        &mut self,
        cx: &mut CxV2<'_, MoreQuickReactionsSettings>,
    ) -> Result<(), PluginError> {
        let count = cx.settings().reaction_count.min(MAX_QUICK_REACTION_COUNT);
        cx.system()
            .set_client_ui_policy(&ClientUiPolicyPatch::QuickReactionCount(Some(count)))?;
        self.active_count = Some(count);
        Ok(())
    }

    pub fn on_setting_changed_v2(
        &mut self,
        cx: &mut CxV2<'_, MoreQuickReactionsSettings>,
        _key: &str,
        _value: &SettingValue,
    ) {
        let count = cx.settings().reaction_count.min(MAX_QUICK_REACTION_COUNT);
        if cx
            .system()
            .set_client_ui_policy(&ClientUiPolicyPatch::QuickReactionCount(Some(count)))
            .is_ok()
        {
            self.active_count = Some(count);
        }
    }

    pub fn disable_v2(&mut self, cx: &mut CxV2<'_, MoreQuickReactionsSettings>) {
        self.active_count = None;
        let _ = cx
            .system()
            .set_client_ui_policy(&ClientUiPolicyPatch::QuickReactionCount(None));
    }
}

impl Plugin for MoreQuickReactionsPlugin {
    type Settings = MoreQuickReactionsSettings;

    fn manifest() -> PluginManifest {
        MoreQuickReactionsPlugin::manifest()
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

impl PluginV2 for MoreQuickReactionsPlugin {
    fn manifest_v2() -> PluginManifestV2 {
        MoreQuickReactionsPlugin::manifest_v2()
    }
}

#[cfg(test)]
mod tests;
