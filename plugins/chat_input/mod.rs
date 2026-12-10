//! Native Phencord implementations of Vencord's `chat_input` plugin batch (22 plugins).
//!
//! Covers chat composer enhancements, custom slash commands/tags, attachment filename
//! anonymisation, reply mention suppression, masked URL unmasking, emoji/sticker helpers,
//! quick reactions, super reaction tweaks, and keyboard/input hygiene.

use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{LazyLock, PoisonError, RwLock};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};

use crate::plugins::api::{
    mutate_json_content, parse_id_list, transform_outside_code, HookCaps, NativePlugin,
    PluginContext, PluginSpec, SelectChoice, SettingDef, SettingKind,
};

// ---------------------------------------------------------------------------
// Shared Pure-Rust Helpers
// ---------------------------------------------------------------------------

static ANON_RNG_SEQ: AtomicU64 = AtomicU64::new(1);
static LAST_CHAR_COUNT: AtomicUsize = AtomicUsize::new(0);
static LAST_TEXT_ATTACHMENTS: AtomicUsize = AtomicUsize::new(0);
static CUSTOM_COMMANDS_STORED_TAGS: LazyLock<RwLock<BTreeMap<String, String>>> =
    LazyLock::new(|| RwLock::new(BTreeMap::new()));
static FRIEND_INVITES_CACHE: LazyLock<RwLock<Vec<String>>> =
    LazyLock::new(|| RwLock::new(Vec::new()));

const MAX_CUSTOM_CMD_OUTPUT_BYTES: usize = 4096;
const MAX_FRIEND_INVITES: usize = 64;
const MAX_FRIEND_INVITE_CODE_LEN: usize = 32;

const DISCORD_CHAR_LIMIT: usize = 2000;
const GREET_STICKER_IDS: [&str; 3] = [
    "749054660769218631",
    "816087132447178774",
    "816087792290529300",
];

/// Reads a `SELECT` or `BOOL` plugin setting tolerantly whether stored as string, bool, or integer.
fn read_setting_string_tolerant(ctx: &PluginContext<'_>, key: &str) -> String {
    if let Some(raw) = ctx
        .config
        .plugin_settings
        .get(ctx.spec.id)
        .and_then(|m| m.get(key))
    {
        match raw {
            Value::String(s) => return s.clone(),
            Value::Bool(b) => return if *b { "true" } else { "false" }.to_owned(),
            Value::Number(n) => return n.to_string(),
            _ => {}
        }
    }
    ctx.str(key).to_owned()
}

fn read_setting_bool_tolerant(ctx: &PluginContext<'_>, key: &str, default: bool) -> bool {
    if let Some(raw) = ctx
        .config
        .plugin_settings
        .get(ctx.spec.id)
        .and_then(|m| m.get(key))
    {
        match raw {
            Value::Bool(b) => return *b,
            Value::String(s) => {
                let lower = s.trim().to_ascii_lowercase();
                if lower == "true" || lower == "1" {
                    return true;
                }
                if lower == "false" || lower == "0" {
                    return false;
                }
            }
            Value::Number(n) => {
                if let Some(i) = n.as_i64() {
                    return i != 0;
                }
            }
            _ => {}
        }
    }
    let fallback = ctx.str(key).trim().to_ascii_lowercase();
    match fallback.as_str() {
        "true" | "1" => true,
        "false" | "0" => false,
        _ => default,
    }
}

fn is_snowflake(s: &str) -> bool {
    let trimmed = s.trim();
    (17..=20).contains(&trimmed.len()) && trimmed.bytes().all(|b| b.is_ascii_digit())
}

fn next_random_u64() -> u64 {
    use std::collections::hash_map::RandomState;
    use std::hash::{BuildHasher, Hasher};

    let seq = ANON_RNG_SEQ.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0);
    // `RandomState::new()` pulls fresh OS CSPRNG entropy on every call (getrandom/arc4random/BCrypt).
    let mut hasher = RandomState::new().build_hasher();
    hasher.write_u64(seq);
    hasher.write_u64(nanos);
    hasher.finish()
}

fn random_alnum(len: usize) -> String {
    const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";
    let mut out = String::with_capacity(len);
    let mut state = next_random_u64();
    for i in 0..len {
        if i % 8 == 0 {
            state = next_random_u64();
        } else {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
        }
        let idx = (state as usize) % ALPHABET.len();
        out.push(ALPHABET[idx] as char);
    }
    out
}

fn split_filename_parts(filename: &str) -> (&str, &str, &str) {
    let (spoiler, rest) = match filename.strip_prefix("SPOILER_") {
        Some(r) => ("SPOILER_", r),
        None => ("", filename),
    };
    if let Some(dot) = rest.rfind('.') {
        let stem = &rest[..dot];
        let ext = &rest[dot..];
        if !stem.is_empty() && ext.len() > 1 && !ext.contains('/') && !ext.contains('\\') {
            return (spoiler, stem, ext);
        }
    }
    (spoiler, rest, "")
}

/// Character counter diagnostic summary for an outgoing or edited message.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CharCountDiag {
    pub count: usize,
    pub limit: usize,
    pub remaining: isize,
    pub tier: &'static str,
    pub color_hex: &'static str,
}

/// Evaluates Discord character limit diagnostics honoring `colorEffects`.
pub fn evaluate_char_count(content: &str, color_effects: bool) -> CharCountDiag {
    let count = content.chars().count();
    let remaining = DISCORD_CHAR_LIMIT as isize - count as isize;
    let tier = if count > DISCORD_CHAR_LIMIT {
        "over_limit"
    } else if count >= 1800 {
        "danger"
    } else if count >= 1500 {
        "warning"
    } else {
        "normal"
    };
    let color_hex = if !color_effects {
        "#949ba4"
    } else {
        match tier {
            "over_limit" | "danger" => "#f04747",
            "warning" => "#faa61a",
            _ => "#949ba4",
        }
    };
    CharCountDiag {
        count,
        limit: DISCORD_CHAR_LIMIT,
        remaining,
        tier,
        color_hex,
    }
}

/// Returns the character count observed on the most recent outgoing/edited message.
#[cfg(test)]
pub fn last_observed_char_count() -> usize {
    LAST_CHAR_COUNT.load(Ordering::Relaxed)
}

/// Formats a custom (`<:name:id>` / `<a:name:id>`) or default emoji honoring `copyUnicode`.
pub fn format_emoji_markdown(
    name: &str,
    id: Option<&str>,
    animated: bool,
    unicode: Option<&str>,
    copy_unicode: bool,
) -> String {
    let clean_name = name.trim().trim_matches(':');
    if let Some(emoji_id) = id.map(str::trim).filter(|s| !s.is_empty()) {
        if animated {
            format!("<a:{clean_name}:{emoji_id}>")
        } else {
            format!("<:{clean_name}:{emoji_id}>")
        }
    } else if copy_unicode {
        if let Some(u) = unicode.map(str::trim).filter(|s| !s.is_empty()) {
            u.to_owned()
        } else {
            format!(":{clean_name}:")
        }
    } else {
        format!(":{clean_name}:")
    }
}

const DEFAULT_EMOJI_TABLE: &[(&str, &str)] = &[
    ("alien", "👽"),
    ("fire", "🔥"),
    ("thumbsup", "👍"),
    ("heart", "❤️"),
    ("joy", "😂"),
    ("tada", "🎉"),
    ("sparkles", "✨"),
    ("wave", "👋"),
    ("skull", "💀"),
    ("eyes", "👀"),
    ("100", "💯"),
    ("sob", "😭"),
];

fn lookup_default_emoji(token: &str) -> Option<(&'static str, &'static str)> {
    let trimmed = token.trim();
    let stripped = trimmed.trim_matches(':');
    for &(name, uni) in DEFAULT_EMOJI_TABLE {
        if trimmed == uni || stripped.eq_ignore_ascii_case(name) {
            return Some((name, uni));
        }
    }
    None
}

fn parse_custom_emoji_token(token: &str) -> Option<(bool, String, String)> {
    let t = token.trim();
    if let Some(inner) = t.strip_prefix('<').and_then(|s| s.strip_suffix('>')) {
        let mut parts = inner.split(':');
        let prefix = parts.next()?;
        let name = parts.next()?;
        let id = parts.next()?;
        if parts.next().is_some() || name.is_empty() || !is_snowflake(id) {
            return None;
        }
        let animated = match prefix {
            "a" => true,
            "" => false,
            _ => return None,
        };
        return Some((animated, name.to_owned(), id.to_owned()));
    }
    // Discord CDN emoji URL: https://cdn.discordapp.com/emojis/<id>.<ext>
    if let Some(rest) = t
        .strip_prefix("https://cdn.discordapp.com/emojis/")
        .or_else(|| t.strip_prefix("https://media.discordapp.net/emojis/"))
    {
        let path = rest.split('?').next().unwrap_or(rest);
        let (id, ext) = path.split_once('.')?;
        if is_snowflake(id) {
            let animated = ext.eq_ignore_ascii_case("gif");
            return Some((animated, "emoji".to_owned(), id.to_owned()));
        }
    }
    None
}

fn expand_copy_emoji_command(content: &str, copy_unicode: bool) -> Option<String> {
    let trimmed = content.trim();
    let arg = trimmed
        .strip_prefix("/copyemoji ")
        .or_else(|| trimmed.strip_prefix("/emojimd "))?
        .trim();
    if arg.is_empty() {
        return None;
    }
    if let Some((animated, name, id)) = parse_custom_emoji_token(arg) {
        let md = format_emoji_markdown(&name, Some(&id), animated, None, copy_unicode);
        return Some(format!("`{md}`"));
    }
    if let Some((name, uni)) = lookup_default_emoji(arg) {
        return Some(format_emoji_markdown(
            name,
            None,
            false,
            Some(uni),
            copy_unicode,
        ));
    }
    // Raw unicode emoji fallback (non-ASCII token).
    if !arg.is_ascii() {
        let md = format_emoji_markdown("emoji", None, false, Some(arg), copy_unicode);
        return Some(md);
    }
    None
}

/// Parses custom tags from a JSON object, JSON string, or `name=response` lines.
fn parse_tags_from_value(val: &Value, out: &mut BTreeMap<String, String>) {
    match val {
        Value::Object(map) => {
            for (k, v) in map {
                let key = normalize_tag_key(k);
                if key.is_empty() {
                    continue;
                }
                if let Some(resp) = extract_tag_response(v) {
                    out.insert(key, resp);
                }
            }
        }
        Value::String(s) => parse_tags_from_str(s, out),
        _ => {}
    }
}

fn extract_tag_response(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => {
            let t = s.trim();
            if t.is_empty() {
                None
            } else {
                Some(t.to_owned())
            }
        }
        Value::Object(obj) => obj
            .get("message")
            .or_else(|| obj.get("response"))
            .or_else(|| obj.get("value"))
            .and_then(|x| x.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned),
        _ => None,
    }
}

fn normalize_tag_key(raw: &str) -> String {
    raw.trim()
        .trim_start_matches('/')
        .trim_start_matches('!')
        .to_ascii_lowercase()
}

fn parse_tags_from_str(raw: &str, out: &mut BTreeMap<String, String>) {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed == "{}" {
        return;
    }
    if trimmed.starts_with('{') {
        if let Ok(parsed) = serde_json::from_str::<Value>(trimmed) {
            if parsed.is_object() {
                parse_tags_from_value(&parsed, out);
                return;
            }
        }
    }
    for line in trimmed.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        let key = normalize_tag_key(k);
        let val = v.trim();
        if !key.is_empty() && !val.is_empty() {
            out.insert(key, val.to_owned());
        }
    }
}

