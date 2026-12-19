//! ABI v2 REST route/blacklist, filename sanitizer, loopback notifier, UI op, and timer guards.

#![forbid(unsafe_code)]

use phencord_sdk::types::HostError;
use phencord_sdk::types_v2_rest::{RestRoute, UploadFilenamePolicy};
use phencord_sdk::types_v2_system::LocalOverlayRequest;
use phencord_sdk::types_v2_ui::{UiBoxSpec, UiElement, UiLeafElement, UiOp, UiTextOp};

pub const MAX_UI_TARGETS: usize = 32;
pub const MAX_UI_TEXT_SCOPES: usize = 16;
pub const MAX_UI_PARENT_DEPTH: u8 = 4;
pub const MAX_UI_ANCESTORS: usize = 16;
pub const MAX_UI_OPS_PER_NODE: usize = 16;
pub const MAX_UI_OPS_PER_FRAME: usize = 128;
pub const MAX_UI_BOX_CHILDREN: usize = 16;
pub const MAX_UI_TEXT_OPS: usize = 64;
pub const MAX_UI_TEXT_BYTES: usize = 8 * 1024;
pub const MAX_UI_ELEMENT_TEXT_BYTES: usize = 512;
pub const MAX_MENU_KINDS: usize = 4;
pub const MAX_DYNAMIC_MENU_ITEMS: usize = 16;
pub const MAX_MENU_LABEL_BYTES: usize = 128;
pub const MAX_UPLOAD_FILENAME_BYTES: usize = 128;
pub const MAX_EMOJI_SEGMENT_BYTES: usize = 64;
pub const MAX_TYPING_EXCLUDED_CHANNELS: usize = 256;
pub const MIN_IDLE_TIMEOUT_MS: u64 = 60_000;
pub const MAX_IDLE_TIMEOUT_MS: u64 = 86_400_000;
pub const MIN_QUICK_REACTION_COUNT: u32 = 1;
pub const MAX_QUICK_REACTION_COUNT: u32 = 20;
pub const MIN_TIMER_INTERVAL_MS: u64 = 1_000;
pub const MAX_TIMERS_PER_PLUGIN: usize = 4;
pub const MIN_LOOPBACK_PORT: u16 = 1_024;
pub const MAX_OVERLAY_PAYLOAD_BYTES: usize = 16 * 1024;

const BLACKLISTED_FIRST_SEGMENTS: &[&str] = &[
    "auth",
    "mfa",
    "oauth2",
    "billing",
    "connections",
    "entitlements",
    "store",
    "remote-auth",
    "handoff",
    "sso",
    "saml",
    "webauthn",
    "science",
    "track",
    "metrics",
];

const BLACKLISTED_ANY_SEGMENTS: &[&str] = &[
    "auth",
    "mfa",
    "oauth2",
    "billing",
    "connections",
    "entitlements",
    "tokens",
    "sessions",
    "remote-auth",
    "payment-sources",
    "subscriptions",
    "checkout",
    "passwords",
    "backup-codes",
    "totp",
    "sms",
    "phone",
    "email",
];

/// Validates a Discord numeric snowflake ID (`17..=22` ASCII digits parsing as non-zero `u64`).
pub fn is_valid_snowflake(id: &str) -> bool {
    (17..=22).contains(&id.len())
        && id.bytes().all(|b| b.is_ascii_digit())
        && id.parse::<u64>().is_ok_and(|n| n > 0)
}

/// Validates an emoji path segment before host URL-encoding (`1..=64` B, no separators/traversal).
pub fn is_valid_emoji_segment(emoji: &str) -> bool {
    !emoji.is_empty()
        && emoji.len() <= MAX_EMOJI_SEGMENT_BYTES
        && !emoji.contains("..")
        && !emoji
            .bytes()
            .any(|b| b <= 0x1F || b == 0x7F || matches!(b, b'/' | b'\\' | b'?' | b'#' | b'%'))
}

