//! Native `css_theming` plugin batch (10 Vencord plugins).
//!
//! All plugins in this module are disabled by default (`default_enabled: false`) and declare
//! [`HookCaps::DYNAMIC_THEME`], so enabling any plugin immediately applies live `ManaTheme`
//! `SemanticColors` token overrides and CSS rules via `ThemeEngine`, and disabling reverts cleanly.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use phencord_themes::Color;

use crate::plugins::api::{
    deterministic_irc_color, hsl_to_color, mutate_json_content, parse_hex_color, parse_id_list,
    HookCaps, NativePlugin, PluginContext, PluginSpec, SelectChoice, SettingDef, SettingKind,
};

/// Returns all 10 native plugins in the `css_theming` Vencord batch.
pub fn plugins() -> Vec<Box<dyn NativePlugin>> {
    vec![
        Box::new(BlurNsfwPlugin),
        Box::new(ClientThemePlugin),
        Box::new(ColorSightedPlugin),
        Box::new(FakeProfileThemesPlugin),
        Box::new(FixCodeblockGapPlugin),
        Box::new(IrcColorsPlugin),
        Box::new(NoProfileThemesPlugin),
        Box::new(PlainFolderIconPlugin),
        Box::new(RoleColorEverywherePlugin),
        Box::new(ThemeAttributesPlugin),
    ]
}

// ---------------------------------------------------------------------------
// Shared Pure-Rust Color & Formatting Helpers
// ---------------------------------------------------------------------------

const DEFAULT_CLIENT_THEME_HEX: &str = "313338";
const UNICODE_TAG_START: u32 = 0xE0000;
const UNICODE_TAG_END: u32 = 0xE007F;

/// Safe wrapper around [`parse_hex_color`] that rejects non-ASCII input before slicing.
pub fn safe_parse_hex_color(input: &str) -> Option<Color> {
    let trimmed = input.trim().trim_start_matches('#');
    if !trimmed.is_ascii() {
        return None;
    }
    parse_hex_color(input)
}

/// Converts an opaque sRGB [`Color`] into `(hue_deg 0..360, sat_pct 0..=100, light_pct 0..=100)`.
pub fn rgb_to_hsl(color: Color) -> (f64, f64, f64) {
    let r = f64::from(color.r) / 255.0;
    let g = f64::from(color.g) / 255.0;
    let b = f64::from(color.b) / 255.0;

    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let l = (max + min) * 0.5;
    let d = max - min;

    if d <= 1e-9 {
        return (0.0, 0.0, l * 100.0);
    }

    let s = if l > 0.5 {
        d / (2.0 - max - min)
    } else {
        d / (max + min)
    };

    let h_raw = if (max - r).abs() <= 1e-9 {
        ((g - b) / d) + if g < b { 6.0 } else { 0.0 }
    } else if (max - g).abs() <= 1e-9 {
        ((b - r) / d) + 2.0
    } else {
        ((r - g) / d) + 4.0
    };

    ((h_raw * 60.0).rem_euclid(360.0), s * 100.0, l * 100.0)
}

/// Linearly interpolates two RGBA colors by `t` in `0.0..=1.0`.
pub fn blend_colors(a: Color, b: Color, t: f64) -> Color {
    let t = t.clamp(0.0, 1.0);
    let inv = 1.0 - t;
    let mix = |ca: u8, cb: u8| -> u8 {
        (f64::from(ca) * inv + f64::from(cb) * t)
            .round()
            .clamp(0.0, 255.0) as u8
    };
    Color::rgba(mix(a.r, b.r), mix(a.g, b.g), mix(a.b, b.b), mix(a.a, b.a))
}

fn shift_surface(h: f64, s: f64, base_l: f64, delta_l: f64, sat_scale: f64) -> Color {
    hsl_to_color(
        h,
        (s * sat_scale).clamp(0.0, 100.0),
        (base_l + delta_l).clamp(2.0, 96.0),
    )
}

fn sanitize_css_attr(raw: &str) -> String {
    raw.chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .collect()
}

fn color_to_rgb_u32(c: Color) -> u32 {
    (u32::from(c.r) << 16) | (u32::from(c.g) << 8) | u32::from(c.b)
}

fn rgb_u32_to_color(rgb: u32) -> Color {
    Color::rgba(
        ((rgb >> 16) & 0xff) as u8,
        ((rgb >> 8) & 0xff) as u8,
        (rgb & 0xff) as u8,
        255,
    )
}

// ---------------------------------------------------------------------------
// 1. BlurNSFW (`blurNsfw`)
// ---------------------------------------------------------------------------

const BLUR_NSFW_SETTINGS: &[SettingDef] = &[
    SettingDef {
        key: "blurAmount",
        label: "Blur Amount",
        description: "Blur Amount (in pixels)",
        kind: SettingKind::Number {
            default: 10.0,
            min: 0.0,
            max: 100.0,
            step: 1.0,
            unit: "px",
        },
        requires_restart: false,
    },
    SettingDef {
        key: "ignoredChannels",
        label: "Ignored Channels",
        description: "List of channel IDs to not blur attachments in, separated by a space or comma",
        kind: SettingKind::String {
            default: "",
            placeholder: "123456789012345678, ...",
        },
        requires_restart: false,
    },
];

const BLUR_NSFW_SPEC: PluginSpec = PluginSpec {
    id: "blurNsfw",
    name: "BlurNSFW",
    description: "Blur attachments in NSFW channels until hovered",
    authors: &["aerosstube"],
    tags: &["Privacy", "Appearance"],
    required: false,
    hidden: false,
    requires_restart: true,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps::DYNAMIC_THEME.union(HookCaps::INCOMING_MESSAGE),
    settings: BLUR_NSFW_SETTINGS,
};

struct BlurNsfwPlugin;

fn is_media_attachment(att: &serde_json::Map<String, serde_json::Value>) -> bool {
    if let Some(ct) = att.get("content_type").and_then(|v| v.as_str()) {
        if ct.starts_with("image/") || ct.starts_with("video/") {
            return true;
        }
    }
    if att.get("width").and_then(|v| v.as_u64()).is_some()
        || att.get("height").and_then(|v| v.as_u64()).is_some()
    {
        return true;
    }
    if let Some(name) = att.get("filename").and_then(|v| v.as_str()) {
        let lower = name.to_ascii_lowercase();
        const EXTS: &[&str] = &[
            ".png", ".jpg", ".jpeg", ".gif", ".webp", ".avif", ".bmp", ".mp4", ".webm", ".mov",
            ".mkv",
        ];
        if EXTS.iter().any(|ext| lower.ends_with(ext)) {
            return true;
        }
    }
    false
}

