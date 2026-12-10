use crate::plugins::api::{
    HookCaps, NativePlugin, PluginContext, PluginSpec, SettingDef, SettingKind,
};

// ---------------------------------------------------------------------------
// 6. BetterSearch
// ---------------------------------------------------------------------------

pub const BETTER_SEARCH_SPEC: PluginSpec = PluginSpec {
    id: "betterSearch",
    name: "BetterSearch",
    description: "Allows you to use channel message search options that aren't normally available",
    authors: &["aerosstube"],
    tags: &[],
    required: false,
    hidden: false,
    requires_restart: true,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps::DYNAMIC_THEME,
    settings: &[],
};

/// Extended Discord channel search filter tokens unlocked by `BetterSearch`.
pub const EXTENDED_SEARCH_FILTERS: &[&str] = &[
    "from:",
    "mentions:",
    "has:",
    "before:",
    "during:",
    "after:",
    "in:",
    "pinned:",
    "author_type:",
];

pub struct BetterSearchPlugin;

impl NativePlugin for BetterSearchPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &BETTER_SEARCH_SPEC
    }

    fn dynamic_css(&self, _ctx: &PluginContext<'_>) -> Option<String> {
        Some(format!(
            "/* Phencord: BetterSearch */\n\
             :root {{\n\
               --phencord-better-search: 1;\n\
               --phencord-better-search-filter-count: {};\n\
             }}\n\
             [class*=\"searchFilter_\"],\n\
             [class*=\"searchAnswer_\"] {{\n\
               max-width: none;\n\
             }}\n\
             [class*=\"resultsGroup_\"] {{\n\
               max-height: 70vh;\n\
               overflow-y: auto;\n\
             }}\n",
            EXTENDED_SEARCH_FILTERS.len()
        ))
    }
}

// ---------------------------------------------------------------------------
// 7. BetterSettings
// ---------------------------------------------------------------------------

const BETTER_SETTINGS_SETTINGS: &[SettingDef] = &[
    SettingDef {
        key: "disableFade",
        label: "Disable Fade",
        description: "Disable the crossfade animation",
        kind: SettingKind::Bool { default: true },
        requires_restart: true,
    },
    SettingDef {
        key: "organizeMenu",
        label: "Organize Menu",
        description: "Organizes the settings cog context menu into categories",
        kind: SettingKind::Bool { default: true },
        requires_restart: true,
    },
    SettingDef {
        key: "eagerLoad",
        label: "Eager Load",
        description: "Removes the loading delay when opening the menu for the first time",
        kind: SettingKind::Bool { default: true },
        requires_restart: true,
    },
];

pub const BETTER_SETTINGS_SPEC: PluginSpec = PluginSpec {
    id: "betterSettings",
    name: "BetterSettings",
    description: "Enhances your settings-menu-opening experience",
    authors: &["aerosstube"],
    tags: &["Appearance", "Customisation", "Organisation"],
    required: false,
    hidden: false,
    requires_restart: false,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps::DYNAMIC_THEME,
    settings: BETTER_SETTINGS_SETTINGS,
};

pub struct BetterSettingsPlugin;

impl NativePlugin for BetterSettingsPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &BETTER_SETTINGS_SPEC
    }

    fn dynamic_css(&self, ctx: &PluginContext<'_>) -> Option<String> {
        let disable_fade = ctx.bool("disableFade");
        let organize_menu = ctx.bool("organizeMenu");
        let eager_load = ctx.bool("eagerLoad");

        let mut css = format!(
            "/* Phencord: BetterSettings */\n\
             :root {{\n\
               --phencord-better-settings-disable-fade: {};\n\
               --phencord-better-settings-organize-menu: {};\n\
               --phencord-better-settings-eager-load: {};\n\
             }}\n",
            u8::from(disable_fade),
            u8::from(organize_menu),
            u8::from(eager_load),
        );

        if disable_fade {
            css.push_str(
                "[class*=\"layers_\"] > [class*=\"layer_\"],\n\
                 [class*=\"standardSidebarView_\"] {\n\
                   transition: none !important;\n\
                   animation: none !important;\n\
                 }\n",
            );
        }
        if organize_menu {
            css.push_str(
                "[id=\"user-settings-cog\"] [role=\"group\"] {\n\
                   padding-block: 4px;\n\
                   border-bottom: 1px solid var(--background-modifier-accent, rgba(255,255,255,0.08));\n\
                 }\n",
            );
        }
        if eager_load {
            css.push_str(
                "[class*=\"standardSidebarView_\"] [class*=\"sidebarRegion_\"],\n\
                 [class*=\"standardSidebarView_\"] [class*=\"contentRegion_\"] {\n\
                   content-visibility: visible;\n\
                 }\n",
            );
        }

        Some(css)
    }
}
