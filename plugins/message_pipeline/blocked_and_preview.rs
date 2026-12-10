//! NoBlockedMessages, NoUnblockToJump, and PreviewMessage plugins.

use std::collections::HashSet;
use std::sync::{Mutex, PoisonError};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::plugins::api::{
    parse_id_list, transform_outside_code, HookCaps, NativePlugin, PluginContext, PluginSpec,
    SettingDef, SettingKind,
};

use super::helpers::{
    clear_u64_flag_field, is_blocked_message_flag, is_ignored_message_flag, is_snowflake,
    json_str_id, msg_author_id, set_u64_flag_field, MSG_FLAG_SPAM_COLLAPSE,
    MSG_FLAG_SUPPRESS_NOTIFICATIONS,
};

// ===========================================================================
// 6. NoBlockedMessages
// ===========================================================================

static NO_BLOCKED_MESSAGES_SETTINGS: &[SettingDef] = &[
    SettingDef {
        key: "ignoreMessages",
        label: "Ignore Messages",
        description: "Completely ignores incoming messages from blocked and ignored (if enabled) users",
        kind: SettingKind::Bool { default: false },
        requires_restart: true,
    },
    SettingDef {
        key: "applyToIgnoredUsers",
        label: "Apply To Ignored Users",
        description: "Additionally apply to 'ignored' users",
        kind: SettingKind::Bool { default: true },
        requires_restart: false,
    },
];

static NO_BLOCKED_MESSAGES_SPEC: PluginSpec = PluginSpec {
    id: "noBlockedMessages",
    name: "NoBlockedMessages",
    description: "Hides all blocked/ignored messages from chat completely",
    authors: &["aerosstube"],
    tags: &["Accessibility", "Chat"],
    required: false,
    hidden: false,
    requires_restart: false,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps(
        HookCaps::INCOMING_MESSAGE.0 | HookCaps::DYNAMIC_THEME.0 | HookCaps::LOCAL_STORE.0,
    ),
    settings: NO_BLOCKED_MESSAGES_SETTINGS,
};

#[derive(Default)]
pub(super) struct BlockedUsersStore {
    pub(super) blocked_ids: HashSet<String>,
    pub(super) ignored_ids: HashSet<String>,
}

pub(super) struct NoBlockedMessagesPlugin {
    pub(super) store: Mutex<BlockedUsersStore>,
}

impl NoBlockedMessagesPlugin {
    pub(super) fn new() -> Self {
        Self {
            store: Mutex::new(BlockedUsersStore::default()),
        }
    }

    #[cfg(test)]
    pub(super) fn add_blocked_id(&self, id: &str) {
        let mut st = self.store.lock().unwrap_or_else(PoisonError::into_inner);
        st.blocked_ids.insert(id.to_owned());
    }

    #[cfg(test)]
    pub(super) fn add_ignored_id(&self, id: &str) {
        let mut st = self.store.lock().unwrap_or_else(PoisonError::into_inner);
        st.ignored_ids.insert(id.to_owned());
    }

    fn classify_message(&self, msg: &Value, ctx: &PluginContext<'_>) -> (bool, bool) {
        let mut is_blocked = is_blocked_message_flag(msg);
        let mut is_ignored = is_ignored_message_flag(msg);

        if let Some(uid) = msg_author_id(msg) {
            let st = self.store.lock().unwrap_or_else(PoisonError::into_inner);
            if st.blocked_ids.contains(&uid) {
                is_blocked = true;
            }
            if st.ignored_ids.contains(&uid) {
                is_ignored = true;
            }
            // Also respect optional extra config lists if populated by host/user.
            let cfg_blocked = ctx
                .config
                .plugin_setting_str(self.spec().id, "blockedUsers", "");
            if !cfg_blocked.is_empty() && parse_id_list(cfg_blocked).contains(&uid.as_str()) {
                is_blocked = true;
            }
            let cfg_ignored = ctx
                .config
                .plugin_setting_str(self.spec().id, "ignoredUsers", "");
            if !cfg_ignored.is_empty() && parse_id_list(cfg_ignored).contains(&uid.as_str()) {
                is_ignored = true;
            }
        }
        (is_blocked, is_ignored)
    }

    fn redact_message(obj: &mut Map<String, Value>, ignore_completely: bool) {
        obj.insert("content".to_owned(), Value::String(String::new()));
        obj.insert("embeds".to_owned(), Value::Array(Vec::new()));
        obj.insert("attachments".to_owned(), Value::Array(Vec::new()));
        obj.insert("sticker_items".to_owned(), Value::Array(Vec::new()));
        obj.insert("components".to_owned(), Value::Array(Vec::new()));
        if ignore_completely {
            obj.insert("reactions".to_owned(), Value::Array(Vec::new()));
            set_u64_flag_field(obj, "flags", MSG_FLAG_SUPPRESS_NOTIFICATIONS);
        }
    }
}

