//! Dearrow and Decor plugins.

use std::sync::{Mutex, PoisonError};

use crate::plugins::api::{
    HookCaps, NativePlugin, PluginContext, PluginSpec, SelectChoice, SettingDef, SettingKind,
};

use super::helpers::{
    extract_youtube_ref, is_snowflake, is_valid_id_token, mutate_json_string_field,
    parse_http_url, BoundedUserMap,
};

// ---------------------------------------------------------------------------
// 4. Dearrow
// ---------------------------------------------------------------------------

static DEARROW_REPLACE_CHOICES: &[SelectChoice] = &[
    SelectChoice {
        label: "Everything (Titles & Thumbnails)",
        value: "0",
    },
    SelectChoice {
        label: "Titles",
        value: "1",
    },
    SelectChoice {
        label: "Thumbnails",
        value: "2",
    },
];

static DEARROW_SETTINGS: &[SettingDef] = &[
    SettingDef {
        key: "hideButton",
        label: "Hide Button",
        description: "Hides the Dearrow button from YouTube embeds",
        kind: SettingKind::Bool { default: false },
        requires_restart: true,
    },
    SettingDef {
        key: "replaceElements",
        label: "Replace Elements",
        description: "Choose which elements of the embed will be replaced",
        kind: SettingKind::Select {
            default: "0",
            options: DEARROW_REPLACE_CHOICES,
        },
        requires_restart: true,
    },
    SettingDef {
        key: "dearrowByDefault",
        label: "Dearrow By Default",
        description: "Dearrow videos automatically",
        kind: SettingKind::Bool { default: true },
        requires_restart: false,
    },
];

static DEARROW_SPEC: PluginSpec = PluginSpec {
    id: "dearrow",
    name: "Dearrow",
    description: "Makes YouTube embed titles and thumbnails less sensationalist, powered by Dearrow",
    authors: &["aerosstube"],
    tags: &["Media", "Utility"],
    required: false,
    hidden: false,
    requires_restart: false,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps(HookCaps::INCOMING_MESSAGE.0 | HookCaps::DYNAMIC_THEME.0),
    settings: DEARROW_SETTINGS,
};

pub(super) struct DearrowPlugin;

impl DearrowPlugin {
    fn is_valid_youtube_id(video_id: &str) -> bool {
        video_id.len() == 11
            && video_id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    }

    fn thumbnail_url(video_id: &str) -> Option<String> {
        if !Self::is_valid_youtube_id(video_id) {
            return None;
        }
        Some(format!(
            "https://dearrow-thumb.ajay.app/api/v1/getThumbnail?videoID={video_id}"
        ))
    }

    /// Normalizes clickbait ALL-CAPS words and repeated punctuation (`!!!`, `???`).
    fn clean_title(title: &str) -> String {
        let mut out = String::with_capacity(title.len());
        let mut prev_punct: Option<char> = None;
        for word in title.split_whitespace() {
            if !out.is_empty() {
                out.push(' ');
            }
            let letters: usize = word.chars().filter(|c| c.is_alphabetic()).count();
            let uppers: usize = word.chars().filter(|c| c.is_uppercase()).count();
            let normalized_word = if letters >= 3 && uppers == letters {
                let mut chars = word.chars();
                let mut w = String::with_capacity(word.len());
                if let Some(first) = chars.next() {
                    w.push(first);
                    for c in chars {
                        for lc in c.to_lowercase() {
                            w.push(lc);
                        }
                    }
                }
                w
            } else {
                word.to_owned()
            };
            for ch in normalized_word.chars() {
                if matches!(ch, '!' | '?') {
                    if prev_punct == Some(ch) {
                        continue;
                    }
                    prev_punct = Some(ch);
                } else {
                    prev_punct = None;
                }
                out.push(ch);
            }
        }
        out
    }
}

