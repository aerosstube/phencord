//! Native Phencord plugins for URL sanitization, embed fixing, media link handling,
//! translation, and external service integrations (`network_urls` batch — 18 plugins).

use std::collections::{BTreeSet, HashMap, VecDeque};
use std::sync::{Mutex, PoisonError};

use crate::plugins::api::{
    filter_url_query_params, mutate_json_content, rewrite_urls_in_text, transform_outside_code,
    HookCaps, NativePlugin, PluginContext, PluginSpec, SelectChoice, SettingDef, SettingKind,
};

const USER_ASSET_CACHE_CAPACITY: usize = 2048;

#[derive(Default)]
struct BoundedUserMap {
    entries: HashMap<String, String>,
    order: VecDeque<String>,
}

impl BoundedUserMap {
    fn insert(&mut self, user_id: String, value: String) {
        if !self.entries.contains_key(&user_id) {
            self.order.push_back(user_id.clone());
            while self.order.len() > USER_ASSET_CACHE_CAPACITY {
                if let Some(oldest) = self.order.pop_front() {
                    self.entries.remove(&oldest);
                }
            }
        }
        self.entries.insert(user_id, value);
    }

    fn get(&self, user_id: &str) -> Option<&str> {
        self.entries.get(user_id).map(String::as_str)
    }

    fn hydrate_from_store(&mut self, store: &serde_json::Value) {
        self.clear();
        let Some(users) = store.get("users").and_then(|u| u.as_object()) else {
            return;
        };
        for (uid, val) in users {
            if let Some(raw) = val.as_str().map(str::trim).filter(|s| !s.is_empty()) {
                self.insert(uid.clone(), raw.to_owned());
            }
        }
    }

    fn clear(&mut self) {
        self.entries.clear();
        self.order.clear();
    }
}

/// Returns all 18 native plugins in the `network_urls` batch.
pub fn plugins() -> Vec<Box<dyn NativePlugin>> {
    vec![
        Box::new(AlwaysTrustPlugin),
        Box::new(BetterYouTubeEmbedsPlugin),
        Box::new(ClearUrlsPlugin),
        Box::new(DearrowPlugin),
        Box::new(DecorPlugin::new()),
        Box::new(DirectFileDownloadPlugin),
        Box::new(FixImagesQualityPlugin),
        Box::new(FixSpotifyEmbedsPlugin),
        Box::new(GifProviderSwitcherPlugin),
        Box::new(ImageLinkPlugin),
        Box::new(OnekoPlugin),
        Box::new(OpenInAppPlugin),
        Box::new(ReplaceGoogleSearchPlugin),
        Box::new(ReverseImageSearchPlugin),
        Box::new(ReviewDbPlugin),
        Box::new(ShikiCodeblocksPlugin),
        Box::new(TranslatePlugin),
        Box::new(UsrbgPlugin::new()),
    ]
}

// ---------------------------------------------------------------------------
// Shared Pure-Rust URL & JSON Helpers
// ---------------------------------------------------------------------------

struct UrlParts<'a> {
    scheme: &'a str,
    authority: &'a str,
    host_lower: String,
    path: &'a str,
    query: Option<&'a str>,
    fragment: Option<&'a str>,
}

fn parse_http_url(url: &str) -> Option<UrlParts<'_>> {
    if url.is_empty()
        || url.chars().any(|c| {
            c.is_whitespace() || c.is_control() || matches!(c, '\\' | '"' | '\'')
        })
    {
        return None;
    }
    let scheme_end = url.find("://")?;
    let scheme = &url[..scheme_end];
    if !scheme.eq_ignore_ascii_case("http") && !scheme.eq_ignore_ascii_case("https") {
        return None;
    }
    let rest = &url[scheme_end + 3..];
    let (before_frag, fragment) = match rest.find('#') {
        Some(idx) => (&rest[..idx], Some(&rest[idx + 1..])),
        None => (rest, None),
    };
    let (before_query, query) = match before_frag.find('?') {
        Some(idx) => (&before_frag[..idx], Some(&before_frag[idx + 1..])),
        None => (before_frag, None),
    };
    let (authority, path) = match before_query.find('/') {
        Some(idx) => (&before_query[..idx], &before_query[idx..]),
        None => (before_query, ""),
    };
    // Reject empty authority and `@` userinfo authority confusion tricks.
    if authority.is_empty() || authority.contains('@') {
        return None;
    }
    let host = if authority.starts_with('[') {
        let end = authority.find(']')?;
        let trailing = &authority[end + 1..];
        if !trailing.is_empty() {
            let port = trailing.strip_prefix(':')?;
            if port.is_empty() || !port.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
        }
        &authority[..=end]
    } else if let Some((h, port)) = authority.split_once(':') {
        if port.is_empty() || !port.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        h
    } else {
        authority
    };
    if host.is_empty()
        || !host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'[' | b']' | b':'))
    {
        return None;
    }
    Some(UrlParts {
        scheme,
        authority,
        host_lower: host.to_ascii_lowercase(),
        path,
        query,
        fragment,
    })
}

fn rebuild_url(
    scheme: &str,
    authority: &str,
    path: &str,
    query: Option<&str>,
    fragment: Option<&str>,
) -> String {
    let mut out = String::with_capacity(
        scheme.len()
            + 3
            + authority.len()
            + path.len()
            + query.map_or(0, |q| q.len() + 1)
            + fragment.map_or(0, |f| f.len() + 1),
    );
    out.push_str(scheme);
    out.push_str("://");
    out.push_str(authority);
    out.push_str(path);
    if let Some(q) = query {
        if !q.is_empty() {
            out.push('?');
            out.push_str(q);
        }
    }
    if let Some(f) = fragment {
        out.push('#');
        out.push_str(f);
    }
    out
}

fn host_matches(host_lower: &str, domain: &str) -> bool {
    host_lower == domain
        || (host_lower.len() > domain.len()
            && host_lower.ends_with(domain)
            && host_lower.as_bytes()[host_lower.len() - domain.len() - 1] == b'.')
}

fn get_query_param<'a>(query: &'a str, target_key: &str) -> Option<&'a str> {
    for pair in query.split('&') {
        if pair.is_empty() {
            continue;
        }
        let mut parts = pair.splitn(2, '=');
        let key = parts.next().unwrap_or("");
        if key.eq_ignore_ascii_case(target_key) {
            return Some(parts.next().unwrap_or(""));
        }
    }
    None
}

fn percent_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len() + 16);
    for &b in input.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            const HEX: &[u8; 16] = b"0123456789ABCDEF";
            out.push('%');
            out.push(HEX[(b >> 4) as usize] as char);
            out.push(HEX[(b & 0x0f) as usize] as char);
        }
    }
    out
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn percent_decode(input: &str, plus_as_space: bool) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2])) {
                out.push((hi << 4) | lo);
                i += 3;
                continue;
            }
        }
        if plus_as_space && bytes[i] == b'+' {
            out.push(b' ');
        } else {
            out.push(bytes[i]);
        }
        i += 1;
    }
    String::from_utf8(out)
        .unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned())
}

fn is_valid_id_token(s: &str) -> bool {
    !s.is_empty()
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

fn is_snowflake(s: &str) -> bool {
    (17..=20).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_digit())
}

fn is_image_path(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    lower.ends_with(".png")
        || lower.ends_with(".jpg")
        || lower.ends_with(".jpeg")
        || lower.ends_with(".webp")
        || lower.ends_with(".gif")
        || lower.ends_with(".avif")
        || lower.ends_with(".bmp")
        || lower.ends_with(".jfif")
}

fn mutate_json_string_field<F>(obj: &mut serde_json::Map<String, serde_json::Value>, key: &str, mut f: F) -> bool
where
    F: FnMut(&str) -> Option<String>,
{
    let Some(cur) = obj.get(key).and_then(|v| v.as_str()) else {
        return false;
    };
    let Some(next) = f(cur) else {
        return false;
    };
    if next == cur {
        return false;
    }
    obj.insert(key.to_owned(), serde_json::Value::String(next));
    true
}

fn mutate_embed_urls<F>(msg: &mut serde_json::Value, mut rewrite: F) -> bool
where
    F: FnMut(&str) -> Option<String>,
{
    let Some(embeds) = msg.get_mut("embeds").and_then(|v| v.as_array_mut()) else {
        return false;
    };
    let mut changed = false;
    for embed in embeds {
        let Some(obj) = embed.as_object_mut() else {
            continue;
        };
        if mutate_json_string_field(obj, "url", &mut rewrite) {
            changed = true;
        }
    }
    changed
}

fn parse_youtube_timestamp_seconds(raw: &str) -> Option<u64> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Ok(secs) = trimmed.parse::<u64>() {
        return Some(secs);
    }
    let mut total: u64 = 0;
    let mut num: u64 = 0;
    let mut saw_unit = false;
    for ch in trimmed.chars() {
        if let Some(d) = ch.to_digit(10) {
            num = num.saturating_mul(10).saturating_add(u64::from(d));
        } else {
            match ch.to_ascii_lowercase() {
                'h' => {
                    total = total.saturating_add(num.saturating_mul(3600));
                    num = 0;
                    saw_unit = true;
                }
                'm' => {
                    total = total.saturating_add(num.saturating_mul(60));
                    num = 0;
                    saw_unit = true;
                }
                's' => {
                    total = total.saturating_add(num);
                    num = 0;
                    saw_unit = true;
                }
                _ => return None,
            }
        }
    }
    if saw_unit {
        total = total.saturating_add(num);
        Some(total)
    } else {
        None
    }
}

struct YouTubeRef {
    video_id: String,
    start_seconds: Option<u64>,
    list: Option<String>,
    is_embed_path: bool,
}

fn extract_youtube_ref(url: &str) -> Option<YouTubeRef> {
    let parts = parse_http_url(url)?;
    let host = parts.host_lower.as_str();
    let is_youtu_be = host_matches(host, "youtu.be");
    let is_yt = host_matches(host, "youtube.com") || host_matches(host, "youtube-nocookie.com");
    if !is_youtu_be && !is_yt {
        return None;
    }

    let mut is_embed_path = false;
    let video_id = if is_youtu_be {
        let seg = parts.path.trim_start_matches('/').split('/').next().unwrap_or("");
        if is_valid_id_token(seg) {
            seg.to_owned()
        } else {
            return None;
        }
    } else {
        let trimmed = parts.path.trim_start_matches('/');
        let mut segs = trimmed.split('/');
        match segs.next().unwrap_or("") {
            "watch" => {
                let q = parts.query?;
                let v = get_query_param(q, "v")?;
                if is_valid_id_token(v) {
                    v.to_owned()
                } else {
                    return None;
                }
            }
            "embed" => {
                is_embed_path = true;
                let id = segs.next().unwrap_or("");
                if is_valid_id_token(id) {
                    id.to_owned()
                } else {
                    return None;
                }
            }
            "shorts" | "live" | "v" => {
                let id = segs.next().unwrap_or("");
                if is_valid_id_token(id) {
                    id.to_owned()
                } else {
                    return None;
                }
            }
            _ => return None,
        }
    };

    let start_seconds = parts.query.and_then(|q| {
        get_query_param(q, "start")
            .or_else(|| get_query_param(q, "t"))
            .and_then(parse_youtube_timestamp_seconds)
    });
    let list = parts
        .query
        .and_then(|q| get_query_param(q, "list"))
        .filter(|v| is_valid_id_token(v))
        .map(str::to_owned);

    Some(YouTubeRef {
        video_id,
        start_seconds,
        list,
        is_embed_path,
    })
}

fn is_discord_cdn_host(host_lower: &str) -> bool {
    matches!(
        host_lower,
        "cdn.discordapp.com" | "media.discordapp.net" | "cdn.discord.com" | "media.discord.com"
    )
}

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
    requires_restart: true,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps(
        HookCaps::INCOMING_MESSAGE.0 | HookCaps::DYNAMIC_THEME.0 | HookCaps::LOCAL_STORE.0,
    ),
    settings: ALWAYS_TRUST_SETTINGS,
};

struct AlwaysTrustPlugin;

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
    requires_restart: true,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps(
        HookCaps::OUTGOING_MESSAGE.0 | HookCaps::EDIT_MESSAGE.0 | HookCaps::INCOMING_MESSAGE.0,
    ),
    settings: BETTER_YT_EMBEDS_SETTINGS,
};

struct BetterYouTubeEmbedsPlugin;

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

// ---------------------------------------------------------------------------
// 3. ClearURLs
// ---------------------------------------------------------------------------

static CLEAR_URLS_SPEC: PluginSpec = PluginSpec {
    id: "clearURLs",
    name: "ClearURLs",
    description: "Automatically removes tracking elements from URLs you send",
    authors: &["aerosstube"],
    tags: &["Privacy", "Utility"],
    required: false,
    hidden: false,
    requires_restart: false,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps(
        HookCaps::OUTGOING_MESSAGE.0 | HookCaps::EDIT_MESSAGE.0 | HookCaps::INCOMING_MESSAGE.0,
    ),
    settings: &[],
};

struct ClearUrlsPlugin;