impl NativePlugin for BlurNsfwPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &BLUR_NSFW_SPEC
    }

    fn dynamic_css(&self, ctx: &PluginContext<'_>) -> Option<String> {
        let blur_px = ctx.f64("blurAmount").clamp(0.0, 100.0);
        let ignored = parse_id_list(ctx.str("ignoredChannels"));

        let mut css = format!(
            ":root {{\n\
             \x20   --vc-blur-nsfw-amount: {blur_px:.1}px;\n\
             \x20   --spoiler-hidden-background: #1a1b1e;\n\
             }}\n\
             .vc-nsfw-img img,\n\
             .vc-nsfw-img video,\n\
             [data-nsfw=\"true\"] [class*=\"imageWrapper\"] img,\n\
             [data-nsfw=\"true\"] [class*=\"imageWrapper\"] video,\n\
             [data-nsfw=\"true\"] [class*=\"embedMedia\"] img,\n\
             [data-nsfw=\"true\"] [class*=\"embedMedia\"] video {{\n\
             \x20   filter: blur({blur_px:.1}px);\n\
             \x20   transition: filter 0.15s ease-out;\n\
             }}\n\
             .vc-nsfw-img:hover img,\n\
             .vc-nsfw-img:hover video,\n\
             [data-nsfw=\"true\"] [class*=\"imageWrapper\"]:hover img,\n\
             [data-nsfw=\"true\"] [class*=\"imageWrapper\"]:hover video,\n\
             [data-nsfw=\"true\"] [class*=\"embedMedia\"]:hover img,\n\
             [data-nsfw=\"true\"] [class*=\"embedMedia\"]:hover video {{\n\
             \x20   filter: blur(0px);\n\
             }}\n"
        );

        for ch in ignored {
            let safe_ch = sanitize_css_attr(ch);
            if safe_ch.is_empty() {
                continue;
            }
            let _ = writeln!(
                css,
                "[data-channel-id=\"{safe_ch}\"] .vc-nsfw-img img,\n\
                 [data-channel-id=\"{safe_ch}\"] .vc-nsfw-img video,\n\
                 [data-channel-id=\"{safe_ch}\"] [class*=\"imageWrapper\"] img,\n\
                 [data-channel-id=\"{safe_ch}\"] [class*=\"imageWrapper\"] video {{\n\
                 \x20   filter: none !important;\n\
                 }}"
            );
        }

        Some(css)
    }

    fn semantic_overrides(&self, ctx: &PluginContext<'_>) -> BTreeMap<String, Color> {
        let mut tokens = BTreeMap::new();
        let blur_px = ctx.f64("blurAmount").clamp(0.0, 100.0);
        if blur_px > 0.0 {
            let alpha = ((blur_px / 100.0) * 90.0 + 150.0).round().clamp(150.0, 240.0) as u8;
            tokens.insert(
                "spoiler-hidden-background".to_owned(),
                Color::rgba(0x1a, 0x1b, 0x1e, alpha),
            );
        }
        tokens
    }

    fn on_incoming_message(&self, msg: &mut serde_json::Value, ctx: &PluginContext<'_>) -> bool {
        let blur_px = ctx.f64("blurAmount").clamp(0.0, 100.0);
        if blur_px <= 0.0 {
            return false;
        }

        let is_nsfw = msg
            .get("nsfw")
            .and_then(|v| v.as_bool())
            .unwrap_or(false)
            || msg
                .get("channel")
                .and_then(|c| c.get("nsfw"))
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
        if !is_nsfw {
            return false;
        }

        if let Some(channel_id) = msg.get("channel_id").and_then(|v| v.as_str()) {
            let ignored = parse_id_list(ctx.str("ignoredChannels"));
            if ignored.contains(&channel_id) {
                return false;
            }
        }

        let mut modified = false;
        if let Some(attachments) = msg.get_mut("attachments").and_then(|v| v.as_array_mut()) {
            for att in attachments {
                let Some(obj) = att.as_object_mut() else {
                    continue;
                };
                if !is_media_attachment(obj) {
                    continue;
                }
                obj.insert("phencord_blur_nsfw".to_owned(), serde_json::Value::Bool(true));
                obj.insert("phencord_blur_px".to_owned(), serde_json::json!(blur_px));
                if let Some(name) = obj.get("filename").and_then(|v| v.as_str()) {
                    if !name.starts_with("SPOILER_") {
                        obj.insert(
                            "filename".to_owned(),
                            serde_json::Value::String(format!("SPOILER_{name}")),
                        );
                    }
                }
                modified = true;
            }
        }
        if let Some(embeds) = msg.get_mut("embeds").and_then(|v| v.as_array_mut()) {
            for embed in embeds {
                let Some(obj) = embed.as_object_mut() else {
                    continue;
                };
                let has_media = obj.contains_key("image")
                    || obj.contains_key("video")
                    || obj.contains_key("thumbnail");
                if has_media {
                    obj.insert("phencord_blur_nsfw".to_owned(), serde_json::Value::Bool(true));
                    obj.insert("phencord_blur_px".to_owned(), serde_json::json!(blur_px));
                    modified = true;
                }
            }
        }
        modified
    }
}

// ---------------------------------------------------------------------------
// 2. ClientTheme (`clientTheme`)
// ---------------------------------------------------------------------------

const CLIENT_THEME_SETTINGS: &[SettingDef] = &[
    SettingDef {
        key: "color",
        label: "Color",
        description: "",
        kind: SettingKind::String {
            default: DEFAULT_CLIENT_THEME_HEX,
            placeholder: DEFAULT_CLIENT_THEME_HEX,
        },
        requires_restart: false,
    },
    SettingDef {
        key: "resetColor",
        label: "Reset Color",
        description: "",
        kind: SettingKind::Bool { default: false },
        requires_restart: false,
    },
];

const CLIENT_THEME_SPEC: PluginSpec = PluginSpec {
    id: "clientTheme",
    name: "ClientTheme",
    description: "Recreation of the old client theme experiment. Add a color to your Discord client theme",
    authors: &["aerosstube"],
    tags: &["Appearance", "Customisation"],
    required: false,
    hidden: false,
    requires_restart: false,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps::DYNAMIC_THEME,
    settings: CLIENT_THEME_SETTINGS,
};

