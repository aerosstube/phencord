//! DirectFileDownload, FixImagesQuality, ImageLink, and oneko plugins.

use std::collections::BTreeSet;

use crate::plugins::api::{
    filter_url_query_params, mutate_json_content, rewrite_urls_in_text, HookCaps, NativePlugin,
    PluginContext, PluginSpec, SettingDef, SettingKind,
};

use super::helpers::{
    is_discord_cdn_host, is_image_path, mutate_json_string_field, parse_http_url, rebuild_url,
    UrlParts,
};

// ---------------------------------------------------------------------------
// 6. DirectFileDownload
// ---------------------------------------------------------------------------

static DIRECT_FILE_DOWNLOAD_SPEC: PluginSpec = PluginSpec {
    id: "directFileDownload.desktop",
    name: "DirectFileDownload",
    description: "Directly download files from Discord instead of opening them in the browser",
    authors: &["aerosstube"],
    tags: &[],
    required: false,
    hidden: false,
    requires_restart: false,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps::INCOMING_MESSAGE,
    settings: &[],
};

pub(super) struct DirectFileDownloadPlugin;

impl DirectFileDownloadPlugin {
    fn normalize_attachment_url(url: &str) -> Option<String> {
        let parts = parse_http_url(url)?;
        if !is_discord_cdn_host(&parts.host_lower) {
            return None;
        }
        if !parts.path.starts_with("/attachments/") && !parts.path.starts_with("/ephemeral-attachments/") {
            return None;
        }

        let target_host = if parts.host_lower == "media.discordapp.net" {
            "cdn.discordapp.com"
        } else if parts.host_lower == "media.discord.com" {
            "cdn.discord.com"
        } else {
            parts.authority
        };

        let rebuilt_host = rebuild_url(
            "https",
            target_host,
            parts.path,
            parts.query,
            parts.fragment,
        );
        let stripped = filter_url_query_params(&rebuilt_host, |key| {
            matches!(
                key.to_ascii_lowercase().as_str(),
                "width" | "height" | "format" | "quality" | "size"
            )
        })
        .unwrap_or(rebuilt_host);

        if stripped != url {
            Some(stripped)
        } else {
            None
        }
    }
}

impl NativePlugin for DirectFileDownloadPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &DIRECT_FILE_DOWNLOAD_SPEC
    }

    fn on_incoming_message(&self, msg: &mut serde_json::Value, _ctx: &PluginContext<'_>) -> bool {
        let Some(attachments) = msg.get_mut("attachments").and_then(|v| v.as_array_mut()) else {
            return false;
        };
        let mut changed = false;
        for att in attachments {
            let Some(obj) = att.as_object_mut() else {
                continue;
            };
            if mutate_json_string_field(obj, "url", Self::normalize_attachment_url) {
                changed = true;
            }
            if mutate_json_string_field(obj, "proxy_url", Self::normalize_attachment_url) {
                changed = true;
            }
        }
        changed
    }
}

// ---------------------------------------------------------------------------
// 7. FixImagesQuality
// ---------------------------------------------------------------------------

static FIX_IMAGES_QUALITY_SETTINGS: &[SettingDef] = &[SettingDef {
    key: "originalImagesInChat",
    label: "Original Images In Chat",
    description: "Also load the original image in Chat. WARNING: Read the caveats above",
    kind: SettingKind::Bool { default: false },
    requires_restart: false,
}];

static FIX_IMAGES_QUALITY_SPEC: PluginSpec = PluginSpec {
    id: "fixImagesQuality",
    name: "FixImagesQuality",
    description: "Improves quality of images by loading them at their original resolution",
    authors: &["aerosstube"],
    tags: &["Media", "Appearance"],
    required: false,
    hidden: false,
    requires_restart: false,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps::INCOMING_MESSAGE,
    settings: FIX_IMAGES_QUALITY_SETTINGS,
};

pub(super) struct FixImagesQualityPlugin;

impl FixImagesQualityPlugin {
    fn is_discord_image_url(parts: &UrlParts<'_>) -> bool {
        if !is_discord_cdn_host(&parts.host_lower) {
            return false;
        }
        is_image_path(parts.path)
            || parts.path.starts_with("/avatars/")
            || parts.path.starts_with("/icons/")
            || parts.path.starts_with("/banners/")
            || parts.path.starts_with("/emojis/")
            || parts.path.starts_with("/stickers/")
            || parts.path.starts_with("/external/")
    }

