//! `alwaysExpandRoles` ABI v2 WASM Component plugin for Phencord.

#![cfg_attr(not(target_arch = "wasm32"), forbid(unsafe_code))]
#![deny(unsafe_code)]

use phencord_sdk::{
    ClientUiPolicyPatch, Cx, CxV2, NoSettings, Plugin, PluginError, PluginManifest,
    PluginManifestV2, PluginV2,
};

pub const ALWAYS_EXPAND_ROLES_CSS: &str = "/* Phencord: AlwaysExpandRoles */\n\
[class*=\"userPopout\"] [class*=\"rolesList\"],\n\
[class*=\"profile\"] [class*=\"roles\"] {\n\
  max-height: none !important;\n\
  overflow: visible !important;\n\
  flex-wrap: wrap !important;\n\
}\n\
[class*=\"userPopout\"] [class*=\"expandButton\"] {\n\
  display: none !important;\n\
}\n";

/// Always expands the role list in profile popouts.
#[phencord_sdk::plugin_v2(
    id = "alwaysExpandRoles",
    name = "AlwaysExpandRoles",
    description = "Always expands the role list in profile popouts",
    authors = ["aerosstube"],
    tags = ["Appearance", "Roles"],
    needs = [DynamicTheme],
    needs_v2 = [ClientUiPolicy],
)]
#[derive(Default)]
pub struct AlwaysExpandRolesPlugin {
    active: bool,
}

impl AlwaysExpandRolesPlugin {
    pub fn is_active(&self) -> bool {
        self.active
    }

    pub fn dynamic_css(&self) -> &'static str {
        ALWAYS_EXPAND_ROLES_CSS
    }

    pub fn enable_v2(&mut self, cx: &mut CxV2<'_, NoSettings>) -> Result<(), PluginError> {
        cx.system()
            .set_client_ui_policy(&ClientUiPolicyPatch::AlwaysExpandRoles(true))?;
        if let Err(err) = cx.ui().set_css(ALWAYS_EXPAND_ROLES_CSS) {
            let _ = cx
                .system()
                .set_client_ui_policy(&ClientUiPolicyPatch::AlwaysExpandRoles(false));
            return Err(err.into());
        }
        self.active = true;
        Ok(())
    }

    pub fn disable_v2(&mut self, cx: &mut CxV2<'_, NoSettings>) {
        self.active = false;
        let _ = cx
            .system()
            .set_client_ui_policy(&ClientUiPolicyPatch::AlwaysExpandRoles(false));
        let _ = cx.ui().clear_css();
    }
}

impl Plugin for AlwaysExpandRolesPlugin {
    type Settings = NoSettings;

    fn manifest() -> PluginManifest {
        AlwaysExpandRolesPlugin::manifest()
    }

    fn enable(&mut self, cx: &mut Cx<'_, Self::Settings>) -> Result<(), PluginError> {
        #[cfg(target_arch = "wasm32")]
        {
            let mut host = phencord_sdk::wit_abi_v2::WasmHostApiV2;
            let mut v2 = CxV2::with_settings(&mut host, *cx.settings());
            self.enable_v2(&mut v2)
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            let _ = cx;
            Ok(())
        }
    }

    fn disable(&mut self, cx: &mut Cx<'_, Self::Settings>) {
        #[cfg(target_arch = "wasm32")]
        {
            let mut host = phencord_sdk::wit_abi_v2::WasmHostApiV2;
            let mut v2 = CxV2::with_settings(&mut host, *cx.settings());
            self.disable_v2(&mut v2);
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            let _ = cx;
        }
    }
}

impl PluginV2 for AlwaysExpandRolesPlugin {
    fn manifest_v2() -> PluginManifestV2 {
        AlwaysExpandRolesPlugin::manifest_v2()
    }
}

#[cfg(test)]
mod tests;