fn load_custom_tags(ctx: &PluginContext<'_>) -> BTreeMap<String, String> {
    let mut tags = CUSTOM_COMMANDS_STORED_TAGS
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .clone();
    if let Some(raw) = ctx
        .config
        .plugin_settings
        .get(ctx.spec.id)
        .and_then(|m| m.get("tagsList"))
    {
        parse_tags_from_value(raw, &mut tags);
    } else {
        parse_tags_from_str(ctx.str("tagsList"), &mut tags);
    }
    let quick_entry = ctx.str("tagComponent");
    if !quick_entry.trim().is_empty() {
        parse_tags_from_str(quick_entry, &mut tags);
    }
    tags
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

/// Single-pass template scanner that never re-scans substituted `{args}` / `{idx}` values
/// (eliminating O(2^k) expansion bombs) and enforces a hard `MAX_CUSTOM_CMD_OUTPUT_BYTES` cap.
fn expand_custom_command(content: &str, tags: &BTreeMap<String, String>) -> Option<String> {
    let trimmed = content.trim();
    let (prefix, rest) = if let Some(r) = trimmed.strip_prefix('/') {
        ('/', r)
    } else {
        ('!', trimmed.strip_prefix('!')?)
    };
    let (cmd_raw, args_raw) = match rest.find(char::is_whitespace) {
        Some(pos) => (&rest[..pos], rest[pos..].trim()),
        None => (rest, ""),
    };
    let cmd = cmd_raw.to_ascii_lowercase();
    if cmd.is_empty() {
        return None;
    }
    if let Some(template) = tags.get(&cmd) {
        let parts: Vec<&str> = args_raw.split_whitespace().collect();
        let bytes = template.as_bytes();
        let mut out = String::with_capacity(template.len().min(MAX_CUSTOM_CMD_OUTPUT_BYTES));
        let mut i = 0usize;
        let mut had_placeholder = false;

        while i < bytes.len() && out.len() < MAX_CUSTOM_CMD_OUTPUT_BYTES {
            if bytes[i] == b'{' {
                // Bound search for `}` to avoid scanning arbitrarily far on unmatched `{`.
                let max_close = (i + 1 + 16).min(bytes.len());
                let mut close_pos = None;
                let mut k = i + 1;
                while k < max_close {
                    if bytes[k] == b'}' {
                        close_pos = Some(k);
                        break;
                    }
                    if bytes[k] == b'{' {
                        break;
                    }
                    k += 1;
                }
                if let Some(close) = close_pos {
                    let token = &template[i + 1..close];
                    if token == "args" {
                        had_placeholder = true;
                        push_str_capped(&mut out, args_raw, MAX_CUSTOM_CMD_OUTPUT_BYTES);
                        i = close + 1;
                        continue;
                    }
                    if !token.is_empty() && token.bytes().all(|b| b.is_ascii_digit()) {
                        had_placeholder = true;
                        if let Some(part) = token.parse::<usize>().ok().and_then(|idx| parts.get(idx))
                        {
                            push_str_capped(&mut out, part, MAX_CUSTOM_CMD_OUTPUT_BYTES);
                        } else {
                            push_str_capped(
                                &mut out,
                                &template[i..=close],
                                MAX_CUSTOM_CMD_OUTPUT_BYTES,
                            );
                        }
                        i = close + 1;
                        continue;
                    }
                }
                push_str_capped(&mut out, "{", MAX_CUSTOM_CMD_OUTPUT_BYTES);
                i += 1;
                continue;
            }
            let next_brace = template[i..]
                .find('{')
                .map(|rel| i + rel)
                .unwrap_or(bytes.len());
            push_str_capped(&mut out, &template[i..next_brace], MAX_CUSTOM_CMD_OUTPUT_BYTES);
            i = next_brace;
        }

        if !had_placeholder && !args_raw.is_empty() && out.len() < MAX_CUSTOM_CMD_OUTPUT_BYTES {
            push_str_capped(&mut out, " ", MAX_CUSTOM_CMD_OUTPUT_BYTES);
            push_str_capped(&mut out, args_raw, MAX_CUSTOM_CMD_OUTPUT_BYTES);
        }
        return Some(out);
    }
    // Standard slash-command text fallbacks when not overridden by a user tag.
    if prefix == '/' {
        let builtin = match cmd.as_str() {
            "shrug" => Some(r"¯\_(ツ)_/¯"),
            "tableflip" => Some("(╯°□°)╯︵ ┻━┻"),
            "unflip" => Some("┬─┬ノ( º _ ºノ)"),
            _ => None,
        };
        if let Some(emoticon) = builtin {
            if args_raw.is_empty() {
                return Some(emoticon.to_owned());
            }
            let mut out = String::with_capacity(
                (args_raw.len() + 1 + emoticon.len()).min(MAX_CUSTOM_CMD_OUTPUT_BYTES),
            );
            push_str_capped(&mut out, args_raw, MAX_CUSTOM_CMD_OUTPUT_BYTES);
            push_str_capped(&mut out, " ", MAX_CUSTOM_CMD_OUTPUT_BYTES);
            push_str_capped(&mut out, emoticon, MAX_CUSTOM_CMD_OUTPUT_BYTES);
            return Some(out);
        }
    }
    None
}

fn strip_url_scheme_and_www(s: &str) -> &str {
    let s = s
        .strip_prefix("https://")
        .or_else(|| s.strip_prefix("http://"))
        .unwrap_or(s);
    let s = s.strip_prefix("www.").unwrap_or(s);
    s.trim_end_matches('/')
}

fn looks_like_domain_url(text: &str) -> bool {
    if text.is_empty() || text.chars().any(char::is_whitespace) {
        return false;
    }
    let host_end = text
        .find(['/', '?', '#', ':'])
        .unwrap_or(text.len());
    let host = &text[..host_end];
    if !host.contains('.') || host.starts_with('.') || host.ends_with('.') || host.contains("..") {
        return false;
    }
    if !host
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'.')
    {
        return false;
    }
    let Some(tld) = host.rsplit('.').next() else {
        return false;
    };
    (2..=24).contains(&tld.len()) && tld.bytes().all(|b| b.is_ascii_alphabetic())
}

fn is_url_or_pasted_link(label: &str, url: &str) -> bool {
    let trimmed = label
        .trim()
        .trim_start_matches('<')
        .trim_end_matches('>');
    if trimmed.is_empty() || trimmed.chars().any(char::is_whitespace) {
        return false;
    }
    if trimmed.starts_with("http://")
        || trimmed.starts_with("https://")
        || trimmed.starts_with("www.")
    {
        return true;
    }
    if strip_url_scheme_and_www(url).eq_ignore_ascii_case(strip_url_scheme_and_www(trimmed)) {
        return true;
    }
    looks_like_domain_url(trimmed)
}

/// Detects auto-masked `[text](https://...)` where `text` is a URL or pasted link and unmasks it
/// outside fenced/inline Markdown code spans in strictly O(N) time.
pub fn unmask_pasted_urls(text: &str) -> Option<String> {
    if !text.contains("](") {
        return None;
    }
    let mut changed = false;
    let out = transform_outside_code(text, |chunk| {
        if !chunk.contains("](") {
            return chunk.to_owned();
        }
        let bytes = chunk.as_bytes();
        // Precompute balanced `(` -> `)` positions that do not cross whitespace in O(N).
        let mut close_for_open: HashMap<usize, usize> = HashMap::new();
        let mut paren_stack: Vec<usize> = Vec::new();
        for (idx, &b) in bytes.iter().enumerate() {
            match b {
                b'(' => paren_stack.push(idx),
                b')' => {
                    if let Some(open) = paren_stack.pop() {
                        close_for_open.insert(open, idx);
                    }
                }
                b' ' | b'\t' | b'\n' | b'\r' => paren_stack.clear(),
                _ => {}
            }
        }

        let mut res = String::with_capacity(chunk.len());
        let mut i = 0usize;

        while i < bytes.len() {
            if bytes[i] == b'[' {
                // Preserve Markdown image syntax `![alt](url)`.
                let is_image = i > 0 && bytes[i - 1] == b'!';
                if !is_image {
                    let mut j = i + 1;
                    let mut close_bracket = None;
                    let mut stop_at = None;
                    while j < bytes.len() {
                        match bytes[j] {
                            b']' => {
                                close_bracket = Some(j);
                                break;
                            }
                            b'[' => {
                                stop_at = Some(j);
                                break;
                            }
                            b'\n' | b'\r' => {
                                stop_at = Some(j + 1);
                                break;
                            }
                            _ => j += 1,
                        }
                    }
                    if let Some(cb) = close_bracket {
                        if cb + 1 < bytes.len() && bytes[cb + 1] == b'(' {
                            if let Some(&cp) = close_for_open.get(&(cb + 1)) {
                                let label = &chunk[i + 1..cb];
                                let raw_url = &chunk[cb + 2..cp];
                                let inner_url = raw_url
                                    .strip_prefix('<')
                                    .and_then(|s| s.strip_suffix('>'))
                                    .unwrap_or(raw_url);
                                if (inner_url.starts_with("http://")
                                    || inner_url.starts_with("https://"))
                                    && is_url_or_pasted_link(label, inner_url)
                                {
                                    res.push_str(raw_url);
                                    changed = true;
                                    i = cp + 1;
                                    continue;
                                }
                            }
                        }
                        // `chunk[i + 1..cb]` contains no `[`, so jump straight past `]`.
                        res.push_str(&chunk[i..=cb]);
                        i = cb + 1;
                        continue;
                    }
                    if let Some(next_i) = stop_at {
                        res.push_str(&chunk[i..next_i]);
                        i = next_i;
                        continue;
                    }
                    // No `]` or `[` remains in the rest of `chunk`.
                    res.push_str(&chunk[i..]);
                    break;
                }
                res.push('[');
                i += 1;
                continue;
            }
            let next_bracket = chunk[i..]
                .find('[')
                .map(|rel| i + rel)
                .unwrap_or(bytes.len());
            res.push_str(&chunk[i..next_bracket]);
            i = next_bracket;
        }
        res
    });
    if changed { Some(out) } else { None }
}

fn is_text_attachment(att: &Value) -> bool {
    if let Some(ct) = att.get("content_type").and_then(|v| v.as_str()) {
        let lower = ct.to_ascii_lowercase();
        if lower.starts_with("text/")
            || lower.starts_with("application/json")
            || lower.starts_with("application/xml")
            || lower.starts_with("application/javascript")
            || lower.starts_with("application/toml")
            || lower.starts_with("application/x-yaml")
        {
            return true;
        }
    }
    if let Some(name) = att.get("filename").and_then(|v| v.as_str()) {
        if let Some((_, ext)) = name.rsplit_once('.') {
            let ext_lower = ext.to_ascii_lowercase();
            return matches!(
                ext_lower.as_str(),
                "txt"
                    | "md"
                    | "rs"
                    | "js"
                    | "ts"
                    | "tsx"
                    | "jsx"
                    | "json"
                    | "toml"
                    | "yaml"
                    | "yml"
                    | "py"
                    | "sh"
                    | "log"
                    | "csv"
                    | "xml"
                    | "html"
                    | "css"
                    | "c"
                    | "cpp"
                    | "h"
                    | "go"
                    | "java"
                    | "ini"
                    | "cfg"
            );
        }
    }
    false
}

/// Evaluates whether an emoji should appear in autocomplete under `noServerEmojis.shownEmojis`.
pub fn should_show_autocomplete_emoji(is_custom: bool, same_server: bool, mode: &str) -> bool {
    if !is_custom {
        return true;
    }
    match mode {
        "onlyUnicode" => false,
        "currentServer" => same_server,
        _ => true,
    }
}