    fn rewrite_image_url(url: &str, original_in_chat: bool) -> Option<String> {
        let parts = parse_http_url(url)?;
        if !Self::is_discord_image_url(&parts) {
            return None;
        }

        let is_gif = parts.path.to_ascii_lowercase().ends_with(".gif");
        let is_external = parts.path.starts_with("/external/");

        let mut authority = parts.authority;
        if original_in_chat && !is_external && parts.host_lower == "media.discordapp.net" {
            authority = "cdn.discordapp.com";
        } else if original_in_chat && !is_external && parts.host_lower == "media.discord.com" {
            authority = "cdn.discord.com";
        }

        let mut kept: Vec<String> = Vec::new();
        let mut has_quality = false;
        let mut has_format = false;

        if let Some(q) = parts.query {
            for pair in q.split('&') {
                if pair.is_empty() {
                    continue;
                }
                let key = pair.split('=').next().unwrap_or("");
                let key_lower = key.to_ascii_lowercase();
                if matches!(key_lower.as_str(), "width" | "height" | "size") {
                    continue;
                }
                if original_in_chat && matches!(key_lower.as_str(), "format" | "quality") {
                    continue;
                }
                if !original_in_chat && key_lower == "quality" {
                    kept.push("quality=lossless".to_owned());
                    has_quality = true;
                    continue;
                }
                if !original_in_chat && key_lower == "format" {
                    if is_gif {
                        kept.push(pair.to_owned());
                    } else {
                        kept.push("format=webp".to_owned());
                    }
                    has_format = true;
                    continue;
                }
                kept.push(pair.to_owned());
            }
        }

        if !original_in_chat {
            if !has_format && !is_gif && parts.host_lower.starts_with("media.") {
                kept.push("format=webp".to_owned());
            }
            if !has_quality {
                kept.push("quality=lossless".to_owned());
            }
        }

        let new_query = if kept.is_empty() {
            None
        } else {
            Some(kept.join("&"))
        };
        let rebuilt = rebuild_url(
            "https",
            authority,
            parts.path,
            new_query.as_deref(),
            parts.fragment,
        );
        if rebuilt != url {
            Some(rebuilt)
        } else {
            None
        }
    }
}

impl NativePlugin for FixImagesQualityPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &FIX_IMAGES_QUALITY_SPEC
    }

    fn on_incoming_message(&self, msg: &mut serde_json::Value, ctx: &PluginContext<'_>) -> bool {
        let original = ctx.bool("originalImagesInChat");
        let mut changed = false;

        if mutate_json_content(msg, |text| {
            rewrite_urls_in_text(text, |url| Self::rewrite_image_url(url, original))
        }) {
            changed = true;
        }

        if let Some(attachments) = msg.get_mut("attachments").and_then(|v| v.as_array_mut()) {
            for att in attachments {
                let Some(obj) = att.as_object_mut() else {
                    continue;
                };
                let is_img_type = obj
                    .get("content_type")
                    .and_then(|v| v.as_str())
                    .is_some_and(|ct| ct.starts_with("image/"));
                let url_looks_img = obj
                    .get("url")
                    .and_then(|v| v.as_str())
                    .and_then(parse_http_url)
                    .is_some_and(|p| is_image_path(p.path));
                if !is_img_type && !url_looks_img {
                    continue;
                }
                if mutate_json_string_field(obj, "url", |u| Self::rewrite_image_url(u, original)) {
                    changed = true;
                }
                if mutate_json_string_field(obj, "proxy_url", |u| {
                    Self::rewrite_image_url(u, original)
                }) {
                    changed = true;
                }
            }
        }

        if let Some(embeds) = msg.get_mut("embeds").and_then(|v| v.as_array_mut()) {
            for embed in embeds {
                let Some(obj) = embed.as_object_mut() else {
                    continue;
                };
                for sub_key in ["image", "thumbnail"] {
                    if let Some(sub) = obj.get_mut(sub_key).and_then(|v| v.as_object_mut()) {
                        if mutate_json_string_field(sub, "url", |u| {
                            Self::rewrite_image_url(u, original)
                        }) {
                            changed = true;
                        }
                        if mutate_json_string_field(sub, "proxy_url", |u| {
                            Self::rewrite_image_url(u, original)
                        }) {
                            changed = true;
                        }
                    }
                }
                if mutate_json_string_field(obj, "url", |u| Self::rewrite_image_url(u, original)) {
                    changed = true;
                }
            }
        }

        changed
    }
}

// ---------------------------------------------------------------------------
// 10. ImageLink
// ---------------------------------------------------------------------------

