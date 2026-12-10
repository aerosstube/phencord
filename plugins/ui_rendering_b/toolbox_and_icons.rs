//! `VencordToolbox` and `ViewIcons` native plugins.

use super::helpers::setting_select_value;
use crate::plugins::api::{
    HookCaps, NativePlugin, PluginContext, PluginSpec, SelectChoice, SettingDef, SettingKind,
};

// ===========================================================================
// 15. VencordToolbox (`vencordToolbox`)
// ===========================================================================

const VENCORD_TOOLBOX_SETTINGS: &[SettingDef] = &[SettingDef {
    key: "showPluginMenu",
    label: "Show Plugin Menu",
    description: "Show the plugins menu in the toolbox",
    kind: SettingKind::Bool { default: true },
    requires_restart: false,
}];

/// Returns the quick-action entries rendered inside the VencordToolbox titlebar menu.
pub fn toolbox_quick_actions(show_plugin_menu: bool) -> Vec<&'static str> {
    let mut actions = vec!["Open QuickCSS", "Reload Themes", "Toggle Safe Mode"];
    if show_plugin_menu {
        actions.push("Plugins");
    }
    actions
}

pub struct VencordToolboxPlugin;

pub const VENCORD_TOOLBOX_SPEC: PluginSpec = PluginSpec {
    id: "vencordToolbox",
    name: "VencordToolbox",
    description: "Adds a button to the titlebar that houses Vencord quick actions",
    authors: &["aerosstube"],
    tags: &["Utility", "Developers"],
    required: false,
    hidden: false,
    requires_restart: false,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps::DYNAMIC_THEME,
    settings: VENCORD_TOOLBOX_SETTINGS,
};

impl NativePlugin for VencordToolboxPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &VENCORD_TOOLBOX_SPEC
    }

    fn dynamic_css(&self, ctx: &PluginContext<'_>) -> Option<String> {
        let show_plugin_menu = ctx.bool("showPluginMenu");
        let action_count = toolbox_quick_actions(show_plugin_menu).len();
        let submenu_disp = if show_plugin_menu { "block" } else { "none" };
        Some(format!(
            ":root {{ --phencord-toolbox-show-plugin-menu: {}; --phencord-toolbox-action-count: {action_count}; }}\n\
             .vc-toolbox-btn {{ display: inline-flex; align-items: center; justify-content: center; width: 28px; height: 28px; border-radius: 4px; cursor: pointer; }}\n\
             .vc-toolbox-btn:hover {{ background-color: var(--background-modifier-hover); }}\n\
             .vc-toolbox-plugin-submenu {{ display: {submenu_disp} !important; }}\n",
            u8::from(show_plugin_menu),
        ))
    }
}

// ===========================================================================
// 16. ViewIcons (`viewIcons`)
// ===========================================================================

const VIEW_ICONS_FORMAT_OPTIONS: &[SelectChoice] = &[
    SelectChoice {
        label: "webp",
        value: "webp",
    },
    SelectChoice {
        label: "png",
        value: "png",
    },
    SelectChoice {
        label: "jpg",
        value: "jpg",
    },
];

const VIEW_ICONS_SIZE_OPTIONS: &[SelectChoice] = &[
    SelectChoice {
        label: "128",
        value: "128",
    },
    SelectChoice {
        label: "256",
        value: "256",
    },
    SelectChoice {
        label: "512",
        value: "512",
    },
    SelectChoice {
        label: "1024",
        value: "1024",
    },
    SelectChoice {
        label: "2048",
        value: "2048",
    },
    SelectChoice {
        label: "4096",
        value: "4096",
    },
];

const VIEW_ICONS_SETTINGS: &[SettingDef] = &[
    SettingDef {
        key: "format",
        label: "Format",
        description: "Choose the image format to use for non-animated images. Animated images will always use .webp",
        kind: SettingKind::Select {
            default: "webp",
            options: VIEW_ICONS_FORMAT_OPTIONS,
        },
        requires_restart: false,
    },
    SettingDef {
        key: "imgSize",
        label: "Image Size",
        description: "The image size to use",
        kind: SettingKind::Select {
            default: "1024",
            options: VIEW_ICONS_SIZE_OPTIONS,
        },
        requires_restart: false,
    },
];

/// Builds a full-resolution Discord CDN icon/banner URL honoring `format` and `imgSize`.
/// Animated hashes (`a_*`) always use `.webp` with `animated=true`, matching Vencord.
#[allow(dead_code)]
pub fn build_view_icon_url(cdn_base: &str, hash: &str, format: &str, size: &str) -> String {
    let clean_base = cdn_base.trim_end_matches('/');
    let valid_size = match size {
        "128" | "256" | "512" | "1024" | "2048" | "4096" => size,
        _ => "1024",
    };
    if hash.starts_with("a_") {
        format!("{clean_base}/{hash}.webp?size={valid_size}&animated=true")
    } else {
        let ext = match format {
            "png" | "jpg" | "webp" => format,
            _ => "webp",
        };
        format!("{clean_base}/{hash}.{ext}?size={valid_size}")
    }
}

static LIVE_VIEW_ICONS: std::sync::LazyLock<
    std::sync::Mutex<std::collections::BTreeMap<String, (String, String)>>,