/// Generates a full harmonious Discord Phoenix `SemanticColors` palette derived from `hex`
/// (falls back to `"313338"` on malformed input).
pub fn build_client_theme_palette(hex: &str) -> BTreeMap<String, Color> {
    let base = safe_parse_hex_color(hex)
        .or_else(|| safe_parse_hex_color(DEFAULT_CLIENT_THEME_HEX))
        .unwrap_or(Color::rgba(0x31, 0x33, 0x38, 255))
        .with_alpha(255);

    let (h, s, l) = rgb_to_hsl(base);
    let is_light = l > 55.0;
    let dir = if is_light { -1.0 } else { 1.0 };

    // Core canvas hierarchy derived via luminance offsets around the user's base color.
    let base_low = base;
    let base_lower = shift_surface(h, s, l, -3.5 * dir, 1.04);
    let base_lowest = shift_surface(h, s, l, -7.0 * dir, 1.08);
    let surface_high = shift_surface(h, s, l, 4.0 * dir, 1.02);
    let surface_higher = shift_surface(h, s, l, 6.5 * dir, 1.05);
    let surface_highest = shift_surface(h, s, l, 9.0 * dir, 1.08);
    let mod_subtle = shift_surface(h, s, l, 5.5 * dir, 1.08);
    let mod_normal = shift_surface(h, s, l, 9.5 * dir, 1.14);
    let mod_strong = shift_surface(h, s, l, 13.5 * dir, 1.20);

    // Brand accent harmonizing with the base hue while remaining vibrant and legible.
    let brand_sat = (s + 30.0).clamp(38.0, 84.0);
    let brand_light = if is_light { 44.0 } else { 56.0 };
    let brand = hsl_to_color(h, brand_sat, brand_light);

    let border_subtle = shift_surface(h, s, l, 8.0 * dir, 0.85);
    let border_normal = shift_surface(h, s, l, 13.0 * dir, 0.90);

    let (text_strong, text_default, text_muted) = if is_light {
        (
            hsl_to_color(h, (s * 0.30).min(20.0), 10.0),
            hsl_to_color(h, (s * 0.28).min(22.0), 20.0),
            hsl_to_color(h, (s * 0.25).min(24.0), 42.0),
        )
    } else {
        (
            hsl_to_color(h, (s * 0.25).min(18.0), 96.0),
            hsl_to_color(h, (s * 0.25).min(20.0), 86.0),
            hsl_to_color(h, (s * 0.30).min(22.0), 63.0),
        )
    };

    let mut tokens = BTreeMap::new();
    // Primary Phoenix SemanticColors surface tokens
    tokens.insert("background-base-low".to_owned(), base_low);
    tokens.insert("background-base-lower".to_owned(), base_lower);
    tokens.insert("background-base-lowest".to_owned(), base_lowest);
    tokens.insert("background-surface-high".to_owned(), surface_high);
    tokens.insert("background-surface-higher".to_owned(), surface_higher);
    tokens.insert("background-surface-highest".to_owned(), surface_highest);
    tokens.insert("background-mod-subtle".to_owned(), mod_subtle);
    tokens.insert("background-mod-normal".to_owned(), mod_normal);
    tokens.insert("background-mod-strong".to_owned(), mod_strong);
    tokens.insert("background-brand".to_owned(), brand);

    // Discord Web / Phoenix legacy aliases for complete UI coverage
    tokens.insert("bg-base-primary".to_owned(), base_low);
    tokens.insert("bg-base-secondary".to_owned(), base_lower);
    tokens.insert("bg-base-tertiary".to_owned(), base_lowest);
    tokens.insert("background-primary".to_owned(), base_low);
    tokens.insert("background-secondary".to_owned(), base_lower);
    tokens.insert("background-tertiary".to_owned(), base_lowest);
    tokens.insert("background-floating".to_owned(), surface_highest);
    tokens.insert("background-accent".to_owned(), brand);
    tokens.insert("brand-500".to_owned(), brand);
    tokens.insert("channeltextarea-background".to_owned(), surface_high);
    tokens.insert("input-background".to_owned(), surface_high);
    tokens.insert("card-background-default".to_owned(), surface_high);
    tokens.insert("modal-background".to_owned(), surface_higher);
    tokens.insert("modal-footer-background".to_owned(), base_lower);
    tokens.insert("background-modifier-hover".to_owned(), mod_subtle);
    tokens.insert("background-modifier-selected".to_owned(), mod_normal);
    tokens.insert("border-subtle".to_owned(), border_subtle);
    tokens.insert("border-normal".to_owned(), border_normal);
    tokens.insert("text-strong".to_owned(), text_strong);
    tokens.insert("header-primary".to_owned(), text_strong);
    tokens.insert("text-default".to_owned(), text_default);
    tokens.insert("text-primary".to_owned(), text_default);
    tokens.insert("text-normal".to_owned(), text_default);
    tokens.insert("header-secondary".to_owned(), text_default);
    tokens.insert("text-muted".to_owned(), text_muted);
    tokens.insert("text-subtle".to_owned(), text_muted);
    tokens
}

struct ClientThemePlugin;

impl ClientThemePlugin {
    fn effective_hex<'a>(ctx: &'a PluginContext<'a>) -> &'a str {
        if ctx.bool("resetColor") {
            DEFAULT_CLIENT_THEME_HEX
        } else {
            let raw = ctx.str("color").trim();
            if raw.is_empty() {
                DEFAULT_CLIENT_THEME_HEX
            } else {
                raw
            }
        }
    }
}

impl NativePlugin for ClientThemePlugin {
    fn spec(&self) -> &'static PluginSpec {
        &CLIENT_THEME_SPEC
    }

    fn dynamic_css(&self, ctx: &PluginContext<'_>) -> Option<String> {
        let palette = build_client_theme_palette(Self::effective_hex(ctx));
        let base = palette
            .get("background-base-low")
            .copied()
            .unwrap_or(Color::rgba(0x31, 0x33, 0x38, 255));
        let (h, s, l) = rgb_to_hsl(base);

        let hex_of = |k: &str| -> String {
            palette
                .get(k)
                .copied()
                .unwrap_or(base)
                .to_hex()
        };

        Some(format!(
            ":root {{\n\
             \x20   --theme-h: {h:.1}deg;\n\
             \x20   --theme-s: {s:.1}%;\n\
             \x20   --theme-l: {l:.1}%;\n\
             \x20   --background-primary: {};\n\
             \x20   --background-secondary: {};\n\
             \x20   --background-tertiary: {};\n\
             \x20   --channeltextarea-background: {};\n\
             \x20   --background-floating: {};\n\
             \x20   --background-modifier-hover: {};\n\
             \x20   --background-modifier-selected: {};\n\
             \x20   --brand-experiment: {};\n\
             \x20   --header-primary: {};\n\
             \x20   --text-normal: {};\n\
             \x20   --text-muted: {};\n\
             }}\n",
            hex_of("background-base-low"),
            hex_of("background-base-lower"),
            hex_of("background-base-lowest"),
            hex_of("background-surface-high"),
            hex_of("background-surface-highest"),
            hex_of("background-mod-subtle"),
            hex_of("background-mod-normal"),
            hex_of("background-brand"),
            hex_of("text-strong"),
            hex_of("text-default"),
            hex_of("text-muted"),
        ))
    }

    fn semantic_overrides(&self, ctx: &PluginContext<'_>) -> BTreeMap<String, Color> {
        build_client_theme_palette(Self::effective_hex(ctx))
    }
}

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
    requires_restart: true,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps::DYNAMIC_THEME,
    settings: &[],
};

struct ColorSightedPlugin;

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
    requires_restart: true,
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

struct FakeProfileThemesPlugin;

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
// 5. FixCodeblockGap (`fixCodeblockGap`)
// ---------------------------------------------------------------------------

