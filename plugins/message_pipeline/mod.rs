//! Native Rust `message_pipeline` plugins ported from Vencord (17 plugins).
//!
//! Covers outgoing message transforms, edit-message transforms, incoming Discord `Message`
//! deserialization transforms, bounded in-memory caches, persistent local stores, and live CSS.
//! Every plugin defaults to `default_enabled: false` so disabled plugins install zero native hooks.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

use crate::plugins::api::{
    mutate_json_content, parse_id_list, snowflake_timestamp_ms, transform_outside_code, HookCaps,
    NativePlugin, PluginContext, PluginSpec, SelectChoice, SettingDef, SettingKind,
};

// Discord Message & User flag constants.
const MSG_FLAG_SUPPRESS_EMBEDS: u64 = 1 << 2;
#[cfg(test)]
const MSG_FLAG_EPHEMERAL: u64 = 1 << 6;
const MSG_FLAG_SPAM_COLLAPSE: u64 = 1 << 10;
const MSG_FLAG_SUPPRESS_NOTIFICATIONS: u64 = 1 << 12;
const USER_FLAG_SPAMMER: u64 = 1 << 20;

#[cfg(test)]
const DISCORD_EPOCH_MS: u64 = 1_420_070_400_000;
const MAX_REGEX_STEPS: usize = 50_000;
const MAX_REGEX_OPS: usize = 2048;
const MAX_REGEX_GROUPS: usize = 16;
const MAX_REGEX_STACK_DEPTH: usize = 1024;
const MAX_TEXT_REPLACE_OUTPUT_BYTES: usize = 16 * 1024;
const MESSAGE_LOGGER_CAPACITY: usize = 1024;
const MESSAGE_LOGGER_MAX_EDITS_PER_MSG: usize = 32;
const MESSAGE_LOGGER_MAX_ENTRY_BYTES: usize = 4096;
const MESSAGE_LOGGER_MAX_ATTACHMENTS: usize = 10;
const MESSAGE_LOGGER_MAX_RENDERED_CHARS: usize = 3500;
const LINK_EMBED_CACHE_CAPACITY: usize = 512;
const LINK_EMBED_MAX_CONTENT_BYTES: usize = 512;
const LINK_EMBED_MAX_EMBEDS_PER_MSG: usize = 4;
const VALID_REPLY_CACHE_CAPACITY: usize = 512;
const VALID_REPLY_MAX_ENTRY_BYTES: usize = 8192;
const VALID_USER_CACHE_CAPACITY: usize = 2048;
const VALID_USER_MAX_ENTRY_BYTES: usize = 2048;
const QUICK_REPLY_PER_CHANNEL_CAP: usize = 64;
const QUICK_REPLY_CHANNEL_CAP: usize = 128;
const WHO_REACTED_CACHE_CAPACITY: usize = 512;
const WHO_REACTED_MAX_REACTORS_PER_ENTRY: usize = 25;

/// Returns all 17 native `message_pipeline` plugins.
pub fn plugins() -> Vec<Box<dyn NativePlugin>> {
    vec![
        Box::new(ILoveSpamPlugin),
        Box::new(MessageClickActionsPlugin),
        Box::new(MessageLatencyPlugin),
        Box::new(MessageLinkEmbedsPlugin::new()),
        Box::new(MessageLoggerPlugin::new()),
        Box::new(NoBlockedMessagesPlugin::new()),
        Box::new(NoUnblockToJumpPlugin),
        Box::new(PreviewMessagePlugin::new()),
        Box::new(QuickReplyPlugin::new()),
        Box::new(SendTimestampsPlugin),
        Box::new(SilentMessageTogglePlugin::new()),
        Box::new(TextReplacePlugin::new()),
        Box::new(UnindentPlugin),
        Box::new(UnsuppressEmbedsPlugin),
        Box::new(ValidReplyPlugin::new()),
        Box::new(ValidUserPlugin::new()),
        Box::new(WhoReactedPlugin::new()),
    ]
}

// ===========================================================================
// Shared Internal Helpers (Pure Rust: Calendar, ISO-8601, Snowflakes, Regex)
// ===========================================================================

fn unix_now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis().min(u128::from(u64::MAX)) as u64)
        .unwrap_or(0)
}

fn unix_now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs().min(i64::MAX as u64) as i64)
        .unwrap_or(0)
}

fn is_leap_year(year: i64) -> bool {
    (year % 4 == 0 && year % 100 != 0) || (year % 400 == 0)
}

fn days_in_month(year: i64, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if is_leap_year(year) {
                29
            } else {
                28
            }
        }
        _ => 0,
    }
}

/// Howard Hinnant's civil-to-days formula (days since 1970-01-01).
fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let m = i64::from(month);
    let d = i64::from(day);
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// Howard Hinnant's days-to-civil inverse formula (UTC Gregorian date).
fn civil_from_days(days_since_epoch: i64) -> (i64, u32, u32) {
    let z = days_since_epoch + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };
    (year, m as u32, d as u32)
}

fn format_iso8601_from_ms(ts_ms: u64) -> String {
    let secs = (ts_ms / 1000) as i64;
    let millis = ts_ms % 1000;
    let days = secs.div_euclid(86_400);
    let sod = secs.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    let hour = sod / 3600;
    let min = (sod % 3600) / 60;
    let sec = sod % 60;
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{min:02}:{sec:02}.{millis:03}Z")
}

fn truncate_utf8_bytes(s: &str, max_bytes: usize) -> String {
    if s.len() <= max_bytes {
        return s.to_owned();
    }
    let mut cut = max_bytes;
    while cut > 0 && !s.is_char_boundary(cut) {
        cut -= 1;
    }
    s[..cut].to_owned()
}

fn truncate_chars(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        return s.to_owned();
    }
    let keep = max_chars.saturating_sub(3);
    let mut out: String = s.chars().take(keep).collect();
    if max_chars >= 3 {
        out.push_str("...");
    }
    out
}

fn is_valid_avatar_hash(hash: &str) -> bool {
    let body = hash.strip_prefix("a_").unwrap_or(hash);
    !body.is_empty() && body.len() <= 64 && body.bytes().all(|b| b.is_ascii_hexdigit())
}

fn is_snowflake(s: &str) -> bool {
    let len = s.len();
    (15..=22).contains(&len) && s.bytes().all(|b| b.is_ascii_digit())
}

fn json_str_id(val: &Value) -> Option<String> {
    if let Some(s) = val.as_str() {
        if !s.is_empty() {
            return Some(s.to_owned());
        }
    } else if let Some(n) = val.as_u64() {
        return Some(n.to_string());
    }
    None
}

fn msg_author_id(msg: &Value) -> Option<String> {
    msg.get("author")
        .and_then(|a| a.get("id"))
        .and_then(json_str_id)
}

fn msg_author_name(msg: &Value) -> String {
    let Some(author) = msg.get("author") else {
        return "Unknown".to_owned();
    };
    author
        .get("global_name")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .or_else(|| {
            author
                .get("username")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
        })
        .unwrap_or("Unknown")
        .to_owned()
}

fn is_msg_self(msg: &Value, self_user_id: Option<&str>) -> bool {
    if msg.get("is_self").and_then(Value::as_bool) == Some(true) {
        return true;
    }
    if let Some(cur) = msg
        .get("current_user_id")
        .and_then(json_str_id)
        .or_else(|| self_user_id.map(str::to_owned))
    {
        if !cur.is_empty() && msg_author_id(msg).as_deref() == Some(cur.as_str()) {
            return true;
        }
    }
    false
}

fn clear_u64_flag_field(obj: &mut Map<String, Value>, key: &str, mask: u64) -> bool {
    let Some(cur) = obj.get(key).and_then(Value::as_u64) else {
        return false;
    };
    if (cur & mask) == 0 {
        return false;
    }
    obj.insert(key.to_owned(), Value::from(cur & !mask));
    true
}

fn set_u64_flag_field(obj: &mut Map<String, Value>, key: &str, mask: u64) -> bool {
    let cur = obj.get(key).and_then(Value::as_u64).unwrap_or(0);
    if (cur & mask) == mask && obj.contains_key(key) {
        return false;
    }
    obj.insert(key.to_owned(), Value::from(cur | mask));
    true
}

fn is_blocked_message_flag(msg: &Value) -> bool {
    if msg.get("blocked").and_then(Value::as_bool) == Some(true)
        || msg.get("relationship_type").and_then(Value::as_u64) == Some(2)
    {
        return true;
    }
    if let Some(author) = msg.get("author") {
        if author.get("blocked").and_then(Value::as_bool) == Some(true)
            || author.get("relationship_type").and_then(Value::as_u64) == Some(2)
        {
            return true;
        }
    }
    false
}

fn is_ignored_message_flag(msg: &Value) -> bool {
    if msg.get("ignored").and_then(Value::as_bool) == Some(true)
        || msg.get("is_ignored").and_then(Value::as_bool) == Some(true)
    {
        return true;
    }
    if let Some(author) = msg.get("author") {
        if author.get("ignored").and_then(Value::as_bool) == Some(true)
            || author.get("is_ignored").and_then(Value::as_bool) == Some(true)
        {
            return true;
        }
    }
    false
}

// ===========================================================================
// 1. iLoveSpam
// ===========================================================================

static ILOVE_SPAM_SPEC: PluginSpec = PluginSpec {
    id: "iLoveSpam",
    name: "iLoveSpam",
    description: "Do not hide messages from 'likely spammers'",
    authors: &["aerosstube"],
    tags: &["Utility", "Chat"],
    required: false,
    hidden: false,
    requires_restart: true,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps(HookCaps::INCOMING_MESSAGE.0 | HookCaps::DYNAMIC_THEME.0),
    settings: &[],
};

struct ILoveSpamPlugin;

fn strip_spam_flags_recursive(msg: &mut Value) -> bool {
    let Some(obj) = msg.as_object_mut() else {
        return false;
    };
    let mut modified = false;

    if clear_u64_flag_field(obj, "flags", MSG_FLAG_SPAM_COLLAPSE) {
        modified = true;
    }
    for bool_key in ["spam", "is_spam"] {
        if obj.get(bool_key).and_then(Value::as_bool) == Some(true) {
            obj.insert(bool_key.to_owned(), Value::Bool(false));
            modified = true;
        }
    }
    if let Some(author) = obj.get_mut("author").and_then(Value::as_object_mut) {
        if clear_u64_flag_field(author, "public_flags", USER_FLAG_SPAMMER) {
            modified = true;
        }
        if clear_u64_flag_field(author, "flags", USER_FLAG_SPAMMER) {
            modified = true;
        }
    }
    if let Some(referenced) = obj.get_mut("referenced_message") {
        if strip_spam_flags_recursive(referenced) {
            modified = true;
        }
    }
    modified
}

impl NativePlugin for ILoveSpamPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &ILOVE_SPAM_SPEC
    }

    fn dynamic_css(&self, _ctx: &PluginContext<'_>) -> Option<String> {
        Some(
            "[class*=\"spamMessage\"], [data-spam=\"true\"] { display: flex !important; opacity: 1 !important; }\n\
             [class*=\"spamCollapsed\"] { display: none !important; }"
                .to_owned(),
        )
    }

    fn on_incoming_message(&self, msg: &mut Value, _ctx: &PluginContext<'_>) -> bool {
        strip_spam_flags_recursive(msg)
    }
}

// ===========================================================================
// 2. MessageClickActions
// ===========================================================================

static MESSAGE_CLICK_ACTIONS_SETTINGS: &[SettingDef] = &[
    SettingDef {
        key: "enableDeleteOnClick",
        label: "Enable Delete On Click",
        description: "Enable delete on click while holding backspace",
        kind: SettingKind::Bool { default: true },
        requires_restart: false,
    },
    SettingDef {
        key: "enableDoubleClickToEdit",
        label: "Enable Double Click To Edit",
        description: "Enable double click to edit",
        kind: SettingKind::Bool { default: true },
        requires_restart: false,
    },
    SettingDef {
        key: "enableDoubleClickToReply",
        label: "Enable Double Click To Reply",
        description: "Enable double click to reply",
        kind: SettingKind::Bool { default: true },
        requires_restart: false,
    },
    SettingDef {
        key: "requireModifier",
        label: "Require Modifier",
        description: "Only do double click actions when shift/ctrl is held",
        kind: SettingKind::Bool { default: false },
        requires_restart: false,
    },
];

static MESSAGE_CLICK_ACTIONS_SPEC: PluginSpec = PluginSpec {
    id: "messageClickActions",
    name: "MessageClickActions",
    description: "Hold Backspace and click to delete, double click to edit/reply",
    authors: &["aerosstube"],
    tags: &["Chat", "Shortcuts"],
    required: false,
    hidden: false,
    requires_restart: false,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps(HookCaps::DYNAMIC_THEME.0 | HookCaps::LOCAL_STORE.0),
    settings: MESSAGE_CLICK_ACTIONS_SETTINGS,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(dead_code)]
pub enum MessageClickAction {
    None,
    Delete,
    Edit,
    Reply,
}

#[derive(Clone, Copy, Debug, Default)]
#[allow(dead_code)]
pub struct ClickEventContext {
    pub click_count: u8,
    pub backspace_held: bool,
    pub shift_held: bool,
    pub ctrl_held: bool,
    pub is_own_message: bool,
    pub can_delete: bool,
    pub can_edit: bool,
    pub can_reply: bool,
    pub is_system_message: bool,
}

/// Evaluates Vencord `MessageClickActions` rules against a message click gesture.
#[allow(dead_code)]
pub fn resolve_message_click_action(
    ev: ClickEventContext,
    ctx: &PluginContext<'_>,
) -> MessageClickAction {
    if ev.is_system_message {
        return MessageClickAction::None;
    }
    if ev.click_count == 1
        && ev.backspace_held
        && ctx.bool("enableDeleteOnClick")
        && ev.can_delete
    {
        return MessageClickAction::Delete;
    }
    if ev.click_count >= 2 {
        if ctx.bool("requireModifier") && !ev.shift_held && !ev.ctrl_held {
            return MessageClickAction::None;
        }
        if ev.is_own_message && ev.can_edit && ctx.bool("enableDoubleClickToEdit") {
            return MessageClickAction::Edit;
        }
        if ev.can_reply && ctx.bool("enableDoubleClickToReply") {
            return MessageClickAction::Reply;
        }
    }
    MessageClickAction::None
}

struct MessageClickActionsPlugin;

impl MessageClickActionsPlugin {
    fn persist_bindings(ctx: &PluginContext<'_>) {
        let state = json!({
            "enableDeleteOnClick": ctx.bool("enableDeleteOnClick"),
            "enableDoubleClickToEdit": ctx.bool("enableDoubleClickToEdit"),
            "enableDoubleClickToReply": ctx.bool("enableDoubleClickToReply"),
            "requireModifier": ctx.bool("requireModifier"),
        });
        ctx.save_store(&state);
    }
}

impl NativePlugin for MessageClickActionsPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &MESSAGE_CLICK_ACTIONS_SPEC
    }

    fn on_enable(&self, ctx: &PluginContext<'_>) {
        Self::persist_bindings(ctx);
        self.sync_theme(ctx);
    }

    fn on_settings_changed(&self, ctx: &PluginContext<'_>) {
        Self::persist_bindings(ctx);
        self.sync_theme(ctx);
    }

    fn dynamic_css(&self, ctx: &PluginContext<'_>) -> Option<String> {
        let del = ctx.bool("enableDeleteOnClick");
        let edit = ctx.bool("enableDoubleClickToEdit");
        let reply = ctx.bool("enableDoubleClickToReply");
        let modifier = ctx.bool("requireModifier");
        if !del && !edit && !reply {
            return None;
        }
        Some(format!(
            ":root {{\n\
               --phencord-mca-delete: {};\n\
               --phencord-mca-edit: {};\n\
               --phencord-mca-reply: {};\n\
               --phencord-mca-require-modifier: {};\n\
             }}\n\
             [class*=\"messageListItem\"]:hover {{ cursor: pointer; }}",
            u8::from(del),
            u8::from(edit),
            u8::from(reply),
            u8::from(modifier),
        ))
    }

    fn on_incoming_message(&self, _msg: &mut Value, _ctx: &PluginContext<'_>) -> bool {
        // Click gesture evaluation happens via `resolve_message_click_action` and CSS without
        // injecting unread synthetic `_phencord_*` fields into every incoming message.
        false
    }
}

// ===========================================================================
// 3. MessageLatency
// ===========================================================================

static MESSAGE_LATENCY_SETTINGS: &[SettingDef] = &[
    SettingDef {
        key: "latency",
        label: "Latency",
        description: "Threshold in seconds for latency indicator",
        kind: SettingKind::Number {
            default: 2.0,
            min: 0.0,
            max: 300.0,
            step: 0.5,
            unit: "s",
        },
        requires_restart: false,
    },
    SettingDef {
        key: "detectDiscordKotlin",
        label: "Detect Discord Kotlin",
        description: "Detect old Discord Android clients",
        kind: SettingKind::Bool { default: true },
        requires_restart: false,
    },
    SettingDef {
        key: "showMillis",
        label: "Show Millis",
        description: "Show milliseconds",
        kind: SettingKind::Bool { default: false },
        requires_restart: false,
    },
    SettingDef {
        key: "ignoreSelf",
        label: "Ignore Self",
        description: "Don't add indicator to your own messages",
        kind: SettingKind::Bool { default: false },
        requires_restart: false,
    },
];

static MESSAGE_LATENCY_SPEC: PluginSpec = PluginSpec {
    id: "messageLatency",
    name: "MessageLatency",
    description: "Displays an indicator for messages that took ≥n seconds to send",
    authors: &["aerosstube"],
    tags: &["Chat", "Utility"],
    required: false,
    hidden: false,
    requires_restart: true,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps(HookCaps::INCOMING_MESSAGE.0 | HookCaps::DYNAMIC_THEME.0),
    settings: MESSAGE_LATENCY_SETTINGS,
};

struct MessageLatencyPlugin;

fn format_latency_duration(ms: u64, show_millis: bool) -> String {
    if show_millis {
        if ms < 1000 {
            format!("{ms}ms")
        } else {
            let secs = ms / 1000;
            let rem = ms % 1000;
            if secs >= 60 {
                format!("{}m {}s {}ms", secs / 60, secs % 60, rem)
            } else {
                format!("{secs}.{rem:03}s")
            }
        }
    } else {
        let secs = ms / 1000;
        if secs >= 3600 {
            format!("{}h {}m", secs / 3600, (secs % 3600) / 60)
        } else if secs >= 60 {
            format!("{}m {}s", secs / 60, secs % 60)
        } else {
            format!("{secs}s")
        }
    }
}