impl ClearUrlsPlugin {
    fn is_global_tracking_param(key_lower: &str) -> bool {
        if key_lower.starts_with("utm_")
            || key_lower.starts_with("ga_")
            || key_lower.starts_with("hsa_")
            || key_lower.starts_with("pk_")
            || key_lower.starts_with("mtm_")
            || key_lower.starts_with("matomo_")
            || key_lower.starts_with("itm_")
            || key_lower.starts_with("wt_")
            || key_lower.starts_with("fb_action_")
            || key_lower.starts_with("pf_rd_")
            || key_lower.starts_with("pd_rd_")
            || key_lower.starts_with("mc_")
            || key_lower.starts_with("_hs")
        {
            return true;
        }
        matches!(
            key_lower,
            "fbclid"
                | "fb_ref"
                | "fb_source"
                | "gclid"
                | "gclsrc"
                | "dclid"
                | "gbraid"
                | "wbraid"
                | "yclid"
                | "ysclid"
                | "ymclid"
                | "msclkid"
                | "twclid"
                | "ttclid"
                | "li_fat_id"
                | "sclid"
                | "sccid"
                | "si"
                | "igshid"
                | "igsh"
                | "ref_src"
                | "ref_url"
                | "ref_campaign"
                | "ref_source"
                | "ref_medium"
                | "pp"
                | "spm"
                | "_ga"
                | "_gl"
                | "_gac"
                | "_ke"
                | "_kx"
                | "wickedid"
                | "oly_enc_id"
                | "oly_anon_id"
                | "vero_id"
                | "vero_conv"
                | "mkt_tok"
                | "nr_email_referer"
                | "ncid"
                | "sr_share"
                | "share_id"
                | "share_source"
                | "share_medium"
                | "share_url"
                | "scid"
                | "hsctatracking"
                | "icid"
                | "trk"
                | "trkemail"
                | "trkinfo"
                | "trackingid"
                | "midtoken"
                | "lipi"
                | "licu"
                | "zanpid"
                | "epik"
                | "rb_clickid"
                | "s_kwcid"
                | "ef_id"
                | "irclickid"
                | "irgwc"
                | "guccounter"
                | "guce_referrer"
                | "guce_referrer_sig"
                | "ocid"
                | "cvid"
                | "mibextid"
                | "rdid"
        )
    }

    fn is_host_tracking_param(host_lower: &str, key_lower: &str) -> bool {
        if host_matches(host_lower, "twitter.com")
            || host_matches(host_lower, "x.com")
            || host_matches(host_lower, "fxtwitter.com")
            || host_matches(host_lower, "vxtwitter.com")
            || host_matches(host_lower, "fixupx.com")
            || host_matches(host_lower, "fixvx.com")
        {
            return matches!(key_lower, "s" | "t" | "src" | "cxt" | "cn" | "reflog");
        }

        if host_matches(host_lower, "youtube.com")
            || host_matches(host_lower, "youtu.be")
            || host_matches(host_lower, "youtube-nocookie.com")
        {
            return matches!(
                key_lower,
                "feature"
                    | "ab_channel"
                    | "kw"
                    | "app"
                    | "cbrd"
                    | "ucbcb"
                    | "embeds_referring_euri"
                    | "source_ve_path"
            );
        }

        if is_amazon_host(host_lower) {
            return matches!(
                key_lower,
                "ref"
                    | "ref_"
                    | "qid"
                    | "sr"
                    | "keywords"
                    | "dib"
                    | "dib_tag"
                    | "dchild"
                    | "crid"
                    | "sprefix"
                    | "psc"
                    | "tag"
                    | "linkcode"
                    | "linkid"
                    | "camp"
                    | "creative"
                    | "creativeasin"
                    | "ascsubtag"
                    | "smid"
                    | "content-id"
                    | "rnid"
                    | "_encoding"
                    | "ie"
            );
        }

        if host_matches(host_lower, "spotify.com") {
            return matches!(key_lower, "nd" | "pt" | "context" | "dl_branch" | "pi");
        }

        if host_matches(host_lower, "tiktok.com") {
            return matches!(
                key_lower,
                "_t" | "_r"
                    | "is_from_webapp"
                    | "sender_device"
                    | "sender_web_id"
                    | "is_copy_url"
                    | "u_code"
                    | "preview_pb"
                    | "timestamp"
                    | "user_id"
                    | "sec_user_id"
                    | "tt_from"
                    | "checksum"
                    | "share_app_id"
                    | "share_item_id"
                    | "share_link_id"
            );
        }

        if host_matches(host_lower, "reddit.com") || host_matches(host_lower, "redd.it") {
            return matches!(key_lower, "rdt" | "ref" | "correlation_id");
        }

        if host_matches(host_lower, "instagram.com")
            || host_matches(host_lower, "facebook.com")
            || host_matches(host_lower, "fb.com")
            || host_matches(host_lower, "threads.net")
        {
            return matches!(
                key_lower,
                "ref" | "refid" | "fref" | "__cft__" | "__tn__" | "xmt"
            );
        }

        if host_matches(host_lower, "steampowered.com")
            || host_matches(host_lower, "steamcommunity.com")
        {
            return matches!(key_lower, "snr" | "curator_clanid");
        }

        if host_lower.contains("aliexpress.") {
            return matches!(
                key_lower,
                "algo_pvid"
                    | "algo_exp_id"
                    | "pdp_npi"
                    | "pdp_ext_f"
                    | "curpageloguid"
                    | "utparam-url"
                    | "aff_fcid"
                    | "aff_fsk"
                    | "aff_platform"
                    | "aff_trace_key"
                    | "terminal_id"
            );
        }

        if host_lower.contains("ebay.") {
            return matches!(
                key_lower,
                "amdata"
                    | "mkcid"
                    | "mkrid"
                    | "campid"
                    | "toolid"
                    | "customid"
                    | "_trkparms"
                    | "_trksid"
                    | "itmmeta"
                    | "itmprp"
            );
        }

        if is_google_host(host_lower) {
            return matches!(
                key_lower,
                "ved"
                    | "ei"
                    | "oq"
                    | "aqs"
                    | "gs_lcp"
                    | "gs_lcrp"
                    | "sclient"
                    | "sourceid"
                    | "uact"
                    | "sca_esv"
                    | "bih"
                    | "biw"
                    | "rlz"
                    | "iflsig"
                    | "sxsrf"
            );
        }

        if host_matches(host_lower, "bilibili.com") || host_matches(host_lower, "b23.tv") {
            return matches!(
                key_lower,
                "spm_id_from"
                    | "from_source"
                    | "vd_source"
                    | "share_plat"
                    | "share_session_id"
                    | "share_tag"
                    | "share_times"
                    | "bbid"
            );
        }

        false
    }

    fn clean_url(url: &str) -> Option<String> {
        let parts = parse_http_url(url)?;
        let host = parts.host_lower.clone();

        // Strip only the Amazon `/ref=...` tracking path segment while preserving subsequent segments.
        let mut working = url.to_owned();
        let mut path_changed = false;
        if is_amazon_host(&host) {
            if let Some(ref_pos) = parts.path.find("/ref=") {
                let after_ref = &parts.path[ref_pos + 1..];
                let rest = match after_ref.find('/') {
                    Some(next_slash) => &after_ref[next_slash..],
                    None => "",
                };
                let clean_path = format!("{}{}", &parts.path[..ref_pos], rest);
                working = rebuild_url(
                    parts.scheme,
                    parts.authority,
                    &clean_path,
                    parts.query,
                    parts.fragment,
                );
                path_changed = true;
            }
        }

        let query_cleaned = filter_url_query_params(&working, |key| {
            let key_lower = key.to_ascii_lowercase();
            Self::is_global_tracking_param(&key_lower)
                || Self::is_host_tracking_param(&host, &key_lower)
        });

        match query_cleaned {
            Some(cleaned) => Some(cleaned),
            None if path_changed => Some(working),
            None => None,
        }
    }
}

fn is_amazon_host(host_lower: &str) -> bool {
    if matches!(
        host_lower,
        "amzn.to" | "amzn.eu" | "www.amzn.to" | "www.amzn.eu"
    ) {
        return true;
    }
    let stripped = host_lower
        .strip_prefix("www.")
        .or_else(|| host_lower.strip_prefix("smile."))
        .or_else(|| host_lower.strip_prefix("m."))
        .unwrap_or(host_lower);
    let Some(tld) = stripped.strip_prefix("amazon.") else {
        return false;
    };
    matches!(
        tld,
        "com"
            | "co.uk"
            | "co.jp"
            | "co.za"
            | "de"
            | "fr"
            | "it"
            | "es"
            | "ca"
            | "nl"
            | "se"
            | "pl"
            | "sg"
            | "ae"
            | "sa"
            | "eg"
            | "in"
            | "cn"
            | "ie"
            | "com.au"
            | "com.br"
            | "com.mx"
            | "com.tr"
            | "com.be"
    )
}

fn is_google_host(host_lower: &str) -> bool {
    let stripped = host_lower.strip_prefix("www.").unwrap_or(host_lower);
    let Some(tld) = stripped.strip_prefix("google.") else {
        return false;
    };
    matches!(
        tld,
        "com"
            | "ad"
            | "ae"
            | "al"
            | "am"
            | "as"
            | "at"
            | "az"
            | "ba"
            | "be"
            | "bf"
            | "bg"
            | "bi"
            | "bj"
            | "bs"
            | "bt"
            | "by"
            | "ca"
            | "cat"
            | "cd"
            | "cf"
            | "cg"
            | "ch"
            | "ci"
            | "cl"
            | "cm"
            | "cn"
            | "cv"
            | "cz"
            | "de"
            | "dj"
            | "dk"
            | "dm"
            | "dz"
            | "ee"
            | "es"
            | "fi"
            | "fm"
            | "fr"
            | "ga"
            | "ge"
            | "gg"
            | "gl"
            | "gm"
            | "gr"
            | "gy"
            | "hn"
            | "hr"
            | "ht"
            | "hu"
            | "ie"
            | "im"
            | "iq"
            | "is"
            | "it"
            | "je"
            | "jo"
            | "kg"
            | "ki"
            | "kz"
            | "la"
            | "li"
            | "lk"
            | "lt"
            | "lu"
            | "lv"
            | "md"
            | "me"
            | "mg"
            | "mk"
            | "ml"
            | "mn"
            | "mu"
            | "mv"
            | "mw"
            | "ne"
            | "nl"
            | "no"
            | "nr"
            | "nu"
            | "pl"
            | "pn"
            | "ps"
            | "pt"
            | "ro"
            | "rs"
            | "ru"
            | "rw"
            | "sc"
            | "se"
            | "sh"
            | "si"
            | "sk"
            | "sm"
            | "sn"
            | "so"
            | "sr"
            | "st"
            | "td"
            | "tg"
            | "tl"
            | "tm"
            | "tn"
            | "to"
            | "tt"
            | "vg"
            | "vu"
            | "ws"
            | "co.uk"
            | "co.jp"
            | "co.kr"
            | "co.in"
            | "co.id"
            | "co.il"
            | "co.nz"
            | "co.za"
            | "co.th"
            | "co.ve"
            | "co.ke"
            | "co.ma"
            | "co.cr"
            | "co.ao"
            | "co.bw"
            | "co.ck"
            | "co.ls"
            | "co.mz"
            | "co.tz"
            | "co.ug"
            | "co.uz"
            | "co.vi"
            | "co.zm"
            | "co.zw"
            | "com.au"
            | "com.br"
            | "com.mx"
            | "com.ar"
            | "com.tr"
            | "com.tw"
            | "com.hk"
            | "com.sg"
            | "com.ph"
            | "com.my"
            | "com.vn"
            | "com.ua"
            | "com.co"
            | "com.pe"
            | "com.eg"
            | "com.sa"
            | "com.pk"
            | "com.bd"
            | "com.ng"
            | "com.ec"
            | "com.do"
            | "com.gt"
            | "com.uy"
            | "com.py"
            | "com.bo"
            | "com.sv"
            | "com.ni"
            | "com.pa"
            | "com.pr"
            | "com.jm"
            | "com.gh"
            | "com.kh"
            | "com.kw"
            | "com.lb"
            | "com.ly"
            | "com.mm"
            | "com.mt"
            | "com.na"
            | "com.np"
            | "com.om"
            | "com.qa"
            | "com.sb"
            | "com.sl"
            | "com.tj"
            | "com.vc"
            | "com.af"
            | "com.ag"
            | "com.ai"
            | "com.bh"
            | "com.bn"
            | "com.bz"
            | "com.cu"
            | "com.cy"
            | "com.et"
            | "com.fj"
            | "com.gi"
            | "com.pg"
    )
}

impl NativePlugin for ClearUrlsPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &CLEAR_URLS_SPEC
    }

    fn on_outgoing_message(&self, msg: &mut serde_json::Value, _ctx: &PluginContext<'_>) -> bool {
        mutate_json_content(msg, |text| rewrite_urls_in_text(text, Self::clean_url))
    }

    fn on_edit_message(&self, content: &mut String, _ctx: &PluginContext<'_>) -> bool {
        if let Some(updated) = rewrite_urls_in_text(content, Self::clean_url) {
            *content = updated;
            true
        } else {
            false
        }
    }

    fn on_incoming_message(&self, msg: &mut serde_json::Value, _ctx: &PluginContext<'_>) -> bool {
        let c1 = mutate_json_content(msg, |text| rewrite_urls_in_text(text, Self::clean_url));
        let c2 = mutate_embed_urls(msg, Self::clean_url);
        c1 || c2
    }
}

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
    requires_restart: true,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps(HookCaps::INCOMING_MESSAGE.0 | HookCaps::DYNAMIC_THEME.0),
    settings: DEARROW_SETTINGS,
};

struct DearrowPlugin;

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
    requires_restart: true,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps(
        HookCaps::INCOMING_MESSAGE.0 | HookCaps::DYNAMIC_THEME.0 | HookCaps::LOCAL_STORE.0,
    ),
    settings: DECOR_SETTINGS,
};

struct DecorPlugin {
    user_decorations: Mutex<BoundedUserMap>,
    observed_decorations: Mutex<BoundedUserMap>,
}

impl DecorPlugin {
    fn new() -> Self {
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
    fn decoration_url_for_user(&self, user_id: &str) -> Option<String> {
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
    fn hydrate_users(&self, store: &serde_json::Value) {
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
    requires_restart: true,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps::INCOMING_MESSAGE,
    settings: &[],
};

struct DirectFileDownloadPlugin;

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
    requires_restart: true,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps::INCOMING_MESSAGE,
    settings: FIX_IMAGES_QUALITY_SETTINGS,
};

struct FixImagesQualityPlugin;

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

struct FixSpotifyEmbedsPlugin;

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
    requires_restart: true,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps(
        HookCaps::OUTGOING_MESSAGE.0 | HookCaps::INCOMING_MESSAGE.0 | HookCaps::DYNAMIC_THEME.0,
    ),
    settings: GIF_PROVIDER_SETTINGS,
};

struct GifProviderSwitcherPlugin;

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
    requires_restart: true,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps(HookCaps::INCOMING_MESSAGE.0 | HookCaps::DYNAMIC_THEME.0),
    settings: &[],
};