const FIX_CODEBLOCK_GAP_SPEC: PluginSpec = PluginSpec {
    id: "fixCodeblockGap",
    name: "FixCodeblockGap",
    description: "Removes the gap between codeblocks and text below it",
    authors: &["aerosstube"],
    tags: &["Appearance"],
    required: false,
    hidden: false,
    requires_restart: true,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps::DYNAMIC_THEME.union(HookCaps::INCOMING_MESSAGE),
    settings: &[],
};

/// Removes redundant blank-line gaps directly below closing codeblock fences while preserving
/// all code (including intentional blank lines) verbatim inside fenced codeblocks.
pub fn clean_codeblock_gaps(content: &str) -> Option<String> {
    if !content.contains("```") {
        return None;
    }

    let mut out = String::with_capacity(content.len());
    let mut rest = content;
    let mut changed = false;

    while let Some(open_idx) = rest.find("```") {
        out.push_str(&rest[..open_idx]);
        let after_open = &rest[open_idx + 3..];

        // Locate matching closing fence.
        let Some(close_rel) = after_open.find("```") else {
            out.push_str(&rest[open_idx..]);
            rest = "";
            break;
        };

        let inner = &after_open[..close_rel];
        out.push_str("```");
        // Preserve fenced codeblock body verbatim (never strip intentional blank lines inside code).
        out.push_str(inner);
        out.push_str("```");
        rest = &after_open[close_rel + 3..];

        // Collapse redundant blank-line gap directly beneath a codeblock before following text.
        let mut after_fence = rest;
        let mut newline_count = 0usize;
        let mut consumed = 0usize;
        for line_chunk in after_fence.split_inclusive('\n') {
            let trimmed = line_chunk.trim_end_matches(['\r', '\n']);
            if line_chunk.ends_with('\n') && trimmed.bytes().all(|b| b == b' ' || b == b'\t') {
                newline_count += 1;
                consumed += line_chunk.len();
            } else {
                break;
            }
        }
        if newline_count >= 2 && consumed < after_fence.len() {
            out.push('\n');
            after_fence = &after_fence[consumed..];
            changed = true;
            rest = after_fence;
        }
    }

    out.push_str(rest);
    if changed && out != content {
        Some(out)
    } else {
        None
    }
}

struct FixCodeblockGapPlugin;

impl NativePlugin for FixCodeblockGapPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &FIX_CODEBLOCK_GAP_SPEC
    }

    fn dynamic_css(&self, _ctx: &PluginContext<'_>) -> Option<String> {
        Some(
            ":root {\n\
             \x20   --phencord-codeblock-gap: 0px;\n\
             }\n\
             [class*=\"markup\"] pre {\n\
             \x20   margin-top: 4px !important;\n\
             \x20   margin-bottom: 0 !important;\n\
             }\n\
             [class*=\"markup\"] pre > code {\n\
             \x20   padding-top: 6px !important;\n\
             \x20   padding-bottom: 6px !important;\n\
             \x20   margin-bottom: 0 !important;\n\
             }\n\
             [class*=\"markup\"] pre + br,\n\
             [class*=\"codeContainer\"] + br {\n\
             \x20   display: none !important;\n\
             }\n"
            .to_owned(),
        )
    }

    fn on_incoming_message(&self, msg: &mut serde_json::Value, _ctx: &PluginContext<'_>) -> bool {
        mutate_json_content(msg, clean_codeblock_gaps)
    }
}

// ---------------------------------------------------------------------------
// 6. IrcColors (`ircColors`)
// ---------------------------------------------------------------------------

const IRC_COLORS_SETTINGS: &[SettingDef] = &[
    SettingDef {
        key: "lightness",
        label: "Lightness",
        description: "Lightness, in %. Change if the colors are too light or too dark",
        kind: SettingKind::Number {
            default: 70.0,
            min: 0.0,
            max: 100.0,
            step: 1.0,
            unit: "%",
        },
        requires_restart: false,
    },
    SettingDef {
        key: "saturation",
        label: "Saturation",
        description: "Saturation, in %. Change if the colors are too vibrant or dull",
        kind: SettingKind::Number {
            default: 100.0,
            min: 0.0,
            max: 100.0,
            step: 1.0,
            unit: "%",
        },
        requires_restart: false,
    },
    SettingDef {
        key: "seed",
        label: "Seed",
        description: "Changing this will shuffle everyone's username color to a new color",
        kind: SettingKind::String {
            default: "",
            placeholder: "Optional seed",
        },
        requires_restart: false,
    },
    SettingDef {
        key: "memberListColors",
        label: "Member List Colors",
        description: "Replace role colors in the member list",
        kind: SettingKind::Bool { default: true },
        requires_restart: true,
    },
    SettingDef {
        key: "applyColorOnlyToUsersWithoutColor",
        label: "Apply Color Only To Users Without Color",
        description: "Apply colors only to users who don't have a predefined color",
        kind: SettingKind::Bool { default: false },
        requires_restart: false,
    },
    SettingDef {
        key: "applyColorOnlyInDms",
        label: "Apply Color Only In DMs",
        description: "Apply colors only in direct messages; do not apply colors in servers.",
        kind: SettingKind::Bool { default: false },
        requires_restart: false,
    },
];

const IRC_COLORS_SPEC: PluginSpec = PluginSpec {
    id: "ircColors",
    name: "IrcColors",
    description: "Makes username colors in chat unique, like in IRC clients",
    authors: &["aerosstube"],
    tags: &["Appearance", "Customisation"],
    required: false,
    hidden: false,
    requires_restart: true,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps::DYNAMIC_THEME,
    settings: IRC_COLORS_SETTINGS,
};

/// Computes the deterministic IRC username color for `user_id` using current `ircColors` settings.
#[allow(dead_code)]
pub fn irc_color_for_user(user_id: &str, ctx: &PluginContext<'_>) -> Color {
    let saturation = ctx.f64("saturation");
    let lightness = ctx.f64("lightness");
    let seed = ctx.str("seed");
    deterministic_irc_color(user_id, seed, saturation, lightness)
}

/// Evaluates whether an IRC username color should apply in the given chat/member-list context.
#[allow(dead_code)]
pub fn should_apply_irc_color(
    is_dm: bool,
    has_role_color: bool,
    in_member_list: bool,
    ctx: &PluginContext<'_>,
) -> bool {
    if in_member_list && !ctx.bool("memberListColors") {
        return false;
    }
    if ctx.bool("applyColorOnlyInDms") && !is_dm {
        return false;
    }
    if ctx.bool("applyColorOnlyToUsersWithoutColor") && has_role_color {
        return false;
    }
    true
}

struct IrcColorsPlugin;