// ---------------------------------------------------------------------------
// 1. AddAttachments
// ---------------------------------------------------------------------------

struct AddAttachments;

static ADD_ATTACHMENTS_SPEC: PluginSpec = PluginSpec {
    id: "addAttachments",
    name: "AddAttachments",
    description: "Allows you to add new attachments while editing messages",
    authors: &["aerosstube"],
    tags: &[],
    required: false,
    hidden: false,
    requires_restart: false,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps(HookCaps::EDIT_MESSAGE.0 | HookCaps::DYNAMIC_THEME.0),
    settings: &[],
};

impl NativePlugin for AddAttachments {
    fn spec(&self) -> &'static PluginSpec {
        &ADD_ATTACHMENTS_SPEC
    }

    fn dynamic_css(&self, _ctx: &PluginContext<'_>) -> Option<String> {
        Some(
            ":root { --vc-add-attachments: 1; }\n\
             [class*=\"operations\"] .vc-add-attachments-btn { display: inline-flex; align-items: center; gap: 4px; cursor: pointer; }\n"
                .to_owned(),
        )
    }

    fn on_edit_message(&self, content: &mut String, _ctx: &PluginContext<'_>) -> bool {
        // Supports appending attachment links while editing via `/attach <url>` or `[attach:<url>]`.
        let mut changed = false;
        let updated = transform_outside_code(content, |chunk| {
            let mut out_lines = Vec::new();
            for line in chunk.split('\n') {
                let trimmed = line.trim();
                if let Some(url) = trimmed.strip_prefix("/attach ").map(str::trim) {
                    if url.starts_with("http://") || url.starts_with("https://") {
                        out_lines.push(url.to_owned());
                        changed = true;
                        continue;
                    }
                }
                if let Some(rest) = trimmed
                    .strip_prefix("[attach:")
                    .and_then(|s| s.strip_suffix(']'))
                    .map(str::trim)
                {
                    if rest.starts_with("http://") || rest.starts_with("https://") {
                        out_lines.push(rest.to_owned());
                        changed = true;
                        continue;
                    }
                }
                out_lines.push(line.to_owned());
            }
            out_lines.join("\n")
        });
        if changed && updated != *content {
            *content = updated;
            true
        } else {
            false
        }
    }
}

// ---------------------------------------------------------------------------
// 2. AnonymiseFileNames
// ---------------------------------------------------------------------------

struct AnonymiseFileNames;

static ANON_METHOD_OPTIONS: &[SelectChoice] = &[
    SelectChoice {
        label: "Random Characters",
        value: "0",
    },
    SelectChoice {
        label: "Consistent",
        value: "1",
    },
    SelectChoice {
        label: "Timestamp",
        value: "2",
    },
];

static ANONYMISE_FILE_NAMES_SETTINGS: &[SettingDef] = &[
    SettingDef {
        key: "anonymiseByDefault",
        label: "Anonymise By Default",
        description: "Whether to anonymise file names by default",
        kind: SettingKind::Bool { default: true },
        requires_restart: false,
    },
    SettingDef {
        key: "method",
        label: "Method",
        description: "Anonymising method",
        kind: SettingKind::Select {
            default: "0",
            options: ANON_METHOD_OPTIONS,
        },
        requires_restart: false,
    },
    SettingDef {
        key: "randomisedLength",
        label: "Randomised Length",
        description: "Random characters length",
        kind: SettingKind::Number {
            default: 7.0,
            min: 1.0,
            max: 64.0,
            step: 1.0,
            unit: "",
        },
        requires_restart: false,
    },
    SettingDef {
        key: "consistent",
        label: "Consistent",
        description: "Consistent filename",
        kind: SettingKind::String {
            default: "image",
            placeholder: "image",
        },
        requires_restart: false,
    },
];

static ANONYMISE_FILE_NAMES_SPEC: PluginSpec = PluginSpec {
    id: "anonymiseFileNames",
    name: "AnonymiseFileNames",
    description: "Anonymise uploaded file names",
    authors: &["aerosstube"],
    tags: &["Privacy", "Utility"],
    required: false,
    hidden: false,
    requires_restart: true,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps::OUTGOING_MESSAGE,
    settings: ANONYMISE_FILE_NAMES_SETTINGS,
};

impl NativePlugin for AnonymiseFileNames {
    fn spec(&self) -> &'static PluginSpec {
        &ANONYMISE_FILE_NAMES_SPEC
    }

    fn on_outgoing_message(&self, msg: &mut Value, ctx: &PluginContext<'_>) -> bool {
        if !ctx.bool("anonymiseByDefault") {
            return false;
        }
        let Some(attachments) = msg.get_mut("attachments").and_then(|v| v.as_array_mut()) else {
            return false;
        };
        if attachments.is_empty() {
            return false;
        }

        let method = read_setting_string_tolerant(ctx, "method");
        let rand_len = ctx.usize("randomisedLength").clamp(1, 64);
        let consistent_raw = ctx.str("consistent").trim();
        let consistent_base: String = if consistent_raw.is_empty() {
            "image".to_owned()
        } else {
            consistent_raw
                .chars()
                .filter(|&c| c != '/' && c != '\\')
                .collect()
        };
        let consistent_name = if consistent_base.is_empty() {
            "image"
        } else {
            consistent_base.as_str()
        };

        let base_ts_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0);

        let mut modified = false;
        for (idx, att) in attachments.iter_mut().enumerate() {
            let Some(obj) = att.as_object_mut() else {
                continue;
            };
            let Some(orig_name) = obj.get("filename").and_then(|v| v.as_str()) else {
                continue;
            };
            if orig_name.is_empty() {
                continue;
            }
            let (spoiler, orig_stem, ext) = split_filename_parts(orig_name);
            let new_stem = match method.trim() {
                "1" => consistent_name.to_owned(),
                "2" => (base_ts_ms + idx as u128).to_string(),
                _ => {
                    let mut candidate = random_alnum(rand_len);
                    if candidate == orig_stem {
                        candidate = random_alnum(rand_len);
                    }
                    candidate
                }
            };
            let new_name = format!("{spoiler}{new_stem}{ext}");
            if new_name != orig_name {
                obj.insert("filename".to_owned(), Value::String(new_name));
                modified = true;
            }
        }
        modified
    }
}

// ---------------------------------------------------------------------------
// 3. BetterUploadButton
// ---------------------------------------------------------------------------

struct BetterUploadButton;

static BETTER_UPLOAD_BUTTON_SPEC: PluginSpec = PluginSpec {
    id: "betterUploadButton",
    name: "BetterUploadButton",
    description: "Upload with a single click, open menu with right click",
    authors: &["aerosstube"],
    tags: &["Utility", "Shortcuts"],
    required: false,
    hidden: false,
    requires_restart: true,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps::DYNAMIC_THEME,
    settings: &[],
};

impl NativePlugin for BetterUploadButton {
    fn spec(&self) -> &'static PluginSpec {
        &BETTER_UPLOAD_BUTTON_SPEC
    }

    fn dynamic_css(&self, _ctx: &PluginContext<'_>) -> Option<String> {
        Some(
            ":root { --vc-better-upload-button: 1; }\n\
             [class*=\"attachButton\"]:hover { cursor: pointer; filter: brightness(1.1); }\n"
                .to_owned(),
        )
    }
}

// ---------------------------------------------------------------------------
// 4. CharacterCounter
// ---------------------------------------------------------------------------

struct CharacterCounter;

static CHARACTER_COUNTER_SETTINGS: &[SettingDef] = &[SettingDef {
    key: "colorEffects",
    label: "Color Effects",
    description: "Enable yellow/red colouring as you get closer to the character limit",
    kind: SettingKind::Bool { default: true },
    requires_restart: false,
}];

static CHARACTER_COUNTER_SPEC: PluginSpec = PluginSpec {
    id: "characterCounter",
    name: "CharacterCounter",
    description: "Adds a character counter to the chat input",
    authors: &["aerosstube"],
    tags: &["Utility"],
    required: false,
    hidden: false,
    requires_restart: true,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps(
        HookCaps::OUTGOING_MESSAGE.0
            | HookCaps::EDIT_MESSAGE.0
            | HookCaps::DYNAMIC_THEME.0
            | HookCaps::NOTIFICATIONS.0,
    ),
    settings: CHARACTER_COUNTER_SETTINGS,
};

impl NativePlugin for CharacterCounter {
    fn spec(&self) -> &'static PluginSpec {
        &CHARACTER_COUNTER_SPEC
    }

    fn dynamic_css(&self, ctx: &PluginContext<'_>) -> Option<String> {
        let color_effects = ctx.bool("colorEffects");
        let mut css = String::from(
            ".vc-char-counter { position: absolute; right: 12px; bottom: 4px; font-size: 11px; \
             font-variant-numeric: tabular-nums; pointer-events: none; color: var(--text-muted); }\n",
        );
        if color_effects {
            css.push_str(
                ":root { --vc-char-counter-color-effects: 1; }\n\
                 .vc-char-counter-warn { color: #faa61a; }\n\
                 .vc-char-counter-danger, .vc-char-counter-over { color: #f04747; font-weight: 600; }\n",
            );
        } else {
            css.push_str(
                ":root { --vc-char-counter-color-effects: 0; }\n\
                 .vc-char-counter-warn, .vc-char-counter-danger, .vc-char-counter-over { color: var(--text-muted); }\n",
            );
        }
        Some(css)
    }

    fn on_disable(&self, ctx: &PluginContext<'_>) {
        LAST_CHAR_COUNT.store(0, Ordering::Relaxed);
        ctx.clear_css();
        ctx.clear_semantic_tokens();
    }

    fn on_outgoing_message(&self, msg: &mut Value, ctx: &PluginContext<'_>) -> bool {
        let Some(content) = msg.get("content").and_then(|v| v.as_str()) else {
            return false;
        };
        let diag = evaluate_char_count(content, ctx.bool("colorEffects"));
        LAST_CHAR_COUNT.store(diag.count, Ordering::Relaxed);
        false
    }

    fn on_edit_message(&self, content: &mut String, ctx: &PluginContext<'_>) -> bool {
        let diag = evaluate_char_count(content, ctx.bool("colorEffects"));
        LAST_CHAR_COUNT.store(diag.count, Ordering::Relaxed);
        false
    }
}

// ---------------------------------------------------------------------------
// 5. CopyEmojiMarkdown
// ---------------------------------------------------------------------------

struct CopyEmojiMarkdown;

static COPY_EMOJI_MARKDOWN_SETTINGS: &[SettingDef] = &[SettingDef {
    key: "copyUnicode",
    label: "Copy Unicode",
    description: "Copy the raw unicode character instead of :name: for default emojis (👽)",
    kind: SettingKind::Bool { default: true },
    requires_restart: false,
}];

static COPY_EMOJI_MARKDOWN_SPEC: PluginSpec = PluginSpec {
    id: "copyEmojiMarkdown",
    name: "CopyEmojiMarkdown",
    description: "Allows you to copy emojis as formatted string (<:blobcatcozy:1026533070955872337>)",
    authors: &["aerosstube"],
    tags: &["Emotes", "Utility"],
    required: false,
    hidden: false,
    requires_restart: false,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps(HookCaps::OUTGOING_MESSAGE.0 | HookCaps::EDIT_MESSAGE.0),
    settings: COPY_EMOJI_MARKDOWN_SETTINGS,
};