/// Computes latency in milliseconds and whether an old Discord Android Kotlin nonce was detected.
/// Only evaluates messages with an explicit `nonce` — never uses wall-clock fallbacks that corrupt
/// historical messages.
fn compute_message_latency(msg: &Value, detect_kotlin: bool) -> Option<(u64, bool)> {
    let id = msg.get("id").and_then(json_str_id)?;
    let msg_ts_ms = snowflake_timestamp_ms(&id)?;

    // Ignore Discord call system messages (type 3).
    if msg.get("type").and_then(Value::as_u64) == Some(3) {
        return None;
    }

    // Only compute send-to-ack delta when Discord's client-generated `nonce` is present.
    let nonce_val = msg.get("nonce")?;
    let nonce_str = json_str_id(nonce_val)?;
    if let Ok(nonce_raw) = nonce_str.parse::<u64>() {
        // Old Discord Android Kotlin clients sent 13-digit raw epoch ms or shifted nonces.
        if detect_kotlin && (1_000_000_000_000..=9_999_999_999_999).contains(&nonce_raw) {
            let delta = msg_ts_ms.saturating_sub(nonce_raw);
            return Some((delta, true));
        }
        if let Some(nonce_ts_ms) = snowflake_timestamp_ms(&nonce_str) {
            let abs_diff = msg_ts_ms.abs_diff(nonce_ts_ms);
            // Nonce timestamp shifted by > 1 day is a classic Discord Android Kotlin quirk.
            if abs_diff > 86_400_000 {
                return if detect_kotlin {
                    Some((0, true))
                } else {
                    None
                };
            }
            let delta = msg_ts_ms.saturating_sub(nonce_ts_ms);
            return Some((delta, false));
        }
    } else if detect_kotlin {
        // Non-numeric nonce (e.g. UUID from legacy Android Kotlin client).
        return Some((0, true));
    }

    None
}

impl NativePlugin for MessageLatencyPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &MESSAGE_LATENCY_SPEC
    }

    fn dynamic_css(&self, ctx: &PluginContext<'_>) -> Option<String> {
        let threshold = ctx.f64("latency");
        Some(format!(
            ":root {{\n\
               --phencord-latency-threshold-s: {threshold};\n\
               --phencord-latency-warn: #faa61a;\n\
               --phencord-latency-high: #f04747;\n\
             }}"
        ))
    }

    fn on_incoming_message(&self, msg: &mut Value, ctx: &PluginContext<'_>) -> bool {
        if ctx.bool("ignoreSelf") && is_msg_self(msg, None) {
            return false;
        }
        let detect_kotlin = ctx.bool("detectDiscordKotlin");
        let Some((delta_ms, is_kotlin)) = compute_message_latency(msg, detect_kotlin) else {
            return false;
        };

        let threshold_ms = (ctx.f64("latency").max(0.0) * 1000.0).round() as u64;
        if delta_ms < threshold_ms && !is_kotlin {
            return false;
        }

        let show_millis = ctx.bool("showMillis");
        let badge = if is_kotlin && delta_ms < threshold_ms {
            "[Android Kotlin]".to_owned()
        } else if is_kotlin {
            format!(
                "[⏱ {} • Android Kotlin]",
                format_latency_duration(delta_ms, show_millis)
            )
        } else {
            format!("[⏱ {}]", format_latency_duration(delta_ms, show_millis))
        };

        let Some(obj) = msg.as_object_mut() else {
            return false;
        };
        let cur_content = obj
            .get("content")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        if cur_content.contains(&badge) {
            return false;
        }
        let next_content = if cur_content.is_empty() {
            badge
        } else {
            format!("{cur_content} {badge}")
        };
        obj.insert("content".to_owned(), Value::String(next_content));
        true
    }
}

// ===========================================================================
// 4. MessageLinkEmbeds
// ===========================================================================

static AUTOMOD_EMBEDS_CHOICES: &[SelectChoice] = &[
    SelectChoice {
        label: "Always use automod embeds",
        value: "always",
    },
    SelectChoice {
        label: "Prefer automod embeds, but use rich embeds if some content can't be shown",
        value: "prefer",
    },
    SelectChoice {
        label: "Never use automod embeds",
        value: "never",
    },
];

static LIST_MODE_CHOICES: &[SelectChoice] = &[
    SelectChoice {
        label: "Blacklist",
        value: "blacklist",
    },
    SelectChoice {
        label: "Whitelist",
        value: "whitelist",
    },
];

static MESSAGE_LINK_EMBEDS_SETTINGS: &[SettingDef] = &[
    SettingDef {
        key: "messageBackgroundColor",
        label: "Message Background Color",
        description: "Background color for messages in rich embeds",
        kind: SettingKind::Bool { default: false },
        requires_restart: false,
    },
    SettingDef {
        key: "automodEmbeds",
        label: "Automod Embeds",
        description: "Use automod embeds instead of rich embeds (smaller but less info)",
        kind: SettingKind::Select {
            default: "never",
            options: AUTOMOD_EMBEDS_CHOICES,
        },
        requires_restart: false,
    },
    SettingDef {
        key: "listMode",
        label: "List Mode",
        description: "Whether to use ID list as blacklist or whitelist",
        kind: SettingKind::Select {
            default: "blacklist",
            options: LIST_MODE_CHOICES,
        },
        requires_restart: false,
    },
    SettingDef {
        key: "idList",
        label: "ID List",
        description: "Guild/channel/user IDs to blacklist or whitelist (separate with comma)",
        kind: SettingKind::String {
            default: "",
            placeholder: "guild_id, channel_id, user_id",
        },
        requires_restart: false,
    },
    SettingDef {
        key: "clearMessageCache",
        label: "Clear Message Cache",
        description: "",
        kind: SettingKind::String {
            default: "",
            placeholder: "Set any text to clear cached message previews",
        },
        requires_restart: false,
    },
];

static MESSAGE_LINK_EMBEDS_SPEC: PluginSpec = PluginSpec {
    id: "messageLinkEmbeds",
    name: "MessageLinkEmbeds",
    description: "Adds a preview to messages that link another message",
    authors: &["aerosstube"],
    tags: &["Chat", "Appearance"],
    required: false,
    hidden: false,
    requires_restart: true,
    default_enabled: false,
    dependencies: &[
        "_api/messageAccessories",
        "_api/messageUpdater",
        "_api/userSettings",
    ],
    capabilities: HookCaps(
        HookCaps::INCOMING_MESSAGE.0 | HookCaps::DYNAMIC_THEME.0 | HookCaps::LOCAL_STORE.0,
    ),
    settings: MESSAGE_LINK_EMBEDS_SETTINGS,
};

#[derive(Clone, Debug)]
struct CachedLinkTarget {
    guild_id: Option<String>,
    author_id: Option<String>,
    author_name: String,
    content: String,
    timestamp: Option<String>,
    has_rich_media: bool,
}

#[derive(Default)]
struct LinkEmbedCache {
    map: HashMap<(String, String), CachedLinkTarget>,
    order: VecDeque<(String, String)>,
    last_clear_token: String,
}

impl LinkEmbedCache {
    fn insert(&mut self, channel_id: String, msg_id: String, target: CachedLinkTarget) {
        let key = (channel_id, msg_id);
        if !self.map.contains_key(&key) {
            self.order.push_back(key.clone());
            while self.order.len() > LINK_EMBED_CACHE_CAPACITY {
                if let Some(oldest) = self.order.pop_front() {
                    self.map.remove(&oldest);
                }
            }
        }
        self.map.insert(key, target);
    }

    fn get(&self, channel_id: &str, msg_id: &str) -> Option<&CachedLinkTarget> {
        self.map.get(&(channel_id.to_owned(), msg_id.to_owned()))
    }

    fn clear(&mut self) {
        self.map.clear();
        self.order.clear();
    }

    fn clear_if_token_changed(&mut self, raw_token: &str) -> bool {
        let token = raw_token.trim();
        if token == self.last_clear_token {
            return false;
        }
        self.last_clear_token = token.to_owned();
        if !token.is_empty() {
            self.clear();
            true
        } else {
            false
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct DiscordMessageLink {
    full_url: String,
    guild_id: String,
    channel_id: String,
    message_id: String,
}

fn extract_discord_message_links(content: &str) -> Vec<DiscordMessageLink> {
    let mut links = Vec::new();
    let mut seen_targets: HashSet<(String, String)> = HashSet::new();
    let _ = transform_outside_code(content, |chunk| {
        let mut rest = chunk;
        while let Some(pos) = rest.find("http://").into_iter().chain(rest.find("https://")).min() {
            let after = &rest[pos..];
            let end = after
                .find(|c: char| {
                    c.is_whitespace() || matches!(c, '<' | '>' | ')' | ']' | '"' | '\'')
                })
                .unwrap_or(after.len());
            let candidate = after[..end].trim_end_matches(['.', ',', ';', '!', '?']);
            if let Some(parsed) = parse_discord_message_url(candidate) {
                if seen_targets.insert((parsed.channel_id.clone(), parsed.message_id.clone())) {
                    links.push(parsed);
                }
            }
            rest = &after[end..];
        }
        String::new()
    });
    links
}

fn parse_discord_message_url(url: &str) -> Option<DiscordMessageLink> {
    let without_scheme = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))?;
    let (host, path_and_query) = without_scheme.split_once('/')?;
    let host_lower = host.to_ascii_lowercase();
    let is_discord = matches!(
        host_lower.as_str(),
        "discord.com"
            | "www.discord.com"
            | "canary.discord.com"
            | "ptb.discord.com"
            | "discordapp.com"
            | "canary.discordapp.com"
            | "ptb.discordapp.com"
    );
    if !is_discord {
        return None;
    }
    let path = path_and_query
        .split(['?', '#'])
        .next()
        .unwrap_or("")
        .trim_end_matches('/');
    let mut parts = path.split('/');
    if parts.next()? != "channels" {
        return None;
    }
    let guild_id = parts.next()?;
    let channel_id = parts.next()?;
    let message_id = parts.next()?;
    if parts.next().is_some() {
        return None;
    }
    if guild_id != "@me" && !is_snowflake(guild_id) {
        return None;
    }
    if !is_snowflake(channel_id) || !is_snowflake(message_id) {
        return None;
    }
    Some(DiscordMessageLink {
        full_url: url.to_owned(),
        guild_id: guild_id.to_owned(),
        channel_id: channel_id.to_owned(),
        message_id: message_id.to_owned(),
    })
}

struct MessageLinkEmbedsPlugin {
    cache: Mutex<LinkEmbedCache>,
}

impl MessageLinkEmbedsPlugin {
    fn new() -> Self {
        Self {
            cache: Mutex::new(LinkEmbedCache::default()),
        }
    }
}

impl NativePlugin for MessageLinkEmbedsPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &MESSAGE_LINK_EMBEDS_SPEC
    }

    fn on_enable(&self, ctx: &PluginContext<'_>) {
        {
            let mut cache = self.cache.lock().unwrap_or_else(PoisonError::into_inner);
            cache.last_clear_token = ctx.str("clearMessageCache").trim().to_owned();
        }
        self.sync_theme(ctx);
    }

    fn on_disable(&self, ctx: &PluginContext<'_>) {
        {
            let mut cache = self.cache.lock().unwrap_or_else(PoisonError::into_inner);
            cache.clear();
            cache.last_clear_token.clear();
        }
        ctx.clear_css();
        ctx.clear_semantic_tokens();
    }

    fn on_settings_changed(&self, ctx: &PluginContext<'_>) {
        {
            let mut cache = self.cache.lock().unwrap_or_else(PoisonError::into_inner);
            cache.clear_if_token_changed(ctx.str("clearMessageCache"));
        }
        self.sync_theme(ctx);
    }

    fn dynamic_css(&self, ctx: &PluginContext<'_>) -> Option<String> {
        let use_msg_bg = ctx.bool("messageBackgroundColor");
        let automod = match ctx.str("automodEmbeds") {
            "always" => "always",
            "prefer" => "prefer",
            _ => "never",
        };
        let bg = if use_msg_bg {
            "var(--background-primary, #313338)"
        } else {
            "var(--background-secondary, #2b2d31)"
        };
        Some(format!(
            ":root {{\n\
               --phencord-mle-bg: {bg};\n\
               --phencord-mle-mode: \"{automod}\";\n\
             }}\n\
             [class*=\"embedFull\"][data-phencord-mle=\"true\"] {{ background: {bg} !important; }}"
        ))
    }

    fn on_incoming_message(&self, msg: &mut Value, ctx: &PluginContext<'_>) -> bool {
        {
            let mut cache = self.cache.lock().unwrap_or_else(PoisonError::into_inner);
            cache.clear_if_token_changed(ctx.str("clearMessageCache"));
        }

        // Index current message so future links to it render full rich previews (bounded RAM).
        if let (Some(id), Some(ch_id)) = (
            msg.get("id").and_then(json_str_id),
            msg.get("channel_id").and_then(json_str_id),
        ) {
            let has_rich_media = msg
                .get("attachments")
                .and_then(Value::as_array)
                .is_some_and(|a| !a.is_empty())
                || msg
                    .get("embeds")
                    .and_then(Value::as_array)
                    .is_some_and(|e| !e.is_empty());
            let target = CachedLinkTarget {
                guild_id: msg.get("guild_id").and_then(json_str_id),
                author_id: msg_author_id(msg),
                author_name: truncate_utf8_bytes(&msg_author_name(msg), 64),
                content: truncate_utf8_bytes(
                    msg.get("content").and_then(Value::as_str).unwrap_or(""),
                    LINK_EMBED_MAX_CONTENT_BYTES,
                ),
                timestamp: msg
                    .get("timestamp")
                    .and_then(Value::as_str)
                    .map(|s| truncate_utf8_bytes(s, 64)),
                has_rich_media,
            };
            let mut cache = self.cache.lock().unwrap_or_else(PoisonError::into_inner);
            cache.insert(ch_id, id, target);
        }

        let content = msg
            .get("content")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        if !content.contains("/channels/") {
            return false;
        }
        let links = extract_discord_message_links(&content);
        if links.is_empty() {
            return false;
        }

        let list_mode = ctx.str("listMode");
        let id_list: HashSet<&str> = parse_id_list(ctx.str("idList")).into_iter().collect();
        let automod_mode = ctx.str("automodEmbeds");
        let msg_bg = ctx.bool("messageBackgroundColor");
        let src_guild = msg.get("guild_id").and_then(json_str_id);
        let src_channel = msg.get("channel_id").and_then(json_str_id);
        let src_author = msg_author_id(msg);

        let mut existing_urls: HashSet<String> = HashSet::new();
        let mut existing_targets: HashSet<(String, String)> = HashSet::new();
        if let Some(arr) = msg.get("embeds").and_then(Value::as_array) {
            for e in arr {
                if let Some(u) = e.get("url").and_then(Value::as_str) {
                    existing_urls.insert(u.to_owned());
                    if let Some(parsed) = parse_discord_message_url(u) {
                        existing_targets.insert((parsed.channel_id, parsed.message_id));
                    }
                }
            }
        }

        let mut new_embeds = Vec::new();
        {
            let cache = self.cache.lock().unwrap_or_else(PoisonError::into_inner);
            for link in links {
                if new_embeds.len() >= LINK_EMBED_MAX_EMBEDS_PER_MSG {
                    break;
                }
                if existing_urls.contains(&link.full_url)
                    || existing_targets.contains(&(link.channel_id.clone(), link.message_id.clone()))
                {
                    continue;
                }
                let raw_cached = cache.get(&link.channel_id, &link.message_id);
                // Strictly enforce guild/DM boundary isolation: never leak private DMs across
                // guilds or allow mismatched guild_id URLs to pull cached messages from another guild.
                if link.guild_id == "@me" && src_guild.is_some() {
                    continue;
                }
                if let Some(t) = raw_cached {
                    let cached_guild = t.guild_id.as_deref().unwrap_or("@me");
                    if cached_guild != link.guild_id
                        || (t.guild_id.is_none() && src_guild.is_some())
                    {
                        continue;
                    }
                }
                let cached = raw_cached;

                // Never trust unverified `link.guild_id` from untrusted message text to pass
                // `"whitelist"` mode! In whitelist mode, only check verified source/cached IDs.
                let allowed = match list_mode {
                    "whitelist" => {
                        let mut verified_ids: Vec<&str> = Vec::new();
                        if let Some(ref g) = src_guild {
                            verified_ids.push(g);
                        }
                        if let Some(ref c) = src_channel {
                            verified_ids.push(c);
                        }
                        if let Some(ref a) = src_author {
                            verified_ids.push(a);
                        }
                        if let Some(t) = cached {
                            verified_ids.push(&link.channel_id);
                            if let Some(ref a) = t.author_id {
                                verified_ids.push(a);
                            }
                            if let Some(ref g) = t.guild_id {
                                verified_ids.push(g);
                            }
                        }
                        verified_ids.iter().any(|id| id_list.contains(*id))
                    }
                    _ => {
                        let mut candidate_ids: Vec<&str> = vec![&link.guild_id, &link.channel_id];
                        if let Some(ref g) = src_guild {
                            candidate_ids.push(g);
                        }
                        if let Some(ref c) = src_channel {
                            candidate_ids.push(c);
                        }
                        if let Some(ref a) = src_author {
                            candidate_ids.push(a);
                        }
                        if let Some(t) = cached {
                            if let Some(ref a) = t.author_id {
                                candidate_ids.push(a);
                            }
                            if let Some(ref g) = t.guild_id {
                                candidate_ids.push(g);
                            }
                        }
                        !candidate_ids.iter().any(|id| id_list.contains(*id))
                    }
                };
                if !allowed {
                    continue;
                }

                let use_automod = match automod_mode {
                    "always" => true,
                    "prefer" => cached.is_none_or(|t| !t.has_rich_media),
                    _ => false,
                };

                let embed_type = if use_automod {
                    "auto_moderation_message"
                } else {
                    "rich"
                };
                let color: u64 = if msg_bg { 0x313338 } else { 0x5865F2 };
                let timestamp = cached
                    .and_then(|t| t.timestamp.clone())
                    .or_else(|| snowflake_timestamp_ms(&link.message_id).map(format_iso8601_from_ms));

                let (author_name, description) = if let Some(t) = cached {
                    let snippet = if t.content.is_empty() {
                        "(no text content)".to_owned()
                    } else if t.content.chars().count() > 300 {
                        let truncated: String = t.content.chars().take(297).collect();
                        format!("{truncated}...")
                    } else {
                        t.content.clone()
                    };
                    (t.author_name.clone(), snippet)
                } else {
                    (
                        format!("Linked Message #{}", link.channel_id),
                        format!(
                            "Jump to message `{}` in channel <#{}>",
                            link.message_id, link.channel_id
                        ),
                    )
                };

                let mut embed = json!({
                    "type": embed_type,
                    "url": link.full_url,
                    "author": { "name": author_name },
                    "description": description,
                    "color": color,
                    "footer": {
                        "text": format!(
                            "MessageLinkEmbeds • {} • #{}",
                            if use_automod { "automod" } else { "rich" },
                            link.channel_id
                        )
                    }
                });
                if let Some(ts) = timestamp {
                    if let Some(eobj) = embed.as_object_mut() {
                        eobj.insert("timestamp".to_owned(), Value::String(ts));
                    }
                }
                existing_targets.insert((link.channel_id, link.message_id));
                new_embeds.push(embed);
            }
        }

        if new_embeds.is_empty() {
            return false;
        }
        let Some(obj) = msg.as_object_mut() else {
            return false;
        };
        let embeds = obj
            .entry("embeds".to_owned())
            .or_insert_with(|| Value::Array(Vec::new()));
        if let Some(arr) = embeds.as_array_mut() {
            arr.extend(new_embeds);
            true
        } else {
            false
        }
    }
}