struct ImageLinkPlugin;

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

struct OnekoPlugin;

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

// ---------------------------------------------------------------------------
// 12. OpenInApp
// ---------------------------------------------------------------------------

static OPEN_IN_APP_SETTINGS: &[SettingDef] = &[
    SettingDef {
        key: "spotify",
        label: "Spotify",
        description: "Open Spotify links in the Spotify app",
        kind: SettingKind::Bool { default: true },
        requires_restart: false,
    },
    SettingDef {
        key: "steam",
        label: "Steam",
        description: "Open Steam links in the Steam app",
        kind: SettingKind::Bool { default: true },
        requires_restart: false,
    },
    SettingDef {
        key: "epic",
        label: "Epic",
        description: "Open Epic Games links in the Epic Games Launcher",
        kind: SettingKind::Bool { default: true },
        requires_restart: false,
    },
    SettingDef {
        key: "tidal",
        label: "Tidal",
        description: "Open Tidal links in the Tidal app",
        kind: SettingKind::Bool { default: true },
        requires_restart: false,
    },
    SettingDef {
        key: "itunes",
        label: "iTunes",
        description: "Open Apple Music links in the iTunes app",
        kind: SettingKind::Bool { default: true },
        requires_restart: false,
    },
];

static OPEN_IN_APP_SPEC: PluginSpec = PluginSpec {
    id: "openInApp",
    name: "OpenInApp",
    description: "Open links in their respective apps instead of your browser",
    authors: &["aerosstube"],
    tags: &["Utility"],
    required: false,
    hidden: false,
    requires_restart: true,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps::NONE,
    settings: OPEN_IN_APP_SETTINGS,
};

struct OpenInAppPlugin;

impl OpenInAppPlugin {
    fn map_to_native_uri(
        url: &str,
        spotify: bool,
        steam: bool,
        epic: bool,
        tidal: bool,
        itunes: bool,
    ) -> Option<String> {
        let parts = parse_http_url(url)?;
        let host = parts.host_lower.as_str();

        if spotify && matches!(host, "open.spotify.com" | "play.spotify.com") {
            let mut segs: Vec<&str> = parts
                .path
                .trim_start_matches('/')
                .split('/')
                .filter(|s| !s.is_empty())
                .collect();
            if segs.first().is_some_and(|s| s.starts_with("intl-")) {
                segs.remove(0);
            }
            if segs.first().copied() == Some("embed") {
                segs.remove(0);
            }
            if segs.len() >= 2
                && matches!(
                    segs[0],
                    "track" | "album" | "playlist" | "artist" | "episode" | "show" | "user"
                )
                && is_valid_id_token(segs[1])
            {
                return Some(format!("spotify:{}:{}", segs[0], segs[1]));
            }
        }

        if steam
            && (host == "store.steampowered.com"
                || host == "steamcommunity.com"
                || host == "help.steampowered.com")
        {
            return Some(format!("steam://openurl/{url}"));
        }

        if epic && host == "store.epicgames.com" {
            let mut segs: Vec<&str> = parts
                .path
                .trim_start_matches('/')
                .split('/')
                .filter(|s| !s.is_empty())
                .collect();
            // Skip locale segment such as `en-US`
            if segs.first().is_some_and(|s| {
                (s.len() == 2 && s.bytes().all(|b| b.is_ascii_alphabetic()))
                    || (s.len() == 5
                        && s.as_bytes()[2] == b'-'
                        && s.as_bytes()[0..2].iter().all(u8::is_ascii_alphabetic)
                        && s.as_bytes()[3..5].iter().all(u8::is_ascii_alphabetic))
            }) {
                segs.remove(0);
            }
            if !segs.is_empty()
                && segs
                    .iter()
                    .all(|s| *s != "." && *s != ".." && is_valid_id_token(s))
            {
                return Some(format!(
                    "com.epicgames.launcher://store/{}",
                    segs.join("/")
                ));
            }
        }

        if tidal && (host == "tidal.com" || host == "listen.tidal.com") {
            let mut segs: Vec<&str> = parts
                .path
                .trim_start_matches('/')
                .split('/')
                .filter(|s| !s.is_empty())
                .collect();
            if segs.first().copied() == Some("browse") {
                segs.remove(0);
            }
            if segs.len() >= 2
                && matches!(
                    segs[0],
                    "track" | "album" | "playlist" | "artist" | "video" | "mix"
                )
                && is_valid_id_token(segs[1])
            {
                return Some(format!("tidal://{}/{}", segs[0], segs[1]));
            }
        }

        if itunes
            && matches!(
                host,
                "music.apple.com" | "itunes.apple.com" | "geo.music.apple.com"
            )
        {
            let rest = url
                .strip_prefix("https://")
                .or_else(|| url.strip_prefix("http://"))?;
            return Some(format!("itmss://{rest}"));
        }

        None
    }
}

/// Maps a supported HTTP(S) link to its native desktop app URI scheme according to
/// the active `OpenInApp` plugin settings (used at link-open time without mutating messages).
#[allow(dead_code)]
pub fn map_url_to_native_app_uri(url: &str, ctx: &PluginContext<'_>) -> Option<String> {
    let spotify = ctx.bool("spotify");
    let steam = ctx.bool("steam");
    let epic = ctx.bool("epic");
    let tidal = ctx.bool("tidal");
    let itunes = ctx.bool("itunes");
    if !(spotify || steam || epic || tidal || itunes) {
        return None;
    }
    OpenInAppPlugin::map_to_native_uri(url, spotify, steam, epic, tidal, itunes)
}

impl NativePlugin for OpenInAppPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &OPEN_IN_APP_SPEC
    }

    fn on_incoming_message(&self, _msg: &mut serde_json::Value, _ctx: &PluginContext<'_>) -> bool {
        // Never rewrite incoming message content or embed URLs to non-HTTP schemes
        // (breaks Discord link embeds). Native app URIs are resolved on click via
        // `map_url_to_native_app_uri`.
        false
    }
}

// ---------------------------------------------------------------------------
// 13. ReplaceGoogleSearch
// ---------------------------------------------------------------------------

static REPLACE_GOOGLE_ENGINE_CHOICES: &[SelectChoice] = &[
    SelectChoice {
        label: "Off",
        value: "off",
    },
    SelectChoice {
        label: "Custom Engine",
        value: "custom",
    },
    SelectChoice {
        label: "Google",
        value: "Google",
    },
    SelectChoice {
        label: "DuckDuckGo",
        value: "DuckDuckGo",
    },
    SelectChoice {
        label: "Brave",
        value: "Brave",
    },
    SelectChoice {
        label: "Bing",
        value: "Bing",
    },
    SelectChoice {
        label: "Yahoo",
        value: "Yahoo",
    },
    SelectChoice {
        label: "Yandex",
        value: "Yandex",
    },
    SelectChoice {
        label: "GitHub",
        value: "GitHub",
    },
    SelectChoice {
        label: "Reddit",
        value: "Reddit",
    },
    SelectChoice {
        label: "Wikipedia",
        value: "Wikipedia",
    },
    SelectChoice {
        label: "Startpage",
        value: "Startpage",
    },
    SelectChoice {
        label: "Kagi",
        value: "Kagi",
    },
];

static REPLACE_GOOGLE_SETTINGS: &[SettingDef] = &[
    SettingDef {
        key: "customEngineName",
        label: "Custom Engine Name",
        description: "Name of the custom search engine",
        kind: SettingKind::String {
            default: "",
            placeholder: "Custom Engine Name",
        },
        requires_restart: false,
    },
    SettingDef {
        key: "customEngineURL",
        label: "Custom Engine URL",
        description: "The URL of your Engine",
        kind: SettingKind::String {
            default: "",
            placeholder: "https://example.com/search?q=",
        },
        requires_restart: false,
    },
    SettingDef {
        key: "replacementEngine",
        label: "Replacement Engine",
        description: "Replace with a specific search engine instead of adding a menu",
        kind: SettingKind::Select {
            default: "off",
            options: REPLACE_GOOGLE_ENGINE_CHOICES,
        },
        requires_restart: false,
    },
];

static REPLACE_GOOGLE_SEARCH_SPEC: PluginSpec = PluginSpec {
    id: "replaceGoogleSearch",
    name: "ReplaceGoogleSearch",
    description: "Replaces the Google search with different Engine(s)",
    authors: &["aerosstube"],
    tags: &["Utility", "Customisation"],
    required: false,
    hidden: false,
    requires_restart: false,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps(
        HookCaps::OUTGOING_MESSAGE.0 | HookCaps::EDIT_MESSAGE.0 | HookCaps::INCOMING_MESSAGE.0,
    ),
    settings: REPLACE_GOOGLE_SETTINGS,
};

struct ReplaceGoogleSearchPlugin;

impl ReplaceGoogleSearchPlugin {
    fn engine_template<'a>(engine: &str, custom_url: &'a str) -> Option<&'a str> {
        match engine {
            "off" | "" => None,
            "custom" => {
                let trimmed = custom_url.trim();
                let probe = trimmed.replace("{query}", "q").replace("%s", "q");
                if (trimmed.starts_with("https://") || trimmed.starts_with("http://"))
                    && parse_http_url(&probe).is_some()
                {
                    Some(trimmed)
                } else {
                    None
                }
            }
            "Google" => Some("https://www.google.com/search?q="),
            "DuckDuckGo" => Some("https://duckduckgo.com/?q="),
            "Brave" => Some("https://search.brave.com/search?q="),
            "Bing" => Some("https://www.bing.com/search?q="),
            "Yahoo" => Some("https://search.yahoo.com/search?p="),
            "Yandex" => Some("https://yandex.com/search/?text="),
            "GitHub" => Some("https://github.com/search?q="),
            "Reddit" => Some("https://www.reddit.com/search/?q="),
            "Wikipedia" => Some("https://en.wikipedia.org/w/index.php?search="),
            "Startpage" => Some("https://www.startpage.com/sp/search?query="),
            "Kagi" => Some("https://kagi.com/search?q="),
            _ => None,
        }
    }

    fn effective_engine<'a>(ctx: &'a PluginContext<'_>) -> &'a str {
        let primary = ctx.str("replacementEngine");
        if primary != "off" && !primary.is_empty() {
            return primary;
        }
        ctx.config
            .plugin_setting_str(REPLACE_GOOGLE_SEARCH_SPEC.id, "engine", "off")
    }

    fn rewrite_google_search_url(url: &str, engine: &str, custom_url: &str) -> Option<String> {
        let template = Self::engine_template(engine, custom_url)?;
        let parts = parse_http_url(url)?;
        if !is_google_host(&parts.host_lower) || parts.path != "/search" {
            return None;
        }
        let q = get_query_param(parts.query?, "q")?;
        if q.is_empty() {
            return None;
        }
        let encoded_q = percent_encode(&percent_decode(q, true));
        let rebuilt = if template.contains("{query}") {
            template.replace("{query}", &encoded_q)
        } else if template.contains("%s") {
            template.replace("%s", &encoded_q)
        } else {
            format!("{template}{encoded_q}")
        };
        if rebuilt != url {
            Some(rebuilt)
        } else {
            None
        }
    }
}

impl NativePlugin for ReplaceGoogleSearchPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &REPLACE_GOOGLE_SEARCH_SPEC
    }

    fn on_outgoing_message(&self, msg: &mut serde_json::Value, ctx: &PluginContext<'_>) -> bool {
        let engine = Self::effective_engine(ctx);
        let custom_url = ctx.str("customEngineURL");
        mutate_json_content(msg, |text| {
            rewrite_urls_in_text(text, |url| {
                Self::rewrite_google_search_url(url, engine, custom_url)
            })
        })
    }

    fn on_edit_message(&self, content: &mut String, ctx: &PluginContext<'_>) -> bool {
        let engine = Self::effective_engine(ctx);
        let custom_url = ctx.str("customEngineURL");
        if let Some(updated) = rewrite_urls_in_text(content, |url| {
            Self::rewrite_google_search_url(url, engine, custom_url)
        }) {
            *content = updated;
            true
        } else {
            false
        }
    }

    fn on_incoming_message(&self, msg: &mut serde_json::Value, ctx: &PluginContext<'_>) -> bool {
        let engine = Self::effective_engine(ctx);
        let custom_url = ctx.str("customEngineURL");
        let c1 = mutate_json_content(msg, |text| {
            rewrite_urls_in_text(text, |url| {
                Self::rewrite_google_search_url(url, engine, custom_url)
            })
        });
        let c2 = mutate_embed_urls(msg, |url| {
            Self::rewrite_google_search_url(url, engine, custom_url)
        });
        c1 || c2
    }
}

// ---------------------------------------------------------------------------
// 14. ReverseImageSearch
// ---------------------------------------------------------------------------

static REVERSE_IMAGE_SEARCH_SPEC: PluginSpec = PluginSpec {
    id: "reverseImageSearch",
    name: "ReverseImageSearch",
    description: "Adds ImageSearch to image context menus",
    authors: &["aerosstube"],
    tags: &["Media", "Utility"],
    required: false,
    hidden: false,
    requires_restart: true,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps::OUTGOING_MESSAGE,
    settings: &[],
};

struct ReverseImageSearchPlugin;

impl ReverseImageSearchPlugin {
    fn build_engine_url(engine: &str, image_url: &str) -> Option<String> {
        let _ = parse_http_url(image_url)?;
        let enc = percent_encode(image_url);
        let url = match engine.to_ascii_lowercase().as_str() {
            "google" | "lens" => format!("https://lens.google.com/uploadbyurl?url={enc}"),
            "yandex" => format!("https://yandex.com/images/search?rpt=imageview&url={enc}"),
            "saucenao" => format!("https://saucenao.com/search.php?url={enc}"),
            "iqdb" => format!("https://iqdb.org/?url={enc}"),
            "bing" => format!("https://www.bing.com/images/search?view=detailv2&iss=sbi&q=imgurl:{enc}"),
            "tineye" => format!("https://www.tineye.com/search?url={enc}"),
            "imgops" => {
                let stripped = image_url
                    .strip_prefix("https://")
                    .or_else(|| image_url.strip_prefix("http://"))
                    .unwrap_or(image_url);
                format!("https://imgops.com/{stripped}")
            }
            _ => return None,
        };
        Some(url)
    }

