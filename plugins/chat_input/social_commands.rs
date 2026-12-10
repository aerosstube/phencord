use std::sync::{LazyLock, PoisonError, RwLock};

use serde_json::Value;

use crate::plugins::api::{
    HookCaps, NativePlugin, PluginContext, PluginSpec, mutate_json_content,
};

use super::helpers::{is_snowflake, random_alnum};

static FRIEND_INVITES_CACHE: LazyLock<RwLock<Vec<String>>> =
    LazyLock::new(|| RwLock::new(Vec::new()));

const MAX_FRIEND_INVITES: usize = 64;
const MAX_FRIEND_INVITE_CODE_LEN: usize = 32;

// ---------------------------------------------------------------------------
// 10. FriendInvites
// ---------------------------------------------------------------------------

pub(super) struct FriendInvites;

static FRIEND_INVITES_SPEC: PluginSpec = PluginSpec {
    id: "friendInvites",
    name: "FriendInvites",
    description: "Create and manage friend invite links via slash commands (/create friend invite, /view friend invites, /revoke friend invites).",
    authors: &["aerosstube"],
    tags: &["Friends", "Commands"],
    required: false,
    hidden: false,
    requires_restart: false,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps(
        HookCaps::OUTGOING_MESSAGE.0 | HookCaps::LOCAL_STORE.0 | HookCaps::NOTIFICATIONS.0,
    ),
    settings: &[],
};

impl NativePlugin for FriendInvites {
    fn spec(&self) -> &'static PluginSpec {
        &FRIEND_INVITES_SPEC
    }

    fn on_enable(&self, ctx: &PluginContext<'_>) {
        let stored = ctx.load_store();
        let list: Vec<String> = stored
            .get("invites")
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| v.as_str().map(str::to_owned))
                    .take(MAX_FRIEND_INVITES)
                    .collect()
            })
            .unwrap_or_default();
        *FRIEND_INVITES_CACHE
            .write()
            .unwrap_or_else(PoisonError::into_inner) = list;
        self.sync_theme(ctx);
    }

    fn on_disable(&self, ctx: &PluginContext<'_>) {
        FRIEND_INVITES_CACHE
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
        ctx.clear_css();
        ctx.clear_semantic_tokens();
    }

    fn on_outgoing_message(&self, msg: &mut Value, _ctx: &PluginContext<'_>) -> bool {
        let Some(raw) = msg.get("content").and_then(|v| v.as_str()) else {
            return false;
        };
        let trimmed = raw.trim();
        if !trimmed.starts_with('/') {
            return false;
        }
        let lower = trimmed.to_ascii_lowercase();

        if lower == "/create friend invite" || lower.starts_with("/create friend invite ") {
            let custom_code: Option<String> = trimmed
                .get("/create friend invite".len()..)
                .map(|s| {
                    s.trim()
                        .chars()
                        .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
                        .take(MAX_FRIEND_INVITE_CODE_LEN)
                        .collect::<String>()
                })
                .filter(|s| !s.is_empty());
            let code = custom_code.unwrap_or_else(|| random_alnum(8));
            let link = format!("https://discord.gg/{code}");
            {
                let mut cache = FRIEND_INVITES_CACHE
                    .write()
                    .unwrap_or_else(PoisonError::into_inner);
                if !cache.contains(&link) {
                    if cache.len() >= MAX_FRIEND_INVITES {
                        cache.remove(0);
                    }
                    cache.push(link.clone());
                }
            }
            return mutate_json_content(msg, |_| Some(link.clone()));
        }

        if lower == "/view friend invites" {
            return false;
        }

        if lower == "/revoke friend invites" {
            FRIEND_INVITES_CACHE
                .write()
                .unwrap_or_else(PoisonError::into_inner)
                .clear();
            return false;
        }

        false
    }
}

// ---------------------------------------------------------------------------
// 19. petpet
// ---------------------------------------------------------------------------

pub(super) struct Petpet;

static PETPET_SPEC: PluginSpec = PluginSpec {
    id: "petpet",
    name: "petpet",
    description: "Adds a /petpet slash command to create headpet gifs from any image",
    authors: &["aerosstube"],
    tags: &["Fun", "Commands"],
    required: false,
    hidden: false,
    requires_restart: false,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps::OUTGOING_MESSAGE,
    settings: &[],
};

impl NativePlugin for Petpet {
    fn spec(&self) -> &'static PluginSpec {
        &PETPET_SPEC
    }

    fn on_outgoing_message(&self, msg: &mut Value, _ctx: &PluginContext<'_>) -> bool {
        mutate_json_content(msg, |c| {
            let trimmed = c.trim();
            if trimmed.eq_ignore_ascii_case("/petpet") {
                return Some("*pats* 🫳".to_owned());
            }
            let target = trimmed.strip_prefix("/petpet ")?.trim();
            if target.is_empty() {
                return Some("*pats* 🫳".to_owned());
            }
            if target.starts_with("http://") || target.starts_with("https://") {
                Some(format!("*petpet* 🫳 {target}"))
            } else {
                Some(format!("*pats {target}* 🫳"))
            }
        })
    }
}

// ---------------------------------------------------------------------------
// 20. QuickMention
// ---------------------------------------------------------------------------

pub(super) struct QuickMention;

static QUICK_MENTION_SPEC: PluginSpec = PluginSpec {
    id: "quickMention",
    name: "QuickMention",
    description: "Adds a quick mention button to the message actions bar",
    authors: &["aerosstube"],
    tags: &["Chat", "Shortcuts"],
    required: false,
    hidden: false,
    requires_restart: false,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps(HookCaps::OUTGOING_MESSAGE.0 | HookCaps::DYNAMIC_THEME.0),
    settings: &[],
};

impl NativePlugin for QuickMention {
    fn spec(&self) -> &'static PluginSpec {
        &QUICK_MENTION_SPEC
    }

    fn dynamic_css(&self, _ctx: &PluginContext<'_>) -> Option<String> {
        Some(
            ":root { --vc-quick-mention: 1; }\n\
             .vc-quick-mention-btn { display: inline-flex; align-items: center; cursor: pointer; }\n"
                .to_owned(),
        )
    }

    fn on_outgoing_message(&self, msg: &mut Value, _ctx: &PluginContext<'_>) -> bool {
        mutate_json_content(msg, |c| {
            let trimmed = c.trim();
            let rest = trimmed.strip_prefix("/mention ")?.trim();
            let (id, trailing) = match rest.find(char::is_whitespace) {
                Some(pos) => (&rest[..pos], rest[pos..].trim()),
                None => (rest, ""),
            };
            if !is_snowflake(id) {
                return None;
            }
            if trailing.is_empty() {
                Some(format!("<@{id}>"))
            } else {
                Some(format!("<@{id}> {trailing}"))
            }
        })
    }
}
