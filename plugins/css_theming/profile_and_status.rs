use std::collections::BTreeMap;

use phencord_themes::Color;

use crate::plugins::api::{
    HookCaps, NativePlugin, PluginContext, PluginSpec, SelectChoice, SettingDef, SettingKind,
};

use super::color_helpers::{
    UNICODE_TAG_END, UNICODE_TAG_START, blend_colors, color_to_rgb_u32, rgb_u32_to_color,
    safe_parse_hex_color,
};

// ---------------------------------------------------------------------------
// 3. ColorSighted (`colorSighted`)
// ---------------------------------------------------------------------------

const COLOR_SIGHTED_SPEC: PluginSpec = PluginSpec {
    id: "colorSighted",
    name: "ColorSighted",
    description: "Removes the colorblind-friendly icons from statuses, just like 2015-2017 Discord",
    authors: &["aerosstube"],
    tags: &["Appearance", "Accessibility"],
    required: false,
    hidden: false,
    requires_restart: false,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps::DYNAMIC_THEME,
    settings: &[],
};

pub(super) struct ColorSightedPlugin;

impl NativePlugin for ColorSightedPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &COLOR_SIGHTED_SPEC
    }

    fn dynamic_css(&self, _ctx: &PluginContext<'_>) -> Option<String> {
        Some(
            ":root {\n\
             \x20   --status-positive: #009e73;\n\
             \x20   --status-positive-background: #007a59;\n\
             \x20   --status-positive-text: #ffffff;\n\
             \x20   --status-warning: #e69f00;\n\
             \x20   --status-warning-background: #b87f00;\n\
             \x20   --status-warning-text: #111214;\n\
             \x20   --status-danger: #d55e00;\n\
             \x20   --status-danger-background: #a84800;\n\
             \x20   --status-danger-text: #ffffff;\n\
             \x20   --status-online: #009e73;\n\
             \x20   --status-idle: #e69f00;\n\
             \x20   --status-dnd: #d55e00;\n\
             \x20   --status-offline: #80848e;\n\
             \x20   --status-streaming: #56b4e9;\n\
             }\n\
             [class*=\"pointerEvents\"] rect[mask*=\"status-idle\"],\n\
             [class*=\"pointerEvents\"] rect[mask*=\"status-dnd\"],\n\
             [class*=\"pointerEvents\"] rect[mask*=\"status-offline\"],\n\
             [class*=\"status\"][mask] {\n\
             \x20   mask: none !important;\n\
             \x20   border-radius: 50% !important;\n\
             }\n"
            .to_owned(),
        )
    }

    fn semantic_overrides(&self, _ctx: &PluginContext<'_>) -> BTreeMap<String, Color> {
        // High-contrast Okabe-Ito colorblind-accessible status palette.
        let mut tokens = BTreeMap::new();
        tokens.insert("status-positive".to_owned(), Color::rgba(0x00, 0x9e, 0x73, 255));
        tokens.insert(
            "status-positive-background".to_owned(),
            Color::rgba(0x00, 0x7a, 0x59, 255),
        );
        tokens.insert(
            "status-positive-text".to_owned(),
            Color::rgba(0xff, 0xff, 0xff, 255),
        );
        tokens.insert("status-warning".to_owned(), Color::rgba(0xe6, 0x9f, 0x00, 255));
        tokens.insert(
            "status-warning-background".to_owned(),
            Color::rgba(0xb8, 0x7f, 0x00, 255),
        );
        tokens.insert(
            "status-warning-text".to_owned(),
            Color::rgba(0x11, 0x12, 0x14, 255),
        );
        tokens.insert("status-danger".to_owned(), Color::rgba(0xd5, 0x5e, 0x00, 255));
        tokens.insert(
            "status-danger-background".to_owned(),
            Color::rgba(0xa8, 0x48, 0x00, 255),
        );
        tokens.insert(
            "status-danger-text".to_owned(),
            Color::rgba(0xff, 0xff, 0xff, 255),
        );
        tokens.insert("status-online".to_owned(), Color::rgba(0x00, 0x9e, 0x73, 255));
        tokens.insert("status-idle".to_owned(), Color::rgba(0xe6, 0x9f, 0x00, 255));
        tokens.insert("status-dnd".to_owned(), Color::rgba(0xd5, 0x5e, 0x00, 255));
        tokens.insert("status-offline".to_owned(), Color::rgba(0x80, 0x84, 0x8e, 255));
        tokens.insert(
            "status-streaming".to_owned(),
            Color::rgba(0x56, 0xb4, 0xe9, 255),
        );
        tokens.insert(
            "text-feedback-positive".to_owned(),
            Color::rgba(0x00, 0x9e, 0x73, 255),
        );
        tokens.insert(
            "text-feedback-warning".to_owned(),
            Color::rgba(0xe6, 0x9f, 0x00, 255),
        );
        tokens.insert(
            "text-feedback-critical".to_owned(),
            Color::rgba(0xd5, 0x5e, 0x00, 255),
        );
        tokens
    }
}

