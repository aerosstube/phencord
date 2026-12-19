//! `silentTyping` ABI v2 WASM Component plugin for Phencord.

#![cfg_attr(not(target_arch = "wasm32"), forbid(unsafe_code))]
#![deny(unsafe_code)]

use std::collections::{BTreeSet, HashSet};

use phencord_sdk::{
    Cx, CxV2, Plugin, PluginError, PluginManifest, PluginManifestV2, PluginV2, SettingValue,
    Settings,
};

const MAX_TYPING_EXCLUDED_CHANNELS: usize = 256;
const SILENT_TYPING_ICON_CSS: &str = "/* Phencord: SilentTyping chatbar toggle icon */\n\
.vc-silent-typing-icon { display: inline-flex; align-items: center; padding: 0 4px; }\n";

/// Typed settings matching native `silentTyping`.
///
/// Legacy `disabledLocations` and unused Vencord `showIcon` / `contextMenu` keys are intentionally
/// excluded from the UI schema, matching native Phencord parity.
#[derive(Clone, Debug, PartialEq, Settings)]
pub struct SilentTypingSettings {
    #[setting(
        key = "isEnabled",
        label = "Is Enabled",
        description = "Toggle functionality",
        default = true
    )]
    pub is_enabled: bool,
    #[setting(
        key = "showTypingIn",
        label = "Show Typing In",
        description = "Comma-separated list of channel IDs to always show typing in",
        default = "",
        placeholder = "channel_id_1, channel_id_2"
    )]
    pub show_typing_in: String,
}

fn parse_id_list(raw: &str) -> Vec<&str> {
    raw.split(|c: char| c == ',' || c == ';' || c == '\n' || c.is_whitespace())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect()
}

fn is_valid_snowflake(id: &str) -> bool {
    (17..=22).contains(&id.len())
        && id.bytes().all(|b| b.is_ascii_digit())
        && id.parse::<u64>().is_ok_and(|n| n > 0)
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SilentTypingPolicy {
    pub active: bool,
    pub show_icon: bool,
    pub context_menu: bool,
    pub is_enabled: bool,
    pub excluded_locations: HashSet<String>,
}

impl SilentTypingPolicy {
    pub fn from_inputs(
        settings: &SilentTypingSettings,
        active: bool,
        legacy_disabled_locations: Option<&str>,
        show_icon: bool,
        context_menu: bool,
    ) -> Self {
        let mut excluded_locations: HashSet<String> = parse_id_list(&settings.show_typing_in)
            .into_iter()
            .map(str::to_owned)
            .collect();
        if let Some(legacy) = legacy_disabled_locations {
            for id in parse_id_list(legacy) {
                excluded_locations.insert(id.to_owned());
            }
        }
        Self {
            active,
            show_icon,
            context_menu,
            is_enabled: settings.is_enabled,
            excluded_locations,
        }
    }

    pub fn should_suppress(&self, channel_id: &str, guild_id: Option<&str>) -> bool {
        if !self.active || !self.is_enabled {
            return false;
        }
        let cid = channel_id.trim();
        if !cid.is_empty() && self.excluded_locations.contains(cid) {
            return false;
        }
        if let Some(gid) = guild_id.map(str::trim).filter(|s| !s.is_empty()) {
            if self.excluded_locations.contains(gid) {
                return false;
            }
        }
        true
    }

    fn host_excluded_snowflakes(&self) -> Vec<String> {
        let sorted: BTreeSet<&str> = self
            .excluded_locations
            .iter()
            .map(String::as_str)
            .filter(|id| is_valid_snowflake(id))
            .collect();
        sorted
            .into_iter()
            .take(MAX_TYPING_EXCLUDED_CHANNELS)
            .map(str::to_owned)
            .collect()
    }
}

/// Hides outbound typing indicators except in excluded channels/guilds.
#[phencord_sdk::plugin_v2(
    id = "silentTyping",
    name = "SilentTyping",
    description = "Hide that you are typing",
    authors = ["aerosstube"],
    tags = ["Chat", "Privacy"],
    needs = [DynamicTheme],
    needs_v2 = [TypingPolicy],
)]
#[derive(Default)]
pub struct SilentTypingPlugin {
    policy: SilentTypingPolicy,
}