impl NativePlugin for IrcColorsPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &IRC_COLORS_SPEC
    }

    fn dynamic_css(&self, ctx: &PluginContext<'_>) -> Option<String> {
        let lightness = ctx.f64("lightness");
        let saturation = ctx.f64("saturation");
        let member_list = ctx.bool("memberListColors");
        let only_without_color = ctx.bool("applyColorOnlyToUsersWithoutColor");
        let only_in_dms = ctx.bool("applyColorOnlyInDms");

        let mut css = format!(
            ":root {{\n\
             \x20   --irc-color-lightness: {lightness:.1}%;\n\
             \x20   --irc-color-saturation: {saturation:.1}%;\n\
             }}\n"
        );

        let scope = if only_in_dms {
            "[data-channel-type=\"dm\"] "
        } else {
            ""
        };
        let guard = if only_without_color {
            ":not([style*=\"color\"])"
        } else {
            ""
        };

        let _ = writeln!(
            css,
            "{scope}[class*=\"message\"] [class*=\"username\"]{guard} {{\n\
             \x20   color: var(--phencord-irc-color, inherit);\n\
             }}"
        );
        if member_list {
            let _ = writeln!(
                css,
                "{scope}[class*=\"members\"] [class*=\"member\"] [class*=\"username\"]{guard} {{\n\
                 \x20   color: var(--phencord-irc-color, inherit);\n\
                 }}"
            );
        }

        Some(css)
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
    requires_restart: true,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps::DYNAMIC_THEME.union(HookCaps::INCOMING_MESSAGE),
    settings: &[],
};

struct NoProfileThemesPlugin;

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

// ---------------------------------------------------------------------------
// 8. PlainFolderIcon (`plainFolderIcon`)
// ---------------------------------------------------------------------------

const PLAIN_FOLDER_ICON_SPEC: PluginSpec = PluginSpec {
    id: "plainFolderIcon",
    name: "PlainFolderIcon",
    description: "Dont show the small guild icons in folders",
    authors: &["aerosstube"],
    tags: &["Appearance", "Customisation"],
    required: false,
    hidden: false,
    requires_restart: true,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps::DYNAMIC_THEME,
    settings: &[],
};

struct PlainFolderIconPlugin;

impl NativePlugin for PlainFolderIconPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &PLAIN_FOLDER_ICON_SPEC
    }

    fn dynamic_css(&self, _ctx: &PluginContext<'_>) -> Option<String> {
        Some(
            ":root {\n\
             \x20   --phencord-plain-folder-icon: 1;\n\
             \x20   --guild-folder-preview-display: none;\n\
             }\n\
             [class*=\"closedFolderIconWrapper\"],\n\
             [class*=\"folderPreview\"],\n\
             [class*=\"folderPreviewGuildIcon\"] {\n\
             \x20   display: none !important;\n\
             \x20   visibility: hidden !important;\n\
             }\n\
             [class*=\"folderIconWrapper\"] > svg,\n\
             [class*=\"expandedFolderIconWrapper\"] > svg {\n\
             \x20   display: block !important;\n\
             \x20   opacity: 1 !important;\n\
             }\n"
            .to_owned(),
        )
    }
}

// ---------------------------------------------------------------------------
// 9. RoleColorEverywhere (`roleColorEverywhere`)
// ---------------------------------------------------------------------------

const ROLE_COLOR_EVERYWHERE_SETTINGS: &[SettingDef] = &[
    SettingDef {
        key: "chatMentions",
        label: "Chat Mentions",
        description: "Show role colors in chat mentions (including in the message box)",
        kind: SettingKind::Bool { default: true },
        requires_restart: true,
    },
    SettingDef {
        key: "memberList",
        label: "Member List",
        description: "Show role colors in member list role headers",
        kind: SettingKind::Bool { default: true },
        requires_restart: true,
    },
    SettingDef {
        key: "voiceUsers",
        label: "Voice Users",
        description: "Show role colors in the voice chat user list",
        kind: SettingKind::Bool { default: true },
        requires_restart: true,
    },
    SettingDef {
        key: "reactorsList",
        label: "Reactors List",
        description: "Show role colors in the reactors list",
        kind: SettingKind::Bool { default: true },
        requires_restart: true,
    },
    SettingDef {
        key: "pollResults",
        label: "Poll Results",
        description: "Show role colors in the poll results",
        kind: SettingKind::Bool { default: true },
        requires_restart: true,
    },
    SettingDef {
        key: "colorChatMessages",
        label: "Color Chat Messages",
        description: "Color chat messages based on the author's role color",
        kind: SettingKind::Bool { default: false },
        requires_restart: true,
    },
    SettingDef {
        key: "messageSaturation",
        label: "Message Saturation",
        description: "Intensity of message coloring.",
        kind: SettingKind::Number {
            default: 30.0,
            min: 0.0,
            max: 100.0,
            step: 1.0,
            unit: "%",
        },
        requires_restart: false,
    },
];

const ROLE_COLOR_EVERYWHERE_SPEC: PluginSpec = PluginSpec {
    id: "roleColorEverywhere",
    name: "RoleColorEverywhere",
    description: "Adds the top role color anywhere possible",
    authors: &["aerosstube"],
    tags: &["Roles", "Appearance"],
    required: false,
    hidden: false,
    requires_restart: true,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps::DYNAMIC_THEME,
    settings: ROLE_COLOR_EVERYWHERE_SETTINGS,
};

/// Blends an author's top role color with base message text at `saturation_pct` (`0..=100`).
#[allow(dead_code)]
pub fn blend_role_message_color(role: Color, base_text: Color, saturation_pct: f64) -> Color {
    blend_colors(base_text, role, (saturation_pct / 100.0).clamp(0.0, 1.0))
}

struct RoleColorEverywherePlugin;