    fn all_engine_urls(image_url: &str) -> Vec<(&'static str, String)> {
        const ENGINES: &[(&str, &str)] = &[
            ("Google Lens", "google"),
            ("Yandex", "yandex"),
            ("SauceNAO", "saucenao"),
            ("IQDB", "iqdb"),
            ("Bing", "bing"),
            ("TinEye", "tineye"),
            ("ImgOps", "imgops"),
        ];
        ENGINES
            .iter()
            .filter_map(|&(label, key)| {
                Self::build_engine_url(key, image_url).map(|u| (label, u))
            })
            .collect()
    }
}

impl NativePlugin for ReverseImageSearchPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &REVERSE_IMAGE_SEARCH_SPEC
    }

    fn on_outgoing_message(&self, msg: &mut serde_json::Value, _ctx: &PluginContext<'_>) -> bool {
        mutate_json_content(msg, |text| {
            let trimmed = text.trim();
            let rest = trimmed
                .strip_prefix("/ris ")
                .or_else(|| trimmed.strip_prefix("/reverseimagesearch "))?;
            let mut tokens = rest.split_whitespace();
            let first = tokens.next()?;
            if let Some(second) = tokens.next() {
                if let Some(single) = Self::build_engine_url(first, second) {
                    return Some(single);
                }
            }
            let links = Self::all_engine_urls(first);
            if links.is_empty() {
                return None;
            }
            let formatted: Vec<String> = links
                .into_iter()
                .map(|(label, url)| format!("{label}: <{url}>"))
                .collect();
            Some(formatted.join("\n"))
        })
    }
}

// ---------------------------------------------------------------------------
// 15. ReviewDB
// ---------------------------------------------------------------------------

static REVIEW_DB_SETTINGS: &[SettingDef] = &[
    SettingDef {
        key: "authorize",
        label: "Authorize",
        description: "",
        kind: SettingKind::String {
            default: "",
            placeholder: "ReviewDB authorization token",
        },
        requires_restart: false,
    },
    SettingDef {
        key: "notifyReviews",
        label: "Notify Reviews",
        description: "Notify about new reviews on startup",
        kind: SettingKind::Bool { default: true },
        requires_restart: false,
    },
    SettingDef {
        key: "showWarning",
        label: "Show Warning",
        description: "Display warning to be respectful at the top of the reviews list",
        kind: SettingKind::Bool { default: true },
        requires_restart: false,
    },
    SettingDef {
        key: "hideTimestamps",
        label: "Hide Timestamps",
        description: "Hide timestamps on reviews",
        kind: SettingKind::Bool { default: false },
        requires_restart: false,
    },
    SettingDef {
        key: "hideBlockedUsers",
        label: "Hide Blocked Users",
        description: "Hide reviews from blocked users",
        kind: SettingKind::Bool { default: true },
        requires_restart: false,
    },
    SettingDef {
        key: "buttons",
        label: "Buttons",
        description: "",
        kind: SettingKind::String {
            default: "",
            placeholder: "ReviewDB profile action",
        },
        requires_restart: false,
    },
];

static REVIEW_DB_SPEC: PluginSpec = PluginSpec {
    id: "reviewDB",
    name: "ReviewDB",
    description: "Review other users (Adds a new settings to profiles)",
    authors: &["aerosstube"],
    tags: &["Friends", "Servers"],
    required: false,
    hidden: false,
    requires_restart: true,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps(
        HookCaps::OUTGOING_MESSAGE.0
            | HookCaps::DYNAMIC_THEME.0
            | HookCaps::LOCAL_STORE.0
            | HookCaps::NOTIFICATIONS.0,
    ),
    settings: REVIEW_DB_SETTINGS,
};

struct ReviewDbPlugin;

impl ReviewDbPlugin {
    fn user_reviews_endpoint(user_id: &str) -> Option<String> {
        if !is_snowflake(user_id) {
            return None;
        }
        Some(format!(
            "https://manti.vendicated.dev/api/reviewdb/users/{user_id}/reviews"
        ))
    }

    fn sync_preferences(&self, ctx: &PluginContext<'_>) {
        let authorized = !ctx.str("authorize").trim().is_empty();
        ctx.save_store(&serde_json::json!({
            "authorized": authorized,
            "notifyReviews": ctx.bool("notifyReviews"),
            "showWarning": ctx.bool("showWarning"),
            "hideTimestamps": ctx.bool("hideTimestamps"),
            "hideBlockedUsers": ctx.bool("hideBlockedUsers"),
            "apiBase": "https://manti.vendicated.dev/api/reviewdb",
        }));
    }
}

impl NativePlugin for ReviewDbPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &REVIEW_DB_SPEC
    }

    fn on_enable(&self, ctx: &PluginContext<'_>) {
        self.sync_theme(ctx);
        self.sync_preferences(ctx);
    }

    fn on_settings_changed(&self, ctx: &PluginContext<'_>) {
        self.sync_theme(ctx);
        self.sync_preferences(ctx);
    }

    fn dynamic_css(&self, ctx: &PluginContext<'_>) -> Option<String> {
        let mut css = String::from(
            "/* Phencord: ReviewDB */\n.vc-rdb-view { display: flex; flex-direction: column; gap: 8px; }\n",
        );
        if !ctx.bool("showWarning") {
            css.push_str(".vc-rdb-warning { display: none !important; }\n");
        }
        if ctx.bool("hideTimestamps") {
            css.push_str(".vc-rdb-review-timestamp { display: none !important; }\n");
        }
        if ctx.bool("hideBlockedUsers") {
            css.push_str(".vc-rdb-review-blocked { display: none !important; }\n");
        }
        Some(css)
    }

    fn on_outgoing_message(&self, msg: &mut serde_json::Value, _ctx: &PluginContext<'_>) -> bool {
        mutate_json_content(msg, |text| {
            let id = text.trim().strip_prefix("/reviewdb ")?.trim();
            Self::user_reviews_endpoint(id)
        })
    }
}

// ---------------------------------------------------------------------------
// 16. ShikiCodeblocks
// ---------------------------------------------------------------------------