impl NativePlugin for CopyEmojiMarkdown {
    fn spec(&self) -> &'static PluginSpec {
        &COPY_EMOJI_MARKDOWN_SPEC
    }

    fn on_outgoing_message(&self, msg: &mut Value, ctx: &PluginContext<'_>) -> bool {
        let copy_unicode = ctx.bool("copyUnicode");
        mutate_json_content(msg, |c| expand_copy_emoji_command(c, copy_unicode))
    }

    fn on_edit_message(&self, content: &mut String, ctx: &PluginContext<'_>) -> bool {
        let copy_unicode = ctx.bool("copyUnicode");
        if let Some(updated) = expand_copy_emoji_command(content, copy_unicode) {
            if updated != *content {
                *content = updated;
                return true;
            }
        }
        false
    }
}

// ---------------------------------------------------------------------------
// 6. CopyFileContents
// ---------------------------------------------------------------------------

struct CopyFileContents;

static COPY_FILE_CONTENTS_SPEC: PluginSpec = PluginSpec {
    id: "copyFileContents",
    name: "CopyFileContents",
    description: "Adds a button to text file attachments to copy their contents",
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

impl NativePlugin for CopyFileContents {
    fn spec(&self) -> &'static PluginSpec {
        &COPY_FILE_CONTENTS_SPEC
    }

    fn dynamic_css(&self, _ctx: &PluginContext<'_>) -> Option<String> {
        Some(
            ".vc-cfc-button { position: absolute; top: 8px; right: 40px; opacity: 0.85; cursor: pointer; \
             border-radius: 4px; padding: 4px; background: var(--background-secondary); }\n\
             .vc-cfc-button:hover { opacity: 1; background: var(--background-modifier-hover); }\n"
                .to_owned(),
        )
    }

    fn on_disable(&self, ctx: &PluginContext<'_>) {
        LAST_TEXT_ATTACHMENTS.store(0, Ordering::Relaxed);
        ctx.clear_css();
        ctx.clear_semantic_tokens();
    }

    fn on_incoming_message(&self, msg: &mut Value, _ctx: &PluginContext<'_>) -> bool {
        if let Some(attachments) = msg.get("attachments").and_then(|v| v.as_array()) {
            let text_count = attachments.iter().filter(|a| is_text_attachment(a)).count();
            if text_count > 0 {
                LAST_TEXT_ATTACHMENTS.store(text_count, Ordering::Relaxed);
            }
        }
        false
    }
}

// ---------------------------------------------------------------------------
// 7. CustomCommands
// ---------------------------------------------------------------------------

struct CustomCommands;

static CUSTOM_COMMANDS_SETTINGS: &[SettingDef] = &[
    SettingDef {
        key: "tagsList",
        label: "Tags List",
        description: "",
        kind: SettingKind::String {
            default: "{}",
            placeholder: "{\"tag\":\"response\"} or name=response lines",
        },
        requires_restart: false,
    },
    SettingDef {
        key: "tagComponent",
        label: "Tag Component",
        description: "",
        kind: SettingKind::String {
            default: "",
            placeholder: "Quick tag entry (name=response)",
        },
        requires_restart: false,
    },
];

static CUSTOM_COMMANDS_SPEC: PluginSpec = PluginSpec {
    id: "customCommands",
    name: "CustomCommands",
    description: "Allows you to create custom slash commands / tags",
    authors: &["aerosstube"],
    tags: &["Commands", "Customisation", "Utility"],
    required: false,
    hidden: false,
    requires_restart: false,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps(
        HookCaps::OUTGOING_MESSAGE.0
            | HookCaps::EDIT_MESSAGE.0
            | HookCaps::DYNAMIC_THEME.0
            | HookCaps::LOCAL_STORE.0,
    ),
    settings: CUSTOM_COMMANDS_SETTINGS,
};

impl NativePlugin for CustomCommands {
    fn spec(&self) -> &'static PluginSpec {
        &CUSTOM_COMMANDS_SPEC
    }

    fn on_enable(&self, ctx: &PluginContext<'_>) {
        let stored = ctx.load_store();
        let mut parsed = BTreeMap::new();
        if !stored.is_null() {
            parse_tags_from_value(&stored, &mut parsed);
        }
        *CUSTOM_COMMANDS_STORED_TAGS
            .write()
            .unwrap_or_else(PoisonError::into_inner) = parsed;
        self.sync_theme(ctx);
    }

    fn on_disable(&self, ctx: &PluginContext<'_>) {
        CUSTOM_COMMANDS_STORED_TAGS
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
        ctx.clear_css();
        ctx.clear_semantic_tokens();
    }

    fn dynamic_css(&self, _ctx: &PluginContext<'_>) -> Option<String> {
        Some(
            ".vc-custom-commands-tag-list { display: flex; flex-direction: column; gap: 8px; }\n\
             .vc-custom-commands-row { display: flex; align-items: center; gap: 8px; }\n"
                .to_owned(),
        )
    }

    fn on_outgoing_message(&self, msg: &mut Value, ctx: &PluginContext<'_>) -> bool {
        let Some(raw) = msg.get("content").and_then(|v| v.as_str()) else {
            return false;
        };
        let trimmed = raw.trim_start();
        if !trimmed.starts_with('/') && !trimmed.starts_with('!') {
            return false;
        }
        let tags = load_custom_tags(ctx);
        mutate_json_content(msg, |c| expand_custom_command(c, &tags))
    }

    fn on_edit_message(&self, content: &mut String, ctx: &PluginContext<'_>) -> bool {
        let trimmed = content.trim_start();
        if !trimmed.starts_with('/') && !trimmed.starts_with('!') {
            return false;
        }
        let tags = load_custom_tags(ctx);
        if let Some(expanded) = expand_custom_command(content, &tags) {
            if expanded != *content {
                *content = expanded;
                return true;
            }
        }
        false
    }
}

// ---------------------------------------------------------------------------
// 8. ExpressionManager
// ---------------------------------------------------------------------------

struct ExpressionManager;

static EXPRESSION_MANAGER_SETTINGS: &[SettingDef] = &[
    SettingDef {
        key: "editAndDelete",
        label: "Edit And Delete",
        description: "Add \"Edit\" and \"Delete\" options to the expression picker context menu",
        kind: SettingKind::Bool { default: true },
        requires_restart: false,
    },
    SettingDef {
        key: "stickerCopyAndOpen",
        label: "Sticker Copy And Open",
        description: "Add \"Copy Sticker Link\" and \"Open Sticker Link\" options to the sticker context menu",
        kind: SettingKind::Bool { default: true },
        requires_restart: false,
    },
    SettingDef {
        key: "recents",
        label: "Recents",
        description: "Add \"Remove from Recents\" option to the context menu of frequently used expressions",
        kind: SettingKind::Bool { default: true },
        requires_restart: false,
    },
];

static EXPRESSION_MANAGER_SPEC: PluginSpec = PluginSpec {
    id: "expressionManager",
    name: "ExpressionManager",
    description: "Clone Emotes & Stickers. Adds context menu options to quickly clone, edit, or delete them. Also adds Copy & Save options for stickers",
    authors: &["aerosstube"],
    tags: &["Emotes", "Servers"],
    required: false,
    hidden: false,
    requires_restart: true,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps(HookCaps::OUTGOING_MESSAGE.0 | HookCaps::DYNAMIC_THEME.0),
    settings: EXPRESSION_MANAGER_SETTINGS,
};

impl NativePlugin for ExpressionManager {
    fn spec(&self) -> &'static PluginSpec {
        &EXPRESSION_MANAGER_SPEC
    }

    fn dynamic_css(&self, ctx: &PluginContext<'_>) -> Option<String> {
        let edit_del = u8::from(ctx.bool("editAndDelete"));
        let sticker_links = u8::from(ctx.bool("stickerCopyAndOpen"));
        let recents = u8::from(ctx.bool("recents"));
        Some(format!(
            ":root {{ --vc-expr-edit-delete: {edit_del}; --vc-expr-sticker-copy-open: {sticker_links}; --vc-expr-recents: {recents}; }}\n\
             .vc-expr-manager-action {{ display: inline-flex; align-items: center; gap: 6px; }}\n"
        ))
    }

    fn on_outgoing_message(&self, msg: &mut Value, ctx: &PluginContext<'_>) -> bool {
        let sticker_links = ctx.bool("stickerCopyAndOpen");
        mutate_json_content(msg, |c| {
            let trimmed = c.trim();
            if sticker_links {
                if let Some(id) = trimmed.strip_prefix("/stickerurl ").map(str::trim) {
                    if is_snowflake(id) {
                        return Some(format!(
                            "https://media.discordapp.net/stickers/{id}.png?size=320"
                        ));
                    }
                }
            }
            if let Some(arg) = trimmed.strip_prefix("/emoteurl ").map(str::trim) {
                if let Some((animated, _name, id)) = parse_custom_emoji_token(arg) {
                    let ext = if animated { "gif" } else { "webp" };
                    return Some(format!(
                        "https://cdn.discordapp.com/emojis/{id}.{ext}?size=128"
                    ));
                }
            }
            None
        })
    }
}

// ---------------------------------------------------------------------------
// 9. FavoriteEmojiFirst
// ---------------------------------------------------------------------------

struct FavoriteEmojiFirst;

static FAV_EMOJI_FIRST_SPEC: PluginSpec = PluginSpec {
    id: "favEmojiFirst",
    name: "FavoriteEmojiFirst",
    description: "Puts your favorite emoji first in the emoji autocomplete.",
    authors: &["aerosstube"],
    tags: &["Emotes", "Customisation"],
    required: false,
    hidden: false,
    requires_restart: true,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps::DYNAMIC_THEME,
    settings: &[],
};

impl NativePlugin for FavoriteEmojiFirst {
    fn spec(&self) -> &'static PluginSpec {
        &FAV_EMOJI_FIRST_SPEC
    }

    fn dynamic_css(&self, _ctx: &PluginContext<'_>) -> Option<String> {
        Some(
            ":root { --vc-fav-emoji-first: 1; }\n\
             [class*=\"autocomplete\"] [data-favorite-emoji=\"true\"] { order: -1; }\n"
                .to_owned(),
        )
    }
}

// ---------------------------------------------------------------------------
// 10. FriendInvites
// ---------------------------------------------------------------------------

struct FriendInvites;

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
// 11. GifPaste
// ---------------------------------------------------------------------------

struct GifPaste;

static GIF_PASTE_SPEC: PluginSpec = PluginSpec {
    id: "gifPaste",
    name: "GifPaste",
    description: "Makes picking a gif in the gif picker insert a link into the chatbox instead of instantly sending it",
    authors: &["aerosstube"],
    tags: &["Media", "Chat"],
    required: false,
    hidden: false,
    requires_restart: true,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps(HookCaps::OUTGOING_MESSAGE.0 | HookCaps::DYNAMIC_THEME.0),
    settings: &[],
};

impl NativePlugin for GifPaste {
    fn spec(&self) -> &'static PluginSpec {
        &GIF_PASTE_SPEC
    }

    fn dynamic_css(&self, _ctx: &PluginContext<'_>) -> Option<String> {
        Some(
            ":root { --vc-gif-paste: 1; }\n\
             [class*=\"gifPicker\"] [class*=\"result\"]:hover { outline: 1px solid var(--brand-experiment); }\n"
                .to_owned(),
        )
    }

    fn on_outgoing_message(&self, msg: &mut Value, _ctx: &PluginContext<'_>) -> bool {
        mutate_json_content(msg, |c| {
            let trimmed = c.trim();
            let rest = trimmed.strip_prefix("/gif ")?.trim();
            let url = rest
                .strip_prefix('<')
                .and_then(|s| s.strip_suffix('>'))
                .unwrap_or(rest);
            if url.starts_with("http://") || url.starts_with("https://") {
                Some(url.to_owned())
            } else {
                None
            }
        })
    }
}

