//! `noMaskedUrlPaste` ABI v2 WASM Component plugin for Phencord.

#![cfg_attr(not(target_arch = "wasm32"), forbid(unsafe_code))]
#![deny(unsafe_code)]

#[cfg(test)]
mod tests;

use phencord_sdk::{
    ClientUiPolicyPatch, Cx, CxV2, NoSettings, Plugin, PluginError, PluginManifest,
    PluginManifestV2, PluginV2,
};

/// Prevents pasting a URL while text is selected from creating a masked markdown link.
#[phencord_sdk::plugin_v2(
    id = "noMaskedUrlPaste",
    name = "NoMaskedUrlPaste",
    description = "Pasting a link while having text selected will not paste as masked URL",
    authors = ["aerosstube"],
    tags = ["Chat", "Utility"],
    needs_v2 = [ClientUiPolicy],
)]
#[derive(Default)]
pub struct NoMaskedUrlPastePlugin {
    active: bool,
}

impl NoMaskedUrlPastePlugin {
    /// Returns whether this plugin instance is currently active.
    pub fn is_active(&self) -> bool {
        self.active
    }

    /// Enables `ClientUiPolicyPatch::NoMaskedUrlPaste(true)` on an ABI v2 context.
    pub fn enable_v2(&mut self, cx: &mut CxV2<'_, NoSettings>) -> Result<(), PluginError> {
        cx.system()
            .set_client_ui_policy(&ClientUiPolicyPatch::NoMaskedUrlPaste(true))?;
        self.active = true;
        Ok(())
    }

    /// Sets `ClientUiPolicyPatch::NoMaskedUrlPaste(false)` on an ABI v2 context.
    pub fn disable_v2(&mut self, cx: &mut CxV2<'_, NoSettings>) {
        self.active = false;
        let _ = cx
            .system()
            .set_client_ui_policy(&ClientUiPolicyPatch::NoMaskedUrlPaste(false));
    }
}

impl Plugin for NoMaskedUrlPastePlugin {
    type Settings = NoSettings;

    fn manifest() -> PluginManifest {
        NoMaskedUrlPastePlugin::manifest()
    }

    fn enable(&mut self, _cx: &mut Cx<'_, Self::Settings>) -> Result<(), PluginError> {
        // `Plugin::enable` only receives v0.1 `Cx`; bridge `host-system` on wasm32 via `WasmHostApiV2`.
        #[cfg(target_arch = "wasm32")]
        {
            let mut host = phencord_sdk::wit_abi_v2::WasmHostApiV2;
            let mut cx_v2 = CxV2::with_settings(&mut host, *_cx.settings());
            self.enable_v2(&mut cx_v2)?;
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.active = true;
        }
        Ok(())
    }

    fn disable(&mut self, _cx: &mut Cx<'_, Self::Settings>) {
        #[cfg(target_arch = "wasm32")]
        {
            let mut host = phencord_sdk::wit_abi_v2::WasmHostApiV2;
            let mut cx_v2 = CxV2::with_settings(&mut host, *_cx.settings());
            self.disable_v2(&mut cx_v2);
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.active = false;
        }
    }
}

impl PluginV2 for NoMaskedUrlPastePlugin {
    fn manifest_v2() -> PluginManifestV2 {
        NoMaskedUrlPastePlugin::manifest_v2()
    }
}