static SHIKI_THEME_OPTIONS: &[SelectChoice] = &[
    SelectChoice {
        label: "Dark Plus",
        value: "https://cdn.jsdelivr.net/gh/shikijs/textmate-grammars-themes@bc5436518111d87ea58eb56d97b3f9bec30e6b83/packages/tm-themes/themes/dark-plus.json",
    },
    SelectChoice {
        label: "Material Candy",
        value: "https://raw.githubusercontent.com/millsp/material-candy/master/material-candy.json",
    },
    SelectChoice {
        label: "Andromeeda",
        value: "https://cdn.jsdelivr.net/gh/shikijs/textmate-grammars-themes@bc5436518111d87ea58eb56d97b3f9bec30e6b83/packages/tm-themes/themes/andromeeda.json",
    },
    SelectChoice {
        label: "Aurora X",
        value: "https://cdn.jsdelivr.net/gh/shikijs/textmate-grammars-themes@bc5436518111d87ea58eb56d97b3f9bec30e6b83/packages/tm-themes/themes/aurora-x.json",
    },
    SelectChoice {
        label: "Ayu Dark",
        value: "https://cdn.jsdelivr.net/gh/shikijs/textmate-grammars-themes@bc5436518111d87ea58eb56d97b3f9bec30e6b83/packages/tm-themes/themes/ayu-dark.json",
    },
    SelectChoice {
        label: "Catppuccin Latte",
        value: "https://cdn.jsdelivr.net/gh/shikijs/textmate-grammars-themes@bc5436518111d87ea58eb56d97b3f9bec30e6b83/packages/tm-themes/themes/catppuccin-latte.json",
    },
    SelectChoice {
        label: "Catppuccin Frappe",
        value: "https://cdn.jsdelivr.net/gh/shikijs/textmate-grammars-themes@bc5436518111d87ea58eb56d97b3f9bec30e6b83/packages/tm-themes/themes/catppuccin-frappe.json",
    },
    SelectChoice {
        label: "Catppuccin Macchiato",
        value: "https://cdn.jsdelivr.net/gh/shikijs/textmate-grammars-themes@bc5436518111d87ea58eb56d97b3f9bec30e6b83/packages/tm-themes/themes/catppuccin-macchiato.json",
    },
    SelectChoice {
        label: "Catppuccin Mocha",
        value: "https://cdn.jsdelivr.net/gh/shikijs/textmate-grammars-themes@bc5436518111d87ea58eb56d97b3f9bec30e6b83/packages/tm-themes/themes/catppuccin-mocha.json",
    },
    SelectChoice {
        label: "Dracula Soft",
        value: "https://cdn.jsdelivr.net/gh/shikijs/textmate-grammars-themes@bc5436518111d87ea58eb56d97b3f9bec30e6b83/packages/tm-themes/themes/dracula-soft.json",
    },
    SelectChoice {
        label: "Dracula",
        value: "https://cdn.jsdelivr.net/gh/shikijs/textmate-grammars-themes@bc5436518111d87ea58eb56d97b3f9bec30e6b83/packages/tm-themes/themes/dracula.json",
    },
    SelectChoice {
        label: "Everforest Dark",
        value: "https://cdn.jsdelivr.net/gh/shikijs/textmate-grammars-themes@bc5436518111d87ea58eb56d97b3f9bec30e6b83/packages/tm-themes/themes/everforest-dark.json",
    },
    SelectChoice {
        label: "Everforest Light",
        value: "https://cdn.jsdelivr.net/gh/shikijs/textmate-grammars-themes@bc5436518111d87ea58eb56d97b3f9bec30e6b83/packages/tm-themes/themes/everforest-light.json",
    },
    SelectChoice {
        label: "Github Dark Default",
        value: "https://cdn.jsdelivr.net/gh/shikijs/textmate-grammars-themes@bc5436518111d87ea58eb56d97b3f9bec30e6b83/packages/tm-themes/themes/github-dark-default.json",
    },
    SelectChoice {
        label: "Github Dark Dimmed",
        value: "https://cdn.jsdelivr.net/gh/shikijs/textmate-grammars-themes@bc5436518111d87ea58eb56d97b3f9bec30e6b83/packages/tm-themes/themes/github-dark-dimmed.json",
    },
    SelectChoice {
        label: "Github Dark High Contrast",
        value: "https://cdn.jsdelivr.net/gh/shikijs/textmate-grammars-themes@bc5436518111d87ea58eb56d97b3f9bec30e6b83/packages/tm-themes/themes/github-dark-high-contrast.json",
    },
    SelectChoice {
        label: "Github Dark",
        value: "https://cdn.jsdelivr.net/gh/shikijs/textmate-grammars-themes@bc5436518111d87ea58eb56d97b3f9bec30e6b83/packages/tm-themes/themes/github-dark.json",
    },
    SelectChoice {
        label: "Github Light Default",
        value: "https://cdn.jsdelivr.net/gh/shikijs/textmate-grammars-themes@bc5436518111d87ea58eb56d97b3f9bec30e6b83/packages/tm-themes/themes/github-light-default.json",
    },
    SelectChoice {
        label: "Github Light High Contrast",
        value: "https://cdn.jsdelivr.net/gh/shikijs/textmate-grammars-themes@bc5436518111d87ea58eb56d97b3f9bec30e6b83/packages/tm-themes/themes/github-light-high-contrast.json",
    },
    SelectChoice {
        label: "Github Light",
        value: "https://cdn.jsdelivr.net/gh/shikijs/textmate-grammars-themes@bc5436518111d87ea58eb56d97b3f9bec30e6b83/packages/tm-themes/themes/github-light.json",
    },
    SelectChoice {
        label: "Gruv Box Dark Hard",
        value: "https://cdn.jsdelivr.net/gh/shikijs/textmate-grammars-themes@bc5436518111d87ea58eb56d97b3f9bec30e6b83/packages/tm-themes/themes/gruvbox-dark-hard.json",
    },
    SelectChoice {
        label: "Gruv Box Dark Medium",
        value: "https://cdn.jsdelivr.net/gh/shikijs/textmate-grammars-themes@bc5436518111d87ea58eb56d97b3f9bec30e6b83/packages/tm-themes/themes/gruvbox-dark-medium.json",
    },
    SelectChoice {
        label: "Gruv Box Dark Soft",
        value: "https://cdn.jsdelivr.net/gh/shikijs/textmate-grammars-themes@bc5436518111d87ea58eb56d97b3f9bec30e6b83/packages/tm-themes/themes/gruvbox-dark-soft.json",
    },
    SelectChoice {
        label: "Gruv Box Light Hard",
        value: "https://cdn.jsdelivr.net/gh/shikijs/textmate-grammars-themes@bc5436518111d87ea58eb56d97b3f9bec30e6b83/packages/tm-themes/themes/gruvbox-light-hard.json",
    },
    SelectChoice {
        label: "Gruv Box Light Medium",
        value: "https://cdn.jsdelivr.net/gh/shikijs/textmate-grammars-themes@bc5436518111d87ea58eb56d97b3f9bec30e6b83/packages/tm-themes/themes/gruvbox-light-medium.json",
    },
    SelectChoice {
        label: "Gruv Box Light Soft",
        value: "https://cdn.jsdelivr.net/gh/shikijs/textmate-grammars-themes@bc5436518111d87ea58eb56d97b3f9bec30e6b83/packages/tm-themes/themes/gruvbox-light-soft.json",
    },
    SelectChoice {
        label: "Houston",
        value: "https://cdn.jsdelivr.net/gh/shikijs/textmate-grammars-themes@bc5436518111d87ea58eb56d97b3f9bec30e6b83/packages/tm-themes/themes/houston.json",
    },
    SelectChoice {
        label: "Kanagawa Dragon",
        value: "https://cdn.jsdelivr.net/gh/shikijs/textmate-grammars-themes@bc5436518111d87ea58eb56d97b3f9bec30e6b83/packages/tm-themes/themes/kanagawa-dragon.json",
    },
    SelectChoice {
        label: "Kanagawa Lotus",
        value: "https://cdn.jsdelivr.net/gh/shikijs/textmate-grammars-themes@bc5436518111d87ea58eb56d97b3f9bec30e6b83/packages/tm-themes/themes/kanagawa-lotus.json",
    },
    SelectChoice {
        label: "Kanagawa Wave",
        value: "https://cdn.jsdelivr.net/gh/shikijs/textmate-grammars-themes@bc5436518111d87ea58eb56d97b3f9bec30e6b83/packages/tm-themes/themes/kanagawa-wave.json",
    },
    SelectChoice {
        label: "Laser Wave",
        value: "https://cdn.jsdelivr.net/gh/shikijs/textmate-grammars-themes@bc5436518111d87ea58eb56d97b3f9bec30e6b83/packages/tm-themes/themes/laserwave.json",
    },
    SelectChoice {
        label: "Light Plus",
        value: "https://cdn.jsdelivr.net/gh/shikijs/textmate-grammars-themes@bc5436518111d87ea58eb56d97b3f9bec30e6b83/packages/tm-themes/themes/light-plus.json",
    },
    SelectChoice {
        label: "Material Darker",
        value: "https://cdn.jsdelivr.net/gh/shikijs/textmate-grammars-themes@bc5436518111d87ea58eb56d97b3f9bec30e6b83/packages/tm-themes/themes/material-theme-darker.json",
    },
    SelectChoice {
        label: "Material Default",
        value: "https://cdn.jsdelivr.net/gh/shikijs/textmate-grammars-themes@bc5436518111d87ea58eb56d97b3f9bec30e6b83/packages/tm-themes/themes/material-theme.json",
    },
    SelectChoice {
        label: "Material Lighter",
        value: "https://cdn.jsdelivr.net/gh/shikijs/textmate-grammars-themes@bc5436518111d87ea58eb56d97b3f9bec30e6b83/packages/tm-themes/themes/material-theme-lighter.json",
    },
    SelectChoice {
        label: "Material Ocean",
        value: "https://cdn.jsdelivr.net/gh/shikijs/textmate-grammars-themes@bc5436518111d87ea58eb56d97b3f9bec30e6b83/packages/tm-themes/themes/material-theme-ocean.json",
    },
    SelectChoice {
        label: "Material Palenight",
        value: "https://cdn.jsdelivr.net/gh/shikijs/textmate-grammars-themes@bc5436518111d87ea58eb56d97b3f9bec30e6b83/packages/tm-themes/themes/material-theme-palenight.json",
    },
    SelectChoice {
        label: "Min Dark",
        value: "https://cdn.jsdelivr.net/gh/shikijs/textmate-grammars-themes@bc5436518111d87ea58eb56d97b3f9bec30e6b83/packages/tm-themes/themes/min-dark.json",
    },
    SelectChoice {
        label: "Min Light",
        value: "https://cdn.jsdelivr.net/gh/shikijs/textmate-grammars-themes@bc5436518111d87ea58eb56d97b3f9bec30e6b83/packages/tm-themes/themes/min-light.json",
    },
    SelectChoice {
        label: "Monokai",
        value: "https://cdn.jsdelivr.net/gh/shikijs/textmate-grammars-themes@bc5436518111d87ea58eb56d97b3f9bec30e6b83/packages/tm-themes/themes/monokai.json",
    },
    SelectChoice {
        label: "Night Owl",
        value: "https://cdn.jsdelivr.net/gh/shikijs/textmate-grammars-themes@bc5436518111d87ea58eb56d97b3f9bec30e6b83/packages/tm-themes/themes/night-owl.json",
    },
    SelectChoice {
        label: "Nord",
        value: "https://cdn.jsdelivr.net/gh/shikijs/textmate-grammars-themes@bc5436518111d87ea58eb56d97b3f9bec30e6b83/packages/tm-themes/themes/nord.json",
    },
    SelectChoice {
        label: "One Dark Pro",
        value: "https://cdn.jsdelivr.net/gh/shikijs/textmate-grammars-themes@bc5436518111d87ea58eb56d97b3f9bec30e6b83/packages/tm-themes/themes/one-dark-pro.json",
    },
    SelectChoice {
        label: "One Light",
        value: "https://cdn.jsdelivr.net/gh/shikijs/textmate-grammars-themes@bc5436518111d87ea58eb56d97b3f9bec30e6b83/packages/tm-themes/themes/one-light.json",
    },
    SelectChoice {
        label: "Plastic",
        value: "https://cdn.jsdelivr.net/gh/shikijs/textmate-grammars-themes@bc5436518111d87ea58eb56d97b3f9bec30e6b83/packages/tm-themes/themes/plastic.json",
    },
    SelectChoice {
        label: "Poimandres",
        value: "https://cdn.jsdelivr.net/gh/shikijs/textmate-grammars-themes@bc5436518111d87ea58eb56d97b3f9bec30e6b83/packages/tm-themes/themes/poimandres.json",
    },
    SelectChoice {
        label: "Red",
        value: "https://cdn.jsdelivr.net/gh/shikijs/textmate-grammars-themes@bc5436518111d87ea58eb56d97b3f9bec30e6b83/packages/tm-themes/themes/red.json",
    },
    SelectChoice {
        label: "Rose Pine Dawn",
        value: "https://cdn.jsdelivr.net/gh/shikijs/textmate-grammars-themes@bc5436518111d87ea58eb56d97b3f9bec30e6b83/packages/tm-themes/themes/rose-pine-dawn.json",
    },
    SelectChoice {
        label: "Rose Pine Moon",
        value: "https://cdn.jsdelivr.net/gh/shikijs/textmate-grammars-themes@bc5436518111d87ea58eb56d97b3f9bec30e6b83/packages/tm-themes/themes/rose-pine-moon.json",
    },
    SelectChoice {
        label: "Rose Pine",
        value: "https://cdn.jsdelivr.net/gh/shikijs/textmate-grammars-themes@bc5436518111d87ea58eb56d97b3f9bec30e6b83/packages/tm-themes/themes/rose-pine.json",
    },
    SelectChoice {
        label: "Slack Dark",
        value: "https://cdn.jsdelivr.net/gh/shikijs/textmate-grammars-themes@bc5436518111d87ea58eb56d97b3f9bec30e6b83/packages/tm-themes/themes/slack-dark.json",
    },
    SelectChoice {
        label: "Slack Ochin",
        value: "https://cdn.jsdelivr.net/gh/shikijs/textmate-grammars-themes@bc5436518111d87ea58eb56d97b3f9bec30e6b83/packages/tm-themes/themes/slack-ochin.json",
    },
    SelectChoice {
        label: "Snazzy Light",
        value: "https://cdn.jsdelivr.net/gh/shikijs/textmate-grammars-themes@bc5436518111d87ea58eb56d97b3f9bec30e6b83/packages/tm-themes/themes/snazzy-light.json",
    },
    SelectChoice {
        label: "Solarized Dark",
        value: "https://cdn.jsdelivr.net/gh/shikijs/textmate-grammars-themes@bc5436518111d87ea58eb56d97b3f9bec30e6b83/packages/tm-themes/themes/solarized-dark.json",
    },
    SelectChoice {
        label: "Solarized Light",
        value: "https://cdn.jsdelivr.net/gh/shikijs/textmate-grammars-themes@bc5436518111d87ea58eb56d97b3f9bec30e6b83/packages/tm-themes/themes/solarized-light.json",
    },
    SelectChoice {
        label: "Synthwave84",
        value: "https://cdn.jsdelivr.net/gh/shikijs/textmate-grammars-themes@bc5436518111d87ea58eb56d97b3f9bec30e6b83/packages/tm-themes/themes/synthwave-84.json",
    },
    SelectChoice {
        label: "Tokyo Night",
        value: "https://cdn.jsdelivr.net/gh/shikijs/textmate-grammars-themes@bc5436518111d87ea58eb56d97b3f9bec30e6b83/packages/tm-themes/themes/tokyo-night.json",
    },
    SelectChoice {
        label: "Vesper",
        value: "https://cdn.jsdelivr.net/gh/shikijs/textmate-grammars-themes@bc5436518111d87ea58eb56d97b3f9bec30e6b83/packages/tm-themes/themes/vesper.json",
    },
    SelectChoice {
        label: "Vitesse Black",
        value: "https://cdn.jsdelivr.net/gh/shikijs/textmate-grammars-themes@bc5436518111d87ea58eb56d97b3f9bec30e6b83/packages/tm-themes/themes/vitesse-black.json",
    },
    SelectChoice {
        label: "Vitesse Dark",
        value: "https://cdn.jsdelivr.net/gh/shikijs/textmate-grammars-themes@bc5436518111d87ea58eb56d97b3f9bec30e6b83/packages/tm-themes/themes/vitesse-dark.json",
    },
    SelectChoice {
        label: "Vitesse Light",
        value: "https://cdn.jsdelivr.net/gh/shikijs/textmate-grammars-themes@bc5436518111d87ea58eb56d97b3f9bec30e6b83/packages/tm-themes/themes/vitesse-light.json",
    },
];

static SHIKI_HIGHLIGHTER_CHOICES: &[SelectChoice] = &[
    SelectChoice {
        label: "Never",
        value: "NEVER",
    },
    SelectChoice {
        label: "Prefer Shiki instead of Discord's highlighter",
        value: "SECONDARY",
    },
    SelectChoice {
        label: "Prefer Discord's highlighter instead of Shiki",
        value: "PRIMARY",
    },
    SelectChoice {
        label: "Always",
        value: "ALWAYS",
    },
];

static SHIKI_DEVICON_CHOICES: &[SelectChoice] = &[
    SelectChoice {
        label: "Disabled",
        value: "DISABLED",
    },
    SelectChoice {
        label: "Colorless",
        value: "GREYSCALE",
    },
    SelectChoice {
        label: "Colored",
        value: "COLOR",
    },
];

static SHIKI_SETTINGS: &[SettingDef] = &[
    SettingDef {
        key: "theme",
        label: "Theme",
        description: "Default themes",
        kind: SettingKind::Select {
            default: "https://cdn.jsdelivr.net/gh/shikijs/textmate-grammars-themes@bc5436518111d87ea58eb56d97b3f9bec30e6b83/packages/tm-themes/themes/dark-plus.json",
            options: SHIKI_THEME_OPTIONS,
        },
        requires_restart: false,
    },
    SettingDef {
        key: "customTheme",
        label: "Custom Theme",
        description: "A link to a custom vscode theme",
        kind: SettingKind::String {
            default: "",
            placeholder: "https://.../theme.json",
        },
        requires_restart: false,
    },
    SettingDef {
        key: "tryDiscordHighlighter",
        label: "Try Discord's highlighter",
        description: "Use the more lightweight default Discord highlighter and theme.",
        kind: SettingKind::Select {
            default: "SECONDARY",
            options: SHIKI_HIGHLIGHTER_CHOICES,
        },
        requires_restart: false,
    },
    SettingDef {
        key: "useDevIcon",
        label: "Use Dev Icon",
        description: "How to show language icons on codeblocks",
        kind: SettingKind::Select {
            default: "GREYSCALE",
            options: SHIKI_DEVICON_CHOICES,
        },
        requires_restart: false,
    },
    SettingDef {
        key: "bgOpacity",
        label: "Bg Opacity",
        description: "Background opacity",
        kind: SettingKind::Number {
            default: 100.0,
            min: 0.0,
            max: 100.0,
            step: 5.0,
            unit: "%",
        },
        requires_restart: false,
    },
];

static SHIKI_CODEBLOCKS_SPEC: PluginSpec = PluginSpec {
    id: "shikiCodeblocks.desktop",
    name: "ShikiCodeblocks",
    description: "Brings vscode-style codeblocks into Discord, powered by Shiki",
    authors: &["aerosstube"],
    tags: &["Appearance", "Chat", "Customisation"],
    required: false,
    hidden: false,
    requires_restart: true,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps(HookCaps::DYNAMIC_THEME.0 | HookCaps::INCOMING_MESSAGE.0),
    settings: SHIKI_SETTINGS,
};

struct ShikiCodeblocksPlugin;

impl ShikiCodeblocksPlugin {
    fn palette_for_theme_url(url: &str) -> ((u8, u8, u8), &'static str, &'static str) {
        let lower = url.to_ascii_lowercase();
        if lower.contains("catppuccin-mocha") {
            ((30, 30, 46), "#cdd6f4", "#89b4fa")
        } else if lower.contains("catppuccin-latte") {
            ((239, 241, 245), "#4c4f69", "#1e66f5")
        } else if lower.contains("catppuccin-frappe") {
            ((48, 52, 70), "#c6d0f5", "#8caaee")
        } else if lower.contains("catppuccin-macchiato") {
            ((36, 39, 58), "#cad3f5", "#8aadf4")
        } else if lower.contains("dracula") {
            ((40, 42, 54), "#f8f8f2", "#bd93f9")
        } else if lower.contains("nord") {
            ((46, 52, 64), "#d8dee9", "#88c0d0")
        } else if lower.contains("tokyo-night") {
            ((26, 27, 38), "#c0caf5", "#7aa2f7")
        } else if lower.contains("one-dark-pro") {
            ((40, 44, 52), "#abb2bf", "#61afef")
        } else if lower.contains("monokai") {
            ((39, 40, 34), "#f8f8f2", "#a6e22e")
        } else if lower.contains("gruvbox-dark") {
            ((40, 40, 40), "#ebdbb2", "#fabd2f")
        } else if lower.contains("solarized-dark") {
            ((0, 43, 54), "#839496", "#268bd2")
        } else if lower.contains("github-dark") {
            ((13, 17, 23), "#c9d1d9", "#58a6ff")
        } else if lower.contains("rose-pine") && !lower.contains("dawn") {
            ((25, 23, 36), "#e0def4", "#c4a7e7")
        } else if lower.contains("synthwave") {
            ((38, 35, 53), "#ffffff", "#ff7edb")
        } else if lower.contains("light") || lower.contains("dawn") || lower.contains("lotus") {
            ((250, 250, 250), "#24292e", "#0366d6")
        } else {
            ((30, 30, 30), "#d4d4d4", "#569cd6")
        }
    }