// ---------------------------------------------------------------------------
// 4. FakeProfileThemes (`fakeProfileThemes`)
// ---------------------------------------------------------------------------

const NITRO_FIRST_OPTIONS: &[SelectChoice] = &[
    SelectChoice {
        label: "Nitro colors",
        value: "true",
    },
    SelectChoice {
        label: "Fake colors",
        value: "false",
    },
];

const FAKE_PROFILE_THEMES_SETTINGS: &[SettingDef] = &[SettingDef {
    key: "nitroFirst",
    label: "Nitro First",
    description: "Default color source if both are present",
    kind: SettingKind::Select {
        default: "true",
        options: NITRO_FIRST_OPTIONS,
    },
    requires_restart: false,
}];

const FAKE_PROFILE_THEMES_SPEC: PluginSpec = PluginSpec {
    id: "fakeProfileThemes",
    name: "FakeProfileThemes",
    description: "Allows profile theming by hiding the colors in your bio thanks to invisible 3y3 encoding",
    authors: &["aerosstube"],
    tags: &["Appearance", "Customisation"],
    required: false,
    hidden: false,
    requires_restart: false,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps::DYNAMIC_THEME.union(HookCaps::INCOMING_MESSAGE),
    settings: FAKE_PROFILE_THEMES_SETTINGS,
};

/// Encodes ASCII text into invisible Unicode Tags (`U+E0000..=U+E007F`) using Vencord's 3y3 scheme.
#[allow(dead_code)]
pub fn encode_3y3_text(ascii: &str) -> String {
    let mut out = String::with_capacity(ascii.len() * 4);
    for b in ascii.bytes() {
        if b <= 0x7f {
            if let Some(ch) = char::from_u32(UNICODE_TAG_START + u32::from(b)) {
                out.push(ch);
            }
        }
    }
    out
}

/// Decodes invisible Unicode Tag characters (`U+E0000..=U+E007F`) back to ASCII text.
pub fn decode_3y3_text(input: &str) -> String {
    let mut out = String::new();
    for ch in input.chars() {
        let cp = ch as u32;
        if (UNICODE_TAG_START..=UNICODE_TAG_END).contains(&cp) {
            out.push(char::from((cp - UNICODE_TAG_START) as u8));
        }
    }
    out
}

/// Strips invisible 3y3 Unicode Tag characters (`U+E0000..=U+E007F`) from a bio string.
#[allow(dead_code)]
pub fn strip_3y3_tags(input: &str) -> String {
    input
        .chars()
        .filter(|&ch| {
            let cp = ch as u32;
            !(UNICODE_TAG_START..=UNICODE_TAG_END).contains(&cp)
        })
        .collect()
}

/// Encodes a `(primary, accent)` profile theme pair into invisible Vencord 3y3 `[#rrggbb,#rrggbb]` tags.
#[allow(dead_code)]
pub fn encode_profile_theme(primary: Color, accent: Color) -> String {
    let payload = format!(
        "[#{:02x}{:02x}{:02x},#{:02x}{:02x}{:02x}]",
        primary.r, primary.g, primary.b, accent.r, accent.g, accent.b
    );
    encode_3y3_text(&payload)
}

/// Decodes a Vencord 3y3 `[#RRGGBB,#RRGGBB]` profile theme pair hidden inside `bio`.
pub fn decode_profile_theme(bio: &str) -> Option<(Color, Color)> {
    let decoded = decode_3y3_text(bio);
    let mut rest = decoded.as_str();
    while let Some(open) = rest.find('[') {
        let after_open = &rest[open + 1..];
        let Some(close) = after_open.find(']') else {
            break;
        };
        let inside = &after_open[..close];
        if let Some((left, right)) = inside.split_once(',') {
            let left = left.trim();
            let right = right.trim();
            if left.starts_with('#') && right.starts_with('#') {
                if let (Some(p), Some(a)) = (safe_parse_hex_color(left), safe_parse_hex_color(right))
                {
                    return Some((p.with_alpha(255), a.with_alpha(255)));
                }
            }
        }
        rest = &after_open[close + 1..];
    }
    None
}