> = std::sync::LazyLock::new(|| std::sync::Mutex::new(std::collections::BTreeMap::new()));

/// Returns recent `(label, cdn_url)` avatar/icon/banner links captured by `ViewIcons`.
pub fn live_icons_snapshot() -> Vec<(String, String)> {
    LIVE_VIEW_ICONS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .values()
        .take(12)
        .cloned()
        .collect()
}

pub struct ViewIconsPlugin;

pub const VIEW_ICONS_SPEC: PluginSpec = PluginSpec {
    id: "viewIcons",
    name: "ViewIcons",
    description: "Makes avatars and banners in user profiles clickable, adds View Icon/Banner/Avatar Decoration entries in the user, server and group channel context menu.",
    authors: &["aerosstube"],
    tags: &["Media", "Servers", "Appearance"],
    required: false,
    hidden: false,
    requires_restart: false,
    default_enabled: false,
    dependencies: &["_api/dynamicImageModalApi"],
    capabilities: HookCaps::GATEWAY
        .union(HookCaps::INCOMING_MESSAGE)
        .union(HookCaps::DYNAMIC_THEME),
    settings: VIEW_ICONS_SETTINGS,
};

impl NativePlugin for ViewIconsPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &VIEW_ICONS_SPEC
    }

    fn on_gateway_event(&self, event: &str, data: &serde_json::Value, ctx: &PluginContext<'_>) {
        let fmt = setting_select_value(ctx, "format");
        let size = setting_select_value(ctx, "imgSize");
        let mut map = LIVE_VIEW_ICONS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut record_guild = |g: &serde_json::Value| {
            let Some(id) = g.get("id").and_then(|v| v.as_str()) else {
                return;
            };
            let name = g
                .get("properties")
                .and_then(|p| p.get("name"))
                .or_else(|| g.get("name"))
                .and_then(|v| v.as_str())
                .unwrap_or(id);
            let icon = g
                .get("properties")
                .and_then(|p| p.get("icon"))
                .or_else(|| g.get("icon"))
                .and_then(|v| v.as_str());
            if let Some(hash) = icon {
                if !hash.is_empty() && (map.len() < 48 || map.contains_key(id)) {
                    let url = build_view_icon_url(
                        &format!("https://cdn.discordapp.com/icons/{id}"),
                        hash,
                        &fmt,
                        &size,
                    );
                    map.insert(id.to_owned(), (format!("Server: {name}"), url));
                }
            }
        };
        match event {
            "READY" => {
                if let Some(guilds) = data.get("guilds").and_then(|v| v.as_array()) {
                    for g in guilds {
                        record_guild(g);
                    }
                }
            }
            "GUILD_CREATE" | "GUILD_UPDATE" => record_guild(data),
            _ => {}
        }
    }

    fn on_incoming_message(&self, msg: &mut serde_json::Value, ctx: &PluginContext<'_>) -> bool {
        let Some(a) = msg.get("author") else {
            return false;
        };
        let (Some(id), Some(hash)) = (
            a.get("id").and_then(|v| v.as_str()),
            a.get("avatar").and_then(|v| v.as_str()),
        ) else {
            return false;
        };
        if hash.is_empty() {
            return false;
        }
        let name = a
            .get("global_name")
            .or_else(|| a.get("username"))
            .and_then(|v| v.as_str())
            .unwrap_or(id);
        let fmt = setting_select_value(ctx, "format");
        let size = setting_select_value(ctx, "imgSize");
        let url = build_view_icon_url(
            &format!("https://cdn.discordapp.com/avatars/{id}"),
            hash,
            &fmt,
            &size,
        );
        let mut map = LIVE_VIEW_ICONS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let key = format!("user:{id}");
        if map.len() < 48 || map.contains_key(&key) {
            map.insert(key, (format!("Avatar: {name}"), url));
        }
        false
    }

    fn on_disable(&self, ctx: &PluginContext<'_>) {
        LIVE_VIEW_ICONS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clear();
        ctx.clear_css();
        ctx.clear_semantic_tokens();
    }

    fn dynamic_css(&self, ctx: &PluginContext<'_>) -> Option<String> {
        let fmt = match setting_select_value(ctx, "format").as_str() {
            "png" => "png",
            "jpg" => "jpg",
            _ => "webp",
        };
        let size_raw = setting_select_value(ctx, "imgSize");
        let size = match size_raw.as_str() {
            "128" | "256" | "512" | "1024" | "2048" | "4096" => size_raw.as_str(),
            _ => "1024",
        };
        Some(format!(
            ":root {{\n\
               --phencord-view-icons-format: \"{fmt}\";\n\
               --phencord-view-icons-size: {size}px;\n\
             }}\n\
             [class*=\"userProfile\"] [class*=\"avatar\"],\n\
             [class*=\"userProfile\"] [class*=\"banner\"] {{\n\
               cursor: pointer;\n\
               transition: filter 120ms ease;\n\
             }}\n\
             [class*=\"userProfile\"] [class*=\"avatar\"]:hover,\n\
             [class*=\"userProfile\"] [class*=\"banner\"]:hover {{\n\
               filter: brightness(1.08);\n\
             }}\n"
        ))
    }
}
