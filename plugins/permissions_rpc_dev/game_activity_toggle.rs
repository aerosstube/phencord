//! GameActivityToggle plugin.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{LazyLock, RwLock};

use serde_json::json;

use crate::plugins::api::{
    HookCaps, NativePlugin, PluginContext, PluginSpec, SelectChoice, SettingDef, SettingKind,
};

// ============================================================================
// 13. GameActivityToggle
// ============================================================================

const GAME_ACTIVITY_LOCATION_OPTIONS: &[SelectChoice] = &[
    SelectChoice {
        label: "Next to Mute/Deafen",
        value: "PANEL",
    },
    SelectChoice {
        label: "Vencord Toolbox",
        value: "TOOLBOX",
    },
];

const GAME_ACTIVITY_TOGGLE_SETTINGS: &[SettingDef] = &[
    SettingDef {
        key: "oldIcon",
        label: "Old Icon",
        description: "Use the old icon style before Discord icon redesign",
        kind: SettingKind::Bool { default: false },
        requires_restart: false,
    },
    SettingDef {
        key: "location",
        label: "Location",
        description: "Where to show the game activity toggle button",
        kind: SettingKind::Select {
            default: "PANEL",
            options: GAME_ACTIVITY_LOCATION_OPTIONS,
        },
        requires_restart: false,
    },
];

const GAME_ACTIVITY_TOGGLE_SPEC: PluginSpec = PluginSpec {
    id: "gameActivityToggle",
    name: "GameActivityToggle",
    description: "Adds a button next to the mic and deafen button to toggle game activity. Right click it to toggle Spotify activity.",
    authors: &["aerosstube"],
    tags: &["Activity", "Shortcuts"],
    required: false,
    hidden: false,
    requires_restart: false,
    default_enabled: false,
    dependencies: &["_api/userSettings"],
    capabilities: HookCaps::PRESENCE
        .union(HookCaps::DYNAMIC_THEME)
        .union(HookCaps::LOCAL_STORE),
    settings: GAME_ACTIVITY_TOGGLE_SETTINGS,
};

pub(super) static GAME_ACTIVITY_TOGGLE_ENABLED: AtomicBool = AtomicBool::new(false);

/// Returns the current `GameActivityToggle` state snapshot (`show_current_game`, `show_spotify_activity`).
pub fn game_activity_state() -> GameActivityState {
    GAME_ACTIVITY_STATE
        .read()
        .map(|s| *s)
        .unwrap_or(GameActivityState {
            show_current_game: true,
            show_spotify_activity: true,
        })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GameActivityState {
    pub show_current_game: bool,
    pub show_spotify_activity: bool,
}

static GAME_ACTIVITY_STATE: LazyLock<RwLock<GameActivityState>> = LazyLock::new(|| {
    RwLock::new(GameActivityState {
        show_current_game: true,
        show_spotify_activity: true,
    })
});

/// Toggles local game activity visibility (left-click behavior) and returns the updated state.
pub fn toggle_game_activity() -> GameActivityState {
    if let Ok(mut st) = GAME_ACTIVITY_STATE.write() {
        st.show_current_game = !st.show_current_game;
        *st
    } else {
        GameActivityState {
            show_current_game: true,
            show_spotify_activity: true,
        }
    }
}

/// Toggles local Spotify activity visibility (right-click behavior) and returns the updated state.
pub fn toggle_spotify_activity() -> GameActivityState {
    if let Ok(mut st) = GAME_ACTIVITY_STATE.write() {
        st.show_spotify_activity = !st.show_spotify_activity;
        *st
    } else {
        GameActivityState {
            show_current_game: true,
            show_spotify_activity: true,
        }
    }
}

/// Returns whether the legacy controller icon should be rendered (honors `oldIcon` and legacy `oldGameActivity`).
pub fn game_activity_uses_old_icon(ctx: &PluginContext<'_>) -> bool {
    ctx.bool("oldIcon")
        || ctx
            .config
            .plugin_setting_bool(ctx.spec.id, "oldGameActivity", false)
}

pub(super) struct GameActivityTogglePlugin;

impl NativePlugin for GameActivityTogglePlugin {
    fn spec(&self) -> &'static PluginSpec {
        &GAME_ACTIVITY_TOGGLE_SPEC
    }

    fn on_enable(&self, ctx: &PluginContext<'_>) {
        GAME_ACTIVITY_TOGGLE_ENABLED.store(true, Ordering::Release);
        self.sync_theme(ctx);
        let st = game_activity_state();
        ctx.save_store(&json!({
            "showCurrentGame": st.show_current_game,
            "showSpotifyActivity": st.show_spotify_activity,
            "oldIcon": game_activity_uses_old_icon(ctx),
            "location": ctx.str("location"),
        }));
    }

    fn on_settings_changed(&self, ctx: &PluginContext<'_>) {
        self.on_enable(ctx);
    }

    fn on_disable(&self, ctx: &PluginContext<'_>) {
        GAME_ACTIVITY_TOGGLE_ENABLED.store(false, Ordering::Release);
        ctx.clear_css();
    }

    fn dynamic_css(&self, ctx: &PluginContext<'_>) -> Option<String> {
        let old_icon = if game_activity_uses_old_icon(ctx) { 1 } else { 0 };
        let loc = match ctx.str("location") {
            "TOOLBOX" => "toolbox",
            _ => "panel",
        };
        Some(format!(
            "/* Phencord: GameActivityToggle (location={loc}, oldIcon={old_icon}) */\n\
             :root {{\n\
               --phencord-game-toggle-old-icon: {old_icon};\n\
               --phencord-game-toggle-location: \"{loc}\";\n\
             }}\n\
             [class*=\"accountPanel\"] .phencord-game-activity-btn {{ display: inline-flex; }}\n"
        ))
    }
}