// ===========================================================================
// 5. MessageLogger
// ===========================================================================

static DELETE_STYLE_CHOICES: &[SelectChoice] = &[
    SelectChoice {
        label: "Red text",
        value: "text",
    },
    SelectChoice {
        label: "Red overlay",
        value: "overlay",
    },
];

static MESSAGE_LOGGER_SETTINGS: &[SettingDef] = &[
    SettingDef {
        key: "deleteStyle",
        label: "Delete Style",
        description: "The style of deleted messages",
        kind: SettingKind::Select {
            default: "text",
            options: DELETE_STYLE_CHOICES,
        },
        requires_restart: false,
    },
    SettingDef {
        key: "logDeletes",
        label: "Log Deletes",
        description: "Whether to log deleted messages",
        kind: SettingKind::Bool { default: true },
        requires_restart: false,
    },
    SettingDef {
        key: "collapseDeleted",
        label: "Collapse Deleted",
        description: "Whether to collapse deleted messages, similar to blocked messages",
        kind: SettingKind::Bool { default: false },
        requires_restart: true,
    },
    SettingDef {
        key: "logEdits",
        label: "Log Edits",
        description: "Whether to log edited messages",
        kind: SettingKind::Bool { default: true },
        requires_restart: false,
    },
    SettingDef {
        key: "logDeletedAttachments",
        label: "Log Deleted Attachments",
        description: "Whether to log deleted attachments",
        kind: SettingKind::Bool { default: true },
        requires_restart: true,
    },
    SettingDef {
        key: "inlineEdits",
        label: "Inline Edits",
        description: "Whether to display edit history as part of message content",
        kind: SettingKind::Bool { default: true },
        requires_restart: false,
    },
    SettingDef {
        key: "ignoreBots",
        label: "Ignore Bots",
        description: "Whether to ignore messages by bots",
        kind: SettingKind::Bool { default: true },
        requires_restart: false,
    },
    SettingDef {
        key: "ignoreSelf",
        label: "Ignore Self",
        description: "Whether to ignore messages by yourself",
        kind: SettingKind::Bool { default: false },
        requires_restart: false,
    },
    SettingDef {
        key: "ignoreUsers",
        label: "Ignore Users",
        description: "Comma-separated list of user IDs to ignore",
        kind: SettingKind::String {
            default: "",
            placeholder: "123456789012345678, ...",
        },
        requires_restart: false,
    },
    SettingDef {
        key: "ignoreChannels",
        label: "Ignore Channels",
        description: "Comma-separated list of channel IDs to ignore",
        kind: SettingKind::String {
            default: "",
            placeholder: "123456789012345678, ...",
        },
        requires_restart: false,
    },
    SettingDef {
        key: "ignoreGuilds",
        label: "Ignore Guilds",
        description: "Comma-separated list of guild IDs to ignore",
        kind: SettingKind::String {
            default: "",
            placeholder: "123456789012345678, ...",
        },
        requires_restart: false,
    },
];

static MESSAGE_LOGGER_SPEC: PluginSpec = PluginSpec {
    id: "messageLogger",
    name: "MessageLogger",
    description: "Temporarily logs deleted and edited messages.",
    authors: &["aerosstube"],
    tags: &["Chat", "Utility"],
    required: false,
    hidden: false,
    requires_restart: true,
    default_enabled: false,
    dependencies: &["_api/messageUpdater"],
    capabilities: HookCaps(HookCaps::INCOMING_MESSAGE.0 | HookCaps::DYNAMIC_THEME.0),
    settings: MESSAGE_LOGGER_SETTINGS,
};

fn escape_logger_markdown(s: &str) -> String {
    s.replace("```", "\\`\\`\\`")
        .replace("||", "\\|\\|")
        .replace("~~", "\\~\\~")
}

#[derive(Clone, Debug)]
struct EditHistoryEntry {
    #[allow(dead_code)]
    timestamp: String,
    content: String,
}

#[derive(Clone, Debug)]
struct LoggedMessage {
    id: String,
    #[allow(dead_code)]
    channel_id: String,
    #[allow(dead_code)]
    guild_id: Option<String>,
    #[allow(dead_code)]
    author_id: String,
    #[allow(dead_code)]
    author_name: String,
    latest_content: String,
    edits: Vec<EditHistoryEntry>,
    attachments: Vec<Value>,
    deleted: bool,
}

#[derive(Default)]
struct MessageLoggerState {
    capacity: usize,
    entries: HashMap<String, LoggedMessage>,
    order: VecDeque<String>,
}

impl MessageLoggerState {
    fn with_capacity(capacity: usize) -> Self {
        Self {
            capacity: capacity.max(1),
            entries: HashMap::new(),
            order: VecDeque::new(),
        }
    }

    fn clear(&mut self) {
        self.entries.clear();
        self.order.clear();
    }

    fn touch(&mut self, id: &str) {
        if let Some(pos) = self.order.iter().position(|x| x == id) {
            self.order.remove(pos);
        }
        self.order.push_back(id.to_owned());
        while self.order.len() > self.capacity {
            if let Some(evicted) = self.order.pop_front() {
                self.entries.remove(&evicted);
            }
        }
    }

    fn upsert(&mut self, entry: LoggedMessage) {
        let id = entry.id.clone();
        self.entries.insert(id.clone(), entry);
        self.touch(&id);
    }
}

struct MessageLoggerPlugin {
    state: Mutex<MessageLoggerState>,
}

impl MessageLoggerPlugin {
    fn new() -> Self {
        Self {
            state: Mutex::new(MessageLoggerState::with_capacity(MESSAGE_LOGGER_CAPACITY)),
        }
    }

    #[cfg(test)]
    fn with_capacity(cap: usize) -> Self {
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
}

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
    requires_restart: true,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps(
        HookCaps::INCOMING_MESSAGE.0 | HookCaps::DYNAMIC_THEME.0 | HookCaps::LOCAL_STORE.0,
    ),
    settings: NO_BLOCKED_MESSAGES_SETTINGS,
};

#[derive(Default)]
struct BlockedUsersStore {
    blocked_ids: HashSet<String>,
    ignored_ids: HashSet<String>,
}

struct NoBlockedMessagesPlugin {
    store: Mutex<BlockedUsersStore>,
}

impl NoBlockedMessagesPlugin {
    fn new() -> Self {
        Self {
            store: Mutex::new(BlockedUsersStore::default()),
        }
    }

    #[cfg(test)]
    fn add_blocked_id(&self, id: &str) {
        let mut st = self.store.lock().unwrap_or_else(PoisonError::into_inner);
        st.blocked_ids.insert(id.to_owned());
    }

    #[cfg(test)]
    fn add_ignored_id(&self, id: &str) {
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
    requires_restart: true,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps(HookCaps::INCOMING_MESSAGE.0 | HookCaps::DYNAMIC_THEME.0),
    settings: &[],
};

struct NoUnblockToJumpPlugin;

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

struct PreviewMessagePlugin {
    last_preview: Mutex<Option<MessagePreview>>,
}

impl PreviewMessagePlugin {
    fn new() -> Self {
        Self {
            last_preview: Mutex::new(None),
        }
    }

    #[cfg(test)]
    fn latest_preview(&self) -> Option<MessagePreview> {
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

// ===========================================================================
// 9. QuickReply
// ===========================================================================

static SHOULD_MENTION_CHOICES: &[SelectChoice] = &[
    SelectChoice {
        label: "Follow NoReplyMention plugin (if enabled)",
        value: "2",
    },
    SelectChoice {
        label: "Enabled",
        value: "1",
    },
    SelectChoice {
        label: "Disabled",
        value: "0",
    },
];

static QUICK_REPLY_SETTINGS: &[SettingDef] = &[
    SettingDef {
        key: "shouldMention",
        label: "Should Mention",
        description: "Ping reply by default",
        kind: SettingKind::Select {
            default: "2",
            options: SHOULD_MENTION_CHOICES,
        },
        requires_restart: false,
    },
    SettingDef {
        key: "ignoreBlockedAndIgnored",
        label: "Ignore Blocked And Ignored",
        description: "Ignore messages by blocked/ignored users when navigating",
        kind: SettingKind::Bool { default: true },
        requires_restart: false,
    },
];

static QUICK_REPLY_SPEC: PluginSpec = PluginSpec {
    id: "quickReply",
    name: "QuickReply",
    description: "Reply to (ctrl + up/down) and edit (ctrl + shift + up/down) messages via keybinds",
    authors: &["aerosstube"],
    tags: &["Chat", "Shortcuts"],
    required: false,
    hidden: false,
    requires_restart: false,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps(
        HookCaps::OUTGOING_MESSAGE.0
            | HookCaps::INCOMING_MESSAGE.0
            | HookCaps::DYNAMIC_THEME.0
            | HookCaps::LOCAL_STORE.0,
    ),
    settings: QUICK_REPLY_SETTINGS,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QuickReplyTarget {
    pub message_id: String,
    pub author_id: String,
    pub is_own: bool,
}

#[derive(Default)]
struct QuickReplyHistory {
    by_channel: HashMap<String, VecDeque<QuickReplyTarget>>,
    channel_order: VecDeque<String>,
}

impl QuickReplyHistory {
    fn clear(&mut self) {
        self.by_channel.clear();
        self.channel_order.clear();
    }

    fn record(&mut self, channel_id: String, target: QuickReplyTarget) {
        if !self.by_channel.contains_key(&channel_id) {
            self.channel_order.push_back(channel_id.clone());
            while self.channel_order.len() > QUICK_REPLY_CHANNEL_CAP {
                if let Some(oldest) = self.channel_order.pop_front() {
                    self.by_channel.remove(&oldest);
                }
            }
        }
        let ring = self.by_channel.entry(channel_id).or_default();
        if ring.iter().any(|t| t.message_id == target.message_id) {
            return;
        }
        ring.push_back(target);
        while ring.len() > QUICK_REPLY_PER_CHANNEL_CAP {
            ring.pop_front();
        }
    }

    /// Selects the next message ID when cycling replies (step < 0 = older / Up, step > 0 = newer / Down).
    fn navigate(
        &self,
        channel_id: &str,
        current_msg_id: Option<&str>,
        older: bool,
        only_own: bool,
    ) -> Option<String> {
        let ring = self.by_channel.get(channel_id)?;
        let filtered: Vec<&QuickReplyTarget> = ring
            .iter()
            .filter(|t| !only_own || t.is_own)
            .collect();
        if filtered.is_empty() {
            return None;
        }
        let Some(cur) = current_msg_id else {
            return if older {
                filtered.last().map(|t| t.message_id.clone())
            } else {
                None
            };
        };
        let pos = filtered.iter().position(|t| t.message_id == cur)?;
        if older {
            if pos > 0 {
                Some(filtered[pos - 1].message_id.clone())
            } else {
                Some(filtered[0].message_id.clone())
            }
        } else if pos + 1 < filtered.len() {
            Some(filtered[pos + 1].message_id.clone())
        } else {
            None
        }
    }
}

struct QuickReplyPlugin {
    history: Mutex<QuickReplyHistory>,
}

impl QuickReplyPlugin {
    fn new() -> Self {
        Self {
            history: Mutex::new(QuickReplyHistory::default()),
        }
    }

    fn should_ping_reply(ctx: &PluginContext<'_>) -> bool {
        match ctx.str("shouldMention") {
            "0" => false,
            "1" => true,
            _ => {
                // "2": Follow NoReplyMention plugin (if enabled, disable ping by default).
                let no_reply_mention = ctx
                    .config
                    .plugins
                    .get("noReplyMention")
                    .copied()
                    .unwrap_or(false);
                !no_reply_mention
            }
        }
    }

    #[cfg(test)]
    fn navigate(
        &self,
        channel_id: &str,
        current_msg_id: Option<&str>,
        older: bool,
        only_own: bool,
    ) -> Option<String> {
        self.history
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .navigate(channel_id, current_msg_id, older, only_own)
    }
}

impl NativePlugin for QuickReplyPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &QUICK_REPLY_SPEC
    }

    fn on_enable(&self, ctx: &PluginContext<'_>) {
        ctx.save_store(&json!({
            "shouldMention": ctx.str("shouldMention"),
            "ignoreBlockedAndIgnored": ctx.bool("ignoreBlockedAndIgnored"),
        }));
        self.sync_theme(ctx);
    }

    fn on_disable(&self, ctx: &PluginContext<'_>) {
        {
            let mut history = self.history.lock().unwrap_or_else(PoisonError::into_inner);
            history.clear();
        }
        ctx.clear_css();
        ctx.clear_semantic_tokens();
    }

    fn on_settings_changed(&self, ctx: &PluginContext<'_>) {
        ctx.save_store(&json!({
            "shouldMention": ctx.str("shouldMention"),
            "ignoreBlockedAndIgnored": ctx.bool("ignoreBlockedAndIgnored"),
        }));
        self.sync_theme(ctx);
    }

    fn dynamic_css(&self, ctx: &PluginContext<'_>) -> Option<String> {
        let ping = Self::should_ping_reply(ctx);
        Some(format!(
            ":root {{\n\
               --phencord-quickreply-ping: {};\n\
               --phencord-quickreply-skip-blocked: {};\n\
             }}\n\
             [class*=\"replying\"] {{ outline: 1px solid var(--brand-experiment, #5865f2); }}",
            u8::from(ping),
            u8::from(ctx.bool("ignoreBlockedAndIgnored")),
        ))
    }

    fn on_incoming_message(&self, msg: &mut Value, ctx: &PluginContext<'_>) -> bool {
        if ctx.bool("ignoreBlockedAndIgnored")
            && (is_blocked_message_flag(msg) || is_ignored_message_flag(msg))
        {
            return false;
        }
        let (Some(cid), Some(mid)) = (
            msg.get("channel_id").and_then(json_str_id),
            msg.get("id").and_then(json_str_id),
        ) else {
            return false;
        };
        let target = QuickReplyTarget {
            message_id: mid,
            author_id: msg_author_id(msg).unwrap_or_default(),
            is_own: is_msg_self(msg, None),
        };
        let mut history = self.history.lock().unwrap_or_else(PoisonError::into_inner);
        history.record(cid, target);
        false
    }

    fn on_outgoing_message(&self, msg: &mut Value, ctx: &PluginContext<'_>) -> bool {
        let mut modified = false;

        // Support `/reply <text>` shortcut targeting the latest replyable message in channel history.
        if msg.get("message_reference").is_none() {
            let quick_shortcut = msg
                .get("content")
                .and_then(Value::as_str)
                .and_then(|c| c.strip_prefix("/reply "))
                .map(str::to_owned);
            let channel_id = msg.get("channel_id").and_then(json_str_id);
            if let (Some(rest), Some(cid)) = (quick_shortcut, channel_id) {
                let target_mid = {
                    let history = self.history.lock().unwrap_or_else(PoisonError::into_inner);
                    history.navigate(&cid, None, true, false)
                };
                if let (Some(mid), Some(obj)) = (target_mid, msg.as_object_mut()) {
                    obj.insert("content".to_owned(), Value::String(rest));
                    obj.insert(
                        "message_reference".to_owned(),
                        json!({ "channel_id": cid, "message_id": mid }),
                    );
                    modified = true;
                }
            }
        }

        let has_reply_ref = msg
            .get("message_reference")
            .and_then(Value::as_object)
            .and_then(|m| m.get("message_id"))
            .is_some();
        if !has_reply_ref {
            return modified;
        }

        let want_ping = Self::should_ping_reply(ctx);
        let Some(obj) = msg.as_object_mut() else {
            return modified;
        };
        let current = obj
            .get("allowed_mentions")
            .and_then(Value::as_object)
            .and_then(|am| am.get("replied_user"))
            .and_then(Value::as_bool);
        if current == Some(want_ping) {
            return modified;
        }

        let allowed = obj
            .entry("allowed_mentions".to_owned())
            .or_insert_with(|| json!({ "parse": ["users", "roles", "everyone"] }));
        if !allowed.is_object() {
            *allowed = json!({ "parse": ["users", "roles", "everyone"] });
        }
        if let Some(am_obj) = allowed.as_object_mut() {
            if !am_obj.contains_key("parse")
                && !am_obj.contains_key("users")
                && !am_obj.contains_key("roles")
            {
                am_obj.insert("parse".to_owned(), json!(["users", "roles", "everyone"]));
            }
            am_obj.insert("replied_user".to_owned(), Value::Bool(want_ping));
            true
        } else {
            modified
        }
    }
}

// ===========================================================================
// 10. SendTimestamps
// ===========================================================================

static SEND_TIMESTAMPS_SETTINGS: &[SettingDef] = &[SettingDef {
    key: "replaceMessageContents",
    label: "Replace Message Contents",
    description: "Replace timestamps in message contents",
    kind: SettingKind::Bool { default: true },
    requires_restart: false,
}];

static SEND_TIMESTAMPS_SPEC: PluginSpec = PluginSpec {
    id: "sendTimestamps",
    name: "SendTimestamps",
    description: "Send timestamps easily via chat box button & text shortcuts. Read the extended description!",
    authors: &["aerosstube"],
    tags: &["Chat", "Commands"],
    required: false,
    hidden: false,
    requires_restart: false,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps(
        HookCaps::OUTGOING_MESSAGE.0 | HookCaps::EDIT_MESSAGE.0 | HookCaps::DYNAMIC_THEME.0,
    ),
    settings: SEND_TIMESTAMPS_SETTINGS,
};

struct SendTimestampsPlugin;

fn is_valid_ts_format(ch: char) -> bool {
    matches!(ch, 't' | 'T' | 'd' | 'D' | 'f' | 'F' | 'R')
}

fn is_ts_token_boundary_before(s: &str, idx: usize) -> bool {
    if idx == 0 {
        return true;
    }
    let Some(prev) = s[..idx].chars().next_back() else {
        return true;
    };
    prev.is_whitespace() || matches!(prev, '(' | '[' | '{' | '"' | '\'' | ',')
}

fn is_ts_token_boundary_after(s: &str, idx: usize) -> bool {
    if idx >= s.len() {
        return true;
    }
    let Some(next) = s[idx..].chars().next() else {
        return true;
    };
    next.is_whitespace() || matches!(next, ')' | ']' | '}' | '"' | '\'' | ',' | '.' | '!' | '?')
}

/// Parses optional `:FMT` suffix at start of `s`, returning `(format_char, consumed_bytes)`.
fn parse_optional_fmt(s: &str) -> Option<(char, usize)> {
    let bytes = s.as_bytes();
    if bytes.len() >= 2 && bytes[0] == b':' {
        let ch = bytes[1] as char;
        if is_valid_ts_format(ch) && is_ts_token_boundary_after(s, 2) {
            return Some((ch, 2));
        }
    }
    None
}

/// Parses `YYYY-MM-DD[ T]HH:MM(:SS)?(Z)?(:FMT)?` at the start of `s`.
fn parse_datetime_prefix(s: &str) -> Option<(i64, char, usize)> {
    let bytes = s.as_bytes();
    if bytes.len() < 16 {
        return None;
    }
    if bytes[4] != b'-' || bytes[7] != b'-' || !matches!(bytes[10], b' ' | b'T') || bytes[13] != b':'
    {
        return None;
    }
    let year: i64 = s.get(0..4)?.parse().ok()?;
    let month: u32 = s.get(5..7)?.parse().ok()?;
    let day: u32 = s.get(8..10)?.parse().ok()?;
    let hour: u32 = s.get(11..13)?.parse().ok()?;
    let min: u32 = s.get(14..16)?.parse().ok()?;
    if !(1970..=9999).contains(&year)
        || !(1..=12).contains(&month)
        || day == 0
        || day > days_in_month(year, month)
        || hour > 23
        || min > 59
    {
        return None;
    }
    let mut pos = 16usize;
    let mut sec: u32 = 0;
    if bytes.len() >= pos + 3
        && bytes[pos] == b':'
        && bytes[pos + 1].is_ascii_digit()
        && bytes[pos + 2].is_ascii_digit()
    {
        let parsed_sec: u32 = s.get(pos + 1..pos + 3)?.parse().ok()?;
        if parsed_sec <= 59 {
            sec = parsed_sec;
            pos += 3;
        }
    }
    if bytes.get(pos) == Some(&b'Z') {
        pos += 1;
    }
    let mut fmt = 'f';
    if let Some((f, consumed)) = parse_optional_fmt(&s[pos..]) {
        fmt = f;
        pos += consumed;
    }
    if !is_ts_token_boundary_after(s, pos) {
        return None;
    }
    let days = days_from_civil(year, month, day);
    let unix = days * 86_400 + i64::from(hour) * 3600 + i64::from(min) * 60 + i64::from(sec);
    Some((unix, fmt, pos))
}

/// Parses relative time expressions like `+30m`, `+2h`, `+1d3h`, `-15m`, `+45s:t`.
fn parse_relative_prefix(s: &str, now_unix: i64) -> Option<(i64, char, usize)> {
    let bytes = s.as_bytes();
    if bytes.len() < 3 {
        return None;
    }
    let sign: i64 = match bytes[0] {
        b'+' => 1,
        b'-' => -1,
        _ => return None,
    };
    let mut pos = 1usize;
    let mut total_secs: i64 = 0;
    let mut units_found = 0usize;

    while pos < bytes.len() && bytes[pos].is_ascii_digit() {
        let num_start = pos;
        while pos < bytes.len() && bytes[pos].is_ascii_digit() {
            pos += 1;
        }
        if pos >= bytes.len() {
            return None;
        }
        let amount: i64 = s.get(num_start..pos)?.parse().ok()?;
        let mult: i64 = match bytes[pos] {
            b's' | b'S' => 1,
            b'm' | b'M' => 60,
            b'h' | b'H' => 3_600,
            b'd' | b'D' => 86_400,
            b'w' | b'W' => 604_800,
            _ => return None,
        };
        total_secs = total_secs.checked_add(amount.checked_mul(mult)?)?;
        pos += 1;
        units_found += 1;
    }

    if units_found == 0 {
        return None;
    }
    let mut fmt = 'R';
    if let Some((f, consumed)) = parse_optional_fmt(&s[pos..]) {
        fmt = f;
        pos += consumed;
    }
    if !is_ts_token_boundary_after(s, pos) {
        return None;
    }
    let target = now_unix.checked_add(sign.checked_mul(total_secs)?)?;
    Some((target, fmt, pos))
}

/// Parses clock time `HH:MM(:SS)?(:FMT)?` on the current UTC date of `now_unix`.
fn parse_clock_time_prefix(s: &str, now_unix: i64) -> Option<(i64, char, usize)> {
    let bytes = s.as_bytes();
    let colon = if bytes.len() >= 4 && bytes[0].is_ascii_digit() && bytes[1] == b':' {
        1
    } else if bytes.len() >= 5
        && bytes[0].is_ascii_digit()
        && bytes[1].is_ascii_digit()
        && bytes[2] == b':'
    {
        2
    } else {
        return None;
    };
    if bytes.len() < colon + 3
        || !bytes[colon + 1].is_ascii_digit()
        || !bytes[colon + 2].is_ascii_digit()
    {
        return None;
    }
    let hour: u32 = s.get(0..colon)?.parse().ok()?;
    let min: u32 = s.get(colon + 1..colon + 3)?.parse().ok()?;
    if hour > 23 || min > 59 {
        return None;
    }
    let mut pos = colon + 3;
    let mut sec: u32 = 0;
    let mut fmt = 't';
    if bytes.len() >= pos + 3
        && bytes[pos] == b':'
        && bytes[pos + 1].is_ascii_digit()
        && bytes[pos + 2].is_ascii_digit()
    {
        let parsed_sec: u32 = s.get(pos + 1..pos + 3)?.parse().ok()?;
        if parsed_sec > 59 {
            return None;
        }
        sec = parsed_sec;
        fmt = 'T';
        pos += 3;
    }
    if let Some((f, consumed)) = parse_optional_fmt(&s[pos..]) {
        fmt = f;
        pos += consumed;
    }
    if !is_ts_token_boundary_after(s, pos) {
        return None;
    }
    let day_start = now_unix.div_euclid(86_400) * 86_400;
    let unix = day_start + i64::from(hour) * 3600 + i64::from(min) * 60 + i64::from(sec);
    Some((unix, fmt, pos))
}

/// Parses `/ts <spec>` command shortcut at start of `s`.
fn parse_slash_ts_prefix(s: &str, now_unix: i64) -> Option<(i64, char, usize)> {
    let rest = s.strip_prefix("/ts ")?;
    let prefix_len = 4;

    if let Some((unix, fmt, consumed)) = parse_datetime_prefix(rest) {
        return Some((unix, fmt, prefix_len + consumed));
    }
    if let Some((unix, fmt, consumed)) = parse_relative_prefix(rest, now_unix) {
        return Some((unix, fmt, prefix_len + consumed));
    }
    if let Some((unix, fmt, consumed)) = parse_clock_time_prefix(rest, now_unix) {
        return Some((unix, fmt, prefix_len + consumed));
    }
    if let Some(after_now) = rest.strip_prefix("now") {
        let mut pos = 3;
        let mut fmt = 'f';
        if let Some((f, consumed)) = parse_optional_fmt(after_now) {
            fmt = f;
            pos += consumed;
        }
        if is_ts_token_boundary_after(rest, pos) {
            return Some((now_unix, fmt, prefix_len + pos));
        }
    }
    // Raw Unix timestamp: `/ts 1700000000` or `/ts 1700000000:R`
    let digit_len = rest.bytes().take_while(u8::is_ascii_digit).count();
    if (9..=11).contains(&digit_len) {
        if let Ok(unix) = rest[..digit_len].parse::<i64>() {
            let mut pos = digit_len;
            let mut fmt = 'f';
            if let Some((f, consumed)) = parse_optional_fmt(&rest[pos..]) {
                fmt = f;
                pos += consumed;
            }
            if is_ts_token_boundary_after(rest, pos) {
                return Some((unix, fmt, prefix_len + pos));
            }
        }
    }
    None
}

/// Rewrites human-readable dates, times, `/ts ...`, and relative offsets into `<t:UNIX:FMT>` tags.
pub fn rewrite_timestamps_at(text: &str, now_unix: i64) -> Option<String> {
    let mut changed = false;
    let out = transform_outside_code(text, |chunk| {
        let mut res = String::with_capacity(chunk.len());
        let mut i = 0usize;
        while i < chunk.len() {
            let tail = &chunk[i..];

            // Skip existing Discord tags (<t:...>, <@...>, <:emoji:...>) verbatim.
            if tail.starts_with('<') {
                if let Some(close) = tail.find('>') {
                    let tag = &tail[..close + 1];
                    if tag.starts_with("<t:")
                        || tag.starts_with("<@")
                        || tag.starts_with("<#")
                        || tag.starts_with("<:")
                        || tag.starts_with("<a:")
                    {
                        res.push_str(tag);
                        i += close + 1;
                        continue;
                    }
                }
            }

            // Skip HTTP(S) URLs verbatim so ports/paths are never rewritten.
            if tail.starts_with("http://") || tail.starts_with("https://") {
                let end = tail
                    .find(|c: char| c.is_whitespace() || matches!(c, '<' | '>' | ')' | ']'))
                    .unwrap_or(tail.len());
                res.push_str(&tail[..end]);
                i += end;
                continue;
            }

            if is_ts_token_boundary_before(chunk, i) {
                let parsed = parse_slash_ts_prefix(tail, now_unix)
                    .or_else(|| parse_datetime_prefix(tail))
                    .or_else(|| parse_relative_prefix(tail, now_unix))
                    .or_else(|| parse_clock_time_prefix(tail, now_unix));
                if let Some((unix, fmt, consumed)) = parsed {
                    res.push_str(&format!("<t:{unix}:{fmt}>"));
                    changed = true;
                    i += consumed;
                    continue;
                }
            }

            let Some(ch) = tail.chars().next() else {
                break;
            };
            res.push(ch);
            i += ch.len_utf8();
        }
        res
    });

    if changed {
        Some(out)
    } else {
        None
    }
}

impl NativePlugin for SendTimestampsPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &SEND_TIMESTAMPS_SPEC
    }