// ---------------------------------------------------------------------------
// 12. GreetStickerPicker
// ---------------------------------------------------------------------------

struct GreetStickerPicker;

static GREET_MODE_OPTIONS: &[SelectChoice] = &[
    SelectChoice {
        label: "Greet (you can only greet 3 times)",
        value: "Greet",
    },
    SelectChoice {
        label: "Normal Message (you can greet spam)",
        value: "Message",
    },
];

static GREET_STICKER_PICKER_SETTINGS: &[SettingDef] = &[SettingDef {
    key: "greetMode",
    label: "Greet Mode",
    description: "Choose the greet mode",
    kind: SettingKind::Select {
        default: "Greet",
        options: GREET_MODE_OPTIONS,
    },
    requires_restart: false,
}];

static GREET_STICKER_PICKER_SPEC: PluginSpec = PluginSpec {
    id: "greetStickerPicker",
    name: "GreetStickerPicker",
    description: "Allows you to use any greet sticker instead of only the random one by right-clicking the 'Wave to say hi!' button",
    authors: &["aerosstube"],
    tags: &["Emotes", "Customisation"],
    required: false,
    hidden: false,
    requires_restart: true,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps(HookCaps::OUTGOING_MESSAGE.0 | HookCaps::DYNAMIC_THEME.0),
    settings: GREET_STICKER_PICKER_SETTINGS,
};

impl NativePlugin for GreetStickerPicker {
    fn spec(&self) -> &'static PluginSpec {
        &GREET_STICKER_PICKER_SPEC
    }

    fn dynamic_css(&self, ctx: &PluginContext<'_>) -> Option<String> {
        let mode = match ctx.str("greetMode") {
            "Message" => "Message",
            _ => "Greet",
        };
        Some(format!(
            ":root {{ --vc-greet-mode: \"{mode}\"; }}\n\
             [class*=\"welcomeCTA\"] {{ cursor: context-menu; }}\n"
        ))
    }

    fn on_outgoing_message(&self, msg: &mut Value, ctx: &PluginContext<'_>) -> bool {
        let Some(raw) = msg.get("content").and_then(|v| v.as_str()) else {
            return false;
        };
        let trimmed = raw.trim();
        let arg = if trimmed.eq_ignore_ascii_case("/greet") {
            ""
        } else if let Some(rest) = trimmed.strip_prefix("/greet ") {
            rest.trim()
        } else {
            return false;
        };

        let sticker_id = if arg.is_empty() || arg == "1" {
            GREET_STICKER_IDS[0].to_owned()
        } else if arg == "2" {
            GREET_STICKER_IDS[1].to_owned()
        } else if arg == "3" {
            GREET_STICKER_IDS[2].to_owned()
        } else if is_snowflake(arg) {
            arg.to_owned()
        } else {
            return false;
        };

        let Some(obj) = msg.as_object_mut() else {
            return false;
        };
        obj.insert("content".to_owned(), Value::String(String::new()));
        obj.insert("sticker_ids".to_owned(), json!([sticker_id]));
        if ctx.str("greetMode") == "Message" {
            // Normal message mode removes greet-only reference throttling metadata.
            obj.remove("message_reference");
        }
        true
    }
}

// ---------------------------------------------------------------------------
// 13. MoreQuickReactions
// ---------------------------------------------------------------------------

struct MoreQuickReactions;

static MORE_QUICK_REACTIONS_SETTINGS: &[SettingDef] = &[SettingDef {
    key: "reactionCount",
    label: "Reaction Count",
    description: "Number of reactions (0-42)",
    kind: SettingKind::Number {
        default: 5.0,
        min: 0.0,
        max: 42.0,
        step: 1.0,
        unit: "",
    },
    requires_restart: false,
}];

static MORE_QUICK_REACTIONS_SPEC: PluginSpec = PluginSpec {
    id: "moreQuickReactions",
    name: "MoreQuickReactions",
    description: "Increases the number of reactions available in the Quick React hover menu",
    authors: &["aerosstube"],
    tags: &["Emotes", "Reactions", "Customisation", "Shortcuts"],
    required: false,
    hidden: false,
    requires_restart: true,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps::DYNAMIC_THEME,
    settings: MORE_QUICK_REACTIONS_SETTINGS,
};

impl NativePlugin for MoreQuickReactions {
    fn spec(&self) -> &'static PluginSpec {
        &MORE_QUICK_REACTIONS_SPEC
    }

    fn dynamic_css(&self, ctx: &PluginContext<'_>) -> Option<String> {
        let count = ctx.usize("reactionCount").clamp(0, 42);
        if count == 0 {
            Some(
                ":root { --vc-quick-reaction-count: 0; }\n\
                 [class*=\"popoverReactionHoverBar\"] [class*=\"emoji\"] { display: none; }\n"
                    .to_owned(),
            )
        } else {
            let max_width = (count.min(12) * 34 + 64).max(200);
            Some(format!(
                ":root {{ --vc-quick-reaction-count: {count}; }}\n\
                 [class*=\"popoverReactionHoverBar\"] {{ flex-wrap: wrap; max-width: {max_width}px; }}\n"
            ))
        }
    }
}

// ---------------------------------------------------------------------------
// 14. NoF1
// ---------------------------------------------------------------------------

static NO_F1_ACTIVE: AtomicBool = AtomicBool::new(false);

/// Returns `true` when the `NoF1` plugin is enabled and active.
pub fn is_no_f1_active() -> bool {
    NO_F1_ACTIVE.load(Ordering::Relaxed)
}

struct NoF1;

static NO_F1_SPEC: PluginSpec = PluginSpec {
    id: "noF1",
    name: "NoF1",
    description: "Disables F1 help bind.",
    authors: &["aerosstube"],
    tags: &["Utility"],
    required: false,
    hidden: false,
    requires_restart: false,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps::DYNAMIC_THEME,
    settings: &[],
};

impl NativePlugin for NoF1 {
    fn spec(&self) -> &'static PluginSpec {
        &NO_F1_SPEC
    }

    fn on_enable(&self, ctx: &PluginContext<'_>) {
        NO_F1_ACTIVE.store(true, Ordering::Release);
        self.sync_theme(ctx);
    }

    fn on_disable(&self, ctx: &PluginContext<'_>) {
        NO_F1_ACTIVE.store(false, Ordering::Release);
        ctx.clear_css();
        ctx.clear_semantic_tokens();
    }

    fn dynamic_css(&self, _ctx: &PluginContext<'_>) -> Option<String> {
        Some(
            ":root { --vc-no-f1: 1; }\n\
             a[href*=\"support.discord.com\"][class*=\"anchor\"] { pointer-events: auto; }\n"
                .to_owned(),
        )
    }
}

// ---------------------------------------------------------------------------
// 15. NoMaskedUrlPaste
// ---------------------------------------------------------------------------

struct NoMaskedUrlPaste;

static NO_MASKED_URL_PASTE_SPEC: PluginSpec = PluginSpec {
    id: "noMaskedUrlPaste",
    name: "NoMaskedUrlPaste",
    description: "Pasting a link while having text selected will not paste as masked URL",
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

impl NativePlugin for NoMaskedUrlPaste {
    fn spec(&self) -> &'static PluginSpec {
        &NO_MASKED_URL_PASTE_SPEC
    }

    fn on_outgoing_message(&self, msg: &mut Value, _ctx: &PluginContext<'_>) -> bool {
        mutate_json_content(msg, unmask_pasted_urls)
    }

    fn on_edit_message(&self, content: &mut String, _ctx: &PluginContext<'_>) -> bool {
        if let Some(updated) = unmask_pasted_urls(content) {
            if updated != *content {
                *content = updated;
                return true;
            }
        }
        false
    }
}

// ---------------------------------------------------------------------------
// 16. NoMiddleClickPaste (hidden: true)
// ---------------------------------------------------------------------------

struct NoMiddleClickPaste;

static NO_MIDDLE_CLICK_PASTE_SPEC: PluginSpec = PluginSpec {
    id: "noMiddleClickPaste",
    name: "NoMiddleClickPaste",
    description: "Disable Linux middle-click paste - Linux only",
    authors: &["aerosstube"],
    tags: &[],
    required: false,
    hidden: true,
    requires_restart: false,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps::DYNAMIC_THEME,
    settings: &[],
};

impl NativePlugin for NoMiddleClickPaste {
    fn spec(&self) -> &'static PluginSpec {
        &NO_MIDDLE_CLICK_PASTE_SPEC
    }

    fn dynamic_css(&self, _ctx: &PluginContext<'_>) -> Option<String> {
        Some(":root { --vc-no-middle-click-paste: 1; }\n".to_owned())
    }
}

// ---------------------------------------------------------------------------
// 17. NoReplyMention
// ---------------------------------------------------------------------------

struct NoReplyMention;

static SHOULD_PING_LISTED_OPTIONS: &[SelectChoice] = &[
    SelectChoice {
        label: "Do not ping the listed users / roles",
        value: "false",
    },
    SelectChoice {
        label: "Only ping the listed users / roles",
        value: "true",
    },
];

static NO_REPLY_MENTION_SETTINGS: &[SettingDef] = &[
    SettingDef {
        key: "userList",
        label: "User List",
        description: "List of user ids to allow or exempt pings for (separated by commas or spaces)",
        kind: SettingKind::String {
            default: "1234567890123445,1234567890123445",
            placeholder: "1234567890123445,1234567890123445",
        },
        requires_restart: false,
    },
    SettingDef {
        key: "roleList",
        label: "Role List",
        description: "List of role ids to allow or exempt pings for (separated by commas or spaces)",
        kind: SettingKind::String {
            default: "1234567890123445,1234567890123445",
            placeholder: "1234567890123445,1234567890123445",
        },
        requires_restart: false,
    },
    SettingDef {
        key: "shouldPingListed",
        label: "Should Ping Listed",
        description: "Behaviour",
        kind: SettingKind::Select {
            default: "true",
            options: SHOULD_PING_LISTED_OPTIONS,
        },
        requires_restart: false,
    },
    SettingDef {
        key: "inverseShiftReply",
        label: "Inverse Shift Reply",
        description: "Invert Discord's shift replying behaviour (enable to make shift reply mention user)",
        kind: SettingKind::Bool { default: false },
        requires_restart: false,
    },
];

static NO_REPLY_MENTION_SPEC: PluginSpec = PluginSpec {
    id: "noReplyMention",
    name: "NoReplyMention",
    description: "Disables reply pings by default",
    authors: &["aerosstube"],
    tags: &["Chat", "Notifications"],
    required: false,
    hidden: false,
    requires_restart: true,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps::OUTGOING_MESSAGE,
    settings: NO_REPLY_MENTION_SETTINGS,
};

