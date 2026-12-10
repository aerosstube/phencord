//! ValidReply and ValidUser plugins.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Mutex, PoisonError};

use serde_json::Value;

use crate::plugins::api::{
    transform_outside_code, HookCaps, NativePlugin, PluginContext, PluginSpec,
};

use super::helpers::{is_snowflake, json_str_id};

const VALID_REPLY_CACHE_CAPACITY: usize = 512;
const VALID_REPLY_MAX_ENTRY_BYTES: usize = 8192;
const VALID_USER_CACHE_CAPACITY: usize = 2048;
const VALID_USER_MAX_ENTRY_BYTES: usize = 2048;

// ===========================================================================
// 15. ValidReply
// ===========================================================================

static VALID_REPLY_SPEC: PluginSpec = PluginSpec {
    id: "validReply",
    name: "ValidReply",
    description: "Fixes \"Message could not be loaded\" upon hovering over the reply",
    authors: &["aerosstube"],
    tags: &["Chat", "Utility"],
    required: false,
    hidden: false,
    requires_restart: false,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps(HookCaps::INCOMING_MESSAGE.0 | HookCaps::LOCAL_STORE.0),
    settings: &[],
};

fn is_complete_discord_user(u: &Value) -> bool {
    let Some(obj) = u.as_object() else {
        return false;
    };
    let has_id = obj
        .get("id")
        .and_then(json_str_id)
        .is_some_and(|id| !id.is_empty() && id != "0");
    let has_name = obj
        .get("username")
        .and_then(Value::as_str)
        .is_some_and(|s| !s.is_empty() && !s.eq_ignore_ascii_case("unknown-user"));
    let has_avatar = obj.contains_key("avatar");
    has_id && has_name && has_avatar
}

fn is_complete_discord_message(msg: &Value) -> bool {
    let Some(obj) = msg.as_object() else {
        return false;
    };
    let has_id = obj
        .get("id")
        .and_then(json_str_id)
        .is_some_and(|id| !id.is_empty() && id != "0");
    let has_channel = obj
        .get("channel_id")
        .and_then(json_str_id)
        .is_some_and(|cid| !cid.is_empty() && cid != "0");
    let has_author = obj.get("author").is_some_and(is_complete_discord_user);
    let has_content = obj.get("content").is_some_and(Value::is_string);
    let has_timestamp = obj
        .get("timestamp")
        .and_then(Value::as_str)
        .is_some_and(|s| !s.is_empty());
    let has_required_flags = obj.get("tts").is_some_and(Value::is_boolean)
        && obj.get("mention_everyone").is_some_and(Value::is_boolean)
        && obj.get("pinned").is_some_and(Value::is_boolean);
    has_id
        && has_channel
        && has_author
        && has_content
        && has_timestamp
        && has_required_flags
}

#[derive(Default)]
pub(super) struct ValidReplyCache {
    pub(super) messages: HashMap<(String, String), Value>,
    order: VecDeque<(String, String)>,
}

impl ValidReplyCache {
    fn clear(&mut self) {
        self.messages.clear();
        self.order.clear();
    }

    fn record_message(&mut self, msg: &Value) {
        if !is_complete_discord_message(msg) {
            return;
        }
        let Some(obj) = msg.as_object() else {
            return;
        };
        let (Some(cid), Some(mid)) = (
            obj.get("channel_id").and_then(json_str_id),
            obj.get("id").and_then(json_str_id),
        ) else {
            return;
        };
        // Clone the genuine Discord message verbatim (preserving all required wire fields
        // like `tts`, `mention_everyone`, `pinned`, `author.avatar`, etc.), stripping only
        // nested `referenced_message` to prevent unbounded recursive nesting.
        let mut snapshot_obj = obj.clone();
        snapshot_obj.remove("referenced_message");
        let snapshot = Value::Object(snapshot_obj);
        if serde_json::to_vec(&snapshot).is_ok_and(|b| b.len() > VALID_REPLY_MAX_ENTRY_BYTES) {
            return;
        }

        let key = (cid, mid);
        if !self.messages.contains_key(&key) {
            self.order.push_back(key.clone());
            while self.order.len() > VALID_REPLY_CACHE_CAPACITY {
                if let Some(evicted) = self.order.pop_front() {
                    self.messages.remove(&evicted);
                }
            }
        }
        self.messages.insert(key, snapshot);
    }