static IMAGE_LINK_SPEC: PluginSpec = PluginSpec {
    id: "imageLink",
    name: "ImageLink",
    description: "Never hide image links in messages, even if it's the only content",
    authors: &["aerosstube"],
    tags: &["Media", "Appearance"],
    required: false,
    hidden: false,
    requires_restart: false,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps(HookCaps::INCOMING_MESSAGE.0 | HookCaps::DYNAMIC_THEME.0),
    settings: &[],
};

pub(super) struct ImageLinkPlugin;

impl ImageLinkPlugin {
    fn extract_direct_image_links(msg: &serde_json::Value) -> Vec<String> {
        let mut seen = BTreeSet::new();
        let mut links = Vec::new();

        if let Some(attachments) = msg.get("attachments").and_then(|v| v.as_array()) {
            for att in attachments {
                let is_img = att
                    .get("content_type")
                    .and_then(|v| v.as_str())
                    .is_some_and(|ct| ct.starts_with("image/"));
                if let Some(url) = att.get("url").and_then(|v| v.as_str()) {
                    let Some(parts) = parse_http_url(url) else {
                        continue;
                    };
                    if (is_img || is_image_path(parts.path)) && seen.insert(url.to_owned()) {
                        links.push(url.to_owned());
                    }
                }
            }
        }

        if let Some(embeds) = msg.get("embeds").and_then(|v| v.as_array()) {
            for embed in embeds {
                let is_image_embed = embed
                    .get("type")
                    .and_then(|v| v.as_str())
                    .is_some_and(|t| t == "image");
                let candidate = embed
                    .get("image")
                    .and_then(|i| i.get("url"))
                    .and_then(|v| v.as_str())
                    .or_else(|| {
                        if is_image_embed {
                            embed.get("url").and_then(|v| v.as_str())
                        } else {
                            None
                        }
                    })
                    .or_else(|| {
                        embed
                            .get("thumbnail")
                            .and_then(|t| t.get("url"))
                            .and_then(|v| v.as_str())
                            .filter(|u| parse_http_url(u).is_some_and(|p| is_image_path(p.path)))
                    });
                if let Some(url) = candidate.filter(|u| parse_http_url(u).is_some()) {
                    if seen.insert(url.to_owned()) {
                        links.push(url.to_owned());
                    }
                }
            }
        }

        links
    }
}

impl NativePlugin for ImageLinkPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &IMAGE_LINK_SPEC
    }

    fn dynamic_css(&self, _ctx: &PluginContext<'_>) -> Option<String> {
        Some(
            "/* Phencord: ImageLink */\n[class*='messageContent']:has(a[href]) { display: block !important; visibility: visible !important; }\n"
                .to_owned(),
        )
    }

    fn on_incoming_message(&self, msg: &mut serde_json::Value, _ctx: &PluginContext<'_>) -> bool {
        let cur_content = msg
            .get("content")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        let trimmed = cur_content.trim();
        // Never leak signed CDN attachment URLs into messages that have empty content.
        if trimmed.is_empty() || parse_http_url(trimmed).is_none() {
            return false;
        }
        let links = Self::extract_direct_image_links(msg);
        if links.is_empty() {
            return false;
        }

        // Prevent Discord's single-image-URL suppression when message text equals an embedded image URL,
        // inserting a space before `\u{200b}` so Discord's auto-linker terminates the URL cleanly.
        if links.iter().any(|l| l == trimmed) && !cur_content.ends_with(" \u{200b}") {
            let updated = format!("{trimmed} \u{200b}");
            if let Some(obj) = msg.as_object_mut() {
                obj.insert("content".to_owned(), serde_json::Value::String(updated));
                return true;
            }
        }
        false
    }
}

// ---------------------------------------------------------------------------
// 11. oneko
// ---------------------------------------------------------------------------

static ONEKO_SPEC: PluginSpec = PluginSpec {
    id: "oneko",
    name: "oneko",
    description: "cat follow mouse (real)",
    authors: &["aerosstube"],
    tags: &["Fun", "Appearance"],
    required: false,
    hidden: false,
    requires_restart: false,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps::DYNAMIC_THEME,
    settings: &[],
};

pub(super) struct OnekoPlugin;

impl NativePlugin for OnekoPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &ONEKO_SPEC
    }

    fn dynamic_css(&self, _ctx: &PluginContext<'_>) -> Option<String> {
        Some(
            "/* Phencord: oneko */\n\
             #oneko {\n\
               width: 32px;\n\
               height: 32px;\n\
               position: fixed;\n\
               pointer-events: none;\n\
               image-rendering: pixelated;\n\
               z-index: 2147483647;\n\
               background-image: url(\"https://raw.githubusercontent.com/adryd325/oneko.js/main/oneko.gif\");\n\
             }\n"
            .to_owned(),
        )
    }
}
