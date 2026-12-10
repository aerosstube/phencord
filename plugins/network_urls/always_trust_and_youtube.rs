//! AlwaysTrust and BetterYouTubeEmbeds plugins.

use crate::plugins::api::{
    mutate_json_content, rewrite_urls_in_text, transform_outside_code, HookCaps, NativePlugin,
    PluginContext, PluginSpec, SettingDef, SettingKind,
};

use super::helpers::{
    extract_youtube_ref, host_matches, mutate_json_string_field, parse_http_url, YouTubeRef,
};

// ---------------------------------------------------------------------------
// 1. AlwaysTrust
// ---------------------------------------------------------------------------

static ALWAYS_TRUST_SETTINGS: &[SettingDef] = &[
    SettingDef {
        key: "domain",
        label: "Domain",
        description: "Remove the untrusted domain popup when opening links",
        kind: SettingKind::Bool { default: true },
        requires_restart: true,
    },
    SettingDef {
        key: "file",
        label: "File",
        description: "Remove the 'Potentially Dangerous Download' popup when opening links",
        kind: SettingKind::Bool { default: true },
        requires_restart: true,
    },
];

static ALWAYS_TRUST_SPEC: PluginSpec = PluginSpec {
    id: "alwaysTrust",
    name: "AlwaysTrust",
    description: "Removes the annoying untrusted domain and suspicious file popup",
    authors: &["aerosstube"],
    tags: &["Utility"],
    required: false,
    hidden: false,
    requires_restart: false,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps(
        HookCaps::INCOMING_MESSAGE.0 | HookCaps::DYNAMIC_THEME.0 | HookCaps::LOCAL_STORE.0,
    ),
    settings: ALWAYS_TRUST_SETTINGS,
};

pub(super) struct AlwaysTrustPlugin;

impl AlwaysTrustPlugin {
    fn sync_policy(&self, ctx: &PluginContext<'_>) {
        let trust_domain = ctx.bool("domain");
        let trust_file = ctx.bool("file");
        ctx.save_store(&serde_json::json!({
            "trust_all_domains": trust_domain,
            "trust_all_files": trust_file,
        }));
    }

    fn is_trusted_domain_url(url: &str, trust_all_domains: bool) -> bool {
        let Some(parts) = parse_http_url(url) else {
            return false;
        };
        if trust_all_domains {
            return !parts.host_lower.is_empty();
        }
        host_matches(&parts.host_lower, "discord.com")
            || host_matches(&parts.host_lower, "discordapp.com")
            || host_matches(&parts.host_lower, "discordapp.net")
    }
}

impl NativePlugin for AlwaysTrustPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &ALWAYS_TRUST_SPEC
    }

    fn on_enable(&self, ctx: &PluginContext<'_>) {
        self.sync_theme(ctx);
        self.sync_policy(ctx);
    }

    fn on_settings_changed(&self, ctx: &PluginContext<'_>) {
        self.sync_theme(ctx);
        self.sync_policy(ctx);
    }

    fn dynamic_css(&self, ctx: &PluginContext<'_>) -> Option<String> {
        let trust_domain = ctx.bool("domain");
        let trust_file = ctx.bool("file");
        if !trust_domain && !trust_file {
            return None;
        }
        let mut css = String::from("/* Phencord: AlwaysTrust */\n");
        if trust_domain {
            css.push_str(
                "[class*='untrustedLinkModal'], [class*='maskedLinkWarning'] { display: none !important; }\n",
            );
        }
        if trust_file {
            css.push_str(
                "[class*='suspiciousDownloadModal'], [class*='dangerousFileWarning'] { display: none !important; }\n",
            );
        }
        Some(css)
    }

    fn on_incoming_message(&self, msg: &mut serde_json::Value, ctx: &PluginContext<'_>) -> bool {
        let trust_domain = ctx.bool("domain");
        let trust_file = ctx.bool("file");
        if !trust_domain && !trust_file {
            return false;
        }
        let mut changed = false;

        if trust_domain {
            if let Some(embeds) = msg.get_mut("embeds").and_then(|v| v.as_array_mut()) {
                for embed in embeds {
                    let Some(obj) = embed.as_object_mut() else {
                        continue;
                    };
                    let has_valid_url = obj
                        .get("url")
                        .and_then(|v| v.as_str())
                        .is_some_and(|u| Self::is_trusted_domain_url(u, true));
                    if has_valid_url {
                        if obj.remove("untrusted").is_some() {
                            changed = true;
                        }
                        if obj.remove("suspicious_link").is_some() {
                            changed = true;
                        }
                    }
                }
            }
        }

        if trust_file {
            if let Some(attachments) = msg.get_mut("attachments").and_then(|v| v.as_array_mut()) {
                for att in attachments {
                    let Some(obj) = att.as_object_mut() else {
                        continue;
                    };
                    if obj.remove("suspicious").is_some() {
                        changed = true;
                    }
                    if obj.remove("dangerous_download").is_some() {
                        changed = true;
                    }
                }
            }
        }

        changed
    }
}

