use serde_json::{Map, Value, json};

use crate::plugins::api::{
    HookCaps, NativePlugin, PluginContext, PluginSpec, SettingDef, SettingKind,
};

use super::gif_and_media_helpers::{
    is_gif_attachment, is_gif_embed, is_gif_url_or_name, percent_decode, strip_query_and_fragment,
    url_filename_segment,
};

// ---------------------------------------------------------------------------
// 11. ImageFilename
// ---------------------------------------------------------------------------

const IMAGE_FILENAME_SETTINGS: &[SettingDef] = &[SettingDef {
    key: "showFullUrl",
    label: "Show Full Url",
    description: "Show the full URL of the image instead of just the file name. Always enabled for GIFs because they usually have no meaningful file name",
    kind: SettingKind::Bool { default: false },
    requires_restart: false,
}];

pub const IMAGE_FILENAME_SPEC: PluginSpec = PluginSpec {
    id: "imageFilename",
    name: "ImageFilename",
    description: "Display the file name of images & GIFs as a tooltip when hovering over them",
    authors: &["aerosstube"],
    tags: &["Media", "Utility"],
    required: false,
    hidden: false,
    requires_restart: false,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps(HookCaps::INCOMING_MESSAGE.0 | HookCaps::DYNAMIC_THEME.0),
    settings: IMAGE_FILENAME_SETTINGS,
};

pub struct ImageFilenamePlugin;

fn is_image_url_or_name(s: &str) -> bool {
    if is_gif_url_or_name(s) {
        return true;
    }
    let lower = strip_query_and_fragment(s).to_ascii_lowercase();
    [".png", ".jpg", ".jpeg", ".webp", ".avif", ".bmp", ".svg", ".ico"]
        .iter()
        .any(|ext| lower.ends_with(ext))
}

fn is_image_or_gif_attachment(att: &Map<String, Value>) -> bool {
    if let Some(ct) = att.get("content_type").and_then(Value::as_str) {
        if ct.to_ascii_lowercase().starts_with("image/") {
            return true;
        }
    }
    for key in ["filename", "url", "proxy_url"] {
        if let Some(s) = att.get(key).and_then(Value::as_str) {
            if is_image_url_or_name(s) {
                return true;
            }
        }
    }
    false
}

/// Computes the hover tooltip label for an image or GIF media item.
pub fn compute_image_filename_label(
    filename: Option<&str>,
    url: Option<&str>,
    is_gif: bool,
    show_full_url: bool,
) -> Option<String> {
    if show_full_url || is_gif {
        if let Some(u) = url.map(str::trim).filter(|s| !s.is_empty()) {
            return Some(u.to_owned());
        }
    }
    if let Some(name) = filename.map(str::trim).filter(|s| !s.is_empty()) {
        return Some(percent_decode(name));
    }
    url.and_then(url_filename_segment).map(percent_decode)
}

