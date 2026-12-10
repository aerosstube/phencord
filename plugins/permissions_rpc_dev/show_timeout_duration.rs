//! ShowTimeoutDuration plugin and ISO-8601 timeout duration parser/formatter.

use std::collections::{HashMap, VecDeque};
use std::sync::{LazyLock, PoisonError, RwLock};

use serde_json::{json, Value};

use crate::plugins::api::{
    HookCaps, NativePlugin, PluginContext, PluginSpec, SelectChoice, SettingDef, SettingKind,
};

use super::helpers::current_epoch_secs;

// ============================================================================
// 23. ShowTimeoutDuration (ISO-8601 Parser & Remaining Duration Formatter)
// ============================================================================

const TIMEOUT_DISPLAY_STYLE_OPTIONS: &[SelectChoice] = &[
    SelectChoice {
        label: "In the Tooltip",
        value: "tooltip",
    },
    SelectChoice {
        label: "Next to the timeout icon",
        value: "ssalggnikool",
    },
];

const SHOW_TIMEOUT_DURATION_SETTINGS: &[SettingDef] = &[SettingDef {
    key: "displayStyle",
    label: "Display Style",
    description: "How to display the timeout duration",
    kind: SettingKind::Select {
        default: "ssalggnikool",
        options: TIMEOUT_DISPLAY_STYLE_OPTIONS,
    },
    requires_restart: false,
}];

const SHOW_TIMEOUT_DURATION_SPEC: PluginSpec = PluginSpec {
    id: "showTimeoutDuration",
    name: "ShowTimeoutDuration",
    description: "Shows how much longer a user's timeout will last, either in the timeout icon tooltip or next to it",
    authors: &["aerosstube"],
    tags: &["Servers", "Utility"],
    required: false,
    hidden: false,
    requires_restart: false,
    default_enabled: false,
    dependencies: &[],
    capabilities: HookCaps::INCOMING_MESSAGE.union(HookCaps::DYNAMIC_THEME),
    settings: SHOW_TIMEOUT_DURATION_SETTINGS,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TimeoutDurationInfo {
    pub until: String,
    pub remaining_secs: u64,
    pub formatted: String,
    pub display_style: String,
}

const MAX_TIMEOUT_CACHE_ENTRIES: usize = 512;

#[derive(Default)]
struct TimeoutCacheState {
    entries: HashMap<String, TimeoutDurationInfo>,
    order: VecDeque<String>,
}

impl TimeoutCacheState {
    fn insert(&mut self, uid: String, info: TimeoutDurationInfo) {
        if !self.entries.contains_key(&uid) {
            while self.entries.len() >= MAX_TIMEOUT_CACHE_ENTRIES {
                if let Some(oldest) = self.order.pop_front() {
                    self.entries.remove(&oldest);
                } else {
                    self.entries.clear();
                    break;
                }
            }
            self.order.push_back(uid.clone());
        }
        self.entries.insert(uid, info);
    }

    fn clear(&mut self) {
        self.entries.clear();
        self.order.clear();
    }
}

static TIMEOUT_CACHE: LazyLock<RwLock<TimeoutCacheState>> =
    LazyLock::new(|| RwLock::new(TimeoutCacheState::default()));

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

/// Converts a validated Gregorian `(year, month, day)` to days since `1970-01-01`.
fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400) as u64;
    let m = u64::from(month);
    let d = u64::from(day);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + (doe as i64) - 719_468
}

/// Parses an RFC 3339 / ISO-8601 timestamp (e.g. `2026-12-10T01:30:00.000000+00:00` or `...Z`)
/// into UTC Unix epoch seconds without external dependencies.
pub fn parse_iso8601_epoch_secs(ts: &str) -> Option<i64> {
    let s = ts.trim();
    let bytes = s.as_bytes();
    if bytes.len() < 20 {
        return None;
    }
    if bytes.get(4) != Some(&b'-')
        || bytes.get(7) != Some(&b'-')
        || !matches!(bytes.get(10), Some(b'T' | b't' | b' '))
        || bytes.get(13) != Some(&b':')
        || bytes.get(16) != Some(&b':')
    {
        return None;
    }

    let year: i64 = s.get(0..4)?.parse().ok()?;
    let month: u32 = s.get(5..7)?.parse().ok()?;
    let day: u32 = s.get(8..10)?.parse().ok()?;
    let hour: u32 = s.get(11..13)?.parse().ok()?;
    let minute: u32 = s.get(14..16)?.parse().ok()?;
    let second: u32 = s.get(17..19)?.parse().ok()?;

    if !(1..=12).contains(&month)
        || day == 0
        || day > days_in_month(year, month)
        || hour > 23
        || minute > 59
        || second > 59
    {
        return None;
    }

    let mut idx = 19usize;
    if bytes.get(idx) == Some(&b'.') {
        idx += 1;
        let frac_start = idx;
        while idx < bytes.len() && bytes[idx].is_ascii_digit() {
            idx += 1;
        }
        if idx == frac_start {
            return None;
        }
    }

    let tz_tail = s.get(idx..)?;
    let offset_secs: i64 = if tz_tail.eq_ignore_ascii_case("Z") {
        0
    } else {
        let sign_byte = tz_tail.as_bytes().first().copied()?;
        let sign: i64 = match sign_byte {
            b'+' => 1,
            b'-' => -1,
            _ => return None,
        };
        let rest = &tz_tail[1..];
        let (tz_h, tz_m): (u32, u32) = if rest.len() == 5 && rest.as_bytes().get(2) == Some(&b':') {
            (rest.get(0..2)?.parse().ok()?, rest.get(3..5)?.parse().ok()?)
        } else if rest.len() == 4 {
            (rest.get(0..2)?.parse().ok()?, rest.get(2..4)?.parse().ok()?)
        } else {
            return None;
        };
        if tz_h > 23 || tz_m > 59 {
            return None;
        }
        sign * (i64::from(tz_h) * 3600 + i64::from(tz_m) * 60)
    };

    let days = days_from_civil(year, month, day);
    let local_secs = days
        .checked_mul(86_400)?
        .checked_add(i64::from(hour) * 3600 + i64::from(minute) * 60 + i64::from(second))?;
    local_secs.checked_sub(offset_secs)
}