/// Defense-in-depth blacklist check for Discord REST paths (case-insensitive, traversal-safe).
pub fn is_blacklisted_rest_path(path: &str) -> bool {
    if path.is_empty()
        || path.len() > 2_048
        || path.bytes().any(|b| !(0x21..=0x7E).contains(&b) || b == b'\\')
    {
        return true;
    }
    let raw_path = path.split(['?', '#']).next().unwrap_or("");
    if !raw_path.starts_with('/') || raw_path.contains("//") {
        return true;
    }
    let lower = raw_path.to_ascii_lowercase();
    if lower.contains("%2f")
        || lower.contains("%5c")
        || lower.contains("%2e")
        || lower.contains("%00")
        || lower.contains("%40")
    {
        return true;
    }
    let mut segments: Vec<&str> = lower.split('/').skip(1).collect();
    if segments.iter().any(|s| s.is_empty() || *s == "." || *s == "..") {
        return true;
    }
    if segments.len() >= 2
        && segments[0] == "api"
        && segments[1].len() >= 2
        && segments[1].starts_with('v')
        && segments[1][1..].bytes().all(|b| b.is_ascii_digit())
    {
        segments.drain(0..2);
    }
    let Some(&first) = segments.first() else {
        return true;
    };
    if BLACKLISTED_FIRST_SEGMENTS.contains(&first) {
        return true;
    }
    if segments.len() >= 2 && first == "users" && segments[1] == "@me" {
        return true;
    }
    if segments.len() >= 3 && first == "applications" && segments[2] == "tokens" {
        return true;
    }
    segments.iter().any(|s| BLACKLISTED_ANY_SEGMENTS.contains(s))
}

/// Validates and normalizes a closed `RestRoute`, clamping reaction pagination limits to `1..=100`.
pub fn validate_rest_route(route: &RestRoute) -> Result<RestRoute, HostError> {
    match route {
        RestRoute::GetReactions(r) => {
            if !is_valid_snowflake(&r.channel_id)
                || !is_valid_snowflake(&r.message_id)
                || !is_valid_emoji_segment(&r.emoji)
            {
                return Err(HostError::InvalidArgument);
            }
            let mut normalized = r.clone();
            normalized.limit = normalized.limit.clamp(1, 100);
            Ok(RestRoute::GetReactions(normalized))
        }
        RestRoute::GetAuthSessions => Ok(RestRoute::GetAuthSessions),
        RestRoute::GetMessage(m) => {
            if !is_valid_snowflake(&m.channel_id) || !is_valid_snowflake(&m.message_id) {
                return Err(HostError::InvalidArgument);
            }
            Ok(RestRoute::GetMessage(m.clone()))
        }
        RestRoute::PatchMessageEmbeds(p) => {
            if !is_valid_snowflake(&p.channel_id) || !is_valid_snowflake(&p.message_id) {
                return Err(HostError::InvalidArgument);
            }
            Ok(RestRoute::PatchMessageEmbeds(p.clone()))
        }
        RestRoute::PatchGuildSettings(g) => {
            if !is_valid_snowflake(&g.guild_id) {
                return Err(HostError::InvalidArgument);
            }
            Ok(RestRoute::PatchGuildSettings(g.clone()))
        }
    }
}

/// Sanitizes a guest-supplied upload filename (strips separators, bidi, controls, caps at 128 B).
pub fn sanitize_upload_filename(raw: &str) -> Option<String> {
    let mut cleaned = String::with_capacity(raw.len().min(MAX_UPLOAD_FILENAME_BYTES));
    for ch in raw.chars() {
        let code = ch as u32;
        let is_ctrl = code <= 0x1F || code == 0x7F;
        let is_bidi = matches!(code, 0x202A..=0x202E | 0x2066..=0x2069);
        let is_sep = matches!(ch, '/' | '\\' | ':');
        if is_ctrl || is_bidi || is_sep {
            continue;
        }
        if cleaned.len() + ch.len_utf8() > MAX_UPLOAD_FILENAME_BYTES {
            break;
        }
        cleaned.push(ch);
    }
    let trimmed = cleaned.trim_end_matches(['.', ' ']).trim_start();
    if trimmed.is_empty() || trimmed == "." || trimmed == ".." {
        return None;
    }
    Some(trimmed.to_owned())
}