    fn dynamic_css(&self, _ctx: &PluginContext<'_>) -> Option<String> {
        Some(
            ".vc-st-modal { padding: 12px; border-radius: 8px; }\n\
             [class*=\"timestamp\"][data-phencord-ts=\"true\"] { font-variant-numeric: tabular-nums; }"
                .to_owned(),
        )
    }

    fn on_outgoing_message(&self, msg: &mut Value, ctx: &PluginContext<'_>) -> bool {
        if !ctx.bool("replaceMessageContents") {
            return false;
        }
        let now = unix_now_secs();
        mutate_json_content(msg, |c| rewrite_timestamps_at(c, now))
    }

    fn on_edit_message(&self, content: &mut String, ctx: &PluginContext<'_>) -> bool {
        if !ctx.bool("replaceMessageContents") {
            return false;
        }
        let now = unix_now_secs();
        if let Some(updated) = rewrite_timestamps_at(content, now) {
            *content = updated;
            true
        } else {
            false
        }
    }
}

// ===========================================================================
// 11. SilentMessageToggle
// ===========================================================================

static SILENT_MESSAGE_TOGGLE_SETTINGS: &[SettingDef] = &[
    SettingDef {
        key: "persistState",
        label: "Persist State",
        description: "Whether to persist the state of the silent message toggle when changing channels",
        kind: SettingKind::Bool { default: false },
        requires_restart: false,
    },
    SettingDef {
        key: "autoDisable",
        label: "Auto Disable",
        description: "Automatically disable the silent message toggle again after sending one",
        kind: SettingKind::Bool { default: true },
        requires_restart: false,
    },
];

static SILENT_MESSAGE_TOGGLE_SPEC: PluginSpec = PluginSpec {
    id: "silentMessageToggle",
    name: "SilentMessageToggle",
    description: "Adds a button to the chat bar to toggle sending a silent message.",
    authors: &["aerosstube"],
    tags: &["Chat", "Utility"],
    required: false,
    hidden: false,
    requires_restart: false,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps(HookCaps::OUTGOING_MESSAGE.0 | HookCaps::LOCAL_STORE.0),
    settings: SILENT_MESSAGE_TOGGLE_SETTINGS,
};

struct SilentToggleState {
    armed: bool,
    last_channel_id: Option<String>,
}

struct SilentMessageTogglePlugin {
    state: Mutex<SilentToggleState>,
}

impl SilentMessageTogglePlugin {
    fn new() -> Self {
        Self {
            state: Mutex::new(SilentToggleState {
                armed: false,
                last_channel_id: None,
            }),
        }
    }

    /// Arms or disarms the chat-bar silent message toggle state.
    #[allow(dead_code)]
    pub fn set_armed(&self, armed: bool, ctx: &PluginContext<'_>) {
        {
            let mut st = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            st.armed = armed;
        }
        if ctx.bool("persistState") {
            ctx.save_store(&json!({ "armed": armed }));
        }
    }

    #[allow(dead_code)]
    pub fn is_armed(&self) -> bool {
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .armed
    }
}

impl NativePlugin for SilentMessageTogglePlugin {
    fn spec(&self) -> &'static PluginSpec {
        &SILENT_MESSAGE_TOGGLE_SPEC
    }

    fn on_enable(&self, ctx: &PluginContext<'_>) {
        let armed = if ctx.bool("persistState") {
            ctx.load_store()
                .get("armed")
                .and_then(Value::as_bool)
                .unwrap_or(false)
        } else {
            false
        };
        let mut st = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        st.armed = armed;
        st.last_channel_id = None;
    }

    fn on_disable(&self, ctx: &PluginContext<'_>) {
        {
            let mut st = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            st.armed = false;
            st.last_channel_id = None;
        }
        ctx.clear_css();
        ctx.clear_semantic_tokens();
    }

    fn on_settings_changed(&self, ctx: &PluginContext<'_>) {
        if ctx.bool("persistState") {
            ctx.save_store(&json!({ "armed": self.is_armed() }));
        }
    }

    fn on_outgoing_message(&self, msg: &mut Value, ctx: &PluginContext<'_>) -> bool {
        let persist = ctx.bool("persistState");
        let auto_disable = ctx.bool("autoDisable");
        let current_channel = msg.get("channel_id").and_then(json_str_id);

        // Explicit `@silent ` prefix triggers silent mode and is stripped cleanly from REST content.
        let explicit_prefix = msg
            .get("content")
            .and_then(Value::as_str)
            .is_some_and(|c| c.starts_with("@silent "));

        let should_silence = {
            let mut st = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            if !persist {
                if let (Some(prev), Some(curr)) = (&st.last_channel_id, &current_channel) {
                    if prev != curr {
                        st.armed = false;
                    }
                }
            }
            if let Some(ch) = current_channel {
                st.last_channel_id = Some(ch);
            }
            let active = st.armed || explicit_prefix;
            if st.armed && auto_disable {
                st.armed = false;
            }
            active
        };

        if !should_silence {
            return false;
        }

        let Some(obj) = msg.as_object_mut() else {
            return false;
        };
        let mut modified = set_u64_flag_field(obj, "flags", MSG_FLAG_SUPPRESS_NOTIFICATIONS);
        if let Some(stripped) = obj
            .get("content")
            .and_then(Value::as_str)
            .and_then(|c| c.strip_prefix("@silent "))
            .map(str::to_owned)
        {
            obj.insert("content".to_owned(), Value::String(stripped));
            modified = true;
        }
        modified
    }
}

// ===========================================================================
// 12. TextReplace (+ Pure-Rust Bounded Regex VM)
// ===========================================================================

static TEXT_REPLACE_SETTINGS: &[SettingDef] = &[
    SettingDef {
        key: "replace",
        label: "Replace",
        description: "",
        kind: SettingKind::String {
            default: "",
            placeholder: "",
        },
        requires_restart: false,
    },
    SettingDef {
        key: "stringRules",
        label: "String Rules",
        description: "Rules for replacing text using string matching.",
        kind: SettingKind::String {
            default: "",
            placeholder: "find=>replace (one per line) or JSON array",
        },
        requires_restart: false,
    },
    SettingDef {
        key: "regexRules",
        label: "Regex Rules",
        description: "Rules for replacing text using regular expressions.",
        kind: SettingKind::String {
            default: "",
            placeholder: "/pattern/gi=>replace (one per line) or JSON array",
        },
        requires_restart: false,
    },
];

static TEXT_REPLACE_SPEC: PluginSpec = PluginSpec {
    id: "textReplace",
    name: "TextReplace",
    description: "Replace text in your messages. You can find pre-made rules in the #textreplace-rules channel in Vencord's Server",
    authors: &["aerosstube"],
    tags: &["Chat", "Customisation", "Utility"],
    required: false,
    hidden: false,
    requires_restart: false,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps(
        HookCaps::OUTGOING_MESSAGE.0 | HookCaps::EDIT_MESSAGE.0 | HookCaps::DYNAMIC_THEME.0,
    ),
    settings: TEXT_REPLACE_SETTINGS,
};

#[derive(Clone, Debug, Deserialize)]
struct ReplaceRule {
    #[serde(default)]
    find: String,
    #[serde(default)]
    replace: String,
    #[serde(default, rename = "onlyIfIncludes")]
    only_if_includes: String,
}

fn unescape_replacement(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next() {
                Some('n') => out.push('\n'),
                Some('r') => out.push('\r'),
                Some('t') => out.push('\t'),
                Some('\\') => out.push('\\'),
                Some(other) => {
                    out.push('\\');
                    out.push(other);
                }
                None => out.push('\\'),
            }
        } else {
            out.push(c);
        }
    }
    out
}

fn parse_replace_rules(raw: &str) -> Vec<ReplaceRule> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    if trimmed.starts_with('[') {
        if let Ok(rules) = serde_json::from_str::<Vec<ReplaceRule>>(trimmed) {
            return rules.into_iter().filter(|r| !r.find.is_empty()).collect();
        }
    } else if trimmed.starts_with('{') {
        if let Ok(rule) = serde_json::from_str::<ReplaceRule>(trimmed) {
            return if rule.find.is_empty() {
                Vec::new()
            } else {
                vec![rule]
            };
        }
    }

    let mut rules = Vec::new();
    for line in trimmed.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((find_part, rest)) = line.split_once("=>") else {
            continue;
        };
        if find_part.is_empty() {
            continue;
        }
        let (replace_part, only_if) = match rest.split_once("||") {
            Some((rep, inc)) => (rep, inc),
            None => (rest, ""),
        };
        rules.push(ReplaceRule {
            find: find_part.to_owned(),
            replace: unescape_replacement(replace_part),
            only_if_includes: only_if.to_owned(),
        });
    }
    rules
}

// --- Pure-Rust Safe Bounded Regex Engine ---

#[derive(Clone, Copy, Debug)]
struct RegexFlags {
    global: bool,
    ignore_case: bool,
    multiline: bool,
    dot_all: bool,
}

#[derive(Clone, Debug)]
enum ClassItem {
    Single(char),
    Range(char, char),
    Digit,
    NonDigit,
    Word,
    NonWord,
    Space,
    NonSpace,
}