/// Computes remaining timeout seconds from an ISO-8601 `communication_disabled_until` timestamp.
/// Returns `None` if malformed or already expired.
pub fn remaining_timeout_secs(communication_disabled_until: &str, now_epoch_secs: i64) -> Option<u64> {
    let until = parse_iso8601_epoch_secs(communication_disabled_until)?;
    let diff = until.checked_sub(now_epoch_secs)?;
    if diff > 0 {
        Some(diff as u64)
    } else {
        None
    }
}

/// Formats a timeout duration in seconds for `ssalggnikool` (compact badge) or `human`/`tooltip`.
pub fn format_timeout_duration(remaining_secs: u64, display_style: &str) -> String {
    let days = remaining_secs / 86_400;
    let hours = (remaining_secs % 86_400) / 3_600;
    let minutes = (remaining_secs % 3_600) / 60;
    let seconds = remaining_secs % 60;

    if display_style.eq_ignore_ascii_case("human") || display_style.eq_ignore_ascii_case("tooltip") {
        let mut parts: Vec<String> = Vec::new();
        if days > 0 {
            parts.push(format!("{days} {}", if days == 1 { "day" } else { "days" }));
        }
        if hours > 0 {
            parts.push(format!(
                "{hours} {}",
                if hours == 1 { "hour" } else { "hours" }
            ));
        }
        if minutes > 0 {
            parts.push(format!(
                "{minutes} {}",
                if minutes == 1 { "minute" } else { "minutes" }
            ));
        }
        if seconds > 0 || parts.is_empty() {
            parts.push(format!(
                "{seconds} {}",
                if seconds == 1 { "second" } else { "seconds" }
            ));
        }
        format!("{} remaining", parts.join(", "))
    } else {
        let mut parts: Vec<String> = Vec::new();
        if days > 0 {
            parts.push(format!("{days}d"));
        }
        if hours > 0 {
            parts.push(format!("{hours}h"));
        }
        if minutes > 0 {
            parts.push(format!("{minutes}m"));
        }
        if seconds > 0 || parts.is_empty() {
            parts.push(format!("{seconds}s"));
        }
        parts.join(" ")
    }
}

/// Computes remaining timeout information from an incoming Discord message JSON payload
/// at a specific Unix epoch timestamp (deterministic for tests & runtime).
pub fn compute_timeout_from_message(
    msg: &Value,
    now_epoch_secs: i64,
    display_style: &str,
) -> Option<TimeoutDurationInfo> {
    let until = msg
        .get("member")
        .and_then(|m| m.get("communication_disabled_until"))
        .and_then(Value::as_str)
        .or_else(|| {
            msg.get("communication_disabled_until")
                .and_then(Value::as_str)
        })?;
    let remaining_secs = remaining_timeout_secs(until, now_epoch_secs)?;
    let formatted = format_timeout_duration(remaining_secs, display_style);
    Some(TimeoutDurationInfo {
        until: until.to_owned(),
        remaining_secs,
        formatted,
        display_style: display_style.to_owned(),
    })
}

/// Retrieves cached timeout duration for a user ID from recently seen messages.
pub fn cached_timeout_duration(user_id: &str) -> Option<TimeoutDurationInfo> {
    TIMEOUT_CACHE
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .entries
        .get(user_id)
        .cloned()
}

pub(super) struct ShowTimeoutDurationPlugin;

impl NativePlugin for ShowTimeoutDurationPlugin {
    fn spec(&self) -> &'static PluginSpec {
        &SHOW_TIMEOUT_DURATION_SPEC
    }

    fn on_disable(&self, ctx: &PluginContext<'_>) {
        TIMEOUT_CACHE
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
        ctx.clear_css();
    }

    fn dynamic_css(&self, ctx: &PluginContext<'_>) -> Option<String> {
        let style = match ctx.str("displayStyle").trim() {
            "tooltip" => "tooltip",
            _ => "ssalggnikool",
        };
        Some(format!(
            "/* Phencord: ShowTimeoutDuration (style={style}) */\n\
             :root {{ --phencord-timeout-style: \"{style}\"; }}\n\
             .phencord-timeout-badge {{\n\
               display: inline-flex;\n\
               align-items: center;\n\
               gap: 4px;\n\
               font-size: 0.75rem;\n\
               opacity: 0.9;\n\
             }}\n"
        ))
    }

    fn on_incoming_message(&self, msg: &mut Value, ctx: &PluginContext<'_>) -> bool {
        let style = ctx.str("displayStyle");
        let Some(info) = compute_timeout_from_message(msg, current_epoch_secs(), style) else {
            return false;
        };

        if let Some(uid) = msg
            .get("author")
            .and_then(|a| a.get("id"))
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty() && id.len() <= 64)
        {
            TIMEOUT_CACHE
                .write()
                .unwrap_or_else(PoisonError::into_inner)
                .insert(uid.to_owned(), info.clone());
        }

        if let Some(obj) = msg.as_object_mut() {
            obj.insert(
                "_phencord_timeout_duration".to_owned(),
                json!({
                    "until": info.until,
                    "remaining_secs": info.remaining_secs,
                    "formatted": info.formatted,
                    "display_style": info.display_style,
                }),
            );
            true
        } else {
            false
        }
    }
}