impl NativePlugin for DearrowPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &DEARROW_SPEC
    }

    fn dynamic_css(&self, ctx: &PluginContext<'_>) -> Option<String> {
        let hide_btn = ctx.bool("hideButton");
        let mode = match ctx.str("replaceElements") {
            "1" => "1",
            "2" => "2",
            _ => "0",
        };
        let mut css = format!(
            "/* Phencord: Dearrow (mode={mode}) */\n.vc-dearrow-toggle-btn {{ cursor: pointer; opacity: 0.85; }}\n"
        );
        if hide_btn {
            css.push_str(".vc-dearrow-toggle-btn { display: none !important; }\n");
        }
        Some(css)
    }

    fn on_incoming_message(&self, msg: &mut serde_json::Value, ctx: &PluginContext<'_>) -> bool {
        if !ctx.bool("dearrowByDefault") {
            return false;
        }
        let replace_mode = ctx.str("replaceElements");
        let replace_titles = matches!(replace_mode, "0" | "1");
        let replace_thumbs = matches!(replace_mode, "0" | "2");

        let Some(embeds) = msg.get_mut("embeds").and_then(|v| v.as_array_mut()) else {
            return false;
        };
        let mut changed = false;

        for embed in embeds {
            let Some(obj) = embed.as_object_mut() else {
                continue;
            };
            let video_id = obj
                .get("url")
                .and_then(|v| v.as_str())
                .and_then(extract_youtube_ref)
                .or_else(|| {
                    obj.get("video")
                        .and_then(|v| v.get("url"))
                        .and_then(|v| v.as_str())
                        .and_then(extract_youtube_ref)
                })
                .map(|yt| yt.video_id)
                .filter(|id| Self::is_valid_youtube_id(id));

            let Some(video_id) = video_id else {
                continue;
            };

            if replace_titles
                && mutate_json_string_field(obj, "title", |t| {
                    let cleaned = Self::clean_title(t);
                    if cleaned != t { Some(cleaned) } else { None }
                })
            {
                changed = true;
            }

            // Never overwrite `proxy_url` with third-party `dearrow-thumb.ajay.app` (which would
            // bypass Discord's media proxy and leak the user's IP + private DM video IDs).
            if replace_thumbs {
                if let Some(thumb_url) = Self::thumbnail_url(&video_id) {
                    if let Some(thumb) = obj.get_mut("thumbnail").and_then(|v| v.as_object_mut()) {
                        if mutate_json_string_field(thumb, "url", |_| Some(thumb_url.clone())) {
                            changed = true;
                        }
                    }
                }
            }
        }

        changed
    }
}

// ---------------------------------------------------------------------------
// 5. Decor
// ---------------------------------------------------------------------------

static DECOR_SETTINGS: &[SettingDef] = &[
    SettingDef {
        key: "changeDecoration",
        label: "Change Decoration",
        description: "",
        kind: SettingKind::String {
            default: "",
            placeholder: "Decor preset hash or asset URL",
        },
        requires_restart: false,
    },
    SettingDef {
        key: "agreedToGuidelines",
        label: "Agreed To Guidelines",
        description: "Agreed to guidelines",
        kind: SettingKind::Bool { default: false },
        requires_restart: false,
    },
];

static DECOR_SPEC: PluginSpec = PluginSpec {
    id: "decor",
    name: "Decor",
    description: "Create and use your own custom avatar decorations, or pick your favorite from the presets.",
    authors: &["aerosstube"],
    tags: &["Appearance", "Customisation"],
    required: false,
    hidden: false,
    requires_restart: false,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps(
        HookCaps::INCOMING_MESSAGE.0 | HookCaps::DYNAMIC_THEME.0 | HookCaps::LOCAL_STORE.0,
    ),
    settings: DECOR_SETTINGS,
};

pub(super) struct DecorPlugin {
    user_decorations: Mutex<BoundedUserMap>,
    observed_decorations: Mutex<BoundedUserMap>,
}

impl DecorPlugin {
    pub(super) fn new() -> Self {
        Self {
            user_decorations: Mutex::new(BoundedUserMap::default()),
            observed_decorations: Mutex::new(BoundedUserMap::default()),
        }
    }