#[derive(Clone, Debug)]
enum RegexAst {
    Empty,
    Seq(Vec<RegexAst>),
    Alt(Vec<RegexAst>),
    Repeat {
        inner: Box<RegexAst>,
        min: usize,
        max: Option<usize>,
        lazy: bool,
    },
    Group {
        index: Option<usize>,
        inner: Box<RegexAst>,
    },
    Literal(char),
    Dot,
    Class {
        negated: bool,
        items: Arc<[ClassItem]>,
    },
    AnchorStart,
    AnchorEnd,
    WordBoundary(bool),
}

#[derive(Clone, Debug)]
enum RegexOp {
    Char(char),
    Dot,
    Class {
        negated: bool,
        items: Arc<[ClassItem]>,
    },
    AnchorStart,
    AnchorEnd,
    WordBoundary(bool),
    Save(usize),
    Jump(usize),
    Split(usize, usize),
    Match,
}

struct CompiledRegex {
    ops: Vec<RegexOp>,
    num_groups: usize,
    flags: RegexFlags,
}

fn is_word_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

fn chars_match(a: char, b: char, ignore_case: bool) -> bool {
    if a == b {
        return true;
    }
    if ignore_case {
        a.eq_ignore_ascii_case(&b)
    } else {
        false
    }
}

fn class_item_matches(item: &ClassItem, c: char, ignore_case: bool) -> bool {
    match *item {
        ClassItem::Single(ch) => chars_match(c, ch, ignore_case),
        ClassItem::Range(lo, hi) => {
            if ignore_case {
                let cl = c.to_ascii_lowercase();
                let ll = lo.to_ascii_lowercase();
                let hl = hi.to_ascii_lowercase();
                (cl >= ll && cl <= hl) || (c >= lo && c <= hi)
            } else {
                c >= lo && c <= hi
            }
        }
        ClassItem::Digit => c.is_ascii_digit(),
        ClassItem::NonDigit => !c.is_ascii_digit(),
        ClassItem::Word => is_word_char(c),
        ClassItem::NonWord => !is_word_char(c),
        ClassItem::Space => c.is_whitespace(),
        ClassItem::NonSpace => !c.is_whitespace(),
    }
}

struct RegexParser {
    chars: Vec<char>,
    pos: usize,
    next_group: usize,
}

impl RegexParser {
    fn new(pattern: &str) -> Self {
        Self {
            chars: pattern.chars().collect(),
            pos: 0,
            next_group: 1,
        }
    }

    fn peek(&self) -> Option<char> {
        self.chars.get(self.pos).copied()
    }

    fn bump(&mut self) -> Option<char> {
        let c = self.peek()?;
        self.pos += 1;
        Some(c)
    }

    fn parse_alt(&mut self, depth: usize) -> Option<RegexAst> {
        if depth > 48 {
            return None;
        }
        let mut branches = vec![self.parse_seq(depth + 1)?];
        while self.peek() == Some('|') {
            self.bump();
            branches.push(self.parse_seq(depth + 1)?);
        }
        if branches.len() == 1 {
            branches.pop()
        } else {
            Some(RegexAst::Alt(branches))
        }
    }

    fn parse_seq(&mut self, depth: usize) -> Option<RegexAst> {
        let mut items = Vec::new();
        while let Some(c) = self.peek() {
            if c == '|' || c == ')' {
                break;
            }
            let atom = self.parse_atom(depth + 1)?;
            let quantified = self.parse_quantifier(atom)?;
            items.push(quantified);
        }
        match items.len() {
            0 => Some(RegexAst::Empty),
            1 => items.pop(),
            _ => Some(RegexAst::Seq(items)),
        }
    }

    fn parse_atom(&mut self, depth: usize) -> Option<RegexAst> {
        let c = self.bump()?;
        match c {
            '.' => Some(RegexAst::Dot),
            '^' => Some(RegexAst::AnchorStart),
            '$' => Some(RegexAst::AnchorEnd),
            '(' => {
                let index = if self.peek() == Some('?') {
                    self.bump();
                    if self.peek() == Some(':') {
                        self.bump();
                        None
                    } else {
                        return None;
                    }
                } else {
                    let id = self.next_group;
                    if id > MAX_REGEX_GROUPS {
                        return None;
                    }
                    self.next_group += 1;
                    Some(id)
                };
                let inner = self.parse_alt(depth + 1)?;
                if self.bump() != Some(')') {
                    return None;
                }
                Some(RegexAst::Group {
                    index,
                    inner: Box::new(inner),
                })
            }
            '[' => self.parse_class(),
            '\\' => self.parse_escape_atom(),
            '*' | '+' | '?' => None,
            other => Some(RegexAst::Literal(other)),
        }
    }

    fn parse_escape_atom(&mut self) -> Option<RegexAst> {
        let esc = self.bump()?;
        match esc {
            'd' => Some(RegexAst::Class {
                negated: false,
                items: Arc::from([ClassItem::Digit]),
            }),
            'D' => Some(RegexAst::Class {
                negated: false,
                items: Arc::from([ClassItem::NonDigit]),
            }),
            'w' => Some(RegexAst::Class {
                negated: false,
                items: Arc::from([ClassItem::Word]),
            }),
            'W' => Some(RegexAst::Class {
                negated: false,
                items: Arc::from([ClassItem::NonWord]),
            }),
            's' => Some(RegexAst::Class {
                negated: false,
                items: Arc::from([ClassItem::Space]),
            }),
            'S' => Some(RegexAst::Class {
                negated: false,
                items: Arc::from([ClassItem::NonSpace]),
            }),
            'b' => Some(RegexAst::WordBoundary(false)),
            'B' => Some(RegexAst::WordBoundary(true)),
            'n' => Some(RegexAst::Literal('\n')),
            'r' => Some(RegexAst::Literal('\r')),
            't' => Some(RegexAst::Literal('\t')),
            other => Some(RegexAst::Literal(other)),
        }
    }

    fn parse_class(&mut self) -> Option<RegexAst> {
        let negated = if self.peek() == Some('^') {
            self.bump();
            true
        } else {
            false
        };
        let mut items = Vec::new();
        while let Some(c) = self.bump() {
            if c == ']' && !items.is_empty() {
                return Some(RegexAst::Class {
                    negated,
                    items: Arc::from(items),
                });
            }
            let first = if c == '\\' {
                match self.bump()? {
                    'd' => {
                        items.push(ClassItem::Digit);
                        continue;
                    }
                    'D' => {
                        items.push(ClassItem::NonDigit);
                        continue;
                    }
                    'w' => {
                        items.push(ClassItem::Word);
                        continue;
                    }
                    'W' => {
                        items.push(ClassItem::NonWord);
                        continue;
                    }
                    's' => {
                        items.push(ClassItem::Space);
                        continue;
                    }
                    'S' => {
                        items.push(ClassItem::NonSpace);
                        continue;
                    }
                    'n' => '\n',
                    'r' => '\r',
                    't' => '\t',
                    other => other,
                }
            } else {
                c
            };
            if self.peek() == Some('-') && self.chars.get(self.pos + 1).copied() != Some(']') {
                self.bump();
                let second_raw = self.bump()?;
                let second = if second_raw == '\\' {
                    match self.bump()? {
                        'n' => '\n',
                        'r' => '\r',
                        't' => '\t',
                        other => other,
                    }
                } else {
                    second_raw
                };
                if first <= second {
                    items.push(ClassItem::Range(first, second));
                } else {
                    items.push(ClassItem::Single(first));
                    items.push(ClassItem::Single('-'));
                    items.push(ClassItem::Single(second));
                }
            } else {
                items.push(ClassItem::Single(first));
            }
        }
        None
    }

    fn parse_quantifier(&mut self, atom: RegexAst) -> Option<RegexAst> {
        let (min, max) = match self.peek() {
            Some('*') => {
                self.bump();
                (0, None)
            }
            Some('+') => {
                self.bump();
                (1, None)
            }
            Some('?') => {
                self.bump();
                (0, Some(1))
            }
            Some('{') => {
                let saved = self.pos;
                if let Some(bounds) = self.try_parse_braces() {
                    bounds
                } else {
                    self.pos = saved;
                    return Some(atom);
                }
            }
            _ => return Some(atom),
        };
        let lazy = if self.peek() == Some('?') {
            self.bump();
            true
        } else {
            false
        };
        Some(RegexAst::Repeat {
            inner: Box::new(atom),
            min,
            max,
            lazy,
        })
    }

    fn try_parse_braces(&mut self) -> Option<(usize, Option<usize>)> {
        self.bump()?; // '{'
        let min = self.parse_uint()?;
        match self.peek() {
            Some('}') => {
                self.bump();
                Some((min, Some(min)))
            }
            Some(',') => {
                self.bump();
                if self.peek() == Some('}') {
                    self.bump();
                    Some((min, None))
                } else {
                    let max = self.parse_uint()?;
                    if self.bump() != Some('}') || max < min {
                        return None;
                    }
                    Some((min, Some(max)))
                }
            }
            _ => None,
        }
    }

    fn parse_uint(&mut self) -> Option<usize> {
        let start = self.pos;
        let mut val = 0usize;
        while let Some(c) = self.peek() {
            if let Some(d) = c.to_digit(10) {
                self.bump();
                val = val.checked_mul(10)?.checked_add(d as usize)?;
            } else {
                break;
            }
        }
        if self.pos == start {
            None
        } else {
            Some(val)
        }
    }
}

fn push_regex_op(ops: &mut Vec<RegexOp>, op: RegexOp) -> Option<()> {
    if ops.len() >= MAX_REGEX_OPS {
        return None;
    }
    ops.push(op);
    Some(())
}

fn compile_ast(ast: &RegexAst, ops: &mut Vec<RegexOp>, compile_steps: &mut usize) -> Option<()> {
    *compile_steps = compile_steps.saturating_add(1);
    if *compile_steps > MAX_REGEX_OPS * 2 || ops.len() >= MAX_REGEX_OPS {
        return None;
    }
    match ast {
        RegexAst::Empty => Some(()),
        RegexAst::Literal(c) => push_regex_op(ops, RegexOp::Char(*c)),
        RegexAst::Dot => push_regex_op(ops, RegexOp::Dot),
        RegexAst::Class { negated, items } => push_regex_op(
            ops,
            RegexOp::Class {
                negated: *negated,
                items: Arc::clone(items),
            },
        ),
        RegexAst::AnchorStart => push_regex_op(ops, RegexOp::AnchorStart),
        RegexAst::AnchorEnd => push_regex_op(ops, RegexOp::AnchorEnd),
        RegexAst::WordBoundary(neg) => push_regex_op(ops, RegexOp::WordBoundary(*neg)),
        RegexAst::Seq(items) => {
            for item in items {
                compile_ast(item, ops, compile_steps)?;
            }
            Some(())
        }
        RegexAst::Group { index, inner } => {
            if let Some(idx) = index {
                push_regex_op(ops, RegexOp::Save(idx * 2))?;
                compile_ast(inner, ops, compile_steps)?;
                push_regex_op(ops, RegexOp::Save(idx * 2 + 1))?;
            } else {
                compile_ast(inner, ops, compile_steps)?;
            }
            Some(())
        }
        RegexAst::Alt(branches) => {
            let mut jump_ends = Vec::with_capacity(branches.len());
            for (i, branch) in branches.iter().enumerate() {
                if i + 1 < branches.len() {
                    let split_idx = ops.len();
                    push_regex_op(ops, RegexOp::Split(0, 0))?;
                    let left_start = ops.len();
                    compile_ast(branch, ops, compile_steps)?;
                    let jump_idx = ops.len();
                    push_regex_op(ops, RegexOp::Jump(0))?;
                    jump_ends.push(jump_idx);
                    let right_start = ops.len();
                    ops[split_idx] = RegexOp::Split(left_start, right_start);
                } else {
                    compile_ast(branch, ops, compile_steps)?;
                }
            }
            let end = ops.len();
            for j in jump_ends {
                ops[j] = RegexOp::Jump(end);
            }
            Some(())
        }
        RegexAst::Repeat {
            inner,
            min,
            max,
            lazy,
        } => {
            if *min > MAX_REGEX_OPS {
                return None;
            }
            for _ in 0..*min {
                if ops.len() >= MAX_REGEX_OPS {
                    return None;
                }
                compile_ast(inner, ops, compile_steps)?;
            }
            match max {
                None => {
                    if ops.len().saturating_add(2) > MAX_REGEX_OPS {
                        return None;
                    }
                    let split_idx = ops.len();
                    push_regex_op(ops, RegexOp::Split(0, 0))?;
                    let body_start = ops.len();
                    compile_ast(inner, ops, compile_steps)?;
                    push_regex_op(ops, RegexOp::Jump(split_idx))?;
                    let exit = ops.len();
                    ops[split_idx] = if *lazy {
                        RegexOp::Split(exit, body_start)
                    } else {
                        RegexOp::Split(body_start, exit)
                    };
                }
                Some(m) => {
                    let extra = m.saturating_sub(*min);
                    if extra > MAX_REGEX_OPS || ops.len().saturating_add(extra) > MAX_REGEX_OPS {
                        return None;
                    }
                    for _ in 0..extra {
                        if ops.len() >= MAX_REGEX_OPS {
                            return None;
                        }
                        let split_idx = ops.len();
                        push_regex_op(ops, RegexOp::Split(0, 0))?;
                        let body_start = ops.len();
                        compile_ast(inner, ops, compile_steps)?;
                        let exit = ops.len();
                        ops[split_idx] = if *lazy {
                            RegexOp::Split(exit, body_start)
                        } else {
                            RegexOp::Split(body_start, exit)
                        };
                    }
                }
            }
            Some(())
        }
    }
}

impl CompiledRegex {
    fn parse_spec(spec: &str) -> Option<Self> {
        let (pattern, flags) = if let Some(rest) = spec.strip_prefix('/') {
            if let Some(last_slash) = rest.rfind('/') {
                let pat = &rest[..last_slash];
                let flag_str = &rest[last_slash + 1..];
                if flag_str
                    .chars()
                    .all(|c| matches!(c, 'g' | 'i' | 'm' | 's' | 'u'))
                {
                    (
                        pat,
                        RegexFlags {
                            global: flag_str.contains('g'),
                            ignore_case: flag_str.contains('i'),
                            multiline: flag_str.contains('m'),
                            dot_all: flag_str.contains('s'),
                        },
                    )
                } else {
                    (
                        spec,
                        RegexFlags {
                            global: true,
                            ignore_case: false,
                            multiline: false,
                            dot_all: false,
                        },
                    )
                }
            } else {
                (
                    spec,
                    RegexFlags {
                        global: true,
                        ignore_case: false,
                        multiline: false,
                        dot_all: false,
                    },
                )
            }
        } else {
            (
                spec,
                RegexFlags {
                    global: true,
                    ignore_case: false,
                    multiline: false,
                    dot_all: false,
                },
            )
        };

        let mut parser = RegexParser::new(pattern);
        let ast = parser.parse_alt(0)?;
        if parser.pos != parser.chars.len() {
            return None;
        }
        let mut ops = Vec::new();
        let mut compile_steps = 0usize;
        push_regex_op(&mut ops, RegexOp::Save(0))?;
        compile_ast(&ast, &mut ops, &mut compile_steps)?;
        push_regex_op(&mut ops, RegexOp::Save(1))?;
        push_regex_op(&mut ops, RegexOp::Match)?;

        Some(Self {
            ops,
            num_groups: parser.next_group,
            flags,
        })
    }

    fn match_at(
        &self,
        chars: &[char],
        start_pos: usize,
        steps: &mut usize,
    ) -> Option<Vec<Option<usize>>> {
        let slots_len = self.num_groups * 2;
        let mut stack: Vec<(usize, usize, Vec<Option<usize>>)> =
            vec![(0, start_pos, vec![None; slots_len])];
        let mut visited: HashSet<(usize, usize)> = HashSet::new();

        while let Some((mut pc, mut pos, mut slots)) = stack.pop() {
            loop {
                *steps = steps.saturating_add(1);
                if *steps > MAX_REGEX_STEPS {
                    return None;
                }
                let Some(op) = self.ops.get(pc) else {
                    break;
                };
                match op {
                    RegexOp::Char(expected) => {
                        if let Some(&actual) = chars.get(pos) {
                            if chars_match(actual, *expected, self.flags.ignore_case) {
                                pos += 1;
                                pc += 1;
                                continue;
                            }
                        }
                        break;
                    }
                    RegexOp::Dot => {
                        if let Some(&actual) = chars.get(pos) {
                            if self.flags.dot_all || actual != '\n' {
                                pos += 1;
                                pc += 1;
                                continue;
                            }
                        }
                        break;
                    }
                    RegexOp::Class { negated, items } => {
                        if let Some(&actual) = chars.get(pos) {
                            let hit = items
                                .iter()
                                .any(|it| class_item_matches(it, actual, self.flags.ignore_case));
                            if hit != *negated {
                                pos += 1;
                                pc += 1;
                                continue;
                            }
                        }
                        break;
                    }
                    RegexOp::AnchorStart => {
                        let ok = pos == 0
                            || (self.flags.multiline
                                && pos > 0
                                && chars.get(pos - 1) == Some(&'\n'));
                        if ok {
                            pc += 1;
                            continue;
                        }
                        break;
                    }
                    RegexOp::AnchorEnd => {
                        let ok = pos == chars.len()
                            || (self.flags.multiline && chars.get(pos) == Some(&'\n'));
                        if ok {
                            pc += 1;
                            continue;
                        }
                        break;
                    }
                    RegexOp::WordBoundary(negated) => {
                        let prev_word =
                            pos > 0 && chars.get(pos - 1).copied().is_some_and(is_word_char);
                        let next_word = chars.get(pos).copied().is_some_and(is_word_char);
                        let is_boundary = prev_word != next_word;
                        if is_boundary != *negated {
                            pc += 1;
                            continue;
                        }
                        break;
                    }
                    RegexOp::Save(slot) => {
                        if *slot < slots.len() {
                            slots[*slot] = Some(pos);
                        }
                        pc += 1;
                    }
                    RegexOp::Jump(target) => {
                        if !visited.insert((*target, pos)) {
                            break;
                        }
                        pc = *target;
                    }
                    RegexOp::Split(first, second) => {
                        if stack.len() >= MAX_REGEX_STACK_DEPTH {
                            return None;
                        }
                        // Push fallback (`second`) first so LIFO stack explores `first` first.
                        stack.push((*second, pos, slots.clone()));
                        pc = *first;
                    }
                    RegexOp::Match => {
                        return Some(slots);
                    }
                }
            }
        }
        None
    }

