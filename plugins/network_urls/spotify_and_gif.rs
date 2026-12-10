//! FixSpotifyEmbeds and GifProviderSwitcher plugins.

use crate::plugins::api::{
    mutate_json_content, rewrite_urls_in_text, HookCaps, NativePlugin, PluginContext, PluginSpec,
    SelectChoice, SettingDef, SettingKind,
};

use super::helpers::{
    get_query_param, host_matches, is_valid_id_token, mutate_embed_urls, mutate_json_string_field,
    parse_http_url, percent_decode, percent_encode,
};

// ---------------------------------------------------------------------------
// 8. FixSpotifyEmbeds
// ---------------------------------------------------------------------------

static FIX_SPOTIFY_EMBEDS_SETTINGS: &[SettingDef] = &[SettingDef {
    key: "volume",
    label: "Volume",
    description: "The volume % to set for spotify embeds. Anything above 10% is veeeery loud",
    kind: SettingKind::Number {
        default: 10.0,
        min: 0.0,
        max: 100.0,
        step: 5.0,
        unit: "%",
    },
    requires_restart: false,
}];

static FIX_SPOTIFY_EMBEDS_SPEC: PluginSpec = PluginSpec {
    id: "fixSpotifyEmbeds.desktop",
    name: "FixSpotifyEmbeds",
    description: "Fixes spotify embeds being incredibly loud by letting you customise the volume",
    authors: &["aerosstube"],
    tags: &["Media", "Customisation"],
    required: false,
    hidden: false,
    requires_restart: false,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps(
        HookCaps::OUTGOING_MESSAGE.0
            | HookCaps::EDIT_MESSAGE.0
            | HookCaps::INCOMING_MESSAGE.0
            | HookCaps::DYNAMIC_THEME.0,
    ),
    settings: FIX_SPOTIFY_EMBEDS_SETTINGS,
};

pub(super) struct FixSpotifyEmbedsPlugin;

struct SpotifyRef {
    kind: String,
    id: String,
    is_embed: bool,
}

impl FixSpotifyEmbedsPlugin {
    fn extract_spotify_ref(url: &str) -> Option<SpotifyRef> {
        let parts = parse_http_url(url)?;
        if !matches!(
            parts.host_lower.as_str(),
            "open.spotify.com" | "play.spotify.com"
        ) {
            return None;
        }
        let mut segs: Vec<&str> = parts
            .path
            .trim_start_matches('/')
            .split('/')
            .filter(|s| !s.is_empty())
            .collect();
        if segs.first().is_some_and(|s| s.starts_with("intl-")) {
            segs.remove(0);
        }
        let is_embed = if segs.first().copied() == Some("embed") {
            segs.remove(0);
            true
        } else {
            false
        };
        if segs.len() < 2 {
            return None;
        }
        let kind = segs[0];
        let id = segs[1];
        if !matches!(
            kind,
            "track" | "album" | "playlist" | "artist" | "episode" | "show"
        ) || !is_valid_id_token(id)
        {
            return None;
        }
        Some(SpotifyRef {
            kind: kind.to_owned(),
            id: id.to_owned(),
            is_embed,
        })
    }

    fn normalize_share_url(url: &str) -> Option<String> {
        let sp = Self::extract_spotify_ref(url)?;
        let rebuilt = if sp.is_embed {
            format!("https://open.spotify.com/embed/{}/{}", sp.kind, sp.id)
        } else {
            format!("https://open.spotify.com/{}/{}", sp.kind, sp.id)
        };
        if rebuilt != url {
            Some(rebuilt)
        } else {
            None
        }
    }

    fn normalize_embed_url(url: &str, volume_pct: i64) -> Option<String> {
        let sp = Self::extract_spotify_ref(url)?;
        let vol = volume_pct.clamp(0, 100);
        let rebuilt = format!(
            "https://open.spotify.com/embed/{}/{}?phencord_volume={vol}",
            sp.kind, sp.id
        );
        if rebuilt != url {
            Some(rebuilt)
        } else {
            None
        }
    }
}

impl NativePlugin for FixSpotifyEmbedsPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &FIX_SPOTIFY_EMBEDS_SPEC
    }

    fn dynamic_css(&self, ctx: &PluginContext<'_>) -> Option<String> {
        let vol = ctx.f64("volume").clamp(0.0, 100.0);
        let scalar = vol / 100.0;
        Some(format!(
            "/* Phencord: FixSpotifyEmbeds (volume={vol:.0}%) */\n:root {{ --phencord-spotify-embed-volume: {scalar:.2}; }}\n"
        ))
    }

    fn on_outgoing_message(&self, msg: &mut serde_json::Value, _ctx: &PluginContext<'_>) -> bool {
        mutate_json_content(msg, |text| {
            rewrite_urls_in_text(text, Self::normalize_share_url)
        })
    }

    fn on_edit_message(&self, content: &mut String, _ctx: &PluginContext<'_>) -> bool {
        if let Some(updated) = rewrite_urls_in_text(content, Self::normalize_share_url) {
            *content = updated;
            true
        } else {
            false
        }
    }

    fn on_incoming_message(&self, msg: &mut serde_json::Value, ctx: &PluginContext<'_>) -> bool {
        let vol = ctx.i64("volume").clamp(0, 100);
        let mut changed = mutate_json_content(msg, |text| {
            rewrite_urls_in_text(text, Self::normalize_share_url)
        });

        if let Some(embeds) = msg.get_mut("embeds").and_then(|v| v.as_array_mut()) {
            for embed in embeds {
                let Some(obj) = embed.as_object_mut() else {
                    continue;
                };
                if mutate_json_string_field(obj, "url", Self::normalize_share_url) {
                    changed = true;
                }
                if let Some(video) = obj.get_mut("video").and_then(|v| v.as_object_mut()) {
                    if mutate_json_string_field(video, "url", |u| {
                        Self::normalize_embed_url(u, vol)
                    }) {
                        changed = true;
                    }
                }
            }
        }
        changed
    }
}