impl SilentTypingPlugin {
    pub fn policy(&self) -> &SilentTypingPolicy {
        &self.policy
    }

    pub fn should_suppress_typing(&self, channel_id: &str, guild_id: Option<&str>) -> bool {
        self.policy.should_suppress(channel_id, guild_id)
    }

    pub fn dynamic_css(&self) -> Option<&'static str> {
        self.policy.show_icon.then_some(SILENT_TYPING_ICON_CSS)
    }

    pub fn apply_policy_v2(
        &mut self,
        cx: &mut CxV2<'_, SilentTypingSettings>,
        legacy_disabled_locations: Option<&str>,
        show_icon: bool,
        context_menu: bool,
    ) -> Result<(), PluginError> {
        let next = SilentTypingPolicy::from_inputs(
            cx.settings(),
            true,
            legacy_disabled_locations,
            show_icon,
            context_menu,
        );
        let excluded = next.host_excluded_snowflakes();
        cx.presence()
            .set_typing_suppression(next.active && next.is_enabled, &excluded)?;
        let css_result = if next.show_icon {
            cx.ui().set_css(SILENT_TYPING_ICON_CSS)
        } else {
            cx.ui().clear_css()
        };
        if let Err(err) = css_result {
            let _ = cx.presence().set_typing_suppression(false, &[]);
            return Err(err.into());
        }
        self.policy = next;
        Ok(())
    }

    pub fn toggle_v2(&mut self, cx: &mut CxV2<'_, SilentTypingSettings>) -> bool {
        self.policy.is_enabled = !self.policy.is_enabled;
        let excluded = self.policy.host_excluded_snowflakes();
        let _ = cx
            .presence()
            .set_typing_suppression(self.policy.active && self.policy.is_enabled, &excluded);
        self.policy.is_enabled
    }

    pub fn enable_v2(&mut self, cx: &mut CxV2<'_, SilentTypingSettings>) -> Result<(), PluginError> {
        self.apply_policy_v2(cx, None, false, false)
    }

    pub fn on_setting_changed_v2(
        &mut self,
        cx: &mut CxV2<'_, SilentTypingSettings>,
        _key: &str,
        _value: &SettingValue,
    ) {
        let _ = self.apply_policy_v2(cx, None, self.policy.show_icon, self.policy.context_menu);
    }

    pub fn disable_v2(&mut self, cx: &mut CxV2<'_, SilentTypingSettings>) {
        self.policy = SilentTypingPolicy::default();
        let _ = cx.presence().set_typing_suppression(false, &[]);
        let _ = cx.ui().clear_css();
        let _ = cx.ui().clear_semantic_tokens();
    }
}

impl Plugin for SilentTypingPlugin {
    type Settings = SilentTypingSettings;

    fn manifest() -> PluginManifest {
        SilentTypingPlugin::manifest()
    }

    fn enable(&mut self, cx: &mut Cx<'_, Self::Settings>) -> Result<(), PluginError> {
        #[cfg(target_arch = "wasm32")]
        {
            use phencord_sdk::SettingReader;
            let mut host = phencord_sdk::wit_abi_v2::WasmHostApiV2;
            let legacy = host.get_string("disabledLocations");
            let show_icon = host.get_bool("showIcon").unwrap_or(false);
            let context_menu = host.get_bool("contextMenu").unwrap_or(false);
            let mut v2 = CxV2::with_settings(&mut host, cx.settings().clone());
            self.apply_policy_v2(&mut v2, legacy.as_deref(), show_icon, context_menu)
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
            use phencord_sdk::SettingReader;
            let mut host = phencord_sdk::wit_abi_v2::WasmHostApiV2;
            let legacy = host.get_string("disabledLocations");
            let show_icon = host.get_bool("showIcon").unwrap_or(false);
            let context_menu = host.get_bool("contextMenu").unwrap_or(false);
            let mut v2 = CxV2::with_settings(&mut host, cx.settings().clone());
            let _ = (key, value);
            let _ = self.apply_policy_v2(&mut v2, legacy.as_deref(), show_icon, context_menu);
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

impl PluginV2 for SilentTypingPlugin {
    fn manifest_v2() -> PluginManifestV2 {
        SilentTypingPlugin::manifest_v2()
    }
}

#[cfg(test)]
mod tests;