// ---------------------------------------------------------------------------
// 2. BetterYouTubeEmbeds
// ---------------------------------------------------------------------------

static BETTER_YT_EMBEDS_SETTINGS: &[SettingDef] = &[
    SettingDef {
        key: "fixBlockedEmbeds",
        label: "Fix Blocked Embeds",
        description: "Restore videos blocked from displaying in Discord, for example by UMG",
        kind: SettingKind::Bool { default: true },
        requires_restart: true,
    },
    SettingDef {
        key: "blockAds",
        label: "Block Ads",
        description: "Blocks ads in YouTube embeds and WatchTogether. Video may take some seconds to load, due to YouTube's anti-ad measures",
        kind: SettingKind::Bool { default: true },
        requires_restart: false,
    },
];

static BETTER_YT_EMBEDS_SPEC: PluginSpec = PluginSpec {
    id: "betterYoutubeEmbeds.desktop",
    name: "BetterYouTubeEmbeds",
    description: "Block ads & bypass UMG blocks",
    authors: &["aerosstube"],
    tags: &["Media", "Utility"],
    required: false,
    hidden: false,
    requires_restart: false,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps(
        HookCaps::OUTGOING_MESSAGE.0 | HookCaps::EDIT_MESSAGE.0 | HookCaps::INCOMING_MESSAGE.0,
    ),
    settings: BETTER_YT_EMBEDS_SETTINGS,
};

pub(super) struct BetterYouTubeEmbedsPlugin;

impl BetterYouTubeEmbedsPlugin {
    fn build_nocookie_embed_url(yt: &YouTubeRef) -> String {
        let mut params = Vec::new();
        if let Some(start) = yt.start_seconds {
            if start > 0 {
                params.push(format!("start={start}"));
            }
        }
        if let Some(ref list) = yt.list {
            params.push(format!("list={list}"));
        }
        let base = format!("https://www.youtube-nocookie.com/embed/{}", yt.video_id);
        if params.is_empty() {
            base
        } else {
            format!("{base}?{}", params.join("&"))
        }
    }

    fn build_clean_watch_url(yt: &YouTubeRef) -> String {
        let mut params = vec![format!("v={}", yt.video_id)];
        if let Some(list) = &yt.list {
            params.push(format!("list={list}"));
        }
        if let Some(start) = yt.start_seconds {
            if start > 0 {
                params.push(format!("t={start}"));
            }
        }
        format!("https://www.youtube.com/watch?{}", params.join("&"))
    }

    fn rewrite_content_url(url: &str, use_nocookie_all: bool, block_ads: bool) -> Option<String> {
        let yt = extract_youtube_ref(url)?;
        let rebuilt = if use_nocookie_all || (yt.is_embed_path && block_ads) {
            Self::build_nocookie_embed_url(&yt)
        } else {
            Self::build_clean_watch_url(&yt)
        };
        if rebuilt != url {
            Some(rebuilt)
        } else {
            None
        }
    }

    fn suppress_youtube_embeds_in_text(text: &str) -> Option<String> {
        let mut changed = false;
        let out = transform_outside_code(text, |chunk| {
            let mut res = String::with_capacity(chunk.len() + 8);
            let mut rest = chunk;
            while let Some(pos) = rest
                .find("http://")
                .into_iter()
                .chain(rest.find("https://"))
                .min()
            {
                let prefix = &rest[..pos];
                let already_wrapped_left = prefix.ends_with('<');
                res.push_str(prefix);
                let after = &rest[pos..];
                let end = after
                    .find(|c: char| {
                        c.is_whitespace() || matches!(c, '<' | '>' | ')' | ']' | '"' | '\'')
                    })
                    .unwrap_or(after.len());
                let url = &after[..end];
                let already_wrapped_right = after[end..].starts_with('>');
                if extract_youtube_ref(url).is_some()
                    && !(already_wrapped_left && already_wrapped_right)
                {
                    changed = true;
                    res.push('<');
                    res.push_str(url);
                    res.push('>');
                } else {
                    res.push_str(url);
                }
                rest = &after[end..];
            }
            res.push_str(rest);
            res
        });
        if changed { Some(out) } else { None }
    }
}