// ---------------------------------------------------------------------------
// 9. GifProviderSwitcher
// ---------------------------------------------------------------------------

static GIF_PROVIDER_CHOICES: &[SelectChoice] = &[
    SelectChoice {
        label: "Tenor",
        value: "tenor",
    },
    SelectChoice {
        label: "Giphy",
        value: "giphy",
    },
    SelectChoice {
        label: "Klipy",
        value: "klipy",
    },
];

static GIF_PROVIDER_SETTINGS: &[SettingDef] = &[SettingDef {
    key: "provider",
    label: "Provider",
    description: "The provider to use. You can also change this directly in the GIF picker",
    kind: SettingKind::Select {
        default: "tenor",
        options: GIF_PROVIDER_CHOICES,
    },
    requires_restart: false,
}];

static GIF_PROVIDER_SWITCHER_SPEC: PluginSpec = PluginSpec {
    id: "gifProviderSwitcher",
    name: "GifProviderSwitcher",
    description: "Allows you to use Tenor or Giphy GIF search instead of Klipy",
    authors: &["aerosstube"],
    tags: &["Media", "Chat", "Emotes"],
    required: false,
    hidden: false,
    requires_restart: false,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps(
        HookCaps::OUTGOING_MESSAGE.0 | HookCaps::INCOMING_MESSAGE.0 | HookCaps::DYNAMIC_THEME.0,
    ),
    settings: GIF_PROVIDER_SETTINGS,
};

pub(super) struct GifProviderSwitcherPlugin;

impl GifProviderSwitcherPlugin {
    fn search_url(provider: &str, query: &str) -> String {
        let trimmed = query.trim();
        let slug: String = trimmed
            .split_whitespace()
            .map(percent_encode)
            .collect::<Vec<_>>()
            .join("-");
        match provider {
            "giphy" => format!("https://giphy.com/search/{slug}"),
            "klipy" => format!("https://klipy.com/search?q={}", percent_encode(trimmed)),
            _ => format!("https://tenor.com/search/{slug}-gifs"),
        }
    }

    fn rewrite_search_url(url: &str, provider: &str) -> Option<String> {
        let parts = parse_http_url(url)?;
        let query_text = if host_matches(&parts.host_lower, "klipy.com")
            && parts.path.starts_with("/search")
        {
            parts
                .query
                .and_then(|q| get_query_param(q, "q"))
                .filter(|q| !q.is_empty())
                .map(|q| percent_decode(q, true))
        } else if host_matches(&parts.host_lower, "tenor.com")
            && parts.path.starts_with("/search/")
        {
            let seg = parts
                .path
                .trim_start_matches("/search/")
                .trim_end_matches('/')
                .trim_end_matches("-gifs");
            if seg.is_empty() {
                None
            } else {
                Some(percent_decode(seg, false).replace('-', " "))
            }
        } else if host_matches(&parts.host_lower, "giphy.com")
            && parts.path.starts_with("/search/")
        {
            let seg = parts.path.trim_start_matches("/search/").trim_end_matches('/');
            if seg.is_empty() {
                None
            } else {
                Some(percent_decode(seg, false).replace('-', " "))
            }
        } else {
            None
        }?;

        let target = Self::search_url(provider, &query_text);
        if target != url {
            Some(target)
        } else {
            None
        }
    }
}

impl NativePlugin for GifProviderSwitcherPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &GIF_PROVIDER_SWITCHER_SPEC
    }

    fn dynamic_css(&self, ctx: &PluginContext<'_>) -> Option<String> {
        let provider = match ctx.str("provider") {
            "giphy" => "giphy",
            "klipy" => "klipy",
            _ => "tenor",
        };
        Some(format!(
            "/* Phencord: GifProviderSwitcher (provider={provider}) */\n:root {{ --phencord-gif-provider: \"{provider}\"; }}\n.vc-gif-provider-switcher {{ display: inline-flex; gap: 4px; align-items: center; }}\n"
        ))
    }

    fn on_outgoing_message(&self, msg: &mut serde_json::Value, ctx: &PluginContext<'_>) -> bool {
        let provider = ctx.str("provider");
        mutate_json_content(msg, |text| {
            if let Some(rest) = text.trim().strip_prefix("/gif ") {
                let q = rest.trim();
                if !q.is_empty() {
                    return Some(Self::search_url(provider, q));
                }
            }
            rewrite_urls_in_text(text, |url| Self::rewrite_search_url(url, provider))
        })
    }

    fn on_incoming_message(&self, msg: &mut serde_json::Value, ctx: &PluginContext<'_>) -> bool {
        let provider = ctx.str("provider");
        let c1 = mutate_json_content(msg, |text| {
            rewrite_urls_in_text(text, |url| Self::rewrite_search_url(url, provider))
        });
        let c2 = mutate_embed_urls(msg, |url| Self::rewrite_search_url(url, provider));
        c1 || c2
    }
}