    fn replace_in(&self, input: &str, replacement: &str) -> String {
        let chars: Vec<char> = input.chars().collect();
        let mut out = String::with_capacity(input.len().min(MAX_TEXT_REPLACE_OUTPUT_BYTES));
        let mut pos = 0usize;
        let mut replaced_any = false;
        let mut total_steps = 0usize;

        while pos <= chars.len() && out.len() < MAX_TEXT_REPLACE_OUTPUT_BYTES {
            if (replaced_any && !self.flags.global) || total_steps > MAX_REGEX_STEPS {
                for &c in &chars[pos..] {
                    if !push_char_capped(&mut out, c, MAX_TEXT_REPLACE_OUTPUT_BYTES) {
                        break;
                    }
                }
                break;
            }
            if let Some(slots) = self.match_at(&chars, pos, &mut total_steps) {
                let m_start = slots.first().copied().flatten().unwrap_or(pos);
                let m_end = slots.get(1).copied().flatten().unwrap_or(pos);
                expand_regex_replacement(
                    replacement,
                    &chars,
                    &slots,
                    &mut out,
                    MAX_TEXT_REPLACE_OUTPUT_BYTES,
                );
                replaced_any = true;
                if m_end > m_start {
                    pos = m_end;
                } else {
                    if let Some(&c) = chars.get(pos) {
                        let _ = push_char_capped(&mut out, c, MAX_TEXT_REPLACE_OUTPUT_BYTES);
                    }
                    pos += 1;
                }
            } else if total_steps > MAX_REGEX_STEPS {
                for &c in &chars[pos..] {
                    if !push_char_capped(&mut out, c, MAX_TEXT_REPLACE_OUTPUT_BYTES) {
                        break;
                    }
                }
                break;
            } else if let Some(&c) = chars.get(pos) {
                let _ = push_char_capped(&mut out, c, MAX_TEXT_REPLACE_OUTPUT_BYTES);
                pos += 1;
            } else {
                break;
            }
        }
        out
    }
}

fn push_char_capped(out: &mut String, c: char, max_bytes: usize) -> bool {
    if out.len().saturating_add(c.len_utf8()) > max_bytes {
        return false;
    }
    out.push(c);
    true
}

fn push_str_capped(out: &mut String, s: &str, max_bytes: usize) {
    let remaining = max_bytes.saturating_sub(out.len());
    if remaining == 0 {
        return;
    }
    if s.len() <= remaining {
        out.push_str(s);
        return;
    }
    let mut cut = remaining;
    while cut > 0 && !s.is_char_boundary(cut) {
        cut -= 1;
    }
    out.push_str(&s[..cut]);
}

fn capped_string_replace(chunk: &str, find: &str, replace: &str, max_bytes: usize) -> String {
    if find.is_empty() || !chunk.contains(find) {
        return truncate_utf8_bytes(chunk, max_bytes);
    }
    let mut out = String::with_capacity(chunk.len().min(max_bytes));
    let mut rest = chunk;
    while out.len() < max_bytes {
        let Some(pos) = rest.find(find) else {
            push_str_capped(&mut out, rest, max_bytes);
            break;
        };
        push_str_capped(&mut out, &rest[..pos], max_bytes);
        if out.len() >= max_bytes {
            break;
        }
        push_str_capped(&mut out, replace, max_bytes);
        rest = &rest[pos + find.len()..];
    }
    out
}

fn expand_regex_replacement(
    template: &str,
    chars: &[char],
    slots: &[Option<usize>],
    out: &mut String,
    max_bytes: usize,
) {
    let mut it = template.chars().peekable();
    while let Some(c) = it.next() {
        if out.len() >= max_bytes {
            break;
        }
        if c == '$' {
            match it.peek().copied() {
                Some('$') => {
                    it.next();
                    let _ = push_char_capped(out, '$', max_bytes);
                }
                Some('&') => {
                    it.next();
                    append_capture(chars, slots, 0, out, max_bytes);
                }
                Some(d) if d.is_ascii_digit() => {
                    it.next();
                    let group = (d as u8 - b'0') as usize;
                    append_capture(chars, slots, group, out, max_bytes);
                }
                _ => {
                    let _ = push_char_capped(out, '$', max_bytes);
                }
            }
        } else {
            let _ = push_char_capped(out, c, max_bytes);
        }
    }
}

fn append_capture(
    chars: &[char],
    slots: &[Option<usize>],
    group: usize,
    out: &mut String,
    max_bytes: usize,
) {
    if let (Some(Some(s)), Some(Some(e))) = (slots.get(group * 2), slots.get(group * 2 + 1)) {
        if *s <= *e && *e <= chars.len() {
            for &ch in &chars[*s..*e] {
                if !push_char_capped(out, ch, max_bytes) {
                    break;
                }
            }
        }
    }
}

struct CompiledTextReplaceRules {
    raw_string_rules: String,
    raw_regex_rules: String,
    string_rules: Vec<ReplaceRule>,
    regex_rules: Vec<(ReplaceRule, CompiledRegex)>,
}

impl CompiledTextReplaceRules {
    fn compile(raw_string_rules: &str, raw_regex_rules: &str) -> Self {
        let string_rules = parse_replace_rules(raw_string_rules);
        let regex_rules = parse_replace_rules(raw_regex_rules)
            .into_iter()
            .filter_map(|r| {
                let compiled = CompiledRegex::parse_spec(&r.find)?;
                Some((r, compiled))
            })
            .collect();
        Self {
            raw_string_rules: raw_string_rules.to_owned(),
            raw_regex_rules: raw_regex_rules.to_owned(),
            string_rules,
            regex_rules,
        }
    }
}

struct TextReplacePlugin {
    cache: Mutex<Option<Arc<CompiledTextReplaceRules>>>,
}

impl TextReplacePlugin {
    fn new() -> Self {
        Self {
            cache: Mutex::new(None),
        }
    }

    fn get_or_compile_rules(&self, ctx: &PluginContext<'_>) -> Arc<CompiledTextReplaceRules> {
        let raw_str = ctx.str("stringRules");
        let raw_re = ctx.str("regexRules");
        {
            let guard = self.cache.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(existing) = guard.as_ref() {
                if existing.raw_string_rules == raw_str && existing.raw_regex_rules == raw_re {
                    return Arc::clone(existing);
                }
            }
        }
        let compiled = Arc::new(CompiledTextReplaceRules::compile(raw_str, raw_re));
        let mut guard = self.cache.lock().unwrap_or_else(PoisonError::into_inner);
        *guard = Some(Arc::clone(&compiled));
        compiled
    }

    fn apply_rules(&self, content: &str, ctx: &PluginContext<'_>) -> Option<String> {
        let rules = self.get_or_compile_rules(ctx);
        if rules.string_rules.is_empty() && rules.regex_rules.is_empty() {
            return None;
        }

        let mut current = content.to_owned();

        for rule in &rules.string_rules {
            if !rule.only_if_includes.is_empty() && !current.contains(&rule.only_if_includes) {
                continue;
            }
            current = transform_outside_code(&current, |chunk| {
                capped_string_replace(chunk, &rule.find, &rule.replace, MAX_TEXT_REPLACE_OUTPUT_BYTES)
            });
            if current.len() > MAX_TEXT_REPLACE_OUTPUT_BYTES {
                current = truncate_utf8_bytes(&current, MAX_TEXT_REPLACE_OUTPUT_BYTES);
            }
        }

        for (rule, re) in &rules.regex_rules {
            if !rule.only_if_includes.is_empty() && !current.contains(&rule.only_if_includes) {
                continue;
            }
            current = transform_outside_code(&current, |chunk| re.replace_in(chunk, &rule.replace));
            if current.len() > MAX_TEXT_REPLACE_OUTPUT_BYTES {
                current = truncate_utf8_bytes(&current, MAX_TEXT_REPLACE_OUTPUT_BYTES);
            }
        }

        if current == content {
            None
        } else {
            Some(current)
        }
    }
}

impl NativePlugin for TextReplacePlugin {
    fn spec(&self) -> &'static PluginSpec {
        &TEXT_REPLACE_SPEC
    }

    fn on_enable(&self, ctx: &PluginContext<'_>) {
        let _ = self.get_or_compile_rules(ctx);
        self.sync_theme(ctx);
    }

    fn on_settings_changed(&self, ctx: &PluginContext<'_>) {
        let _ = self.get_or_compile_rules(ctx);
        self.sync_theme(ctx);
    }

    fn on_disable(&self, ctx: &PluginContext<'_>) {
        *self.cache.lock().unwrap_or_else(PoisonError::into_inner) = None;
        ctx.clear_css();
        ctx.clear_semantic_tokens();
    }

    fn dynamic_css(&self, _ctx: &PluginContext<'_>) -> Option<String> {
        Some(".vc-textreplace-rule { display: flex; gap: 8px; align-items: center; }".to_owned())
    }

    fn on_outgoing_message(&self, msg: &mut Value, ctx: &PluginContext<'_>) -> bool {
        mutate_json_content(msg, |c| self.apply_rules(c, ctx))
    }

    fn on_edit_message(&self, content: &mut String, ctx: &PluginContext<'_>) -> bool {
        if let Some(updated) = self.apply_rules(content, ctx) {
            *content = updated;
            true
        } else {
            false
        }
    }
}

// ===========================================================================
// 13. Unindent
// ===========================================================================

static UNINDENT_SPEC: PluginSpec = PluginSpec {
    id: "unindent",
    name: "Unindent",
    description: "Trims leading indentation from codeblocks",
    authors: &["aerosstube"],
    tags: &["Chat", "Utility"],
    required: false,
    hidden: false,
    requires_restart: true,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps(HookCaps::OUTGOING_MESSAGE.0 | HookCaps::EDIT_MESSAGE.0),
    settings: &[],
};

struct UnindentPlugin;

fn unindent_body(body: &str) -> String {
    let expanded = body.replace('\t', "    ");
    let min_indent = expanded
        .split('\n')
        .filter(|line| line.chars().any(|c| !c.is_whitespace()))
        .map(|line| line.bytes().take_while(|&b| b == b' ').count())
        .min()
        .unwrap_or(0);

    if min_indent == 0 {
        return expanded;
    }

    let mut out = String::with_capacity(expanded.len());
    for (idx, line) in expanded.split('\n').enumerate() {
        if idx > 0 {
            out.push('\n');
        }
        let leading_spaces = line.bytes().take_while(|&b| b == b' ').count();
        let strip = leading_spaces.min(min_indent);
        out.push_str(&line[strip..]);
    }
    out
}

/// Trims common leading indentation inside every fenced Markdown code block (```...```).
pub fn unindent_codeblocks(text: &str) -> Option<String> {
    if !text.contains("```") {
        return None;
    }
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut i = 0usize;
    let mut changed = false;

    while i < bytes.len() {
        if bytes[i] == b'`' {
            let mut ticks = 0usize;
            while i + ticks < bytes.len() && bytes[i + ticks] == b'`' {
                ticks += 1;
            }
            if ticks >= 3 {
                let open_end = i + ticks;
                let mut j = open_end;
                let mut close_pos = None;
                while j < bytes.len() {
                    if bytes[j] == b'`' {
                        let mut c = 0usize;
                        while j + c < bytes.len() && bytes[j + c] == b'`' {
                            c += 1;
                        }
                        if c == ticks {
                            close_pos = Some(j);
                            break;
                        }
                        j += c;
                    } else {
                        j += 1;
                    }
                }
                if let Some(cpos) = close_pos {
                    let inner = &text[open_end..cpos];
                    let fence = &text[i..open_end];
                    out.push_str(fence);
                    if let Some(nl) = inner.find('\n') {
                        let header = &inner[..nl];
                        let is_lang_tag = !header.contains(' ') && !header.contains('\t');
                        if is_lang_tag {
                            out.push_str(header);
                            out.push('\n');
                            let body = &inner[nl + 1..];
                            let unindented = unindent_body(body);
                            if unindented != body {
                                changed = true;
                            }
                            out.push_str(&unindented);
                        } else {
                            let unindented = unindent_body(inner);
                            if unindented != inner {
                                changed = true;
                            }
                            out.push_str(&unindented);
                        }
                    } else {
                        out.push_str(inner);
                    }
                    out.push_str(fence);
                    i = cpos + ticks;
                    continue;
                }
            }
            out.push_str(&text[i..i + ticks]);
            i += ticks;
            continue;
        }
        let Some(ch) = text[i..].chars().next() else {
            break;
        };
        out.push(ch);
        i += ch.len_utf8();
    }

    if changed && out != text {
        Some(out)
    } else {
        None
    }
}

impl NativePlugin for UnindentPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &UNINDENT_SPEC
    }

    fn on_outgoing_message(&self, msg: &mut Value, _ctx: &PluginContext<'_>) -> bool {
        mutate_json_content(msg, unindent_codeblocks)
    }

    fn on_edit_message(&self, content: &mut String, _ctx: &PluginContext<'_>) -> bool {
        if let Some(updated) = unindent_codeblocks(content) {
            *content = updated;
            true
        } else {
            false
        }
    }
}

// ===========================================================================
// 14. UnsuppressEmbeds
// ===========================================================================

static UNSUPPRESS_EMBEDS_SPEC: PluginSpec = PluginSpec {
    id: "unsuppressEmbeds",
    name: "UnsuppressEmbeds",
    description: "Allows you to unsuppress embeds in messages",
    authors: &["aerosstube"],
    tags: &["Chat", "Utility"],
    required: false,
    hidden: false,
    requires_restart: false,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps::INCOMING_MESSAGE,
    settings: &[],
};

struct UnsuppressEmbedsPlugin;

fn unsuppress_recursive(msg: &mut Value) -> bool {
    let Some(obj) = msg.as_object_mut() else {
        return false;
    };
    let mut modified = clear_u64_flag_field(obj, "flags", MSG_FLAG_SUPPRESS_EMBEDS);
    if let Some(referenced) = obj.get_mut("referenced_message") {
        if unsuppress_recursive(referenced) {
            modified = true;
        }
    }
    modified
}