impl NativePlugin for RoleColorEverywherePlugin {
    fn spec(&self) -> &'static PluginSpec {
        &ROLE_COLOR_EVERYWHERE_SPEC
    }

    fn dynamic_css(&self, ctx: &PluginContext<'_>) -> Option<String> {
        let chat_mentions = ctx.bool("chatMentions");
        let member_list = ctx.bool("memberList");
        let voice_users = ctx.bool("voiceUsers");
        let reactors_list = ctx.bool("reactorsList");
        let poll_results = ctx.bool("pollResults");
        let color_chat_messages = ctx.bool("colorChatMessages");
        let message_saturation = ctx.f64("messageSaturation").clamp(0.0, 100.0);

        let mut css = format!(
            ":root {{\n\
             \x20   --rce-chat-mentions: {};\n\
             \x20   --rce-member-list: {};\n\
             \x20   --rce-voice-users: {};\n\
             \x20   --rce-reactors-list: {};\n\
             \x20   --rce-poll-results: {};\n\
             \x20   --rce-color-chat-messages: {};\n\
             \x20   --rce-message-saturation: {message_saturation:.1}%;\n\
             }}\n",
            u8::from(chat_mentions),
            u8::from(member_list),
            u8::from(voice_users),
            u8::from(reactors_list),
            u8::from(poll_results),
            u8::from(color_chat_messages),
        );

        if chat_mentions {
            css.push_str(
                ".mention[data-role-color],\n\
                 [class*=\"roleMention\"],\n\
                 [class*=\"mention\"][data-role-color] {\n\
                 \x20   color: var(--rce-role-color, var(--mention-foreground)) !important;\n\
                 \x20   background-color: color-mix(in srgb, var(--rce-role-color, #5865f2) 18%, transparent) !important;\n\
                 }\n",
            );
        }
        if member_list {
            css.push_str(
                "[class*=\"membersGroup\"][data-role-color],\n\
                 [class*=\"membersGroup\"] [data-role-color] {\n\
                 \x20   color: var(--rce-role-color, var(--channels-default)) !important;\n\
                 }\n",
            );
        }
        if voice_users {
            css.push_str(
                "[class*=\"voiceUser\"] [class*=\"username\"] {\n\
                 \x20   color: var(--rce-role-color, var(--interactive-normal)) !important;\n\
                 }\n",
            );
        }
        if reactors_list {
            css.push_str(
                "[class*=\"reactorDefault\"] [class*=\"nickname\"],\n\
                 [class*=\"reactors\"] [class*=\"username\"] {\n\
                 \x20   color: var(--rce-role-color, var(--text-normal)) !important;\n\
                 }\n",
            );
        }
        if poll_results {
            css.push_str(
                "[class*=\"pollAnswer\"] [class*=\"voter\"],\n\
                 [class*=\"pollVoters\"] [class*=\"username\"] {\n\
                 \x20   color: var(--rce-role-color, var(--text-normal)) !important;\n\
                 }\n",
            );
        }
        if color_chat_messages {
            let _ = writeln!(
                css,
                "[class*=\"message\"] [class*=\"messageContent\"] {{\n\
                 \x20   color: color-mix(in srgb, var(--rce-role-color, var(--text-normal)) {message_saturation:.1}%, var(--text-normal)) !important;\n\
                 }}"
            );
        }

        Some(css)
    }
}

// ---------------------------------------------------------------------------
// 10. ThemeAttributes (`themeAttributes`)
// ---------------------------------------------------------------------------

const THEME_ATTRIBUTES_SPEC: PluginSpec = PluginSpec {
    id: "themeAttributes",
    name: "ThemeAttributes",
    description: "Adds data attributes to various elements for theming purposes",
    authors: &["aerosstube"],
    tags: &["Appearance", "Customisation"],
    required: false,
    hidden: false,
    requires_restart: true,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps::DYNAMIC_THEME,
    settings: &[],
};

struct ThemeAttributesPlugin;

impl NativePlugin for ThemeAttributesPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &THEME_ATTRIBUTES_SPEC
    }

    fn dynamic_css(&self, _ctx: &PluginContext<'_>) -> Option<String> {
        Some(
            ":root {\n\
             \x20   --vc-theme-attributes: 1;\n\
             }\n\
             [data-author-self=\"true\"],\n\
             [data-is-self=\"true\"] {\n\
             \x20   --vc-message-is-self: 1;\n\
             }\n\
             [data-author-id] {\n\
             \x20   --vc-message-has-author: 1;\n\
             }\n\
             [data-tab-id] {\n\
             \x20   --vc-settings-tab-attributed: 1;\n\
             }\n\
             [data-avatar-id] {\n\
             \x20   --vc-avatar-attributed: 1;\n\
             }\n"
            .to_owned(),
        )
    }
}