    fn normalize_codeblock_lang(lang: &str) -> Option<&'static str> {
        match lang.to_ascii_lowercase().as_str() {
            "rs" => Some("rust"),
            "ts" => Some("typescript"),
            "js" => Some("javascript"),
            "py" => Some("python"),
            "rb" => Some("ruby"),
            "sh" => Some("bash"),
            "yml" => Some("yaml"),
            "c++" => Some("cpp"),
            "cs" => Some("csharp"),
            "kt" => Some("kotlin"),
            _ => None,
        }
    }

    fn normalize_fenced_languages(text: &str) -> Option<String> {
        if !text.contains("```") {
            return None;
        }
        let mut changed = false;
        let mut in_fence = false;
        let mut out = String::with_capacity(text.len() + 8);
        for (idx, line) in text.split('\n').enumerate() {
            if idx > 0 {
                out.push('\n');
            }
            if let Some(after_ticks) = line.strip_prefix("```") {
                if !in_fence {
                    in_fence = true;
                    let lang = after_ticks.trim();
                    if let Some(canonical) = Self::normalize_codeblock_lang(lang) {
                        out.push_str("```");
                        out.push_str(canonical);
                        changed = true;
                        continue;
                    }
                } else {
                    in_fence = false;
                }
            }
            out.push_str(line);
        }
        if changed { Some(out) } else { None }
    }
}

impl NativePlugin for ShikiCodeblocksPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &SHIKI_CODEBLOCKS_SPEC
    }

    fn dynamic_css(&self, ctx: &PluginContext<'_>) -> Option<String> {
        let custom = ctx.str("customTheme").trim();
        let active_theme = if !custom.is_empty() {
            custom
        } else {
            ctx.str("theme")
        };
        let ((r, g, b), fg, accent) = Self::palette_for_theme_url(active_theme);
        let alpha = (ctx.f64("bgOpacity").clamp(0.0, 100.0)) / 100.0;
        let devicon_css = match ctx.str("useDevIcon") {
            "DISABLED" => ".shiki-devicon { display: none !important; }\n",
            "COLOR" => ".shiki-devicon { filter: none; }\n",
            _ => ".shiki-devicon { filter: grayscale(100%); }\n",
        };
        let mode = match ctx.str("tryDiscordHighlighter") {
            "NEVER" => "NEVER",
            "PRIMARY" => "PRIMARY",
            "ALWAYS" => "ALWAYS",
            _ => "SECONDARY",
        };
        Some(format!(
            "/* Phencord: ShikiCodeblocks (mode={mode}) */\n\
             :root {{\n\
               --shiki-bg: rgba({r}, {g}, {b}, {alpha:.2});\n\
               --shiki-fg: {fg};\n\
               --shiki-accent: {accent};\n\
             }}\n\
             .shiki-root, pre > code.hljs {{\n\
               background-color: var(--shiki-bg) !important;\n\
               color: var(--shiki-fg) !important;\n\
               border-radius: 6px;\n\
               border: 1px solid rgba(255, 255, 255, 0.08);\n\
             }}\n\
             {devicon_css}"
        ))
    }

    fn on_incoming_message(&self, msg: &mut serde_json::Value, ctx: &PluginContext<'_>) -> bool {
        if ctx.str("tryDiscordHighlighter") == "ALWAYS" {
            return false;
        }
        mutate_json_content(msg, Self::normalize_fenced_languages)
    }
}

// ---------------------------------------------------------------------------
// 17. Translate
// ---------------------------------------------------------------------------

static TRANSLATE_SERVICE_CHOICES: &[SelectChoice] = &[
    SelectChoice {
        label: "Google Translate",
        value: "google",
    },
    SelectChoice {
        label: "DeepL Free \u{2014} API key required",
        value: "deepl",
    },
    SelectChoice {
        label: "DeepL Pro \u{2014} API key required",
        value: "deepl-pro",
    },
    SelectChoice {
        label: "Kagi Translate \u{2014} API key required",
        value: "kagi",
    },
];

static TRANSLATE_SETTINGS: &[SettingDef] = &[
    SettingDef {
        key: "receivedInput",
        label: "Received Input",
        description: "Language incoming messages are translated from",
        kind: SettingKind::String {
            default: "auto",
            placeholder: "auto",
        },
        requires_restart: false,
    },
    SettingDef {
        key: "receivedOutput",
        label: "Received Output",
        description: "Language incoming messages are translated to",
        kind: SettingKind::String {
            default: "en",
            placeholder: "en",
        },
        requires_restart: false,
    },
    SettingDef {
        key: "sentInput",
        label: "Sent Input",
        description: "Language your messages are translated from",
        kind: SettingKind::String {
            default: "auto",
            placeholder: "auto",
        },
        requires_restart: false,
    },
    SettingDef {
        key: "sentOutput",
        label: "Sent Output",
        description: "Language your messages are translated to",
        kind: SettingKind::String {
            default: "en",
            placeholder: "en",
        },
        requires_restart: false,
    },
    SettingDef {
        key: "service",
        label: "Service",
        description: "Translation provider",
        kind: SettingKind::Select {
            default: "google",
            options: TRANSLATE_SERVICE_CHOICES,
        },
        requires_restart: false,
    },
    SettingDef {
        key: "deeplApiKey",
        label: "DeepL API Key",
        description: "Your DeepL API key (from deepl.com/your-account)",
        kind: SettingKind::String {
            default: "",
            placeholder: "DeepL API key",
        },
        requires_restart: false,
    },
    SettingDef {
        key: "kagiSession",
        label: "Kagi Session",
        description: "Your Kagi session token (from kagi.com/settings?p=user_details)",
        kind: SettingKind::String {
            default: "",
            placeholder: "Kagi session token",
        },
        requires_restart: false,
    },
    SettingDef {
        key: "autoTranslate",
        label: "Auto Translate",
        description: "Automatically translate your messages before sending. You can also Shift+click or right-click the translate button to toggle this",
        kind: SettingKind::Bool { default: false },
        requires_restart: false,
    },
    SettingDef {
        key: "showAutoTranslateTooltip",
        label: "Show Auto Translate Tooltip",
        description: "Show a tooltip on the chat bar button when a message is auto-translated",
        kind: SettingKind::Bool { default: true },
        requires_restart: false,
    },
    SettingDef {
        key: "manageTranslateSettings",
        label: "Manage Translate Settings",
        description: "",
        kind: SettingKind::String {
            default: "",
            placeholder: "Translate settings",
        },
        requires_restart: false,
    },
];

static TRANSLATE_SPEC: PluginSpec = PluginSpec {
    id: "translate",
    name: "Translate",
    description: "Translate messages with Google Translate, DeepL or Kagi.",
    authors: &["aerosstube"],
    tags: &["Chat", "Utility"],
    required: false,
    hidden: false,
    requires_restart: false,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps(HookCaps::OUTGOING_MESSAGE.0 | HookCaps::DYNAMIC_THEME.0),
    settings: TRANSLATE_SETTINGS,
};

struct TranslatePlugin;

impl TranslatePlugin {
    fn is_lang_code(token: &str) -> bool {
        let len = token.len();
        if len == 2 {
            token.bytes().all(|b| b.is_ascii_alphabetic())
        } else if len == 5 {
            let b = token.as_bytes();
            b[2] == b'-'
                && b[0].is_ascii_alphabetic()
                && b[1].is_ascii_alphabetic()
                && b[3].is_ascii_alphabetic()
                && b[4].is_ascii_alphabetic()
        } else {
            false
        }
    }

    fn effective_service<'a>(ctx: &'a PluginContext<'_>) -> &'a str {
        let svc = ctx.str("service");
        match svc {
            "deepl" | "deepl-pro" => {
                if ctx.str("deeplApiKey").trim().is_empty() {
                    "google"
                } else {
                    svc
                }
            }
            "kagi" => {
                if ctx.str("kagiSession").trim().is_empty() {
                    "google"
                } else {
                    "kagi"
                }
            }
            _ => "google",
        }
    }

    fn sanitize_lang_code(raw: &str, default: &str) -> String {
        let trimmed = raw.trim();
        if trimmed.eq_ignore_ascii_case("auto") {
            return "auto".to_owned();
        }
        if Self::is_lang_code(trimmed) {
            return percent_encode(&trimmed.to_ascii_lowercase());
        }
        default.to_owned()
    }

    fn build_translate_url(service: &str, from: &str, to: &str, text: &str) -> String {
        let from_clean = Self::sanitize_lang_code(from, "auto");
        let to_clean = Self::sanitize_lang_code(to, "en");
        let enc = percent_encode(text.trim());
        match service {
            "deepl" | "deepl-pro" => {
                format!("https://www.deepl.com/translator#{from_clean}/{to_clean}/{enc}")
            }
            "kagi" => {
                format!("https://translate.kagi.com/?from={from_clean}&to={to_clean}&text={enc}")
            }
            _ => format!(
                "https://translate.google.com/?sl={from_clean}&tl={to_clean}&text={enc}&op=translate"
            ),
        }
    }
}

impl NativePlugin for TranslatePlugin {
    fn spec(&self) -> &'static PluginSpec {
        &TRANSLATE_SPEC
    }

    fn dynamic_css(&self, ctx: &PluginContext<'_>) -> Option<String> {
        let auto = ctx.bool("autoTranslate");
        let show_tooltip = ctx.bool("showAutoTranslateTooltip");
        let mut css = String::from("/* Phencord: Translate */\n");
        if auto {
            css.push_str(
                ".vc-trans-chat-button { color: var(--brand-experiment, #5865f2) !important; }\n",
            );
        }
        if !show_tooltip {
            css.push_str(".vc-trans-auto-tooltip { display: none !important; }\n");
        }
        Some(css)
    }

    fn on_outgoing_message(&self, msg: &mut serde_json::Value, ctx: &PluginContext<'_>) -> bool {
        let service = Self::effective_service(ctx);
        let sent_in = ctx.str("sentInput");
        let sent_out = ctx.str("sentOutput");

        mutate_json_content(msg, |text| {
            let trimmed = text.trim();
            let rest = trimmed.strip_prefix("/translate ")?;
            let rest = rest.trim();
            if rest.is_empty() {
                return None;
            }
            let (target_lang, body) = match rest.split_once(' ') {
                Some((first, tail)) if Self::is_lang_code(first) && !tail.trim().is_empty() => {
                    (first, tail.trim())
                }
                _ => (sent_out, rest),
            };
            // Wrap in `<...>` to prevent Discord from auto-unfurling private DM text via crawler.
            Some(format!(
                "<{}>",
                Self::build_translate_url(service, sent_in, target_lang, body)
            ))
        })
    }
}

// ---------------------------------------------------------------------------
// 18. USRBG
// ---------------------------------------------------------------------------

static USRBG_NITRO_FIRST_CHOICES: &[SelectChoice] = &[
    SelectChoice {
        label: "Nitro banner",
        value: "true",
    },
    SelectChoice {
        label: "USRBG banner",
        value: "false",
    },
];

static USRBG_SETTINGS: &[SettingDef] = &[
    SettingDef {
        key: "nitroFirst",
        label: "Nitro First",
        description: "Banner to use if both Nitro and USRBG banners are present",
        kind: SettingKind::Select {
            default: "true",
            options: USRBG_NITRO_FIRST_CHOICES,
        },
        requires_restart: false,
    },
    SettingDef {
        key: "voiceBackground",
        label: "Voice Background",
        description: "Use USRBG banners as voice chat backgrounds",
        kind: SettingKind::Bool { default: true },
        requires_restart: true,
    },
];

static USRBG_SPEC: PluginSpec = PluginSpec {
    id: "usrbg",
    name: "USRBG",
    description: "Displays user banners from USRBG, allowing anyone to get a banner without Nitro",
    authors: &["aerosstube"],
    tags: &["Appearance", "Customisation"],
    required: false,
    hidden: false,
    requires_restart: true,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps(
        HookCaps::INCOMING_MESSAGE.0 | HookCaps::DYNAMIC_THEME.0 | HookCaps::LOCAL_STORE.0,
    ),
    settings: USRBG_SETTINGS,
};

struct UsrbgPlugin {
    user_etags: Mutex<BoundedUserMap>,
}

impl UsrbgPlugin {
    fn new() -> Self {
        Self {
            user_etags: Mutex::new(BoundedUserMap::default()),
        }
    }

    fn prefer_nitro(ctx: &PluginContext<'_>) -> bool {
        match ctx.str("nitroFirst") {
            "false" | "0" => false,
            "true" | "1" => true,
            _ => ctx
                .config
                .plugin_setting_bool(USRBG_SPEC.id, "nitroFirst", true),
        }
    }

    fn banner_url(user_id: &str, etag: Option<&str>) -> Option<String> {
        if !is_snowflake(user_id) {
            return None;
        }
        match etag.map(str::trim).filter(|e| !e.is_empty()) {
            Some(tag) => Some(format!(
                "https://usrbg.is-hardly.online/usrbg/v2/{user_id}?{}",
                percent_encode(tag)
            )),
            None => Some(format!(
                "https://usrbg.is-hardly.online/usrbg/v2/{user_id}"
            )),
        }
    }

    #[cfg(test)]
    fn hydrate_users(&self, store: &serde_json::Value) {
        let mut cache = self
            .user_etags
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        cache.hydrate_from_store(store);
    }
}