    fn get(&self, channel_id: &str, message_id: &str) -> Option<Value> {
        self.messages
            .get(&(channel_id.to_owned(), message_id.to_owned()))
            .cloned()
    }
}

pub(super) struct ValidReplyPlugin {
    pub(super) cache: Mutex<ValidReplyCache>,
}

impl ValidReplyPlugin {
    pub(super) fn new() -> Self {
        Self {
            cache: Mutex::new(ValidReplyCache::default()),
        }
    }
}

impl NativePlugin for ValidReplyPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &VALID_REPLY_SPEC
    }

    fn on_disable(&self, ctx: &PluginContext<'_>) {
        {
            let mut cache = self.cache.lock().unwrap_or_else(PoisonError::into_inner);
            cache.clear();
        }
        ctx.clear_css();
        ctx.clear_semantic_tokens();
    }

    fn on_incoming_message(&self, msg: &mut Value, _ctx: &PluginContext<'_>) -> bool {
        {
            let mut cache = self.cache.lock().unwrap_or_else(PoisonError::into_inner);
            cache.record_message(msg);
            if let Some(ref_msg) = msg.get("referenced_message").filter(|v| v.is_object()) {
                cache.record_message(ref_msg);
            }
        }

        let Some(mref) = msg.get("message_reference").and_then(Value::as_object) else {
            return false;
        };
        let Some(ref_mid) = mref
            .get("message_id")
            .and_then(json_str_id)
            .filter(|id| !id.is_empty() && id != "0")
        else {
            return false;
        };
        let Some(ref_cid) = mref
            .get("channel_id")
            .and_then(json_str_id)
            .or_else(|| msg.get("channel_id").and_then(json_str_id))
            .filter(|cid| !cid.is_empty() && cid != "0")
        else {
            return false;
        };

        // Explicit `referenced_message: null` means the original message was deleted;
        // only hydrate when the field is absent or incomplete.
        let needs_hydration = match msg.get("referenced_message") {
            None => true,
            Some(Value::Null) => false,
            Some(ref_val) => !is_complete_discord_message(ref_val),
        };
        if !needs_hydration {
            return false;
        }

        // Only hydrate from a genuine cached real message; NEVER fabricate synthetic stubs.
        let cached = {
            let cache = self.cache.lock().unwrap_or_else(PoisonError::into_inner);
            cache.get(&ref_cid, &ref_mid)
        };
        let Some(resolved) = cached else {
            return false;
        };
        if let Some(obj) = msg.as_object_mut() {
            obj.insert("referenced_message".to_owned(), resolved);
            return true;
        }
        false
    }
}

// ===========================================================================
// 16. ValidUser
// ===========================================================================

static VALID_USER_SPEC: PluginSpec = PluginSpec {
    id: "validUser",
    name: "ValidUser",
    description: "Fix mentions for unknown users showing up as '@unknown-user' (hover over a mention to fix it)",
    authors: &["aerosstube"],
    tags: &["Chat", "Utility"],
    required: false,
    hidden: false,
    requires_restart: false,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps(HookCaps::INCOMING_MESSAGE.0 | HookCaps::LOCAL_STORE.0),
    settings: &[],
};

#[derive(Default)]
pub(super) struct ValidUserCache {
    pub(super) users: HashMap<String, Value>,
    order: VecDeque<String>,
}

impl ValidUserCache {
    fn clear(&mut self) {
        self.users.clear();
        self.order.clear();
    }

    fn is_valid_user_obj(u: &Value) -> bool {
        is_complete_discord_user(u)
    }

    fn record_user(&mut self, u: &Value) {
        if !Self::is_valid_user_obj(u) {
            return;
        }
        if serde_json::to_vec(u).is_ok_and(|b| b.len() > VALID_USER_MAX_ENTRY_BYTES) {
            return;
        }
        let Some(id) = u.get("id").and_then(json_str_id) else {
            return;
        };
        if !self.users.contains_key(&id) {
            self.order.push_back(id.clone());
            while self.order.len() > VALID_USER_CACHE_CAPACITY {
                if let Some(evicted) = self.order.pop_front() {
                    self.users.remove(&evicted);
                }
            }
        }
        self.users.insert(id, u.clone());
    }

    fn get(&self, id: &str) -> Option<Value> {
        self.users.get(id).cloned()
    }
}

