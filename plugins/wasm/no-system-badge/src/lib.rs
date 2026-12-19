//! `noSystemBadge.discordDesktop` ABI v2 WASM Component plugin for Phencord.

#![cfg_attr(not(target_arch = "wasm32"), forbid(unsafe_code))]
#![deny(unsafe_code)]

use phencord_sdk::{
    Cx, CxV2, NoSettings, Plugin, PluginError, PluginManifest, PluginManifestV2, PluginV2,
};

/// Disables the taskbar and system tray unread count badge.
#[phencord_sdk::plugin_v2(
    id = "noSystemBadge.discordDesktop",
    name = "NoSystemBadge",
    description = "Disables the taskbar and system tray unread count badge.",
    authors = ["aerosstube"],
    tags = ["Notifications", "Appearance"],
    needs_v2 = [SystemBadge],
)]
#[derive(Default)]
pub struct NoSystemBadgePlugin {
    active: bool,
}

impl NoSystemBadgePlugin {
    pub fn should_suppress_system_badge(&self) -> bool {
        self.active
    }

    /// Computes the effective taskbar/system tray unread badge count.
    pub fn effective_system_badge_count(&self, raw_unread: u32) -> u32 {
        if self.active {
            0
        } else {
            raw_unread
        }
    }

    pub fn enable_v2(&mut self, cx: &mut CxV2<'_, NoSettings>) -> Result<(), PluginError> {
        cx.system().set_system_badge_suppressed(true)?;
        self.active = true;
        Ok(())
    }

    pub fn disable_v2(&mut self, cx: &mut CxV2<'_, NoSettings>) {
        self.active = false;
        let _ = cx.system().set_system_badge_suppressed(false);
    }
}

impl Plugin for NoSystemBadgePlugin {
    type Settings = NoSettings;

    fn manifest() -> PluginManifest {
        NoSystemBadgePlugin::manifest()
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

impl PluginV2 for NoSystemBadgePlugin {
    fn manifest_v2() -> PluginManifestV2 {
        NoSystemBadgePlugin::manifest_v2()
    }
}

#[cfg(test)]
mod tests;