/// Validates a push-based upload filename anonymisation policy.
pub fn validate_upload_filename_policy(policy: &UploadFilenamePolicy) -> Result<(), HostError> {
    if policy.name_length == 0 || usize::from(policy.name_length) > MAX_UPLOAD_FILENAME_BYTES {
        return Err(HostError::InvalidArgument);
    }
    if !policy.consistent_name.is_empty() && sanitize_upload_filename(&policy.consistent_name).is_none()
    {
        return Err(HostError::InvalidArgument);
    }
    Ok(())
}

/// Validates a loopback-only local overlay notification request (no hostname/IP accepted).
pub fn validate_local_overlay_request(req: &LocalOverlayRequest) -> Result<(), HostError> {
    if req.port < MIN_LOOPBACK_PORT {
        return Err(HostError::InvalidArgument);
    }
    if req.payload_json.len() > MAX_OVERLAY_PAYLOAD_BYTES {
        return Err(HostError::LimitExceeded);
    }
    let parsed: serde_json::Value =
        serde_json::from_str(&req.payload_json).map_err(|_| HostError::InvalidArgument)?;
    if !parsed.is_object() && !parsed.is_array() {
        return Err(HostError::InvalidArgument);
    }
    Ok(())
}

/// Validates and bounds `on-ui` mutation ops (`<= 16/node`, `<= 128/frame`, mouse grant gated).
pub fn validate_and_bound_ui_ops(
    ops: Vec<UiOp>,
    allow_mouse: bool,
    frame_ops_used: &mut usize,
) -> Result<Vec<UiOp>, HostError> {
    if ops.len() > MAX_UI_OPS_PER_NODE {
        return Err(HostError::LimitExceeded);
    }
    let remaining = MAX_UI_OPS_PER_FRAME.saturating_sub(*frame_ops_used);
    if ops.len() > remaining {
        return Err(HostError::LimitExceeded);
    }
    for op in &ops {
        match op {
            UiOp::Hide | UiOp::RemoveChild(_) => {}
            UiOp::PushElement(el) => validate_ui_element(el)?,
            UiOp::InsertElement(ins) => validate_ui_element(&ins.element)?,
            UiOp::AttachClick(_) | UiOp::AttachMouseDown(_) => {
                if !allow_mouse {
                    return Err(HostError::PermissionDenied);
                }
            }
        }
    }
    *frame_ops_used = frame_ops_used.saturating_add(ops.len());
    Ok(ops)
}

fn validate_ui_element(el: &UiElement) -> Result<(), HostError> {
    match el {
        UiElement::Leaf(leaf) => validate_ui_leaf(leaf),
        UiElement::Row(b) | UiElement::Column(b) => validate_ui_box(b),
    }
}

fn validate_ui_box(b: &UiBoxSpec) -> Result<(), HostError> {
    if b.children.len() > MAX_UI_BOX_CHILDREN {
        return Err(HostError::LimitExceeded);
    }
    for child in &b.children {
        validate_ui_leaf(child)?;
    }
    Ok(())
}

fn validate_ui_leaf(leaf: &UiLeafElement) -> Result<(), HostError> {
    match leaf {
        UiLeafElement::Text(t) => check_elem_text(&t.text, t.tooltip.as_deref()),
        UiLeafElement::Icon(i) => check_elem_text(&i.icon_name, i.tooltip.as_deref()),
        UiLeafElement::IconButton(b) => check_elem_text(&b.icon_name, b.tooltip.as_deref()),
        UiLeafElement::Button(b) => check_elem_text(&b.label, b.tooltip.as_deref()),
    }
}

fn check_elem_text(text: &str, tooltip: Option<&str>) -> Result<(), HostError> {
    if text.len() > MAX_UI_ELEMENT_TEXT_BYTES {
        return Err(HostError::LimitExceeded);
    }
    if let Some(tip) = tooltip {
        if tip.len() > MAX_UI_ELEMENT_TEXT_BYTES {
            return Err(HostError::LimitExceeded);
        }
    }
    Ok(())
}

/// Validates and bounds `on-ui-text` ops (`<= 64` ops per text snapshot).
pub fn validate_and_bound_ui_text_ops(ops: Vec<UiTextOp>) -> Result<Vec<UiTextOp>, HostError> {
    if ops.len() > MAX_UI_TEXT_OPS {
        return Err(HostError::LimitExceeded);
    }
    Ok(ops)
}