impl NativePlugin for NoBlockedMessagesPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &NO_BLOCKED_MESSAGES_SPEC
    }

    fn on_enable(&self, ctx: &PluginContext<'_>) {
        let saved = ctx.load_store();
        if let Some(obj) = saved.as_object() {
            let mut st = self.store.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(arr) = obj.get("blocked_users").and_then(Value::as_array) {
                for v in arr {
                    if let Some(id) = json_str_id(v) {
                        st.blocked_ids.insert(id);
                    }
                }
            }
            if let Some(arr) = obj.get("ignored_users").and_then(Value::as_array) {
                for v in arr {
                    if let Some(id) = json_str_id(v) {
                        st.ignored_ids.insert(id);
                    }
                }
            }
        }
        self.sync_theme(ctx);
    }

    fn on_disable(&self, ctx: &PluginContext<'_>) {
        {
            let mut st = self.store.lock().unwrap_or_else(PoisonError::into_inner);
            st.blocked_ids.clear();
            st.ignored_ids.clear();
        }
        ctx.clear_css();
        ctx.clear_semantic_tokens();
    }

    fn dynamic_css(&self, ctx: &PluginContext<'_>) -> Option<String> {
        let mut css = String::from(
            "[class*=\"blockedSystemMessage\"], [class*=\"groupStart\"]:has([class*=\"blockedSystemMessage\"]) { display: none !important; }",
        );
        if ctx.bool("applyToIgnoredUsers") {
            css.push_str(
                "\n[class*=\"ignoredMessage\"], [class*=\"ignoredSystemMessage\"], [class*=\"groupStart\"]:has([class*=\"ignoredMessage\"]) { display: none !important; }",
            );
        }
        Some(css)
    }

    fn on_incoming_message(&self, msg: &mut Value, ctx: &PluginContext<'_>) -> bool {
        let apply_ignored = ctx.bool("applyToIgnoredUsers");
        let ignore_completely = ctx.bool("ignoreMessages");
        let mut modified = false;

        let (is_blocked, is_ignored) = self.classify_message(msg, ctx);
        if is_blocked || (apply_ignored && is_ignored) {
            if let Some(obj) = msg.as_object_mut() {
                Self::redact_message(obj, ignore_completely);
                modified = true;
            }
        }

        // Also redact nested referenced_message if from a blocked/ignored author.
        if let Some(ref_msg) = msg.get("referenced_message") {
            if ref_msg.is_object() {
                let (ref_blocked, ref_ignored) = self.classify_message(ref_msg, ctx);
                if ref_blocked || (apply_ignored && ref_ignored) {
                    if let Some(ref_obj) =
                        msg.get_mut("referenced_message").and_then(Value::as_object_mut)
                    {
                        Self::redact_message(ref_obj, ignore_completely);
                        modified = true;
                    }
                }
            }
        }

        modified
    }
}

// ===========================================================================
// 7. NoUnblockToJump
// ===========================================================================

static NO_UNBLOCK_TO_JUMP_SPEC: PluginSpec = PluginSpec {
    id: "noUnblockToJump",
    name: "NoUnblockToJump",
    description: "Allows you to jump to messages of blocked or ignored users and likely spammers without unblocking them",
    authors: &["aerosstube"],
    tags: &["Utility"],
    required: false,
    hidden: false,
    requires_restart: false,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps(HookCaps::INCOMING_MESSAGE.0 | HookCaps::DYNAMIC_THEME.0),
    settings: &[],
};

pub(super) struct NoUnblockToJumpPlugin;

/// Builds a validated Discord message jump URL from a `message_reference` object.
#[allow(dead_code)]
pub fn build_direct_jump_url(mref: &Map<String, Value>) -> Option<String> {
    let cid = mref.get("channel_id").and_then(json_str_id)?;
    let mid = mref.get("message_id").and_then(json_str_id)?;
    if !is_snowflake(&cid) || !is_snowflake(&mid) {
        return None;
    }
    let gid = match mref.get("guild_id").and_then(json_str_id) {
        Some(g) => {
            if g != "@me" && !is_snowflake(&g) {
                return None;
            }
            g
        }
        None => "@me".to_owned(),
    };
    Some(format!("https://discord.com/channels/{gid}/{cid}/{mid}"))
}