/// Resolves the active profile theme pair from Nitro colors and bio 3y3 tags, honoring `nitro_first`.
pub fn resolve_profile_theme(
    nitro_colors: Option<(Color, Color)>,
    bio: &str,
    nitro_first: bool,
) -> Option<(Color, Color)> {
    let fake_colors = decode_profile_theme(bio);
    if nitro_first {
        nitro_colors.or(fake_colors)
    } else {
        fake_colors.or(nitro_colors)
    }
}

/// Converts a resolved `(primary, accent)` profile pair into Discord Phoenix `SemanticColors` tokens.
pub fn profile_theme_semantic_tokens(primary: Color, accent: Color) -> BTreeMap<String, Color> {
    let body = blend_colors(primary, Color::rgba(0x11, 0x12, 0x14, 255), 0.45);
    let button = blend_colors(accent, primary, 0.30);
    let mut tokens = BTreeMap::new();
    tokens.insert("profile-gradient-primary-color".to_owned(), primary);
    tokens.insert("profile-gradient-secondary-color".to_owned(), accent);
    tokens.insert("profile-body-background-color".to_owned(), body);
    tokens.insert("profile-gradient-button-color".to_owned(), button);
    tokens.insert("profile-avatar-border-color".to_owned(), primary);
    tokens
}

fn fake_profile_nitro_first(ctx: &PluginContext<'_>) -> bool {
    if let Some(raw_val) = ctx
        .config
        .plugin_settings
        .get(FAKE_PROFILE_THEMES_SPEC.id)
        .and_then(|m| m.get("nitroFirst"))
    {
        if let Some(b) = raw_val.as_bool() {
            return b;
        }
    }
    !ctx.str("nitroFirst").eq_ignore_ascii_case("false")
}

pub(super) struct FakeProfileThemesPlugin;

impl NativePlugin for FakeProfileThemesPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &FAKE_PROFILE_THEMES_SPEC
    }

    fn dynamic_css(&self, ctx: &PluginContext<'_>) -> Option<String> {
        let nitro_first = fake_profile_nitro_first(ctx);
        let priority = if nitro_first { "nitro" } else { "fake" };
        let (primary, accent) = if nitro_first {
            (
                Color::rgba(0x58, 0x65, 0xf2, 255),
                Color::rgba(0x3c, 0x45, 0xa5, 255),
            )
        } else {
            (
                Color::rgba(0xeb, 0x45, 0x9e, 255),
                Color::rgba(0x58, 0x65, 0xf2, 255),
            )
        };
        Some(format!(
            ":root {{\n\
             \x20   --vc-fpt-priority: \"{priority}\";\n\
             \x20   --profile-gradient-primary-color: {};\n\
             \x20   --profile-gradient-secondary-color: {};\n\
             }}\n\
             .vc-fpt-preview {{\n\
             \x20   background: linear-gradient(180deg, var(--profile-gradient-primary-color), var(--profile-gradient-secondary-color));\n\
             }}\n",
            primary.to_hex(),
            accent.to_hex(),
        ))
    }

    fn semantic_overrides(&self, ctx: &PluginContext<'_>) -> BTreeMap<String, Color> {
        let nitro_first = fake_profile_nitro_first(ctx);
        let (primary, accent) = if nitro_first {
            (
                Color::rgba(0x58, 0x65, 0xf2, 255),
                Color::rgba(0x3c, 0x45, 0xa5, 255),
            )
        } else {
            (
                Color::rgba(0xeb, 0x45, 0x9e, 255),
                Color::rgba(0x58, 0x65, 0xf2, 255),
            )
        };
        profile_theme_semantic_tokens(primary, accent)
    }

    fn on_incoming_message(&self, msg: &mut serde_json::Value, ctx: &PluginContext<'_>) -> bool {
        let Some(author) = msg.get_mut("author").and_then(|v| v.as_object_mut()) else {
            return false;
        };
        let bio = author
            .get("bio")
            .and_then(|v| v.as_str())
            .unwrap_or("");

        let nitro_colors = author
            .get("theme_colors")
            .and_then(|v| v.as_array())
            .and_then(|arr| {
                if arr.len() >= 2 {
                    let p = arr[0].as_u64()? as u32;
                    let a = arr[1].as_u64()? as u32;
                    Some((rgb_u32_to_color(p), rgb_u32_to_color(a)))
                } else {
                    None
                }
            });

        let nitro_first = fake_profile_nitro_first(ctx);
        let Some((primary, accent)) = resolve_profile_theme(nitro_colors, bio, nitro_first) else {
            return false;
        };
        let next_colors = serde_json::json!([color_to_rgb_u32(primary), color_to_rgb_u32(accent)]);
        if author.get("theme_colors") == Some(&next_colors) {
            return false;
        }
        // Apply per-message `theme_colors` only; never poison global plugin CSS/tokens from untrusted messages.
        author.insert("theme_colors".to_owned(), next_colors);
        true
    }
}