fn extract_user_mention_ids(content: &str) -> Vec<String> {
    if !content.contains("<@") {
        return Vec::new();
    }
    let mut ids = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let _ = transform_outside_code(content, |chunk| {
        let mut rest = chunk;
        while let Some(pos) = rest.find("<@") {
            let tail = &rest[pos..];
            let after_prefix = tail
                .strip_prefix("<@!")
                .or_else(|| tail.strip_prefix("<@"))
                .unwrap_or("");
            let Some(rel_end) = after_prefix.find('>') else {
                break;
            };
            let candidate = &after_prefix[..rel_end];
            if is_snowflake(candidate) && seen.insert(candidate.to_owned()) {
                ids.push(candidate.to_owned());
            }
            rest = &after_prefix[rel_end + 1..];
        }
        String::new()
    });
    ids
}

pub(super) struct ValidUserPlugin {
    pub(super) cache: Mutex<ValidUserCache>,
}

impl ValidUserPlugin {
    pub(super) fn new() -> Self {
        Self {
            cache: Mutex::new(ValidUserCache::default()),
        }
    }
}

impl NativePlugin for ValidUserPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &VALID_USER_SPEC
    }

    fn on_disable(&self, ctx: &PluginContext<'_>) {
        {
            let mut cache = self.cache.lock().unwrap_or_else(PoisonError::into_inner);
            cache.clear();
        }
        ctx.clear_css();
        ctx.clear_semantic_tokens();
    }

    fn on_incoming_message(&self, msg: &mut Value, _ctx: &PluginContext<'_>) -> bool {
        // Harvest all genuine complete user objects seen in this payload.
        {
            let mut cache = self.cache.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(author) = msg.get("author") {
                cache.record_user(author);
            }
            if let Some(mentions) = msg.get("mentions").and_then(Value::as_array) {
                for m in mentions {
                    cache.record_user(m);
                }
            }
            if let Some(ref_msg) = msg.get("referenced_message") {
                if let Some(author) = ref_msg.get("author") {
                    cache.record_user(author);
                }
                if let Some(mentions) = ref_msg.get("mentions").and_then(Value::as_array) {
                    for m in mentions {
                        cache.record_user(m);
                    }
                }
            }
        }

        let mut modified = false;

        // Repair broken author object ONLY when a genuine cached user exists.
        if let Some(author) = msg.get("author") {
            if !ValidUserCache::is_valid_user_obj(author) {
                if let Some(aid) = author.get("id").and_then(json_str_id) {
                    let replacement = {
                        let cache = self.cache.lock().unwrap_or_else(PoisonError::into_inner);
                        cache.get(&aid)
                    };
                    if let (Some(user_obj), Some(obj)) = (replacement, msg.as_object_mut()) {
                        obj.insert("author".to_owned(), user_obj);
                        modified = true;
                    }
                }
            }
        }

        // Validate and hydrate `<@user_id>` mentions ONLY from genuine cached real users.
        let content = msg
            .get("content")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        let mentioned_ids = extract_user_mention_ids(&content);
        if mentioned_ids.is_empty() {
            return modified;
        }

        let cache = self.cache.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(obj) = msg.as_object_mut() else {
            return modified;
        };

        let mut present_ids = HashSet::new();
        if let Some(mentions_arr) = obj.get_mut("mentions").and_then(Value::as_array_mut) {
            for entry in mentions_arr.iter_mut() {
                if let Some(uid) = entry.get("id").and_then(json_str_id) {
                    present_ids.insert(uid.clone());
                    if !ValidUserCache::is_valid_user_obj(entry) {
                        if let Some(cached_user) = cache.get(&uid) {
                            *entry = cached_user;
                            modified = true;
                        }
                    }
                }
            }
        }

        let mut to_append = Vec::new();
        for uid in mentioned_ids {
            if !present_ids.contains(&uid) {
                if let Some(user_obj) = cache.get(&uid) {
                    present_ids.insert(uid);
                    to_append.push(user_obj);
                }
            }
        }

        if !to_append.is_empty() {
            let mentions_val = obj
                .entry("mentions".to_owned())
                .or_insert_with(|| Value::Array(Vec::new()));
            if let Some(mentions_arr) = mentions_val.as_array_mut() {
                mentions_arr.extend(to_append);
                modified = true;
            }
        }

        modified
    }
}