fn extract_replied_user_id(msg: &Value) -> Option<&str> {
    msg.get("message_reference")
        .and_then(|r| r.get("author_id").or_else(|| r.get("user_id")))
        .and_then(|v| v.as_str())
        .or_else(|| {
            msg.get("referenced_message")
                .and_then(|rm| rm.get("author"))
                .and_then(|a| a.get("id"))
                .and_then(|v| v.as_str())
        })
        .or_else(|| msg.get("_replied_user_id").and_then(|v| v.as_str()))
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn extract_replied_role_ids(msg: &Value) -> Vec<&str> {
    let arr = msg
        .get("message_reference")
        .and_then(|r| r.get("role_ids"))
        .and_then(|v| v.as_array())
        .or_else(|| {
            msg.get("referenced_message")
                .and_then(|rm| rm.get("member"))
                .and_then(|m| m.get("roles"))
                .and_then(|v| v.as_array())
        })
        .or_else(|| msg.get("_replied_role_ids").and_then(|v| v.as_array()));
    arr.map(|items| {
        items
            .iter()
            .filter_map(|v| v.as_str().map(str::trim).filter(|s| !s.is_empty()))
            .collect()
    })
    .unwrap_or_default()
}

impl NativePlugin for NoReplyMention {
    fn spec(&self) -> &'static PluginSpec {
        &NO_REPLY_MENTION_SPEC
    }

    fn on_outgoing_message(&self, msg: &mut Value, ctx: &PluginContext<'_>) -> bool {
        // Only applies to replies (`message_reference` present and non-null).
        let is_reply = msg
            .get("message_reference")
            .is_some_and(|v| v.is_object() && !v.as_object().is_none_or(|o| o.is_empty()));
        if !is_reply {
            return false;
        }

        let user_list = parse_id_list(ctx.str("userList"));
        let role_list = parse_id_list(ctx.str("roleList"));
        let should_ping_listed = read_setting_bool_tolerant(ctx, "shouldPingListed", true);
        let inverse_shift_reply = ctx.bool("inverseShiftReply");

        let user_listed = extract_replied_user_id(msg).is_some_and(|uid| user_list.contains(&uid));
        let role_listed = extract_replied_role_ids(msg)
            .iter()
            .any(|rid| role_list.contains(rid));
        let is_listed = user_listed || role_listed;

        let base_should_ping = if should_ping_listed {
            is_listed
        } else {
            !is_listed
        };

        let orig_replied_user = msg
            .get("allowed_mentions")
            .and_then(|am| am.get("replied_user"))
            .and_then(|v| v.as_bool());
        let is_shift_off = orig_replied_user == Some(false);

        let desired = if is_shift_off {
            if inverse_shift_reply {
                !base_should_ping
            } else {
                false
            }
        } else {
            base_should_ping
        };

        if orig_replied_user == Some(desired) {
            return false;
        }

        let Some(root) = msg.as_object_mut() else {
            return false;
        };
        let am = root
            .entry("allowed_mentions".to_owned())
            .or_insert_with(|| json!({}));
        if !am.is_object() {
            *am = json!({});
        }
        if let Some(am_obj) = am.as_object_mut() {
            am_obj.insert("replied_user".to_owned(), Value::Bool(desired));
            true
        } else {
            false
        }
    }
}

// ---------------------------------------------------------------------------
// 18. NoServerEmojis
// ---------------------------------------------------------------------------

struct NoServerEmojis;

static SHOWN_EMOJIS_OPTIONS: &[SelectChoice] = &[
    SelectChoice {
        label: "Only unicode emojis",
        value: "onlyUnicode",
    },
    SelectChoice {
        label: "Unicode emojis and server emojis from current server",
        value: "currentServer",
    },
    SelectChoice {
        label: "Unicode emojis and all server emojis (Discord default)",
        value: "all",
    },
];

static NO_SERVER_EMOJIS_SETTINGS: &[SettingDef] = &[SettingDef {
    key: "shownEmojis",
    label: "Shown Emojis",
    description: "The types of emojis to show in the autocomplete menu.",
    kind: SettingKind::Select {
        default: "onlyUnicode",
        options: SHOWN_EMOJIS_OPTIONS,
    },
    requires_restart: false,
}];

static NO_SERVER_EMOJIS_SPEC: PluginSpec = PluginSpec {
    id: "noServerEmojis",
    name: "NoServerEmojis",
    description: "Do not show server emojis in the autocomplete menu.",
    authors: &["aerosstube"],
    tags: &["Emotes", "Servers"],
    required: false,
    hidden: false,
    requires_restart: true,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps::DYNAMIC_THEME,
    settings: NO_SERVER_EMOJIS_SETTINGS,
};

impl NativePlugin for NoServerEmojis {
    fn spec(&self) -> &'static PluginSpec {
        &NO_SERVER_EMOJIS_SPEC
    }

    fn dynamic_css(&self, ctx: &PluginContext<'_>) -> Option<String> {
        let mode = ctx.str("shownEmojis");
        let allow_same = should_show_autocomplete_emoji(true, true, mode);
        let allow_external = should_show_autocomplete_emoji(true, false, mode);
        if !allow_same && !allow_external {
            Some(
                ":root { --vc-no-server-emojis: onlyUnicode; }\n\
                 [class*=\"autocomplete\"] [class*=\"autocompleteRow\"]:has(img[src*=\"cdn.discordapp.com/emojis\"]) { display: none !important; }\n"
                    .to_owned(),
            )
        } else if allow_same && !allow_external {
            Some(
                ":root { --vc-no-server-emojis: currentServer; }\n\
                 [class*=\"autocomplete\"] [class*=\"autocompleteRow\"][data-external-emoji=\"true\"] { display: none !important; }\n"
                    .to_owned(),
            )
        } else {
            None
        }
    }
}

// ---------------------------------------------------------------------------
// 19. petpet
// ---------------------------------------------------------------------------

struct Petpet;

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

struct QuickMention;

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

// ---------------------------------------------------------------------------
// 21. StickerPaste
// ---------------------------------------------------------------------------

struct StickerPaste;

static STICKER_PASTE_SPEC: PluginSpec = PluginSpec {
    id: "stickerPaste",
    name: "StickerPaste",
    description: "Makes picking a sticker in the sticker picker insert it into the chatbox instead of instantly sending",
    authors: &["aerosstube"],
    tags: &["Emotes", "Chat"],
    required: false,
    hidden: false,
    requires_restart: true,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps(HookCaps::OUTGOING_MESSAGE.0 | HookCaps::DYNAMIC_THEME.0),
    settings: &[],
};

impl NativePlugin for StickerPaste {
    fn spec(&self) -> &'static PluginSpec {
        &STICKER_PASTE_SPEC
    }

    fn dynamic_css(&self, _ctx: &PluginContext<'_>) -> Option<String> {
        Some(
            ":root { --vc-sticker-paste: 1; }\n\
             [class*=\"stickerPicker\"] [class*=\"stickerAsset\"]:hover { outline: 1px solid var(--brand-experiment); }\n"
                .to_owned(),
        )
    }

    fn on_outgoing_message(&self, msg: &mut Value, _ctx: &PluginContext<'_>) -> bool {
        let Some(raw) = msg.get("content").and_then(|v| v.as_str()) else {
            return false;
        };
        if !raw.contains("sticker:") && !raw.trim_start().starts_with("/sticker ") {
            return false;
        }

        let mut extracted_ids: Vec<String> = Vec::new();
        let mut found = false;

        // Preserve newlines, indentation, and Markdown code blocks while stripping `sticker:<id>`.
        let mut new_content = transform_outside_code(raw, |chunk| {
            let mut out = String::with_capacity(chunk.len());
            let mut i = 0usize;
            let bytes = chunk.as_bytes();
            while i < bytes.len() {
                let ch = chunk[i..].chars().next().unwrap_or(' ');
                if ch.is_whitespace() {
                    let ch_len = ch.len_utf8();
                    out.push_str(&chunk[i..i + ch_len]);
                    i += ch_len;
                    continue;
                }
                let tok_start = i;
                while i < bytes.len() {
                    let c = chunk[i..].chars().next().unwrap_or(' ');
                    if c.is_whitespace() {
                        break;
                    }
                    i += c.len_utf8();
                }
                let token = &chunk[tok_start..i];
                let maybe_id = token
                    .strip_prefix("sticker:")
                    .or_else(|| token.strip_prefix("/sticker:"));
                if let Some(id) = maybe_id.filter(|s| is_snowflake(s)) {
                    if extracted_ids.len() < 3 && !extracted_ids.iter().any(|x| x == id) {
                        extracted_ids.push(id.to_owned());
                    }
                    found = true;
                    // Remove at most one adjacent horizontal space (never strip newlines).
                    let next_byte = bytes.get(i).copied();
                    let next_is_line_end_or_hspace =
                        matches!(next_byte, None | Some(b' ' | b'\t' | b'\n' | b'\r'));
                    if next_is_line_end_or_hspace && matches!(out.as_bytes().last(), Some(b' ' | b'\t'))
                    {
                        out.pop();
                    } else if (out.is_empty()
                        || matches!(out.as_bytes().last(), Some(b'\n' | b'\r')))
                        && matches!(next_byte, Some(b' ' | b'\t'))
                    {
                        i += 1;
                    }
                } else {
                    out.push_str(token);
                }
            }
            out
        });

        // Also handle `/sticker <id> [text...]` prefix syntax without flattening newlines.
        if !found {
            let trimmed_start = raw.trim_start_matches([' ', '\t']);
            if let Some(rest) = trimmed_start.strip_prefix("/sticker ") {
                let rest = rest.trim_start_matches([' ', '\t']);
                let id_end = rest.find(char::is_whitespace).unwrap_or(rest.len());
                let id = &rest[..id_end];
                if is_snowflake(id) {
                    extracted_ids.push(id.to_owned());
                    let after_id = &rest[id_end..];
                    let stripped = after_id
                        .strip_prefix(' ')
                        .or_else(|| after_id.strip_prefix('\t'))
                        .unwrap_or(after_id);
                    new_content = stripped.to_owned();
                    found = true;
                }
            }
        }

        if !found || extracted_ids.is_empty() {
            return false;
        }

        let Some(obj) = msg.as_object_mut() else {
            return false;
        };
        obj.insert("content".to_owned(), Value::String(new_content));
        let sticker_arr = obj
            .entry("sticker_ids".to_owned())
            .or_insert_with(|| Value::Array(Vec::new()));
        if !sticker_arr.is_array() {
            *sticker_arr = Value::Array(Vec::new());
        }
        if let Some(arr) = sticker_arr.as_array_mut() {
            for id in extracted_ids {
                if arr.len() < 3 && !arr.iter().any(|v| v.as_str() == Some(id.as_str())) {
                    arr.push(Value::String(id));
                }
            }
        }
        true
    }
}

// ---------------------------------------------------------------------------
// 22. SuperReactionTweaks
// ---------------------------------------------------------------------------

struct SuperReactionTweaks;

static SUPER_REACTION_TWEAKS_SETTINGS: &[SettingDef] = &[
    SettingDef {
        key: "superReactByDefault",
        label: "Super React By Default",
        description: "Reaction picker will default to Super Reactions",
        kind: SettingKind::Bool { default: true },
        requires_restart: false,
    },
    SettingDef {
        key: "unlimitedSuperReactionPlaying",
        label: "Unlimited Super Reaction Playing",
        description: "Remove the limit on Super Reactions playing at once",
        kind: SettingKind::Bool { default: false },
        requires_restart: false,
    },
    SettingDef {
        key: "superReactionPlayingLimit",
        label: "Super Reaction Playing Limit",
        description: "Max Super Reactions to play at once. 0 to disable playing Super Reactions",
        kind: SettingKind::Number {
            default: 20.0,
            min: 0.0,
            max: 100.0,
            step: 1.0,
            unit: "",
        },
        requires_restart: false,
    },
];