// ---------------------------------------------------------------------------
// 7. NoProfileThemes (`noProfileThemes`)
// ---------------------------------------------------------------------------

const NO_PROFILE_THEMES_SPEC: PluginSpec = PluginSpec {
    id: "noProfileThemes",
    name: "NoProfileThemes",
    description: "Completely removes Nitro profile themes from everyone but yourself",
    authors: &["aerosstube"],
    tags: &["Appearance"],
    required: false,
    hidden: false,
    requires_restart: false,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps::DYNAMIC_THEME.union(HookCaps::INCOMING_MESSAGE),
    settings: &[],
};

pub(super) struct NoProfileThemesPlugin;

impl NativePlugin for NoProfileThemesPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &NO_PROFILE_THEMES_SPEC
    }

    fn dynamic_css(&self, _ctx: &PluginContext<'_>) -> Option<String> {
        Some(
            ":root {\n\
             \x20   --profile-gradient-primary-color: #232428;\n\
             \x20   --profile-gradient-secondary-color: #232428;\n\
             \x20   --profile-gradient-overlay-color: transparent;\n\
             \x20   --profile-body-background-color: #111214;\n\
             \x20   --profile-gradient-button-color: #4e5058;\n\
             \x20   --profile-avatar-border-color: #232428;\n\
             }\n\
             [class*=\"userProfileOuterThemed\"]:not([data-is-self=\"true\"]),\n\
             [class*=\"userPopoutOuter\"]:not([data-is-self=\"true\"]),\n\
             [class*=\"userProfileModalOuter\"]:not([data-is-self=\"true\"]) {\n\
             \x20   --profile-gradient-primary-color: var(--background-floating) !important;\n\
             \x20   --profile-gradient-secondary-color: var(--background-floating) !important;\n\
             \x20   --profile-gradient-overlay-color: transparent !important;\n\
             \x20   --profile-body-background-color: var(--background-secondary) !important;\n\
             \x20   --profile-gradient-button-color: var(--button-secondary-background) !important;\n\
             \x20   background: var(--background-floating) !important;\n\
             }\n"
            .to_owned(),
        )
    }

    fn semantic_overrides(&self, _ctx: &PluginContext<'_>) -> BTreeMap<String, Color> {
        let mut tokens = BTreeMap::new();
        tokens.insert(
            "profile-gradient-primary-color".to_owned(),
            Color::rgba(0x23, 0x24, 0x28, 255),
        );
        tokens.insert(
            "profile-gradient-secondary-color".to_owned(),
            Color::rgba(0x23, 0x24, 0x28, 255),
        );
        tokens.insert(
            "profile-gradient-overlay-color".to_owned(),
            Color::rgba(0x00, 0x00, 0x00, 0),
        );
        tokens.insert(
            "profile-body-background-color".to_owned(),
            Color::rgba(0x11, 0x12, 0x14, 255),
        );
        tokens.insert(
            "profile-body-background-hover".to_owned(),
            Color::rgba(0x2b, 0x2d, 0x31, 255),
        );
        tokens.insert(
            "profile-gradient-button-color".to_owned(),
            Color::rgba(0x4e, 0x50, 0x58, 255),
        );
        tokens.insert(
            "profile-avatar-border-color".to_owned(),
            Color::rgba(0x23, 0x24, 0x28, 255),
        );
        tokens
    }

    fn on_incoming_message(&self, msg: &mut serde_json::Value, _ctx: &PluginContext<'_>) -> bool {
        let is_self = msg
            .get("author")
            .and_then(|a| a.get("is_self"))
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        if is_self {
            return false;
        }
        let Some(author) = msg.get_mut("author").and_then(|v| v.as_object_mut()) else {
            return false;
        };
        author.remove("theme_colors").is_some()
    }
}