impl NativePlugin for UsrbgPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &USRBG_SPEC
    }

    fn on_enable(&self, ctx: &PluginContext<'_>) {
        let store = ctx.load_store();
        {
            let mut cache = self
                .user_etags
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            cache.hydrate_from_store(&store);
        }
        self.sync_theme(ctx);
    }

    fn on_disable(&self, ctx: &PluginContext<'_>) {
        {
            let mut cache = self
                .user_etags
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            cache.clear();
        }
        ctx.clear_css();
        ctx.clear_semantic_tokens();
    }

    fn dynamic_css(&self, ctx: &PluginContext<'_>) -> Option<String> {
        let nitro_first = Self::prefer_nitro(ctx);
        let voice_bg = ctx.bool("voiceBackground");
        let mut css = format!(
            "/* Phencord: USRBG (nitroFirst={nitro_first}) */\n\
             [class*='profileBanner'][data-usrbg] {{ background-size: cover; background-position: center; }}\n"
        );
        if voice_bg {
            css.push_str(
                "[class*='voiceCallTile'][data-usrbg] { background-size: cover; background-position: center; }\n",
            );
        }
        Some(css)
    }

    fn on_incoming_message(&self, msg: &mut serde_json::Value, ctx: &PluginContext<'_>) -> bool {
        let nitro_first = Self::prefer_nitro(ctx);
        let Some(author) = msg.get_mut("author").and_then(|v| v.as_object_mut()) else {
            return false;
        };
        let has_nitro_banner = author
            .get("banner")
            .and_then(|v| v.as_str())
            .is_some_and(|b| !b.is_empty());
        if nitro_first && has_nitro_banner {
            return false;
        }
        let Some(user_id) = author.get("id").and_then(|v| v.as_str()).map(str::to_owned) else {
            return false;
        };
        let etag = {
            let cache = self
                .user_etags
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            cache.get(&user_id).map(str::to_owned)
        };
        let Some(etag) = etag else {
            return false;
        };
        let Some(url) = Self::banner_url(&user_id, Some(&etag)) else {
            return false;
        };
        author.insert("usrbg_banner_url".to_owned(), serde_json::Value::String(url));
        true
    }
}

