//! SendTimestamps plugin.

use serde_json::Value;

use crate::plugins::api::{
    mutate_json_content, transform_outside_code, HookCaps, NativePlugin, PluginContext, PluginSpec,
    SettingDef, SettingKind,
};

use super::helpers::{days_from_civil, days_in_month, unix_now_secs};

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

pub(super) struct SendTimestampsPlugin;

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