static SUPER_REACTION_TWEAKS_SPEC: PluginSpec = PluginSpec {
    id: "superReactionTweaks",
    name: "SuperReactionTweaks",
    description: "Customize the limit of Super Reactions playing at once, and super react by default",
    authors: &["aerosstube"],
    tags: &["Reactions", "Emotes"],
    required: false,
    hidden: false,
    requires_restart: true,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps(HookCaps::INCOMING_MESSAGE.0 | HookCaps::DYNAMIC_THEME.0),
    settings: SUPER_REACTION_TWEAKS_SETTINGS,
};

impl NativePlugin for SuperReactionTweaks {
    fn spec(&self) -> &'static PluginSpec {
        &SUPER_REACTION_TWEAKS_SPEC
    }

    fn dynamic_css(&self, ctx: &PluginContext<'_>) -> Option<String> {
        let super_default = ctx.bool("superReactByDefault");
        let unlimited = ctx.bool("unlimitedSuperReactionPlaying");
        let limit = ctx.usize("superReactionPlayingLimit").clamp(0, 100);

        let mut css = format!(
            ":root {{ --vc-super-react-default: {}; --vc-super-reaction-unlimited: {}; --vc-super-reaction-limit: {}; }}\n",
            u8::from(super_default),
            u8::from(unlimited),
            if unlimited {
                "unlimited".to_owned()
            } else {
                limit.to_string()
            }
        );

        if !unlimited && limit == 0 {
            css.push_str(
                "[class*=\"burstGlow\"], [class*=\"effectsWrapper\"], [class*=\"reactionBurst\"] { \
                 animation: none !important; transition: none !important; display: none !important; }\n",
            );
        } else if !unlimited {
            css.push_str(
                "[class*=\"burstGlow\"], [class*=\"reactionBurst\"] { \
                 animation-iteration-count: 1; animation-duration: 0.35s; }\n",
            );
        }

        if super_default {
            css.push_str(
                "[class*=\"burstToggle\"] { border-color: var(--brand-experiment); }\n",
            );
        }
        Some(css)
    }

    fn on_incoming_message(&self, msg: &mut Value, ctx: &PluginContext<'_>) -> bool {
        if ctx.bool("unlimitedSuperReactionPlaying") {
            return false;
        }
        let limit = ctx.usize("superReactionPlayingLimit").clamp(0, 100);
        let Some(reactions) = msg.get_mut("reactions").and_then(|v| v.as_array_mut()) else {
            return false;
        };

        let mut playing_bursts = 0usize;
        let mut modified = false;
        for reaction in reactions.iter_mut() {
            let Some(obj) = reaction.as_object_mut() else {
                continue;
            };
            let has_burst_colors = obj
                .get("burst_colors")
                .and_then(|v| v.as_array())
                .is_some_and(|a| !a.is_empty());
            if !has_burst_colors {
                continue;
            }
            if playing_bursts >= limit {
                obj.insert("burst_colors".to_owned(), Value::Array(Vec::new()));
                modified = true;
            } else {
                playing_bursts += 1;
            }
        }
        modified
    }
}

// ---------------------------------------------------------------------------
// Public Batch Registration
// ---------------------------------------------------------------------------

pub fn plugins() -> Vec<Box<dyn NativePlugin>> {
    vec![
        Box::new(AddAttachments),
        Box::new(AnonymiseFileNames),
        Box::new(BetterUploadButton),
        Box::new(CharacterCounter),
        Box::new(CopyEmojiMarkdown),
        Box::new(CopyFileContents),
        Box::new(CustomCommands),
        Box::new(ExpressionManager),
        Box::new(FavoriteEmojiFirst),
        Box::new(FriendInvites),
        Box::new(GifPaste),
        Box::new(GreetStickerPicker),
        Box::new(MoreQuickReactions),
        Box::new(NoF1),
        Box::new(NoMaskedUrlPaste),
        Box::new(NoMiddleClickPaste),
        Box::new(NoReplyMention),
        Box::new(NoServerEmojis),
        Box::new(Petpet),
        Box::new(QuickMention),
        Box::new(StickerPaste),
        Box::new(SuperReactionTweaks),
    ]
}