impl NativePlugin for UnsuppressEmbedsPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &UNSUPPRESS_EMBEDS_SPEC
    }

    fn on_incoming_message(&self, msg: &mut Value, _ctx: &PluginContext<'_>) -> bool {
        unsuppress_recursive(msg)
    }
}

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
    requires_restart: true,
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
struct ValidReplyCache {
    messages: HashMap<(String, String), Value>,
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

struct ValidReplyPlugin {
    cache: Mutex<ValidReplyCache>,
}

impl ValidReplyPlugin {
    fn new() -> Self {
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
    requires_restart: true,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps(HookCaps::INCOMING_MESSAGE.0 | HookCaps::LOCAL_STORE.0),
    settings: &[],
};

#[derive(Default)]
struct ValidUserCache {
    users: HashMap<String, Value>,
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

struct ValidUserPlugin {
    cache: Mutex<ValidUserCache>,
}

impl ValidUserPlugin {
    fn new() -> Self {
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
    requires_restart: true,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps(HookCaps::INCOMING_MESSAGE.0 | HookCaps::DYNAMIC_THEME.0),
    settings: WHO_REACTED_SETTINGS,
};

#[derive(Clone, Debug, Serialize, Deserialize)]
struct ReactorAvatar {
    user_id: String,
    username: String,
    avatar_url: String,
}

#[derive(Default)]
struct WhoReactedCache {
    reactors: HashMap<(String, String), Vec<ReactorAvatar>>,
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
    fn get(&self, msg_id: &str, emoji_key: &str) -> Option<&[ReactorAvatar]> {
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

struct WhoReactedPlugin {
    cache: Mutex<WhoReactedCache>,
}

impl WhoReactedPlugin {
    fn new() -> Self {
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

// ===========================================================================
// Comprehensive Unit Tests
// ===========================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use phencord_common::PhencordConfig;

    fn make_snowflake_for_ms(ts_ms: u64) -> String {
        let shifted = ts_ms.saturating_sub(DISCORD_EPOCH_MS) << 22;
        shifted.to_string()
    }

    #[test]
    fn batch_metadata_integrity() {
        let list = plugins();
        assert_eq!(list.len(), 17, "expected exactly 17 message_pipeline plugins");

        let mut ids = HashSet::new();
        for p in &list {
            let spec = p.spec();
            assert!(ids.insert(spec.id), "duplicate plugin id: {}", spec.id);
            assert!(
                !spec.default_enabled,
                "plugin {} must be lazy (default_enabled: false)",
                spec.id
            );
            assert!(!spec.name.is_empty());
            assert!(!spec.description.is_empty());
            assert!(!spec.authors.is_empty());
            assert!(!spec.tags.is_empty());
        }

        for expected in [
            "iLoveSpam",
            "messageClickActions",
            "messageLatency",
            "messageLinkEmbeds",
            "messageLogger",
            "noBlockedMessages",
            "noUnblockToJump",
            "previewMessage",
            "quickReply",
            "sendTimestamps",
            "silentMessageToggle",
            "textReplace",
            "unindent",
            "unsuppressEmbeds",
            "validReply",
            "validUser",
            "whoReacted",
        ] {
            assert!(ids.contains(expected), "missing plugin id {expected}");
        }

        let mle_spec = list
            .iter()
            .find(|p| p.spec().id == "messageLinkEmbeds")
            .expect("messageLinkEmbeds")
            .spec();
        assert_eq!(
            mle_spec.dependencies,
            &[
                "_api/messageAccessories",
                "_api/messageUpdater",
                "_api/userSettings"
            ]
        );
        let ml_spec = list
            .iter()
            .find(|p| p.spec().id == "messageLogger")
            .expect("messageLogger")
            .spec();
        assert_eq!(ml_spec.dependencies, &["_api/messageUpdater"]);
    }

    #[test]
    fn text_replace_string_and_regex_rules_respect_codeblocks_and_guards() {
        let plugin = TextReplacePlugin::new();
        let mut cfg = PhencordConfig::default();
        cfg.set_plugin_setting(
            "textReplace",
            "stringRules",
            Value::String(
                "shrug=>¯\\_(ツ)_/¯\nsecret=>REDACTED||trigger".to_owned(),
            ),
        );
        cfg.set_plugin_setting(
            "textReplace",
            "regexRules",
            Value::String(
                json!([
                    {
                        "name": "swap-pair",
                        "find": "/(\\w+):(\\d+)/gi",
                        "replace": "[$2=$1]",
                        "onlyIfIncludes": ""
                    },
                    {
                        "name": "guarded",
                        "find": "/foo+/gi",
                        "replace": "BAR",
                        "onlyIfIncludes": "allow"
                    }
                ])
                .to_string(),
            ),
        );
        let ctx = PluginContext::new(plugin.spec(), &cfg);

        // Without guard word: `secret` and `fooo` must remain untouched; code blocks untouched.
        let mut msg = json!({
            "content": "shrug item:42 secret fooo `shrug item:99` ```\nshrug item:11\n```"
        });
        assert!(plugin.on_outgoing_message(&mut msg, &ctx));
        assert_eq!(
            msg["content"],
            "¯\\_(ツ)_/¯ [42=item] secret fooo `shrug item:99` ```\nshrug item:11\n```"
        );

        // With guard words on edit message: both guarded string & regex rules fire.
        let mut edit_text = "trigger allow secret foooo `foooo`".to_owned();
        assert!(plugin.on_edit_message(&mut edit_text, &ctx));
        assert_eq!(edit_text, "trigger allow REDACTED BAR `foooo`");
    }

    #[test]
    fn unindent_strips_common_leading_indent_on_send_and_edit() {
        let plugin = UnindentPlugin;
        let cfg = PhencordConfig::default();
        let ctx = PluginContext::new(plugin.spec(), &cfg);

        let raw = "Look:\n```rust\n    fn main() {\n        println!(\"hi\");\n    }\n```\nOutside: `   keep   `";
        let expected = "Look:\n```rust\nfn main() {\n    println!(\"hi\");\n}\n```\nOutside: `   keep   `";

        let mut msg = json!({ "content": raw });
        assert!(plugin.on_outgoing_message(&mut msg, &ctx));
        assert_eq!(msg["content"], expected);

        // Already unindented returns false.
        assert!(!plugin.on_outgoing_message(&mut msg, &ctx));

        // Edit hook works identically (including tab expansion).
        let mut edit = "```py\n\t\tdef f():\n\t\t\treturn 1\n```".to_owned();
        assert!(plugin.on_edit_message(&mut edit, &ctx));
        assert_eq!(edit, "```py\ndef f():\n    return 1\n```");
    }

    #[test]
    fn silent_message_toggle_flags_auto_disable_and_channel_reset() {
        let plugin = SilentMessageTogglePlugin::new();
        let mut cfg = PhencordConfig::default();
        cfg.set_plugin_setting("silentMessageToggle", "autoDisable", Value::Bool(true));
        cfg.set_plugin_setting("silentMessageToggle", "persistState", Value::Bool(false));
        let ctx = PluginContext::new(plugin.spec(), &cfg);

        // Must NOT unconditionally arm on enable when persistState is false / not stored armed.
        plugin.on_enable(&ctx);
        assert!(!plugin.is_armed());

        let mut m0 = json!({ "channel_id": "100", "content": "normal ping", "flags": 0 });
        assert!(!plugin.on_outgoing_message(&mut m0, &ctx));
        assert_eq!(m0["flags"].as_u64(), Some(0));
        assert_eq!(m0["content"], "normal ping");

        // Explicit `@silent ` prefix sets SUPPRESS_NOTIFICATIONS and strips literal prefix cleanly.
        let mut m_explicit = json!({ "channel_id": "100", "content": "@silent whisper", "flags": 0 });
        assert!(plugin.on_outgoing_message(&mut m_explicit, &ctx));
        assert_eq!(
            m_explicit["flags"].as_u64(),
            Some(MSG_FLAG_SUPPRESS_NOTIFICATIONS)
        );
        assert_eq!(m_explicit["content"], "whisper");

        // Explicitly armed: sets flag (1 << 12) ONLY without prepending `@silent `, then auto-disarms.
        plugin.set_armed(true, &ctx);
        assert!(plugin.is_armed());
        let mut m1 = json!({ "channel_id": "100", "content": "quiet ping", "flags": 0 });
        assert!(plugin.on_outgoing_message(&mut m1, &ctx));
        assert_eq!(m1["flags"].as_u64(), Some(MSG_FLAG_SUPPRESS_NOTIFICATIONS));
        assert_eq!(m1["content"], "quiet ping");
        assert!(!plugin.is_armed());

        // Second message is NOT silenced because autoDisable disarmed the toggle.
        let mut m2 = json!({ "channel_id": "100", "content": "loud ping", "flags": 0 });
        assert!(!plugin.on_outgoing_message(&mut m2, &ctx));
        assert_eq!(m2["flags"].as_u64(), Some(0));

        // Re-arm with autoDisable=false, then switch channel -> persistState=false disarms it.
        cfg.set_plugin_setting("silentMessageToggle", "autoDisable", Value::Bool(false));
        let ctx2 = PluginContext::new(plugin.spec(), &cfg);
        plugin.set_armed(true, &ctx2);
        let mut m3 = json!({ "channel_id": "100", "content": "same ch" });
        assert!(plugin.on_outgoing_message(&mut m3, &ctx2));
        assert_eq!(m3["flags"].as_u64(), Some(MSG_FLAG_SUPPRESS_NOTIFICATIONS));
        assert_eq!(m3["content"], "same ch");
        assert!(plugin.is_armed());

        let mut m4 = json!({ "channel_id": "200", "content": "other ch" });
        assert!(!plugin.on_outgoing_message(&mut m4, &ctx2));
        assert!(!plugin.is_armed());
    }

    #[test]
    fn send_timestamps_rewrites_dates_times_slash_ts_and_relative_offsets() {
        // Fixed reference: 2026-05-01 10:00:00 UTC -> 1777629600
        let now_unix = days_from_civil(2026, 5, 1) * 86_400 + 10 * 3600;
        let expected_date = days_from_civil(2026, 5, 1) * 86_400 + 14 * 3600 + 30 * 60;

        let out = rewrite_timestamps_at(
            "Meet at 2026-05-01 14:30 or 14:30, in +30m, or /ts +2h:t! Keep `14:30` and https://x.test:8080/a and <t:123:f>",
            now_unix,
        )
        .expect("timestamps should be rewritten");

        assert_eq!(
            out,
            format!(
                "Meet at <t:{expected_date}:f> or <t:{expected_date}:t>, in <t:{}:R>, or <t:{}:t>! Keep `14:30` and https://x.test:8080/a and <t:123:f>",
                now_unix + 1800,
                now_unix + 7200,
            )
        );

        // Respects replaceMessageContents = false.
        let plugin = SendTimestampsPlugin;
        let mut cfg = PhencordConfig::default();
        cfg.set_plugin_setting(
            "sendTimestamps",
            "replaceMessageContents",
            Value::Bool(false),
        );
        let ctx = PluginContext::new(plugin.spec(), &cfg);
        let mut msg = json!({ "content": "See you at 2026-05-01 14:30" });
        assert!(!plugin.on_outgoing_message(&mut msg, &ctx));
        assert_eq!(msg["content"], "See you at 2026-05-01 14:30");

        // Enabled setting rewrites outgoing message.
        cfg.set_plugin_setting(
            "sendTimestamps",
            "replaceMessageContents",
            Value::Bool(true),
        );
        let ctx_on = PluginContext::new(plugin.spec(), &cfg);
        assert!(plugin.on_outgoing_message(&mut msg, &ctx_on));
        assert_eq!(msg["content"], format!("See you at <t:{expected_date}:f>"));
    }

    #[test]
    fn unsuppress_embeds_clears_flag_bit_2() {
        let plugin = UnsuppressEmbedsPlugin;
        let cfg = PhencordConfig::default();
        let ctx = PluginContext::new(plugin.spec(), &cfg);

        let mut msg = json!({
            "id": "123456789012345678",
            "flags": MSG_FLAG_SUPPRESS_EMBEDS | MSG_FLAG_SUPPRESS_NOTIFICATIONS,
            "referenced_message": {
                "id": "123456789012345670",
                "flags": MSG_FLAG_SUPPRESS_EMBEDS
            }
        });
        assert!(plugin.on_incoming_message(&mut msg, &ctx));
        assert_eq!(msg["flags"].as_u64(), Some(MSG_FLAG_SUPPRESS_NOTIFICATIONS));
        assert_eq!(msg["referenced_message"]["flags"].as_u64(), Some(0));

        // Second pass does nothing.
        assert!(!plugin.on_incoming_message(&mut msg, &ctx));
    }

    #[test]
    fn message_logger_tracks_edits_deletes_filters_lru_and_css() {
        let _theme_guard = crate::plugins::api::THEME_TEST_LOCK
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let plugin = MessageLoggerPlugin::with_capacity(2);
        let mut cfg = PhencordConfig::default();
        cfg.set_plugin_setting("messageLogger", "ignoreBots", Value::Bool(true));
        cfg.set_plugin_setting("messageLogger", "ignoreUsers", Value::String("999".to_owned()));
        cfg.set_plugin_setting("messageLogger", "deleteStyle", Value::String("overlay".to_owned()));
        cfg.set_plugin_setting("messageLogger", "inlineEdits", Value::Bool(true));
        let ctx = PluginContext::new(plugin.spec(), &cfg);

        // CSS reflects overlay style.
        let css = plugin.dynamic_css(&ctx).expect("CSS present");
        assert!(css.contains("rgba(240, 71, 71, 0.16)"));

        // Ignored bot message is skipped.
        let mut bot_msg = json!({
            "id": "10", "channel_id": "1",
            "author": { "id": "55", "username": "Bot", "bot": true },
            "content": "beep"
        });
        assert!(!plugin.on_incoming_message(&mut bot_msg, &ctx));

        // Ignored user is skipped.
        let mut ignored_user = json!({
            "id": "11", "channel_id": "1",
            "author": { "id": "999", "username": "Muted" },
            "content": "skip me"
        });
        assert!(!plugin.on_incoming_message(&mut ignored_user, &ctx));

        // Normal message seen first time -> cached, not modified.
        let mut m1 = json!({
            "id": "101", "channel_id": "1", "guild_id": "7",
            "author": { "id": "42", "username": "Alice" },
            "content": "hello world",
            "attachments": [{ "id": "a1", "url": "https://cdn.discordapp.com/attachments/1/a1/img.png" }]
        });
        assert!(!plugin.on_incoming_message(&mut m1, &ctx));

        // Edit event -> inline edit history appended & logged.
        let mut m1_edit = json!({
            "id": "101", "channel_id": "1", "guild_id": "7",
            "author": { "id": "42", "username": "Alice" },
            "content": "hello rust",
            "edited_timestamp": "2026-05-01T12:00:00.000Z"
        });
        assert!(plugin.on_incoming_message(&mut m1_edit, &ctx));
        assert_eq!(m1_edit["content"], "~~hello world~~ *(edited)*\nhello rust");
        assert!(m1_edit.get("_phencord_message_logger").is_none());

        // Delete event -> restores content & attachment.
        let mut m1_del = json!({
            "id": "101", "channel_id": "1", "guild_id": "7",
            "author": { "id": "42", "username": "Alice" },
            "content": "",
            "deleted": true
        });
        assert!(plugin.on_incoming_message(&mut m1_del, &ctx));
        assert_eq!(m1_del["content"], "[Deleted] hello rust");
        assert_eq!(m1_del["attachments"].as_array().map(Vec::len), Some(1));

        // LRU eviction check (capacity = 2): insert 102 and 103 -> 101 evicted.
        let mut m2 = json!({ "id": "102", "channel_id": "1", "author": { "id": "42", "username": "A" }, "content": "two" });
        let mut m3 = json!({ "id": "103", "channel_id": "1", "author": { "id": "42", "username": "A" }, "content": "three" });
        plugin.on_incoming_message(&mut m2, &ctx);
        plugin.on_incoming_message(&mut m3, &ctx);
        {
            let st = plugin.state.lock().unwrap_or_else(PoisonError::into_inner);
            assert_eq!(st.entries.len(), 2);
            assert!(!st.entries.contains_key("101"));
        }

        // Per-message edits vec is strictly capped at MESSAGE_LOGGER_MAX_EDITS_PER_MSG (32).
        for step in 1..=45 {
            let mut edit = json!({
                "id": "103",
                "channel_id": "1",
                "author": { "id": "42", "username": "A" },
                "content": format!("rev-{step}")
            });
            assert!(plugin.on_incoming_message(&mut edit, &ctx));
        }
        {
            let st = plugin.state.lock().unwrap_or_else(PoisonError::into_inner);
            let entry = st.entries.get("103").expect("103 cached");
            assert_eq!(entry.edits.len(), MESSAGE_LOGGER_MAX_EDITS_PER_MSG);
            assert_eq!(
                entry.edits.last().map(|e| e.content.as_str()),
                Some("rev-44")
            );
        }

        // on_disable clears RAM cache cleanly.
        plugin.on_disable(&ctx);
        let st = plugin.state.lock().unwrap_or_else(PoisonError::into_inner);
        assert!(st.entries.is_empty());
        assert!(st.order.is_empty());
    }

    #[test]
    fn message_latency_annotates_slow_messages_and_respects_ignore_self() {
        let plugin = MessageLatencyPlugin;
        let mut cfg = PhencordConfig::default();
        cfg.set_plugin_setting("messageLatency", "latency", Value::from(2.0));
        cfg.set_plugin_setting("messageLatency", "showMillis", Value::Bool(true));
        cfg.set_plugin_setting("messageLatency", "ignoreSelf", Value::Bool(true));
        let ctx = PluginContext::new(plugin.spec(), &cfg);

        let sent_ms = 1_750_000_000_000u64;
        let nonce = make_snowflake_for_ms(sent_ms);
        let id = make_snowflake_for_ms(sent_ms + 3_450);

        // Self message ignored when ignoreSelf = true.
        let mut self_msg = json!({
            "id": id,
            "nonce": nonce,
            "is_self": true,
            "content": "my slow msg"
        });
        assert!(!plugin.on_incoming_message(&mut self_msg, &ctx));

        // Other user's slow message annotated with milliseconds.
        let mut slow_msg = json!({
            "id": id,
            "nonce": nonce,
            "content": "laggy"
        });
        assert!(plugin.on_incoming_message(&mut slow_msg, &ctx));
        assert_eq!(slow_msg["content"], "laggy [⏱ 3.450s]");
        assert!(slow_msg.get("_phencord_latency").is_none());

        // Message without `nonce` must NEVER be mutated with a wall-clock fallback badge.
        let mut no_nonce_msg = json!({
            "id": id,
            "content": "historical message"
        });
        assert!(!plugin.on_incoming_message(&mut no_nonce_msg, &ctx));
        assert_eq!(no_nonce_msg["content"], "historical message");

        // Fast message under threshold is untouched.
        let fast_id = make_snowflake_for_ms(sent_ms + 500);
        let mut fast_msg = json!({
            "id": fast_id,
            "nonce": nonce,
            "content": "fast"
        });
        assert!(!plugin.on_incoming_message(&mut fast_msg, &ctx));
    }

    #[test]
    fn ilove_spam_strips_spam_collapse_and_spammer_flags() {
        let plugin = ILoveSpamPlugin;
        let cfg = PhencordConfig::default();
        let ctx = PluginContext::new(plugin.spec(), &cfg);

        let mut msg = json!({
            "id": "123456789012345678",
            "flags": MSG_FLAG_SPAM_COLLAPSE | MSG_FLAG_SUPPRESS_EMBEDS,
            "spam": true,
            "author": { "id": "500", "username": "suspect", "public_flags": USER_FLAG_SPAMMER }
        });
        assert!(plugin.on_incoming_message(&mut msg, &ctx));
        assert_eq!(msg["flags"].as_u64(), Some(MSG_FLAG_SUPPRESS_EMBEDS));
        assert_eq!(msg["spam"], Value::Bool(false));
        assert_eq!(msg["author"]["public_flags"].as_u64(), Some(0));
    }

    #[test]
    fn no_blocked_messages_and_no_unblock_to_jump_work_as_configured() {
        let blocker = NoBlockedMessagesPlugin::new();
        blocker.add_blocked_id("666");
        blocker.add_ignored_id("777");

        let mut cfg = PhencordConfig::default();
        cfg.set_plugin_setting("noBlockedMessages", "ignoreMessages", Value::Bool(true));
        cfg.set_plugin_setting("noBlockedMessages", "applyToIgnoredUsers", Value::Bool(false));
        let ctx = PluginContext::new(blocker.spec(), &cfg);

        // Blocked user message redacted completely.
        let mut blocked = json!({
            "id": "1",
            "author": { "id": "666", "username": "troll" },
            "content": "annoying spam",
            "embeds": [{ "title": "x" }]
        });
        assert!(blocker.on_incoming_message(&mut blocked, &ctx));
        assert_eq!(blocked["content"], "");
        assert_eq!(blocked["embeds"].as_array().map(Vec::len), Some(0));
        assert!(blocked.get("_phencord_blocked_hidden").is_none());

        // Ignored user passes when applyToIgnoredUsers = false.
        let mut ignored = json!({
            "id": "2",
            "author": { "id": "777", "username": "quiet" },
            "content": "hello"
        });
        assert!(!blocker.on_incoming_message(&mut ignored, &ctx));
        assert_eq!(ignored["content"], "hello");

        // Ignored user redacted when applyToIgnoredUsers = true.
        cfg.set_plugin_setting("noBlockedMessages", "applyToIgnoredUsers", Value::Bool(true));
        let ctx2 = PluginContext::new(blocker.spec(), &cfg);
        assert!(blocker.on_incoming_message(&mut ignored, &ctx2));
        assert_eq!(ignored["content"], "");

        // NoUnblockToJump clears jump gates and validates snowflakes in direct jump URLs.
        let jump = NoUnblockToJumpPlugin;
        let jump_ctx = PluginContext::new(jump.spec(), &cfg);
        let mut reply = json!({
            "id": "99",
            "message_reference": {
                "guild_id": "100000000000000010",
                "channel_id": "200000000000000020",
                "message_id": "300000000000000030"
            },
            "referenced_message": { "id": "300000000000000030", "blocked": true, "flags": MSG_FLAG_SPAM_COLLAPSE }
        });
        assert!(jump.on_incoming_message(&mut reply, &jump_ctx));
        assert_eq!(reply["referenced_message"]["flags"].as_u64(), Some(0));
        assert!(reply.get("_phencord_direct_jump").is_none());
        assert_eq!(
            build_direct_jump_url(reply["message_reference"].as_object().unwrap()).as_deref(),
            Some("https://discord.com/channels/100000000000000010/200000000000000020/300000000000000030")
        );
        // Rejects non-snowflake injection in message_reference.
        let bad_ref = json!({ "guild_id": "../evil", "channel_id": "200000000000000020", "message_id": "300000000000000030" });
        assert!(build_direct_jump_url(bad_ref.as_object().unwrap()).is_none());
    }

    #[test]
    fn message_link_embeds_valid_reply_valid_user_and_helpers() {
        let _theme_guard = crate::plugins::api::THEME_TEST_LOCK
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        // MessageLinkEmbeds
        let mle = MessageLinkEmbedsPlugin::new();
        let mut cfg = PhencordConfig::default();
        cfg.set_plugin_setting(
            "messageLinkEmbeds",
            "automodEmbeds",
            Value::String("always".to_owned()),
        );
        cfg.set_plugin_setting("messageLinkEmbeds", "messageBackgroundColor", Value::Bool(true));
        let mle_ctx = PluginContext::new(mle.spec(), &cfg);

        let mut target = json!({
            "id": "123456789012345678",
            "channel_id": "987654321098765432",
            "guild_id": "111111111111111111",
            "type": 0,
            "author": {
                "id": "420000000000000042",
                "username": "Bob",
                "discriminator": "0",
                "avatar": null
            },
            "content": "Pinned announcement",
            "timestamp": "2026-05-01T12:00:00.000Z",
            "tts": false,
            "mention_everyone": false,
            "pinned": true,
            "mentions": [],
            "mention_roles": [],
            "attachments": [],
            "embeds": []
        });
        mle.on_incoming_message(&mut target, &mle_ctx);

        let mut linker = json!({
            "id": "123456789012345679",
            "channel_id": "987654321098765432",
            "guild_id": "111111111111111111",
            "author": { "id": "43", "username": "Carol" },
            "content": "See https://discord.com/channels/111111111111111111/987654321098765432/123456789012345678"
        });
        assert!(mle.on_incoming_message(&mut linker, &mle_ctx));
        assert_eq!(linker["embeds"][0]["type"], "auto_moderation_message");
        assert_eq!(linker["embeds"][0]["description"], "Pinned announcement");
        assert_eq!(linker["embeds"][0]["color"], 0x313338);

        // clearMessageCache clears ONCE on setting transition, not on every subsequent message.
        cfg.set_plugin_setting(
            "messageLinkEmbeds",
            "clearMessageCache",
            Value::String("clear-1".to_owned()),
        );
        let mle_ctx_clear = PluginContext::new(mle.spec(), &cfg);
        mle.on_settings_changed(&mle_ctx_clear);
        let mut target_b = json!({
            "id": "123456789012345681",
            "channel_id": "987654321098765432",
            "guild_id": "111111111111111111",
            "author": { "id": "42", "username": "Bob" },
            "content": "Still cached while token unchanged"
        });
        mle.on_incoming_message(&mut target_b, &mle_ctx_clear);
        let mut linker_b = json!({
            "id": "123456789012345682",
            "channel_id": "987654321098765432",
            "guild_id": "111111111111111111",
            "author": { "id": "43", "username": "Carol" },
            "content": "See https://discord.com/channels/111111111111111111/987654321098765432/123456789012345681"
        });
        assert!(mle.on_incoming_message(&mut linker_b, &mle_ctx_clear));
        assert_eq!(
            linker_b["embeds"][0]["description"],
            "Still cached while token unchanged"
        );
        mle.on_disable(&mle_ctx_clear);

        // ValidReply: hydrates ONLY absent `referenced_message` from genuine cached messages,
        // never overwrites explicit `referenced_message: null` (deleted message), and never
        // fabricates fake stubs.
        let vr = ValidReplyPlugin::new();
        let vr_ctx = PluginContext::new(vr.spec(), &cfg);
        vr.on_incoming_message(&mut target, &vr_ctx);
        let mut orphan_reply = json!({
            "id": "123456789012345680",
            "channel_id": "987654321098765432",
            "author": { "id": "430000000000000043", "username": "Carol", "avatar": null },
            "content": "Agree!",
            "timestamp": "2026-05-01T12:01:00.000Z",
            "tts": false,
            "mention_everyone": false,
            "pinned": false,
            "message_reference": {
                "channel_id": "987654321098765432",
                "message_id": "123456789012345678"
            }
        });
        assert!(vr.on_incoming_message(&mut orphan_reply, &vr_ctx));
        assert_eq!(
            orphan_reply["referenced_message"]["content"],
            "Pinned announcement"
        );
        assert_eq!(orphan_reply["referenced_message"]["tts"], Value::Bool(false));
        assert_eq!(
            orphan_reply["referenced_message"]["mention_everyone"],
            Value::Bool(false)
        );
        assert_eq!(orphan_reply["referenced_message"]["pinned"], Value::Bool(true));

        // Explicit `referenced_message: null` (deleted original message) must NOT be overwritten.
        let mut deleted_ref_reply = json!({
            "id": "123456789012345684",
            "channel_id": "987654321098765432",
            "author": { "id": "430000000000000043", "username": "Carol", "avatar": null },
            "content": "Replied to deleted",
            "timestamp": "2026-05-01T12:01:30.000Z",
            "tts": false,
            "mention_everyone": false,
            "pinned": false,
            "message_reference": {
                "channel_id": "987654321098765432",
                "message_id": "123456789012345678"
            },
            "referenced_message": null
        });
        assert!(!vr.on_incoming_message(&mut deleted_ref_reply, &vr_ctx));
        assert!(deleted_ref_reply["referenced_message"].is_null());

        let mut uncached_orphan = json!({
            "id": "123456789012345683",
            "channel_id": "987654321098765432",
            "author": { "id": "430000000000000043", "username": "Carol", "avatar": null },
            "content": "Missing ref",
            "timestamp": "2026-05-01T12:02:00.000Z",
            "tts": false,
            "mention_everyone": false,
            "pinned": false,
            "message_reference": {
                "channel_id": "987654321098765432",
                "message_id": "999999999999999999"
            },
            "referenced_message": null
        });
        assert!(!vr.on_incoming_message(&mut uncached_orphan, &vr_ctx));
        assert!(uncached_orphan["referenced_message"].is_null());
        vr.on_disable(&vr_ctx);
        assert!(vr.cache.lock().unwrap_or_else(PoisonError::into_inner).messages.is_empty());

        // ValidUser: hydrates ONLY from genuine cached users, never fabricates incomplete fakes.
        let vu = ValidUserPlugin::new();
        let vu_ctx = PluginContext::new(vu.spec(), &cfg);
        let mut msg_uncached_mention = json!({
            "id": "200",
            "author": { "id": "111111111111111111", "username": "Alice", "avatar": null },
            "content": "Hey <@222222222222222222>!",
            "mentions": []
        });
        assert!(!vu.on_incoming_message(&mut msg_uncached_mention, &vu_ctx));
        assert_eq!(msg_uncached_mention["mentions"].as_array().map(Vec::len), Some(0));

        // Seed genuine user 222222222222222222 into ValidUser cache.
        let mut real_user_msg = json!({
            "id": "201",
            "author": {
                "id": "222222222222222222",
                "username": "BobReal",
                "discriminator": "0",
                "avatar": "hash_abc"
            },
            "content": "I am real"
        });
        assert!(!vu.on_incoming_message(&mut real_user_msg, &vu_ctx));

        let mut msg_with_mention = json!({
            "id": "202",
            "author": { "id": "111111111111111111", "username": "Alice", "avatar": null },
            "content": "Hey <@222222222222222222>!",
            "mentions": []
        });
        assert!(vu.on_incoming_message(&mut msg_with_mention, &vu_ctx));
        assert_eq!(msg_with_mention["mentions"][0]["id"], "222222222222222222");
        assert_eq!(msg_with_mention["mentions"][0]["username"], "BobReal");
        assert_eq!(msg_with_mention["mentions"][0]["avatar"], "hash_abc");
        vu.on_disable(&vu_ctx);
        assert!(vu.cache.lock().unwrap_or_else(PoisonError::into_inner).users.is_empty());

        // MessageClickActions
        let mca = MessageClickActionsPlugin;
        let mca_ctx = PluginContext::new(mca.spec(), &cfg);
        assert_eq!(
            resolve_message_click_action(
                ClickEventContext {
                    click_count: 1,
                    backspace_held: true,
                    can_delete: true,
                    ..Default::default()
                },
                &mca_ctx
            ),
            MessageClickAction::Delete
        );
        assert_eq!(
            resolve_message_click_action(
                ClickEventContext {
                    click_count: 2,
                    is_own_message: true,
                    can_edit: true,
                    ..Default::default()
                },
                &mca_ctx
            ),
            MessageClickAction::Edit
        );

        // QuickReply
        let qr = QuickReplyPlugin::new();
        cfg.set_plugin_setting("quickReply", "shouldMention", Value::String("0".to_owned()));
        let qr_ctx = PluginContext::new(qr.spec(), &cfg);
        let mut inc1 = json!({ "id": "1", "channel_id": "50", "author": { "id": "7" }, "content": "a" });
        let mut inc2 = json!({ "id": "2", "channel_id": "50", "author": { "id": "8" }, "content": "b" });
        qr.on_incoming_message(&mut inc1, &qr_ctx);
        qr.on_incoming_message(&mut inc2, &qr_ctx);
        assert_eq!(qr.navigate("50", None, true, false).as_deref(), Some("2"));
        assert_eq!(qr.navigate("50", Some("2"), true, false).as_deref(), Some("1"));
        let mut out_reply = json!({ "content": "yo", "message_reference": { "message_id": "2" } });
        assert!(qr.on_outgoing_message(&mut out_reply, &qr_ctx));
        assert_eq!(out_reply["allowed_mentions"]["replied_user"], Value::Bool(false));
        assert_eq!(
            out_reply["allowed_mentions"]["parse"],
            json!(["users", "roles", "everyone"])
        );

        // PreviewMessage: stores preview locally without stripping `/preview` or broadcasting drafts.
        let pm = PreviewMessagePlugin::new();
        let pm_ctx = PluginContext::new(pm.spec(), &cfg);
        let mut preview_out = json!({
            "content": "/preview Hello <@123456789012345678> <t:1700000000:R>",
            "flags": 0
        });
        assert!(!pm.on_outgoing_message(&mut preview_out, &pm_ctx));
        assert_eq!(
            preview_out["content"],
            "/preview Hello <@123456789012345678> <t:1700000000:R>"
        );
        assert_eq!(preview_out["flags"].as_u64().unwrap_or(0) & MSG_FLAG_EPHEMERAL, 0);
        assert_eq!(pm.latest_preview().map(|p| p.mention_count), Some(1));
        assert_eq!(pm.latest_preview().map(|p| p.timestamp_count), Some(1));

        // WhoReacted: caches validated reactors in RAM without injecting unread synthetic JSON keys.
        let wr = WhoReactedPlugin::new();
        let wr_ctx = PluginContext::new(wr.spec(), &cfg);
        let mut reacted = json!({
            "id": "555",
            "reactions": [{
                "count": 1,
                "emoji": { "name": "🔥" },
                "users": [{ "id": "123456789012345678", "username": "Dana", "avatar": "abc123" }]
            }]
        });
        assert!(!wr.on_incoming_message(&mut reacted, &wr_ctx));
        assert!(reacted["reactions"][0].get("_phencord_who_reacted").is_none());
        {
            let cache = wr.cache.lock().unwrap_or_else(PoisonError::into_inner);
            let cached = cache.get("555", "🔥").expect("reactors cached");
            assert_eq!(cached.len(), 1);
            assert_eq!(cached[0].username, "Dana");
            assert!(cached[0].avatar_url.contains("cdn.discordapp.com/avatars/123456789012345678/abc123.webp"));
        }
        assert!(wr.dynamic_css(&wr_ctx).unwrap_or_default().contains("cursor: pointer"));

        // Verify on_disable clears in-memory caches cleanly on remaining stateful plugins.
        qr.on_disable(&qr_ctx);
        assert!(qr.navigate("50", None, true, false).is_none());
        pm.on_disable(&pm_ctx);
        assert!(pm.latest_preview().is_none());
        wr.on_disable(&wr_ctx);
        assert!(wr.cache.lock().unwrap_or_else(PoisonError::into_inner).reactors.is_empty());

        let nb = NoBlockedMessagesPlugin::new();
        let nb_ctx = PluginContext::new(nb.spec(), &cfg);
        nb.add_blocked_id("666");
        nb.add_ignored_id("777");
        nb.on_disable(&nb_ctx);
        let nb_st = nb.store.lock().unwrap_or_else(PoisonError::into_inner);
        assert!(nb_st.blocked_ids.is_empty());
        assert!(nb_st.ignored_ids.is_empty());
    }

    #[test]
    fn preview_message_handles_multibyte_utf8_safely_without_ephemeral_flag() {
        let draft = "Привет 🔥 日本語 <@123456789012345678> https://example.com/🚀 <t:1700000000:R> ```\n<@999999999999999999>\n```";
        let preview = build_message_preview(draft);
        assert_eq!(preview.mention_count, 1);
        assert_eq!(preview.link_count, 1);
        assert_eq!(preview.timestamp_count, 1);
        assert_eq!(preview.code_block_count, 1);
        assert!(!preview.exceeds_standard_limit);

        let pm = PreviewMessagePlugin::new();
        let cfg = PhencordConfig::default();
        let ctx = PluginContext::new(pm.spec(), &cfg);
        let mut outgoing = json!({
            "content": format!("/preview {draft}")
        });
        assert!(!pm.on_outgoing_message(&mut outgoing, &ctx));
        assert_eq!(outgoing["content"], format!("/preview {draft}"));
        assert!(
            outgoing.get("flags").is_none(),
            "PreviewMessage must not inject MSG_FLAG_EPHEMERAL on outgoing REST payloads"
        );
        assert_eq!(pm.latest_preview(), Some(preview));
    }

    #[test]
    fn text_replace_regex_compiler_rejects_nested_quantifier_oom() {
        // Exponentially nested quantifiers must cleanly return None under MAX_REGEX_OPS.
        assert!(CompiledRegex::parse_spec("/(((a{100}){100}){100})/g").is_none());
        assert!(CompiledRegex::parse_spec("/((((?:){100}){100}){100})/g").is_none());
        assert!(CompiledRegex::parse_spec("/a{5000}/g").is_none());
        assert!(CompiledRegex::parse_spec("/a{0,5000}/g").is_none());

        // Normal bounded regex still compiles and runs accurately.
        let ok = CompiledRegex::parse_spec("/a{3}/g").expect("valid bounded quantifier");
        assert_eq!(ok.replace_in("aaa bbb aaa", "X"), "X bbb X");

        // TextReplacePlugin cleanly skips an OOM-bomb rule without panicking or allocating unboundedly.
        let plugin = TextReplacePlugin::new();
        let mut cfg = PhencordConfig::default();
        cfg.set_plugin_setting(
            "textReplace",
            "regexRules",
            Value::String("/(((a{100}){100}){100})/g=>BOOM\n/foo/g=>bar".to_owned()),
        );
        let ctx = PluginContext::new(plugin.spec(), &cfg);
        let mut msg = json!({ "content": "hello foo" });
        assert!(plugin.on_outgoing_message(&mut msg, &ctx));
        assert_eq!(msg["content"], "hello bar");
    }

    #[test]
    fn text_replace_enforces_output_cap_shared_step_budget_and_group_cap() {
        // 1. Output byte cap (16 KiB) on stringRules expansion bomb.
        let plugin = TextReplacePlugin::new();
        let mut cfg = PhencordConfig::default();
        let big_replacement = "X".repeat(1024);
        cfg.set_plugin_setting(
            "textReplace",
            "stringRules",
            Value::String(format!("a=>{big_replacement}")),
        );
        let ctx = PluginContext::new(plugin.spec(), &cfg);
        let mut msg = json!({ "content": "a".repeat(200) });
        assert!(plugin.on_outgoing_message(&mut msg, &ctx));
        let out = msg["content"].as_str().expect("rewritten content");
        assert!(out.len() <= MAX_TEXT_REPLACE_OUTPUT_BYTES);

        // 2. Shared MAX_REGEX_STEPS budget prevents catastrophic backtracking ReDoS.
        let evil = CompiledRegex::parse_spec("/(a+)+b/g").expect("valid syntax");
        let input = format!("{}c", "a".repeat(40));
        let res = evil.replace_in(&input, "Z");
        assert_eq!(res, input);

        // 3. Capture groups > MAX_REGEX_GROUPS (16) are rejected cleanly.
        let too_many_groups = format!("/{}/g", "(a)".repeat(MAX_REGEX_GROUPS + 2));
        assert!(CompiledRegex::parse_spec(&too_many_groups).is_none());
    }

    #[test]
    fn message_link_embeds_isolates_dms_and_untrusted_whitelist_guild_ids() {
        let plugin = MessageLinkEmbedsPlugin::new();
        let mut cfg = PhencordConfig::default();
        cfg.set_plugin_setting(
            "messageLinkEmbeds",
            "listMode",
            Value::String("whitelist".to_owned()),
        );
        cfg.set_plugin_setting(
            "messageLinkEmbeds",
            "idList",
            Value::String("111111111111111111".to_owned()),
        );
        let ctx = PluginContext::new(plugin.spec(), &cfg);

        // Cache a private DM (guild_id = None) and a guild message from guild 222.
        let mut dm = json!({
            "id": "900000000000000001",
            "channel_id": "800000000000000001",
            "content": "super secret DM password",
            "author": { "id": "700000000000000001", "username": "Alice" }
        });
        assert!(!plugin.on_incoming_message(&mut dm, &ctx));

        let mut other_guild = json!({
            "id": "900000000000000002",
            "channel_id": "800000000000000002",
            "guild_id": "222222222222222222",
            "content": "private guild B message",
            "author": { "id": "700000000000000002", "username": "Bob" }
        });
        assert!(!plugin.on_incoming_message(&mut other_guild, &ctx));

        // Guild message linking to the private DM must NEVER leak DM content.
        let mut guild_attacker = json!({
            "id": "900000000000000003",
            "channel_id": "800000000000000003",
            "guild_id": "111111111111111111",
            "content": "https://discord.com/channels/@me/800000000000000001/900000000000000001"
        });
        assert!(!plugin.on_incoming_message(&mut guild_attacker, &ctx));
        assert!(guild_attacker.get("embeds").is_none());

        // Forging whitelisted guild_id 111 in the URL for a message actually cached in guild 222
        // must NEVER bypass guild isolation (even from whitelisted guild 111 or unwhitelisted guild 222).
        let mut forged_link = json!({
            "id": "900000000000000004",
            "channel_id": "800000000000000003",
            "guild_id": "111111111111111111",
            "content": "https://discord.com/channels/111111111111111111/800000000000000002/900000000000000002"
        });
        assert!(!plugin.on_incoming_message(&mut forged_link, &ctx));
        assert!(forged_link.get("embeds").is_none());

        let mut unverified_whitelist = json!({
            "id": "900000000000000005",
            "channel_id": "800000000000000099",
            "guild_id": "333333333333333333",
            "content": "https://discord.com/channels/111111111111111111/800000000000000098/900000000000000098"
        });
        assert!(!plugin.on_incoming_message(&mut unverified_whitelist, &ctx));
        assert!(unverified_whitelist.get("embeds").is_none());

        // Deduplication + <=4 embeds cap when multiple cached messages in whitelisted guild 111 are linked.
        for i in 1..=6u64 {
            let mut m = json!({
                "id": format!("91000000000000000{i}"),
                "channel_id": "810000000000000001",
                "guild_id": "111111111111111111",
                "content": format!("msg {i}"),
                "author": { "id": "700000000000000001", "username": "Alice" }
            });
            let _ = plugin.on_incoming_message(&mut m, &ctx);
        }
        let mut multi = json!({
            "id": "920000000000000001",
            "channel_id": "810000000000000001",
            "guild_id": "111111111111111111",
            "content": concat!(
                "https://discord.com/channels/111111111111111111/810000000000000001/910000000000000001 ",
                "https://discord.com/channels/111111111111111111/810000000000000001/910000000000000001 ",
                "https://discord.com/channels/111111111111111111/810000000000000001/910000000000000002 ",
                "https://discord.com/channels/111111111111111111/810000000000000001/910000000000000003 ",
                "https://discord.com/channels/111111111111111111/810000000000000001/910000000000000004 ",
                "https://discord.com/channels/111111111111111111/810000000000000001/910000000000000005"
            )
        });
        assert!(plugin.on_incoming_message(&mut multi, &ctx));
        assert_eq!(multi["embeds"].as_array().map(Vec::len), Some(4));
    }
}
