//! `noTypingAnimation` ABI v2 WASM Component plugin for Phencord.

#![cfg_attr(not(target_arch = "wasm32"), forbid(unsafe_code))]
#![deny(unsafe_code)]

use phencord_sdk::{
    ClientUiPolicyPatch, Cx, CxV2, NoSettings, Plugin, PluginError, PluginManifest,
    PluginManifestV2, PluginV2,
};

pub const NO_TYPING_ANIMATION_CSS: &str = "/* Phencord: NoTypingAnimation */\n\
[class*=\"typingDots\"] *,\n\
[class*=\"pulsingEllipsis\"] *,\n\
[class*=\"ellipsis_\"] *,\n\
[class*=\"dots_\"] circle,\n\
[class*=\"spinnerItem\"] {\n\
  animation: none !important;\n\
  transition: none !important;\n\
  transform: none !important;\n\
}\n";

/// Disables the CPU-intensive typing dots animation.
#[phencord_sdk::plugin_v2(
    id = "noTypingAnimation",
    name = "NoTypingAnimation",
    description = "Disables the CPU-intensive typing dots animation",
    authors = ["aerosstube"],
    tags = ["Appearance"],
    needs = [DynamicTheme],
    needs_v2 = [ClientUiPolicy],
)]
#[derive(Default)]
pub struct NoTypingAnimationPlugin {
    active: bool,
}

impl NoTypingAnimationPlugin {
    pub fn is_typing_animation_disabled(&self) -> bool {
        self.active
    }

    pub fn dynamic_css(&self) -> &'static str {
        NO_TYPING_ANIMATION_CSS
    }

    pub fn enable_v2(&mut self, cx: &mut CxV2<'_, NoSettings>) -> Result<(), PluginError> {
        cx.system()
            .set_client_ui_policy(&ClientUiPolicyPatch::TypingAnimationDisabled(true))?;
        if let Err(err) = cx.ui().set_css(NO_TYPING_ANIMATION_CSS) {
            let _ = cx
                .system()
                .set_client_ui_policy(&ClientUiPolicyPatch::TypingAnimationDisabled(false));
            return Err(err.into());
        }
        self.active = true;
        Ok(())
    }

    pub fn disable_v2(&mut self, cx: &mut CxV2<'_, NoSettings>) {
        self.active = false;
        let _ = cx
            .system()
            .set_client_ui_policy(&ClientUiPolicyPatch::TypingAnimationDisabled(false));
        let _ = cx.ui().clear_css();
        let _ = cx.ui().clear_semantic_tokens();
    }
}

impl Plugin for NoTypingAnimationPlugin {
    type Settings = NoSettings;

    fn manifest() -> PluginManifest {
        NoTypingAnimationPlugin::manifest()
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

impl PluginV2 for NoTypingAnimationPlugin {
    fn manifest_v2() -> PluginManifestV2 {
        NoTypingAnimationPlugin::manifest_v2()
    }
}

#[cfg(test)]
mod tests;
