//! WhoReacted plugin.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Mutex, PoisonError};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::plugins::api::{HookCaps, NativePlugin, PluginContext, PluginSpec, SettingDef, SettingKind};

use super::helpers::{is_snowflake, is_valid_avatar_hash, json_str_id, truncate_utf8_bytes};

const WHO_REACTED_CACHE_CAPACITY: usize = 512;
const WHO_REACTED_MAX_REACTORS_PER_ENTRY: usize = 25;

// ===========================================================================
// 17. WhoReacted
// ===========================================================================

static WHO_REACTED_SETTINGS: &[SettingDef] = &[SettingDef {
    key: "clickableAvatars",
    label: "Clickable Avatars",
    description: "While this is enabled, clicking a reacting user's avatar will open their profile instead of adding the reaction",
    kind: SettingKind::Bool { default: true },
    requires_restart: true,
}];

static WHO_REACTED_SPEC: PluginSpec = PluginSpec {
    id: "whoReacted",
    name: "WhoReacted",
    description: "Renders the avatars of users who reacted to a message",
    authors: &["aerosstube"],
    tags: &["Reactions", "Chat", "Appearance"],
    required: false,
    hidden: false,
    requires_restart: false,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps(HookCaps::INCOMING_MESSAGE.0 | HookCaps::DYNAMIC_THEME.0),
    settings: WHO_REACTED_SETTINGS,
};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct ReactorAvatar {
    user_id: String,
    pub(super) username: String,
    pub(super) avatar_url: String,
}

#[derive(Default)]
pub(super) struct WhoReactedCache {
    pub(super) reactors: HashMap<(String, String), Vec<ReactorAvatar>>,
    order: VecDeque<(String, String)>,
}

impl WhoReactedCache {
    fn clear(&mut self) {
        self.reactors.clear();
        self.order.clear();
    }

    fn record(&mut self, msg_id: String, emoji_key: String, mut avatars: Vec<ReactorAvatar>) {
        if avatars.is_empty() {
            return;
        }
        avatars.truncate(WHO_REACTED_MAX_REACTORS_PER_ENTRY);
        let key = (msg_id, emoji_key);
        if !self.reactors.contains_key(&key) {
            self.order.push_back(key.clone());
            while self.order.len() > WHO_REACTED_CACHE_CAPACITY {
                if let Some(evicted) = self.order.pop_front() {
                    self.reactors.remove(&evicted);
                }
            }
        }
        self.reactors.insert(key, avatars);
    }

    #[cfg(test)]
    pub(super) fn get(&self, msg_id: &str, emoji_key: &str) -> Option<&[ReactorAvatar]> {
        self.reactors
            .get(&(msg_id.to_owned(), emoji_key.to_owned()))
            .map(Vec::as_slice)
    }
}

fn discord_avatar_url(user_id: &str, avatar_hash: Option<&str>) -> String {
    if is_snowflake(user_id) {
        if let Some(hash) = avatar_hash.filter(|h| is_valid_avatar_hash(h)) {
            let ext = if hash.starts_with("a_") { "gif" } else { "webp" };
            return format!("https://cdn.discordapp.com/avatars/{user_id}/{hash}.{ext}?size=32");
        }
    }
    let raw_id: u64 = user_id.parse().unwrap_or(0);
    let idx = (raw_id >> 22) % 6;
    format!("https://cdn.discordapp.com/embed/avatars/{idx}.png")
}

fn extract_reactors_from_reaction(reaction: &Value) -> Vec<ReactorAvatar> {
    let mut out = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for field in ["users", "reactors"] {
        if let Some(arr) = reaction.get(field).and_then(Value::as_array) {
            for u in arr {
                if out.len() >= WHO_REACTED_MAX_REACTORS_PER_ENTRY {
                    return out;
                }
                if let Some(uid) = u.get("id").and_then(json_str_id) {
                    if !is_snowflake(&uid) || !seen.insert(uid.clone()) {
                        continue;
                    }
                    let username = truncate_utf8_bytes(
                        u.get("global_name")
                            .and_then(Value::as_str)
                            .filter(|s| !s.is_empty())
                            .or_else(|| u.get("username").and_then(Value::as_str))
                            .unwrap_or("User"),
                        64,
                    );
                    let avatar_hash = u.get("avatar").and_then(Value::as_str);
                    out.push(ReactorAvatar {
                        avatar_url: discord_avatar_url(&uid, avatar_hash),
                        user_id: uid,
                        username,
                    });
                }
            }
        }
    }
    out
}

pub(super) struct WhoReactedPlugin {
    pub(super) cache: Mutex<WhoReactedCache>,
}

impl WhoReactedPlugin {
    pub(super) fn new() -> Self {
        Self {
            cache: Mutex::new(WhoReactedCache::default()),
        }
    }
}

impl NativePlugin for WhoReactedPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &WHO_REACTED_SPEC
    }

    fn on_disable(&self, ctx: &PluginContext<'_>) {
        {
            let mut cache = self.cache.lock().unwrap_or_else(PoisonError::into_inner);
            cache.clear();
        }
        ctx.clear_css();
        ctx.clear_semantic_tokens();
    }

    fn dynamic_css(&self, ctx: &PluginContext<'_>) -> Option<String> {
        let clickable = ctx.bool("clickableAvatars");
        let (cursor, pointer_events) = if clickable {
            ("pointer", "auto")
        } else {
            ("default", "none")
        };
        Some(format!(
            ".vc-reactors {{ display: inline-flex; align-items: center; margin-left: 4px; }}\n\
             .vc-reactor-avatar {{\n\
               width: 16px;\n\
               height: 16px;\n\
               border-radius: 50%;\n\
               margin-left: -4px;\n\
               border: 1px solid var(--background-primary, #313338);\n\
               cursor: {cursor};\n\
               pointer-events: {pointer_events};\n\
             }}\n\
             .vc-reactor-avatar:first-child {{ margin-left: 0; }}"
        ))
    }

    fn on_incoming_message(&self, msg: &mut Value, _ctx: &PluginContext<'_>) -> bool {
        let Some(msg_id) = msg.get("id").and_then(json_str_id) else {
            return false;
        };
        let Some(reactions) = msg.get("reactions").and_then(Value::as_array) else {
            return false;
        };
        if reactions.is_empty() {
            return false;
        }

        let mut cache = self.cache.lock().unwrap_or_else(PoisonError::into_inner);
        for reaction in reactions {
            let emoji_key = reaction
                .get("emoji")
                .and_then(|e| {
                    e.get("id")
                        .and_then(json_str_id)
                        .or_else(|| e.get("name").and_then(Value::as_str).map(str::to_owned))
                })
                .unwrap_or_else(|| "unknown".to_owned());

            let extracted = extract_reactors_from_reaction(reaction);
            if !extracted.is_empty() {
                cache.record(msg_id.clone(), emoji_key, extracted);
            }
        }

        // Cache-only: never inject unread `_phencord_who_reacted` keys into wire JSON.
        false
    }
}