impl NativePlugin for ImageFilenamePlugin {
    fn spec(&self) -> &'static PluginSpec {
        &IMAGE_FILENAME_SPEC
    }

    fn dynamic_css(&self, ctx: &PluginContext<'_>) -> Option<String> {
        let show_full_url = ctx.bool("showFullUrl");
        Some(format!(
            "/* Phencord: ImageFilename */\n\
             :root {{\n\
               --phencord-image-filename: 1;\n\
               --phencord-image-filename-full-url: {};\n\
             }}\n\
             [class*=\"imageWrapper_\"][title] {{\n\
               position: relative;\n\
             }}\n\
             [class*=\"imageWrapper_\"][title]:hover::after {{\n\
               content: attr(title);\n\
               position: absolute;\n\
               left: 6px;\n\
               bottom: 6px;\n\
               max-width: calc(100% - 12px);\n\
               padding: 2px 6px;\n\
               border-radius: 4px;\n\
               background: rgba(0, 0, 0, 0.78);\n\
               color: #fff;\n\
               font-size: 12px;\n\
               white-space: nowrap;\n\
               overflow: hidden;\n\
               text-overflow: ellipsis;\n\
               pointer-events: none;\n\
               z-index: 10;\n\
             }}\n",
            u8::from(show_full_url),
        ))
    }

    fn on_incoming_message(&self, msg: &mut Value, ctx: &PluginContext<'_>) -> bool {
        let show_full_url = ctx.bool("showFullUrl");
        let mut modified = false;

        if let Some(attachments) = msg.get_mut("attachments").and_then(Value::as_array_mut) {
            for att in attachments {
                let Some(att_obj) = att.as_object_mut() else {
                    continue;
                };
                if !is_image_or_gif_attachment(att_obj) {
                    continue;
                }
                let is_gif = is_gif_attachment(att_obj);
                let filename = att_obj.get("filename").and_then(Value::as_str).map(str::to_owned);
                let url = att_obj
                    .get("url")
                    .and_then(Value::as_str)
                    .or_else(|| att_obj.get("proxy_url").and_then(Value::as_str))
                    .map(str::to_owned);

                // Preserve filename if only URL was supplied.
                if filename.as_deref().is_none_or(|f| f.trim().is_empty()) {
                    if let Some(derived_name) = url.as_deref().and_then(url_filename_segment) {
                        att_obj.insert("filename".to_owned(), Value::String(percent_decode(derived_name)));
                        modified = true;
                    }
                }

                if let Some(label) = compute_image_filename_label(
                    filename.as_deref(),
                    url.as_deref(),
                    is_gif,
                    show_full_url,
                ) {
                    if att_obj.get("title").and_then(Value::as_str) != Some(label.as_str()) {
                        att_obj.insert("title".to_owned(), Value::String(label));
                        modified = true;
                    }
                }
            }
        }

        if let Some(embeds) = msg.get_mut("embeds").and_then(Value::as_array_mut) {
            for embed in embeds {
                let Some(embed_obj) = embed.as_object_mut() else {
                    continue;
                };
                let is_gif = is_gif_embed(embed_obj);
                let media_url = embed_obj
                    .get("image")
                    .and_then(|v| v.get("url"))
                    .and_then(Value::as_str)
                    .or_else(|| {
                        embed_obj
                            .get("thumbnail")
                            .and_then(|v| v.get("url"))
                            .and_then(Value::as_str)
                    })
                    .or_else(|| embed_obj.get("url").and_then(Value::as_str))
                    .map(str::to_owned);

                let Some(u) = media_url else {
                    continue;
                };
                if !is_gif && !is_image_url_or_name(&u) {
                    continue;
                }
                let has_title = embed_obj
                    .get("title")
                    .and_then(Value::as_str)
                    .is_some_and(|t| !t.trim().is_empty());
                if !has_title {
                    if let Some(label) = compute_image_filename_label(None, Some(&u), is_gif, show_full_url) {
                        embed_obj.insert("title".to_owned(), Value::String(label));
                        modified = true;
                    }
                }
            }
        }

        modified
    }
}

// ---------------------------------------------------------------------------
// 12. ImageZoom
// ---------------------------------------------------------------------------

const IMAGE_ZOOM_SETTINGS: &[SettingDef] = &[
    SettingDef {
        key: "saveZoomValues",
        label: "Save Zoom Values",
        description: "Whether to save zoom and lens size values",
        kind: SettingKind::Bool { default: true },
        requires_restart: false,
    },
    SettingDef {
        key: "invertScroll",
        label: "Invert Scroll",
        description: "Invert scroll",
        kind: SettingKind::Bool { default: true },
        requires_restart: false,
    },
    SettingDef {
        key: "nearestNeighbour",
        label: "Nearest Neighbour",
        description: "Use Nearest Neighbour Interpolation when scaling images",
        kind: SettingKind::Bool { default: false },
        requires_restart: false,
    },
    SettingDef {
        key: "square",
        label: "Square",
        description: "Make the lens square",
        kind: SettingKind::Bool { default: false },
        requires_restart: false,
    },
    SettingDef {
        key: "zoom",
        label: "Zoom",
        description: "Zoom of the lens",
        kind: SettingKind::Number {
            default: 2.0,
            min: 1.0,
            max: 50.0,
            step: 0.5,
            unit: "x",
        },
        requires_restart: false,
    },
    SettingDef {
        key: "size",
        label: "Size",
        description: "Radius / Size of the lens",
        kind: SettingKind::Number {
            default: 100.0,
            min: 50.0,
            max: 1000.0,
            step: 25.0,
            unit: "px",
        },
        requires_restart: false,
    },
    SettingDef {
        key: "zoomSpeed",
        label: "Zoom Speed",
        description: "How fast the zoom / lens size changes",
        kind: SettingKind::Number {
            default: 0.5,
            min: 0.1,
            max: 5.0,
            step: 0.1,
            unit: "x",
        },
        requires_restart: false,
    },
];

