use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{LazyLock, RwLock};

use phencord_common::health::{self, SubsystemStatus};
use serde::{Deserialize, Serialize};

use crate::plugins::api::{
    HookCaps, NativePlugin, PluginContext, PluginSpec, SelectChoice, SettingDef, SettingKind,
};

use super::locks::{read_lock, write_lock};

// ---------------------------------------------------------------------------
// 1. AccessGate (`_core/accessGate`) — Phencord Required Core
// ---------------------------------------------------------------------------

static ACCESS_GATE_ACTIVE: AtomicBool = AtomicBool::new(false);

const ACCESS_GATE_SPEC: PluginSpec = PluginSpec {
    id: "_core/accessGate",
    name: "AccessGate",
    description: "Unlocks Discord Phoenix client access and disables beta locks",
    authors: &["aerosstube"],
    tags: &[],
    required: true,
    hidden: false,
    requires_restart: true,
    default_enabled: true,
    dependencies: &[],
    capabilities: HookCaps::NONE,
    settings: &[],
};

pub(super) struct AccessGatePlugin;

impl NativePlugin for AccessGatePlugin {
    fn spec(&self) -> &'static PluginSpec {
        &ACCESS_GATE_SPEC
    }

    fn on_enable(&self, _ctx: &PluginContext<'_>) {
        ACCESS_GATE_ACTIVE.store(true, Ordering::Release);
        if let Some(status) = access_gate_status() {
            log::debug!(
                "core_api/accessGate: active (state={:?}, detail={})",
                status.state,
                status.detail
            );
        }
    }

    fn on_disable(&self, _ctx: &PluginContext<'_>) {
        ACCESS_GATE_ACTIVE.store(false, Ordering::Release);
    }
}

#[allow(dead_code)]
pub fn is_access_gate_active() -> bool {
    ACCESS_GATE_ACTIVE.load(Ordering::Acquire)
}

#[allow(dead_code)]
pub fn access_gate_status() -> Option<SubsystemStatus> {
    health::snapshot().subsystems.remove("access_gate")
}

// ---------------------------------------------------------------------------
// 2. Settings (`_core/settings`) — Required Core
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[allow(dead_code)]
pub enum SettingsLocation {
    Top,
    #[default]
    AboveNitro,
    BelowNitro,
    AboveActivity,
    BelowActivity,
    Bottom,
}

impl SettingsLocation {
    pub fn from_setting_str(raw: &str) -> Self {
        match raw.trim() {
            "top" => Self::Top,
            "aboveNitro" => Self::AboveNitro,
            "belowNitro" => Self::BelowNitro,
            "aboveActivity" => Self::AboveActivity,
            "belowActivity" => Self::BelowActivity,
            "bottom" => Self::Bottom,
            _ => Self::AboveNitro,
        }
    }

    #[allow(dead_code)]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Top => "top",
            Self::AboveNitro => "aboveNitro",
            Self::BelowNitro => "belowNitro",
            Self::AboveActivity => "aboveActivity",
            Self::BelowActivity => "belowActivity",
            Self::Bottom => "bottom",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[allow(dead_code)]
pub struct SettingsStateSnapshot {
    pub active: bool,
    pub settings_location: SettingsLocation,
    pub use_quick_css: bool,
    pub include_vencord_info_when_copying: bool,
}

impl Default for SettingsStateSnapshot {
    fn default() -> Self {
        Self {
            active: false,
            settings_location: SettingsLocation::AboveNitro,
            use_quick_css: true,
            include_vencord_info_when_copying: true,
        }
    }
}

static SETTINGS_STATE: LazyLock<RwLock<SettingsStateSnapshot>> =
    LazyLock::new(|| RwLock::new(SettingsStateSnapshot::default()));

const SETTINGS_LOCATION_CHOICES: &[SelectChoice] = &[
    SelectChoice {
        label: "At the very top",
        value: "top",
    },
    SelectChoice {
        label: "Above the Nitro section",
        value: "aboveNitro",
    },
    SelectChoice {
        label: "Below the Nitro section",
        value: "belowNitro",
    },
    SelectChoice {
        label: "Above Activity Settings",
        value: "aboveActivity",
    },
    SelectChoice {
        label: "Below Activity Settings",
        value: "belowActivity",
    },
    SelectChoice {
        label: "At the very bottom",
        value: "bottom",
    },
];

const SETTINGS_DEFS: &[SettingDef] = &[
    SettingDef {
        key: "settingsLocation",
        label: "Settings Location",
        description: "Where to put the Vencord settings section",
        kind: SettingKind::Select {
            default: "aboveNitro",
            options: SETTINGS_LOCATION_CHOICES,
        },
        requires_restart: false,
    },
    SettingDef {
        key: "useQuickCss",
        label: "Use QuickCSS",
        description: "Enable QuickCSS custom styling",
        kind: SettingKind::Bool { default: true },
        requires_restart: false,
    },
    SettingDef {
        key: "includeVencordInfoWhenCopying",
        label: "Include Vencord Info When Copying",
        description: "Also copy Vencord info (Vencord, Electron, Chromium) when clicking the version info in the bottom left area of the Settings page",
        kind: SettingKind::Bool { default: true },
        requires_restart: false,
    },
];

const SETTINGS_SPEC: PluginSpec = PluginSpec {
    id: "_core/settings",
    name: "Settings",
    description: "Adds Settings UI and debug info",
    authors: &["aerosstube"],
    tags: &[],
    required: true,
    hidden: false,
    requires_restart: true,
    default_enabled: true,
    dependencies: &[],
    capabilities: HookCaps::NONE,
    settings: SETTINGS_DEFS,
};

pub(super) struct SettingsPlugin;

impl SettingsPlugin {
    fn sync_state(ctx: &PluginContext<'_>) {
        let location = SettingsLocation::from_setting_str(ctx.str("settingsLocation"));
        let use_quick_css = ctx.bool("useQuickCss") && ctx.config.custom_css_enabled;
        let include_info = ctx.bool("includeVencordInfoWhenCopying");
        let mut st = write_lock(&SETTINGS_STATE);
        st.active = true;
        st.settings_location = location;
        st.use_quick_css = use_quick_css;
        st.include_vencord_info_when_copying = include_info;
    }
}

impl NativePlugin for SettingsPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &SETTINGS_SPEC
    }

    fn on_enable(&self, ctx: &PluginContext<'_>) {
        Self::sync_state(ctx);
    }

    fn on_settings_changed(&self, ctx: &PluginContext<'_>) {
        Self::sync_state(ctx);
    }

    fn on_disable(&self, _ctx: &PluginContext<'_>) {
        *write_lock(&SETTINGS_STATE) = SettingsStateSnapshot::default();
    }
}

#[allow(dead_code)]
pub fn settings_state() -> SettingsStateSnapshot {
    *read_lock(&SETTINGS_STATE)
}

#[allow(dead_code)]
pub fn format_version_copy_info(base_version: &str) -> String {
    let st = settings_state();
    if !st.active || !st.include_vencord_info_when_copying {
        return base_version.to_owned();
    }
    let trimmed = base_version.trim_end();
    format!(
        "{trimmed}\nPhencord Native ({}/{}), QuickCSS: {}",
        std::env::consts::OS,
        std::env::consts::ARCH,
        if st.use_quick_css { "on" } else { "off" }
    )
}