    fn resolve_decoration_url(raw: &str) -> Option<String> {
        let trimmed = raw.trim();
        if trimmed.is_empty()
            || trimmed.chars().any(|c| {
                c.is_whitespace()
                    || c.is_control()
                    || matches!(c, '"' | '\'' | '(' | ')' | '\\' | ';' | '{' | '}')
            })
        {
            return None;
        }
        if let Some(parts) = parse_http_url(trimmed) {
            if parts.scheme.eq_ignore_ascii_case("https") {
                return Some(trimmed.to_owned());
            }
            return None;
        }
        if is_valid_id_token(trimmed) {
            return Some(format!("https://cdn.decor.fieryflames.dev/{trimmed}.png"));
        }
        None
    }

    #[allow(dead_code)]
    pub(super) fn decoration_url_for_user(&self, user_id: &str) -> Option<String> {
        {
            let observed = self
                .observed_decorations
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if let Some(url) = observed.get(user_id) {
                return Some(url.to_owned());
            }
        }
        let mapped = self
            .user_decorations
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        mapped.get(user_id).and_then(Self::resolve_decoration_url)
    }

    #[cfg(test)]
    pub(super) fn hydrate_users(&self, store: &serde_json::Value) {
        let mut cache = self
            .user_decorations
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        cache.hydrate_from_store(store);
    }
}

impl NativePlugin for DecorPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &DECOR_SPEC
    }

    fn on_enable(&self, ctx: &PluginContext<'_>) {
        let store = ctx.load_store();
        {
            let mut cache = self
                .user_decorations
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            cache.hydrate_from_store(&store);
        }
        self.sync_theme(ctx);
    }

    fn on_disable(&self, ctx: &PluginContext<'_>) {
        {
            let mut cache = self
                .user_decorations
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            cache.clear();
        }
        {
            let mut observed = self
                .observed_decorations
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            observed.clear();
        }
        ctx.clear_css();
        ctx.clear_semantic_tokens();
    }

    fn dynamic_css(&self, ctx: &PluginContext<'_>) -> Option<String> {
        let dec = ctx.str("changeDecoration");
        let agreed = ctx.bool("agreedToGuidelines");
        let asset_url = Self::resolve_decoration_url(dec);
        let user_rules: Vec<(String, String)> = {
            let cache = self
                .user_decorations
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            cache
                .order
                .iter()
                .filter(|uid| is_snowflake(uid))
                .filter_map(|uid| {
                    let raw = cache.get(uid)?;
                    let url = Self::resolve_decoration_url(raw)?;
                    Some((uid.clone(), url))
                })
                .collect()
        };
        if asset_url.is_none() && !agreed && user_rules.is_empty() {
            return None;
        }
        let mut css = String::from(
            "/* Phencord: Decor */\n.vc-decor-avatar-decoration { pointer-events: none; position: absolute; inset: 0; }\n",
        );
        if let Some(url) = asset_url {
            css.push_str(&format!(
                ":root {{ --vc-decor-active-asset: url(\"{url}\"); }}\n"
            ));
        }
        for (uid, url) in user_rules {
            css.push_str(&format!(
                "[data-user-id=\"{uid}\"] .vc-decor-avatar-decoration {{ background-image: url(\"{url}\"); }}\n"
            ));
        }
        Some(css)
    }

    fn on_incoming_message(&self, msg: &mut serde_json::Value, _ctx: &PluginContext<'_>) -> bool {
        let Some(author) = msg.get("author").and_then(|v| v.as_object()) else {
            return false;
        };
        if author.get("avatar_decoration_data").is_some_and(|v| !v.is_null()) {
            return false;
        }
        let Some(user_id) = author.get("id").and_then(|v| v.as_str()) else {
            return false;
        };
        let resolved = {
            let cache = self
                .user_decorations
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            cache.get(user_id).and_then(Self::resolve_decoration_url)
        };
        if let Some(url) = resolved {
            let mut observed = self
                .observed_decorations
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            observed.insert(user_id.to_owned(), url);
        }
        // Never mutate Discord's `author.avatar_decoration_data` wire JSON (non-numeric
        // `sku_id` values cause serde Snowflake deserialization failures).
        false
    }
}