impl NativePlugin for NoUnblockToJumpPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &NO_UNBLOCK_TO_JUMP_SPEC
    }

    fn dynamic_css(&self, _ctx: &PluginContext<'_>) -> Option<String> {
        Some(
            "[class*=\"blockedAction\"], [class*=\"repliedMessage\"][class*=\"blocked\"] {\n\
               pointer-events: auto !important;\n\
               cursor: pointer !important;\n\
             }"
            .to_owned(),
        )
    }

    fn on_incoming_message(&self, msg: &mut Value, _ctx: &PluginContext<'_>) -> bool {
        let Some(obj) = msg.as_object_mut() else {
            return false;
        };
        let mut modified = false;

        for gate in ["requires_unblock", "unblock_to_jump", "jump_blocked"] {
            if obj.get(gate).and_then(Value::as_bool) == Some(true) {
                obj.insert(gate.to_owned(), Value::Bool(false));
                modified = true;
            }
        }

        let is_restricted_ref = obj.get("referenced_message").is_some_and(|r| {
            is_blocked_message_flag(r)
                || is_ignored_message_flag(r)
                || (r.get("flags").and_then(Value::as_u64).unwrap_or(0) & MSG_FLAG_SPAM_COLLAPSE)
                    != 0
        });

        if is_restricted_ref {
            if let Some(ref_obj) = obj
                .get_mut("referenced_message")
                .and_then(Value::as_object_mut)
            {
                if clear_u64_flag_field(ref_obj, "flags", MSG_FLAG_SPAM_COLLAPSE) {
                    modified = true;
                }
                for gate in ["requires_unblock", "unblock_to_jump", "jump_blocked"] {
                    if ref_obj.get(gate).and_then(Value::as_bool) == Some(true) {
                        ref_obj.insert(gate.to_owned(), Value::Bool(false));
                        modified = true;
                    }
                }
            }
        }

        modified
    }
}

// ===========================================================================
// 8. PreviewMessage
// ===========================================================================

static PREVIEW_MESSAGE_SPEC: PluginSpec = PluginSpec {
    id: "previewMessage",
    name: "PreviewMessage",
    description: "Lets you preview your message before sending it.",
    authors: &["aerosstube"],
    tags: &["Chat", "Utility"],
    required: false,
    hidden: false,
    requires_restart: false,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps(
        HookCaps::OUTGOING_MESSAGE.0 | HookCaps::DYNAMIC_THEME.0 | HookCaps::LOCAL_STORE.0,
    ),
    settings: &[],
};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MessagePreview {
    pub raw: String,
    pub char_count: usize,
    pub exceeds_standard_limit: bool,
    pub code_block_count: usize,
    pub mention_count: usize,
    pub link_count: usize,
    pub timestamp_count: usize,
}

/// Analyzes a draft message into a local ephemeral preview descriptor.
pub fn build_message_preview(draft: &str) -> MessagePreview {
    let char_count = draft.chars().count();
    let code_block_count = draft.matches("```").count() / 2;
    let mut mention_count = 0usize;
    let mut link_count = 0usize;
    let mut timestamp_count = 0usize;

    let _ = transform_outside_code(draft, |chunk| {
        let mut i = 0usize;
        while i < chunk.len() {
            let tail = &chunk[i..];
            if tail.starts_with('<') {
                if let Some(rel_end) = tail.find('>') {
                    let tag = &tail[..rel_end + 1];
                    if tag.starts_with("<@") {
                        mention_count += 1;
                    } else if tag.starts_with("<t:") {
                        timestamp_count += 1;
                    }
                    i += rel_end + 1;
                    continue;
                }
            }
            if tail.starts_with("http://") || tail.starts_with("https://") {
                link_count += 1;
                let end = tail.find(char::is_whitespace).unwrap_or(tail.len());
                i += end;
                continue;
            }
            let Some(ch) = tail.chars().next() else {
                break;
            };
            i += ch.len_utf8();
        }
        String::new()
    });

    MessagePreview {
        raw: draft.to_owned(),
        char_count,
        exceeds_standard_limit: char_count > 2000,
        code_block_count,
        mention_count,
        link_count,
        timestamp_count,
    }
}

pub(super) struct PreviewMessagePlugin {
    last_preview: Mutex<Option<MessagePreview>>,
}

impl PreviewMessagePlugin {
    pub(super) fn new() -> Self {
        Self {
            last_preview: Mutex::new(None),
        }
    }

    #[cfg(test)]
    pub(super) fn latest_preview(&self) -> Option<MessagePreview> {
        self.last_preview
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

impl NativePlugin for PreviewMessagePlugin {
    fn spec(&self) -> &'static PluginSpec {
        &PREVIEW_MESSAGE_SPEC
    }

    fn on_disable(&self, ctx: &PluginContext<'_>) {
        *self
            .last_preview
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = None;
        ctx.clear_css();
        ctx.clear_semantic_tokens();
    }

    fn dynamic_css(&self, _ctx: &PluginContext<'_>) -> Option<String> {
        Some(
            "[data-phencord-preview=\"true\"], .vc-preview-message {\n\
               border-left: 3px solid var(--brand-experiment, #5865f2);\n\
               background: rgba(88, 101, 242, 0.08);\n\
             }"
            .to_owned(),
        )
    }

    fn on_outgoing_message(&self, msg: &mut Value, _ctx: &PluginContext<'_>) -> bool {
        let Some(content) = msg.get("content").and_then(Value::as_str) else {
            return false;
        };
        let Some(draft) = content
            .strip_prefix("/preview ")
            .or_else(|| content.strip_prefix("!preview "))
        else {
            return false;
        };

        let preview = build_message_preview(draft);
        {
            let mut slot = self
                .last_preview
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            *slot = Some(preview);
        }

        // Never strip `/preview` and broadcast private drafts as plain messages over live REST POST,
        // and never perform synchronous disk I/O (`save_store`) on the outgoing hot path.
        false
    }
}