// ---------------------------------------------------------------------------
// Unit Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use phencord_common::PhencordConfig;
    use serde_json::json;

    use super::*;

    fn find_plugin(id: &str) -> Box<dyn NativePlugin> {
        plugins()
            .into_iter()
            .find(|p| p.spec().id == id)
            .unwrap_or_else(|| panic!("missing plugin {id}"))
    }

    #[test]
    fn batch_count_unique_ids_and_metadata() {
        let list = plugins();
        assert_eq!(list.len(), 22);

        let mut seen = HashSet::new();
        for p in &list {
            let spec = p.spec();
            assert!(seen.insert(spec.id), "duplicate plugin id: {}", spec.id);
            assert!(
                !spec.default_enabled,
                "plugin {} must have default_enabled == false",
                spec.id
            );
            assert!(!spec.required, "plugin {} should not be required", spec.id);
            assert_eq!(
                spec.hidden,
                spec.id == "noMiddleClickPaste",
                "unexpected hidden flag on {}",
                spec.id
            );
        }
    }

    #[test]
    fn no_reply_mention_default_user_list_and_inverse_shift() {
        let plugin = find_plugin("noReplyMention");

        // Non-reply message is untouched.
        let cfg = PhencordConfig::default();
        let ctx = PluginContext::new(plugin.spec(), &cfg);
        let mut normal = json!({ "content": "hi" });
        assert!(!plugin.on_outgoing_message(&mut normal, &ctx));
        assert!(normal.get("allowed_mentions").is_none());

        // Default reply suppresses ping (`replied_user = false`).
        let mut reply = json!({
            "content": "hello",
            "message_reference": { "channel_id": "1", "message_id": "2", "author_id": "999" }
        });
        assert!(plugin.on_outgoing_message(&mut reply, &ctx));
        assert_eq!(reply["allowed_mentions"]["replied_user"], json!(false));

        // Listed user is pinged when `shouldPingListed == "true"` ("Only ping listed").
        let mut cfg_listed = PhencordConfig::default();
        cfg_listed.set_plugin_setting("noReplyMention", "userList", json!("42, 77"));
        cfg_listed.set_plugin_setting("noReplyMention", "shouldPingListed", json!("true"));
        let ctx_listed = PluginContext::new(plugin.spec(), &cfg_listed);
        let mut reply_listed = json!({
            "content": "ping me",
            "message_reference": { "message_id": "2", "author_id": "42" }
        });
        assert!(plugin.on_outgoing_message(&mut reply_listed, &ctx_listed));
        assert_eq!(
            reply_listed["allowed_mentions"]["replied_user"],
            json!(true)
        );

        // `shouldPingListed == "false"` ("Do not ping listed") suppresses listed and pings others.
        let mut cfg_exempt = PhencordConfig::default();
        cfg_exempt.set_plugin_setting("noReplyMention", "userList", json!("42"));
        cfg_exempt.set_plugin_setting("noReplyMention", "shouldPingListed", json!("false"));
        let ctx_exempt = PluginContext::new(plugin.spec(), &cfg_exempt);

        let mut reply_to_42 = json!({
            "content": "quiet",
            "message_reference": { "message_id": "2", "author_id": "42" }
        });
        assert!(plugin.on_outgoing_message(&mut reply_to_42, &ctx_exempt));
        assert_eq!(reply_to_42["allowed_mentions"]["replied_user"], json!(false));

        let mut reply_to_other = json!({
            "content": "loud",
            "message_reference": { "message_id": "2", "author_id": "88" }
        });
        assert!(plugin.on_outgoing_message(&mut reply_to_other, &ctx_exempt));
        assert_eq!(
            reply_to_other["allowed_mentions"]["replied_user"],
            json!(true)
        );

        // `inverseShiftReply == true`: Discord Shift+Reply (`replied_user: false`) flips to `true`.
        let mut cfg_inv = PhencordConfig::default();
        cfg_inv.set_plugin_setting("noReplyMention", "inverseShiftReply", json!(true));
        let ctx_inv = PluginContext::new(plugin.spec(), &cfg_inv);
        let mut shift_reply = json!({
            "content": "shift ping",
            "message_reference": { "message_id": "2", "author_id": "999" },
            "allowed_mentions": { "replied_user": false }
        });
        assert!(plugin.on_outgoing_message(&mut shift_reply, &ctx_inv));
        assert_eq!(shift_reply["allowed_mentions"]["replied_user"], json!(true));
    }

    #[test]
    fn anonymise_file_names_all_three_methods_and_toggle() {
        let plugin = find_plugin("anonymiseFileNames");

        // Method "0": Random Characters preserving extension & SPOILER_ prefix.
        let mut cfg0 = PhencordConfig::default();
        cfg0.set_plugin_setting("anonymiseFileNames", "method", json!("0"));
        cfg0.set_plugin_setting("anonymiseFileNames", "randomisedLength", json!(10));
        let ctx0 = PluginContext::new(plugin.spec(), &cfg0);
        let mut msg0 = json!({
            "attachments": [
                { "id": "0", "filename": "secret_screenshot.png" },
                { "id": "1", "filename": "SPOILER_private.jpg" }
            ]
        });
        assert!(plugin.on_outgoing_message(&mut msg0, &ctx0));
        let f0 = msg0["attachments"][0]["filename"].as_str().unwrap_or("");
        assert!(f0.ends_with(".png"), "got {f0}");
        let stem0 = f0.strip_suffix(".png").unwrap_or("");
        assert_eq!(stem0.len(), 10);
        assert!(stem0.bytes().all(|b| b.is_ascii_alphanumeric()));

        let f1 = msg0["attachments"][1]["filename"].as_str().unwrap_or("");
        assert!(f1.starts_with("SPOILER_") && f1.ends_with(".jpg"), "got {f1}");
        let stem1 = f1
            .strip_prefix("SPOILER_")
            .and_then(|s| s.strip_suffix(".jpg"))
            .unwrap_or("");
        assert_eq!(stem1.len(), 10);

        // Method "1": Consistent filename.
        let mut cfg1 = PhencordConfig::default();
        cfg1.set_plugin_setting("anonymiseFileNames", "method", json!("1"));
        cfg1.set_plugin_setting("anonymiseFileNames", "consistent", json!("upload"));
        let ctx1 = PluginContext::new(plugin.spec(), &cfg1);
        let mut msg1 = json!({
            "attachments": [
                { "id": "0", "filename": "my_document.pdf" },
                { "id": "1", "filename": "README" }
            ]
        });
        assert!(plugin.on_outgoing_message(&mut msg1, &ctx1));
        assert_eq!(msg1["attachments"][0]["filename"], json!("upload.pdf"));
        assert_eq!(msg1["attachments"][1]["filename"], json!("upload"));

        // Method "2": Timestamp.
        let mut cfg2 = PhencordConfig::default();
        cfg2.set_plugin_setting("anonymiseFileNames", "method", json!("2"));
        let ctx2 = PluginContext::new(plugin.spec(), &cfg2);
        let mut msg2 = json!({
            "attachments": [
                { "id": "0", "filename": "photo.webp" }
            ]
        });
        assert!(plugin.on_outgoing_message(&mut msg2, &ctx2));
        let f2 = msg2["attachments"][0]["filename"].as_str().unwrap_or("");
        assert!(f2.ends_with(".webp"), "got {f2}");
        let ts_stem = f2.strip_suffix(".webp").unwrap_or("");
        assert!(!ts_stem.is_empty() && ts_stem.bytes().all(|b| b.is_ascii_digit()));

        // Disabled via `anonymiseByDefault = false`.
        let mut cfg_off = PhencordConfig::default();
        cfg_off.set_plugin_setting("anonymiseFileNames", "anonymiseByDefault", json!(false));
        let ctx_off = PluginContext::new(plugin.spec(), &cfg_off);
        let mut msg_off = json!({
            "attachments": [{ "id": "0", "filename": "keep_me.txt" }]
        });
        assert!(!plugin.on_outgoing_message(&mut msg_off, &ctx_off));
        assert_eq!(msg_off["attachments"][0]["filename"], json!("keep_me.txt"));
    }

    #[test]
    fn custom_commands_json_and_lines_expansion() {
        let plugin = find_plugin("customCommands");

        // JSON map format (both plain string and Vencord {name, message} object).
        let mut cfg_json = PhencordConfig::default();
        cfg_json.set_plugin_setting(
            "customCommands",
            "tagsList",
            json!("{\"hello\":\"Hello {args}!\",\"docs\":{\"name\":\"docs\",\"message\":\"https://phencord.dev\"}}"),
        );
        let ctx_json = PluginContext::new(plugin.spec(), &cfg_json);

        let mut msg1 = json!({ "content": "/hello Phencord" });
        assert!(plugin.on_outgoing_message(&mut msg1, &ctx_json));
        assert_eq!(msg1["content"], json!("Hello Phencord!"));

        let mut msg2 = json!({ "content": "!docs" });
        assert!(plugin.on_outgoing_message(&mut msg2, &ctx_json));
        assert_eq!(msg2["content"], json!("https://phencord.dev"));

        // `name=response` lines format.
        let mut cfg_lines = PhencordConfig::default();
        cfg_lines.set_plugin_setting(
            "customCommands",
            "tagsList",
            json!("gg=Good game everyone!\nrepo=https://github.com/example/repo?a=1"),
        );
        let ctx_lines = PluginContext::new(plugin.spec(), &cfg_lines);

        let mut msg3 = json!({ "content": "/gg" });
        assert!(plugin.on_outgoing_message(&mut msg3, &ctx_lines));
        assert_eq!(msg3["content"], json!("Good game everyone!"));

        let mut msg4 = json!({ "content": "/repo" });
        assert!(plugin.on_outgoing_message(&mut msg4, &ctx_lines));
        assert_eq!(msg4["content"], json!("https://github.com/example/repo?a=1"));

        // Unrelated text stays untouched.
        let mut plain = json!({ "content": "regular chat message" });
        assert!(!plugin.on_outgoing_message(&mut plain, &ctx_lines));
    }

    #[test]
    fn no_masked_url_paste_outgoing_and_edit() {
        let plugin = find_plugin("noMaskedUrlPaste");
        let cfg = PhencordConfig::default();
        let ctx = PluginContext::new(plugin.spec(), &cfg);

        // Identical URL masked over itself -> unmasked.
        let mut msg = json!({
            "content": "See [https://example.com/a](https://example.com/a) and [old.org](https://new.org/page)"
        });
        assert!(plugin.on_outgoing_message(&mut msg, &ctx));
        assert_eq!(
            msg["content"],
            json!("See https://example.com/a and https://new.org/page")
        );

        // Intentional descriptive markdown and code spans are preserved.
        let mut intentional = json!({
            "content": "Check [my docs](https://example.com) and `[https://a.com](https://a.com)`"
        });
        assert!(!plugin.on_outgoing_message(&mut intentional, &ctx));

        // Works on edited messages too.
        let mut edited = "Link: [www.rust-lang.org](https://www.rust-lang.org)".to_owned();
        assert!(plugin.on_edit_message(&mut edited, &ctx));
        assert_eq!(edited, "Link: https://www.rust-lang.org");
    }

    #[test]
    fn super_reaction_tweaks_css_and_incoming_limit() {
        let plugin = find_plugin("superReactionTweaks");

        // Limit == 0 disables burst animation CSS and strips burst_colors on incoming reactions.
        let mut cfg_zero = PhencordConfig::default();
        cfg_zero.set_plugin_setting("superReactionTweaks", "superReactionPlayingLimit", json!(0));
        cfg_zero.set_plugin_setting(
            "superReactionTweaks",
            "unlimitedSuperReactionPlaying",
            json!(false),
        );
        let ctx_zero = PluginContext::new(plugin.spec(), &cfg_zero);

        let css_zero = plugin.dynamic_css(&ctx_zero).unwrap_or_default();
        assert!(css_zero.contains("animation: none !important"));
        assert!(css_zero.contains("--vc-super-reaction-limit: 0"));

        let mut incoming = json!({
            "reactions": [
                { "emoji": { "name": "🔥" }, "burst_colors": ["#ff0000", "#ffaa00"] },
                { "emoji": { "name": "🎉" }, "burst_colors": ["#00ff00"] }
            ]
        });
        assert!(plugin.on_incoming_message(&mut incoming, &ctx_zero));
        assert_eq!(incoming["reactions"][0]["burst_colors"], json!([]));
        assert_eq!(incoming["reactions"][1]["burst_colors"], json!([]));

        // Limit == 1 keeps first burst reaction and tames the second.
        let mut cfg_one = PhencordConfig::default();
        cfg_one.set_plugin_setting("superReactionTweaks", "superReactionPlayingLimit", json!(1));
        let ctx_one = PluginContext::new(plugin.spec(), &cfg_one);
        let mut incoming_one = json!({
            "reactions": [
                { "emoji": { "name": "🔥" }, "burst_colors": ["#ff0000"] },
                { "emoji": { "name": "🎉" }, "burst_colors": ["#00ff00"] }
            ]
        });
        assert!(plugin.on_incoming_message(&mut incoming_one, &ctx_one));
        assert_eq!(incoming_one["reactions"][0]["burst_colors"], json!(["#ff0000"]));
        assert_eq!(incoming_one["reactions"][1]["burst_colors"], json!([]));

        // Unlimited leaves incoming burst_colors untouched and emits unlimited CSS token.
        let mut cfg_unlim = PhencordConfig::default();
        cfg_unlim.set_plugin_setting(
            "superReactionTweaks",
            "unlimitedSuperReactionPlaying",
            json!(true),
        );
        let ctx_unlim = PluginContext::new(plugin.spec(), &cfg_unlim);
        let css_unlim = plugin.dynamic_css(&ctx_unlim).unwrap_or_default();
        assert!(css_unlim.contains("--vc-super-reaction-limit: unlimited"));
        let mut incoming_unlim = json!({
            "reactions": [{ "emoji": { "name": "🔥" }, "burst_colors": ["#ff0000"] }]
        });
        assert!(!plugin.on_incoming_message(&mut incoming_unlim, &ctx_unlim));
    }

    #[test]
    fn character_counter_diagnostics_and_color_effects_css() {
        let plugin = find_plugin("characterCounter");

        let mut cfg_on = PhencordConfig::default();
        cfg_on.set_plugin_setting("characterCounter", "colorEffects", json!(true));
        let ctx_on = PluginContext::new(plugin.spec(), &cfg_on);

        let css_on = plugin.dynamic_css(&ctx_on).unwrap_or_default();
        assert!(css_on.contains("#faa61a"));
        assert!(css_on.contains("#f04747"));
        assert!(css_on.contains("--vc-char-counter-color-effects: 1"));

        let over_text = "a".repeat(2050);
        let diag = evaluate_char_count(&over_text, true);
        assert_eq!(diag.count, 2050);
        assert_eq!(diag.remaining, -50);
        assert_eq!(diag.tier, "over_limit");
        assert_eq!(diag.color_hex, "#f04747");

        let mut msg = json!({ "content": over_text });
        assert!(!plugin.on_outgoing_message(&mut msg, &ctx_on));
        assert_eq!(last_observed_char_count(), 2050);

        let mut cfg_off = PhencordConfig::default();
        cfg_off.set_plugin_setting("characterCounter", "colorEffects", json!(false));
        let ctx_off = PluginContext::new(plugin.spec(), &cfg_off);
        let css_off = plugin.dynamic_css(&ctx_off).unwrap_or_default();
        assert!(!css_off.contains("#faa61a"));
        assert!(!css_off.contains("#f04747"));
        assert!(css_off.contains("--vc-char-counter-color-effects: 0"));
        assert_eq!(evaluate_char_count(&"b".repeat(1900), false).color_hex, "#949ba4");
    }

    #[test]
    fn emoji_markdown_no_server_emojis_and_helpers() {
        // copyEmojiMarkdown
        assert_eq!(
            format_emoji_markdown("blobcatcozy", Some("1026533070955872337"), false, None, true),
            "<:blobcatcozy:1026533070955872337>"
        );
        assert_eq!(
            format_emoji_markdown("party", Some("1026533070955872337"), true, None, true),
            "<a:party:1026533070955872337>"
        );
        assert_eq!(
            format_emoji_markdown("alien", None, false, Some("👽"), true),
            "👽"
        );
        assert_eq!(
            format_emoji_markdown("alien", None, false, Some("👽"), false),
            ":alien:"
        );

        let emoji_plugin = find_plugin("copyEmojiMarkdown");
        let mut cfg_uni_off = PhencordConfig::default();
        cfg_uni_off.set_plugin_setting("copyEmojiMarkdown", "copyUnicode", json!(false));
        let ctx_uni_off = PluginContext::new(emoji_plugin.spec(), &cfg_uni_off);
        let mut m = json!({ "content": "/copyemoji 👽" });
        assert!(emoji_plugin.on_outgoing_message(&mut m, &ctx_uni_off));
        assert_eq!(m["content"], json!(":alien:"));

        // noServerEmojis
        assert!(!should_show_autocomplete_emoji(true, true, "onlyUnicode"));
        assert!(should_show_autocomplete_emoji(true, true, "currentServer"));
        assert!(!should_show_autocomplete_emoji(true, false, "currentServer"));
        assert!(should_show_autocomplete_emoji(true, false, "all"));

        let nse = find_plugin("noServerEmojis");
        let mut cfg_all = PhencordConfig::default();
        cfg_all.set_plugin_setting("noServerEmojis", "shownEmojis", json!("all"));
        assert!(nse
            .dynamic_css(&PluginContext::new(nse.spec(), &cfg_all))
            .is_none());

        // stickerPaste
        let sp = find_plugin("stickerPaste");
        let cfg_sp = PhencordConfig::default();
        let mut smsg = json!({ "content": "hi sticker:749054660769218631" });
        assert!(sp.on_outgoing_message(&mut smsg, &PluginContext::new(sp.spec(), &cfg_sp)));
        assert_eq!(smsg["content"], json!("hi"));
        assert_eq!(smsg["sticker_ids"], json!(["749054660769218631"]));
    }

    #[test]
    fn custom_commands_single_pass_prevents_exponential_expansion_and_caps_output() {
        let mut defs = BTreeMap::new();
        // Template references `{0}`, `{args}`, and `{1}`; passing `{args} {1}` as input
        // must never re-expand substituted placeholders (kills O(2^k) expansion bombs).
        defs.insert("bomb".to_owned(), "{0} | {args} | {1}".to_owned());
        let single_pass = expand_custom_command("/bomb {args} {1}", &defs)
            .expect("single-pass expansion should succeed");
        assert_eq!(single_pass, "{args} | {args} {1} | {1}");

        // Large expansion is hard-capped at MAX_CUSTOM_CMD_OUTPUT_BYTES (4096 bytes) on UTF-8 boundary.
        let repeated_template = "{args} ".repeat(100);
        defs.insert("huge".to_owned(), repeated_template);
        let arg = "🦀".repeat(200);
        let capped = expand_custom_command(&format!("/huge {arg}"), &defs)
            .expect("capped expansion should succeed");
        assert!(capped.len() <= MAX_CUSTOM_CMD_OUTPUT_BYTES);
        assert!(!capped.is_empty());
    }
}