// ---------------------------------------------------------------------------
// Unit Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use phencord_common::PhencordConfig;
    use phencord_themes::ThemeEngine;

    use super::*;
    use crate::plugins::api::ALL_PLUGIN_TAGS;

    fn find_plugin<'a>(list: &'a [Box<dyn NativePlugin>], id: &str) -> &'a dyn NativePlugin {
        list.iter()
            .find(|p| p.spec().id == id)
            .map(Box::as_ref)
            .expect("plugin must exist in css_theming batch")
    }

    #[test]
    fn batch_contains_all_ten_unique_plugins_with_valid_metadata() {
        let list = plugins();
        assert_eq!(list.len(), 10);

        let mut seen = HashSet::new();
        let expected_ids = [
            "blurNsfw",
            "clientTheme",
            "colorSighted",
            "fakeProfileThemes",
            "fixCodeblockGap",
            "ircColors",
            "noProfileThemes",
            "plainFolderIcon",
            "roleColorEverywhere",
            "themeAttributes",
        ];

        for plugin in &list {
            let spec = plugin.spec();
            assert!(seen.insert(spec.id), "duplicate plugin id: {}", spec.id);
            assert!(!spec.default_enabled, "{} must default to disabled", spec.id);
            assert!(
                spec.capabilities.contains(HookCaps::DYNAMIC_THEME),
                "{} must declare HookCaps::DYNAMIC_THEME",
                spec.id
            );
            for tag in spec.tags {
                assert!(
                    ALL_PLUGIN_TAGS.contains(tag),
                    "unknown Vencord tag '{}' on {}",
                    tag,
                    spec.id
                );
            }
        }

        for id in expected_ids {
            assert!(seen.contains(id), "missing expected plugin id: {id}");
        }
    }

    #[test]
    fn client_theme_generates_full_harmonious_palette_for_default_and_custom_hex() {
        let list = plugins();
        let plugin = find_plugin(&list, "clientTheme");

        let required_tokens = [
            "background-base-low",
            "background-base-lower",
            "background-base-lowest",
            "background-surface-high",
            "background-surface-highest",
            "background-mod-subtle",
            "background-mod-normal",
            "background-brand",
        ];

        // Default "313338"
        let cfg_default = PhencordConfig::default();
        let ctx_default = PluginContext::new(plugin.spec(), &cfg_default);
        let pal_default = plugin.semantic_overrides(&ctx_default);
        assert_eq!(
            pal_default.get("background-base-low").copied(),
            Some(Color::rgba(0x31, 0x33, 0x38, 255))
        );
        for tok in required_tokens {
            let c = pal_default
                .get(tok)
                .unwrap_or_else(|| panic!("missing token {tok} in default clientTheme palette"));
            assert_eq!(c.a, 255);
        }
        assert_ne!(
            pal_default["background-base-low"],
            pal_default["background-base-lower"]
        );
        assert_ne!(
            pal_default["background-base-lower"],
            pal_default["background-base-lowest"]
        );
        assert_ne!(
            pal_default["background-surface-high"],
            pal_default["background-surface-highest"]
        );

        // Custom hex "1a2b3c"
        let mut cfg_custom = PhencordConfig::default();
        cfg_custom.set_plugin_setting("clientTheme", "color", serde_json::json!("1a2b3c"));
        let ctx_custom = PluginContext::new(plugin.spec(), &cfg_custom);
        let pal_custom = plugin.semantic_overrides(&ctx_custom);
        assert_eq!(
            pal_custom.get("background-base-low").copied(),
            Some(Color::rgba(0x1a, 0x2b, 0x3c, 255))
        );
        for tok in required_tokens {
            assert!(
                pal_custom.contains_key(tok),
                "missing token {tok} in custom clientTheme palette"
            );
        }
        assert_ne!(
            pal_custom["background-base-low"],
            pal_default["background-base-low"]
        );
        assert_ne!(
            pal_custom["background-brand"],
            pal_default["background-brand"]
        );
        let css_custom = plugin.dynamic_css(&ctx_custom).expect("css expected");
        assert!(css_custom.contains("#1a2b3c"));

        // Invalid / non-ASCII input gracefully falls back to "313338" without panicking.
        let pal_invalid = build_client_theme_palette("🔥🔥");
        assert_eq!(
            pal_invalid["background-base-low"],
            Color::rgba(0x31, 0x33, 0x38, 255)
        );

        // resetColor = true reverts back to default "313338"
        cfg_custom.set_plugin_setting("clientTheme", "resetColor", serde_json::json!(true));
        let ctx_reset = PluginContext::new(plugin.spec(), &cfg_custom);
        assert_eq!(
            plugin.semantic_overrides(&ctx_reset)["background-base-low"],
            Color::rgba(0x31, 0x33, 0x38, 255)
        );
    }

    #[test]
    fn fake_profile_themes_unicode_tag_roundtrip_and_nitro_first() {
        let primary = Color::rgba(0x1a, 0x2b, 0x3c, 255);
        let accent = Color::rgba(0xff, 0x55, 0x00, 255);

        let encoded = encode_profile_theme(primary, accent);
        assert!(!encoded.is_empty());
        assert!(encoded.chars().all(|c| {
            let cp = c as u32;
            (UNICODE_TAG_START..=UNICODE_TAG_END).contains(&cp)
        }));

        let bio = format!("Hello world! {encoded} Enjoy your stay.");
        assert_eq!(decode_profile_theme(&bio), Some((primary, accent)));
        assert_eq!(strip_3y3_tags(&bio), "Hello world!  Enjoy your stay.");

        let nitro = (
            Color::rgba(0x10, 0x20, 0x30, 255),
            Color::rgba(0x40, 0x50, 0x60, 255),
        );
        assert_eq!(resolve_profile_theme(Some(nitro), &bio, true), Some(nitro));
        assert_eq!(
            resolve_profile_theme(Some(nitro), &bio, false),
            Some((primary, accent))
        );
        assert_eq!(
            resolve_profile_theme(None, &bio, true),
            Some((primary, accent))
        );

        // Verify incoming message hook honors nitroFirst setting without poisoning global tokens
        let list = plugins();
        let plugin = find_plugin(&list, "fakeProfileThemes");
        let mut cfg = PhencordConfig::default();
        cfg.set_plugin_setting("fakeProfileThemes", "nitroFirst", serde_json::json!("false"));
        let ctx = PluginContext::new(plugin.spec(), &cfg);
        let overrides_before = plugin.semantic_overrides(&ctx);
        let mut msg = serde_json::json!({
            "author": {
                "id": "42",
                "bio": bio,
                "theme_colors": [0x102030, 0x405060]
            }
        });
        assert!(plugin.on_incoming_message(&mut msg, &ctx));
        assert_eq!(msg["author"]["theme_colors"], serde_json::json!([0x1a2b3c, 0xff5500]));
        assert!(msg["author"].get("phencord_profile_theme").is_none());

        // Global semantic overrides must NOT be poisoned by untrusted incoming message bios.
        let overrides_after = plugin.semantic_overrides(&ctx);
        assert_eq!(overrides_before, overrides_after);
        assert_ne!(
            overrides_after.get("profile-gradient-primary-color").copied(),
            Some(primary)
        );
    }

    #[test]
    fn irc_colors_determinism_seed_sensitivity_and_settings() {
        let list = plugins();
        let plugin = find_plugin(&list, "ircColors");

        let cfg1 = PhencordConfig::default();
        let ctx1 = PluginContext::new(plugin.spec(), &cfg1);
        let c1_a = irc_color_for_user("123456789012345678", &ctx1);
        let c1_b = irc_color_for_user("123456789012345678", &ctx1);
        assert_eq!(c1_a, c1_b);

        let mut cfg2 = PhencordConfig::default();
        cfg2.set_plugin_setting("ircColors", "seed", serde_json::json!("shuffled-seed"));
        let ctx2 = PluginContext::new(plugin.spec(), &cfg2);
        let c2 = irc_color_for_user("123456789012345678", &ctx2);
        assert_ne!(c1_a, c2);

        // Verify gating flags (memberListColors, applyColorOnlyToUsersWithoutColor, applyColorOnlyInDms)
        let mut cfg_gated = PhencordConfig::default();
        cfg_gated.set_plugin_setting("ircColors", "memberListColors", serde_json::json!(false));
        cfg_gated.set_plugin_setting(
            "ircColors",
            "applyColorOnlyToUsersWithoutColor",
            serde_json::json!(true),
        );
        cfg_gated.set_plugin_setting("ircColors", "applyColorOnlyInDms", serde_json::json!(true));
        let ctx_gated = PluginContext::new(plugin.spec(), &cfg_gated);
        assert!(!should_apply_irc_color(true, false, true, &ctx_gated));
        assert!(!should_apply_irc_color(false, false, false, &ctx_gated));
        assert!(!should_apply_irc_color(true, true, false, &ctx_gated));
        assert!(should_apply_irc_color(true, false, false, &ctx_gated));

        let css = plugin.dynamic_css(&ctx_gated).expect("irc css");
        assert!(css.contains("[data-channel-type=\"dm\"]"));
        assert!(css.contains(":not([style*=\"color\"])"));
        assert!(!css.contains("[class*=\"members\"]"));
    }

    #[test]
    fn color_sighted_provides_high_contrast_status_tokens() {
        let list = plugins();
        let plugin = find_plugin(&list, "colorSighted");
        let cfg = PhencordConfig::default();
        let ctx = PluginContext::new(plugin.spec(), &cfg);

        let tokens = plugin.semantic_overrides(&ctx);
        for key in [
            "status-positive",
            "status-warning",
            "status-danger",
            "status-positive-background",
            "status-warning-background",
            "status-danger-background",
        ] {
            assert!(
                tokens.contains_key(key),
                "colorSighted missing semantic token {key}"
            );
        }
        assert_ne!(tokens["status-positive"], tokens["status-warning"]);
        assert_ne!(tokens["status-warning"], tokens["status-danger"]);
        assert_ne!(tokens["status-positive"], tokens["status-danger"]);

        let css = plugin.dynamic_css(&ctx).expect("colorSighted css");
        assert!(css.contains("--status-positive:"));
        assert!(css.contains("border-radius: 50%"));
    }

    #[test]
    fn blur_nsfw_fix_codeblock_gap_and_role_color_everywhere_behave_accurately() {
        let list = plugins();

        // BlurNSFW respects blurAmount and ignoredChannels
        let blur = find_plugin(&list, "blurNsfw");
        let mut cfg_blur = PhencordConfig::default();
        cfg_blur.set_plugin_setting("blurNsfw", "blurAmount", serde_json::json!(16));
        cfg_blur.set_plugin_setting(
            "blurNsfw",
            "ignoredChannels",
            serde_json::json!("111, 222"),
        );
        let ctx_blur = PluginContext::new(blur.spec(), &cfg_blur);
        let blur_css = blur.dynamic_css(&ctx_blur).expect("blur css");
        assert!(blur_css.contains("blur(16.0px)"));
        assert!(blur_css.contains("[data-channel-id=\"111\"]"));
        assert!(blur_css.contains("[data-channel-id=\"222\"]"));

        let mut msg_ignored = serde_json::json!({
            "channel_id": "111",
            "nsfw": true,
            "attachments": [{ "filename": "photo.png", "content_type": "image/png" }]
        });
        assert!(!blur.on_incoming_message(&mut msg_ignored, &ctx_blur));

        let mut msg_nsfw = serde_json::json!({
            "channel_id": "999",
            "nsfw": true,
            "attachments": [{ "filename": "photo.png", "content_type": "image/png" }]
        });
        assert!(blur.on_incoming_message(&mut msg_nsfw, &ctx_blur));
        assert_eq!(msg_nsfw["attachments"][0]["phencord_blur_nsfw"], true);
        assert_eq!(msg_nsfw["attachments"][0]["filename"], "SPOILER_photo.png");

        // FixCodeblockGap preserves blank lines inside codeblocks and only collapses trailing gap below fence
        let gap = find_plugin(&list, "fixCodeblockGap");
        let cfg_gap = PhencordConfig::default();
        let ctx_gap = PluginContext::new(gap.spec(), &cfg_gap);
        let mut msg_code = serde_json::json!({
            "content": "```rust\n\nfn main() {}\n```\n\nBelow"
        });
        assert!(gap.on_incoming_message(&mut msg_code, &ctx_gap));
        assert_eq!(msg_code["content"], "```rust\n\nfn main() {}\n```\nBelow");
        assert!(clean_codeblock_gaps("```rust\n\nfn main() {}\n```").is_none());

        // RoleColorEverywhere honors all 7 settings
        let rce = find_plugin(&list, "roleColorEverywhere");
        let mut cfg_rce = PhencordConfig::default();
        cfg_rce.set_plugin_setting(
            "roleColorEverywhere",
            "colorChatMessages",
            serde_json::json!(true),
        );
        cfg_rce.set_plugin_setting(
            "roleColorEverywhere",
            "messageSaturation",
            serde_json::json!(45),
        );
        cfg_rce.set_plugin_setting("roleColorEverywhere", "voiceUsers", serde_json::json!(false));
        let ctx_rce = PluginContext::new(rce.spec(), &cfg_rce);
        let rce_css = rce.dynamic_css(&ctx_rce).expect("rce css");
        assert!(rce_css.contains("45.0%"));
        assert!(rce_css.contains("messageContent"));
        assert!(!rce_css.contains("voiceUser"));

        // NoProfileThemes strips other users' profile themes while preserving self
        let npt = find_plugin(&list, "noProfileThemes");
        let cfg_npt = PhencordConfig::default();
        let ctx_npt = PluginContext::new(npt.spec(), &cfg_npt);
        let mut msg_other = serde_json::json!({
            "author": { "id": "2", "is_self": false, "theme_colors": [0x112233, 0x445566] }
        });
        assert!(npt.on_incoming_message(&mut msg_other, &ctx_npt));
        assert!(msg_other["author"].get("theme_colors").is_none());

        let mut msg_self = serde_json::json!({
            "author": { "id": "1", "is_self": true, "theme_colors": [0x112233, 0x445566] }
        });
        assert!(!npt.on_incoming_message(&mut msg_self, &ctx_npt));
        assert!(msg_self["author"].get("theme_colors").is_some());

        // PlainFolderIcon hides folder previews via live CSS
        let pfi = find_plugin(&list, "plainFolderIcon");
        let ctx_pfi = PluginContext::new(pfi.spec(), &cfg_npt);
        let pfi_css = pfi.dynamic_css(&ctx_pfi).expect("plainFolderIcon css");
        assert!(pfi_css.contains("closedFolderIconWrapper"));
        assert!(pfi_css.contains("display: none !important;"));

        // ThemeAttributes emits CSS without injecting unread synthetic JSON or invented semantic tokens
        let ta = find_plugin(&list, "themeAttributes");
        let ctx_ta = PluginContext::new(ta.spec(), &cfg_npt);
        let mut msg_attr = serde_json::json!({
            "channel_id": "555",
            "guild_id": "777",
            "author": { "id": "42", "username": "alice", "bot": false }
        });
        assert!(!ta.on_incoming_message(&mut msg_attr, &ctx_ta));
        assert!(msg_attr.get("phencord_theme_attrs").is_none());
        assert!(ta.semantic_overrides(&ctx_ta).is_empty());
        assert!(ta.dynamic_css(&ctx_ta).unwrap().contains("--vc-theme-attributes: 1;"));
    }

    #[test]
    fn on_enable_and_on_disable_apply_and_clear_all_theme_overrides_cleanly() {
        let _guard = crate::plugins::api::THEME_TEST_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let eng = ThemeEngine::global();
        eng.clear_plugin_overrides();

        let list = plugins();
        let cfg = PhencordConfig::default();

        for plugin in &list {
            let ctx = PluginContext::new(plugin.spec(), &cfg);
            let expects_tokens = !plugin.semantic_overrides(&ctx).is_empty()
                || plugin.dynamic_css(&ctx).is_some_and(|css| {
                    !phencord_themes::css::parse_theme_css(&css, phencord_themes::ThemeMode::Dark)
                        .semantic_colors
                        .is_empty()
                });
            plugin.on_enable(&ctx);
            assert_eq!(
                eng.has_active_tokens(),
                expects_tokens,
                "{} unexpected has_active_tokens() state on enable",
                plugin.spec().id
            );
            assert_eq!(
                eng.plugin_override_count(),
                1,
                "{} expected exactly 1 active override entry",
                plugin.spec().id
            );

            plugin.on_disable(&ctx);
            assert_eq!(
                eng.plugin_override_count(),
                0,
                "{} failed to clear overrides on disable",
                plugin.spec().id
            );
            assert!(
                !eng.has_active_tokens(),
                "{} left stale active tokens after disable",
                plugin.spec().id
            );
        }

        // Enable all 10 simultaneously, verify palette contains key tokens, then disable all 10.
        for plugin in &list {
            let ctx = PluginContext::new(plugin.spec(), &cfg);
            plugin.on_enable(&ctx);
        }
        assert_eq!(eng.plugin_override_count(), 10);
        let pal = eng.effective_palette(None);
        assert!(pal.contains_key("background-base-low"));
        assert!(pal.contains_key("status-positive"));

        for plugin in &list {
            let ctx = PluginContext::new(plugin.spec(), &cfg);
            plugin.on_disable(&ctx);
        }
        assert_eq!(eng.plugin_override_count(), 0);
        assert!(!eng.has_active_tokens());
    }
}
