//! MessageLogger plugin implementation.

use std::sync::{Mutex, PoisonError};

use serde_json::{json, Value};

use crate::plugins::api::{parse_id_list, NativePlugin, PluginContext, PluginSpec};

use super::helpers::{
    format_iso8601_from_ms, is_msg_self, json_str_id, msg_author_id, msg_author_name,
    truncate_chars, truncate_utf8_bytes, unix_now_ms,
};
use super::message_logger_state::{
    escape_logger_markdown, EditHistoryEntry, LoggedMessage, MessageLoggerState,
    MESSAGE_LOGGER_SPEC,
};

const MESSAGE_LOGGER_CAPACITY: usize = 1024;
pub(super) const MESSAGE_LOGGER_MAX_EDITS_PER_MSG: usize = 32;
const MESSAGE_LOGGER_MAX_ENTRY_BYTES: usize = 4096;
const MESSAGE_LOGGER_MAX_ATTACHMENTS: usize = 10;
const MESSAGE_LOGGER_MAX_RENDERED_CHARS: usize = 3500;

pub(super) struct MessageLoggerPlugin {
    pub(super) state: Mutex<MessageLoggerState>,
}

impl MessageLoggerPlugin {
    pub(super) fn new() -> Self {
        Self {
            state: Mutex::new(MessageLoggerState::with_capacity(MESSAGE_LOGGER_CAPACITY)),
        }
    }

    #[cfg(test)]
    pub(super) fn with_capacity(cap: usize) -> Self {
        Self {
            state: Mutex::new(MessageLoggerState::with_capacity(cap)),
        }
    }

    fn should_ignore(msg: &Value, ctx: &PluginContext<'_>) -> bool {
        if ctx.bool("ignoreBots")
            && msg
                .get("author")
                .and_then(|a| a.get("bot"))
                .and_then(Value::as_bool)
                == Some(true)
        {
            return true;
        }
        if ctx.bool("ignoreSelf") && is_msg_self(msg, None) {
            return true;
        }
        if let Some(uid) = msg_author_id(msg) {
            if parse_id_list(ctx.str("ignoreUsers")).contains(&uid.as_str()) {
                return true;
            }
        }
        if let Some(cid) = msg.get("channel_id").and_then(json_str_id) {
            if parse_id_list(ctx.str("ignoreChannels")).contains(&cid.as_str()) {
                return true;
            }
        }
        if let Some(gid) = msg.get("guild_id").and_then(json_str_id) {
            if parse_id_list(ctx.str("ignoreGuilds")).contains(&gid.as_str()) {
                return true;
            }
        }
        false
    }
}