impl NativePlugin for BetterYouTubeEmbedsPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &BETTER_YT_EMBEDS_SPEC
    }

    fn on_outgoing_message(&self, msg: &mut serde_json::Value, ctx: &PluginContext<'_>) -> bool {
        let disable_embeds = ctx
            .config
            .plugin_setting_bool(self.spec().id, "disableYoutubeEmbeds", false);
        if disable_embeds {
            return mutate_json_content(msg, Self::suppress_youtube_embeds_in_text);
        }
        let block_ads = ctx.bool("blockAds");
        let fix_blocked = ctx.bool("fixBlockedEmbeds");
        let nocookie_explicit = ctx
            .config
            .plugin_setting_bool(self.spec().id, "nocookie", false);
        if !block_ads && !fix_blocked && !nocookie_explicit {
            return false;
        }
        mutate_json_content(msg, |text| {
            rewrite_urls_in_text(text, |url| {
                Self::rewrite_content_url(url, nocookie_explicit, block_ads || fix_blocked)
            })
        })
    }

    fn on_edit_message(&self, content: &mut String, ctx: &PluginContext<'_>) -> bool {
        let disable_embeds = ctx
            .config
            .plugin_setting_bool(self.spec().id, "disableYoutubeEmbeds", false);
        if disable_embeds {
            if let Some(updated) = Self::suppress_youtube_embeds_in_text(content) {
                *content = updated;
                return true;
            }
            return false;
        }
        let block_ads = ctx.bool("blockAds");
        let fix_blocked = ctx.bool("fixBlockedEmbeds");
        let nocookie_explicit = ctx
            .config
            .plugin_setting_bool(self.spec().id, "nocookie", false);
        if !block_ads && !fix_blocked && !nocookie_explicit {
            return false;
        }
        if let Some(updated) = rewrite_urls_in_text(content, |url| {
            Self::rewrite_content_url(url, nocookie_explicit, block_ads || fix_blocked)
        }) {
            *content = updated;
            true
        } else {
            false
        }
    }

    fn on_incoming_message(&self, msg: &mut serde_json::Value, ctx: &PluginContext<'_>) -> bool {
        let disable_embeds = ctx
            .config
            .plugin_setting_bool(self.spec().id, "disableYoutubeEmbeds", false);
        let block_ads = ctx.bool("blockAds");
        let fix_blocked = ctx.bool("fixBlockedEmbeds");
        let nocookie_explicit = ctx
            .config
            .plugin_setting_bool(self.spec().id, "nocookie", false);

        let mut changed = false;

        if disable_embeds {
            if mutate_json_content(msg, Self::suppress_youtube_embeds_in_text) {
                changed = true;
            }
            if let Some(embeds) = msg.get_mut("embeds").and_then(|v| v.as_array_mut()) {
                let before = embeds.len();
                embeds.retain(|e| {
                    let is_yt_url = e
                        .get("url")
                        .and_then(|v| v.as_str())
                        .is_some_and(|u| extract_youtube_ref(u).is_some());
                    let is_yt_vid = e
                        .get("video")
                        .and_then(|v| v.get("url"))
                        .and_then(|v| v.as_str())
                        .is_some_and(|u| extract_youtube_ref(u).is_some());
                    !(is_yt_url || is_yt_vid)
                });
                if embeds.len() != before {
                    changed = true;
                }
            }
            return changed;
        }

        if !block_ads && !fix_blocked && !nocookie_explicit {
            return false;
        }

        let use_nocookie_embeds = block_ads || fix_blocked || nocookie_explicit;

        if mutate_json_content(msg, |text| {
            rewrite_urls_in_text(text, |url| {
                Self::rewrite_content_url(url, nocookie_explicit, use_nocookie_embeds)
            })
        }) {
            changed = true;
        }

        if let Some(embeds) = msg.get_mut("embeds").and_then(|v| v.as_array_mut()) {
            for embed in embeds {
                let Some(obj) = embed.as_object_mut() else {
                    continue;
                };
                let yt_from_url = obj
                    .get("url")
                    .and_then(|v| v.as_str())
                    .and_then(extract_youtube_ref);
                let yt_from_video = obj
                    .get("video")
                    .and_then(|v| v.get("url"))
                    .and_then(|v| v.as_str())
                    .and_then(extract_youtube_ref);

                if let Some(ref yt) = yt_from_url {
                    let target = if use_nocookie_embeds {
                        Self::build_nocookie_embed_url(yt)
                    } else {
                        Self::build_clean_watch_url(yt)
                    };
                    if mutate_json_string_field(obj, "url", |_| Some(target.clone())) {
                        changed = true;
                    }
                }

                if let Some(yt) = yt_from_video.or(yt_from_url) {
                    let embed_url = Self::build_nocookie_embed_url(&yt);
                    if let Some(video_obj) = obj.get_mut("video").and_then(|v| v.as_object_mut()) {
                        if mutate_json_string_field(video_obj, "url", |_| Some(embed_url.clone())) {
                            changed = true;
                        }
                    } else if fix_blocked {
                        let mut video_obj = serde_json::Map::new();
                        video_obj.insert(
                            "url".to_owned(),
                            serde_json::Value::String(embed_url),
                        );
                        obj.insert("video".to_owned(), serde_json::Value::Object(video_obj));
                        changed = true;
                    }
                }
            }
        }

        changed
    }
}