pub const IMAGE_ZOOM_SPEC: PluginSpec = PluginSpec {
    id: "imageZoom",
    name: "ImageZoom",
    description: "Lets you zoom in to images and gifs. Use scroll wheel to zoom in and shift + scroll wheel to increase lens radius / size",
    authors: &["aerosstube"],
    tags: &["Media", "Utility"],
    required: false,
    hidden: false,
    requires_restart: true,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps(HookCaps::DYNAMIC_THEME.0 | HookCaps::LOCAL_STORE.0),
    settings: IMAGE_ZOOM_SETTINGS,
};

/// Resolved interactive magnifier lens state for `ImageZoom`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ImageZoomState {
    pub save_zoom_values: bool,
    pub invert_scroll: bool,
    pub nearest_neighbour: bool,
    pub square: bool,
    pub zoom: f64,
    pub size: f64,
    pub zoom_speed: f64,
}

impl ImageZoomState {
    pub fn from_ctx(ctx: &PluginContext<'_>) -> Self {
        Self {
            save_zoom_values: ctx.bool("saveZoomValues"),
            invert_scroll: ctx.bool("invertScroll"),
            nearest_neighbour: ctx.bool("nearestNeighbour"),
            square: ctx.bool("square"),
            zoom: ctx.f64("zoom"),
            size: ctx.f64("size"),
            zoom_speed: ctx.f64("zoomSpeed"),
        }
    }

    /// Applies one scroll-wheel step (positive `wheel_delta` = scroll down).
    /// Holding `shift` adjusts lens size instead of magnification.
    #[allow(dead_code)]
    pub fn apply_wheel(&mut self, wheel_delta: f64, shift: bool) {
        let dir = if wheel_delta >= 0.0 { 1.0 } else { -1.0 };
        let signed = if self.invert_scroll { -dir } else { dir };
        if shift {
            self.size = (self.size + signed * self.zoom_speed * 50.0).clamp(50.0, 1000.0);
        } else {
            self.zoom = (self.zoom + signed * self.zoom_speed).clamp(1.0, 50.0);
        }
    }

    /// Persists current `zoom` and `size` to `ctx.save_store()` when `saveZoomValues` is enabled.
    pub fn persist_if_enabled(&self, ctx: &PluginContext<'_>) {
        if self.save_zoom_values {
            ctx.save_store(&json!({
                "zoom": self.zoom,
                "size": self.size,
            }));
        }
    }
}

pub struct ImageZoomPlugin;

impl NativePlugin for ImageZoomPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &IMAGE_ZOOM_SPEC
    }

    fn on_enable(&self, ctx: &PluginContext<'_>) {
        ImageZoomState::from_ctx(ctx).persist_if_enabled(ctx);
        self.sync_theme(ctx);
    }

    fn on_settings_changed(&self, ctx: &PluginContext<'_>) {
        ImageZoomState::from_ctx(ctx).persist_if_enabled(ctx);
        self.sync_theme(ctx);
    }

    fn dynamic_css(&self, ctx: &PluginContext<'_>) -> Option<String> {
        let st = ImageZoomState::from_ctx(ctx);
        let radius = if st.square { "0px" } else { "50%" };
        let rendering = if st.nearest_neighbour {
            "pixelated"
        } else {
            "auto"
        };

        Some(format!(
            "/* Phencord: ImageZoom */\n\
             :root {{\n\
               --phencord-iz-save-zoom: {save};\n\
               --phencord-iz-invert-scroll: {invert};\n\
               --phencord-iz-nearest-neighbour: {nn};\n\
               --phencord-iz-square: {square};\n\
               --phencord-iz-zoom: {zoom:.2};\n\
               --phencord-iz-size: {size:.0}px;\n\
               --phencord-iz-zoom-speed: {speed:.2};\n\
             }}\n\
             .vc-imgzoom-lens {{\n\
               width: {size:.0}px;\n\
               height: {size:.0}px;\n\
               border-radius: {radius};\n\
               overflow: hidden;\n\
               pointer-events: none;\n\
               box-shadow: 0 4px 16px rgba(0, 0, 0, 0.45);\n\
               border: 2px solid var(--brand-500, #5865f2);\n\
             }}\n\
             .vc-imgzoom-lens img,\n\
             .vc-imgzoom-lens video {{\n\
               transform: scale({zoom:.2});\n\
               image-rendering: {rendering};\n\
             }}\n",
            save = u8::from(st.save_zoom_values),
            invert = u8::from(st.invert_scroll),
            nn = u8::from(st.nearest_neighbour),
            square = u8::from(st.square),
            zoom = st.zoom,
            size = st.size,
            speed = st.zoom_speed,
        ))
    }
}