impl NativePlugin for MessageLoggerPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &MESSAGE_LOGGER_SPEC
    }

    fn on_enable(&self, ctx: &PluginContext<'_>) {
        // Strictly RAM-only cache (never reads or persists private messages/DMs on disk).
        self.sync_theme(ctx);
    }

    fn on_disable(&self, ctx: &PluginContext<'_>) {
        // Wipe RAM cache completely on disable — never dump private DMs/messages to disk.
        {
            let mut st = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            st.clear();
        }
        ctx.clear_css();
        ctx.clear_semantic_tokens();
    }

    fn dynamic_css(&self, ctx: &PluginContext<'_>) -> Option<String> {
        let delete_style = match ctx.str("deleteStyle") {
            "overlay" => "overlay",
            _ => "text",
        };
        let collapse_deleted = ctx.bool("collapseDeleted");
        let inline_edits = ctx.bool("inlineEdits");

        let deleted_rule = if delete_style == "overlay" {
            ".messagelogger-deleted, [data-ml-deleted=\"true\"] { background-color: rgba(240, 71, 71, 0.16) !important; border-left: 3px solid #f04747; }"
        } else {
            ".messagelogger-deleted, [data-ml-deleted=\"true\"] { color: #f04747 !important; }"
        };
        let collapse_rule = if collapse_deleted {
            ".messagelogger-deleted, [data-ml-deleted=\"true\"] { max-height: 2.2em; overflow: hidden; opacity: 0.72; }"
        } else {
            ".messagelogger-deleted, [data-ml-deleted=\"true\"] { opacity: 0.92; }"
        };
        let edit_rule = if inline_edits {
            ".messagelogger-edited, [data-ml-edited=\"true\"] { opacity: 0.75; text-decoration: line-through; }"
        } else {
            ".messagelogger-edited, [data-ml-edited=\"true\"] { border-left: 2px solid #faa61a; padding-left: 6px; }"
        };

        Some(format!(
            ":root {{ --phencord-ml-delete-style: \"{delete_style}\"; }}\n\
             {deleted_rule}\n\
             {collapse_rule}\n\
             {edit_rule}"
        ))
    }

    fn on_incoming_message(&self, msg: &mut Value, ctx: &PluginContext<'_>) -> bool {
        if Self::should_ignore(msg, ctx) {
            return false;
        }
        let Some(id) = msg.get("id").and_then(json_str_id) else {
            return false;
        };
        let channel_id = msg
            .get("channel_id")
            .and_then(json_str_id)
            .unwrap_or_default();
        let guild_id = msg.get("guild_id").and_then(json_str_id);
        let author_id = msg_author_id(msg).unwrap_or_default();
        let author_name = truncate_utf8_bytes(&msg_author_name(msg), 64);
        let raw_content_opt = msg.get("content").and_then(Value::as_str).map(str::to_owned);
        let incoming_content = raw_content_opt
            .as_deref()
            .map(|s| truncate_utf8_bytes(s, MESSAGE_LOGGER_MAX_ENTRY_BYTES))
            .unwrap_or_default();
        let incoming_attachments: Vec<Value> = msg
            .get("attachments")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .take(MESSAGE_LOGGER_MAX_ATTACHMENTS)
                    .filter(|v| serde_json::to_vec(v).is_ok_and(|b| b.len() <= 2048))
                    .cloned()
                    .collect()
            })
            .unwrap_or_default();
        let is_deleted_event = msg.get("deleted").and_then(Value::as_bool) == Some(true)
            || msg.get("_deleted").and_then(Value::as_bool) == Some(true)
            || msg.get("t").and_then(Value::as_str) == Some("MESSAGE_DELETE");

        let mut st = self.state.lock().unwrap_or_else(PoisonError::into_inner);

        if is_deleted_event {
            if !ctx.bool("logDeletes") {
                return false;
            }
            let (restored_content, restored_attachments) = {
                let entry = st.entries.entry(id.clone()).or_insert_with(|| LoggedMessage {
                    id: id.clone(),
                    channel_id: channel_id.clone(),
                    guild_id: guild_id.clone(),
                    author_id: author_id.clone(),
                    author_name: author_name.clone(),
                    latest_content: incoming_content.clone(),
                    edits: Vec::new(),
                    attachments: incoming_attachments.clone(),
                    deleted: true,
                });
                entry.deleted = true;
                if !incoming_content.is_empty() && entry.latest_content.is_empty() {
                    entry.latest_content = incoming_content.clone();
                }
                let content = entry.latest_content.clone();
                let attachments = entry.attachments.clone();
                st.touch(&id);
                (content, attachments)
            };
            drop(st);

            let collapse = ctx.bool("collapseDeleted");
            let safe_restored = escape_logger_markdown(&restored_content);
            let formatted = if collapse {
                let body = truncate_chars(
                    &format!("[Deleted] {safe_restored}"),
                    MESSAGE_LOGGER_MAX_RENDERED_CHARS.saturating_sub(4),
                );
                format!("||{body}||")
            } else {
                truncate_chars(
                    &format!("[Deleted] {safe_restored}"),
                    MESSAGE_LOGGER_MAX_RENDERED_CHARS,
                )
            };

            let Some(obj) = msg.as_object_mut() else {
                return false;
            };
            obj.insert("content".to_owned(), Value::String(formatted));
            if ctx.bool("logDeletedAttachments")
                && !restored_attachments.is_empty()
                && obj
                    .get("attachments")
                    .and_then(Value::as_array)
                    .is_none_or(Vec::is_empty)
            {
                obj.insert("attachments".to_owned(), Value::Array(restored_attachments));
            }
            return true;
        }

        // Skip edit recording when `"content"` field is absent (e.g. embed-only `MESSAGE_UPDATE`).
        let Some(raw_content) = raw_content_opt else {
            if st.entries.contains_key(&id) {
                st.touch(&id);
            }
            return false;
        };

        // Check if this message was previously cached and its content was edited.
        if let Some(existing) = st.entries.get_mut(&id) {
            if existing.latest_content != incoming_content {
                if !ctx.bool("logEdits") {
                    existing.latest_content = incoming_content;
                    st.touch(&id);
                    return false;
                }
                let prev_content = existing.latest_content.clone();
                let edit_ts = msg
                    .get("edited_timestamp")
                    .and_then(Value::as_str)
                    .map(|s| truncate_utf8_bytes(s, 64))
                    .unwrap_or_else(|| format_iso8601_from_ms(unix_now_ms()));

                if existing
                    .edits
                    .last()
                    .is_none_or(|e| e.content != prev_content)
                {
                    if existing.edits.len() >= MESSAGE_LOGGER_MAX_EDITS_PER_MSG {
                        let excess = existing.edits.len() + 1 - MESSAGE_LOGGER_MAX_EDITS_PER_MSG;
                        existing.edits.drain(..excess);
                    }
                    existing.edits.push(EditHistoryEntry {
                        timestamp: edit_ts,
                        content: truncate_utf8_bytes(&prev_content, MESSAGE_LOGGER_MAX_ENTRY_BYTES),
                    });
                }
                existing.latest_content = incoming_content;
                let edits_clone = existing.edits.clone();
                st.touch(&id);
                drop(st);

                let inline = ctx.bool("inlineEdits");
                let Some(obj) = msg.as_object_mut() else {
                    return false;
                };
                if inline {
                    let mut rendered = String::new();
                    for edit in &edits_clone {
                        let escaped = escape_logger_markdown(&edit.content);
                        let line = format!("~~{escaped}~~ *(edited)*\n");
                        if rendered.chars().count() + line.chars().count()
                            > MESSAGE_LOGGER_MAX_RENDERED_CHARS
                        {
                            break;
                        }
                        rendered.push_str(&line);
                    }
                    rendered.push_str(&raw_content);
                    let final_rendered =
                        truncate_chars(&rendered, MESSAGE_LOGGER_MAX_RENDERED_CHARS);
                    obj.insert("content".to_owned(), Value::String(final_rendered));
                } else {
                    let history_raw = edits_clone
                        .iter()
                        .map(|e| format!("• {}", escape_logger_markdown(&e.content)))
                        .collect::<Vec<_>>()
                        .join("\n");
                    let history_text =
                        truncate_chars(&history_raw, MESSAGE_LOGGER_MAX_RENDERED_CHARS);
                    let embeds = obj
                        .entry("embeds".to_owned())
                        .or_insert_with(|| Value::Array(Vec::new()));
                    if let Some(arr) = embeds.as_array_mut() {
                        arr.push(json!({
                            "type": "rich",
                            "title": "Edit History",
                            "description": history_text,
                            "color": 0xFAA61A,
                        }));
                    }
                }
                return true;
            }
            st.touch(&id);
            return false;
        }

        // First sighting: store in bounded RAM-only LRU cache without modifying the payload.
        st.upsert(LoggedMessage {
            id,
            channel_id,
            guild_id,
            author_id,
            author_name,
            latest_content: incoming_content,
            edits: Vec::new(),
            attachments: incoming_attachments,
            deleted: false,
        });
        false
    }

    fn on_gateway_event(&self, event: &str, data: &Value, ctx: &PluginContext<'_>) {
        if !ctx.bool("logDeletes") {
            return;
        }
        let ids: Vec<String> = match event {
            "MESSAGE_DELETE" => data
                .get("id")
                .and_then(json_str_id)
                .into_iter()
                .collect(),
            "MESSAGE_DELETE_BULK" => data
                .get("ids")
                .and_then(Value::as_array)
                .map(|arr| arr.iter().filter_map(json_str_id).collect())
                .unwrap_or_default(),
            _ => return,
        };
        if ids.is_empty() {
            return;
        }
        let mut st = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        for id in ids {
            if let Some(entry) = st.entries.get_mut(&id) {
                entry.deleted = true;
                log::info!(
                    "messageLogger: captured deleted message id={} channel={} author={}",
                    entry.id,
                    entry.channel_id,
                    entry.author_name
                );
            }
        }
    }
}