// ---------------------------------------------------------------------------
// Unit Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use phencord_common::PhencordConfig;

    use super::*;

    fn find_plugin<'a>(
        list: &'a [Box<dyn NativePlugin>],
        id: &str,
    ) -> &'a dyn NativePlugin {
        list.iter()
            .find(|p| p.spec().id == id)
            .map(|p| p.as_ref())
            .unwrap_or_else(|| panic!("plugin `{id}` missing from network_urls batch"))
    }

    #[test]
    fn batch_contains_18_unique_plugins_disabled_by_default() {
        let list = plugins();
        assert_eq!(list.len(), 18);
        let mut ids = HashSet::new();
        for p in &list {
            let spec = p.spec();
            assert!(ids.insert(spec.id), "duplicate plugin id: {}", spec.id);
            assert!(
                !spec.default_enabled,
                "plugin `{}` must have default_enabled == false",
                spec.id
            );
            assert!(!spec.name.is_empty());
            assert!(!spec.description.is_empty());
        }
    }

    #[test]
    fn clear_urls_strips_trackers_and_respects_code_blocks() {
        let list = plugins();
        let p = find_plugin(&list, "clearURLs");
        let cfg = PhencordConfig::default();
        let ctx = PluginContext::new(p.spec(), &cfg);

        // Outgoing: global + Twitter + YouTube + Amazon + inline/fenced code preservation
        let mut out = serde_json::json!({
            "content": concat!(
                "Check https://x.com/user/status/123?s=20&t=abc&utm_source=share ",
                "and https://www.youtube.com/watch?v=dQw4w9WgXcQ&si=xyz&feature=youtu.be&t=42 ",
                "and https://www.amazon.com/dp/B08N5WRWNW/ref=sr_1_1?qid=999&fbclid=123 ",
                "`https://example.com/?utm_source=keep_code`"
            )
        });
        assert!(p.on_outgoing_message(&mut out, &ctx));
        let content = out["content"].as_str().unwrap();
        assert!(content.contains("https://x.com/user/status/123 "));
        assert!(content.contains("https://www.youtube.com/watch?v=dQw4w9WgXcQ&t=42 "));
        assert!(content.contains("https://www.amazon.com/dp/B08N5WRWNW "));
        assert!(content.contains("`https://example.com/?utm_source=keep_code`"));

        // Edit message
        let mut edited =
            "Visit https://example.org/post?id=7&gclid=abc&mc_cid=99&yclid=1&msclkid=2".to_owned();
        assert!(p.on_edit_message(&mut edited, &ctx));
        assert_eq!(edited, "Visit https://example.org/post?id=7");

        // Incoming message + embed URL
        let mut incoming = serde_json::json!({
            "content": "Link: https://open.spotify.com/track/4cOdK2wGLETKBW3PvgPWqT?si=track123",
            "embeds": [{
                "url": "https://example.com/item?id=5&utm_campaign=spring&igsh=abc"
            }]
        });
        assert!(p.on_incoming_message(&mut incoming, &ctx));
        assert_eq!(
            incoming["content"].as_str().unwrap(),
            "Link: https://open.spotify.com/track/4cOdK2wGLETKBW3PvgPWqT"
        );
        assert_eq!(
            incoming["embeds"][0]["url"].as_str().unwrap(),
            "https://example.com/item?id=5"
        );
    }

    #[test]
    fn fix_images_quality_honors_original_images_in_chat() {
        let list = plugins();
        let p = find_plugin(&list, "fixImagesQuality");

        // Default (originalImagesInChat = false): strips width/height, applies webp + lossless
        let cfg_default = PhencordConfig::default();
        let ctx_default = PluginContext::new(p.spec(), &cfg_default);
        let mut msg = serde_json::json!({
            "content": "",
            "attachments": [{
                "content_type": "image/png",
                "url": "https://cdn.discordapp.com/attachments/1/2/pic.png?ex=aa&is=bb&hm=cc&width=400&height=300",
                "proxy_url": "https://media.discordapp.net/attachments/1/2/pic.png?ex=aa&is=bb&hm=cc&width=400&height=300"
            }],
            "embeds": [{
                "image": {
                    "url": "https://media.discordapp.net/attachments/1/2/hero.jpg?width=640&height=360"
                }
            }]
        });
        assert!(p.on_incoming_message(&mut msg, &ctx_default));
        assert_eq!(
            msg["attachments"][0]["url"].as_str().unwrap(),
            "https://cdn.discordapp.com/attachments/1/2/pic.png?ex=aa&is=bb&hm=cc&quality=lossless"
        );
        assert_eq!(
            msg["attachments"][0]["proxy_url"].as_str().unwrap(),
            "https://media.discordapp.net/attachments/1/2/pic.png?ex=aa&is=bb&hm=cc&format=webp&quality=lossless"
        );
        assert_eq!(
            msg["embeds"][0]["image"]["url"].as_str().unwrap(),
            "https://media.discordapp.net/attachments/1/2/hero.jpg?format=webp&quality=lossless"
        );
        // Idempotent on second pass
        assert!(!p.on_incoming_message(&mut msg, &ctx_default));

        // originalImagesInChat = true: upgrades media -> cdn and strips width/height/format/quality
        let mut cfg_orig = PhencordConfig::default();
        cfg_orig.set_plugin_setting("fixImagesQuality", "originalImagesInChat", serde_json::json!(true));
        let ctx_orig = PluginContext::new(p.spec(), &cfg_orig);
        let mut msg2 = serde_json::json!({
            "content": "https://media.discordapp.net/attachments/1/2/pic.png?ex=aa&is=bb&hm=cc&format=webp&quality=lossless&width=300&height=200",
            "attachments": [{
                "content_type": "image/png",
                "proxy_url": "https://media.discordapp.net/attachments/1/2/pic.png?ex=aa&is=bb&hm=cc&format=webp&width=300&height=200"
            }]
        });
        assert!(p.on_incoming_message(&mut msg2, &ctx_orig));
        assert_eq!(
            msg2["content"].as_str().unwrap(),
            "https://cdn.discordapp.com/attachments/1/2/pic.png?ex=aa&is=bb&hm=cc"
        );
        assert_eq!(
            msg2["attachments"][0]["proxy_url"].as_str().unwrap(),
            "https://cdn.discordapp.com/attachments/1/2/pic.png?ex=aa&is=bb&hm=cc"
        );
    }

    #[test]
    fn better_youtube_embeds_rewrites_to_nocookie_and_cleans_urls() {
        let list = plugins();
        let p = find_plugin(&list, "betterYoutubeEmbeds.desktop");
        let cfg = PhencordConfig::default();
        let ctx = PluginContext::new(p.spec(), &cfg);

        let mut incoming = serde_json::json!({
            "content": "Watch https://youtu.be/dQw4w9WgXcQ?si=track&t=1m30s and https://www.youtube.com/shorts/abcDEF12345?feature=share",
            "embeds": [{
                "url": "https://www.youtube.com/watch?v=dQw4w9WgXcQ&si=track&t=90",
                "video": {
                    "url": "https://www.youtube.com/embed/dQw4w9WgXcQ?si=track&start=90"
                }
            }]
        });
        assert!(p.on_incoming_message(&mut incoming, &ctx));
        assert_eq!(
            incoming["content"].as_str().unwrap(),
            "Watch https://www.youtube.com/watch?v=dQw4w9WgXcQ&t=90 and https://www.youtube.com/watch?v=abcDEF12345"
        );
        assert_eq!(
            incoming["embeds"][0]["url"].as_str().unwrap(),
            "https://www.youtube-nocookie.com/embed/dQw4w9WgXcQ?start=90"
        );
        assert_eq!(
            incoming["embeds"][0]["video"]["url"].as_str().unwrap(),
            "https://www.youtube-nocookie.com/embed/dQw4w9WgXcQ?start=90"
        );

        // disableYoutubeEmbeds suppresses embeds and wraps links
        let mut cfg_disable = PhencordConfig::default();
        cfg_disable.set_plugin_setting(
            "betterYoutubeEmbeds.desktop",
            "disableYoutubeEmbeds",
            serde_json::json!(true),
        );
        let ctx_disable = PluginContext::new(p.spec(), &cfg_disable);
        let mut msg_disable = serde_json::json!({
            "content": "Check https://youtu.be/dQw4w9WgXcQ",
            "embeds": [{ "url": "https://www.youtube.com/watch?v=dQw4w9WgXcQ" }]
        });
        assert!(p.on_incoming_message(&mut msg_disable, &ctx_disable));
        assert_eq!(
            msg_disable["content"].as_str().unwrap(),
            "Check <https://youtu.be/dQw4w9WgXcQ>"
        );
        assert!(msg_disable["embeds"].as_array().unwrap().is_empty());
    }

    #[test]
    fn replace_google_search_rewrites_builtin_and_custom_engines() {
        let list = plugins();
        let p = find_plugin(&list, "replaceGoogleSearch");

        let mut cfg = PhencordConfig::default();
        cfg.set_plugin_setting(
            "replaceGoogleSearch",
            "replacementEngine",
            serde_json::json!("DuckDuckGo"),
        );
        let ctx = PluginContext::new(p.spec(), &cfg);
        let mut msg = serde_json::json!({
            "content": "Look up https://www.google.com/search?q=rust+lang&hl=en"
        });
        assert!(p.on_outgoing_message(&mut msg, &ctx));
        assert_eq!(
            msg["content"].as_str().unwrap(),
            "Look up https://duckduckgo.com/?q=rust%20lang"
        );

        // Custom search engine
        let mut cfg_custom = PhencordConfig::default();
        cfg_custom.set_plugin_setting(
            "replaceGoogleSearch",
            "replacementEngine",
            serde_json::json!("custom"),
        );
        cfg_custom.set_plugin_setting(
            "replaceGoogleSearch",
            "customEngineName",
            serde_json::json!("SearX"),
        );
        cfg_custom.set_plugin_setting(
            "replaceGoogleSearch",
            "customEngineURL",
            serde_json::json!("https://searx.example/search?q={query}&lang=en"),
        );
        let ctx_custom = PluginContext::new(p.spec(), &cfg_custom);
        let mut edited = "https://google.com/search?q=phencord".to_owned();
        assert!(p.on_edit_message(&mut edited, &ctx_custom));
        assert_eq!(edited, "https://searx.example/search?q=phencord&lang=en");
    }

    #[test]
    fn open_in_app_maps_enabled_apps_and_respects_toggles() {
        let list = plugins();
        let p = find_plugin(&list, "openInApp");

        let mut cfg = PhencordConfig::default();
        cfg.set_plugin_setting("openInApp", "steam", serde_json::json!(false));
        let ctx = PluginContext::new(p.spec(), &cfg);

        // Incoming messages and embed URLs must NEVER be rewritten to non-HTTP schemes.
        let original_content = concat!(
            "https://open.spotify.com/intl-en/track/4cOdK2wGLETKBW3PvgPWqT?si=abc ",
            "https://store.steampowered.com/app/620/Portal_2/ ",
            "https://store.epicgames.com/en-US/p/fortnite ",
            "https://tidal.com/browse/album/12345 ",
            "https://music.apple.com/us/album/test/999"
        );
        let original_embed_url =
            "https://open.spotify.com/intl-en/track/4cOdK2wGLETKBW3PvgPWqT?si=abc";
        let mut msg = serde_json::json!({
            "content": original_content,
            "embeds": [{ "url": original_embed_url }]
        });
        assert!(!p.on_incoming_message(&mut msg, &ctx));
        assert_eq!(msg["content"].as_str(), Some(original_content));
        assert_eq!(msg["embeds"][0]["url"].as_str(), Some(original_embed_url));

        // Direct link-open helper maps enabled apps and respects disabled toggles.
        assert_eq!(
            map_url_to_native_app_uri(
                "https://open.spotify.com/intl-en/track/4cOdK2wGLETKBW3PvgPWqT?si=abc",
                &ctx
            )
            .as_deref(),
            Some("spotify:track:4cOdK2wGLETKBW3PvgPWqT")
        );
        assert_eq!(
            map_url_to_native_app_uri("https://store.steampowered.com/app/620/Portal_2/", &ctx),
            None
        );
        assert_eq!(
            map_url_to_native_app_uri("https://store.epicgames.com/en-US/p/fortnite", &ctx)
                .as_deref(),
            Some("com.epicgames.launcher://store/p/fortnite")
        );
        assert_eq!(
            map_url_to_native_app_uri("https://tidal.com/browse/album/12345", &ctx).as_deref(),
            Some("tidal://album/12345")
        );
        assert_eq!(
            map_url_to_native_app_uri("https://music.apple.com/us/album/test/999", &ctx).as_deref(),
            Some("itmss://music.apple.com/us/album/test/999")
        );

        let cfg_all = PhencordConfig::default();
        let ctx_all = PluginContext::new(p.spec(), &cfg_all);
        assert_eq!(
            map_url_to_native_app_uri("https://store.steampowered.com/app/620/Portal_2/", &ctx_all)
                .as_deref(),
            Some("steam://openurl/https://store.steampowered.com/app/620/Portal_2/")
        );
    }

    #[test]
    fn fix_spotify_embeds_normalizes_urls_and_sets_volume() {
        let list = plugins();
        let p = find_plugin(&list, "fixSpotifyEmbeds.desktop");

        let mut cfg = PhencordConfig::default();
        cfg.set_plugin_setting("fixSpotifyEmbeds.desktop", "volume", serde_json::json!(15.0));
        let ctx = PluginContext::new(p.spec(), &cfg);

        let mut msg = serde_json::json!({
            "content": "Listen: https://open.spotify.com/intl-de/playlist/37i9dQZF1DXcBWIGoYBM5M?si=abc123",
            "embeds": [{
                "url": "https://open.spotify.com/intl-de/track/4cOdK2wGLETKBW3PvgPWqT?si=abc",
                "video": {
                    "url": "https://open.spotify.com/embed/track/4cOdK2wGLETKBW3PvgPWqT?utm_source=discord"
                }
            }]
        });
        assert!(p.on_incoming_message(&mut msg, &ctx));
        assert_eq!(
            msg["content"].as_str().unwrap(),
            "Listen: https://open.spotify.com/playlist/37i9dQZF1DXcBWIGoYBM5M"
        );
        assert_eq!(
            msg["embeds"][0]["url"].as_str().unwrap(),
            "https://open.spotify.com/track/4cOdK2wGLETKBW3PvgPWqT"
        );
        assert_eq!(
            msg["embeds"][0]["video"]["url"].as_str().unwrap(),
            "https://open.spotify.com/embed/track/4cOdK2wGLETKBW3PvgPWqT?phencord_volume=15"
        );
        let css = p.dynamic_css(&ctx).unwrap();
        assert!(css.contains("--phencord-spotify-embed-volume: 0.15;"));
    }

    #[test]
    fn auxiliary_plugins_cover_dearrow_translate_shiki_and_links() {
        let list = plugins();
        let cfg = PhencordConfig::default();

        // Dearrow replaces clickbait title & thumbnail
        let dearrow = find_plugin(&list, "dearrow");
        let d_ctx = PluginContext::new(dearrow.spec(), &cfg);
        let mut yt_msg = serde_json::json!({
            "embeds": [{
                "url": "https://www.youtube.com/watch?v=dQw4w9WgXcQ",
                "title": "YOU WON'T BELIEVE THIS!!!",
                "thumbnail": { "url": "https://i.ytimg.com/vi/dQw4w9WgXcQ/hqdefault.jpg" }
            }]
        });
        assert!(dearrow.on_incoming_message(&mut yt_msg, &d_ctx));
        assert_eq!(
            yt_msg["embeds"][0]["title"].as_str().unwrap(),
            "You Won't Believe This!"
        );
        assert_eq!(
            yt_msg["embeds"][0]["thumbnail"]["url"].as_str().unwrap(),
            "https://dearrow-thumb.ajay.app/api/v1/getThumbnail?videoID=dQw4w9WgXcQ"
        );

        // Translate /translate command works locally without network I/O and suppresses embed unfurling
        let translate = find_plugin(&list, "translate");
        let t_ctx = PluginContext::new(translate.spec(), &cfg);
        let mut tr_msg = serde_json::json!({ "content": "/translate es hello world" });
        assert!(translate.on_outgoing_message(&mut tr_msg, &t_ctx));
        assert_eq!(
            tr_msg["content"].as_str().unwrap(),
            "<https://translate.google.com/?sl=auto&tl=es&text=hello%20world&op=translate>"
        );

        // ShikiCodeblocks normalizes shorthand language aliases and outputs CSS
        let shiki = find_plugin(&list, "shikiCodeblocks.desktop");
        let s_ctx = PluginContext::new(shiki.spec(), &cfg);
        let mut code_msg = serde_json::json!({ "content": "```rs\nfn main() {}\n```" });
        assert!(shiki.on_incoming_message(&mut code_msg, &s_ctx));
        assert_eq!(
            code_msg["content"].as_str().unwrap(),
            "```rust\nfn main() {}\n```"
        );
        assert!(shiki.dynamic_css(&s_ctx).unwrap().contains("--shiki-bg:"));

        // DirectFileDownload upgrades media attachment links to direct cdn downloads
        let dfd = find_plugin(&list, "directFileDownload.desktop");
        let dfd_ctx = PluginContext::new(dfd.spec(), &cfg);
        let mut att_msg = serde_json::json!({
            "attachments": [{
                "url": "https://media.discordapp.net/attachments/1/2/archive.zip?ex=1&is=2&hm=3&width=100"
            }]
        });
        assert!(dfd.on_incoming_message(&mut att_msg, &dfd_ctx));
        assert_eq!(
            att_msg["attachments"][0]["url"].as_str().unwrap(),
            "https://cdn.discordapp.com/attachments/1/2/archive.zip?ex=1&is=2&hm=3"
        );

        // ImageLink preserves link text with space + ZWSP and never leaks signed CDN URLs into empty content
        let img_link = find_plugin(&list, "imageLink");
        let il_ctx = PluginContext::new(img_link.spec(), &cfg);
        let mut empty_img_msg = serde_json::json!({
            "content": "",
            "attachments": [{
                "content_type": "image/png",
                "url": "https://cdn.discordapp.com/attachments/1/2/pic.png?ex=1&is=2&hm=secret"
            }]
        });
        assert!(!img_link.on_incoming_message(&mut empty_img_msg, &il_ctx));
        assert_eq!(empty_img_msg["content"].as_str().unwrap(), "");

        let mut img_msg = serde_json::json!({
            "content": "https://example.com/pic.png",
            "embeds": [{
                "type": "image",
                "url": "https://example.com/pic.png"
            }]
        });
        assert!(img_link.on_incoming_message(&mut img_msg, &il_ctx));
        assert_eq!(
            img_msg["content"].as_str().unwrap(),
            "https://example.com/pic.png \u{200b}"
        );

        // GifProviderSwitcher rewrites Klipy search links to Tenor (default)
        let gif = find_plugin(&list, "gifProviderSwitcher");
        let gif_ctx = PluginContext::new(gif.spec(), &cfg);
        let mut gif_msg = serde_json::json!({ "content": "https://klipy.com/search?q=happy+cat" });
        assert!(gif.on_outgoing_message(&mut gif_msg, &gif_ctx));
        assert_eq!(
            gif_msg["content"].as_str().unwrap(),
            "https://tenor.com/search/happy-cat-gifs"
        );

        // ReverseImageSearch expands /ris command
        let ris = find_plugin(&list, "reverseImageSearch");
        let ris_ctx = PluginContext::new(ris.spec(), &cfg);
        let mut ris_msg =
            serde_json::json!({ "content": "/ris saucenao https://example.com/art.png" });
        assert!(ris.on_outgoing_message(&mut ris_msg, &ris_ctx));
        assert_eq!(
            ris_msg["content"].as_str().unwrap(),
            "https://saucenao.com/search.php?url=https%3A%2F%2Fexample.com%2Fart.png"
        );

        // ReviewDB expands /reviewdb <snowflake> and builds CSS
        let rdb = find_plugin(&list, "reviewDB");
        let rdb_ctx = PluginContext::new(rdb.spec(), &cfg);
        let mut rdb_msg = serde_json::json!({ "content": "/reviewdb 123456789012345678" });
        assert!(rdb.on_outgoing_message(&mut rdb_msg, &rdb_ctx));
        assert_eq!(
            rdb_msg["content"].as_str().unwrap(),
            "https://manti.vendicated.dev/api/reviewdb/users/123456789012345678/reviews"
        );
        assert!(rdb.dynamic_css(&rdb_ctx).unwrap().contains(".vc-rdb-view"));

        // AlwaysTrust clears untrusted/suspicious flags & generates CSS
        let trust = find_plugin(&list, "alwaysTrust");
        let tr_ctx = PluginContext::new(trust.spec(), &cfg);
        let mut untrusted_msg = serde_json::json!({
            "embeds": [{ "url": "https://example.org", "untrusted": true }],
            "attachments": [{ "url": "https://cdn.discordapp.com/attachments/1/2/a.bin", "suspicious": true }]
        });
        assert!(trust.on_incoming_message(&mut untrusted_msg, &tr_ctx));
        assert!(untrusted_msg["embeds"][0].get("untrusted").is_none());
        assert!(untrusted_msg["attachments"][0].get("suspicious").is_none());

        // Decor, USRBG, and oneko dynamic CSS
        let mut cfg_decor = PhencordConfig::default();
        cfg_decor.set_plugin_setting("decor", "changeDecoration", serde_json::json!("cat_ears"));
        let decor = find_plugin(&list, "decor");
        let dec_ctx = PluginContext::new(decor.spec(), &cfg_decor);
        assert!(
            decor
                .dynamic_css(&dec_ctx)
                .unwrap()
                .contains("https://cdn.decor.fieryflames.dev/cat_ears.png")
        );

        let usrbg = find_plugin(&list, "usrbg");
        let usrbg_ctx = PluginContext::new(usrbg.spec(), &cfg);
        assert!(
            usrbg
                .dynamic_css(&usrbg_ctx)
                .unwrap()
                .contains("voiceCallTile")
        );

        let oneko = find_plugin(&list, "oneko");
        let oneko_ctx = PluginContext::new(oneko.spec(), &cfg);
        assert!(oneko.dynamic_css(&oneko_ctx).unwrap().contains("#oneko"));
    }

    #[test]
    fn decor_and_usrbg_use_bounded_ram_cache_without_corrupting_wire_json() {
        let _theme_guard = crate::plugins::api::THEME_TEST_LOCK
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let cfg = PhencordConfig::default();

        // Decor: tracks user decoration in RAM + CSS without mutating Discord wire JSON
        let decor = DecorPlugin::new();
        let dec_ctx = PluginContext::new(decor.spec(), &cfg);
        decor.hydrate_users(&serde_json::json!({
            "users": {
                "123456789012345678": "cat_ears"
            }
        }));
        let mut msg = serde_json::json!({
            "id": "100000000000000001",
            "author": { "id": "123456789012345678", "username": "Alice", "avatar": null }
        });
        assert!(!decor.on_incoming_message(&mut msg, &dec_ctx));
        assert!(
            msg["author"].get("avatar_decoration_data").is_none(),
            "Decor must never inject non-numeric sku_id into avatar_decoration_data"
        );
        assert_eq!(
            decor.decoration_url_for_user("123456789012345678").as_deref(),
            Some("https://cdn.decor.fieryflames.dev/cat_ears.png")
        );
        let dec_css = decor.dynamic_css(&dec_ctx).expect("decor CSS expected");
        assert!(dec_css.contains("[data-user-id=\"123456789012345678\"]"));
        assert!(dec_css.contains("https://cdn.decor.fieryflames.dev/cat_ears.png"));

        decor.on_disable(&dec_ctx);
        assert!(decor.decoration_url_for_user("123456789012345678").is_none());
        assert!(decor.dynamic_css(&dec_ctx).is_none());

        // USRBG: resolves cached banner URL from RAM and clears cleanly on disable
        let usrbg = UsrbgPlugin::new();
        let usrbg_ctx = PluginContext::new(usrbg.spec(), &cfg);
        usrbg.hydrate_users(&serde_json::json!({
            "users": {
                "123456789012345678": "etag42"
            }
        }));
        let mut umsg = serde_json::json!({
            "id": "100000000000000002",
            "author": { "id": "123456789012345678", "username": "Alice", "avatar": null }
        });
        assert!(usrbg.on_incoming_message(&mut umsg, &usrbg_ctx));
        assert_eq!(
            umsg["author"]["usrbg_banner_url"].as_str(),
            Some("https://usrbg.is-hardly.online/usrbg/v2/123456789012345678?etag42")
        );

        usrbg.on_disable(&usrbg_ctx);
        let mut umsg2 = serde_json::json!({
            "id": "100000000000000003",
            "author": { "id": "123456789012345678", "username": "Alice", "avatar": null }
        });
        assert!(!usrbg.on_incoming_message(&mut umsg2, &usrbg_ctx));
        assert!(umsg2["author"].get("usrbg_banner_url").is_none());

        // BoundedUserMap evicts oldest entries beyond capacity
        let mut map = BoundedUserMap::default();
        for i in 0..(USER_ASSET_CACHE_CAPACITY + 8) {
            map.insert(format!("u_{i}"), format!("v_{i}"));
        }
        assert_eq!(map.entries.len(), USER_ASSET_CACHE_CAPACITY);
        assert!(map.get("u_0").is_none());
        assert_eq!(
            map.get(&format!("u_{}", USER_ASSET_CACHE_CAPACITY + 7)),
            Some(format!("v_{}", USER_ASSET_CACHE_CAPACITY + 7).as_str())
        );
    }

    #[test]
    fn parse_http_url_rejects_backslash_authority_userinfo_and_unsafe_hosts() {
        assert!(parse_http_url("https://discord.com\\@evil.com/path").is_none());
        assert!(parse_http_url("https://evil.com\\path").is_none());
        assert!(parse_http_url("https://user:pass@example.com/path").is_none());
        assert!(parse_http_url("https://discord.com@evil.com/path").is_none());
        assert!(parse_http_url("https://example.com/\"quote\"").is_none());
        assert!(parse_http_url("https://example.com/bad\nline").is_none());
        assert!(parse_http_url("https://example.com/ok?a=1#frag").is_some());

        // Strict host allowlists prevent subdomain/lookalike bypasses.
        assert!(!is_amazon_host("console.aws.amazon.com"));
        assert!(!is_amazon_host("amazon.evil.com"));
        assert!(is_amazon_host("www.amazon.co.uk"));

        assert!(!is_google_host("google.evil.com"));
        assert!(is_google_host("www.google.co.jp"));
    }
}
